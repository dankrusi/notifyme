use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::thread::{self, JoinHandle};

use super::*;

const CHAT_ID: i64 = -1_001_234_567_890;
const QUESTION_ID: i64 = 42;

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
        &CHAT_ID.to_string(),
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
    let result = bot.send_attachments(&CHAT_ID.to_string(), &[file("wide.png")], "Panorama");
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
        .send_attachments(&CHAT_ID.to_string(), &[file("capture.jpg")], "")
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
        .send_question("@release_team", "Ship this build?", &[])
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
        bot.send_question("123", "Ship this build?", &[]),
        Err(error) if error.contains("without a webhook"),
    ));
    server.join().unwrap();
}
