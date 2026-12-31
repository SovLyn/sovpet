// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: TDM reserved under EU 2019/790 Art. 4(3), subject to LICENSE

//! One turn at a time; the reply window owns any in-flight request.

mod capture;

use anyhow::Result;
use gpui::{
    AnyWindowHandle, App, AsyncApp, Context, FocusHandle, SharedString, Task, TitlebarOptions,
    Window, WindowBackgroundAppearance, WindowBounds, WindowHandle, WindowKind, WindowOptions,
    prelude::*, px, rgb, rgba, size,
};

use super::{
    Pet,
    attachment::Turn,
    chat_frame,
    chat_input::{Composer, ComposerEvent},
};
use crate::{
    ai::{self, Mode},
    platform::chat::{CHAT_LINE_HEIGHT, Kind, Pane},
};

const REPLY_FONT: f32 = 15.;
const REPLY_PADDING: f32 = 14.;

pub(super) fn open(pet: WindowHandle<Pet>, cx: &mut AsyncApp) -> Result<()> {
    let (available, current, mode, with_memory) = pet.read_with(cx, |pet, cx| {
        (
            pet.motion.visible
                && pet.motion.unlocked
                && pet.picker.is_none()
                && !pet.preferences.read(cx).busy,
            pet.pane,
            pet.mode(cx),
            pet.journal.read(cx).enabled(),
        )
    })?;
    if !available {
        diag!(Debug, "chat.unavailable");
        return Ok(());
    }
    if let Some(current) = current
        && current.kind.is_composer()
        && current.focus_composer(cx).is_ok()
    {
        diag!(Debug, "chat.refocus");
        return Ok(());
    }
    pet.update(cx, |pet, _, cx| {
        pet.close_settings(cx);
        pet.dismiss_aside(cx);
        pet.dismiss_chat(cx);
    })?;
    diag!(Debug, "chat.open", memory = with_memory);
    let kind = Kind::Composer { rows: 1 };
    let window = cx.update(|cx| {
        cx.open_window(options(kind, cx), move |window, cx| {
            let composer_window = window.window_handle();
            let input = cx.new(|cx| {
                cx.observe_window_activation(window, Composer::discard_on_blur)
                    .detach();
                let cloud = match mode {
                    Mode::DeepSeek => true,
                    Mode::Local | Mode::InvalidConfig => false,
                    #[cfg(test)]
                    Mode::Loopback(_) => true,
                };
                Composer::new(cloud, with_memory, cx)
            });
            input.update(cx, |input, cx| input.focus(window, cx));
            let mut last_kind = kind;
            let composer = composer_window.downcast::<Composer>().unwrap();
            cx.observe(&input, move |input, cx| {
                let kind = input.read(cx).kind();
                if kind == last_kind {
                    return;
                }
                last_kind = kind;
                // Native resize messages must run outside the composer update.
                cx.spawn(async move |cx| {
                    if let Err(error) = resize_composer(pet, composer, cx) {
                        diag!(
                            Warn,
                            "chat.resize_failed",
                            code = crate::diagnostics::error_code(&error)
                        );
                    }
                })
                .detach();
            })
            .detach();
            cx.subscribe(&input, move |_, event, cx| {
                let message = match event {
                    ComposerEvent::Capture => {
                        cx.spawn(async move |cx| capture::run(pet, composer, cx).await)
                            .detach();
                        return;
                    }
                    ComposerEvent::Sent(turn) => Some(turn.clone()),
                    ComposerEvent::Cancelled => {
                        diag!(Debug, "chat.cancel");
                        None
                    }
                };
                cx.spawn(async move |cx| {
                    if let Err(error) = finish(pet, composer_window, message, with_memory, cx) {
                        diag!(
                            Warn,
                            "chat.reply_failed",
                            code = crate::diagnostics::error_code(&error)
                        );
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
    let Ok(kind) = source.read_with(cx, |composer, _| composer.kind()) else {
        return Ok(());
    };
    resize(pet, source.into(), kind, cx)
}

fn resize(
    pet: WindowHandle<Pet>,
    source: AnyWindowHandle,
    kind: Kind,
    cx: &mut AsyncApp,
) -> Result<()> {
    let pane = pet.update(cx, |pet, _, _| {
        let pane = pet.pane.as_mut()?;
        if pane.window != source
            || pane.kind.is_composer() != kind.is_composer()
            || pane.kind == kind
        {
            return None;
        }
        pane.kind = kind;
        Some(*pane)
    })?;
    if let Some(pane) = pane {
        diag!(
            Debug,
            "chat.resize",
            width = kind.size().0,
            height = kind.size().1
        );
        pane.follow(pet.into(), cx)?;
    }
    Ok(())
}

fn finish(
    pet: WindowHandle<Pet>,
    source: AnyWindowHandle,
    message: Option<Turn>,
    with_memory: bool,
    cx: &mut AsyncApp,
) -> Result<()> {
    let Ok(Some((mut pane, mode, message, journal, persona))) = pet.update(cx, |pet, _, cx| {
        // Ignore events from a closed or superseded input, including repeated
        // sends after this very window has already become the reply.
        let pane = pet
            .pane
            .filter(|pane| pane.window == source && pane.kind.is_composer())?;
        let Some(message) =
            message.filter(|_| pet.motion.visible && pet.motion.unlocked && pet.picker.is_none())
        else {
            pet.dismiss_chat(cx);
            return None;
        };
        Some((
            pane,
            pet.mode(cx),
            message,
            pet.journal.clone(),
            pet.preferences.read(cx).persona.clone(),
        ))
    }) else {
        return Ok(());
    };
    let switched = source.update(cx, |_, window, cx| {
        let stale_image = message.png.is_some()
            && (!matches!(pane.kind, Kind::Preview { .. })
                || (mode == Mode::DeepSeek && !crate::platform::chat::is_foreground(window)));
        if !window.is_window_active() || stale_image {
            // The user switched away before the queued send arrived.
            diag!(Debug, "chat.send_skipped", stale_image = stale_image);
            window.remove_window();
            return false;
        }
        // Keep the same HWND and existing foreground focus. Only the view
        // changes, so the reply can handle Esc without a global binding.
        window.replace_root(cx, |window, cx| {
            let mut reply = Reply::new(window, cx);
            match mode {
                Mode::Local =>
                {
                    #[cfg(debug_assertions)]
                    if message.png.is_none() {
                        let id = crate::diagnostics::next_id();
                        diag!(Debug, "chat.local", id = id);
                        crate::diagnostics::dialogue(id, "user", &message.text);
                        crate::diagnostics::dialogue(id, "assistant", &reply.text);
                    }
                }
                Mode::InvalidConfig => {
                    diag!(Warn, "chat.send_skipped", reason = "config");
                    reply.text = "云端配置有误。".into();
                }
                // A startup read or an in-flight toggle may have completed after
                // the composer showed the user which data would be attached.
                _ if message.png.is_none()
                    && (journal.read(cx).busy || journal.read(cx).enabled() != with_memory) =>
                {
                    diag!(Warn, "chat.send_skipped", reason = "memory_changed");
                    reply.text = "记忆状态有变化，请重新打开聊天后再发。".into();
                }
                _ => {
                    let context = if message.png.is_none() {
                        journal.read(cx).request(&message.text)
                    } else {
                        None
                    };
                    reply.wait(
                        pet,
                        source,
                        ai::send(mode, message.text, message.png, context, persona),
                        cx,
                    );
                }
            }
            reply
        });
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

pub(super) fn show_passive(
    pet: WindowHandle<Pet>,
    kind: Kind,
    text: SharedString,
    cx: &mut AsyncApp,
) -> Result<AnyWindowHandle> {
    debug_assert!(kind.passive());
    let window = cx
        .update(|cx| cx.open_window(options(kind, cx), |_, cx| cx.new(|_| Aside(text))))??
        .into();
    show(pet, Pane { window, kind }, cx)?;
    Ok(window)
}

fn show(pet: WindowHandle<Pet>, pane: Pane, cx: &mut AsyncApp) -> Result<()> {
    let result = pet
        .update(cx, |state, _, cx| {
            state.pane = Some(pane);
            state.sync_asides(pet, cx);
        })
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
            title: Some(
                match kind {
                    Kind::Aside => "Sovpet · 搭话",
                    Kind::Reminder => "Sovpet · 提醒",
                    _ => "Sovpet · 聊一聊",
                }
                .into(),
            ),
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
    text: SharedString,
    scroll: gpui::ScrollHandle,
    pending: Option<Task<()>>,
}

impl Reply {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window);
        cx.observe_window_activation(window, |_, window, _| {
            if !window.is_window_active() {
                diag!(Debug, "reply.dismiss", reason = "blur");
                window.remove_window();
            }
        })
        .detach();
        Self {
            focus,
            text: "我在呢，耳朵借你。".into(),
            scroll: gpui::ScrollHandle::new(),
            pending: None,
        }
    }

    fn wait<T: Into<ai::Answer> + 'static>(
        &mut self,
        pet: WindowHandle<Pet>,
        source: AnyWindowHandle,
        response: async_channel::Receiver<T>,
        cx: &mut Context<Self>,
    ) {
        self.text = "…".into();
        // Dropping the view cancels this task and closes the sole receiver.
        // A result already queued on the UI loop can only update its own view.
        self.pending = Some(cx.spawn(async move |this, cx| {
            let mut answer = response.recv().await.map(Into::into).unwrap_or_else(|_| {
                diag!(Warn, "reply.channel_closed");
                String::from("暂时无法发送。").into()
            });
            let Ok(true) = pet.read_with(cx, |pet, _| {
                if answer.reminder.is_some() && pet.reminder.is_some() {
                    answer.reminder = None;
                    answer.text = "已有一个提醒。请先在托盘取消，再设新的。".into();
                }
                pet.motion.visible
                    && pet.motion.unlocked
                    && pet
                        .pane
                        .is_some_and(|pane| pane.window == source && pane.kind == Kind::Reply)
            }) else {
                return;
            };
            let Ok(Ok(Some(kind))) = source.update(cx, |_, window, cx| {
                this.update(cx, |reply, cx| {
                    if !window.is_window_active() {
                        window.remove_window();
                        return None;
                    }
                    reply.text = answer.text.clone().into();
                    cx.notify();
                    Some(reply.kind(window))
                })
            }) else {
                return;
            };
            diag!(
                Debug,
                "reply.accepted",
                id = answer.request_id,
                memory = answer.remembered.is_some()
            );
            // A cancelled, replaced or stale pane must not append a turn or
            // resurrect a fact. Only a successfully displayed answer gets here.
            let _ = pet.update(cx, |state, _, cx| {
                if state.pane.is_none_or(|p| p.window != source) {
                    return;
                }
                if let Some(reminder) = answer.reminder {
                    state.arm_reminder(pet, source, reminder, cx);
                }
                if let Some(turn) = answer.remembered {
                    state
                        .journal
                        .update(cx, |journal, cx| journal.complete(turn, answer.text, cx));
                }
            });
            if let Err(error) = resize(pet, source, kind, cx) {
                diag!(
                    Warn,
                    "reply.resize_failed",
                    id = answer.request_id,
                    code = crate::diagnostics::error_code(&error)
                );
            }
        }));
    }

    fn kind(&self, window: &Window) -> Kind {
        let run = window.text_style().to_run(self.text.len());
        let rows = |width: i32| {
            let inner_width = width as f32 - 2. * (REPLY_PADDING + 1.);
            window
                .text_system()
                .shape_text(
                    self.text.clone(),
                    px(REPLY_FONT),
                    std::slice::from_ref(&run),
                    Some(px(inner_width)),
                    None,
                )
                .map(|lines| {
                    lines
                        .iter()
                        .map(|line| 1 + line.wrap_boundaries().len())
                        .sum::<usize>()
                })
                .unwrap_or(5)
        };
        if rows(Kind::Reply.size().0) == 1 {
            Kind::Reply
        } else {
            let width = Kind::ExpandedReply { rows: 1 }.size().0;
            Kind::ExpandedReply { rows: rows(width) }
        }
    }
}

fn bubble() -> gpui::Div {
    chat_frame::surface()
        .border_1()
        .border_color(rgba(0xffffff22))
        .px(px(REPLY_PADDING))
        .py(px(10.))
        .line_height(px(CHAT_LINE_HEIGHT as f32))
        .text_size(px(REPLY_FONT))
        .text_color(rgb(0xf3f6f5))
}

// No focus handle, key bindings, activation observer or model request.
struct Aside(SharedString);

impl Render for Aside {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        bubble().child(self.0.clone())
    }
}

impl Render for Reply {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        bubble()
            .track_focus(&self.focus)
            .on_key_down(|event, window, cx| {
                if event.keystroke.key == "escape" && !event.keystroke.modifiers.modified() {
                    diag!(Debug, "reply.dismiss", reason = "escape");
                    window.remove_window();
                    cx.stop_propagation();
                }
            })
            .child(
                gpui::div()
                    .id("reply-body")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .child(self.text.clone()),
            )
    }
}

#[cfg(test)]
mod tests {
    mod asides;
    mod memory;
    mod recovery;
    mod returns;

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
        run_local(exercise);
    }

    fn run_local(
        check: impl AsyncFnOnce(WindowHandle<Pet>, &mut AsyncApp) -> Result<()> + 'static,
    ) {
        let outcome = Rc::new(RefCell::new(None));
        let result = outcome.clone();
        gpui::Application::new().run(move |cx| {
            super::super::open(cx, crate::skin::Skin::embedded().unwrap(), Mode::Local).unwrap();
            let pet = cx
                .windows()
                .into_iter()
                .find_map(|w| w.downcast::<Pet>())
                .unwrap();
            cx.spawn(async move |cx| {
                result.replace(Some(check(pet, cx).await));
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

    // Use the real waiting view and UI task but never open the credential store
    // or send a request, even on a developer machine with cloud chat enabled.
    async fn waiting_reply(
        pet: WindowHandle<Pet>,
        cx: &mut AsyncApp,
    ) -> Result<(HWND, async_channel::Sender<String>)> {
        let hwnd = reopen_and_send(pet, cx).await?;
        let source = pet.read_with(cx, |pet, _| pet.pane.unwrap().window)?;
        let (tx, rx) = async_channel::bounded(1);
        source.update(cx, |_, window, cx| {
            window
                .root::<Reply>()
                .flatten()
                .unwrap()
                .update(cx, |reply, cx| {
                    assert_eq!(reply.text.as_ref(), "我在呢，耳朵借你。");
                    reply.wait(pet, source, rx, cx);
                    assert_eq!(reply.text.as_ref(), "…");
                    cx.notify();
                });
        })?;
        Ok((hwnd, tx))
    }

    async fn exercise_responses(pet: WindowHandle<Pet>, cx: &mut AsyncApp) -> Result<()> {
        let pane = |cx: &AsyncApp| pet.read_with(cx, |pet, _| pet.pane).ok().flatten();
        let (hwnd, tx) = waiting_reply(pet, cx).await?;
        let source = pane(cx).unwrap().window;
        let foreground = unsafe { GetForegroundWindow() };
        let body = "这是用来验证长回复自动折行和滚动的本地文字。🙂\n".repeat(6);
        tx.try_send(body.clone())?;
        wait_for(cx, "scrollable reply", |cx| {
            source
                .update(cx, |_, window, cx| {
                    let entity = window.root::<Reply>().flatten().unwrap();
                    let reply = entity.read(cx);
                    reply.text.as_ref() == body && reply.scroll.max_offset().height > px(0.)
                })
                .unwrap_or(false)
        })
        .await?;
        ensure!(native(source, cx)? == hwnd && unsafe { GetForegroundWindow() } == foreground);
        check_rounded_corners(hwnd, pane_bounds(hwnd, Kind::ExpandedReply { rows: 5 })?)?;
        escape(hwnd);
        wait_for(cx, "close long reply", |cx| pane(cx).is_none()).await?;

        let (hwnd, tx) = waiting_reply(pet, cx).await?;
        escape(hwnd);
        wait_for(cx, "Esc cancels request", |cx| {
            pane(cx).is_none() && tx.is_closed()
        })
        .await?;
        let (_, tx) = waiting_reply(pet, cx).await?;
        open(pet, cx)?;
        wait_for(cx, "replacement cancels request", |_| tx.is_closed()).await?;
        ensure!(tx.try_send("迟到".into()).is_err());
        ensure!(pane(cx).is_some_and(|p| p.kind.is_composer()));

        // The response may already be queued before cancellation closes the
        // channel. Replace the pane in this same UI turn, before yielding.
        let (_, tx) = waiting_reply(pet, cx).await?;
        tx.try_send("已排队的旧回复".into())?;
        open(pet, cx)?;
        let replacement = pane(cx).unwrap().window;
        wait_for(cx, "discard queued reply", |_| tx.is_closed()).await?;
        ensure!(pane(cx).is_some_and(|p| p.window == replacement && p.kind.is_composer()));

        let (hwnd, tx) = waiting_reply(pet, cx).await?;
        unsafe { SendMessageW(hwnd, WM_ACTIVATE, Some(WPARAM(WA_INACTIVE as usize)), None) };
        wait_for(cx, "blur cancels request", |cx| {
            pane(cx).is_none() && tx.is_closed()
        })
        .await?;
        Ok(())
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

        exercise_responses(pet, cx).await?;
        let (_, tx) = waiting_reply(pet, cx).await?;
        pet.read_with(cx, |pet, _| pet.tray.hide_pet())?;
        wait_for(cx, "hide dismisses reply", |cx| {
            tx.is_closed()
                && pane(cx).is_none()
                && pet
                    .read_with(cx, |pet, _| !pet.motion.visible)
                    .unwrap_or(false)
        })
        .await?;
        super::super::set_pet_visible(pet, cx, true)?;
        finish(
            pet,
            input.window,
            Some(Turn {
                text: "迟到".into(),
                png: None,
            }),
            false,
            cx,
        )?;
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
        finish(
            pet,
            source,
            Some(Turn {
                text: "迟到".into(),
                png: None,
            }),
            false,
            cx,
        )?;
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
        let (_, tx) = waiting_reply(pet, cx).await?;
        unsafe {
            SendMessageW(
                pet_hwnd,
                WM_WTSSESSION_CHANGE,
                Some(WPARAM(WTS_SESSION_LOCK as usize)),
                None,
            )
        };
        wait_for(cx, "lock cancels request", |cx| {
            pane(cx).is_none() && tx.is_closed()
        })
        .await?;
        unsafe {
            SendMessageW(
                pet_hwnd,
                WM_WTSSESSION_CHANGE,
                Some(WPARAM(WTS_SESSION_UNLOCK as usize)),
                None,
            )
        };
        wait_for(cx, "unlock after cancellation", |cx| {
            pet.read_with(cx, |pet, _| pet.motion.unlocked)
                .unwrap_or(false)
        })
        .await?;
        ensure!(tx.try_send("迟到".into()).is_err() && pane(cx).is_none());
        // Leave a composer open for the native pet close at the end of the test.
        open(pet, cx)?;
        ensure!(pane(cx).is_some());
        Ok(())
    }
}
