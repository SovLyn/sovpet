// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: TDM reserved under EU 2019/790 Art. 4(3), subject to LICENSE

//! Private HWND messages, synthetic absence times and loopback only.

use std::net::{TcpListener, TcpStream};

use windows::Win32::UI::WindowsAndMessaging::{
    PBT_APMRESUMEAUTOMATIC, PBT_APMRESUMESUSPEND, PBT_APMSUSPEND, WM_POWERBROADCAST,
};

use super::*;
use crate::{ai::loopback, desktop, platform::session::Change};

#[test]
#[ignore = "requires an unlocked desktop and Explorer tray"]
fn return_greetings_in_real_windows() {
    run_local(exercise);
}

// Each independent scenario starts with a fresh cooldown. Exercise the actual
// delay, eligibility checks, worker, bubble and cancellation, not a mock timer.
fn long_absence(pet: WindowHandle<Pet>, mode: Mode, cx: &mut AsyncApp) -> Result<()> {
    pet.update(cx, |state, _, cx| {
        state.preferences.update(cx, |prefs, _| prefs.mode = mode);
        state.session_changed(pet, Change::Lock, Duration::ZERO, cx);
        state.asides = Default::default();
        // Foreground apps can change while the test is running. Simulate the
        // geometry result just as in the accelerated ordinary-aside test.
        state.asides.windowed = || true;
        state.session_changed(pet, Change::Suspend, Duration::from_secs(200), cx);
        state.session_changed(pet, Change::ResumeAutomatic, Duration::from_secs(3550), cx);
        assert!(!state.motion.unlocked && state.asides.timer.is_none());
        state.session_changed(pet, Change::Unlock, Duration::from_secs(3600), cx);
        state.session_changed(pet, Change::Unlock, Duration::from_secs(3601), cx);
        assert!(state.motion.unlocked && state.asides.timer.is_some());
    })
}

async fn pending(server: &TcpListener, cx: &AsyncApp) -> Result<TcpStream> {
    let listener = server.try_clone()?;
    Timer::after(Duration::from_secs(2)).await;
    ensure!(server.accept().unwrap_err().kind() == std::io::ErrorKind::WouldBlock);
    let (stream, body) = futures_lite::future::or(
        async {
            Timer::after(Duration::from_secs(4)).await;
            anyhow::bail!("missing greeting request")
        },
        cx.background_executor()
            .spawn(async move { loopback::accept_request(&listener) }),
    )
    .await?;
    ensure!(body["max_tokens"] == 64);
    Ok(stream)
}

async fn exercise(pet: WindowHandle<Pet>, cx: &mut AsyncApp) -> Result<()> {
    let pane = |cx: &AsyncApp| pet.read_with(cx, |state, _| state.pane).ok().flatten();
    let active = |cx: &AsyncApp| {
        pet.read_with(cx, |s, _| {
            s.motion.unlocked && s.motion.visible && s.asides.timer.is_some()
        })
        .unwrap_or(false)
    };
    wait_for(cx, "pet ready", |cx| active(cx)).await?;
    let hwnd = native(pet.into(), cx)?;
    let power = |event| unsafe {
        SendMessageW(hwnd, WM_POWERBROADCAST, Some(WPARAM(event as usize)), None);
    };
    let (_, tx) = waiting_reply(pet, cx).await?;
    power(PBT_APMSUSPEND);
    power(PBT_APMRESUMEAUTOMATIC);
    wait_for(cx, "suspend clears pending chat and timers", |cx| {
        tx.is_closed()
            && pet
                .read_with(cx, |s, _| {
                    !s.motion.unlocked
                        && s.pane.is_none()
                        && s.timer.is_none()
                        && s.asides.timer.is_none()
                })
                .unwrap_or(false)
    })
    .await?;
    power(PBT_APMRESUMESUSPEND);
    wait_for(cx, "user wake", |cx| active(cx)).await?;
    ensure!(pane(cx).is_none());

    let server = loopback::listen();
    let mode = Mode::Loopback(server.local_addr()?.port());
    long_absence(pet, mode, cx)?;
    desktop::set_pet_visible(pet, cx, false)?;
    desktop::set_pet_visible(pet, cx, true)?;
    Timer::after(Duration::from_millis(3250)).await;
    ensure!(pane(cx).is_none() && server.accept().is_err());

    long_absence(pet, Mode::Local, cx)?;
    Timer::after(Duration::from_secs(2)).await;
    ensure!(pane(cx).is_none());
    wait_for(cx, "local return", |cx| {
        pane(cx).is_some_and(|p| p.kind == Kind::Aside)
    })
    .await?;
    let bubble = native(pane(cx).unwrap().window, cx)?;
    let foreground = unsafe { GetForegroundWindow() };
    ensure!(
        foreground != bubble && foreground != hwnd,
        "greeting took focus"
    );
    ensure!(server.accept().unwrap_err().kind() == std::io::ErrorKind::WouldBlock);

    long_absence(pet, mode, cx)?;
    let stream = pending(&server, cx).await?;
    ensure!(pane(cx).is_none()); // no waiting or diagnostic bubble
    loopback::respond(stream, 429, "private")?;
    Timer::after(Duration::from_millis(300)).await;
    ensure!(pane(cx).is_none());
    pet.update(cx, |state, _, cx| {
        state.on_return(pet, Duration::from_secs(3600), cx);
    })?;
    Timer::after(Duration::from_millis(3250)).await;
    ensure!(
        pane(cx).is_none() && server.accept().is_err(),
        "failure bypassed cooldown"
    );

    long_absence(pet, mode, cx)?;
    let stream = pending(&server, cx).await?;
    pet.read_with(cx, |state, _| state.tray.set_quiet(true))?;
    wait_for(cx, "quiet cancels both timers", |cx| !active(cx)).await?;
    ensure!(
        cx.background_executor()
            .spawn(async move { loopback::disconnected(stream) })
            .await
    );
    pet.read_with(cx, |state, _| state.tray.set_quiet(false))?;
    wait_for(cx, "quiet off", |cx| active(cx)).await?;
    ensure!(pane(cx).is_none());

    let success = r#"{"choices":[{"message":{"content":"回来啦。"}}]}"#;
    long_absence(pet, mode, cx)?;
    let stream = pending(&server, cx).await?;
    pet.update(cx, |state, _, _| state.asides.windowed = || false)?;
    loopback::respond(stream, 200, success)?;
    Timer::after(Duration::from_millis(300)).await;
    ensure!(pane(cx).is_none(), "greeting appeared over fullscreen");

    long_absence(pet, mode, cx)?;
    let stream = pending(&server, cx).await?;
    loopback::respond(stream, 200, success)?;
    open(pet, cx)?; // replace before yielding to the queued result
    Timer::after(Duration::from_millis(300)).await;
    ensure!(pane(cx).is_some_and(|p| p.kind.is_composer()));
    long_absence(pet, mode, cx)?;
    let stream = pending(&server, cx).await?;
    loopback::respond(stream, 200, success)?;
    wait_for(cx, "cloud greeting", |cx| {
        pane(cx).is_some_and(|p| {
            p.kind == Kind::Aside
                && p.window
                    .update(cx, |_, w, cx| {
                        w.root::<Aside>()
                            .flatten()
                            .is_some_and(|a| a.read(cx).0.as_ref() == "回来啦。")
                    })
                    .unwrap_or(false)
        })
    })
    .await?;
    ensure!(server.accept().is_err());
    Ok(())
}
