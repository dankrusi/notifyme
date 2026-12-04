use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::thread::{self, JoinHandle};

use super::*;

const CHAT_ID: i64 = -1_001_234_567_890;
const QUESTION_ID: i64 = 42;

fn plain_chat() -> Destination<'static> {
    Destination::plain(json!(CHAT_ID))
}

// Exercise the real HTTP client without sending a Telegram message or using credentials.
fn mock_bot(serve: impl FnOnce(TcpListener) + Send + 'static) -> (Bot<'static>, JoinHandle<()>) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    listener.set_nonblocking(true).unwrap();
    let endpoint = format!("http://{}/bottest-token", listener.local_addr().unwrap());
    let agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .proxy(None)
        .build()
        .into();
    let bot = Bot {
        agent,
        endpoint,
        token: "test-token",
    };
    (bot, thread::spawn(move || serve(listener)))
}

fn raw_request(listener: &TcpListener, method: &str) -> (TcpStream, String, Vec<u8>) {
    let start = Instant::now();
    let mut stream = loop {
        match listener.accept() {
            Ok((stream, _)) => break stream,
            Err(e)
                if e.kind() == std::io::ErrorKind::WouldBlock
                    && start.elapsed() < Duration::from_secs(3) =>
            {
                thread::sleep(Duration::from_millis(1));
            }
            Err(e) => panic!("mock did not receive {method}: {e}"),
        }
    };
    // Accepted sockets can inherit the listener's nonblocking mode on Windows.
    stream.set_nonblocking(false).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    stream
        .set_write_timeout(Some(Duration::from_secs(3)))
        .unwrap();

    let mut reader = BufReader::new(&mut stream);
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    assert_eq!(
        line.trim_end(),
        format!("POST /bottest-token/{method} HTTP/1.1")
    );
    let mut length = None;
    let mut content_type = String::new();
    loop {
        line.clear();
        let count = reader.read_line(&mut line).unwrap();
        assert!(count > 0, "incomplete mock HTTP request");
        if line == "\r\n" {
            break;
        }
        if let Some((name, value)) = line.split_once(':') {
            if name.eq_ignore_ascii_case("content-length") {
                length = Some(value.trim().parse().unwrap());
            } else if name.eq_ignore_ascii_case("content-type") {
                content_type = value.trim().to_owned();
            }
        }
    }
    let mut body = vec![0; length.expect("missing Content-Length")];
    reader.read_exact(&mut body).unwrap();
    (stream, content_type, body)
}

fn request(listener: &TcpListener, method: &str) -> (TcpStream, Value) {
    let (stream, _, body) = raw_request(listener, method);
    (stream, serde_json::from_slice(&body).unwrap())
}

fn respond_with(mut stream: TcpStream, status: &str, body: Value) {
    let body = body.to_string();
    write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len(),
    ).unwrap();
}

fn respond(stream: TcpStream, result: Value) {
    respond_with(stream, "200 OK", json!({ "ok": true, "result": result }));
}

fn file(name: &str) -> AttachedFile {
    // The routing decision must be based on the extension, not these bytes.
    AttachedFile {
        name: name.into(),
        bytes: b"attachment payload".to_vec(),
        media_type: mime_guess::from_path(name).first_or_octet_stream(),
    }
}

fn multipart(listener: &TcpListener, method: &str, field: &str, name: &str) -> (TcpStream, String) {
    let (stream, content_type, body) = raw_request(listener, method);
    assert!(content_type.starts_with("multipart/form-data; boundary="));
    let body = String::from_utf8(body).unwrap();
    assert!(body.contains(&format!("name=\"{field}\"; filename=\"{name}\"")));
    assert!(body.contains("attachment payload"));
    assert!(body.contains(&format!("\r\n\r\n{CHAT_ID}\r\n")));
    (stream, body)
}

#[test]
fn identifies_photos_by_case_insensitive_extension_within_the_size_limit() {
    for name in ["photo.jpg", "photo.JPEG", "photo.pNg", "photo.WebP"] {
        assert!(is_photo(&file(name)), "{name}");
    }
    for name in ["photo.png.txt", "photo.gif", "photo.svg", "photo"] {
        assert!(!is_photo(&file(name)), "{name}");
    }
    let mut large = file("photo.jpg");
    large.bytes.resize(MAX_PHOTO_BYTES, 0);
    assert!(is_photo(&large));
    large.bytes.push(0);
    assert!(!is_photo(&large));
}

#[test]
fn sends_an_image_inline_and_other_attachments_as_documents() {
    let (bot, server) = mock_bot(|listener| {
        let (stream, body) = multipart(&listener, "sendPhoto", "photo", "capture.PNG");
        assert!(body.contains("name=\"caption\"\r\n\r\nPreview\r\n"));
        respond(stream, json!({ "message_id": 1 }));

        let (stream, body) = multipart(&listener, "sendDocument", "document", "report.pdf");
        assert!(!body.contains("name=\"caption\""));
        respond(stream, json!({ "message_id": 2 }));
    });
    let result = bot.send_attachments(
        &mut plain_chat(),
        &[file("capture.PNG"), file("report.pdf")],
        "Preview",
    );
    server.join().unwrap();
    result.unwrap();
}

#[test]
fn falls_back_to_a_document_when_telegram_rejects_photo_dimensions() {
    let (bot, server) = mock_bot(|listener| {
        let (stream, _) = multipart(&listener, "sendPhoto", "photo", "wide.png");
        respond_with(
            stream,
            "400 Bad Request",
            json!({
                "ok": false,
                "error_code": 400,
                "description": "Bad Request: PHOTO_INVALID_DIMENSIONS",
            }),
        );
        let (stream, body) = multipart(&listener, "sendDocument", "document", "wide.png");
        assert!(body.contains("name=\"caption\"\r\n\r\nPanorama\r\n"));
        respond(stream, json!({ "message_id": 1 }));
    });
    let result = bot.send_attachments(&mut plain_chat(), &[file("wide.png")], "Panorama");
    server.join().unwrap();
    result.unwrap();
}

#[test]
fn does_not_retry_an_unrelated_photo_failure_as_a_document() {
    let (bot, server) = mock_bot(|listener| {
        let (stream, _) = multipart(&listener, "sendPhoto", "photo", "capture.jpg");
        respond_with(
            stream,
            "403 Forbidden",
            json!({
                "ok": false,
                "error_code": 403,
                "description": "Forbidden: bot was blocked by the user",
            }),
        );
    });
    let error = bot
        .send_attachments(&mut plain_chat(), &[file("capture.jpg")], "")
        .unwrap_err();
    server.join().unwrap();
    assert!(error.contains("telegram sendPhoto: Forbidden"), "{error}");
}

fn reply(chat_id: i64, reply_to: i64, text: &str) -> Value {
    json!({
        "chat": { "id": chat_id },
        "reply_to_message": { "message_id": reply_to },
        "text": text,
    })
}

#[test]
fn sends_force_reply_and_waits_for_text_matching_the_chat_and_question() {
    let (bot, server) = mock_bot(|listener| {
        let (stream, _) = request(&listener, "getWebhookInfo");
        respond(stream, json!({ "url": "" }));

        let (stream, body) = request(&listener, "getChat");
        assert_eq!(body["chat_id"], "@release_team");
        respond(stream, json!({ "type": "supergroup", "id": CHAT_ID }));

        let (stream, body) = request(&listener, "sendMessage");
        assert_eq!(
            body,
            json!({
                "chat_id": CHAT_ID,
                "text": "Ship this build?",
                "reply_markup": { "force_reply": true },
            })
        );
        respond(stream, json!({ "message_id": QUESTION_ID }));

        let (stream, body) = request(&listener, "getUpdates");
        assert_eq!(body, json!({ "timeout": 20 }));
        let mut bot_reply = reply(CHAT_ID, QUESTION_ID, "automated answer");
        bot_reply["from"]["is_bot"] = json!(true);
        respond(
            stream,
            json!([
                { "update_id": 11, "message": { "chat": { "id": CHAT_ID }, "text": "not a reply" } },
                { "update_id": 12, "message": reply(CHAT_ID, QUESTION_ID - 1, "other question") },
                { "update_id": 13, "message": reply(CHAT_ID + 1, QUESTION_ID, "other chat") },
                { "update_id": 14, "message": { "chat": { "id": CHAT_ID }, "reply_to_message": { "message_id": QUESTION_ID }, "photo": [] } },
                { "update_id": 15, "message": bot_reply },
                { "update_id": 16, "message": reply(CHAT_ID, QUESTION_ID, " ") },
            ]),
        );

        let (stream, body) = request(&listener, "getUpdates");
        assert_eq!(body, json!({ "offset": 17, "timeout": 20 }));
        respond(
            stream,
            json!([
                { "update_id": 17, "message": reply(CHAT_ID, QUESTION_ID, "Yes ✓\nUse build 42.") },
            ]),
        );
    });

    let answer = bot
        .send_question("@release_team", "Ship this build?", &[], None)
        .and_then(|question| bot.wait_for_reply(question, Duration::from_secs(60)));
    server.join().unwrap();
    assert_eq!(answer.unwrap(), "Yes ✓\nUse build 42.");
}

#[test]
fn stops_when_a_pending_http_poll_reaches_the_reply_deadline() {
    let (bot, server) = mock_bot(|listener| {
        let (mut stream, body) = request(&listener, "getUpdates");
        assert_eq!(body["timeout"], 1);
        // Stay silent like a long poll with no updates until the client closes.
        assert_eq!(stream.read(&mut [0]).unwrap(), 0);
    });
    let question = Question {
        chat_id: CHAT_ID,
        message_id: QUESTION_ID,
        sent_at: Instant::now(),
    };
    let error = bot
        .wait_for_reply(question, Duration::from_secs(1))
        .unwrap_err();
    assert!(
        error.contains("timed out waiting for a Telegram reply"),
        "{error}"
    );
    server.join().unwrap();
}

#[test]
fn rejects_a_webhook_before_sending_the_question() {
    let (bot, server) = mock_bot(|listener| {
        let (stream, _) = request(&listener, "getWebhookInfo");
        respond(stream, json!({ "url": "https://example.invalid/webhook" }));
    });
    assert!(matches!(
        bot.send_question("123", "Ship this build?", &[], None),
        Err(error) if error.contains("without a webhook"),
    ));
    server.join().unwrap();
}

// Give each test a fresh cache and remove its lock file at scope exit.
struct TestCache(std::path::PathBuf);

impl TestCache {
    fn new() -> Self {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        Self(
            std::env::temp_dir()
                .join(format!(
                    "notifyme-test-{}-{unique}-{}",
                    std::process::id(),
                    NEXT.fetch_add(1, Ordering::Relaxed)
                ))
                .join("telegram-threads.json"),
        )
    }
}

impl Drop for TestCache {
    fn drop(&mut self) {
        for path in [
            &self.0,
            &self.0.with_extension("lock"),
            &self.0.with_extension("json.tmp"),
        ] {
            let _ = std::fs::remove_file(path);
        }
        let _ = std::fs::remove_dir(self.0.parent().unwrap());
    }
}

fn mock_identity(listener: &TcpListener, bot_id: i64) {
    let (stream, _) = request(listener, "getMe");
    respond(stream, json!({ "id": bot_id, "has_topics_enabled": true }));
}

fn mock_chat(listener: &TcpListener, destination: Value, id: i64, kind: &str, forum: bool) {
    let (stream, body) = request(listener, "getChat");
    assert_eq!(body["chat_id"], destination);
    respond(stream, json!({ "type": kind, "id": id, "is_forum": forum }));
}

fn mock_topic(listener: &TcpListener, chat_id: i64, title: &str, id: i64) {
    let (stream, body) = request(listener, "createForumTopic");
    assert_eq!(body, json!({ "chat_id": chat_id, "name": title }));
    respond(stream, json!({ "message_thread_id": id, "name": title }));
}

#[test]
fn creates_and_reuses_a_private_topic_across_invocations() {
    let cache = TestCache::new();
    let (bot, server) = mock_bot(|listener| {
        for (index, message) in ["Started", "Finished"].into_iter().enumerate() {
            mock_identity(&listener, 123);
            mock_chat(&listener, json!(456), 456, "private", false);
            if index == 0 {
                mock_topic(&listener, 456, "Task XYZ", 71);
            }
            let (stream, body) = request(&listener, "sendMessage");
            assert_eq!(
                body,
                json!({ "chat_id": 456, "text": message, "message_thread_id": 71 })
            );
            respond(stream, json!({ "message_id": 99 }));
        }
    });
    for message in ["Started", "Finished"] {
        let topics = Topics::new(&bot, &cache.0, "Task XYZ").unwrap();
        bot.send_notification("456", message, &[], Some(&topics))
            .unwrap();
    }
    server.join().unwrap();
    let stored: Value = serde_json::from_slice(&std::fs::read(&cache.0).unwrap()).unwrap();
    assert_eq!(stored, json!({ "123": { "456": { "Task XYZ": 71 } } }));
}

#[test]
fn replaces_a_deleted_topic_without_resending_earlier_attachments() {
    let cache = TestCache::new();
    let (bot, server) = mock_bot(|listener| {
        mock_identity(&listener, 123);
        mock_chat(
            &listener,
            json!("@release_team"),
            CHAT_ID,
            "supergroup",
            true,
        );
        mock_topic(&listener, CHAT_ID, "Task XYZ", 71);

        let (stream, body) = multipart(&listener, "sendPhoto", "photo", "capture.png");
        assert!(body.contains("name=\"message_thread_id\"\r\n\r\n71\r\n"));
        assert!(body.contains("name=\"caption\"\r\n\r\nPreview\r\n"));
        respond(stream, json!({ "message_id": 99 }));

        let (stream, body) = multipart(&listener, "sendDocument", "document", "report.pdf");
        assert!(body.contains("name=\"message_thread_id\"\r\n\r\n71\r\n"));
        respond_with(
            stream,
            "400 Bad Request",
            json!({ "ok": false, "error_code": 400, "description": "Bad Request: message thread not found" }),
        );
        mock_topic(&listener, CHAT_ID, "Task XYZ", 72);
        let (stream, body) = multipart(&listener, "sendDocument", "document", "report.pdf");
        assert!(body.contains("name=\"message_thread_id\"\r\n\r\n72\r\n"));
        respond(stream, json!({ "message_id": 100 }));
    });
    let topics = Topics::new(&bot, &cache.0, "Task XYZ").unwrap();
    bot.send_notification(
        "@release_team",
        "Preview",
        &[file("capture.png"), file("report.pdf")],
        Some(&topics),
    )
    .unwrap();
    server.join().unwrap();
    let stored: Value = serde_json::from_slice(&std::fs::read(&cache.0).unwrap()).unwrap();
    assert_eq!(stored["123"][CHAT_ID.to_string()]["Task XYZ"], 72);
}

#[test]
fn posts_a_question_to_a_topic_and_waits_for_a_direct_reply() {
    let cache = TestCache::new();
    let (bot, server) = mock_bot(|listener| {
        mock_identity(&listener, 123);
        let (stream, _) = request(&listener, "getWebhookInfo");
        respond(stream, json!({ "url": "" }));
        mock_chat(&listener, json!(CHAT_ID), CHAT_ID, "supergroup", true);
        mock_topic(&listener, CHAT_ID, "Task XYZ", 71);

        let (stream, body) = request(&listener, "sendMessage");
        assert_eq!(
            body,
            json!({ "chat_id": CHAT_ID, "text": "Ready?", "message_thread_id": 71, "reply_markup": { "force_reply": true } })
        );
        respond(stream, json!({ "message_id": QUESTION_ID }));
        let (stream, _) = request(&listener, "getUpdates");
        respond(
            stream,
            json!([{ "update_id": 10, "message": reply(CHAT_ID, QUESTION_ID, "Ready") }]),
        );
    });
    let topics = Topics::new(&bot, &cache.0, "Task XYZ").unwrap();
    let question = bot
        .send_question(&CHAT_ID.to_string(), "Ready?", &[], Some(&topics))
        .unwrap();
    assert_eq!(
        bot.wait_for_reply(question, Duration::from_secs(60))
            .unwrap(),
        "Ready"
    );
    server.join().unwrap();
}

#[test]
fn rejects_chats_without_topics_and_does_not_recreate_closed_topics() {
    let cache = TestCache::new();
    let (bot, server) = mock_bot(|listener| {
        mock_identity(&listener, 123);
        mock_chat(&listener, json!(CHAT_ID), CHAT_ID, "supergroup", false);
        mock_chat(&listener, json!(CHAT_ID), CHAT_ID, "supergroup", true);
        mock_topic(&listener, CHAT_ID, "Task XYZ", 71);
        let (stream, _) = request(&listener, "sendMessage");
        respond_with(
            stream,
            "400 Bad Request",
            json!({ "ok": false, "error_code": 400, "description": "Bad Request: TOPIC_CLOSED" }),
        );
    });
    let topics = Topics::new(&bot, &cache.0, "Task XYZ").unwrap();
    let chat = CHAT_ID.to_string();
    assert!(
        bot.send_notification(&chat, "Started", &[], Some(&topics))
            .unwrap_err()
            .contains("Topics enabled")
    );
    assert!(
        bot.send_notification(&chat, "Started", &[], Some(&topics))
            .unwrap_err()
            .contains("TOPIC_CLOSED")
    );
    server.join().unwrap();
}

#[test]
fn rejects_a_private_chat_when_the_bot_has_no_threaded_mode() {
    let cache = TestCache::new();
    let (bot, server) = mock_bot(|listener| {
        let (stream, _) = request(&listener, "getMe");
        respond(stream, json!({ "id": 123, "has_topics_enabled": false }));
        mock_chat(&listener, json!(456), 456, "private", false);
    });
    let topics = Topics::new(&bot, &cache.0, "Task XYZ").unwrap();
    let error = bot
        .send_notification("456", "Started", &[], Some(&topics))
        .unwrap_err();
    assert!(error.contains("Threaded Mode"), "{error}");
    assert!(!cache.0.exists());
    server.join().unwrap();
}

#[test]
fn concurrent_sends_share_one_create_request() {
    let cache = TestCache::new();
    let (bot, server) = mock_bot(|listener| {
        mock_identity(&listener, 123);
        mock_topic(&listener, 456, "Task XYZ", 71);
    });
    let topics = Topics::new(&bot, &cache.0, "Task XYZ").unwrap();
    let chat = json!({ "id": 456, "type": "private" });
    let barrier = std::sync::Barrier::new(2);
    let resolve = || {
        barrier.wait();
        topics.open(&bot, &chat).unwrap().id
    };
    thread::scope(|scope| {
        let first = scope.spawn(resolve);
        assert_eq!(resolve(), 71);
        assert_eq!(first.join().unwrap(), 71);
    });
    server.join().unwrap();
}
