use std::time::{SystemTime, UNIX_EPOCH};

const LATE_NIGHT: &[&str] = &[
    "Burning the midnight oil?",
    "Still up? Let’s make it count.",
    "The quiet hours. What’s on your mind?",
    "Night owl mode. What are we building?",
    "Northern lights are out. What’s next?",
];

const EARLY_MORNING: &[&str] = &[
    "Early start. What’s first?",
    "Coffee’s on. What are we tackling?",
    "Up with the sun. Where do we begin?",
    "Fresh snow, fresh start. Where to?",
];

const MORNING: &[&str] = &[
    "Good morning. What should we work on?",
    "Morning. What’s on the list today?",
    "Let’s get the day moving. Where to?",
    "Clear skies this morning. What’s first?",
];

const MIDDAY: &[&str] = &[
    "Midday check-in. What needs doing?",
    "Halfway through the day. What’s next?",
    "High noon. What are we working on?",
    "Lunch can wait. What are we building?",
];

const AFTERNOON: &[&str] = &[
    "Good afternoon. What should we work on?",
    "Afternoon push. What’s next?",
    "Plenty of day left. What’s the plan?",
    "Steady as a glacier. What’s on deck?",
];

const EVENING: &[&str] = &[
    "Good evening. What’s on your mind?",
    "Winding down, or just getting started?",
    "Evening session. What are we making?",
    "The light’s going amber. What’s next?",
];

const NIGHT: &[&str] = &[
    "Late shift. What should we work on?",
    "Night’s falling. One more thing?",
    "Quiet evening. What are we building?",
    "Stars are out. What’s next?",
];

pub fn quips_at(hour: i8) -> &'static [&'static str] {
    match hour {
        5..=8 => EARLY_MORNING,
        9..=11 => MORNING,
        12..=13 => MIDDAY,
        14..=16 => AFTERNOON,
        17..=20 => EVENING,
        21..=23 => NIGHT,
        _ => LATE_NIGHT,
    }
}

pub fn quip(hour: i8, turn: usize) -> &'static str {
    let quips = quips_at(hour);
    quips[turn % quips.len()]
}

pub fn local_hour() -> i8 {
    jiff::ZonedDateTime::now().hour()
}

pub fn first_turn() -> usize {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.subsec_nanos() as usize)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    const LONGEST: usize = 39;

    #[test]
    fn every_hour_of_the_day_has_several_quips() {
        for hour in 0..24 {
            assert!(quips_at(hour).len() >= 4, "hour {hour}");
        }
    }

    #[test]
    fn the_hours_fall_into_the_parts_of_the_day() {
        assert_eq!(quips_at(0), LATE_NIGHT);
        assert_eq!(quips_at(4), LATE_NIGHT);
        assert_eq!(quips_at(5), EARLY_MORNING);
        assert_eq!(quips_at(9), MORNING);
        assert_eq!(quips_at(12), MIDDAY);
        assert_eq!(quips_at(14), AFTERNOON);
        assert_eq!(quips_at(17), EVENING);
        assert_eq!(quips_at(21), NIGHT);
        assert_eq!(quips_at(23), NIGHT);
    }

    #[test]
    fn turns_go_round_every_quip_without_repeating_one_in_a_row() {
        let quips = quips_at(10);
        let seen: Vec<&str> = (0..quips.len()).map(|turn| quip(10, turn + 7)).collect();
        for quip in quips {
            assert!(seen.contains(quip), "{quip} never comes round");
        }
        assert!(seen.windows(2).all(|pair| pair[0] != pair[1]));
    }

    #[test]
    fn quips_fit_on_one_line_and_read_like_the_rest_of_the_app() {
        let all = [
            LATE_NIGHT,
            EARLY_MORNING,
            MORNING,
            MIDDAY,
            AFTERNOON,
            EVENING,
            NIGHT,
        ];
        for quip in all.iter().flat_map(|quips| quips.iter()) {
            assert!(quip.chars().count() <= LONGEST, "too long: {quip}");
            assert!(quip.ends_with(['?', '.']), "unfinished: {quip}");
            assert!(!quip.contains('!'), "too loud: {quip}");
        }
    }
}
