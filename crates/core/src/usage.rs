use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UsageLimit {
    pub name: String,
    pub used_percent: f64,
    pub resets_at: Option<u64>,
    pub window_millis: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outlook {
    Lasts,
    RunsOutIn(u64),
    UsedUp,
}

impl UsageLimit {
    pub fn share_left(&self) -> f64 {
        (1. - self.used_percent / 100.).clamp(0., 1.)
    }

    pub fn millis_until_reset(&self, now: u64) -> Option<u64> {
        self.resets_at.map(|reset| reset.saturating_sub(now))
    }

    pub fn share_of_time_left(&self, now: u64) -> Option<f64> {
        let remaining = self.millis_until_reset(now).filter(|left| *left > 0)?;
        let window = self.window_millis.filter(|window| *window > 0)?;
        Some((remaining as f64 / window as f64).min(1.))
    }

    pub fn outlook(&self, now: u64) -> Option<Outlook> {
        if self.share_left() <= 0. {
            return Some(Outlook::UsedUp);
        }
        let time_left = self.share_of_time_left(now)?;
        if self.share_left() >= time_left {
            return Some(Outlook::Lasts);
        }
        let elapsed = (1. - time_left) * self.window_millis? as f64;
        let used = 1. - self.share_left();
        Some(Outlook::RunsOutIn(
            (elapsed * self.share_left() / used) as u64,
        ))
    }
}

pub fn countdown_label(millis: u64) -> String {
    let minutes = (millis / 60_000).max(1);
    match minutes {
        0..60 => format!("{minutes}m"),
        60..1440 => format!("{}h {}m", minutes / 60, minutes % 60),
        _ => format!("{}d {}h", minutes / 1440, minutes / 60 % 24),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MINUTE: u64 = 60_000;
    const HOUR: u64 = 60 * MINUTE;
    const NOW: u64 = 1_000 * HOUR;

    fn limit(used_percent: f64, resets_in: u64, window_millis: u64) -> UsageLimit {
        UsageLimit {
            name: "Session".into(),
            used_percent,
            resets_at: Some(NOW + resets_in),
            window_millis: Some(window_millis),
        }
    }

    #[test]
    fn a_limit_used_slower_than_time_passes_lasts() {
        let session = limit(18., 3 * HOUR, 5 * HOUR);
        assert_eq!(session.share_of_time_left(NOW), Some(0.6));
        assert_eq!(session.outlook(NOW), Some(Outlook::Lasts));
        assert_eq!(
            limit(0., 5 * HOUR, 5 * HOUR).outlook(NOW),
            Some(Outlook::Lasts)
        );
    }

    #[test]
    fn a_limit_used_faster_than_time_passes_runs_out_before_it_resets() {
        let half_gone = limit(80., 5 * HOUR, 10 * HOUR);
        let Some(Outlook::RunsOutIn(left)) = half_gone.outlook(NOW) else {
            panic!("{:?}", half_gone.outlook(NOW));
        };
        assert!(left.abs_diff(75 * MINUTE) < MINUTE, "{left}");
    }

    #[test]
    fn a_limit_past_its_end_is_used_up_and_never_below_nothing() {
        let over = limit(104., HOUR, 5 * HOUR);
        assert_eq!(over.share_left(), 0.);
        assert_eq!(over.outlook(NOW), Some(Outlook::UsedUp));
    }

    #[test]
    fn without_a_reset_ahead_there_is_no_pace() {
        let passed = UsageLimit {
            resets_at: Some(NOW - 1),
            ..limit(50., 0, 5 * HOUR)
        };
        let unknown = UsageLimit {
            resets_at: None,
            ..passed.clone()
        };
        for limit in [passed, unknown] {
            assert_eq!(limit.share_of_time_left(NOW), None);
            assert_eq!(limit.outlook(NOW), None);
        }
    }

    #[test]
    fn a_countdown_names_its_two_largest_units() {
        assert_eq!(countdown_label(0), "1m");
        assert_eq!(countdown_label(59 * MINUTE), "59m");
        assert_eq!(countdown_label(3 * HOUR + 21 * MINUTE), "3h 21m");
        assert_eq!(countdown_label(24 * HOUR), "1d 0h");
        assert_eq!(countdown_label(150 * HOUR), "6d 6h");
    }
}
