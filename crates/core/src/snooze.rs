use jiff::ToSpan;
use jiff::ZonedDateTime;
use jiff::civil::{Date, Weekday};
use serde::{Deserialize, Serialize};

const EVENING_HOUR: i8 = 18;
const MORNING_HOUR: i8 = 9;

const MINUTE_MILLIS: u64 = 60_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Snooze {
    Until(u64),
    UntilWoken,
}

impl Snooze {
    pub fn ended_at(self, now: u64) -> Option<u64> {
        match self {
            Self::Until(end) if end <= now => Some(end),
            Self::Until(_) | Self::UntilWoken => None,
        }
    }

    pub fn wake_label(self, now: u64) -> Option<String> {
        let Self::Until(end) = self else {
            return None;
        };
        let minutes = end.saturating_sub(now).div_ceil(MINUTE_MILLIS).max(1);
        Some(match minutes {
            0..60 => format!("in {minutes}m"),
            60..1440 => format!("in {}h", minutes.div_ceil(60)),
            _ => format!("in {}d", minutes.div_ceil(1440)),
        })
    }

    pub(crate) fn wakes_at(self) -> u64 {
        match self {
            Self::Until(end) => end,
            Self::UntilWoken => u64::MAX,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnoozeChoice {
    pub label: &'static str,
    pub when: Option<String>,
    pub snooze: Snooze,
}

pub fn snooze_choices(now: &ZonedDateTime) -> Vec<SnoozeChoice> {
    let today = now.date();
    let after = |hours: i64| now.checked_add(hours.hours()).ok();
    let at = |date: Date, hour: i8| {
        date.at(hour, 0, 0, 0)
            .to_zoned_datetime(now.time_zone().clone())
            .ok()
    };
    let morning = |date: Result<Date, jiff::Error>| at(date.ok()?, MORNING_HOUR);

    let mut times: Vec<(&'static str, ZonedDateTime)> = [
        ("In 1 hour", after(1)),
        ("In 3 hours", after(3)),
        ("This evening", at(today, EVENING_HOUR)),
        ("Tomorrow", morning(today.tomorrow())),
        ("Next week", morning(today.nth_weekday(1, Weekday::Monday))),
    ]
    .into_iter()
    .filter_map(|(label, time)| Some((label, time.filter(|time| time > now)?)))
    .collect();
    let minute = |time: &ZonedDateTime| time.timestamp().as_second().div_euclid(60);
    times.sort_by_key(|(_, time)| minute(time));
    times.dedup_by_key(|(_, time)| minute(time));

    let timed = times.into_iter().map(|(label, time)| {
        let format = match time.date() == today {
            true => "%-I:%M %p",
            false => "%a %-I:%M %p",
        };
        SnoozeChoice {
            label,
            when: Some(time.strftime(format).to_string()),
            snooze: Snooze::Until(time.timestamp().as_millisecond().max(0) as u64),
        }
    });
    timed
        .chain([SnoozeChoice {
            label: "Until you wake it",
            when: None,
            snooze: Snooze::UntilWoken,
        }])
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn offered(now: &str) -> Vec<(&'static str, String)> {
        let now: ZonedDateTime = now.parse().unwrap();
        snooze_choices(&now)
            .into_iter()
            .map(|choice| (choice.label, choice.when.unwrap_or_default()))
            .collect()
    }

    fn row(label: &'static str, when: &str) -> (&'static str, String) {
        (label, when.to_owned())
    }

    #[test]
    fn the_choices_come_soonest_first_and_name_the_day_when_it_is_not_today() {
        assert_eq!(
            offered("2026-04-08T14:30[America/New_York]"),
            [
                row("In 1 hour", "3:30 PM"),
                row("In 3 hours", "5:30 PM"),
                row("This evening", "6:00 PM"),
                row("Tomorrow", "Thu 9:00 AM"),
                row("Next week", "Mon 9:00 AM"),
                row("Until you wake it", ""),
            ]
        );
        assert_eq!(
            offered("2026-04-08T23:00[America/New_York]"),
            [
                row("In 1 hour", "Thu 12:00 AM"),
                row("In 3 hours", "Thu 2:00 AM"),
                row("Tomorrow", "Thu 9:00 AM"),
                row("Next week", "Mon 9:00 AM"),
                row("Until you wake it", ""),
            ],
            "the evening is over"
        );
    }

    #[test]
    fn a_time_is_offered_once_and_next_week_is_never_today() {
        let labels = |now: &str| -> Vec<&'static str> {
            offered(now).into_iter().map(|(label, _)| label).collect()
        };
        assert_eq!(
            labels("2026-04-12T17:00[America/New_York]"),
            ["In 1 hour", "In 3 hours", "Tomorrow", "Until you wake it"],
            "on a Sunday, tomorrow is next week's Monday"
        );
        let now: ZonedDateTime = "2026-04-13T08:30[America/New_York]".parse().unwrap();
        let choices = snooze_choices(&now);
        let next_week = choices.iter().find(|choice| choice.label == "Next week");
        let monday_after: ZonedDateTime = "2026-04-20T09:00[America/New_York]".parse().unwrap();
        assert_eq!(
            next_week.unwrap().snooze,
            Snooze::Until(monday_after.timestamp().as_millisecond() as u64)
        );
    }

    #[test]
    fn tomorrow_is_nine_in_the_morning_across_a_clock_change() {
        let now: ZonedDateTime = "2026-03-07T20:00[America/New_York]".parse().unwrap();
        let choices = snooze_choices(&now);
        let tomorrow = choices.iter().find(|choice| choice.label == "Tomorrow");
        let nine: ZonedDateTime = "2026-03-08T09:00[America/New_York]".parse().unwrap();
        assert_eq!(
            tomorrow.unwrap().snooze,
            Snooze::Until(nine.timestamp().as_millisecond() as u64)
        );
    }

    #[test]
    fn the_time_left_is_rounded_up_to_one_unit() {
        const MINUTE: u64 = MINUTE_MILLIS;
        let left = |millis: u64| Snooze::Until(1_000 + millis).wake_label(1_000).unwrap();
        assert_eq!(left(1), "in 1m");
        assert_eq!(left(59 * MINUTE), "in 59m");
        assert_eq!(left(60 * MINUTE), "in 1h");
        assert_eq!(left(121 * MINUTE), "in 3h");
        assert_eq!(left(24 * 60 * MINUTE), "in 1d");
        assert_eq!(left(25 * 60 * MINUTE), "in 2d");
        assert_eq!(Snooze::UntilWoken.wake_label(1_000), None);
    }
}
