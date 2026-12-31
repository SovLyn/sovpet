// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: TDM reserved under EU 2019/790 Art. 4(3), subject to LICENSE

//! One process-local countdown. Only the accepted manual turn can create it.

use std::time::Duration;

use gpui::{AnyWindowHandle, Context, SharedString, Task, Timer, WindowHandle};

use super::{Pet, chat};
use crate::{
    ai::Reminder,
    platform::{chat::Kind, session},
};

pub(super) struct Pending {
    pet: WindowHandle<Pet>,
    confirmation: AnyWindowHandle,
    due: Duration,
    text: SharedString,
    timer: Option<Task<()>>,
}

impl Pet {
    pub(super) fn arm_reminder(
        &mut self,
        pet: WindowHandle<Pet>,
        confirmation: AnyWindowHandle,
        reminder: Reminder,
        cx: &mut Context<Self>,
    ) {
        debug_assert!(self.reminder.is_none());
        self.reminder = Some(Pending {
            pet,
            confirmation,
            due: session::uptime() + reminder.delay(),
            text: reminder.bubble().into(),
            timer: None,
        });
        self.tray.reminder_pending(true);
        self.sync_reminder(cx);
    }

    pub(super) fn cancel_reminder(&mut self) {
        if self.reminder.take().is_some() {
            self.tray.reminder_pending(false);
        }
    }

    // Explicit reminders are not random asides. Quiet mode and their cooldown
    // don't suppress them. Don't replace an unrelated chat or a draft, though.
    fn can_remind(&self, pending: &Pending) -> bool {
        self.motion.visible
            && self.motion.unlocked
            && self.settings_panel.is_none()
            && self.picker.is_none()
            && self.press.is_none()
            && self
                .pane
                .is_none_or(|p| p.window == pending.confirmation || p.kind == Kind::Aside)
    }

    pub(super) fn sync_reminder(&mut self, cx: &mut Context<Self>) {
        let Some(pending) = &self.reminder else {
            return;
        };
        let ready = self.can_remind(pending);
        let pending = self.reminder.as_mut().unwrap();
        if !ready {
            pending.timer = None;
            return;
        }
        if pending.timer.is_some() {
            return;
        }
        // GetTickCount64 includes sleep. Recompute on restore rather than
        // keeping a timer alive on a hidden desktop, or waking the machine.
        let delay = pending.due.saturating_sub(session::uptime());
        let pet = pending.pet;
        pending.timer = Some(cx.spawn(async move |_, cx| {
            Timer::after(delay).await;
            let Ok(Some(text)) = pet.update(cx, |state, _, cx| {
                let pending = state.reminder.as_ref()?;
                if !state.can_remind(pending) || !session::is_unlocked() {
                    state.reminder.as_mut()?.timer = None;
                    return None;
                }
                let text = pending.text.clone();
                state.cancel_reminder();
                state.dismiss_aside(cx);
                state.dismiss_chat(cx);
                Some(text)
            }) else {
                return;
            };
            match chat::show_passive(pet, Kind::Reminder, text, cx) {
                Ok(window) => cx
                    .spawn(async move |cx| {
                        Timer::after(Duration::from_secs(10)).await;
                        let _ = window.update(cx, |_, w, _| w.remove_window());
                    })
                    .detach(),
                Err(error) => diag!(
                    Warn,
                    "reminder.display_failed",
                    code = crate::diagnostics::error_code(&error)
                ),
            }
        }));
    }
}
