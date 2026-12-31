// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: TDM reserved under EU 2019/790 Art. 4(3), subject to LICENSE

//! Exercise both real windows and the transport, with an isolated database.

use super::*;
use crate::{
    ai::loopback,
    desktop::{
        self,
        settings_panel::{Confirm, Panel},
    },
    memory::{Change, Store},
    platform::tray::Command,
};
use serde_json::{Value, json};
use std::net::{TcpListener, TcpStream};

#[test]
#[ignore = "requires an unlocked Windows desktop and Explorer tray"]
fn memory_in_real_windows() {
    run_loopback(exercise);
}

#[test]
#[ignore = "requires an unlocked Windows desktop and Explorer tray"]
fn reminders_in_real_windows() {
    run_loopback(exercise_reminders);
}

fn run_loopback(
    check: impl AsyncFnOnce(WindowHandle<Pet>, &TcpListener, &mut AsyncApp) -> Result<()> + 'static,
) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::test(dir.path());
    let server = loopback::listen();
    let mode = Mode::Loopback(server.local_addr().unwrap().port());
    let result = Rc::new(RefCell::new(None));
    let outcome = result.clone();
    gpui::Application::new().run(move |cx| {
        desktop::open_with_store(cx, crate::skin::Skin::embedded().unwrap(), mode, store).unwrap();
        let pet = cx
            .windows()
            .into_iter()
            .find_map(|w| w.downcast::<Pet>())
            .unwrap();
        cx.spawn(async move |cx| {
            outcome.replace(Some(check(pet, &server, cx).await));
            let _ = pet.update(cx, |_, window, _| window.remove_window());
        })
        .detach();
    });
    result.take().expect("pet closed early").unwrap();
}

fn command(pet: WindowHandle<Pet>, cx: &AsyncApp, cmd: Command) -> Result<()> {
    pet.read_with(cx, |p, _| p.tray.command_for_test(cmd))
}

async fn panel(pet: WindowHandle<Pet>, cx: &mut AsyncApp) -> Result<WindowHandle<Panel>> {
    command(pet, cx, Command::Memory)?;
    wait_for(cx, "memory panel", |cx| {
        pet.read_with(cx, |p, cx| {
            p.settings_panel.is_some() && !p.journal.read(cx).busy && p.pane.is_none()
        })
        .unwrap_or(false)
    })
    .await?;
    pet.read_with(cx, |p, _| p.settings_panel.unwrap())
}

async fn confirm(
    pet: WindowHandle<Pet>,
    panel: WindowHandle<Panel>,
    action: Confirm,
    cx: &mut AsyncApp,
) -> Result<()> {
    panel.update(cx, |p, _, cx| p.ask(action, cx))?;
    Timer::after(Duration::from_millis(75)).await;
    panel.update(cx, |p, _, cx| p.confirm(cx))?;
    wait_for(cx, "memory write", |cx| {
        pet.read_with(cx, |p, cx| !p.journal.read(cx).busy)
            .unwrap_or(false)
    })
    .await?;
    ensure!(!pet.read_with(cx, |p, cx| p.journal.read(cx).failed)?);
    Ok(())
}

fn type_text(hwnd: HWND, text: &str) {
    for unit in text.encode_utf16() {
        unsafe {
            SendMessageW(hwnd, WM_CHAR, Some(WPARAM(unit as usize)), Some(LPARAM(1)));
        }
    }
    unsafe {
        SendMessageW(
            hwnd,
            WM_KEYDOWN,
            Some(WPARAM(0x0d)),
            Some(LPARAM(0x001c0001)),
        );
    }
}

async fn send(
    pet: WindowHandle<Pet>,
    server: &TcpListener,
    text: &str,
    cx: &mut AsyncApp,
) -> Result<(TcpStream, Value)> {
    open(pet, cx)?;
    let source = pet.read_with(cx, |p, _| p.pane.unwrap().window)?;
    let hwnd = activate_for_test(source, cx).await?;
    type_text(hwnd, text);
    let server = server.try_clone()?;
    cx.background_executor()
        .spawn(async move { loopback::accept_request(&server) })
        .await
}

async fn respond(
    pet: WindowHandle<Pet>,
    stream: TcpStream,
    text: &str,
    items: Value,
    cx: &mut AsyncApp,
) -> Result<()> {
    let content = json!({"reply":text,"memories":items});
    let body = json!({"choices":[{"message":{"content":content.to_string()}}]});
    loopback::respond(stream, 200, &body.to_string())?;
    wait_reply(pet, text, cx).await
}

async fn wait_reply(pet: WindowHandle<Pet>, text: &str, cx: &mut AsyncApp) -> Result<()> {
    wait_for(cx, "completed visible reply", |cx| {
        let Ok(Some(pane)) = pet.read_with(cx, |p, cx| p.pane.filter(|_| !p.journal.read(cx).busy))
        else {
            return false;
        };
        pane.window
            .update(cx, |_, w, cx| {
                w.root::<Reply>()
                    .flatten()
                    .is_some_and(|r| r.read(cx).text.as_ref() == text)
            })
            .unwrap_or(false)
    })
    .await
}

async fn schedule(
    pet: WindowHandle<Pet>,
    server: &TcpListener,
    cx: &mut AsyncApp,
    seconds: u64,
    expected: &str,
) -> Result<()> {
    let (stream, request) = send(pet, server, &format!("{seconds} 秒后提醒我喝水"), cx).await?;
    ensure!(request["tools"][1]["function"]["name"] == "set_reminder");
    let args = json!({"delay_seconds":seconds,"message":"喝水"});
    let body = json!({"choices":[{"finish_reason":"tool_calls","message":{"content":null,"tool_calls":[{
        "id":"call_1", "type":"function", "function":{"name":"set_reminder","arguments":args.to_string()}
    }]}}]});
    loopback::respond(stream, 200, &body.to_string())?;
    wait_reply(pet, expected, cx).await?;
    ensure!(pet.read_with(cx, |p, _| p.reminder.is_some())?);
    Ok(())
}

async fn exercise_reminders(
    pet: WindowHandle<Pet>,
    server: &TcpListener,
    cx: &mut AsyncApp,
) -> Result<()> {
    let ready = |cx: &AsyncApp| {
        pet.read_with(cx, |p, cx| {
            p.motion.visible && p.motion.unlocked && !p.journal.read(cx).busy
        })
        .unwrap_or(false)
    };
    wait_for(cx, "ready", |cx| ready(cx)).await?;
    let pending = |cx: &AsyncApp| {
        pet.read_with(cx, |p, _| p.reminder.is_some())
            .unwrap_or(false)
    };
    let shown = |cx: &AsyncApp| {
        pet.read_with(cx, |p, _| {
            p.pane.is_some_and(|pane| pane.kind == Kind::Reminder)
        })
        .unwrap_or(false)
    };
    pet.read_with(cx, |p, _| p.tray.set_quiet(true))?;
    let short = "已设提醒：1 秒后喝水。";
    schedule(pet, server, cx, 1, short).await?;
    // Leaving the confirmation open must not block delivery. No new cloud turn.
    wait_for(cx, "reminder instead of confirmation", |cx| shown(cx)).await?;
    ensure!(!pending(cx));
    let bubble = pet.read_with(cx, |p, _| p.pane.unwrap().window)?;
    ensure!(bubble.update(cx, |_, w, cx| {
        !w.is_window_active()
            && w.root::<Aside>()
                .flatten()
                .is_some_and(|r| r.read(cx).0.as_ref() == "提醒：喝水")
    })?);
    schedule(pet, server, cx, 1, short).await?;
    desktop::set_pet_visible(pet, cx, false)?;
    Timer::after(Duration::from_millis(1100)).await;
    ensure!(pending(cx) && !shown(cx));
    desktop::set_pet_visible(pet, cx, true)?;
    wait_for(cx, "overdue after restore", |cx| shown(cx)).await?;
    ensure!(!pending(cx));
    schedule(pet, server, cx, 1, short).await?;
    let hwnd = native(pet.into(), cx)?;
    let session = |event: u32| unsafe {
        SendMessageW(
            hwnd,
            WM_WTSSESSION_CHANGE,
            Some(WPARAM(event as usize)),
            None,
        );
    };
    session(WTS_SESSION_LOCK);
    wait_for(cx, "locked", |cx| !ready(cx)).await?;
    Timer::after(Duration::from_millis(1100)).await;
    ensure!(pending(cx) && !shown(cx));
    session(WTS_SESSION_UNLOCK);
    wait_for(cx, "overdue after unlock", |cx| shown(cx)).await?;
    ensure!(!pending(cx));
    schedule(pet, server, cx, 1, short).await?;
    open(pet, cx)?;
    Timer::after(Duration::from_millis(1100)).await;
    ensure!(
        pending(cx)
            && pet.read_with(cx, |p, _| p
                .pane
                .is_some_and(|pane| pane.kind.is_composer()))?
    );
    pet.update(cx, |p, _, cx| p.dismiss_chat(cx))?;
    wait_for(cx, "after composer closes", |cx| shown(cx)).await?;
    let long = "已设提醒：5 分钟后喝水。";
    schedule(pet, server, cx, 300, long).await?;
    schedule(
        pet,
        server,
        cx,
        1,
        "已有一个提醒。请先在托盘取消，再设新的。",
    )
    .await?;
    command(pet, cx, Command::CancelReminder)?;
    wait_for(cx, "tray cancellation", |cx| !pending(cx)).await?;
    schedule(pet, server, cx, 1, short).await?;
    command(pet, cx, Command::NewConversation)?;
    wait_for(cx, "new chat cancels timer", |cx| !pending(cx)).await?;
    Timer::after(Duration::from_millis(1100)).await;
    ensure!(!shown(cx));
    ensure!(server.accept().unwrap_err().kind() == std::io::ErrorKind::WouldBlock);
    Ok(())
}

fn last(body: &Value) -> Value {
    let msg = body["messages"].as_array().unwrap().last().unwrap();
    serde_json::from_str(msg["content"].as_str().unwrap()).unwrap()
}

async fn exercise(pet: WindowHandle<Pet>, server: &TcpListener, cx: &mut AsyncApp) -> Result<()> {
    wait_for(cx, "ready", |cx| {
        pet.read_with(cx, |p, cx| {
            p.motion.visible && p.motion.unlocked && !p.journal.read(cx).busy
        })
        .unwrap_or(false)
    })
    .await?;
    let journal = pet.read_with(cx, |p, _| p.journal.clone())?;
    let page = panel(pet, cx).await?;
    ensure!(!journal.read_with(cx, |j, _| j.enabled())?);
    confirm(pet, page, Confirm::Enable, cx).await?;
    let input = "我不喝咖啡";
    let (stream, body) = send(pet, server, input, cx).await?;
    ensure!(last(&body) == json!({"input":input,"facts":[]}));
    respond(
        pet,
        stream,
        "记下了。",
        json!([{"kind":"preference","topic":"咖啡","text":input}]),
        cx,
    )
    .await?;
    ensure!(journal.read_with(cx, |j, _| j.book.facts.len())? == 1);
    desktop::set_pet_visible(pet, cx, false)?;
    desktop::set_pet_visible(pet, cx, true)?;
    let hwnd = native(pet.into(), cx)?;
    for (event, expected) in [(WTS_SESSION_LOCK, false), (WTS_SESSION_UNLOCK, true)] {
        unsafe {
            SendMessageW(
                hwnd,
                WM_WTSSESSION_CHANGE,
                Some(WPARAM(event as usize)),
                None,
            );
        }
        wait_for(cx, "session transition", |cx| {
            pet.read_with(cx, |p, _| p.motion.unlocked == expected)
                .unwrap_or(false)
        })
        .await?;
    }
    let (stream, body) = send(pet, server, "咖啡呢", cx).await?;
    ensure!(
        body["messages"].as_array().unwrap().len() == 4 && last(&body)["facts"] == json!([input])
    );
    // Replay only the displayed reply, not the previous model's candidates.
    let assistant = &body["messages"][2];
    ensure!(assistant["role"] == "assistant");
    ensure!(
        serde_json::from_str::<Value>(assistant["content"].as_str().unwrap())?
            == json!({"reply":"记下了。","memories":[]})
    );
    loopback::respond(stream, 200, r#"{"choices":[{"message":{"content":""}}]}"#)?;
    wait_reply(pet, "DeepSeek 返回了空回复，请手动重发。", cx).await?;
    let (stream, retry) = send(pet, server, "咖啡呢", cx).await?;
    ensure!(retry == body, "empty reply changed the next turn");
    respond(pet, stream, "换个口味。", json!([]), cx).await?;
    command(pet, cx, Command::NewConversation)?;
    wait_for(cx, "new conversation closes chat", |cx| {
        pet.read_with(cx, |p, _| p.pane.is_none()).unwrap_or(false)
    })
    .await?;
    let (stream, body) = send(pet, server, "咖啡呢", cx).await?;
    ensure!(
        body["messages"].as_array().unwrap().len() == 2 && last(&body)["facts"] == json!([input])
    );
    respond(pet, stream, "你不喝。", json!([]), cx).await?;
    let page = panel(pet, cx).await?;
    page.update(cx, |p, w, cx| p.edit("咖啡".into(), input.into(), w, cx))?;
    Timer::after(Duration::from_millis(150)).await;
    let hwnd = activate_for_test(page.into(), cx).await?;
    page.update(cx, |_, w, cx| {
        w.dispatch_action(Box::new(Edit::SelectAll), cx)
    })?;
    Timer::after(Duration::from_millis(50)).await;
    type_text(hwnd, "只喝低因咖啡");
    wait_for(cx, "correction stored", |cx| {
        journal
            .read_with(cx, |j, _| !j.busy && j.book.facts[0].text == "只喝低因咖啡")
            .unwrap_or(false)
    })
    .await?;
    let (stream, body) = send(pet, server, "我喜欢咖啡", cx).await?;
    ensure!(
        body["messages"].as_array().unwrap().len() == 2
            && last(&body)["facts"] == json!(["只喝低因咖啡"])
    );
    respond(
        pet,
        stream,
        "今天想喝哪种？",
        json!([{"kind":"preference","topic":"咖啡","text":"我喜欢咖啡"}]),
        cx,
    )
    .await?;
    let _page = panel(pet, cx).await?;
    ensure!(
        journal.read_with(cx, |j, _| j.book.facts[0].pending.as_deref()
            == Some("我喜欢咖啡"))?
    );
    let (stream, body) = send(pet, server, "喝咖啡吗", cx).await?;
    ensure!(last(&body)["facts"] == json!([]));
    ensure!(body["messages"].as_array().unwrap().len() == 2);
    // Open management before the pending answer can be accepted.
    let page = panel(pet, cx).await?;
    ensure!(
        cx.background_executor()
            .spawn(async move { loopback::disconnected(stream) })
            .await
    );
    confirm(pet, page, Confirm::Delete("咖啡".into()), cx).await?;
    let (stream, body) = send(pet, server, "咖啡呢", cx).await?;
    ensure!(last(&body)["facts"] == json!([]) && body["messages"].as_array().unwrap().len() == 2);
    respond(pet, stream, "喝水吧。", json!([]), cx).await?;
    let _page = panel(pet, cx).await?;
    ensure!(journal.read_with(cx, |j, _| j.request("继续").unwrap().history.turns().len())? == 1);
    journal.update(cx, |j, cx| j.apply(Change::Enable(false), cx))?;
    wait_for(cx, "switch off", |cx| {
        journal
            .read_with(cx, |j, _| !j.busy && !j.enabled())
            .unwrap_or(false)
    })
    .await?;
    let (stream, body) = send(pet, server, "再来", cx).await?;
    ensure!(
        body["max_tokens"] == 256
            && body["messages"][1]["content"] == "再来"
            && body.get("response_format").is_none()
    );
    loopback::respond(stream, 200, r#"{"choices":[{"message":{"content":"好"}}]}"#)?;
    let page = panel(pet, cx).await?;
    confirm(pet, page, Confirm::Enable, cx).await?;
    ensure!(journal.read_with(cx, |j, _| {
        j.request("继续").unwrap().history.turns().is_empty()
    })?);
    desktop::set_pet_visible(pet, cx, false)?;
    ensure!(pet.read_with(cx, |p, _| p.settings_panel.is_none())?);
    Ok(())
}
