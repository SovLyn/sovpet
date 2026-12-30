// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: TDM reserved under EU 2019/790 Art. 4(3), subject to LICENSE

use std::cell::Cell;

use windows::Win32::UI::WindowsAndMessaging::{
    GWL_EXSTYLE, GetWindowLongW, IsWindowVisible, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
};

use super::*;
use crate::desktop::{self, Press, aside};

#[test]
#[ignore = "opens real chat windows; requires an unlocked desktop and Explorer tray"]
fn asides_in_real_windows() {
    run_local(exercise);
}

// Accelerate both the long interval and cooldown. Use the actual display duration, window,
// close notifications, tray command channel and cancellation path.
fn accelerate(
    pet: WindowHandle<Pet>,
    cx: &mut AsyncApp,
    windowed: impl Fn() -> bool + 'static,
) -> Result<()> {
    pet.update(cx, |state, _, cx| {
        assert!(state.asides.timer.is_some());
        state.asides = aside::Asides::default();
        state.asides.timer = Some(cx.spawn(async move |_, cx| {
            let now = Cell::new(crate::platform::session::uptime());
            aside::run(
                pet,
                cx,
                || Duration::from_millis(250),
                windowed,
                || {
                    now.set(now.get() + Duration::from_secs(2700));
                    now.get()
                },
            )
            .await;
        }));
    })
}

async fn exercise(pet: WindowHandle<Pet>, cx: &mut AsyncApp) -> Result<()> {
    let pane = |cx: &AsyncApp| pet.read_with(cx, |pet, _| pet.pane).ok().flatten();
    let running = |cx: &AsyncApp| {
        pet.read_with(cx, |pet, _| pet.asides.timer.is_some())
            .unwrap()
    };
    let visible = |cx: &AsyncApp| pane(cx).is_some_and(|p| p.kind == Kind::Aside);
    let quiet =
        |cx: &AsyncApp, value| pet.read_with(cx, |pet, _| pet.tray.set_quiet_for_test(value));
    wait_for(cx, "first interval armed", |cx| running(cx)).await?;
    let foreground = unsafe { GetForegroundWindow() };
    let checks = Rc::new(Cell::new(0));
    let count = checks.clone();
    accelerate(pet, cx, move || {
        count.set(count.get() + 1);
        count.get() > 1 // first deadline lands during a simulated fullscreen app
    })?;
    wait_for(cx, "fullscreen check", |_| checks.get() == 1).await?;
    ensure!(pane(cx).is_none());
    pet.update(cx, |pet, _, _| {
        pet.press = Some(Press {
            grab: gpui::point(px(8.), px(8.)),
            dragged: true,
            shift: false,
        });
    })?;
    Timer::after(Duration::from_millis(400)).await;
    ensure!(checks.get() == 1 && pane(cx).is_none());
    pet.update(cx, |pet, _, cx| pet.end_press(None, cx))?;
    wait_for(cx, "local aside", |cx| visible(cx)).await?;
    let source = pane(cx).unwrap().window;
    let hwnd = native(source, cx)?;
    let styles = unsafe { GetWindowLongW(hwnd, GWL_EXSTYLE) } as u32;
    let required = (WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW).0;
    ensure!(styles & required == required && unsafe { IsWindowVisible(hwnd) }.as_bool());
    ensure!(unsafe { GetForegroundWindow() } == foreground);
    check_rounded_corners(hwnd, pane_bounds(hwnd, Kind::Aside)?)?;
    Timer::after(Duration::from_secs(5)).await;
    ensure!(pane(cx).is_some_and(|p| p.window == source));
    wait_for(cx, "six-second expiry", |cx| pane(cx).is_none()).await?;
    wait_for(cx, "next interval", |cx| visible(cx)).await?;

    quiet(cx, true)?;
    wait_for(cx, "quiet dismisses only the aside", |cx| {
        !running(cx) && pane(cx).is_none()
    })
    .await?;
    let (reply, tx) = waiting_reply(pet, cx).await?;
    ensure!(!running(cx) && !tx.is_closed());
    quiet(cx, false)?;
    tx.try_send("照常回复".into())?;
    wait_for(cx, "manual reply while quiet changes", |_| tx.is_closed()).await?;
    ensure!(!running(cx) && pane(cx).is_some());
    escape(reply);
    wait_for(cx, "fresh interval after chat", |cx| {
        running(cx) && pane(cx).is_none()
    })
    .await?;

    accelerate(pet, cx, || true)?;
    wait_for(cx, "aside before manual chat", |cx| visible(cx)).await?;
    open(pet, cx)?;
    ensure!(!running(cx) && pane(cx).is_some_and(|p| p.kind.is_composer()));
    let editor = activate_for_test(pane(cx).unwrap().window, cx).await?;
    escape(editor);
    wait_for(cx, "cancelled draft restarts interval", |cx| running(cx)).await?;

    accelerate(pet, cx, || true)?;
    wait_for(cx, "aside before hide", |cx| visible(cx)).await?;
    pet.read_with(cx, |pet, _| pet.tray.hide_pet())?;
    wait_for(cx, "hide cancels timer", |cx| {
        !running(cx) && pane(cx).is_none()
    })
    .await?;
    desktop::set_pet_visible(pet, cx, true)?;
    ensure!(running(cx) && pane(cx).is_none());
    accelerate(pet, cx, || true)?;
    wait_for(cx, "aside before lock", |cx| visible(cx)).await?;
    let hwnd = native(pet.into(), cx)?;
    unsafe {
        SendMessageW(
            hwnd,
            WM_WTSSESSION_CHANGE,
            Some(WPARAM(WTS_SESSION_LOCK as usize)),
            None,
        )
    };
    wait_for(cx, "lock cancels timer", |cx| {
        !running(cx) && pane(cx).is_none()
    })
    .await?;
    unsafe {
        SendMessageW(
            hwnd,
            WM_WTSSESSION_CHANGE,
            Some(WPARAM(WTS_SESSION_UNLOCK as usize)),
            None,
        )
    };
    wait_for(cx, "unlock resets interval", |cx| {
        running(cx) && pane(cx).is_none()
    })
    .await
}
