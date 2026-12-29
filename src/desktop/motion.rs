// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: TDM reserved under EU 2019/790 Art. 4(3), subject to LICENSE

use std::time::Duration;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Pose {
    #[default]
    Idle,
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
    blink_index: usize,
}

const PAUSES_MS: [u64; 4] = [4200, 5600, 3100, 4800];

impl Motion {
    // One deadline at a time. Returning None drops the current task: no idle
    // wakeups for static skins, hidden windows, or locked sessions.
    pub fn enter(&mut self, pose: Pose, blink: Option<Duration>) -> Option<(Duration, Pose)> {
        if !self.visible || !self.unlocked {
            self.pose = Pose::Idle;
            return None;
        }
        self.pose = pose;
        Some(match pose {
            Pose::Dragging => return None,
            Pose::Happy => (Duration::from_millis(900), Pose::Idle),
            Pose::Idle => {
                blink?;
                (
                    Duration::from_millis(PAUSES_MS[self.blink_index]),
                    Pose::Closing,
                )
            }
            Pose::Closing => {
                self.blink_index = (self.blink_index + 1) % PAUSES_MS.len();
                (blink?, Pose::Closed)
            }
            Pose::Closed => (blink?, Pose::Opening),
            Pose::Opening => (blink?, Pose::Idle),
        })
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
        let (rest, next) = motion.enter(Pose::Idle, Some(STEP)).unwrap();
        assert!(rest.as_secs() >= 3);
        assert_eq!(next, Pose::Closing);
        for (from, to) in [
            (Pose::Closing, Pose::Closed),
            (Pose::Closed, Pose::Opening),
            (Pose::Opening, Pose::Idle),
        ] {
            assert_eq!(motion.enter(from, Some(STEP)), Some((STEP, to)));
        }
        assert_ne!(motion.enter(Pose::Idle, Some(STEP)).unwrap().0, rest);
        motion.enter(Pose::Closing, Some(STEP));
        assert_eq!(
            motion.enter(Pose::Happy, Some(STEP)),
            Some((Duration::from_millis(900), Pose::Idle))
        );
        assert_eq!(motion.pose, Pose::Happy);
    }

    #[test]
    fn dragging_supersedes_feedback_and_never_arms_a_timer() {
        let mut motion = awake();
        motion.enter(Pose::Happy, Some(STEP));
        assert!(motion.enter(Pose::Dragging, Some(STEP)).is_none());
        assert_eq!(motion.pose, Pose::Dragging);
        assert!(motion.enter(Pose::Idle, Some(STEP)).is_some());
    }

    #[test]
    fn no_timer_without_frames_or_while_hidden_or_locked() {
        let mut motion = awake();
        assert!(motion.enter(Pose::Idle, None).is_none());
        for (visible, unlocked) in [(false, true), (false, false), (true, false)] {
            motion.visible = visible;
            motion.unlocked = unlocked;
            for pose in [Pose::Idle, Pose::Happy, Pose::Closed] {
                assert!(motion.enter(pose, Some(STEP)).is_none());
                assert_eq!(motion.pose, Pose::Idle);
            }
        }
    }
}
