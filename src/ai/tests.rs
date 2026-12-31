// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: TDM reserved under EU 2019/790 Art. 4(3), subject to LICENSE

mod diagnostics;
mod tool_calls;

use std::{io::Write, net::TcpStream, thread, time::Instant};

use base64::Engine;
use image::{ExtendedColorType, ImageEncoder, codecs::png::PngEncoder};

use super::*;

// Tests using run/spawn_request share the production single-flight lock.
static WORKER_TESTS: Mutex<()> = Mutex::new(());

#[test]
fn only_an_explicit_valid_switch_enables_cloud_chat() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    assert_eq!(Mode::from_file(&path), Mode::Local);
    for (config, mode) in [
        ("deepseek_enabled = false", Mode::Local),
        ("\u{feff}deepseek_enabled = true\r\n", Mode::DeepSeek),
        ("deepseek_enabled = 'true'", Mode::InvalidConfig),
        (
            "deepseek_enabled = true\nendpoint = 'other'",
            Mode::InvalidConfig,
        ),
        (
            "deepseek_enabled = true\napi_key = 'dummy'",
            Mode::InvalidConfig,
        ),
        ("", Mode::InvalidConfig),
    ] {
        std::fs::write(&path, config).unwrap();
        assert_eq!(Mode::from_file(&path), mode);
    }
    std::fs::write(
        &path,
        format!("deepseek_enabled = true\n#{}", "x".repeat(4096)),
    )
    .unwrap();
    assert_eq!(Mode::from_file(&path), Mode::InvalidConfig);
}

#[test]
fn one_bounded_non_thinking_turn_with_sensitive_auth() {
    let client = client_builder().https_only(true).build().unwrap();
    let message = "你好\n\"🙂\"";
    let request = build_request(&client, "dummy", message, None, &Persona::default()).unwrap();
    assert_eq!(
        request.url().as_str(),
        "https://api.deepseek.com/chat/completions"
    );
    assert_eq!(request.method(), reqwest::Method::POST);
    let auth = &request.headers()[reqwest::header::AUTHORIZATION];
    assert!(auth.is_sensitive());
    assert_eq!(auth, "Bearer dummy");
    let body = request.body().unwrap().as_bytes().unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(body).unwrap(),
        json!({
            "model": "deepseek-flash", "stream": false, "thinking": {"type": "disabled"},
            "max_tokens": 256,
            "tools": tools::definitions(),
            "messages": [
                {"role": "system", "content": tools::prompt(&Persona::default(), TEXT_RULES)},
                {"role": "user", "content": message},
            ],
        })
    );
    let build = |text: &str| build_request(&client, "dummy", text, None, &Persona::default());
    assert!(build(" \n").is_err());
    assert!(build(&"猫".repeat(2000)).is_ok());
    assert!(build(&"猫".repeat(2001)).is_err());
    assert_eq!(TIMEOUT, Duration::from_secs(30));
}

#[test]
fn greetings_send_only_two_coarse_hints_and_have_a_smaller_budget() {
    let _guard = WORKER_TESTS.lock().unwrap();
    let listener = loopback::listen();
    let mode = Mode::Loopback(listener.local_addr().unwrap().port());
    assert_eq!(GREETING_TIMEOUT, Duration::from_secs(5));
    for (away, hour, hint) in [
        (
            Away::UnderHour,
            5,
            "离开十分钟以上、不足一小时，现在是凌晨。",
        ),
        (Away::HourOrMore, 6, "离开一小时以上，现在是上午。"),
        (Away::HourOrMore, 12, "离开一小时以上，现在是下午。"),
        (Away::HourOrMore, 18, "离开一小时以上，现在是晚上。"),
    ] {
        let rx = greeting(mode, away, hour, Persona::default());
        let (stream, body) = loopback::accept_request(&listener).unwrap();
        assert_eq!(
            body,
            json!({
                "model": "deepseek-flash", "stream": false, "thinking": {"type": "disabled"},
                "max_tokens": 64,
                "messages": [
                    {"role": "system", "content": system_prompt(&Persona::default(), GREETING_RULES)},
                    {"role": "user", "content": hint},
                ],
            })
        );
        loopback::respond(
            stream,
            200,
            r#"{"choices":[{"message":{"content":"回来啦。"}}]}"#,
        )
        .unwrap();
        assert_eq!(rx.recv_blocking().unwrap(), "回来啦。");
        assert!(rx.recv_blocking().is_err());
    }
    assert_eq!(listener.accept().unwrap_err().kind(), ErrorKind::WouldBlock);
}

#[test]
fn failed_or_timed_out_greetings_close_silently_without_retries() {
    let _guard = WORKER_TESTS.lock().unwrap();
    let listener = loopback::listen();
    let mode = Mode::Loopback(listener.local_addr().unwrap().port());
    for disabled in [Mode::Local, Mode::InvalidConfig] {
        assert!(
            greeting(disabled, Away::HourOrMore, 10, Persona::default())
                .recv_blocking()
                .is_err()
        );
    }
    for (status, text) in [
        (401, "private"),
        (429, "private"),
        (200, ""),
        (200, "两\n行"),
        (200, "123456789012345678"),
    ] {
        let rx = greeting(mode, Away::HourOrMore, 10, Persona::default());
        let (stream, _) = loopback::accept_request(&listener).unwrap();
        let body = json!({"choices":[{"message":{"content":text}}]});
        loopback::respond(stream, status, &body.to_string()).unwrap();
        assert!(rx.recv_blocking().is_err());
        assert_eq!(listener.accept().unwrap_err().kind(), ErrorKind::WouldBlock);
    }
    let start = Instant::now();
    let rx = greeting(mode, Away::HourOrMore, 12, Persona::default());
    let (stream, _) = loopback::accept_request(&listener).unwrap();
    assert!(rx.recv_blocking().is_err());
    assert!((Duration::from_secs(4)..Duration::from_secs(8)).contains(&start.elapsed()));
    assert!(loopback::disconnected(stream));
    assert_eq!(listener.accept().unwrap_err().kind(), ErrorKind::WouldBlock);
}

#[test]
fn manual_send_does_not_return_busy_while_cancelled_greeting_unwinds() {
    let _guard = WORKER_TESTS.lock().unwrap();
    let listener = loopback::listen();
    let mode = Mode::Loopback(listener.local_addr().unwrap().port());
    let pending = greeting(mode, Away::HourOrMore, 12, Persona::default());
    let (first, _) = loopback::accept_request(&listener).unwrap();
    drop(pending);
    let manual = request(mode, "手动".into(), None);
    let second = loopback::accept(&listener, "手动").unwrap();
    assert!(loopback::disconnected(first));
    assert!(
        greeting(mode, Away::HourOrMore, 12, Persona::default())
            .recv_blocking()
            .is_err()
    );
    loopback::respond(
        second,
        200,
        r#"{"choices":[{"message":{"content":"收到"}}]}"#,
    )
    .unwrap();
    assert_eq!(manual.recv_blocking().unwrap(), "收到");
    assert_eq!(listener.accept().unwrap_err().kind(), ErrorKind::WouldBlock);
}

#[test]
fn memory_empty_reply_never_learns_or_retries() {
    use crate::memory::{Change, Context, History, Store};
    let _guard = WORKER_TESTS.lock().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let store = Store::test(dir.path());
    let revision = store.apply(0, Change::Enable(true), 1).unwrap().revision;
    let listener = loopback::listen();
    let mode = Mode::Loopback(listener.local_addr().unwrap().port());
    for content in [
        "",
        " \n\t",
        r#"{"reply":" ","memories":[{"kind":"preference","topic":"拼图","text":"我喜欢拼图"}]}"#,
    ] {
        let mut history = History::default();
        history.push("第一句".into(), "收到".into());
        let ctx = Context {
            store: store.clone(),
            revision,
            history,
            facts: vec![],
        };
        let rx = send(
            mode,
            "我喜欢拼图".into(),
            None,
            Some(ctx),
            Persona::default(),
        );
        let (stream, _) = loopback::accept_request(&listener).unwrap();
        let body = json!({"choices":[{"finish_reason":"stop","message":{"content":content}}]});
        loopback::respond(stream, 200, &body.to_string()).unwrap();
        let answer = rx.recv_blocking().unwrap();
        assert_eq!(answer.text, "DeepSeek 返回了空回复，请手动重发。");
        assert!(answer.remembered.is_none());
        assert_eq!(listener.accept().unwrap_err().kind(), ErrorKind::WouldBlock);
    }
}

#[test]
fn memory_uses_one_bounded_turn_and_never_crosses_into_images_or_errors() {
    use crate::memory::{Change, Context, History, Store};
    let _guard = WORKER_TESTS.lock().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let store = Store::test(dir.path());
    let revision = store.apply(0, Change::Enable(true), 1).unwrap().revision;
    let context = || {
        let mut history = History::default();
        for i in 0..8 {
            history.push(format!("问题 {i}"), format!("回答 \"{i}\"\n下一行"));
        }
        Some(Context {
            store: store.clone(),
            revision,
            history,
            facts: vec!["叫我芽芽".into()],
        })
    };
    let listener = loopback::listen();
    let mode = Mode::Loopback(listener.local_addr().unwrap().port());
    let text = "我不喝咖啡";
    let persona = Persona::custom("叫我船长。\n用短句。").unwrap();
    let rx = send(mode, text.into(), None, context(), persona);
    let (stream, data) = loopback::accept_request(&listener).unwrap();
    let msgs = data["messages"].as_array().unwrap();
    assert_eq!(msgs.len(), 14);
    assert_eq!(data["max_tokens"], 512);
    assert_eq!(data["response_format"], json!({"type":"json_object"}));
    assert_eq!(msgs[0]["role"], "system");
    let system = msgs[0]["content"].as_str().unwrap();
    assert!(system.starts_with(AGENT) && system.contains(CAPABILITIES));
    assert!(system.contains("返回一个 json 对象") && system.ends_with("叫我船长。\n用短句。"));
    assert!(!system.contains("叫我芽芽") && !system.contains(DEFAULT_PERSONA));
    for (i, pair) in msgs[1..13].chunks(2).enumerate() {
        assert_eq!(pair[0]["role"], "user");
        assert_eq!(
            serde_json::from_str::<Value>(pair[0]["content"].as_str().unwrap()).unwrap(),
            json!({"input":format!("问题 {}",i+2)})
        );
        assert_eq!(pair[1]["role"], "assistant");
        assert_eq!(
            serde_json::from_str::<Value>(pair[1]["content"].as_str().unwrap()).unwrap(),
            json!({"reply":format!("回答 \"{}\"\n下一行",i+2),"memories":[]})
        );
    }
    assert_eq!(
        serde_json::from_str::<Value>(msgs[13]["content"].as_str().unwrap()).unwrap(),
        json!({"input":text,"facts":["叫我芽芽"]})
    );
    let result = json!({"reply":"喝杯茶吧。","memories":[{"kind":"preference","topic":"咖啡","text":text},{"kind":"name","topic":"称呼","text":"叫我芽芽"}]});
    let body = json!({"choices":[{"message":{"content":result.to_string()}}]});
    loopback::respond(stream, 200, &body.to_string()).unwrap();
    let response = rx.recv_blocking().unwrap();
    assert_eq!(response.text, "喝杯茶吧。");
    assert_eq!(response.remembered.unwrap().candidates.len(), 1);
    // Worker has no authority to save a response that the UI may discard.
    assert!(store.apply(0, Change::Read, 2).unwrap().facts.is_empty());
    for raw in [
        r#"{"reply":"正文","memories":"wrong"}"#,
        r#"{"reply":"正文","memories":[{"kind":"#,
    ] {
        let rx = send(mode, text.into(), None, context(), Persona::default());
        let (stream, _) = loopback::accept_request(&listener).unwrap();
        let body = json!({"choices":[{"message":{"content":raw}}]});
        loopback::respond(stream, 200, &body.to_string()).unwrap();
        let result = rx.recv_blocking().unwrap();
        assert_eq!(result.text, "正文");
        assert!(result.remembered.unwrap().candidates.is_empty());
    }
    let png = synthetic_png(45);
    let rx = send(
        mode,
        text.into(),
        Some(png.clone()),
        context(),
        Persona::default(),
    );
    let (stream, data) = loopback::accept_request(&listener).unwrap();
    assert_png_turn(&data, Some(text), &png);
    loopback::respond(stream, 200, &body.to_string()).unwrap();
    assert!(rx.recv_blocking().unwrap().remembered.is_none());
    let rx = send(mode, text.into(), None, context(), Persona::default());
    let (stream, _) = loopback::accept_request(&listener).unwrap();
    loopback::respond(stream, 429, "private").unwrap();
    let result = rx.recv_blocking().unwrap();
    assert_eq!(result.text, "请求太频繁，稍后再聊吧。");
    assert!(result.remembered.is_none());
    let rx = send(mode, text.into(), None, context(), Persona::default());
    let (stream, _) = loopback::accept_request(&listener).unwrap();
    store.apply(revision, Change::Enable(false), 3).unwrap();
    loopback::respond(stream, 200, &body.to_string()).unwrap();
    let late = rx.recv_blocking().unwrap();
    assert!(late.remembered.is_none() && late.text.contains("记忆状态"));
    let result = send(mode, text.into(), None, context(), Persona::default())
        .recv_blocking()
        .unwrap();
    assert!(result.remembered.is_none() && result.text.contains("记忆状态"));
    assert_eq!(listener.accept().unwrap_err().kind(), ErrorKind::WouldBlock);
}

fn synthetic_png(red: u8) -> Arc<[u8]> {
    let mut bytes = Vec::new();
    PngEncoder::new(&mut bytes)
        .write_image(&[red, 0, 0, 255], 1, 1, ExtendedColorType::Rgba8)
        .unwrap();
    bytes.into()
}

fn assert_png_turn(data: &Value, message: Option<&str>, png: &[u8]) {
    let mut blocks = Vec::new();
    if let Some(text) = message {
        blocks.push(json!({"type": "text", "text": text}));
    }
    blocks.push(json!({
        "type": "image_url",
        "image_url": {"url": format!("data:image/png;base64,{}", STANDARD.encode(png))},
    }));
    assert_eq!(
        data,
        &json!({
            "model": "deepseek-flash", "stream": false, "thinking": {"type": "disabled"},
            "max_tokens": 256,
            "messages": [
                {"role": "system", "content": system_prompt(&Persona::default(), IMAGE_RULES)},
                {"role": "user", "content": blocks},
            ],
        })
    );
}

#[test]
fn one_png_turn_with_optional_text() {
    let client = client_builder().https_only(true).build().unwrap();
    let png = synthetic_png(17);
    let note = " 这里\n\"怎么看\"🙂？ ";
    for (message, expected) in [(note, Some(note)), ("", None), (" \n\t", None)] {
        let request =
            build_request(&client, "dummy", message, Some(&png), &Persona::default()).unwrap();
        let body = request.body().unwrap().as_bytes().unwrap();
        assert_png_turn(&serde_json::from_slice(body).unwrap(), expected, &png);
    }
    let build = |text: &str| build_request(&client, "dummy", text, Some(&png), &Persona::default());
    assert!(build(&"猫".repeat(INPUT_LIMIT)).is_ok());
    assert!(build(&"猫".repeat(INPUT_LIMIT + 1)).is_err());
}

// Exercise the HTTP reader directly so these cases can run in parallel and
// use a shorter timeout without changing the production worker's deadline.
fn exchange_with(
    timeout: Duration,
    serve: impl FnOnce(TcpStream, Receiver<String>) + Send + 'static,
) -> Result<String, &'static str> {
    let listener = loopback::listen();
    let port = listener.local_addr().unwrap().port();
    let (client, request) = loopback::prepare_local(port, "本机测试", None, Some("dummy")).unwrap();
    let (tx, rx) = async_channel::bounded(1);
    let cancel = rx.clone();
    let server = thread::spawn(move || {
        serve(loopback::accept(&listener, "本机测试").unwrap(), cancel);
    });
    let result =
        execute(&tx, client, request, timeout, &mut Trace::start("test")).and_then(choice_text);
    server.join().unwrap();
    result
}

fn respond(status: u16, body: String) -> Result<String, &'static str> {
    exchange_with(Duration::from_secs(3), move |stream, _| {
        loopback::respond(stream, status, &body).unwrap();
    })
}

#[test]
fn only_message_content_is_displayed() {
    let body =
        json!({"choices":[{"message":{"reasoning_content":"private","content":" 好的。\r\n🙂 "}}]});
    assert_eq!(respond(200, body.to_string()).as_deref(), Ok("好的。\n🙂"));
    for body in [
        "not json",
        "{}",
        r#"{"choices":[{"message":{"content":null}}]}"#,
        r#"{"choices":[{"message":{"content":"a\u0000b"}}]}"#,
    ] {
        assert_eq!(respond(200, body.into()), Err(INVALID_REPLY));
    }
    assert_eq!(
        respond(200, "x".repeat(RESPONSE_LIMIT + 1)),
        Err(INVALID_REPLY)
    );
}

#[test]
fn refuses_redirects_and_never_displays_http_error_bodies() {
    for (status, expected) in [
        (307, "DeepSeek 暂时无法回复。"),
        (401, "请检查 DeepSeek 密钥或权限。"),
        (403, "请检查 DeepSeek 密钥或权限。"),
        (402, "DeepSeek 余额不足。"),
        (429, "请求太频繁，稍后再聊吧。"),
        (500, "DeepSeek 暂时无法回复。"),
    ] {
        assert_eq!(
            respond(status, "private provider error".into()),
            Err(expected)
        );
    }
}

#[test]
fn worker_recovers_only_on_a_new_send() {
    let _guard = WORKER_TESTS.lock().unwrap();
    let listener = loopback::listen();
    let port = listener.local_addr().unwrap().port();
    let no_request = || {
        assert_eq!(listener.accept().unwrap_err().kind(), ErrorKind::WouldBlock);
    };
    let missing = spawn_request(move || loopback::prepare_local(port, "未发送", None, None));
    assert_eq!(
        missing.recv_blocking().unwrap(),
        "无法读取 API Key，请到「设置 → 云端」重新保存。"
    );
    no_request();

    // Reserve the port without listening: connection refused, no external host
    // or changes to the developer's network, and no race with another listener.
    let offline = tokio::net::TcpSocket::new_v4().unwrap();
    offline.bind("127.0.0.1:0".parse().unwrap()).unwrap();
    let refused = loopback::request(
        offline.local_addr().unwrap().port(),
        "无法连接".into(),
        None,
    );
    assert_eq!(refused.recv_blocking().unwrap(), NETWORK_ERROR);

    for (status, expected) in [
        (None, NETWORK_ERROR),
        (Some(200), NETWORK_ERROR),
        (Some(401), "请检查 DeepSeek 密钥或权限。"),
        (Some(429), "请求太频繁，稍后再聊吧。"),
    ] {
        let rx = loopback::request(port, "第一条".into(), None);
        let mut stream = loopback::accept(&listener, "第一条").unwrap();
        // A second send cannot queue up behind the slow one.
        let busy = loopback::request(port, "不应发送".into(), None);
        assert_eq!(
            busy.recv_blocking().unwrap(),
            "上一条请求还在结束，请稍后再发。"
        );
        match status {
            None => drop(stream), // Connection lost before any headers.
            Some(200) => {
                stream
                    .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 64\r\n\r\n{")
                    .unwrap();
                drop(stream); // Connection lost mid-body.
            }
            Some(status) => loopback::respond(stream, status, "private error").unwrap(),
        }
        assert_eq!(rx.recv_blocking().unwrap(), expected);
        no_request();

        let next = loopback::request(port, "重新发送".into(), None);
        let stream = loopback::accept(&listener, "重新发送").unwrap();
        let body = json!({"choices":[{"message":{"content":"已恢复"}}]});
        loopback::respond(stream, 200, &body.to_string()).unwrap();
        assert_eq!(next.recv_blocking().unwrap(), "已恢复");
        no_request();
    }
}

#[test]
fn cancelled_and_failed_pngs_are_not_resubmitted() {
    let _guard = WORKER_TESTS.lock().unwrap();
    let listener = loopback::listen();
    let port = listener.local_addr().unwrap().port();
    let no_request = || {
        assert_eq!(listener.accept().unwrap_err().kind(), ErrorKind::WouldBlock);
    };

    let png = synthetic_png(33);
    let cancelled = loopback::request(port, String::new(), Some(png.clone()));
    let (stream, data) = loopback::accept_request(&listener).unwrap();
    assert_png_turn(&data, None, &png);
    cancelled.close();
    assert!(loopback::disconnected(stream));
    assert!(cancelled.recv_blocking().is_err());
    // Closing the receiver returns immediately; wait until the worker has released single-flight.
    let start = Instant::now();
    while cancelled.sender_count() != 0 {
        assert!(start.elapsed() < Duration::from_secs(3), "cancel stalled");
        thread::sleep(Duration::from_millis(5));
    }
    no_request();

    let png = synthetic_png(66);
    let note = "这是什么？";
    let failed = loopback::request(port, note.into(), Some(png.clone()));
    let (stream, data) = loopback::accept_request(&listener).unwrap();
    assert_png_turn(&data, Some(note), &png);
    loopback::respond(stream, 429, "private error").unwrap();
    assert_eq!(failed.recv_blocking().unwrap(), "请求太频繁，稍后再聊吧。");
    no_request();

    let next = loopback::request(port, "重新发文字".into(), None);
    let stream = loopback::accept(&listener, "重新发文字").unwrap();
    let success = r#"{"choices":[{"message":{"content":"收到了"}}]}"#;
    loopback::respond(stream, 200, success).unwrap();
    assert_eq!(next.recv_blocking().unwrap(), "收到了");
    no_request();

    let png = synthetic_png(99);
    let next = loopback::request(port, String::new(), Some(png.clone()));
    let (stream, data) = loopback::accept_request(&listener).unwrap();
    assert_png_turn(&data, None, &png);
    loopback::respond(stream, 200, success).unwrap();
    assert_eq!(next.recv_blocking().unwrap(), "收到了");
    no_request();
}

#[test]
fn cancelling_while_preparing_png_never_connects() {
    let _guard = WORKER_TESTS.lock().unwrap();
    let listener = loopback::listen();
    let port = listener.local_addr().unwrap().port();
    let png = synthetic_png(17);
    let (tx, rx) = async_channel::bounded::<String>(1);
    let result = run(&tx, &mut Trace::start("test"), move || {
        let prepared = loopback::prepare_local(port, "", Some(&png), Some("dummy")).unwrap();
        drop(rx);
        Ok(prepared)
    });
    assert_eq!(result, Err("已取消。"));
    assert_eq!(listener.accept().unwrap_err().kind(), ErrorKind::WouldBlock);
}

#[test]
fn cancellation_before_exchange_never_connects() {
    let listener = loopback::listen();
    let port = listener.local_addr().unwrap().port();
    let (client, request) = loopback::prepare_local(port, "取消", None, Some("dummy")).unwrap();
    let (tx, rx) = async_channel::bounded::<String>(1);
    drop(rx);
    assert_eq!(
        execute(&tx, client, request, TIMEOUT, &mut Trace::start("test")),
        Err("已取消。")
    );
    assert_eq!(listener.accept().unwrap_err().kind(), ErrorKind::WouldBlock);
}

#[test]
fn cancelling_or_timing_out_interrupts_a_partial_response() {
    for cancel in [true, false] {
        let timeout = if cancel {
            TIMEOUT
        } else {
            Duration::from_millis(300)
        };
        let result = exchange_with(timeout, move |mut stream, rx| {
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 64\r\n\r\n{")
                .unwrap();
            if cancel {
                rx.close();
            }
            assert!(loopback::disconnected(stream));
        });
        assert_eq!(
            result,
            Err(if cancel {
                "已取消。"
            } else {
                TIMEOUT_ERROR
            })
        );
    }
}
