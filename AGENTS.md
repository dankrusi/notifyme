## Build

When working in the NotifyMe source repository, always use the release profile. Run `cargo build --release --locked` to build NotifyMe and `cargo test --release --locked` to run its tests.

## Notifications
When the user says "notify me"/"ping me"/"let me know" (e.g. "notify me when done"), run `notifyme telegram "short result"` at the end of the task. For "email me", run `notifyme email "message" [--subject "..."]`; for "popup", run `notifyme popup "message"`. Use `--to` for someone else.

To send images or other local files, use `notifyme telegram "message" --attach "path/to/file"` or `notifyme email "message" --attach "path/to/file"`. Repeat `--attach` for multiple files. Telegram shows supported JPG, PNG, and WebP attachments inline and sends other files as downloads.
