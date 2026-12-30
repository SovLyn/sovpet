// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: TDM reserved under EU 2019/790 Art. 4(3), subject to LICENSE

//! One local turn at a time; chat surfaces are subordinate to the pet window.

use anyhow::Result;
use gpui::{
    AnyWindowHandle, App, AsyncApp, Context, FocusHandle, TitlebarOptions, Window,
    WindowBackgroundAppearance, WindowBounds, WindowHandle, WindowKind, WindowOptions, prelude::*,
    px, rgb, rgba, size,
};

use super::{
    Pet, chat_frame,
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
        && current.kind.is_composer()
        && current.focus_composer(cx).is_ok()
    {
        return Ok(());
    }
    pet.update(cx, |pet, _, cx| pet.dismiss_chat(cx))?;
    let kind = Kind::Composer { rows: 1 };
    let window = cx.update(|cx| {
        cx.open_window(options(kind, cx), move |window, cx| {
            let composer_window = window.window_handle();
            let input = cx.new(Composer::new);
            input.update(cx, |input, cx| input.focus(window, cx));
            let mut last_rows = 1;
            let composer = composer_window.downcast::<Composer>().unwrap();
            cx.observe(&input, move |input, cx| {
                let rows = input.read(cx).visible_rows();
                if rows == last_rows {
                    return;
                }
                last_rows = rows;
                // Native resize messages must run outside the composer update.
                cx.spawn(async move |cx| {
                    if let Err(error) = resize_composer(pet, composer, cx) {
                        eprintln!("Sovpet 调整输入栏尺寸失败：{error:#}");
                    }
                })
                .detach();
            })
            .detach();
            cx.subscribe(&input, move |_, event, cx| {
                // A local reply doesn't need a copy of the message. Don't retain
                // it in the task, the bubble, or a transcript.
                let send = matches!(event, ComposerEvent::Sent(text) if !text.trim().is_empty());
                cx.spawn(async move |cx| {
                    if let Err(error) = finish(pet, composer_window, send, cx) {
                        eprintln!("Sovpet 切换文字回复失败：{error:#}");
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
            kind,
        },
        cx,
    )
}

fn resize_composer(
    pet: WindowHandle<Pet>,
    source: WindowHandle<Composer>,
    cx: &mut AsyncApp,
) -> Result<()> {
    // Reread the desired size in case another edit queued a resize already.
    let Ok(rows) = source.read_with(cx, |composer, _| composer.visible_rows()) else {
        return Ok(());
    };
    let kind = Kind::Composer { rows };
    let pane = pet.update(cx, |pet, _, _| {
        let pane = pet.pane.as_mut()?;
        if pane.window != source.into() || !pane.kind.is_composer() || pane.kind == kind {
            return None;
        }
        pane.kind = kind;
        Some(*pane)
    })?;
    if let Some(pane) = pane {
        pane.follow(pet.into(), cx)?;
    }
    Ok(())
}

fn finish(
    pet: WindowHandle<Pet>,
    source: AnyWindowHandle,
    send: bool,
    cx: &mut AsyncApp,
) -> Result<()> {
    let Ok(Some(mut pane)) = pet.update(cx, |pet, _, cx| {
        // Ignore events from a closed or superseded input, including repeated
        // sends after this very window has already become the reply.
        let pane = pet
            .pane
            .filter(|pane| pane.window == source && pane.kind.is_composer())?;
        if !send || !pet.motion.visible || !pet.motion.unlocked {
            pet.dismiss_chat(cx);
            return None;
        }
        Some(pane)
    }) else {
        return Ok(());
    };
    let switched = source.update(cx, |_, window, cx| {
        if !window.is_window_active() {
            // The user switched away before the queued send arrived.
            window.remove_window();
            return false;
        }
        // Keep the same HWND and existing foreground focus. Only the view
        // changes, so the reply can handle Esc without a global binding.
        window.replace_root(cx, Reply::new);
        window.set_window_title("Sovpet · 回复");
        true
    })?;
    if switched {
        pane.kind = Kind::Reply;
        pet.update(cx, |pet, _, _| pet.pane = Some(pane))?;
        pane.follow(pet.into(), cx)?;
    }
    Ok(())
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
    WindowOptions {
        window_bounds: Some(WindowBounds::centered(
            size(px(width as f32), px(height as f32)),
            cx,
        )),
        titlebar: Some(TitlebarOptions {
            title: Some("Sovpet · 聊一聊".into()),
            // WS_POPUP already removes the frame; GPUI's custom titlebar
            // mode would inset the client area by invisible frame space.
            ..Default::default()
        }),
        kind: WindowKind::PopUp,
        window_background: WindowBackgroundAppearance::Transparent,
        is_resizable: false,
        is_minimizable: false,
        is_movable: false,
        focus: false,
        show: false,
        ..Default::default()
    }
}

struct Reply {
    focus: FocusHandle,
}

impl Reply {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window);
        cx.observe_window_activation(window, |_, window, _| {
            if !window.is_window_active() {
                window.remove_window();
            }
        })
        .detach();
        Self { focus }
    }
}

impl Render for Reply {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        chat_frame::surface()
            .track_focus(&self.focus)
            .on_key_down(|event, window, cx| {
                if event.keystroke.key == "escape" && !event.keystroke.modifiers.modified() {
                    window.remove_window();
                    cx.stop_propagation();
                }
            })
            .border_1()
            .border_color(rgba(0xffffff22))
            .px(px(14.))
            .flex()
            .items_center()
            .text_size(px(15.))
            .text_color(rgb(0xf3f6f5))
            .child("听到了，我在呢。")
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
    use windows::{
        Win32::{
            Foundation::{HWND, LPARAM, RECT, WPARAM},
            Graphics::Gdi::{CreateRectRgn, GetWindowRgn, PtInRegion, RGN_ERROR},
            UI::{
                HiDpi::GetDpiForWindow,
                WindowsAndMessaging::{
                    GetClientRect, GetForegroundWindow, SendMessageW, WA_ACTIVE, WA_INACTIVE,
                    WM_ACTIVATE, WM_CHAR, WM_KEYDOWN, WM_WTSSESSION_CHANGE, WTS_SESSION_LOCK,
                    WTS_SESSION_UNLOCK,
                },
            },
        },
        core::Owned,
    };

    use super::*;
    use crate::desktop::chat_input::Edit;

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

    fn composer_bounds(hwnd: HWND, rows: usize) -> Result<RECT> {
        pane_bounds(hwnd, Kind::Composer { rows })
    }

    fn pane_bounds(hwnd: HWND, kind: Kind) -> Result<RECT> {
        let mut rect = RECT::default();
        unsafe { GetClientRect(hwnd, &mut rect)? };
        let dpi = unsafe { GetDpiForWindow(hwnd) } as i32;
        let (width, height) = kind.size();
        let physical = |logical| (logical * dpi + 48) / 96;
        ensure!(
            rect.right == physical(width) && rect.bottom == physical(height),
            "chat client area {}×{}; expected {}×{} at {dpi} DPI",
            rect.right,
            rect.bottom,
            physical(width),
            physical(height),
        );
        Ok(rect)
    }

    fn check_rounded_corners(hwnd: HWND, rect: RECT) -> Result<()> {
        let region = unsafe { CreateRectRgn(0, 0, 0, 0) };
        ensure!(!region.is_invalid(), "cannot allocate a test region");
        let region = unsafe { Owned::new(region) };
        ensure!(unsafe { GetWindowRgn(hwnd, *region) } != RGN_ERROR);
        ensure!(unsafe { PtInRegion(*region, rect.right / 2, rect.bottom / 2) }.as_bool());
        for x in [0, rect.right - 1] {
            for y in [0, rect.bottom - 1] {
                ensure!(!unsafe { PtInRegion(*region, x, y) }.as_bool());
            }
        }
        Ok(())
    }

    async fn activate_for_test(window: AnyWindowHandle, cx: &mut AsyncApp) -> Result<HWND> {
        let hwnd = native(window, cx)?;
        // Window-local notification only. A programmatic test launch may not
        // be allowed to become the foreground app by Windows.
        unsafe { SendMessageW(hwnd, WM_ACTIVATE, Some(WPARAM(WA_ACTIVE as usize)), None) };
        wait_for(cx, "chat active", |cx| {
            window
                .update(cx, |_, window, _| window.is_window_active())
                .unwrap_or(false)
        })
        .await?;
        Ok(hwnd)
    }

    fn send_text(hwnd: HWND, ch: char) {
        unsafe {
            SendMessageW(hwnd, WM_CHAR, Some(WPARAM(ch as usize)), Some(LPARAM(1)));
            SendMessageW(
                hwnd,
                WM_KEYDOWN,
                Some(WPARAM(0x0d)),
                Some(LPARAM(0x001c0001)),
            );
        }
    }

    fn escape(hwnd: HWND) {
        unsafe {
            SendMessageW(
                hwnd,
                WM_KEYDOWN,
                Some(WPARAM(0x1b)),
                Some(LPARAM(0x00010001)),
            )
        };
    }

    async fn reopen_and_send(pet: WindowHandle<Pet>, cx: &mut AsyncApp) -> Result<HWND> {
        open(pet, cx)?;
        let pane = |cx: &AsyncApp| pet.read_with(cx, |pet, _| pet.pane).ok().flatten();
        let hwnd = activate_for_test(pane(cx).unwrap().window, cx).await?;
        send_text(hwnd, '好');
        wait_for(cx, "reply after reopen", |cx| {
            pane(cx).is_some_and(|pane| pane.kind == Kind::Reply)
        })
        .await?;
        Ok(hwnd)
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
            .filter(|pane| pane.kind.is_composer())
            .expect("input window");
        open(pet, cx)?;
        ensure!(
            pane(cx).is_some_and(|current| current.window == input.window),
            "opening chat twice replaced the composer"
        );
        let input_hwnd = activate_for_test(input.window, cx).await?;
        check_rounded_corners(input_hwnd, composer_bounds(input_hwnd, 1)?)?;
        // Talk only to windows owned by this test. WM_CHAR exercises text delivery,
        // not an actual IME; candidate selection is a separate manual check.
        unsafe {
            SendMessageW(
                input_hwnd,
                WM_CHAR,
                Some(WPARAM('你' as usize)),
                Some(LPARAM(1)),
            );
        }
        for rows in [2, 3, 3] {
            // Exercise the Ctrl+Enter action without changing global keyboard state.
            input.window.update(cx, |_, window, cx| {
                window.dispatch_action(Box::new(Edit::NewLine), cx);
            })?;
            wait_for(cx, "composer row height", |_| {
                composer_bounds(input_hwnd, rows).is_ok()
            })
            .await?;
        }
        check_rounded_corners(input_hwnd, composer_bounds(input_hwnd, 3)?)?;
        for rows in [3, 2, 1] {
            unsafe {
                SendMessageW(
                    input_hwnd,
                    WM_KEYDOWN,
                    Some(WPARAM(0x08)),
                    Some(LPARAM(0x000e0001)),
                );
            }
            wait_for(cx, "composer shrinks after deletion", |_| {
                composer_bounds(input_hwnd, rows).is_ok()
            })
            .await?;
        }
        let foreground = unsafe { GetForegroundWindow() };
        send_text(input_hwnd, '好');
        wait_for(cx, "reply after Enter", |cx| {
            pane(cx).is_some_and(|pane| pane.kind == Kind::Reply)
        })
        .await?;
        let reply = native(pane(cx).unwrap().window, cx)?;
        ensure!(reply == input_hwnd, "send opened a new native window");
        ensure!(
            unsafe { GetForegroundWindow() } == foreground,
            "send changed foreground"
        );
        ensure!(input.window.update(cx, |_, window, _| {
            window.root::<Reply>().flatten().is_some()
        })?);
        check_rounded_corners(reply, pane_bounds(reply, Kind::Reply)?)?;
        escape(reply);
        wait_for(cx, "Esc dismisses reply", |cx| pane(cx).is_none()).await?;
        ensure!(
            native(pet.into(), cx).is_ok(),
            "closing the reply closed the pet"
        );

        let reply = reopen_and_send(pet, cx).await?;
        unsafe { SendMessageW(reply, WM_ACTIVATE, Some(WPARAM(WA_INACTIVE as usize)), None) };
        wait_for(cx, "deactivation dismisses reply", |cx| pane(cx).is_none()).await?;

        reopen_and_send(pet, cx).await?;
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
        escape(input_hwnd);
        wait_for(cx, "Esc dismisses input", |cx| pane(cx).is_none()).await?;
        ensure!(
            native(pet.into(), cx).is_ok(),
            "closing the editor closed the pet"
        );

        open(pet, cx)?;
        let source = pane(cx).unwrap().window;
        let input_hwnd = activate_for_test(source, cx).await?;
        unsafe {
            SendMessageW(
                input_hwnd,
                WM_ACTIVATE,
                Some(WPARAM(WA_INACTIVE as usize)),
                None,
            )
        };
        wait_for(cx, "input loses focus before queued send", |cx| {
            source
                .update(cx, |_, window, _| !window.is_window_active())
                .unwrap_or(false)
        })
        .await?;
        finish(pet, source, true, cx)?;
        ensure!(
            pane(cx).is_none(),
            "late send reopened chat after deactivation"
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
