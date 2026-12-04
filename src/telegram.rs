use std::path::Path;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use ureq::unversioned::multipart::{Form, Part};

use super::{AttachedFile, Config, Result, mirror_popup, split_list};

mod topics;
use topics::{Topic, Topics};

const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_POLL_SECS: u64 = 20;
const MAX_PHOTO_BYTES: usize = 10 * 1024 * 1024;

struct RequestError {
    message: String,
    api_code: Option<i64>,
}

impl RequestError {
    fn local(message: String) -> Self {
        Self {
            message,
            api_code: None,
        }
    }

    fn topic_missing(&self) -> bool {
        // Don't recreate closed topics or retry ambiguous network failures.
        let description = self.message.to_ascii_lowercase();
        self.api_code == Some(400)
            && [
                "message thread not found",
                "message_thread_not_found",
                "topic_deleted",
            ]
            .iter()
            .any(|reason| description.contains(reason))
    }

    fn can_send_photo_as_document(&self) -> bool {
        // Retry only explicit media rejections. On a transport error we don't
        // know whether Telegram created the message, so retrying could duplicate it.
        self.api_code == Some(400)
            && [
                "PHOTO_INVALID_DIMENSIONS",
                "PHOTO_EXT_INVALID",
                "PHOTO_CONTENT_TYPE_INVALID",
                "IMAGE_PROCESS_FAILED",
                "file is too big",
            ]
            .iter()
            .any(|reason| self.message.contains(reason))
    }
}

// Add topic routing consistently to JSON messages and multipart attachments.
struct Destination<'a> {
    chat: Value,
    topic: Option<Topic<'a>>,
}

impl Destination<'_> {
    fn plain(chat: Value) -> Self {
        Self { chat, topic: None }
    }

    fn send(
        &mut self,
        bot: &Bot<'_>,
        request: impl Fn(&Self) -> std::result::Result<Value, RequestError>,
    ) -> std::result::Result<Value, RequestError> {
        let result = request(self);
        if result.as_ref().is_err_and(|error| error.topic_missing()) {
            if let Some(topic) = &mut self.topic {
                // Retry only this rejected request, not earlier chunks or attachments.
                topic.refresh(bot).map_err(RequestError::local)?;
                return request(self);
            }
        }
        result
    }

    fn send_message(&mut self, bot: &Bot<'_>, mut body: Value) -> Result<Value> {
        body["chat_id"] = self.chat.clone();
        self.send(bot, |destination| {
            let mut body = body.clone();
            if let Some(topic) = &destination.topic {
                body["message_thread_id"] = json!(topic.id);
            }
            bot.request(
                "sendMessage",
                REQUEST_TIMEOUT,
                Some("application/json"),
                body.to_string(),
            )
        })
        .map_err(|error| error.message)
    }
}

fn is_photo(file: &AttachedFile) -> bool {
    // Use the filename extension only. Telegram validates the actual image.
    file.bytes.len() <= MAX_PHOTO_BYTES
        && Path::new(&file.name)
            .extension()
            .and_then(|extension| extension.to_str())
            .is_some_and(|extension| {
                ["jpg", "jpeg", "png", "webp"]
                    .iter()
                    .any(|photo| extension.eq_ignore_ascii_case(photo))
            })
}

struct Bot<'a> {
    agent: ureq::Agent,
    endpoint: String,
    token: &'a str,
}

impl<'a> Bot<'a> {
    fn new(token: &'a str) -> Self {
        let agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .timeout_global(Some(REQUEST_TIMEOUT))
            .build()
            .into();
        Self {
            agent,
            endpoint: format!("https://api.telegram.org/bot{token}"),
            token,
        }
    }

    fn request(
        &self,
        method: &str,
        timeout: Duration,
        content_type: Option<&str>,
        body: impl ureq::AsSendBody,
    ) -> std::result::Result<Value, RequestError> {
        let mut request = self
            .agent
            .post(&format!("{}/{method}", self.endpoint))
            .config()
            .timeout_global(Some(timeout))
            .build();
        if let Some(content_type) = content_type {
            request = request.header("Content-Type", content_type);
        }
        // The token is part of the URL and must not make it into transport errors.
        let failure = |description: &str, api_code| RequestError {
            message: format!("telegram {method}: {description}").replace(self.token, "[redacted]"),
            api_code,
        };
        let transport_failure = |e: ureq::Error| failure(&e.to_string(), None);
        let mut response = request.send(body).map_err(transport_failure)?;
        let text = response
            .body_mut()
            .read_to_string()
            .map_err(transport_failure)?;
        let mut value: Value =
            serde_json::from_str(&text).map_err(|_| failure("invalid JSON response", None))?;
        if value["ok"].as_bool() != Some(true) {
            let description = value["description"].as_str().unwrap_or("request failed");
            return Err(failure(description, value["error_code"].as_i64()));
        }
        Ok(value["result"].take())
    }

    fn json(&self, method: &str, body: Value, timeout: Duration) -> Result<Value> {
        self.request(method, timeout, Some("application/json"), body.to_string())
            .map_err(|error| error.message)
    }

    fn send_attachments(
        &self,
        destination: &mut Destination<'_>,
        files: &[AttachedFile],
        caption: &str,
    ) -> Result<()> {
        let chat = destination
            .chat
            .as_str()
            .map_or_else(|| destination.chat.to_string(), str::to_owned);
        for (index, file) in files.iter().enumerate() {
            let filename = file
                .name
                .replace('"', "%22")
                .replace('\\', "%5C")
                .replace('\r', "%0D")
                .replace('\n', "%0A");
            // Each request consumes its multipart form, so build it again on fallback.
            let mut upload = |method, field| {
                destination.send(self, |destination| {
                    let part = Part::bytes(&file.bytes)
                        .file_name(&filename)
                        .mime_str(file.media_type.as_ref())
                        .map_err(|error| RequestError::local(error.to_string()))?;
                    let mut form = Form::new().text("chat_id", &chat).part(field, part);
                    let thread_id = destination.topic.as_ref().map(|topic| topic.id.to_string());
                    if let Some(thread_id) = &thread_id {
                        form = form.text("message_thread_id", thread_id);
                    }
                    if index == 0 && !caption.is_empty() {
                        form = form.text("caption", caption);
                    }
                    self.request(method, REQUEST_TIMEOUT, None, form)
                })
            };
            let attachment_error = |error: RequestError| {
                format!("cannot send attachment {}: {}", file.name, error.message)
            };
            if is_photo(file) {
                match upload("sendPhoto", "photo") {
                    Ok(_) => continue,
                    Err(error) if error.can_send_photo_as_document() => {}
                    Err(error) => return Err(attachment_error(error)),
                }
            }
            upload("sendDocument", "document").map_err(attachment_error)?;
        }
        Ok(())
    }

    fn get_chat(&self, chat: &str) -> Result<Value> {
        let target = chat
            .parse::<i64>()
            .map_or_else(|_| json!(chat), |id| json!(id));
        self.json("getChat", json!({ "chat_id": target }), REQUEST_TIMEOUT)
    }

    fn open_topic<'b>(&self, chat: &Value, topics: &Topics<'b>) -> Result<Destination<'b>> {
        let topic = topics.open(self, chat)?;
        Ok(Destination {
            chat: json!(topic.chat_id),
            topic: Some(topic),
        })
    }

    fn send_notification(
        &self,
        chat: &str,
        msg: &str,
        files: &[AttachedFile],
        topics: Option<&Topics<'_>>,
    ) -> Result<()> {
        let mut destination = match topics {
            Some(topics) => self.open_topic(&self.get_chat(chat)?, topics)?,
            None => Destination::plain(json!(chat)),
        };
        let use_caption = !files.is_empty() && msg.encode_utf16().count() <= 1024;
        // Telegram limits standalone messages to 4096 characters.
        if !use_caption {
            let chars: Vec<char> = msg.chars().collect();
            for part in chars.chunks(4000) {
                let text: String = part.iter().collect();
                destination.send_message(self, json!({ "text": text }))?;
            }
        }
        self.send_attachments(&mut destination, files, if use_caption { msg } else { "" })
    }

    fn send_question(
        &self,
        chat: &str,
        text: &str,
        files: &[AttachedFile],
        topics: Option<&Topics<'_>>,
    ) -> Result<Question> {
        // Check that polling is available before posting a question we couldn't answer.
        let webhook = self.json("getWebhookInfo", json!({}), REQUEST_TIMEOUT)?;
        if webhook["url"].as_str().is_some_and(|url| !url.is_empty()) {
            return Err(
                "--ask needs a Telegram bot without a webhook (use a separate bot for notifyme)"
                    .into(),
            );
        }
        let chat = self.get_chat(chat)?;
        if !matches!(
            chat["type"].as_str(),
            Some("private" | "group" | "supergroup")
        ) {
            return Err(
                "--ask needs a Telegram private chat or group, not a broadcast channel".into(),
            );
        }
        let chat_id = chat["id"]
            .as_i64()
            .ok_or("telegram getChat: missing chat ID")?;
        let mut destination = match topics {
            Some(topics) => self.open_topic(&chat, topics)?,
            None => Destination::plain(json!(chat_id)),
        };

        // Keep the question as a standalone message so every reply has a single target.
        self.send_attachments(&mut destination, files, "")?;
        let sent = destination.send_message(
            self,
            json!({
                "text": text,
                "reply_markup": { "force_reply": true },
            }),
        )?;
        let message_id = sent["message_id"]
            .as_i64()
            .filter(|id| *id > 0)
            .ok_or("telegram sendMessage: missing usable message ID")?;
        Ok(Question {
            chat_id,
            message_id,
            sent_at: Instant::now(),
        })
    }

    fn wait_for_reply(&self, question: Question, timeout: Duration) -> Result<String> {
        let mut offset: Option<i64> = None;
        let remaining = || timeout.saturating_sub(question.sent_at.elapsed());
        let timed_out = || {
            format!(
                "timed out waiting for a Telegram reply after {}s",
                timeout.as_secs()
            )
        };

        loop {
            let budget = remaining();
            if budget.is_zero() {
                return Err(timed_out());
            }
            // Keep the final long poll open until the local deadline, even with <1s left.
            // For longer waits, leave slack between each Telegram poll and HTTP timeout.
            let poll_secs = budget.as_secs().saturating_add(1).min(MAX_POLL_SECS);
            let mut body = json!({ "timeout": poll_secs });
            if let Some(offset) = offset {
                body["offset"] = json!(offset);
            }
            let result = self.json("getUpdates", body, budget.min(REQUEST_TIMEOUT));
            if remaining().is_zero() {
                return Err(timed_out());
            }
            let result = result?;
            let batch = result
                .as_array()
                .ok_or("telegram getUpdates: expected an array of updates")?;
            for update in batch {
                let message = &update["message"];
                // Chat-local message IDs, not time or sender alone, identify the answer.
                let reply = message["text"].as_str().filter(|text| {
                    message["chat"]["id"].as_i64() == Some(question.chat_id)
                        && message["reply_to_message"]["message_id"].as_i64()
                            == Some(question.message_id)
                        && message["from"]["is_bot"].as_bool() != Some(true)
                        && !text.trim().is_empty()
                });
                if let Some(text) = reply {
                    return Ok(text.to_string());
                }
                let next = update["update_id"]
                    .as_i64()
                    .and_then(|id| id.checked_add(1))
                    .ok_or("telegram getUpdates: missing usable update ID")?;
                offset = Some(offset.map_or(next, |current| current.max(next)));
            }
        }
    }
}

struct Question {
    chat_id: i64,
    message_id: i64,
    sent_at: Instant,
}

fn chats(cfg: &Config, to: &[String]) -> Result<Vec<String>> {
    if to.is_empty() {
        Ok(split_list(&cfg.need("TELEGRAM_TO")?))
    } else {
        Ok(to.to_vec())
    }
}

pub(super) fn send(
    cfg: &Config,
    msg: &str,
    to: &[String],
    files: &[AttachedFile],
    thread: Option<&str>,
) -> Result<()> {
    let token = cfg.need("TELEGRAM_BOT_API_KEY")?;
    let bot = Bot::new(&token);
    let chats = chats(cfg, to)?;
    let path = super::app_dir().join("telegram-threads.json");
    let topics = thread
        .map(|title| Topics::new(&bot, &path, title))
        .transpose()?;
    for chat in chats {
        bot.send_notification(&chat, msg, files, topics.as_ref())?;
    }
    Ok(())
}

pub(super) fn ask(
    cfg: &Config,
    msg: &str,
    to: &[String],
    subject: Option<&str>,
    files: &[AttachedFile],
    timeout: Duration,
    thread: Option<&str>,
) -> Result<String> {
    let chats = chats(cfg, to)?;
    let [chat] = chats.as_slice() else {
        return Err(
            "--ask needs exactly one Telegram chat (set --to CHAT_ID or TELEGRAM_TO)".into(),
        );
    };
    if msg.chars().count() > 4096 {
        return Err("Telegram questions must fit in one message (4096 characters)".into());
    }
    let token = cfg.need("TELEGRAM_BOT_API_KEY")?;
    let bot = Bot::new(&token);
    let path = super::app_dir().join("telegram-threads.json");
    let topics = thread
        .map(|title| Topics::new(&bot, &path, title))
        .transpose()?;
    let question = bot.send_question(chat, msg, files, topics.as_ref())?;
    eprintln!(
        "Waiting up to {}s for a Telegram reply...",
        timeout.as_secs()
    );
    mirror_popup(cfg, msg, subject, thread);
    bot.wait_for_reply(question, timeout)
}

// The installer can also discover chats that don't support question mode.
pub(super) fn detect_chat(token: &str) -> Result<String> {
    let api = Bot::new(token);
    let me = api.json("getMe", json!({}), REQUEST_TIMEOUT)?;
    let bot = me["username"].as_str().unwrap_or("your bot");
    loop {
        let a = super::ask(&format!(
            "  Send any message to @{bot} in Telegram, then press Enter (or type a chat id): "
        ));
        if !a.is_empty() {
            return Ok(a);
        }
        let updates = api.json("getUpdates", json!({}), REQUEST_TIMEOUT)?;
        let chat = updates
            .as_array()
            .into_iter()
            .flatten()
            .rev()
            .find_map(|u| {
                let c = u
                    .get("message")
                    .or_else(|| u.get("channel_post"))
                    .or_else(|| u.get("my_chat_member"))?
                    .get("chat")?;
                let name = c["title"]
                    .as_str()
                    .or(c["first_name"].as_str())
                    .unwrap_or("?")
                    .to_string();
                Some((c["id"].to_string(), name))
            });
        match chat {
            Some((id, name)) => {
                println!("  Found chat '{name}' ({id})");
                return Ok(id);
            }
            None => println!("  No messages found yet."),
        }
    }
}

#[cfg(test)]
mod tests;
