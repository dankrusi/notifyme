use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::ErrorKind;
use std::path::Path;

use serde_json::{Value, json};

use super::{Bot, REQUEST_TIMEOUT, Result};

// Bot ID → chat ID → title → Telegram topic ID. No credentials or messages.
type Cache = BTreeMap<String, BTreeMap<String, BTreeMap<String, i64>>>;

pub(super) struct Topics<'a> {
    path: &'a Path,
    title: &'a str,
    bot_id: i64,
    private_topics_enabled: bool,
}

impl<'a> Topics<'a> {
    pub(super) fn new(bot: &Bot<'_>, path: &'a Path, title: &'a str) -> Result<Self> {
        let me = bot.json("getMe", json!({}), REQUEST_TIMEOUT)?;
        let bot_id = me["id"]
            .as_i64()
            .filter(|id| *id > 0)
            .ok_or("telegram getMe: missing bot ID")?;
        let private_topics_enabled = me["has_topics_enabled"].as_bool() == Some(true);
        Ok(Self {
            path,
            title,
            bot_id,
            private_topics_enabled,
        })
    }

    pub(super) fn open(&self, bot: &Bot<'_>, chat: &Value) -> Result<Topic<'a>> {
        let private = match chat["type"].as_str() {
            Some("private") if self.private_topics_enabled => true,
            Some("private") => return Err("--thread requires Threaded Mode for this bot. Enable it in the BotFather Mini App under Bot Settings → Thread Settings.".into()),
            Some("supergroup") if chat["is_forum"].as_bool() == Some(true) => false,
            _ => return Err("--thread requires a private bot chat with Threaded Mode or a supergroup with Topics enabled".into()),
        };
        let chat_id = chat["id"]
            .as_i64()
            .ok_or("telegram getChat: missing chat ID")?;
        let mut topic = Topic {
            path: self.path,
            title: self.title,
            bot_id: self.bot_id,
            chat_id,
            private,
            id: 0,
        };
        topic.resolve(bot, None)?;
        Ok(topic)
    }
}

pub(super) struct Topic<'a> {
    path: &'a Path,
    title: &'a str,
    bot_id: i64,
    pub(super) chat_id: i64,
    private: bool,
    pub(super) id: i64,
}

impl Topic<'_> {
    pub(super) fn refresh(&mut self, bot: &Bot<'_>) -> Result<()> {
        self.resolve(bot, Some(self.id))
    }

    fn resolve(&mut self, bot: &Bot<'_>, stale: Option<i64>) -> Result<()> {
        let file_error =
            |e: std::io::Error| format!("Telegram thread cache {}: {e}", self.path.display());
        if let Some(dir) = self.path.parent() {
            fs::create_dir_all(dir).map_err(file_error)?;
        }
        // Lock a separate, stable file. The JSON file itself is replaced atomically.
        // Hold the lock through creation so concurrent commands can't create duplicates.
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(self.path.with_extension("lock"))
            .map_err(file_error)?;
        lock.lock().map_err(file_error)?;
        let mut cache: Cache = match fs::read(self.path) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| {
                format!("invalid Telegram thread cache {}: {e}", self.path.display())
            })?,
            Err(e) if e.kind() == ErrorKind::NotFound => Cache::new(),
            Err(e) => return Err(file_error(e)),
        };
        let bot_id = self.bot_id.to_string();
        let chat_id = self.chat_id.to_string();
        let cached = cache
            .get(&bot_id)
            .and_then(|chats| chats.get(&chat_id))
            .and_then(|topics| topics.get(self.title))
            .copied();
        if let Some(id) = cached.filter(|id| *id > 0 && Some(*id) != stale) {
            self.id = id;
            return Ok(());
        }

        let temporary = self.path.with_extension("json.tmp");
        // Check that we can write before creating a topic on Telegram.
        let mut output = fs::File::create(&temporary).map_err(file_error)?;
        let created = bot
            .json(
                "createForumTopic",
                json!({ "chat_id": self.chat_id, "name": self.title }),
                REQUEST_TIMEOUT,
            )
            .map_err(|e| {
                if self.private {
                    format!("{e} (private chats require Threaded Mode in BotFather)")
                } else {
                    format!("{e} (the bot needs permission to manage topics)")
                }
            });
        let save = (|| {
            let id = created?["message_thread_id"]
                .as_i64()
                .filter(|id| *id > 0)
                .ok_or("telegram createForumTopic: missing usable thread ID")?;
            cache
                .entry(bot_id)
                .or_default()
                .entry(chat_id)
                .or_default()
                .insert(self.title.to_owned(), id);
            serde_json::to_writer_pretty(&mut output, &cache).map_err(|e| {
                format!(
                    "cannot save Telegram thread cache {}: {e}",
                    self.path.display()
                )
            })?;
            output.sync_all().map_err(file_error)?;
            Ok(id)
        })();
        // Close the handle before the rename on Windows.
        drop(output);
        let result = save.and_then(|id| {
            fs::rename(&temporary, self.path)
                .map(|()| id)
                .map_err(file_error)
        });
        if result.is_err() {
            let _ = fs::remove_file(&temporary);
        }
        self.id = result?;
        Ok(())
    }
}
