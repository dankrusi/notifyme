# notifyme

Tiny CLI for LLM agents (and humans) to send a notification by Telegram, email or desktop popup.

```
notifyme telegram "Build finished"            # to your phone
notifyme email "Report ready" --subject "CI"  # to your inbox
notifyme email "Hi" --to someone@example.com  # to others (comma-separate for several)
notifyme popup "Tests pass"                   # desktop notification on this machine
echo "long output" | notifyme telegram        # message from stdin
notifyme install                              # credentials, PATH, agent skills
```

Prints `sent` and exits 0 on success; errors go to stderr with exit 1.

`popup` uses the OS notifier: a toast on Windows, Notification Center on macOS
(`osascript`), `notify-send` on Linux (install `libnotify-bin` if missing).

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
say "notify me when done" (Telegram) or "email me the summary" (email).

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

## Agents Instructions

```
## Notifications
When the user says "notify me"/"ping me"/"let me know" (e.g. "notify me when done"), run `notifyme telegram "short result"` at the end of the task , e.g. "notify me when done" means send a short summary when the task is finished.

For "email me", run `notifyme email "message" [--subject "..."]`; for "popup", run `notifyme popup "message"`. Use `--to` for someone else.

Examples:
- "notify me" / "ping me" / "let me know" (no channel named): `notifyme telegram "message"`
- "email me": `notifyme email "message" [--subject "..."]`
- "popup" / "desktop notification": `notifyme popup "message" [--subject "title"]`
- Someone else: add `--to` (email address or Telegram chat id).

For long-running tasks (>10min), do a notification anyways. If there are blocking issues or unanswered questions that are forgotten, also send a notification.
```

## License

BSD 3-Clause, see [LICENSE](LICENSE).
