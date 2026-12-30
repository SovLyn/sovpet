// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: TDM reserved under EU 2019/790 Art. 4(3), subject to LICENSE

//! Keep each HTTP response pending until the desktop action has actually run.

use std::net::{TcpListener, TcpStream};

use windows::Win32::UI::WindowsAndMessaging::{
    GetWindowRect, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE,
};

use super::*;
use crate::{ai::loopback, desktop};

#[test]
#[ignore = "opens real chat windows; requires an unlocked desktop and Explorer tray"]
fn loopback_chat_in_real_windows() {
    let server = loopback::listen();
    let mode = Mode::Loopback(server.local_addr().unwrap().port());
    let outcome = Rc::new(RefCell::new(None));
    let result = outcome.clone();
    gpui::Application::new().run(move |cx| {
        desktop::open(cx, crate::skin::Skin::embedded().unwrap(), mode).unwrap();
        let pet = cx
            .windows()
            .into_iter()
            .find_map(|w| w.downcast::<Pet>())
            .unwrap();
        cx.spawn(async move |cx| {
            let check = exercise(pet, &server, cx).await;
            result.replace(Some((check, Instant::now())));
            // Exercise the tray command, not a direct teardown of the test app.
            let _ = pet.read_with(cx, |pet, _| pet.tray.quit_for_test());
            Timer::after(Duration::from_secs(3)).await;
            let _ = cx.update(|cx| cx.quit()); // bound a broken quit path
        })
        .detach();
    });
    let (check, start) = outcome.take().expect("pet exited during the test");
    let pending = check.unwrap();
    assert!(start.elapsed() < Duration::from_secs(3), "quit stalled");
    assert!(loopback::disconnected(pending), "quit left HTTP open");
}

fn has_text(pet: WindowHandle<Pet>, cx: &mut AsyncApp, expected: &str) -> bool {
    let Ok(Some(pane)) = pet.read_with(cx, |pet, _| pet.pane) else {
        return false;
    };
    pane.window
        .update(cx, |_, window, cx| {
            window
                .root::<Reply>()
                .flatten()
                .is_some_and(|r| r.read(cx).text.as_ref() == expected)
        })
        .unwrap_or(false)
}

async fn send(
    pet: WindowHandle<Pet>,
    server: &TcpListener,
    cx: &mut AsyncApp,
) -> Result<(HWND, TcpStream)> {
    let hwnd = reopen_and_send(pet, cx).await?;
    let listener = server.try_clone()?;
    let stream = cx
        .background_executor()
        .spawn(async move { loopback::accept(&listener, "好") })
        .await?;
    ensure!(has_text(pet, cx, "…"));
    Ok((hwnd, stream))
}

fn rect(hwnd: HWND) -> Result<RECT> {
    let mut bounds = RECT::default();
    unsafe { GetWindowRect(hwnd, &mut bounds)? };
    Ok(bounds)
}

async fn drag(hwnd: HWND, bubble: HWND, cx: &mut AsyncApp) -> Result<()> {
    let start = rect(hwnd)?;
    let before = rect(bubble)?;
    let center = (start.right - start.left) / 2;
    let mouse = |message, button, x, y| unsafe {
        let coords = LPARAM(((y << 16) | x) as isize);
        SendMessageW(hwnd, message, Some(WPARAM(button)), Some(coords));
    };
    mouse(WM_MOUSEMOVE, 0, center, center);
    mouse(WM_LBUTTONDOWN, 1, center, center);
    mouse(WM_MOUSEMOVE, 1, center - 24, center - 12);
    wait_for(cx, "drag during request", |_| {
        rect(hwnd).is_ok_and(|r| r.left == start.left - 24 && r.top == start.top - 12)
    })
    .await?;
    mouse(WM_LBUTTONUP, 0, center, center);
    wait_for(cx, "waiting bubble follows drop", |_| {
        rect(bubble).is_ok_and(|r| r != before)
    })
    .await
}

async fn exercise(
    pet: WindowHandle<Pet>,
    server: &TcpListener,
    cx: &mut AsyncApp,
) -> Result<TcpStream> {
    wait_for(cx, "pet ready", |cx| {
        pet.read_with(cx, |pet, _| pet.motion.visible && pet.motion.unlocked)
            .unwrap_or(false)
    })
    .await?;
    let hwnd = native(pet.into(), cx)?;
    for (status, expected) in [
        (None, "暂时连不上 DeepSeek。"),
        (Some(401), "请检查 DeepSeek 密钥或权限。"),
        (Some(429), "请求太频繁，稍后再聊吧。"),
    ] {
        let (_, stream) = send(pet, server, cx).await?;
        match status {
            None => drop(stream),
            Some(code) => loopback::respond(stream, code, "private error")?,
        }
        wait_for(cx, "fixed error message", |cx| has_text(pet, cx, expected)).await?;
    }

    let (bubble, stream) = send(pet, server, cx).await?;
    drag(hwnd, bubble, cx).await?;
    ensure!(has_text(pet, cx, "…"));
    let success = r#"{"choices":[{"message":{"content":"已恢复"}}]}"#;
    loopback::respond(stream, 200, success)?;
    wait_for(cx, "reply after drag", |cx| has_text(pet, cx, "已恢复")).await?;
    ensure!(native(pet.read_with(cx, |pet, _| pet.pane.unwrap().window)?, cx)? == bubble);

    let session = |event| unsafe {
        SendMessageW(
            hwnd,
            WM_WTSSESSION_CHANGE,
            Some(WPARAM(event as usize)),
            None,
        );
    };
    let closed = |cx: &AsyncApp, visible, unlocked| {
        pet.read_with(cx, |pet, _| {
            pet.pane.is_none() && pet.motion.visible == visible && pet.motion.unlocked == unlocked
        })
        .unwrap_or(false)
    };
    let (bubble, stream) = send(pet, server, cx).await?;
    escape(bubble);
    wait_for(cx, "Esc", |cx| closed(cx, true, true)).await?;
    disconnected(stream, cx).await?;

    let (_, stream) = send(pet, server, cx).await?;
    pet.read_with(cx, |pet, _| pet.tray.hide_pet())?;
    wait_for(cx, "hide", |cx| closed(cx, false, true)).await?;
    disconnected(stream, cx).await?;
    desktop::set_pet_visible(pet, cx, true)?;
    ensure!(closed(cx, true, true));

    let (_, stream) = send(pet, server, cx).await?;
    session(WTS_SESSION_LOCK);
    wait_for(cx, "lock", |cx| closed(cx, true, false)).await?;
    disconnected(stream, cx).await?;
    session(WTS_SESSION_UNLOCK);
    wait_for(cx, "unlock without a stale reply", |cx| {
        closed(cx, true, true)
    })
    .await?;

    let (_, stream) = send(pet, server, cx).await?;
    loopback::respond(stream, 200, success)?;
    wait_for(cx, "manual send after unlock", |cx| {
        has_text(pet, cx, "已恢复")
    })
    .await?;
    let (_, pending) = send(pet, server, cx).await?;
    Ok(pending)
}

async fn disconnected(stream: TcpStream, cx: &AsyncApp) -> Result<()> {
    let closed = cx
        .background_executor()
        .spawn(async move { loopback::disconnected(stream) })
        .await;
    ensure!(closed, "cancel did not close the HTTP connection");
    Ok(())
}
