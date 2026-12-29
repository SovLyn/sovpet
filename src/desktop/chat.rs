// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: TDM reserved under EU 2019/790 Art. 4(3), subject to LICENSE

//! One local turn at a time; chat surfaces are subordinate to the pet window.

use anyhow::Result;
use gpui::{
    AnyWindowHandle, App, AsyncApp, Context, TitlebarOptions, Window, WindowBackgroundAppearance,
    WindowBounds, WindowHandle, WindowKind, WindowOptions, div, prelude::*, px, rgb, size,
};

use super::{
    Pet,
    chat_input::{Composer, ComposerEvent},
};
use crate::platform::chat::{Kind, Pane};

pub(super) fn open(pet: WindowHandle<Pet>, cx: &mut AsyncApp) -> Result<()> {
    let (available, current) = pet.read_with(cx, |pet, _| {
        (pet.motion.visible && pet.motion.unlocked, pet.pane)
    })?;
    if !available {
        return Ok(());
    }
    if let Some(current) = current
        && current.kind == Kind::Composer
        && current.focus_composer(cx).is_ok()
    {
        return Ok(());
    }
    pet.update(cx, |pet, _, cx| pet.dismiss_chat(cx))?;
    let window = cx.update(|cx| {
        cx.open_window(options(Kind::Composer, cx), move |window, cx| {
            let composer_window = window.window_handle();
            let input = cx.new(Composer::new);
            input.update(cx, |input, cx| input.focus(window, cx));
            cx.subscribe(&input, move |_, event, cx| {
                // A local reply doesn't need a copy of the message. Don't retain
                // it in the task, the bubble, or a transcript.
                let send = matches!(event, ComposerEvent::Sent(text) if !text.trim().is_empty());
                cx.spawn(async move |cx| {
                    if let Err(error) = finish(pet, composer_window, send, cx) {
                        eprintln!("Sovpet 文字回复窗口打开失败：{error:#}");
                    }
                })
                .detach();
            })
            .detach();
            input
        })
    })??;
    show(
        pet,
        Pane {
            window: window.into(),
            kind: Kind::Composer,
        },
        cx,
    )
}

fn finish(
    pet: WindowHandle<Pet>,
    source: AnyWindowHandle,
    send: bool,
    cx: &mut AsyncApp,
) -> Result<()> {
    let Ok(show_reply) = pet.update(cx, |pet, _, cx| {
        if !pet.pane.is_some_and(|pane| pane.window == source) {
            return false; // Closed, hidden, locked, or superseded.
        }
        pet.dismiss_chat(cx);
        send && pet.motion.visible && pet.motion.unlocked
    }) else {
        return Ok(()); // Pet already exited.
    };
    if !show_reply {
        return Ok(());
    }
    let window =
        cx.update(|cx| cx.open_window(options(Kind::Reply, cx), |_, cx| cx.new(|_| Reply)))??;
    show(
        pet,
        Pane {
            window: window.into(),
            kind: Kind::Reply,
        },
        cx,
    )
}

fn show(pet: WindowHandle<Pet>, pane: Pane, cx: &mut AsyncApp) -> Result<()> {
    let result = pet
        .update(cx, |pet, _, _| pet.pane = Some(pane))
        .and_then(|_| pane.show(pet.into(), cx));
    if result.is_err() {
        let _ = pane
            .window
            .update(cx, |_, window, _| window.remove_window());
    }
    result
}

fn options(kind: Kind, cx: &App) -> WindowOptions {
    let (width, height) = kind.size();
    let title = match kind {
        Kind::Composer => "Sovpet · 聊一聊",
        Kind::Reply => "Sovpet · 回复",
    };
    WindowOptions {
        window_bounds: Some(WindowBounds::centered(
            size(px(width as f32), px(height as f32)),
            cx,
        )),
        titlebar: Some(TitlebarOptions {
            title: Some(title.into()),
            appears_transparent: true,
            ..Default::default()
        }),
        kind: WindowKind::PopUp,
        window_background: WindowBackgroundAppearance::Opaque,
        is_resizable: false,
        is_minimizable: false,
        is_movable: false,
        focus: false,
        show: false,
        ..Default::default()
    }
}

struct Reply;

impl Render for Reply {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .bg(rgb(0xf6fbf7))
            .border_1()
            .border_color(rgb(0xa7c3ad))
            .px_3()
            .py_2()
            .flex()
            .flex_col()
            .gap_1()
            .text_color(rgb(0x203629))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_sm()
                            .text_color(rgb(0x3d624b))
                            .child("Sovpet · 本地示例"),
                    )
                    .child(
                        div()
                            .id("dismiss-reply")
                            .px_2()
                            .py_1()
                            .text_sm()
                            .rounded_md()
                            .cursor_pointer()
                            .hover(|style| style.bg(rgb(0xe2eee5)))
                            .on_click(|_, window, _| window.remove_window())
                            .child("关闭"),
                    ),
            )
            .child(div().text_base().child("听到了，我在呢。"))
    }
}

#[cfg(test)]
mod tests {
    use std::{
        cell::RefCell,
        rc::Rc,
        time::{Duration, Instant},
    };

    use anyhow::ensure;
    use gpui::Timer;
    use windows::Win32::{
        Foundation::{HWND, LPARAM, WPARAM},
        UI::WindowsAndMessaging::{
            GWL_EXSTYLE, GetForegroundWindow, GetWindowLongW, MA_NOACTIVATE, SendMessageW, WM_CHAR,
            WM_KEYDOWN, WM_MOUSEACTIVATE, WM_WTSSESSION_CHANGE, WS_EX_NOACTIVATE, WTS_SESSION_LOCK,
            WTS_SESSION_UNLOCK,
        },
    };

    use super::*;

    #[test]
    #[ignore = "opens real chat windows; requires an unlocked desktop and Explorer tray"]
    fn local_chat_in_real_windows() {
        let outcome = Rc::new(RefCell::new(None));
        let result = outcome.clone();
        gpui::Application::new().run(move |cx| {
            super::super::open(cx, crate::skin::Skin::embedded().unwrap()).unwrap();
            let pet = cx
                .windows()
                .into_iter()
                .find_map(|w| w.downcast::<Pet>())
                .unwrap();
            cx.spawn(async move |cx| {
                result.replace(Some(exercise(pet, cx).await));
                let _ = pet.update(cx, |_, window, _| window.remove_window());
            })
            .detach();
        });
        outcome
            .borrow_mut()
            .take()
            .expect("pet exited before chat finished")
            .unwrap();
    }

    async fn wait_for(
        cx: &mut AsyncApp,
        name: &str,
        mut ready: impl FnMut(&mut AsyncApp) -> bool,
    ) -> Result<()> {
        let start = Instant::now();
        while !ready(cx) {
            ensure!(
                start.elapsed() < Duration::from_secs(3),
                "timed out: {name}"
            );
            Timer::after(Duration::from_millis(15)).await;
        }
        Ok(())
    }

    fn native(handle: AnyWindowHandle, cx: &mut AsyncApp) -> Result<HWND> {
        handle.update(cx, |_, window, _| crate::platform::hwnd(window))?
    }

    async fn exercise(pet: WindowHandle<Pet>, cx: &mut AsyncApp) -> Result<()> {
        let pane = |cx: &AsyncApp| pet.read_with(cx, |pet, _| pet.pane).ok().flatten();
        wait_for(cx, "unlocked, visible pet", |cx| {
            pet.read_with(cx, |pet, _| pet.motion.unlocked && pet.motion.visible)
                .unwrap_or(false)
        })
        .await?;
        open(pet, cx)?;
        let input = pane(cx)
            .filter(|pane| pane.kind == Kind::Composer)
            .expect("input window");
        open(pet, cx)?;
        ensure!(
            pane(cx).is_some_and(|current| current.window == input.window),
            "opening chat twice replaced the composer"
        );
        let input_hwnd = native(input.window, cx)?;
        // Talk only to windows owned by this test. WM_CHAR exercises text delivery,
        // not an actual IME; candidate selection is a separate manual check.
        unsafe {
            SendMessageW(
                input_hwnd,
                WM_CHAR,
                Some(WPARAM('好' as usize)),
                Some(LPARAM(1)),
            );
            SendMessageW(
                input_hwnd,
                WM_KEYDOWN,
                Some(WPARAM(0x0d)),
                Some(LPARAM(0x001c0001)),
            );
        }
        wait_for(cx, "reply after Enter", |cx| {
            pane(cx).is_some_and(|pane| pane.kind == Kind::Reply)
        })
        .await?;
        let reply = native(pane(cx).unwrap().window, cx)?;
        ensure!(unsafe { GetWindowLongW(reply, GWL_EXSTYLE) } as u32 & WS_EX_NOACTIVATE.0 != 0);
        ensure!(
            unsafe { GetForegroundWindow() } != reply,
            "bubble took foreground"
        );
        ensure!(
            unsafe { SendMessageW(reply, WM_MOUSEACTIVATE, None, None) }.0
                == MA_NOACTIVATE as isize
        );
        ensure!(
            native(input.window, cx).is_err(),
            "input still open after send"
        );

        pet.read_with(cx, |pet, _| pet.tray.hide_pet())?;
        wait_for(cx, "hide dismisses reply", |cx| {
            pane(cx).is_none()
                && pet
                    .read_with(cx, |pet, _| !pet.motion.visible)
                    .unwrap_or(false)
        })
        .await?;
        super::super::set_pet_visible(pet, cx, true)?;
        finish(pet, input.window, true, cx)?;
        ensure!(pane(cx).is_none(), "old send resurfaced after restore");

        open(pet, cx)?;
        let input_hwnd = native(pane(cx).unwrap().window, cx)?;
        unsafe {
            SendMessageW(
                input_hwnd,
                WM_KEYDOWN,
                Some(WPARAM(0x1b)),
                Some(LPARAM(0x00010001)),
            );
        }
        wait_for(cx, "Esc dismisses input", |cx| pane(cx).is_none()).await?;
        ensure!(
            native(pet.into(), cx).is_ok(),
            "closing the editor closed the pet"
        );

        open(pet, cx)?;
        let pet_hwnd = native(pet.into(), cx)?;
        unsafe {
            SendMessageW(
                pet_hwnd,
                WM_WTSSESSION_CHANGE,
                Some(WPARAM(WTS_SESSION_LOCK as usize)),
                None,
            );
        }
        wait_for(cx, "lock dismisses input", |cx| {
            pane(cx).is_none()
                && pet
                    .read_with(cx, |pet, _| !pet.motion.unlocked)
                    .unwrap_or(false)
        })
        .await?;
        open(pet, cx)?;
        ensure!(pane(cx).is_none(), "opened chat on a locked session");
        unsafe {
            SendMessageW(
                pet_hwnd,
                WM_WTSSESSION_CHANGE,
                Some(WPARAM(WTS_SESSION_UNLOCK as usize)),
                None,
            );
        }
        wait_for(cx, "unlock", |cx| {
            pet.read_with(cx, |pet, _| pet.motion.unlocked)
                .unwrap_or(false)
        })
        .await?;
        ensure!(pane(cx).is_none(), "unlock reopened the input");
        // Leave a composer open for the native pet close at the end of the test.
        open(pet, cx)?;
        ensure!(pane(cx).is_some());
        Ok(())
    }
}
