---
name: notifyme
description: Notify the user on their phone (Telegram), by email, or with a desktop popup using the `notifyme` CLI. Use when the user asks for a notification or to send a local file by Telegram or email.
---

- "notify me" / "ping me" / "let me know" (no channel named): `notifyme telegram "message"`
- "email me": `notifyme email "message" [--subject "..."]`
- "send me the screenshot on Telegram": `notifyme telegram "Screenshot" --attach "path/to/screenshot.png"`
- "email me the report": `notifyme email "Report ready" --attach "path/to/report.pdf"`
- "popup" / "desktop notification": `notifyme popup "message" [--subject "title"]`
- Someone else: add `--to` (email address or Telegram chat id).

Repeat `--attach` for multiple local files. Telegram shows supported JPG, PNG, and WebP attachments inline and sends other files as downloads.

When asked to notify on completion, send it as your final step with a one-line result, e.g. `notifyme telegram "Done: tests pass, PR ready"`. Prints `sent` on success.
