// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: TDM reserved under EU 2019/790 Art. 4(3), subject to LICENSE

use super::*;
use crate::memory::{Change, Context, History, Store};

fn call(name: &str, args: Value) -> Value {
    json!({"finish_reason":"tool_calls", "message":{
        "role":"assistant", "content":null, "reasoning_content":"not for replay",
        "tool_calls":[{"id":"call_1", "type":"function",
            "function":{"name":name,"arguments":args.to_string()}}]
    }})
}

fn respond_choice(stream: TcpStream, choice: Value) {
    loopback::respond(stream, 200, &json!({"choices":[choice]}).to_string()).unwrap();
}

#[test]
fn clock_returns_only_date_weekday_and_time_and_stops_after_one_followup() {
    let _guard = WORKER_TESTS.lock().unwrap();
    let listener = loopback::listen();
    let mode = Mode::Loopback(listener.local_addr().unwrap().port());
    let dir = tempfile::tempdir().unwrap();
    let store = Store::test(dir.path());
    let revision = store.apply(0, Change::Enable(true), 1).unwrap().revision;
    for memory in [false, true] {
        let ctx = memory.then(|| Context {
            history: History::default(),
            facts: vec!["叫我小明".into()],
            revision,
            store: store.clone(),
        });
        let rx = send(mode, "现在几点？".into(), None, ctx, Persona::default());
        let (stream, initial) = loopback::accept_request(&listener).unwrap();
        let tools = initial["tools"].as_array().unwrap();
        assert_eq!(tools.len(), 2);
        assert_eq!(tools[0]["function"]["name"], "get_local_datetime");
        assert_eq!(tools[1]["function"]["name"], "set_reminder");
        respond_choice(stream, call("get_local_datetime", json!({})));
        let (stream, next) = loopback::accept_request(&listener).unwrap();
        assert!(next.get("tools").is_none());
        assert_eq!(next["response_format"], initial["response_format"]);
        assert_eq!(next["max_tokens"], initial["max_tokens"]);
        let msgs = next["messages"].as_array().unwrap();
        assert_eq!(msgs.len(), 4);
        assert_eq!(&msgs[..2], initial["messages"].as_array().unwrap());
        assert_eq!(
            msgs[2],
            json!({"role":"assistant","content":null,"tool_calls":[{
                "id":"call_1", "type":"function", "function":{"name":"get_local_datetime","arguments":"{}"}
            }]})
        );
        assert_eq!(msgs[3]["role"], "tool");
        assert_eq!(msgs[3]["tool_call_id"], "call_1");
        let time = msgs[3]["content"].as_str().unwrap();
        let shape: String = time
            .chars()
            .map(|c| if c.is_ascii_digit() { '0' } else { c })
            .collect();
        assert!(
            "日一二三四五六"
                .chars()
                .any(|day| shape == format!("0000-00-00 星期{day} 00:00:00"))
        );
        let reply = if memory {
            r#"{"reply":"十点了。","memories":[]}"#
        } else {
            "十点了。"
        };
        respond_choice(stream, json!({"message":{"content":reply}}));
        let answer = rx.recv_blocking().unwrap();
        assert_eq!(answer.text, "十点了。");
        assert_eq!(answer.remembered.is_some(), memory);
        assert!(answer.reminder.is_none());
    }
    assert_eq!(listener.accept().unwrap_err().kind(), ErrorKind::WouldBlock);
}

#[test]
fn reminder_is_a_local_proposal_not_another_request_or_long_term_fact() {
    let _guard = WORKER_TESTS.lock().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let store = Store::test(dir.path());
    let revision = store.apply(0, Change::Enable(true), 1).unwrap().revision;
    let listener = loopback::listen();
    let mode = Mode::Loopback(listener.local_addr().unwrap().port());
    for (text, args, expected) in [
        ("五分钟后提醒我", json!({"delay_seconds":300}), "时间到啦！"),
        (
            "五分钟后提醒我喝水",
            json!({"delay_seconds":300,"message":"喝水"}),
            "提醒：喝水",
        ),
    ] {
        let ctx = Context {
            history: History::default(),
            facts: vec![],
            store: store.clone(),
            revision,
        };
        let rx = send(mode, text.into(), None, Some(ctx), Persona::default());
        let (stream, _) = loopback::accept_request(&listener).unwrap();
        respond_choice(stream, call("set_reminder", args));
        let answer = rx.recv_blocking().unwrap();
        assert!(answer.text.starts_with("已设提醒：5 分钟后"));
        assert!(answer.remembered.unwrap().candidates.is_empty());
        let reminder = answer.reminder.unwrap();
        assert_eq!(reminder.delay(), Duration::from_secs(300));
        assert_eq!(reminder.bubble(), expected);
        assert_eq!(listener.accept().unwrap_err().kind(), ErrorKind::WouldBlock);
    }
}

#[test]
fn a_spoken_promise_never_counts_as_a_timer() {
    let _guard = WORKER_TESTS.lock().unwrap();
    let listener = loopback::listen();
    let mode = Mode::Loopback(listener.local_addr().unwrap().port());
    let rx = send(
        mode,
        "五分钟后提醒我".into(),
        None,
        None,
        Persona::default(),
    );
    let (stream, _) = loopback::accept_request(&listener).unwrap();
    respond_choice(stream, json!({"message":{"content":"好，交给我。"}}));
    let answer = rx.recv_blocking().unwrap();
    assert!(answer.text.contains("未设置提醒") && answer.reminder.is_none());
    assert_eq!(listener.accept().unwrap_err().kind(), ErrorKind::WouldBlock);
}

#[test]
fn rejects_unknown_truncated_parallel_unrelated_and_unbounded_calls() {
    let input = "五分钟后提醒我喝水";
    let valid = call("set_reminder", json!({"delay_seconds":300}));
    for unrelated in [
        "你好",
        "叫我小明",
        "不用提醒我，五分钟就好",
        "每天提醒我喝水五分钟",
    ] {
        assert!(tools::parse(&valid, unrelated).is_err());
    }
    for args in [
        json!({}),
        json!({"delay_seconds":0}),
        json!({"delay_seconds":-1}),
        json!({"delay_seconds":1.5}),
        json!({"delay_seconds":604801}),
        json!({"delay_seconds":300,"message":"旧资料"}),
        json!({"delay_seconds":300,"repeat":true}),
    ] {
        assert!(tools::parse(&call("set_reminder", args), input).is_err());
    }
    let mut parallel = valid.clone();
    parallel["message"]["tool_calls"]
        .as_array_mut()
        .unwrap()
        .push(valid["message"]["tool_calls"][0].clone());
    let mut truncated = valid.clone();
    truncated["finish_reason"] = json!("length");
    let mut broken = valid;
    broken["message"]["tool_calls"][0]["function"]["arguments"] = json!("{");
    for invalid in [
        parallel,
        truncated,
        broken,
        call("other", json!({})),
        call("get_local_datetime", json!({"zone":1})),
    ] {
        assert!(tools::parse(&invalid, input).is_err());
    }
}

#[test]
fn no_tool_execution_in_images_greetings_or_the_clock_followup() {
    let _guard = WORKER_TESTS.lock().unwrap();
    let listener = loopback::listen();
    let mode = Mode::Loopback(listener.local_addr().unwrap().port());
    let clock = || call("get_local_datetime", json!({}));
    let rx = greeting(mode, Away::HourOrMore, 10, Persona::default());
    let (stream, body) = loopback::accept_request(&listener).unwrap();
    assert!(body.get("tools").is_none());
    respond_choice(stream, clock());
    assert!(rx.recv_blocking().is_err());
    for png in [Some(synthetic_png(42)), None] {
        let image = png.is_some();
        let rx = send(mode, "五分钟后提醒我".into(), png, None, Persona::default());
        let (mut stream, body) = loopback::accept_request(&listener).unwrap();
        assert_eq!(body.get("tools").is_none(), image);
        if !image {
            respond_choice(stream, clock());
            (stream, _) = loopback::accept_request(&listener).unwrap();
        }
        respond_choice(stream, call("set_reminder", json!({"delay_seconds":300})));
        let answer = rx.recv_blocking().unwrap();
        assert!(answer.reminder.is_none() && answer.remembered.is_none());
        assert_eq!(answer.text, INVALID_REPLY);
        assert_eq!(listener.accept().unwrap_err().kind(), ErrorKind::WouldBlock);
    }
    let rx = send(mode, "查时间".into(), None, None, Persona::default());
    let (first, _) = loopback::accept_request(&listener).unwrap();
    respond_choice(first, clock());
    let (second, _) = loopback::accept_request(&listener).unwrap();
    rx.close();
    assert!(loopback::disconnected(second));
    assert_eq!(listener.accept().unwrap_err().kind(), ErrorKind::WouldBlock);
}
