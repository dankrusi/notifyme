use std::collections::BTreeMap;
use std::io::{self, IsTerminal, Read, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use lettre::message::{Attachment, Mailbox, MultiPart, SinglePart, header::ContentType};
use lettre::transport::smtp::authentication::Credentials;
use lettre::transport::smtp::client::{Tls, TlsParameters};
use lettre::{Message, SmtpTransport, Transport};

mod telegram;

const USAGE: &str = "\
notifyme - send a notification by email, Telegram or desktop popup

  notifyme email [\"message\"] [--thread NAME] [--subject S] [--to a@b.com,c@d.com] [--attach FILE]...
  notifyme telegram [\"message\"] [--thread NAME] [--to CHAT_ID] [--attach FILE]...
  notifyme telegram --ask \"question\" [--thread NAME] [--timeout SECONDS] [--to CHAT_ID] [--attach FILE]...
  notifyme popup \"message\" [--thread NAME] [--subject TITLE]
  notifyme install    set up credentials, PATH and agent skills
  notifyme config     print the config file path

The message may also be piped via stdin. Email and Telegram can send files without a message.
Without --to the notification goes to the configured default.
--thread creates or reuses a named topic in a Telegram chat with topics enabled.
It prefixes email subjects and desktop notification text with the thread name.
With --ask, reply directly to the Telegram question. The reply is printed to stdout.
--timeout sets how many seconds to wait for a reply (default: 3600, or 60 minutes).";

const DEFAULT_REPLY_TIMEOUT: Duration = Duration::from_secs(60 * 60);

const SKILL_MD: &str = include_str!("../skill/SKILL.md");
const AGENTS_MD: &str = include_str!("../AGENTS.md");

// Keys in the order they are written to the config file.
const KEYS: &[&str] = &[
    "EMAIL_TO",
    "SMTP_HOST",
    "SMTP_PORT",
    "SMTP_SECURITY",
    "SMTP_USERNAME",
    "SMTP_PASSWORD",
    "SMTP_FROM",
    "SMTP_FROM_NAME",
    "TELEGRAM_BOT_API_KEY",
    "TELEGRAM_TO",
    "POPUP_ALWAYS",
];

type Result<T> = std::result::Result<T, String>;

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("notifyme: {e}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<()> {
    let args = Args::parse(std::env::args().skip(1))?;
    if !args.attachments.is_empty() && !matches!(args.cmd.as_str(), "email" | "telegram" | "help") {
        return Err("--attach is only supported with email and telegram".into());
    }
    let mut cfg = Config::load()?;
    match args.cmd.as_str() {
        "email" | "telegram" | "popup" => {
            let msg = args.message()?;
            let files = args.attachments.iter().map(|path| AttachedFile::read(path)).collect::<Result<Vec<_>>>()?;
            if let Some(timeout) = args.question_timeout {
                let reply = telegram::ask(
                    &cfg, &msg, &args.to, args.subject.as_deref(), &files, timeout, args.thread.as_deref(),
                )?;
                println!("{reply}");
            } else {
                send(
                    &cfg, &args.cmd, &msg, &args.to, args.subject.as_deref(), &files, args.thread.as_deref(),
                )?;
                println!("sent");
            }
            Ok(())
        }
        "install" => install(&mut cfg),
        "config" => {
            println!("{}", cfg.path.display());
            Ok(())
        }
        "" | "help" => {
            println!("{USAGE}");
            Ok(())
        }
        other => Err(format!("unknown command '{other}'\n\n{USAGE}")),
    }
}

fn send(
    cfg: &Config,
    channel: &str,
    msg: &str,
    to: &[String],
    subject: Option<&str>,
    files: &[AttachedFile],
    thread: Option<&str>,
) -> Result<()> {
    match channel {
        "email" => {
            let fallback = || default_subject(message_or_filename(msg, files));
            let subject = notification_text(thread, &subject.map_or_else(fallback, String::from));
            send_email(cfg, msg, to, &subject, files)?;
        }
        "telegram" => telegram::send(cfg, msg, to, files, thread)?,
        _ => return send_popup(&notification_text(thread, msg), subject),
    }
    mirror_popup(cfg, message_or_filename(msg, files), subject, thread);
    Ok(())
}

fn mirror_popup(cfg: &Config, msg: &str, subject: Option<&str>, thread: Option<&str>) {
    // POPUP_ALWAYS also shows every email/telegram notification on this machine (best effort).
    let enabled = cfg.get("POPUP_ALWAYS")
        .is_some_and(|v| matches!(v.to_lowercase().as_str(), "1" | "true" | "yes" | "on"));
    if !enabled {
        return;
    }
    if let Err(e) = send_popup(&notification_text(thread, msg), subject) {
        eprintln!("notifyme: {e}");
    }
}

// Email subjects and popup bodies share the same display format.
fn notification_text(thread: Option<&str>, text: &str) -> String {
    match thread {
        Some(name) if text.is_empty() => name.to_owned(),
        Some(name) => format!("{name}: {text}"),
        None => text.to_owned(),
    }
}

// ---------- args ----------

struct Args {
    cmd: String,
    words: Vec<String>,
    to: Vec<String>,
    subject: Option<String>,
    attachments: Vec<PathBuf>,
    question_timeout: Option<Duration>,
    thread: Option<String>,
}

impl Args {
    fn parse(mut it: impl Iterator<Item = String>) -> Result<Args> {
        let mut a = Args {
            cmd: String::new(),
            words: vec![],
            to: vec![],
            subject: None,
            attachments: vec![],
            question_timeout: None,
            thread: None,
        };
        let mut ask = false;
        let mut timeout = None;
        while let Some(arg) = it.next() {
            let (flag, inline) = match arg.split_once('=') {
                Some((f, v)) if f.starts_with("--") => (f.to_string(), Some(v.to_string())),
                _ => (arg.clone(), None),
            };
            let mut value = |name: &str| inline.clone().or_else(|| it.next()).ok_or(format!("{name} needs a value"));
            match flag.as_str() {
                "--to" | "-t" => a.to.extend(split_list(&value("--to")?)),
                "--subject" | "-s" => a.subject = Some(value("--subject")?),
                "--attach" => a.attachments.push(value("--attach")?.into()),
                "--thread" => {
                    if a.thread.is_some() {
                        return Err("--thread can only be specified once".into());
                    }
                    let title = inline.or_else(|| it.next().filter(|arg| !arg.starts_with('-')))
                        .ok_or("--thread needs a value")?;
                    let title = title.trim();
                    // Use Telegram's title limit and keep the label safe for email headers.
                    if title.is_empty() || title.chars().count() > 128 || title.chars().any(char::is_control) {
                        return Err("--thread needs a topic name of 1 to 128 characters without control characters".into());
                    }
                    a.thread = Some(title.into());
                }
                "--ask" if inline.is_some() => {
                    return Err("--ask is a flag. Pass the question as the message.".into());
                }
                "--ask" => ask = true,
                "--timeout" => {
                    let secs = value("--timeout")?
                        .parse::<u64>()
                        .ok()
                        .filter(|&secs| secs > 0)
                        .ok_or("--timeout must be a positive number of seconds")?;
                    timeout = Some(Duration::from_secs(secs));
                }
                "-h" | "--help" => a.cmd = "help".into(),
                _ if a.cmd.is_empty() => a.cmd = arg,
                _ => a.words.push(arg),
            }
        }
        if a.cmd != "help" {
            if a.thread.is_some() && !matches!(a.cmd.as_str(), "telegram" | "email" | "popup") {
                return Err("--thread is only supported with telegram, email, and popup".into());
            }
            if (ask || timeout.is_some()) && a.cmd != "telegram" {
                return Err("--ask and --timeout are only supported with telegram".into());
            }
            if timeout.is_some() && !ask {
                return Err("--timeout requires --ask".into());
            }
            a.question_timeout = ask.then(|| timeout.unwrap_or(DEFAULT_REPLY_TIMEOUT));
        }
        Ok(a)
    }

    // Positional words joined, or stdin when none given (or "-").
    fn message(&self) -> Result<String> {
        let mut msg = self.words.join(" ");
        if (msg.is_empty() || msg == "-") && !io::stdin().is_terminal() {
            msg.clear();
            io::stdin().read_to_string(&mut msg).map_err(|e| e.to_string())?;
        }
        let msg = msg.trim().to_string();
        if msg.is_empty() || msg == "-" {
            if self.question_timeout.is_some() {
                return Err("no Telegram question given".into());
            }
            if !self.attachments.is_empty() {
                return Ok(String::new());
            }
            return Err(format!("no message given\n\n{USAGE}"));
        }
        Ok(msg)
    }
}

fn split_list(s: &str) -> Vec<String> {
    s.split(',').map(str::trim).filter(|s| !s.is_empty()).map(String::from).collect()
}

struct AttachedFile {
    name: String,
    bytes: Vec<u8>,
    media_type: mime_guess::Mime,
}

impl AttachedFile {
    fn read(path: &Path) -> Result<Self> {
        let error = |e: io::Error| format!("cannot read attachment {}: {e}", path.display());
        if !path.metadata().map_err(error)?.is_file() {
            return Err(format!("attachment {} is not a regular file", path.display()));
        }
        let name = path.file_name().ok_or_else(|| format!("attachment {} has no filename", path.display()))?;
        let bytes = std::fs::read(path).map_err(error)?;
        let media_type = mime_guess::from_path(path).first_or_octet_stream();
        Ok(Self { name: name.to_string_lossy().into_owned(), bytes, media_type })
    }
}

fn message_or_filename<'a>(msg: &'a str, files: &'a [AttachedFile]) -> &'a str {
    if msg.is_empty() {
        files.first().map_or(msg, |file| file.name.as_str())
    } else {
        msg
    }
}

// ---------- config ----------

struct Config {
    path: PathBuf,
    values: BTreeMap<String, String>,
}

fn home() -> PathBuf {
    std::env::home_dir().unwrap_or_else(|| PathBuf::from("."))
}

fn app_dir() -> PathBuf {
    home().join(".notifyme")
}

impl Config {
    fn load() -> Result<Config> {
        let path = std::env::var_os("NOTIFYME_CONFIG").map(PathBuf::from).unwrap_or_else(|| app_dir().join("config"));
        let mut values = BTreeMap::new();
        if let Ok(text) = std::fs::read_to_string(&path) {
            for line in text.lines() {
                let line = line.trim();
                if line.is_empty() || line.starts_with('#') {
                    continue;
                }
                if let Some((k, v)) = line.split_once('=') {
                    let v = v.trim();
                    let v = match (v.chars().next(), v.chars().last()) {
                        (Some(q @ ('"' | '\'')), Some(e)) if q == e && v.len() >= 2 => &v[1..v.len() - 1],
                        _ => v,
                    };
                    values.insert(k.trim().to_string(), v.to_string());
                }
            }
        }
        Ok(Config { path, values })
    }

    // NOTIFYME_<KEY> env vars override the file.
    fn get(&self, key: &str) -> Option<String> {
        std::env::var(format!("NOTIFYME_{key}"))
            .ok()
            .or_else(|| self.values.get(key).cloned())
            .filter(|v| !v.trim().is_empty())
    }

    fn need(&self, key: &str) -> Result<String> {
        self.get(key).ok_or_else(|| format!("{key} is not set in {} (run `notifyme install`)", self.path.display()))
    }

    fn set(&mut self, key: &str, value: &str) {
        self.values.insert(key.to_string(), value.to_string());
    }

    fn save(&self) -> Result<()> {
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        let mut out = String::from("# notifyme config. Env vars NOTIFYME_<KEY> override these values.\n");
        let known = KEYS.iter().map(|k| k.to_string());
        let extra = self.values.keys().filter(|k| !KEYS.contains(&k.as_str())).cloned();
        for k in known.chain(extra) {
            if let Some(v) = self.values.get(&k) {
                out.push_str(&format!("{k}={v}\n"));
            }
        }
        std::fs::write(&self.path, out).map_err(|e| format!("cannot write {}: {e}", self.path.display()))
    }
}

// ---------- email ----------

fn send_email(cfg: &Config, msg: &str, to: &[String], subject: &str, files: &[AttachedFile]) -> Result<()> {
    let host = cfg.need("SMTP_HOST")?;
    let port: u16 = match cfg.get("SMTP_PORT") {
        Some(p) => p.parse().map_err(|_| format!("invalid SMTP_PORT '{p}'"))?,
        None => 465,
    };
    let security = cfg.get("SMTP_SECURITY").unwrap_or_else(|| if port == 465 { "tls" } else { "starttls" }.into());
    let username = cfg.get("SMTP_USERNAME");
    let from_addr = cfg.get("SMTP_FROM").or_else(|| username.clone()).ok_or("SMTP_FROM is not set (run `notifyme install`)")?;
    let from = match cfg.get("SMTP_FROM_NAME") {
        Some(name) => format!("{name} <{from_addr}>"),
        None => from_addr,
    };
    let recipients = if to.is_empty() { split_list(&cfg.need("EMAIL_TO")?) } else { to.to_vec() };

    let mut builder = Message::builder()
        .from(from.parse::<Mailbox>().map_err(|e| format!("invalid from address '{from}': {e}"))?)
        .subject(subject.to_owned());
    for r in &recipients {
        builder = builder.to(r.parse::<Mailbox>().map_err(|e| format!("invalid address '{r}': {e}"))?);
    }
    let email = if files.is_empty() {
        builder.header(ContentType::TEXT_PLAIN).body(msg.to_string())
    } else {
        let mut body = MultiPart::mixed().singlepart(SinglePart::plain(msg.to_string()));
        for file in files {
            let content_type = ContentType::parse(file.media_type.as_ref()).map_err(|e| e.to_string())?;
            body = body.singlepart(Attachment::new(file.name.clone()).body(file.bytes.clone(), content_type));
        }
        builder.multipart(body)
    }.map_err(|e| e.to_string())?;

    let tls = || TlsParameters::new(host.clone()).map_err(|e| e.to_string());
    let mut transport = SmtpTransport::builder_dangerous(&host).port(port).timeout(Some(Duration::from_secs(30)));
    transport = match security.to_lowercase().as_str() {
        "tls" | "ssl" => transport.tls(Tls::Wrapper(tls()?)),
        "starttls" => transport.tls(Tls::Required(tls()?)),
        "none" => transport,
        s => return Err(format!("invalid SMTP_SECURITY '{s}' (use tls, starttls or none)")),
    };
    if let Some(user) = username {
        transport = transport.credentials(Credentials::new(user, cfg.get("SMTP_PASSWORD").unwrap_or_default()));
    }
    transport.build().send(&email).map_err(|e| format!("email failed: {e}"))?;
    Ok(())
}

fn default_subject(msg: &str) -> String {
    let line = msg.lines().next().unwrap_or("").trim();
    if line.chars().count() > 78 { format!("{}...", line.chars().take(75).collect::<String>()) } else { line.to_string() }
}

// ---------- popup ----------

// Desktop notification via the OS's own notifier; text is passed as env/args, never spliced into scripts.
fn send_popup(msg: &str, title: Option<&str>) -> Result<()> {
    let title = title.unwrap_or("notifyme");
    let mut cmd = if cfg!(windows) {
        // Windows PowerShell 5.1 (not pwsh) can load the WinRT toast APIs; shows under PowerShell's app id.
        let script = r"$ErrorActionPreference='Stop'
[Windows.UI.Notifications.ToastNotificationManager, Windows.UI.Notifications, ContentType=WindowsRuntime] | Out-Null
$t=[Windows.UI.Notifications.ToastNotificationManager]::GetTemplateContent([Windows.UI.Notifications.ToastTemplateType]::ToastText02)
$x=$t.GetElementsByTagName('text')
$x.Item(0).AppendChild($t.CreateTextNode($env:NM_POPUP_TITLE)) | Out-Null
$x.Item(1).AppendChild($t.CreateTextNode($env:NM_POPUP_BODY)) | Out-Null
$n=[Windows.UI.Notifications.ToastNotificationManager]::CreateToastNotifier('{1AC14E77-02E7-4E5D-B744-2EB1AE5198B7}\WindowsPowerShell\v1.0\powershell.exe')
$n.Show([Windows.UI.Notifications.ToastNotification]::new($t))";
        let mut c = std::process::Command::new("powershell");
        c.args(["-NoProfile", "-NonInteractive", "-Command", script]).env("NM_POPUP_TITLE", title).env("NM_POPUP_BODY", msg);
        c
    } else if cfg!(target_os = "macos") {
        let mut c = std::process::Command::new("osascript");
        c.args(["-e", "on run argv", "-e", "display notification (item 1 of argv) with title (item 2 of argv)", "-e", "end run", msg, title]);
        c
    } else {
        let mut c = std::process::Command::new("notify-send");
        c.args([title, msg]);
        c
    };
    let out = cmd.output().map_err(|e| format!("popup failed: {e}"))?;
    if !out.status.success() {
        return Err(format!("popup failed: {}", String::from_utf8_lossy(&out.stderr).trim()));
    }
    Ok(())
}

// ---------- install ----------

fn ask(prompt: &str) -> String {
    print!("{prompt}");
    io::stdout().flush().ok();
    let mut line = String::new();
    // Stop on closed input rather than silently accepting every default.
    if io::stdin().read_line(&mut line).unwrap_or(0) == 0 {
        eprintln!("\nnotifyme: input closed, install aborted");
        std::process::exit(1);
    }
    line.trim().to_string()
}

fn ask_yn(prompt: &str, default: bool) -> bool {
    let a = ask(&format!("{prompt} [{}] ", if default { "Y/n" } else { "y/N" })).to_lowercase();
    if a.is_empty() { default } else { a.starts_with('y') }
}

// Prompts for a key only if it is missing.
fn fill(cfg: &mut Config, key: &str, label: &str, default: Option<String>) {
    if cfg.get(key).is_some() {
        return;
    }
    let hint = default.as_deref().map(|d| format!(" [{d}]")).unwrap_or_default();
    let v = ask(&format!("  {label}{hint}: "));
    let v = if v.is_empty() { default.unwrap_or_default() } else { v };
    cfg.set(key, &v);
}

fn fill_secret(cfg: &mut Config, key: &str, label: &str) {
    if cfg.get(key).is_some() {
        return;
    }
    let prompt = format!("  {label}: ");
    let v = rpassword::prompt_password(&prompt).unwrap_or_else(|_| ask(&prompt));
    cfg.set(key, v.trim());
}

fn install(cfg: &mut Config) -> Result<()> {
    println!("notifyme install (config: {})\n", cfg.path.display());

    let email_ready = |c: &Config| c.get("SMTP_HOST").is_some() && c.get("EMAIL_TO").is_some();
    if !email_ready(cfg) && ask_yn("Set up email (SMTP)?", true) {
        fill(cfg, "SMTP_HOST", "SMTP host", None);
        fill(cfg, "SMTP_PORT", "SMTP port (465 = TLS, 587 = STARTTLS)", Some("465".into()));
        fill(cfg, "SMTP_USERNAME", "SMTP username", None);
        fill_secret(cfg, "SMTP_PASSWORD", "SMTP password");
        fill(cfg, "SMTP_FROM", "From address", cfg.get("SMTP_USERNAME"));
        fill(cfg, "SMTP_FROM_NAME", "From name", Some("notifyme".into()));
        fill(cfg, "EMAIL_TO", "Default recipient email", cfg.get("SMTP_FROM"));
        cfg.save()?;
    }

    let tg_ready = |c: &Config| c.get("TELEGRAM_BOT_API_KEY").is_some() && c.get("TELEGRAM_TO").is_some();
    if !tg_ready(cfg) && ask_yn("Set up Telegram?", true) {
        fill(cfg, "TELEGRAM_BOT_API_KEY", "Bot token (create a bot with @BotFather)", None);
        cfg.save()?;
        if cfg.get("TELEGRAM_TO").is_none() {
            match telegram::detect_chat(&cfg.need("TELEGRAM_BOT_API_KEY")?) {
                Ok(chat) => cfg.set("TELEGRAM_TO", &chat),
                Err(e) => println!("  {e}"),
            }
            cfg.save()?;
        }
    }

    if cfg.get("POPUP_ALWAYS").is_none() {
        let always = ask_yn("Also show a desktop popup for every email/telegram notification?", false);
        cfg.set("POPUP_ALWAYS", if always { "true" } else { "false" });
        cfg.save()?;
    }

    for (cmd, ready) in [("email", email_ready(cfg)), ("telegram", tg_ready(cfg)), ("popup", true)] {
        if ready && ask_yn(&format!("Send a test {cmd}?"), true) {
            let r = send(cfg, cmd, "notifyme is set up", &[], None, &[], None);
            println!("  {}", r.map(|_| "sent".to_string()).unwrap_or_else(|e| e));
        }
    }

    install_path()?;
    install_skills()?;

    println!("\nFor other agents, add this to their AGENTS.md:\n\n{AGENTS_MD}");
    println!("Done. Edit {} to change settings.", cfg.path.display());
    Ok(())
}

fn exe_name() -> String {
    format!("notifyme{}", std::env::consts::EXE_SUFFIX)
}

fn which() -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?).map(|d| d.join(exe_name())).find(|p| p.is_file())
}

fn same_file(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

// Copies via a temp file so an existing (possibly running) target is replaced, not truncated.
fn copy_exe(from: &Path, to: &Path) -> Result<()> {
    let tmp = to.with_extension("new");
    std::fs::copy(from, &tmp).map_err(|e| format!("cannot copy to {}: {e}", tmp.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755)).map_err(|e| e.to_string())?;
    }
    std::fs::rename(&tmp, to).map_err(|e| format!("cannot replace {}: {e}", to.display()))
}

fn install_path() -> Result<()> {
    let current = std::env::current_exe().map_err(|e| e.to_string())?;
    let bin = app_dir().join("bin");
    let target = bin.join(exe_name());
    if let Some(found) = which() {
        if same_file(&found, &target) && !same_file(&current, &target) {
            if ask_yn(&format!("Update {} with this version?", target.display()), true) {
                copy_exe(&current, &target)?;
            }
        } else {
            println!("Already on PATH: {}", found.display());
        }
        return Ok(());
    }
    if !ask_yn(&format!("Copy notifyme to {} and add it to your PATH?", bin.display()), true) {
        return Ok(());
    }
    std::fs::create_dir_all(&bin).map_err(|e| e.to_string())?;
    if !same_file(&current, &target) {
        copy_exe(&current, &target)?;
    }
    match add_to_path(&bin) {
        Ok(done) => println!("  {done}. Open a new terminal to use `notifyme`."),
        Err(e) => println!("  Could not update PATH ({e}); add {} to it manually.", bin.display()),
    }
    Ok(())
}

#[cfg(windows)]
fn add_to_path(bin: &Path) -> Result<String> {
    let dir = bin.display().to_string().replace('\'', "''");
    let script = format!(
        "$p=[Environment]::GetEnvironmentVariable('Path','User'); if (-not $p) {{ $p='' }}; \
         if (($p -split ';') -notcontains '{dir}') {{ [Environment]::SetEnvironmentVariable('Path', (($p.TrimEnd(';') + ';{dir}').TrimStart(';')), 'User') }}"
    );
    let status = std::process::Command::new("powershell")
        .args(["-NoProfile", "-Command", &script])
        .status()
        .map_err(|e| e.to_string())?;
    if !status.success() {
        return Err("powershell failed".into());
    }
    Ok("Added to your user PATH".into())
}

// Adds an export line to the profiles of the user's shells (fish gets a conf.d file).
#[cfg(not(windows))]
fn add_to_path(bin: &Path) -> Result<String> {
    let h = home();
    let shell = std::env::var("SHELL").unwrap_or_default();
    if shell.ends_with("fish") {
        let file = h.join(".config").join("fish").join("conf.d").join("notifyme.fish");
        std::fs::create_dir_all(file.parent().unwrap()).map_err(|e| e.to_string())?;
        std::fs::write(&file, format!("fish_add_path -g {:?}\n", bin.display().to_string())).map_err(|e| e.to_string())?;
        return Ok(format!("Wrote {}", file.display()));
    }
    let dir = match bin.strip_prefix(&h) {
        Ok(rel) => format!("$HOME/{}", rel.display()),
        Err(_) => bin.display().to_string(),
    };
    let line = format!("export PATH=\"{dir}:$PATH\"\n");
    let mut files: Vec<PathBuf> =
        [".zshrc", ".bashrc", ".bash_profile", ".profile"].iter().map(|f| h.join(f)).filter(|f| f.is_file()).collect();
    let own_rc = h.join(if shell.ends_with("zsh") { ".zshrc" } else if shell.ends_with("bash") { ".bashrc" } else { ".profile" });
    if !files.contains(&own_rc) {
        files.push(own_rc);
    }
    for f in &files {
        upsert_block(f, "# notifyme", "# /notifyme", &line)?;
    }
    Ok(format!("Added to {}", files.iter().map(|f| f.display().to_string()).collect::<Vec<_>>().join(", ")))
}

// Inserts or replaces a marked block in a text file, leaving the rest untouched.
fn upsert_block(path: &Path, start: &str, end: &str, body: &str) -> Result<()> {
    let block = format!("{start}\n{body}{end}\n");
    let text = std::fs::read_to_string(path).unwrap_or_default();
    let out = match (text.find(start), text.find(end)) {
        (Some(s), Some(e)) if e > s => format!("{}{block}{}", &text[..s], text[e + end.len()..].trim_start_matches(['\r', '\n'])),
        _ if text.is_empty() => block,
        _ => format!("{}\n\n{block}", text.trim_end()),
    };
    std::fs::write(path, out).map_err(|e| format!("cannot write {}: {e}", path.display()))
}

fn install_skills() -> Result<()> {
    let h = home();
    // (agent, its config dir, file to write, is a skill)
    let targets = [
        ("Claude Code", h.join(".claude"), h.join(".claude").join("skills").join("notifyme").join("SKILL.md"), true),
        ("Codex", h.join(".codex"), h.join(".codex").join("skills").join("notifyme").join("SKILL.md"), true),
        ("Gemini CLI", h.join(".gemini"), h.join(".gemini").join("GEMINI.md"), false),
    ];
    for (agent, dir, file, skill) in targets {
        if !dir.is_dir() || !ask_yn(&format!("Install for {agent} ({})?", file.display()), true) {
            continue;
        }
        if skill {
            std::fs::create_dir_all(file.parent().unwrap()).map_err(|e| e.to_string())?;
            std::fs::write(&file, SKILL_MD).map_err(|e| e.to_string())?;
        } else {
            upsert_block(&file, "<!-- notifyme -->", "<!-- /notifyme -->", AGENTS_MD)?;
        }
        println!("  wrote {}", file.display());
    }
    Ok(())
}

#[cfg(test)]
mod args_tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Args> {
        Args::parse(args.iter().map(|arg| arg.to_string()))
    }

    #[test]
    fn parses_question_mode_and_timeout() {
        let normal = parse(&["telegram", "status"]).unwrap();
        assert_eq!(normal.question_timeout, None);

        let question = parse(&["telegram", "--ask", "Ready?"]).unwrap();
        assert_eq!(question.question_timeout, Some(Duration::from_secs(3600)));
        assert_eq!(question.message().unwrap(), "Ready?");

        let custom = parse(&["telegram", "Ready?", "--ask", "--timeout=90"]).unwrap();
        assert_eq!(custom.question_timeout, Some(Duration::from_secs(90)));
    }

    #[test]
    fn rejects_invalid_question_flags() {
        for (args, reason) in [
            (&["email", "--ask"][..], "only supported with telegram"),
            (&["telegram", "--timeout", "90"], "requires --ask"),
            (&["telegram", "--ask", "--timeout", "0"], "positive number of seconds"),
            (&["telegram", "--ask", "--timeout", "-1"], "positive number of seconds"),
            (&["telegram", "--ask", "--timeout"], "needs a value"),
            (&["telegram", "--ask=Ready?"], "Pass the question as the message"),
        ] {
            assert!(matches!(parse(args), Err(error) if error.contains(reason)), "{args:?}");
        }
    }

    #[test]
    fn parses_thread_for_each_notification_channel() {
        for channel in ["telegram", "email", "popup"] {
            let args = parse(&[channel, "--thread", " Task XYZ ", "Done"]).unwrap();
            assert_eq!(args.thread.as_deref(), Some("Task XYZ"));
            assert_eq!(args.message().unwrap(), "Done");
        }
        let question = parse(&["telegram", "--thread=Task XYZ", "--ask", "Ready?"]).unwrap();
        assert_eq!(question.thread.as_deref(), Some("Task XYZ"));
        assert_eq!(question.question_timeout, Some(DEFAULT_REPLY_TIMEOUT));
    }

    #[test]
    fn rejects_invalid_thread_flags() {
        let overlong = "é".repeat(129);
        for args in [
            &["telegram", "--thread"][..],
            &["telegram", "--thread", "--ask", "Ready?"],
            &["telegram", "--thread=", "Done"],
            &["email", "--thread", "Line\nbreak", "Done"],
            &["popup", "--thread", &overlong, "Done"],
            &["config", "--thread", "Task XYZ"],
            &["telegram", "--thread=One", "--thread=Two", "Done"],
        ] {
            assert!(matches!(parse(args), Err(error) if error.contains("--thread")), "{args:?}");
        }
    }

    #[test]
    fn formats_email_subjects_and_popup_messages() {
        assert_eq!(notification_text(Some("Task XYZ"), "Build finished"), "Task XYZ: Build finished");
        assert_eq!(notification_text(Some("Task XYZ"), ""), "Task XYZ");
        assert_eq!(notification_text(None, "Build finished"), "Build finished");
    }
}
