# NotifyMe

**Get a ping when something finishes. Send yourself a file. Ask a question and get the answer back in your terminal.**

NotifyMe is a small command-line tool for Windows, macOS, and Linux. Use Telegram to reach your phone, email to send a report, or a desktop popup when you're at your computer. It runs locally, with no NotifyMe account or server to set up.

```sh
notifyme popup "The download is finished."
notifyme telegram "Here's the screenshot" --attach "booking confirmation.png"
notifyme telegram --ask "Which photo should I print, beach or mountains?"
```

[Quick start](#quick-start) · [Set up a channel](#set-up-a-channel) · [Everyday examples](#everyday-examples) · [Scripting](#scripting) · [Configuration](#configuration)

## Quick start

1. Install Rust, which includes Cargo, the tool used to build NotifyMe. On Windows, follow the installer's prompts for the C++ build tools if needed. [Rust installation guide](https://rust-lang.org/tools/install/)
2. Clone this repo and run the setup wizard in a terminal. If you don't have Git, use **Code → Download ZIP** on GitHub, extract the folder, and run the last command from inside it.

   ```sh
   git clone https://github.com/dankrusi/notifyme.git
   cd notifyme
   cargo run --release --locked -- install
   ```

3. For the quickest first run, skip Telegram and email and accept the offer to add `notifyme` to your PATH. Open a new terminal and try this:

   ```sh
   notifyme popup "NotifyMe is ready!"
   ```

The popup needs no login. You can run `notifyme install` later to add Telegram or email. The wizard keeps settings you've already entered.

## Set up a channel

### Desktop popup

Use a popup when you just need a heads-up on the computer you're using.

```sh
notifyme popup "The file export finished." --subject "All done"
```

NotifyMe uses a Windows toast, macOS Notification Center, or `notify-send` on Linux. On a Linux desktop without `notify-send`, install your distribution's notification tool. On Debian and Ubuntu it's typically in `libnotify-bin`.

### Telegram

Use Telegram when you're away from your computer or want a message you can reply to.

1. In Telegram, open **@BotFather**, send `/newbot`, and follow the prompts. Keep the bot token private. [Official Telegram bot setup guide](https://core.telegram.org/bots/tutorial)
2. Run `notifyme install`, choose Telegram, and paste the token when asked.
3. When NotifyMe asks you to message your bot, open the chat with **your new bot**, tap **Start** or send it a message, then press Enter in your terminal. NotifyMe uses that chat as the default destination.

```sh
notifyme telegram "Hello from my computer!"
```

### Email

Use email for a report you want to keep or share. Run `notifyme install`, choose email, and enter the outgoing mail (SMTP) settings from your email provider. You'll need the server, port, login or app password if required, and the address that should receive messages by default.

```sh
notifyme email "This is my first NotifyMe email." --subject "Hello from my computer"
```

## Everyday examples

### Send a screenshot to your phone

```sh
notifyme telegram "Here's the booking screenshot" --attach "booking confirmation.png"
```

Quote filenames with spaces. NotifyMe tries to show JPG, JPEG, PNG, and WebP files inline, based on the file extension, regardless of case. Other files, or images that exceed Telegram's photo limits, arrive as downloads. [Telegram photo limits](https://core.telegram.org/bots/api#sendphoto)

### Email a few files together

```sh
notifyme email "Here are the November receipts." --subject "November expenses" --attach "receipts.pdf" --attach "expenses.csv"
```

Repeat `--attach` once per file. Email includes them all in one message. Telegram sends them separately, with a short message as the first file's caption. To send only a file, leave out the message:

```sh
notifyme telegram --attach "dinner recipe.pdf"
```

### Send to someone other than yourself

```sh
notifyme email "Here's the shared grocery list." --to "alex@example.com,sam@example.com" --attach "groceries.txt"
```

`--to` overrides your default destination. For email, give one address or a comma-separated list. For Telegram, give a chat ID the bot can access, not a phone number.

### Keep task updates together

```sh
notifyme telegram --thread "Task XYZ" "Build started"
notifyme telegram --thread "Task XYZ" "Build finished" --attach "build.log"
notifyme telegram --thread "Task XYZ" --ask "Deploy this build?"
notifyme email --thread "Task XYZ" "Build finished"
notifyme popup --thread "Task XYZ" "Build finished"
```

For a private Telegram chat, turn on **Threaded Mode** in the BotFather Mini App under **My Bots → your bot → Bot Settings → Thread Settings**. In a Telegram supergroup, enable **Topics** and give the bot permission to manage topics.

NotifyMe creates the topic the first time and reuses it for the same name, bot, and chat. It stores the topic IDs in `~/.notifyme/telegram-threads.json`. That file is local to this machine, so NotifyMe doesn't automatically find topics created manually or on another machine. Messages, questions, and attachments all go to the named topic.

Email subjects and desktop notification text get a prefix such as `Task XYZ: Build finished`. If you supply `--subject` for email, NotifyMe prefixes that subject instead. The email body and popup title stay unchanged. Mirrored desktop notifications also get the prefix.

### Ask a question and wait for a reply

```sh
notifyme telegram --ask "Which photo should I print, beach or mountains?" --timeout 300
```

In Telegram, **reply directly to the question** with text. If you reply `mountains`, the command prints `mountains` and exits. The command above waits five minutes. Without `--timeout`, it waits **60 minutes**. Timeout values are in seconds.

Question mode works in one private chat or group. In a group, any member who can reply can answer. Attachments sent with `--ask` appear before the question. Use a bot without a webhook, and run only one question at a time per bot. Other apps that poll the same bot can consume its replies. [How Telegram delivers bot updates](https://core.telegram.org/bots/api#getting-updates)

## Scripting

### Tell me when a backup finishes

In Bash or Zsh, use `&&` so the ping only goes out if the backup succeeds.

```bash
tar -czf photos-backup.tar.gz photos && notifyme telegram "The photo backup finished."
```

To send a text file as the message instead of an attachment, pipe it into NotifyMe. For example, in PowerShell:

```powershell
Get-Content -Raw "backup-summary.txt" | notifyme email --subject "Backup summary"
```

### Use an answer in a PowerShell script

```powershell
$reply = notifyme telegram --ask "Which folder should I back up next?" --timeout 300
if ($LASTEXITCODE -ne 0) {
    Write-Error "No Telegram reply received. Check the NotifyMe error above."
    exit 1
}
Write-Output "Folder requested: $reply"
```

One-way notifications print `sent` on success. Question mode prints only the reply to stdout, with progress and errors on stderr. Timeouts and other errors exit with code `1`.

## Use with coding agents

The setup wizard offers to install instructions for Claude Code, Codex, and Gemini CLI if it detects them. For another agent, point it at the [NotifyMe instructions](AGENTS.md) and make sure it can run the installed executable.

Try asking your agent:

- “Notify me on Telegram when the backup is finished.”
- “Email me the report as a PDF attachment.”
- “Use NotifyMe's `telegram --ask` to ask which version I want. Wait for my reply before continuing.”

The same commands work without an agent.

## Configuration

Run `notifyme config` to print the path to your settings. The default is `~/.notifyme/config`, with one `KEY=value` per line. Use the setup wizard to write this file, or edit it directly. Keep it out of version control because it can contain credentials.

| Setting | What it controls |
| --- | --- |
| `TELEGRAM_BOT_API_KEY` | Your bot token from BotFather. |
| `TELEGRAM_TO` | Default Telegram chat ID. |
| `EMAIL_TO` | Default email recipient or comma-separated list. |
| `SMTP_HOST`, `SMTP_PORT` | Your outgoing mail server and port. The default port is `465`. |
| `SMTP_SECURITY` | `tls` (default on port 465), `starttls` (default otherwise), or `none`. |
| `SMTP_USERNAME`, `SMTP_PASSWORD` | Mail server credentials, if required. |
| `SMTP_FROM`, `SMTP_FROM_NAME` | Sender address and optional display name. The address defaults to the SMTP username. |
| `POPUP_ALWAYS` | Set to `true` to also show a local popup when sending Telegram messages or email. |

For scripts or CI, set `NOTIFYME_CONFIG` to use another config file. Environment variables prefixed with `NOTIFYME_` override individual settings. For example, `NOTIFYME_EMAIL_TO` overrides `EMAIL_TO`.

## Troubleshooting

- **`notifyme` isn't recognized.** Open a new terminal after accepting the PATH setup. You can also run commands from the source folder with `cargo run --release --locked --`, for example `cargo run --release --locked -- popup "It works"`.
- **Telegram setup can't find my chat.** Send a message to the new bot, not BotFather, before pressing Enter in the wizard. Then try a one-way Telegram message before using `--ask`.
- **Telegram got the question but the command is still waiting.** Use Telegram's **Reply** action on the question itself and send text. A new standalone message won't count as the answer.
- **Email sign-in fails.** Check your provider's SMTP port and encryption settings, and use an app password or SMTP credential if your provider requires one.

Run `notifyme --help` for the full command list.

## Build and test

```sh
cargo build --release --locked
cargo test --release --locked
```

## License

[BSD 3-Clause](LICENSE)
