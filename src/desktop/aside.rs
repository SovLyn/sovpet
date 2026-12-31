// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: TDM reserved under EU 2019/790 Art. 4(3), subject to LICENSE

//! Ordinary asides stay local. Only a confirmed return can start a cloud greeting.

use std::time::Duration;

use gpui::{App, AsyncApp, Context, SharedString, Task, Timer, WindowHandle};

use super::{Pet, absence, chat};
use crate::{
    ai::{self, Away, Mode},
    platform::{self, chat::Kind, session},
};

const DISPLAY: Duration = Duration::from_secs(6);
const SETTLE: Duration = Duration::from_secs(3);
const COOLDOWN: Duration = Duration::from_secs(30 * 60);
const LINES: &[&str] = &[
    "我没摸鱼，我在给桌面站岗。",
    "肩膀可以下班了，放松一下？",
    "刚才眨了下眼，算运动了吧。",
    "要不喝口水？我替你看家。",
    "我申请休息。顺便也替你申请了。",
    "今天也没长高，怪桌面太平。",
    "伸个懒腰？我负责喊一二三。",
    "悄悄冒个泡。好了，潜回去。",
];
const SHORT_RETURN: &[&str] = &["回来啦？位置给你留着呢。", "你回来得正好，我刚站完岗。"];
const LONG_RETURN: &[&str] = &["欢迎回来，我都睡了好几觉了。", "可算换班了，桌面交还给你。"];

pub(super) struct Asides {
    pub(super) windowed: fn() -> bool,
    pub(super) timer: Option<Task<()>>,
    greeting: Option<Task<()>>,
    last: Option<Duration>,
}

impl Default for Asides {
    fn default() -> Self {
        Self {
            windowed: platform::foreground_is_windowed,
            timer: None,
            greeting: None,
            last: None,
        }
    }
}

impl Asides {
    // Reserve before starting a request, even if it later fails or is cancelled.
    fn reserve(&mut self, now: Duration) -> bool {
        if self
            .last
            .is_some_and(|last| now.saturating_sub(last) < COOLDOWN)
        {
            diag!(Debug, "aside.skip", reason = "cooldown");
            return false;
        }
        self.last = Some(now);
        true
    }
}

fn delay() -> Duration {
    Duration::from_secs(fastrand::u64(45 * 60..=90 * 60))
}

fn pick(previous: Option<usize>) -> usize {
    match previous {
        None => fastrand::usize(..LINES.len()),
        Some(i) => (i + fastrand::usize(1..LINES.len())) % LINES.len(),
    }
}

impl Pet {
    pub(super) fn dismiss_aside(&mut self, cx: &mut App) {
        // This task owns both the delay and the sole response receiver. Dropping
        // it also invalidates replies queued before a hide/restore or new return.
        self.asides.greeting = None;
        if self.pane.is_some_and(|p| p.kind == Kind::Aside) {
            self.dismiss_chat(cx);
        }
    }

    fn asides_enabled(&self) -> bool {
        self.motion.visible
            && self.motion.unlocked
            && self.settings_panel.is_none()
            && !self.tray.quiet()
    }

    fn ready_for_aside(&self) -> bool {
        self.asides_enabled()
            && self.pane.is_none()
            && self.picker.is_none()
            && self.press.is_none()
    }

    pub(super) fn sync_asides(&mut self, handle: WindowHandle<Pet>, cx: &mut Context<Self>) {
        self.sync_reminder(cx);
        if !self.asides_enabled() || self.pane.is_some_and(|p| p.kind != Kind::Aside) {
            // A manual conversation cancels the whole interval. Its window-close
            // notification starts a fresh one, even after Esc.
            if self.asides.timer.take().is_some() {
                diag!(Debug, "aside.paused");
            }
            self.dismiss_aside(cx);
        } else if self.asides.timer.is_none() {
            let windowed = self.asides.windowed;
            self.asides.timer = Some(cx.spawn(async move |_, cx| {
                run(handle, cx, delay, windowed, session::uptime).await;
            }));
        }
    }

    pub(super) fn on_return(
        &mut self,
        handle: WindowHandle<Pet>,
        elapsed: Duration,
        cx: &mut Context<Self>,
    ) {
        if elapsed < Duration::from_secs(600) || !self.ready_for_aside() {
            diag!(
                Debug,
                "return.skip",
                short = elapsed < Duration::from_secs(600),
                ready = self.ready_for_aside()
            );
            return;
        }
        diag!(Debug, "return.scheduled", delay_ms = SETTLE.as_millis());
        self.asides.greeting = Some(cx.spawn(async move |_, cx| {
            Timer::after(SETTLE).await;
            let Some(away) = absence::select(elapsed, || fastrand::u8(..3) == 0) else {
                diag!(Debug, "return.skip", reason = "sample");
                return;
            };
            greet(handle, away, cx).await;
        }));
    }
}

async fn greet(pet: WindowHandle<Pet>, away: Away, cx: &mut AsyncApp) {
    let ready = |state: &Pet| {
        state.ready_for_aside() && session::is_unlocked() && (state.asides.windowed)()
    };
    let Ok(Some((mode, persona))) = pet.update(cx, |state, _, cx| {
        let mode = state.mode(cx);
        if state.preferences.read(cx).busy || mode == Mode::InvalidConfig || !ready(state) {
            diag!(
                Debug,
                "return.skip",
                reason = "unavailable",
                config_invalid = mode == Mode::InvalidConfig
            );
            return None;
        }
        state
            .asides
            .reserve(session::uptime())
            .then(|| (mode, state.preferences.read(cx).persona.clone()))
    }) else {
        return;
    };
    let text = if mode == Mode::Local {
        diag!(Debug, "return.local");
        let lines = match away {
            Away::UnderHour => SHORT_RETURN,
            Away::HourOrMore => LONG_RETURN,
        };
        lines[fastrand::usize(..lines.len())].into()
    } else {
        let response = ai::greeting(mode, away, session::local_hour(), persona);
        // Bound the entire wait, including thread startup and credential access.
        let Some(text) = futures_lite::future::or(
            async {
                Timer::after(ai::GREETING_TIMEOUT).await;
                diag!(Warn, "return.timeout");
                None
            },
            async { response.recv().await.ok() },
        )
        .await
        else {
            return;
        };
        if !pet.read_with(cx, |state, _| ready(state)).unwrap_or(false) {
            diag!(Debug, "return.skip", reason = "stale");
            return;
        }
        text.into()
    };
    display(pet, text, cx).await;
}

async fn display(pet: WindowHandle<Pet>, text: SharedString, cx: &mut AsyncApp) -> bool {
    match chat::show_passive(pet, Kind::Aside, text, cx) {
        Ok(source) => {
            diag!(Debug, "aside.shown");
            Timer::after(DISPLAY).await;
            // Only close this exact window, never a replacement composer.
            let _ = source.update(cx, |_, window, _| window.remove_window());
            true
        }
        Err(error) => {
            diag!(
                Warn,
                "aside.display_failed",
                code = crate::diagnostics::error_code(&error)
            );
            false
        }
    }
}

pub(super) async fn run(
    pet: WindowHandle<Pet>,
    cx: &mut AsyncApp,
    interval: fn() -> Duration,
    windowed: impl Fn() -> bool,
    now: impl Fn() -> Duration,
) {
    let mut previous = None;
    loop {
        let wait = interval();
        diag!(Debug, "aside.scheduled", delay_s = wait.as_secs());
        Timer::after(wait).await;
        let Ok(ready) = pet.update(cx, |state, _, _| {
            if !state.ready_for_aside() || !windowed() {
                diag!(Debug, "aside.skip", reason = "unavailable");
                return false;
            }
            state.asides.reserve(now())
        }) else {
            return;
        };
        if !ready {
            continue; // Skip, never queue or catch up.
        }
        let index = pick(previous);
        if display(pet, LINES[index].into(), cx).await {
            previous = Some(index);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_lines_do_not_repeat_and_intervals_stay_in_range() {
        assert_eq!(DISPLAY, Duration::from_secs(6));
        assert_eq!(SETTLE, Duration::from_secs(3));
        for lines in [LINES, SHORT_RETURN, LONG_RETURN] {
            assert!(
                lines
                    .iter()
                    .all(|s| (1..=17).contains(&s.chars().count()) && !s.contains('\n'))
            );
        }
        for i in 0..LINES.len() {
            assert_ne!(LINES[i], LINES[pick(Some(i))]);
            assert!((2700..=5400).contains(&delay().as_secs()));
        }
    }

    #[test]
    fn shared_cooldown_runs_from_start_even_without_a_reply() {
        let mut state = Asides::default();
        assert!(state.reserve(Duration::from_secs(10)));
        assert!(!state.reserve(Duration::from_secs(9)));
        assert!(!state.reserve(Duration::from_millis(1_809_999)));
        assert!(state.reserve(Duration::from_secs(1810)));
    }
}
