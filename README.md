# notifyme

Tiny CLI for LLM agents (and humans) to send a notification by Telegram, email or desktop popup.

```
notifyme telegram "Build finished"            # to your phone
notifyme telegram --ask "Ship this build?"    # wait up to 60 minutes for a reply
notifyme telegram "Screenshot" --attach "artifacts/build preview.png"
notifyme email "Report ready" --subject "CI"  # to your inbox
notifyme email "Report ready" --attach report.pdf --attach results.csv
notifyme email "Hi" --to someone@example.com  # to others (comma-separate for several)
notifyme popup "Tests pass"                   # desktop notification on this machine
echo "long output" | notifyme telegram        # message from stdin
notifyme install                              # credentials, PATH, agent skills
```

One-way notifications print `sent` and exit 0 on success. Errors go to stderr
with exit 1.

Use `--attach FILE` once per local file with Telegram or email. Quote paths with
spaces. You can omit the message to send just the attachments. Telegram attempts
to show `.jpg`, `.jpeg`, `.png`, and `.webp` files inline as photos, using the
extension regardless of case. Other files and images that exceed Telegram's
[photo limits](https://core.telegram.org/bots/api#sendphoto) are sent as
downloadable documents. A short message appears as the first file's caption.
A longer message is sent separately. Email sends all attachments in one message.

`popup` uses the OS notifier: a toast on Windows, Notification Center on macOS
(`osascript`), `notify-send` on Linux (install `libnotify-bin` if missing).

## Ask a question on Telegram

```
notifyme telegram --ask "Which build should I deploy?"
notifyme telegram --ask "Which build should I deploy?" --timeout 90
```

In Telegram, reply directly to the bot's question with text. The command prints
only the reply to stdout and exits 0, so scripts can capture the answer. It
waits for 60 minutes after sending unless you set `--timeout SECONDS`.
If no matching reply arrives, it prints an error to stderr and exits 1.

Question mode uses one private chat or group, selected with `--to CHAT_ID` or
`TELEGRAM_TO`. In a group, any member who can reply can answer. Optional
attachments are sent separately before the question.

Use a bot that receives message updates and has no webhook. Run one
`--ask` at a time per bot, and don't run it alongside another application
that polls that bot. Telegram's update queue is shared across the bot's chats.

## Install

Works on Windows, macOS and Linux:

```
cargo run --release -- install
```

`install` asks only for missing settings, finds your Telegram chat id automatically
(just message your bot when prompted), and offers to copy itself to `~/.notifyme/bin`
and put that on your PATH (user PATH on Windows; your shell profile on macOS/Linux:
`.zshrc`, `.bashrc`, `.bash_profile`, `.profile`, or a fish `conf.d` file). If
`notifyme` is already on PATH (e.g. via `cargo install --path .`) that step is skipped.

It then installs the agent instructions for any detected agents:

- Claude Code: `~/.claude/skills/notifyme/SKILL.md`
- Codex: `~/.codex/skills/notifyme/SKILL.md`
- Gemini CLI: block in `~/.gemini/GEMINI.md`

For anything else, paste [AGENTS.md](AGENTS.md) into its instructions. Then you can just
say "notify me when done" (Telegram), "send me the screenshot on Telegram",
or "email me the report as an attachment".

For global defaults, use `~/.codex/AGENTS.md` for Codex and
`~/.claude/CLAUDE.md` for Claude Code.

## Config

`~/.notifyme/config`, one `KEY=value` per line (or the file in `NOTIFYME_CONFIG`). Any key can be overridden by an
env var `NOTIFYME_<KEY>`.

| Key | |
|---|---|
| `TELEGRAM_BOT_API_KEY` | bot token from @BotFather |
| `TELEGRAM_TO` | default chat id (bots can't message phone numbers) |
| `EMAIL_TO` | default recipient(s) |
| `SMTP_HOST`, `SMTP_PORT` | port defaults to 465 |
| `SMTP_SECURITY` | `tls` (default on 465), `starttls` (default otherwise), `none` |
| `SMTP_USERNAME`, `SMTP_PASSWORD` | |
| `SMTP_FROM`, `SMTP_FROM_NAME` | from defaults to the username |
| `POPUP_ALWAYS` | `true` to also show a desktop popup for every email/telegram send |

## Agent instructions

```
## Notifications
When the user says "notify me"/"ping me"/"let me know" (e.g. "notify me when done"), run `notifyme telegram "short result"` at the end of the task , e.g. "notify me when done" means send a short summary when the task is finished.

For "email me", run `notifyme email "message" [--subject "..."]`; for "popup", run `notifyme popup "message"`. Use `--to` for someone else.

To send an image or other local file with Telegram or email, add
`--attach "path/to/file"` once per file. Telegram shows supported JPG, PNG, and
WebP attachments inline and sends other files as downloads.

When the user asks you to ask them a question on Telegram and wait for an answer,
use `notifyme telegram --ask "question"`. Wait for the direct text reply on stdout
before continuing. The default wait is 60 minutes. Use `--timeout SECONDS` to
override it, and don't treat a timeout as an answer.

Examples:
- "notify me" / "ping me" / "let me know" (no channel named): `notifyme telegram "message"`
- "ask me on Telegram": `notifyme telegram --ask "Which build should I deploy?"`
- "email me": `notifyme email "message" [--subject "..."]`
- "send me the screenshot on Telegram": `notifyme telegram "Screenshot" --attach "path/to/screenshot.png"`
- "email me the report": `notifyme email "Report ready" --attach "path/to/report.pdf"`
- "popup" / "desktop notification": `notifyme popup "message" [--subject "title"]`
- Someone else: add `--to` (email address or Telegram chat id).

For long-running tasks (>10min), do a notification anyways. If there are blocking issues or unanswered questions that are forgotten, also send a notification.
```

## License

BSD 3-Clause, see [LICENSE](LICENSE).
