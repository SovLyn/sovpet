// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: TDM reserved under EU 2019/790 Art. 4(3), subject to LICENSE

use std::time::Duration;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Pose {
    #[default]
    Idle,
    Rising,
    LeanLeft,
    LeanRight,
    Falling,
    Rest,
    Closing,
    Closed,
    Opening,
    Happy,
    Dragging,
}

#[derive(Default)]
pub(super) struct Motion {
    pub visible: bool,
    pub unlocked: bool,
    pub pose: Pose,
    cycle: usize,
}

const PAUSES_MS: [u64; 4] = [4200, 5600, 3100, 4800];
const LIFT_MS: u64 = 350;
const PEAK_MS: u64 = 600;
const REST_MS: u64 = 500;

impl Motion {
    // One deadline at a time. Returning None drops the current task: no idle
    // wakeups for static skins, hidden windows, locked sessions or dragging.
    pub fn enter(
        &mut self,
        pose: Pose,
        blink: Option<Duration>,
        breathe: bool,
    ) -> Option<(Duration, Pose)> {
        let ms = Duration::from_millis;
        if !self.visible || !self.unlocked {
            self.pose = Pose::Idle;
            return None;
        }
        self.pose = pose;
        Some(match pose {
            Pose::Dragging => return None,
            Pose::Happy => (ms(900), Pose::Idle),
            Pose::Idle => {
                let pause = PAUSES_MS[self.cycle];
                if breathe {
                    // Fit the motion inside the blink interval, never start a second timer.
                    let rest = if blink.is_some() { REST_MS } else { 0 };
                    let delay = pause - 2 * LIFT_MS - PEAK_MS - rest;
                    (ms(delay), Pose::Rising)
                } else {
                    blink?;
                    self.advance_cycle();
                    (ms(pause), Pose::Closing)
                }
            }
            Pose::Rising => {
                let peak = if self.cycle.is_multiple_of(2) {
                    Pose::LeanLeft
                } else {
                    Pose::LeanRight
                };
                self.advance_cycle();
                (ms(LIFT_MS), peak)
            }
            Pose::LeanLeft | Pose::LeanRight => (ms(PEAK_MS), Pose::Falling),
            Pose::Falling => (
                ms(LIFT_MS),
                if blink.is_some() {
                    Pose::Rest
                } else {
                    Pose::Idle
                },
            ),
            Pose::Rest => (ms(REST_MS), Pose::Closing),
            Pose::Closing => (blink?, Pose::Closed),
            Pose::Closed => (blink?, Pose::Opening),
            Pose::Opening => (blink?, Pose::Idle),
        })
    }

    fn advance_cycle(&mut self) {
        self.cycle = (self.cycle + 1) % PAUSES_MS.len();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const STEP: Duration = Duration::from_millis(60);

    fn awake() -> Motion {
        Motion {
            visible: true,
            unlocked: true,
            ..Motion::default()
        }
    }

    #[test]
    fn blink_reopens_then_rests_and_click_preempts_it() {
        let mut motion = awake();
        let (rest, next) = motion.enter(Pose::Idle, Some(STEP), false).unwrap();
        assert!(rest.as_secs() >= 3);
        assert_eq!(next, Pose::Closing);
        for (from, to) in [
            (Pose::Closing, Pose::Closed),
            (Pose::Closed, Pose::Opening),
            (Pose::Opening, Pose::Idle),
        ] {
            assert_eq!(motion.enter(from, Some(STEP), false), Some((STEP, to)));
        }
        assert_ne!(motion.enter(Pose::Idle, Some(STEP), false).unwrap().0, rest);
        motion.enter(Pose::Closing, Some(STEP), false);
        assert_eq!(
            motion.enter(Pose::Happy, Some(STEP), false),
            Some((Duration::from_millis(900), Pose::Idle))
        );
        assert_eq!(motion.pose, Pose::Happy);
    }

    #[test]
    fn breathing_alternates_direction_without_delaying_or_requiring_a_blink() {
        for blink in [None, Some(STEP)] {
            let mut motion = awake();
            for (index, pause) in PAUSES_MS.into_iter().cycle().take(8).enumerate() {
                let peak = if index.is_multiple_of(2) {
                    Pose::LeanLeft
                } else {
                    Pose::LeanRight
                };
                let mut elapsed = Duration::ZERO;
                let mut pose = Pose::Idle;
                for expected in [
                    Pose::Rising,
                    peak,
                    Pose::Falling,
                    if blink.is_some() {
                        Pose::Rest
                    } else {
                        Pose::Idle
                    },
                ] {
                    let (wait, next) = motion.enter(pose, blink, true).unwrap();
                    assert_eq!(next, expected);
                    elapsed += wait;
                    pose = next;
                }
                if blink.is_some() {
                    let (wait, next) = motion.enter(pose, blink, true).unwrap();
                    assert_eq!(next, Pose::Closing);
                    elapsed += wait;
                }
                assert_eq!(elapsed, Duration::from_millis(pause));
            }
        }
    }

    #[test]
    fn dragging_supersedes_feedback_and_never_arms_a_timer() {
        let mut motion = awake();
        motion.enter(Pose::Happy, Some(STEP), true);
        assert!(motion.enter(Pose::Dragging, Some(STEP), true).is_none());
        assert_eq!(motion.pose, Pose::Dragging);
        assert!(motion.enter(Pose::Idle, Some(STEP), true).is_some());
    }

    #[test]
    fn no_timer_without_frames_or_while_hidden_or_locked() {
        let mut motion = awake();
        assert!(motion.enter(Pose::Idle, None, false).is_none());
        for (visible, unlocked) in [(false, true), (false, false), (true, false)] {
            motion.visible = visible;
            motion.unlocked = unlocked;
            for pose in [
                Pose::Idle,
                Pose::Happy,
                Pose::Closed,
                Pose::Rising,
                Pose::Dragging,
            ] {
                assert!(motion.enter(pose, Some(STEP), true).is_none());
                assert_eq!(motion.pose, Pose::Idle);
            }
        }
    }
}
