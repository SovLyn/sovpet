// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: TDM reserved under EU 2019/790 Art. 4(3), subject to LICENSE

use std::{
    io::{BufRead, BufReader, Write},
    net::{TcpListener, TcpStream},
    thread,
};

use super::*;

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
    let request = build_request(&client, "dummy", message).unwrap();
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
            "messages": [
                {"role": "system", "content": DEFAULT_SYSTEM_PROMPT},
                {"role": "user", "content": message},
            ],
        })
    );
    assert!(build_request(&client, "dummy", " \n").is_err());
    assert!(build_request(&client, "dummy", &"猫".repeat(2000)).is_ok());
    assert!(build_request(&client, "dummy", &"猫".repeat(2001)).is_err());
    assert_eq!(TIMEOUT, Duration::from_secs(30));
}

// Exercise the actual client and body reader. Only tests may replace the fixed
// URL, and they do so before execution, using a loopback listener and fake key.
fn loopback(
    timeout: Duration,
    serve: impl FnOnce(TcpStream, Receiver<String>) + Send + 'static,
) -> Result<String, &'static str> {
    let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
    let client = client_builder().build().unwrap();
    let mut request = build_request(&client, "dummy", "本机测试").unwrap();
    *request.url_mut() = format!("http://{}/chat/completions", listener.local_addr().unwrap())
        .parse()
        .unwrap();
    let (tx, rx) = async_channel::bounded(1);
    let cancel = rx.clone();
    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut reader = BufReader::new(&mut stream);
        let mut length = None;
        for line in reader.by_ref().lines() {
            let line = line.unwrap();
            if line.is_empty() {
                break;
            }
            if let Some(n) = line.to_ascii_lowercase().strip_prefix("content-length: ") {
                length = Some(n.parse::<usize>().unwrap());
            }
        }
        let mut body = vec![0; length.unwrap()];
        reader.read_exact(&mut body).unwrap();
        let data = serde_json::from_slice::<Value>(&body).unwrap();
        let messages = data["messages"].as_array().unwrap();
        assert_eq!(messages.len(), 2);
        assert_eq!(messages[0]["role"], "system");
        assert!(!messages[0]["content"].as_str().unwrap().trim().is_empty());
        assert_eq!(messages[1], json!({"role": "user", "content": "本机测试"}));
        serve(stream, cancel);
    });
    let result = execute(&tx, client, request, timeout);
    server.join().unwrap();
    result
}

fn respond(status: u16, body: String) -> Result<String, &'static str> {
    loopback(Duration::from_secs(3), move |mut stream, _| {
        write!(stream, "HTTP/1.1 {status} Test\r\nConnection: close\r\nLocation: /other\r\nContent-Length: {}\r\n\r\n{body}", body.len()).unwrap();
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
        r#"{"choices":[{"message":{"content":" "}}]}"#,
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
    for status in [307, 401, 402, 429, 500] {
        let error = respond(status, "private provider error".into()).unwrap_err();
        assert!(!error.contains("private"));
        assert_ne!(error, NETWORK_ERROR);
        assert_ne!(error, TIMEOUT_ERROR);
    }
}

#[test]
fn cancelling_or_timing_out_interrupts_a_partial_response() {
    for cancel in [true, false] {
        let timeout = if cancel {
            TIMEOUT
        } else {
            Duration::from_millis(300)
        };
        let result = loopback(timeout, move |mut stream, rx| {
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 64\r\n\r\n{")
                .unwrap();
            if cancel {
                rx.close();
            }
            let closed = stream.read(&mut [0; 1]);
            assert!(
                matches!(closed, Ok(0))
                    || closed.is_err_and(|e| e.kind() == ErrorKind::ConnectionReset)
            );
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
