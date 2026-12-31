// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: TDM reserved under EU 2019/790 Art. 4(3), subject to LICENSE

use super::*;
use crate::memory::{Change, Context, History, Store};

#[test]
fn isolated_profile_and_redaction() {
    // The logger is process-wide. Run each policy in a fresh test process so
    // other parallel tests never share a sink or require environment mutation.
    if std::env::var_os("SOVPET_DIAGNOSTICS_CHILD").is_none() {
        for setting in [None, Some("0"), Some("1")] {
            let mut child = std::process::Command::new(std::env::current_exe().unwrap());
            child
                .args([
                    "--exact",
                    "ai::tests::diagnostics::isolated_profile_and_redaction",
                    "--nocapture",
                ])
                .env("SOVPET_DIAGNOSTICS_CHILD", "1")
                .env_remove("SOVPET_LOG_CHAT");
            if let Some(value) = setting {
                child.env("SOVPET_LOG_CHAT", value);
            }
            let result = child.output().unwrap();
            assert!(
                result.status.success(),
                "{}",
                String::from_utf8_lossy(&result.stderr)
            );
            assert!(String::from_utf8_lossy(&result.stdout).contains("1 passed"));
            for stream in [result.stdout, result.stderr] {
                let output = String::from_utf8_lossy(&stream);
                assert!(!output.contains("正文哨兵") && !output.contains("KeyCanary"));
            }
        }
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let logger = crate::diagnostics::start_in(temp.path().into()).unwrap();
    let store = Store::test(temp.path());
    let revision = store.apply(0, Change::Enable(true), 1).unwrap().revision;
    let mut history = History::default();
    history.push("不应复制旧问题".into(), "不应复制旧回复".into());
    let ctx = Context {
        history,
        facts: vec!["不应复制事实".into()],
        revision,
        store,
    };
    let listener = loopback::listen();
    let mode = Mode::Loopback(listener.local_addr().unwrap().port());
    let persona = Persona::custom("性格哨兵").unwrap();
    let rx = send(
        mode,
        "正文哨兵\n伪造行".into(),
        None,
        Some(ctx),
        persona.clone(),
    );
    let (stream, _) = loopback::accept_request(&listener).unwrap();
    let nested = json!({"reply":"回复哨兵", "memories":[{"text":"不应复制候选"}]});
    let body = json!({"choices":[{"message":{"content":nested.to_string(),"reasoning_content":"不应复制推理"}}]});
    loopback::respond(stream, 200, &body.to_string()).unwrap();
    let answer = rx.recv_blocking().unwrap();
    assert_eq!(answer.text, "回复哨兵");
    let id = answer.request_id;

    let rx = send(mode, "SK-KeyCanary".into(), None, None, persona.clone());
    let (stream, data) = loopback::accept_request(&listener).unwrap();
    assert_eq!(
        data["messages"][0]["content"],
        tools::prompt(&persona, TEXT_RULES)
    );
    let body = json!({"choices":[{"message":{"content":"Authorization: Bearer KeyCanary"},"finish_reason":"不应复制结束原因"}]});
    loopback::respond(stream, 200, &body.to_string()).unwrap();
    rx.recv_blocking().unwrap();

    let rx = send(
        mode,
        "不应复制图文问题".into(),
        Some(synthetic_png(3)),
        None,
        persona.clone(),
    );
    let (stream, data) = loopback::accept_request(&listener).unwrap();
    assert_eq!(
        data["messages"][0]["content"],
        system_prompt(&persona, IMAGE_RULES)
    );
    assert_eq!(data["messages"].as_array().unwrap().len(), 2);
    let body = json!({"choices":[{"message":{"content":"不应复制图文回复"}}]});
    loopback::respond(stream, 200, &body.to_string()).unwrap();
    rx.recv_blocking().unwrap();
    let rx = greeting(mode, Away::HourOrMore, 12, persona.clone());
    let (stream, data) = loopback::accept_request(&listener).unwrap();
    assert_eq!(
        data["messages"][0]["content"],
        system_prompt(&persona, GREETING_RULES)
    );
    assert_eq!(data["messages"].as_array().unwrap().len(), 2);
    loopback::respond(stream, 429, "不应复制错误正文").unwrap();
    assert!(rx.recv_blocking().is_err());
    let rx = send(mode, "空回复测试".into(), None, None, Persona::default());
    let (stream, _) = loopback::accept_request(&listener).unwrap();
    let body = json!({"choices":[{"message":{"content":""}, "finish_reason":"length"}], "usage":{"total_tokens":321}});
    loopback::respond(stream, 200, &body.to_string()).unwrap();
    assert_eq!(rx.recv_blocking().unwrap().text, EMPTY_REPLY);
    let rx = send(mode, "取消测试".into(), None, None, Persona::default());
    let (stream, _) = loopback::accept_request(&listener).unwrap();
    rx.close();
    assert!(loopback::disconnected(stream));
    let start = Instant::now();
    while rx.sender_count() != 0 {
        assert!(start.elapsed() < Duration::from_secs(3));
        thread::yield_now();
    }
    drop(logger);

    let logs = temp.path().join("Sovpet/logs");
    assert_eq!(std::fs::read_dir(&logs).unwrap().count(), 1);
    let debug = cfg!(debug_assertions);
    let profile = if debug { "debug" } else { "release" };
    let mut log = String::new();
    for file in std::fs::read_dir(logs.join(profile)).unwrap() {
        log.push_str(&std::fs::read_to_string(file.unwrap().path()).unwrap());
    }
    assert!(log.contains(&format!(
        "request.start id={id} source=text model=deepseek-flash"
    )));
    assert!(log.contains(&format!(
        "request.end id={id} status=200 result=ok elapsed_ms="
    )));
    assert!(log.contains("source=image") && log.contains("source=return"));
    assert!(log.contains(" WARN ") && log.contains("status=429 result=http_error"));
    assert!(log.contains("result=cancelled"));
    assert!(log.contains("status=200 result=empty"));
    assert_eq!(log.contains("finish=length"), debug);
    assert_eq!(log.contains("total_tokens=321"), debug);
    assert_eq!(log.contains(" DEBUG "), debug);
    assert_eq!(log.contains("turns=1 facts=1"), debug);
    let bodies = debug && std::env::var("SOVPET_LOG_CHAT").as_deref() != Ok("0");
    assert_eq!(log.contains("chat.body"), bodies);
    assert_eq!(log.contains("正文哨兵\\n伪造行"), bodies);
    assert_eq!(log.contains("回复哨兵"), bodies);
    assert_eq!(
        log.matches("[redacted]").count(),
        if bodies { 2 } else { 0 }
    );
    for forbidden in [
        "不应复制",
        "KeyCanary",
        "性格哨兵",
        "\n伪造行",
        "Bearer",
        "dummy",
        "data:image",
        "base64",
        "Authorization",
        "messages",
        "system",
        "choices",
    ] {
        assert!(!log.contains(forbidden), "unsafe log field");
    }
}
