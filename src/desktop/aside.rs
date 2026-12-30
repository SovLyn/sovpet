// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: TDM reserved under EU 2019/790 Art. 4(3), subject to LICENSE

//! Occasional local one-liners. Never use the chat worker or inspect the conversation.

use std::time::Duration;

use gpui::{App, AsyncApp, Context, Timer, WindowHandle};

use super::{Pet, chat};
use crate::platform::{self, chat::Kind};

const DISPLAY: Duration = Duration::from_secs(6);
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
        if self.pane.is_some_and(|p| p.kind == Kind::Aside) {
            self.dismiss_chat(cx);
        }
    }

    fn asides_enabled(&self) -> bool {
        self.motion.visible && self.motion.unlocked && !self.tray.quiet()
    }

    pub(super) fn sync_asides(&mut self, handle: WindowHandle<Pet>, cx: &mut Context<Self>) {
        if !self.asides_enabled() {
            self.aside_timer = None;
            self.dismiss_aside(cx);
        } else if self.pane.is_some_and(|p| p.kind != Kind::Aside) {
            // Opening a manual conversation cancels the whole interval. Its
            // window-close notification starts a fresh one, even after Esc.
            self.aside_timer = None;
        } else if self.aside_timer.is_none() {
            self.aside_timer = Some(cx.spawn(async move |_, cx| {
                run(handle, cx, delay, platform::foreground_is_windowed).await;
            }));
        }
    }
}

pub(super) async fn run(
    pet: WindowHandle<Pet>,
    cx: &mut AsyncApp,
    interval: fn() -> Duration,
    windowed: impl Fn() -> bool,
) {
    let mut previous = None;
    loop {
        Timer::after(interval()).await;
        let Ok(ready) = pet.read_with(cx, |pet, _| {
            pet.asides_enabled() && pet.pane.is_none() && pet.press.is_none()
        }) else {
            return;
        };
        if !ready || !windowed() {
            continue; // Skip, never queue or catch up.
        }
        let index = pick(previous);
        match chat::show_aside(pet, LINES[index], cx) {
            Ok(source) => {
                previous = Some(index);
                Timer::after(DISPLAY).await;
                // Only close this exact window, never a replacement composer.
                let _ = source.update(cx, |_, window, _| window.remove_window());
            }
            Err(error) => eprintln!("Sovpet 搭话气泡显示失败：{error:#}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_lines_do_not_repeat_and_intervals_stay_in_range() {
        assert_eq!(DISPLAY, Duration::from_secs(6));
        assert!(
            LINES
                .iter()
                .all(|s| (1..=17).contains(&s.chars().count()) && !s.contains('\n'))
        );
        for i in 0..LINES.len() {
            assert_ne!(LINES[i], LINES[pick(Some(i))]);
            assert!((2700..=5400).contains(&delay().as_secs()));
        }
    }
}
