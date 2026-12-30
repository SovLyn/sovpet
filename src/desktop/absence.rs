// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: TDM reserved under EU 2019/790 Art. 4(3), subject to LICENSE

//! Fold a sequence of Windows notifications into at most one return.

use std::time::Duration;

use crate::{ai::Away, platform::session::Change};

#[derive(Default)]
pub(super) struct Absence {
    since: Option<Duration>,
    suspended: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Transition {
    Pause,
    Resume(Option<Duration>),
    Ignore,
}

impl Absence {
    pub(super) fn observe(
        &mut self,
        change: Change,
        at: Duration,
        unlocked: impl FnOnce() -> bool,
    ) -> Transition {
        match change {
            Change::Lock | Change::Suspend => {
                self.since.get_or_insert(at);
                self.suspended |= change == Change::Suspend;
                return Transition::Pause;
            }
            // This broadcast also precedes a user wake. It proves neither
            // presence nor absence and must not end the current interval.
            Change::ResumeAutomatic => return Transition::Ignore,
            Change::ResumeActivity if !self.suspended || !unlocked() => return Transition::Ignore,
            Change::Unlock | Change::ResumeActivity => {}
        }
        self.suspended = false;
        Transition::Resume(self.since.take().and_then(|start| at.checked_sub(start)))
    }
}

pub(super) fn select(elapsed: Duration, one_in_three: impl FnOnce() -> bool) -> Option<Away> {
    match elapsed.as_secs() {
        0..600 => None,
        600..3600 => one_in_three().then_some(Away::UnderHour),
        _ => Some(Away::HourOrMore),
    }
}

#[cfg(test)]
mod tests {
    use super::{Change::*, Transition::*, *};
    use Duration as D;

    #[test]
    fn only_the_middle_band_draws_once() {
        let never = || panic!("unexpected draw");
        assert_eq!(select(D::from_millis(599_999), never), None);
        for ms in [600_000, 3_599_999] {
            assert_eq!(select(D::from_millis(ms), || true), Some(Away::UnderHour));
            assert_eq!(select(D::from_millis(ms), || false), None);
        }
        assert_eq!(select(D::from_secs(3600), never), Some(Away::HourOrMore));
    }

    #[test]
    fn earliest_departure_survives_unattended_wakes_and_repeated_locks() {
        let mut state = Absence::default();
        let mut event = |change, secs| state.observe(change, D::from_secs(secs), || false);
        assert_eq!(event(Lock, 1), Pause);
        assert_eq!(event(Suspend, 500), Pause);
        assert_eq!(event(ResumeAutomatic, 1000), Ignore);
        assert_eq!(event(Suspend, 1100), Pause);
        assert_eq!(event(Lock, 1600), Pause);
        assert_eq!(event(ResumeActivity, 3600), Ignore);
        assert_eq!(event(Unlock, 3601), Resume(Some(D::from_secs(3600))));
        assert_eq!(event(Unlock, 3604), Resume(None));
    }

    #[test]
    fn user_activity_needs_a_suspend_and_an_unlocked_session() {
        let mut state = Absence::default();
        let mut event = |change, secs| state.observe(change, D::from_secs(secs), || true);
        assert_eq!(event(Unlock, 0), Resume(None));
        assert_eq!(event(ResumeActivity, 1), Ignore);
        assert_eq!(event(Suspend, 2), Pause);
        assert_eq!(event(ResumeAutomatic, 601), Ignore);
        assert_eq!(event(ResumeActivity, 602), Resume(Some(D::from_secs(600))));
        assert_eq!(event(ResumeActivity, 603), Ignore);
        assert_eq!(event(Unlock, 604), Resume(None));
        assert_eq!(event(Lock, 700), Pause);
        assert_eq!(event(ResumeActivity, 2000), Ignore);
        assert_eq!(event(Unlock, 600), Resume(None)); // anomalous clock
        assert_eq!(event(Unlock, 3000), Resume(None));
    }
}
