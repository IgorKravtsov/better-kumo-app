//! The setup guide: what a new user is walked through the first time Kumo opens a space (as
//! Better Kumo's Setup guide did for the tray app). It is drawn in the settings dialog, so it
//! moves, resizes and covers the office as Settings does; this module only decides its steps.

use crate::icons::Icon;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Welcome,
    /// Being in the Floor's call, the microphone and speakers.
    Calls,
    Notifications,
    /// Better Kumo on iPhone or Android, paired with this computer.
    Phone,
    /// The meetings module: recording and transcribing calls on this computer.
    Meetings,
    /// AI agents (kumo-mcp).
    Agents,
    /// Start at login, the tray, updates.
    Computer,
    Done,
}

impl Step {
    pub fn title(self) -> &'static str {
        match self {
            Step::Welcome => "Welcome",
            Step::Calls => "Calls",
            Step::Notifications => "Notifications",
            Step::Phone => "Your phone",
            Step::Meetings => "Meetings",
            Step::Agents => "AI agents",
            Step::Computer => "This computer",
            Step::Done => "Done",
        }
    }

    pub fn icon(self) -> Icon {
        match self {
            Step::Welcome => Icon::House,
            Step::Calls => Icon::Video,
            Step::Notifications => Icon::Bell,
            Step::Phone => Icon::Smartphone,
            Step::Meetings => Icon::Disc,
            Step::Agents => Icon::Bot,
            Step::Computer => Icon::Monitor,
            Step::Done => Icon::Smile,
        }
    }

    /// Steps the guide marks "optional": skipping them leaves Kumo as it is without them.
    pub fn optional(self) -> bool {
        matches!(self, Step::Phone | Step::Meetings | Step::Agents)
    }

    /// The step reads the built-in Relay (Better Kumo's phones, meetings and agents), which
    /// Settings shows on its Phones, Recordings and AI agents pages.
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    pub fn uses_relay(self) -> bool {
        matches!(self, Step::Phone | Step::Meetings | Step::Agents)
    }
}

/// The steps for this copy of Kumo: the browser has no Relay or computer settings, a build
/// without calls has no call settings or meetings.
pub fn steps(calls: bool, desktop: bool) -> Vec<Step> {
    [
        Step::Welcome,
        Step::Calls,
        Step::Notifications,
        Step::Phone,
        Step::Meetings,
        Step::Agents,
        Step::Computer,
        Step::Done,
    ]
    .into_iter()
    .filter(|s| match s {
        Step::Calls => calls,
        Step::Meetings => calls && desktop,
        Step::Phone | Step::Agents | Step::Computer => desktop,
        _ => true,
    })
    .collect()
}

/// The steps of this build.
pub fn all() -> Vec<Step> {
    steps(crate::calls::AVAILABLE, cfg!(not(target_arch = "wasm32")))
}

/// The guide's place: which step shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Guide {
    pub step: Step,
}

impl Default for Guide {
    fn default() -> Self {
        Self {
            step: Step::Welcome,
        }
    }
}

impl Guide {
    fn index(self, steps: &[Step]) -> usize {
        steps.iter().position(|s| *s == self.step).unwrap_or(0)
    }

    /// The step after this one; none after the last (the guide is finished).
    pub fn next(self, steps: &[Step]) -> Option<Step> {
        steps.get(self.index(steps) + 1).copied()
    }

    /// The step before this one; none on the first.
    pub fn back(self, steps: &[Step]) -> Option<Step> {
        self.index(steps)
            .checked_sub(1)
            .and_then(|i| steps.get(i))
            .copied()
    }

    /// "Step 2 of 6", counting only the steps between Welcome and Done.
    pub fn counter(self, steps: &[Step]) -> Option<(usize, usize)> {
        let middle = steps.len().saturating_sub(2);
        match self.step {
            Step::Welcome | Step::Done => None,
            _ => Some((self.index(steps), middle)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_browser_and_a_build_without_calls_get_fewer_steps() {
        assert_eq!(steps(true, true).len(), 8);
        assert_eq!(
            steps(true, false),
            vec![Step::Welcome, Step::Calls, Step::Notifications, Step::Done]
        );
        assert_eq!(
            steps(false, true),
            vec![
                Step::Welcome,
                Step::Notifications,
                Step::Phone,
                Step::Agents,
                Step::Computer,
                Step::Done
            ]
        );
    }

    #[test]
    fn walks_forward_and_back_and_ends_after_done() {
        let s = steps(true, true);
        let mut g = Guide::default();
        assert_eq!(g.back(&s), None);
        let mut seen = vec![g.step];
        while let Some(next) = g.next(&s) {
            g.step = next;
            seen.push(next);
        }
        assert_eq!(seen, s);
        assert_eq!(g.step, Step::Done);
        assert_eq!(g.back(&s), Some(Step::Computer));
    }

    #[test]
    fn counts_only_the_steps_in_the_middle() {
        let s = steps(true, true);
        assert_eq!(Guide::default().counter(&s), None);
        assert_eq!(Guide { step: Step::Calls }.counter(&s), Some((1, 6)));
        assert_eq!(
            Guide {
                step: Step::Computer
            }
            .counter(&s),
            Some((6, 6))
        );
        assert_eq!(Guide { step: Step::Done }.counter(&s), None);
    }

    #[test]
    fn a_step_missing_from_this_build_counts_as_the_first() {
        let browser = steps(true, false);
        let g = Guide { step: Step::Phone };
        assert_eq!(g.next(&browser), Some(Step::Calls));
    }
}
