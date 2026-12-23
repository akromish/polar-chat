use jiff::{Timestamp, ZonedDateTime};

const HOURS_READ_ACROSS_MIDNIGHT: i64 = 12;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Moment {
    pub relative: String,
    pub exact: String,
}

impl Moment {
    pub fn of(millis: u64, now: &ZonedDateTime) -> Option<Self> {
        let time = Timestamp::from_millisecond(millis.try_into().ok()?)
            .ok()?
            .to_zoned_datetime(now.time_zone().clone());
        Some(Self {
            relative: relative(&time, now)?,
            exact: time.strftime("%b %-d, %Y, %-I:%M %p").to_string(),
        })
    }
}

fn relative(time: &ZonedDateTime, now: &ZonedDateTime) -> Option<String> {
    let minutes = (now.timestamp().as_second() - time.timestamp().as_second()) / 60;
    let days = i64::from(time.date().until(now.date()).ok()?.get_days());
    Some(match (minutes, minutes / 60, days) {
        (..1, _, _) => "Just now".to_owned(),
        (1..60, _, _) => ago(minutes, "minute"),
        (_, hours, _) if hours < HOURS_READ_ACROSS_MIDNIGHT => ago(hours, "hour"),
        (_, hours, ..1) => ago(hours, "hour"),
        (_, _, 1) => "Yesterday".to_owned(),
        (_, _, 2..7) => ago(days, "day"),
        (_, _, 7..30) => ago(days / 7, "week"),
        (_, _, 30..365) => ago(days / 30, "month"),
        _ => ago(days / 365, "year"),
    })
}

fn ago(count: i64, unit: &str) -> String {
    match count {
        1 => format!("1 {unit} ago"),
        _ => format!("{count} {unit}s ago"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn moment(time: &str, now: &str) -> Moment {
        let at =
            |time: &str| -> ZonedDateTime { format!("{time}[America/New_York]").parse().unwrap() };
        let millis = at(time).timestamp().as_millisecond() as u64;
        Moment::of(millis, &at(now)).unwrap()
    }

    #[test]
    fn a_time_is_told_in_the_largest_unit_that_fits() {
        const NOW: &str = "2026-12-22T19:58:00";
        for (time, expected) in [
            ("2026-12-22T20:30:00", "Just now"),
            ("2026-12-22T19:57:01", "Just now"),
            ("2026-12-22T19:57:00", "1 minute ago"),
            ("2026-12-22T18:59:00", "59 minutes ago"),
            ("2026-12-22T18:58:00", "1 hour ago"),
            ("2026-12-22T00:10:00", "19 hours ago"),
            ("2026-12-21T19:10:00", "Yesterday"),
            ("2026-12-21T00:00:00", "Yesterday"),
            ("2026-12-20T23:59:00", "2 days ago"),
            ("2026-12-16T12:00:00", "6 days ago"),
            ("2026-12-15T12:00:00", "1 week ago"),
            ("2026-11-23T12:00:00", "4 weeks ago"),
            ("2026-11-22T12:00:00", "1 month ago"),
            ("2025-12-23T12:00:00", "12 months ago"),
            ("2025-12-22T12:00:00", "1 year ago"),
            ("2024-12-01T12:00:00", "2 years ago"),
        ] {
            assert_eq!(moment(time, NOW).relative, expected, "{time}");
        }
    }

    #[test]
    fn midnight_alone_does_not_make_a_time_yesterday() {
        const NOW: &str = "2026-12-22T01:00:00";
        for (time, expected) in [
            ("2026-12-21T23:50:00", "1 hour ago"),
            ("2026-12-21T13:30:00", "11 hours ago"),
            ("2026-12-21T13:00:00", "Yesterday"),
        ] {
            assert_eq!(moment(time, NOW).relative, expected, "{time}");
        }
    }

    #[test]
    fn the_exact_time_is_in_the_readers_time_zone() {
        assert_eq!(
            moment("2026-12-21T19:10:00", "2026-12-22T19:58:00").exact,
            "Dec 21, 2026, 7:10 PM"
        );
    }
}
