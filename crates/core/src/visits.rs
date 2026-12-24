use crate::thread::ThreadId;

const MOST_VISITS: usize = 50;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Visit {
    Blank,
    Draft(ThreadId),
    Chat(ThreadId),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Back,
    Forward,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Visits {
    oldest_first: Vec<Visit>,
    at: usize,
}

impl Default for Visits {
    fn default() -> Self {
        Self {
            oldest_first: vec![Visit::Blank],
            at: 0,
        }
    }
}

impl Visits {
    pub fn current(&self) -> &Visit {
        &self.oldest_first[self.at]
    }

    pub fn add(&mut self, visit: Visit) {
        if *self.current() == visit {
            return;
        }
        self.oldest_first.truncate(self.at + 1);
        self.oldest_first.push(visit);
        if self.oldest_first.len() > MOST_VISITS {
            self.oldest_first.remove(0);
        }
        self.at = self.oldest_first.len() - 1;
    }

    pub fn replace(&mut self, visit: Visit) {
        self.oldest_first[self.at] = visit;
    }

    pub fn can_go(&self, direction: Direction, is_there: impl Fn(&Visit) -> bool) -> bool {
        self.next(direction, is_there).is_some()
    }

    pub fn go(&mut self, direction: Direction, is_there: impl Fn(&Visit) -> bool) -> Option<Visit> {
        self.at = self.next(direction, is_there)?;
        Some(self.current().clone())
    }

    fn next(&self, direction: Direction, is_there: impl Fn(&Visit) -> bool) -> Option<usize> {
        let leads_elsewhere = |at: &usize| {
            let visit = &self.oldest_first[*at];
            visit != self.current() && is_there(visit)
        };
        match direction {
            Direction::Back => (0..self.at).rev().find(leads_elsewhere),
            Direction::Forward => (self.at + 1..self.oldest_first.len()).find(leads_elsewhere),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Direction::{Back, Forward};

    fn chat(number: usize) -> Visit {
        let id = format!("00000000-0000-7000-8000-{number:012}");
        Visit::Chat(ThreadId::parse(&id).unwrap())
    }

    fn visited(chats: impl IntoIterator<Item = usize>) -> Visits {
        let mut visits = Visits::default();
        for number in chats {
            visits.add(chat(number));
        }
        visits
    }

    #[test]
    fn back_and_forward_walk_the_same_way() {
        let mut visits = visited([1, 2, 1]);
        assert!(!visits.can_go(Forward, |_| true));
        assert_eq!(visits.go(Back, |_| true), Some(chat(2)));
        assert_eq!(visits.go(Back, |_| true), Some(chat(1)));
        assert_eq!(visits.go(Back, |_| true), Some(Visit::Blank));
        assert_eq!(visits.go(Back, |_| true), None);
        assert_eq!(*visits.current(), Visit::Blank);
        assert_eq!(visits.go(Forward, |_| true), Some(chat(1)));
        assert_eq!(visits.go(Forward, |_| true), Some(chat(2)));
        assert_eq!(visits.go(Forward, |_| true), Some(chat(1)));
        assert_eq!(visits.go(Forward, |_| true), None);
    }

    #[test]
    fn going_somewhere_new_drops_what_was_ahead_and_staying_does_not() {
        let mut visits = visited([1, 2]);
        visits.go(Back, |_| true);
        visits.add(chat(1));
        assert!(visits.can_go(Forward, |_| true));
        visits.add(chat(3));
        assert!(!visits.can_go(Forward, |_| true));
        assert_eq!(visits.go(Back, |_| true), Some(chat(1)));
    }

    #[test]
    fn what_is_gone_is_passed_over_and_no_step_stays_where_it_is() {
        let mut visits = visited([1, 2, 1]);
        let without_the_second = |visit: &Visit| *visit != chat(2);
        assert_eq!(visits.go(Back, without_the_second), Some(Visit::Blank));
        assert_eq!(visits.go(Forward, without_the_second), Some(chat(1)));
        assert!(!visits.can_go(Forward, without_the_second));
        assert!(!visits.can_go(Back, |visit| *visit == chat(1)));
    }

    #[test]
    fn a_page_that_became_a_chat_is_not_a_stop_of_its_own() {
        let mut visits = visited([1]);
        visits.add(Visit::Blank);
        visits.replace(chat(2));
        visits.add(chat(2));
        assert_eq!(visits.go(Back, |_| true), Some(chat(1)));
        assert_eq!(visits.go(Forward, |_| true), Some(chat(2)));
    }

    #[test]
    fn only_the_latest_visits_are_kept() {
        let mut visits = visited(0..MOST_VISITS + 5);
        let mut steps = 0;
        while visits.go(Back, |_| true).is_some() {
            steps += 1;
        }
        assert_eq!(steps, MOST_VISITS - 1);
        assert_eq!(*visits.current(), chat(5));
    }
}
