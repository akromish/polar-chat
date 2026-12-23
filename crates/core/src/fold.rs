use std::ops::Range;

use crate::event::{Item, ItemKind, ToolKind, ToolStatus};
use crate::transcript::Transcript;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    Shown,
    Work(usize),
    Hidden,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Turn {
    pub work: Range<usize>,
    pub heading: String,
    pub summary: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Group {
    pub steps: Range<usize>,
    pub live: bool,
    pub summary: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Answer {
    pub index: usize,
    pub ended_at: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Headline {
    pub description: Option<String>,
    pub action: String,
    pub subject: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Now {
    Step,
    Writing,
    Between,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Layout {
    places: Vec<Place>,
    turns: Vec<Turn>,
    groups: Vec<Group>,
    answers: Vec<Answer>,
}

impl Layout {
    pub fn of(items: &[Item], turn_active: bool, tool_kind: impl Fn(&str) -> ToolKind) -> Self {
        let mut layout = Layout {
            places: items
                .iter()
                .map(|item| match item.kind {
                    ItemKind::TurnTime { .. } => Place::Hidden,
                    _ => Place::Shown,
                })
                .collect(),
            turns: Vec::new(),
            groups: Vec::new(),
            answers: Vec::new(),
        };

        let running_from = turn_active.then(|| {
            items
                .iter()
                .rposition(|item| {
                    matches!(
                        item.kind,
                        ItemKind::UserMessage { steered: false, .. } | ItemKind::TurnTime { .. }
                    )
                })
                .map_or(0, |index| index + 1)
        });
        let mut start = 0;
        for (index, item) in items.iter().enumerate() {
            let end = match item.kind {
                ItemKind::UserMessage { .. } | ItemKind::HarnessSwitched { .. } => index,
                ItemKind::TurnTime { .. } => index + 1,
                _ => continue,
            };
            if running_from.is_none_or(|from| index < from) {
                layout.fold(items, start..end, &tool_kind);
            }
            start = index + 1;
        }
        if !turn_active {
            layout.fold(items, start..items.len(), &tool_kind);
        }
        layout.group(items, running_from, &tool_kind);
        layout
    }

    fn group(
        &mut self,
        items: &[Item],
        active_from: Option<usize>,
        tool_kind: &impl Fn(&str) -> ToolKind,
    ) {
        let mut start = 0;
        while start < items.len() {
            let length = items[start..]
                .iter()
                .take_while(|item| is_step(&item.kind))
                .count();
            let steps = start..start + length;
            start = steps.end + 1;

            let inside = &items[steps.clone()];
            let live = active_from.is_some_and(|from| steps.start >= from)
                && (steps.end == items.len() || inside.iter().any(is_running));
            let is_whole_fold = self.turns.iter().any(|turn| turn.work == steps);
            if steps.is_empty() || is_whole_fold || !(live || length > 1) {
                continue;
            }
            self.groups.push(Group {
                live,
                summary: match summary(inside, tool_kind) {
                    counts if counts.is_empty() => "Thought".to_owned(),
                    counts => capitalized(&counts),
                },
                steps,
            });
        }
    }

    fn fold(&mut self, items: &[Item], turn: Range<usize>, tool_kind: &impl Fn(&str) -> ToolKind) {
        let inside = &items[turn.clone()];
        let answer = inside
            .iter()
            .rposition(|item| matches!(item.kind, ItemKind::AssistantMessage { .. }));
        if let Some(answer) = answer {
            self.answers.push(Answer {
                index: turn.start + answer,
                ended_at: ended_at(items, &turn),
            });
        }
        let stop = inside.iter().position(|item| {
            matches!(
                item.kind,
                ItemKind::Error { .. } | ItemKind::TurnTime { .. }
            )
        });
        let end = answer
            .unwrap_or(inside.len())
            .min(stop.unwrap_or(inside.len()));
        if end == 0 {
            return;
        }
        let work = turn.start..turn.start + end;
        let millis = inside.iter().find_map(|item| match item.kind {
            ItemKind::TurnTime { millis } => Some(millis),
            _ => None,
        });
        for place in &mut self.places[work.clone()] {
            *place = Place::Work(self.turns.len());
        }
        self.turns.push(Turn {
            heading: match millis {
                Some(millis) => format!("Worked for {}", duration_label(millis)),
                None => "Worked".to_owned(),
            },
            summary: summary(&items[work.clone()], tool_kind),
            work,
        });
    }

    pub fn now(&self, transcript: &Transcript) -> Option<Now> {
        if !transcript.is_turn_active() || !transcript.requests().is_empty() {
            return None;
        }
        let items = transcript.items();
        if self
            .groups
            .last()
            .is_some_and(|group| group.is_at_end(items))
        {
            return Some(Now::Step);
        }
        let is_writing = items.last().is_some_and(|item| {
            matches!(item.kind, ItemKind::AssistantMessage { .. }) && transcript.is_open(&item.id)
        });
        Some(match is_writing {
            true => Now::Writing,
            false => Now::Between,
        })
    }

    pub fn place(&self, index: usize) -> Place {
        self.places.get(index).copied().unwrap_or(Place::Hidden)
    }

    pub fn turn(&self, turn: usize) -> Option<&Turn> {
        self.turns.get(turn)
    }

    pub fn group_at(&self, index: usize) -> Option<&Group> {
        self.groups
            .iter()
            .find(|group| group.steps.contains(&index))
    }

    pub fn answer_at(&self, index: usize) -> Option<Answer> {
        let found = self
            .answers
            .binary_search_by_key(&index, |answer| answer.index);
        Some(self.answers[found.ok()?])
    }

    pub fn arranges_like(&self, other: &Layout, index: usize) -> bool {
        let shape = |layout: &Layout| {
            layout
                .group_at(index)
                .map(|group| (group.steps.start, group.live))
        };
        self.place(index) == other.place(index)
            && shape(self) == shape(other)
            && self.answer_at(index) == other.answer_at(index)
    }
}

impl Group {
    pub fn is_at_end(&self, items: &[Item]) -> bool {
        self.live && self.steps.end == items.len()
    }

    pub fn current<'a>(
        &self,
        items: &'a [Item],
        is_waiting: impl Fn(&Item) -> bool,
    ) -> Option<&'a Item> {
        let steps = items.get(self.steps.clone())?;
        steps
            .iter()
            .rfind(|item| is_waiting(item))
            .or_else(|| steps.iter().rfind(|item| is_running(item)))
            .or(steps.last())
    }

    pub fn thought<'a>(&self, items: &'a [Item]) -> Option<&'a str> {
        items
            .get(self.steps.clone())?
            .iter()
            .rev()
            .find_map(|item| match &item.kind {
                ItemKind::Reasoning { text } => text.lines().find(|line| !line.trim().is_empty()),
                _ => None,
            })
    }
}

impl Headline {
    pub fn of(step: &Item, is_waiting: bool, tool_kind: impl Fn(&str) -> ToolKind) -> Self {
        let ItemKind::ToolCall {
            name,
            input,
            status,
            ..
        } = &step.kind
        else {
            return Headline {
                description: None,
                action: "Thinking".to_owned(),
                subject: String::new(),
            };
        };
        let (running, done) = match tool_kind(name) {
            ToolKind::Command => ("Running", "Ran"),
            ToolKind::Read => ("Reading", "Read"),
            ToolKind::Edit => ("Editing", "Edited"),
            ToolKind::Search => ("Searching", "Searched"),
            ToolKind::Web => ("Using the web", "Used the web"),
            ToolKind::Other => (name.as_str(), name.as_str()),
        };
        let action = match status {
            _ if is_waiting => name,
            ToolStatus::Running => running,
            ToolStatus::Succeeded | ToolStatus::Failed => done,
            ToolStatus::Denied | ToolStatus::Cancelled => name,
        };
        Headline {
            description: step.kind.description().map(str::to_owned),
            action: action.to_owned(),
            subject: input.lines().next().unwrap_or_default().to_owned(),
        }
    }
}

fn ended_at(items: &[Item], turn: &Range<usize>) -> Option<u64> {
    let time = items[turn.clone()]
        .iter()
        .find(|item| matches!(item.kind, ItemKind::TurnTime { .. }));
    let steered = items
        .get(turn.end)
        .filter(|item| matches!(item.kind, ItemKind::UserMessage { steered: true, .. }));
    time.or(steered)?.made_at()
}

fn is_step(kind: &ItemKind) -> bool {
    matches!(kind, ItemKind::Reasoning { .. } | ItemKind::ToolCall { .. })
}

fn is_running(item: &Item) -> bool {
    matches!(
        item.kind,
        ItemKind::ToolCall {
            status: ToolStatus::Running,
            ..
        }
    )
}

fn capitalized(text: &str) -> String {
    let mut letters = text.chars();
    match letters.next() {
        Some(first) => first.to_uppercase().chain(letters).collect(),
        None => String::new(),
    }
}

pub fn duration_label(millis: u64) -> String {
    let seconds = millis.div_ceil(1000).max(1);
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if hours > 0 {
        format!("{hours}h {minutes}m")
    } else if minutes > 0 {
        format!("{minutes}m {seconds}s")
    } else {
        format!("{seconds}s")
    }
}

fn summary(work: &[Item], tool_kind: &impl Fn(&str) -> ToolKind) -> String {
    let mut counts: Vec<(ToolKind, Vec<&str>)> = Vec::new();
    let mut failed = 0;
    for item in work {
        let ItemKind::ToolCall {
            name,
            input,
            status,
            ..
        } = &item.kind
        else {
            continue;
        };
        if matches!(status, ToolStatus::Failed | ToolStatus::Denied) {
            failed += 1;
        }
        let kind = tool_kind(name);
        let position = counts.iter().position(|(counted, _)| *counted == kind);
        let inputs = match position {
            Some(position) => &mut counts[position].1,
            None => {
                counts.push((kind, Vec::new()));
                &mut counts.last_mut().expect("just pushed").1
            }
        };
        let counts_files = matches!(kind, ToolKind::Read | ToolKind::Edit);
        if !(counts_files && inputs.contains(&input.as_str())) {
            inputs.push(input);
        }
    }

    let mut parts: Vec<String> = counts
        .iter()
        .map(|(kind, inputs)| phrase(*kind, inputs.len()))
        .collect();
    if failed > 0 {
        parts.push(format!("{failed} failed"));
    }
    parts.join(", ")
}

fn phrase(kind: ToolKind, count: usize) -> String {
    let (verb, one, many) = match kind {
        ToolKind::Command => ("ran", "command", "commands"),
        ToolKind::Read => ("read", "file", "files"),
        ToolKind::Edit => ("edited", "file", "files"),
        ToolKind::Search => ("searched", "time", "times"),
        ToolKind::Web => ("used the web", "time", "times"),
        ToolKind::Other => ("used", "tool", "tools"),
    };
    match count {
        1 => format!("{verb} 1 {one}"),
        _ => format!("{verb} {count} {many}"),
    }
}

#[cfg(test)]
mod tests {
    use super::Place::{Hidden, Shown, Work};
    use super::*;
    use crate::harness::HarnessId;

    fn item(id: usize, kind: ItemKind) -> Item {
        Item {
            id: format!("i{id}"),
            kind,
        }
    }

    fn user() -> ItemKind {
        ItemKind::UserMessage {
            text: "hi".into(),
            attachments: Vec::new(),
            sent_from: None,
            steered: false,
            origin: None,
        }
    }

    fn steer() -> ItemKind {
        ItemKind::UserMessage {
            text: "and this".into(),
            attachments: Vec::new(),
            sent_from: None,
            steered: true,
            origin: None,
        }
    }

    fn says() -> ItemKind {
        ItemKind::AssistantMessage {
            text: "text".into(),
        }
    }

    fn thinks() -> ItemKind {
        ItemKind::Reasoning { text: "hmm".into() }
    }

    fn error() -> ItemKind {
        ItemKind::Error {
            message: "stopped".into(),
        }
    }

    fn time(millis: u64) -> ItemKind {
        ItemKind::TurnTime { millis }
    }

    fn tool(name: &str, input: &str, status: ToolStatus) -> ItemKind {
        ItemKind::ToolCall {
            name: name.into(),
            input: input.into(),
            description: None,
            output: None,
            status,
            changes: Vec::new(),
            images: Vec::new(),
        }
    }

    fn ran(name: &str, input: &str) -> ItemKind {
        tool(name, input, ToolStatus::Succeeded)
    }

    fn kind_of(name: &str) -> ToolKind {
        match name {
            "Bash" => ToolKind::Command,
            "Read" => ToolKind::Read,
            "Edit" => ToolKind::Edit,
            "Grep" => ToolKind::Search,
            "Fetch" => ToolKind::Web,
            _ => ToolKind::Other,
        }
    }

    fn layout(kinds: Vec<ItemKind>, turn_active: bool) -> Layout {
        let items: Vec<Item> = kinds
            .into_iter()
            .enumerate()
            .map(|(id, kind)| item(id, kind))
            .collect();
        Layout::of(&items, turn_active, kind_of)
    }

    fn places(layout: &Layout, count: usize) -> Vec<Place> {
        (0..count).map(|index| layout.place(index)).collect()
    }

    #[test]
    fn everything_before_the_last_reply_is_the_turns_work() {
        let layout = layout(
            vec![
                user(),
                thinks(),
                says(),
                ran("Bash", "ls"),
                says(),
                time(36_000),
            ],
            false,
        );
        assert_eq!(
            places(&layout, 6),
            [Shown, Work(0), Work(0), Work(0), Shown, Hidden]
        );
        let turn = layout.turn(0).unwrap();
        assert_eq!(turn.work, 1..4);
        assert_eq!(turn.heading, "Worked for 36s");
        assert_eq!(turn.summary, "ran 1 command");
    }

    #[test]
    fn each_finished_turn_has_one_answer_and_the_running_one_has_none() {
        let mut items: Vec<Item> = [
            user(),
            says(),
            ran("Bash", "ls"),
            says(),
            time(36_000),
            user(),
            says(),
        ]
        .into_iter()
        .enumerate()
        .map(|(id, kind)| item(id, kind))
        .collect();
        items[4].id = "019b4312-5e80-7000-8000-000000000000".into();

        let answers = |turn_active: bool| {
            let layout = Layout::of(&items, turn_active, kind_of);
            (0..items.len())
                .filter_map(|index| layout.answer_at(index))
                .collect::<Vec<_>>()
        };
        let first = Answer {
            index: 3,
            ended_at: Some(0x019b_4312_5e80),
        };
        let cut_off = Answer {
            index: 6,
            ended_at: None,
        };
        assert_eq!(answers(true), [first]);
        assert_eq!(answers(false), [first, cut_off]);
    }

    #[test]
    fn a_reply_with_no_work_has_no_fold() {
        let layout = layout(vec![user(), says(), time(900)], false);
        assert_eq!(places(&layout, 3), [Shown, Shown, Hidden]);
        assert!(layout.turn(0).is_none());
    }

    #[test]
    fn a_switch_of_harness_stands_between_the_turns_and_is_never_folded() {
        let switched = ItemKind::HarnessSwitched {
            from: HarnessId::new("a"),
            to: HarnessId::new("b"),
        };
        let kinds = [
            vec![user(), ran("Bash", "ls"), says(), time(900), switched],
            vec![user(), ran("Bash", "ls"), says()],
        ];
        let after = [Shown, Work(0), Shown, Hidden, Shown, Shown];
        let ended = places(&layout(kinds.concat(), false), 8);
        assert_eq!(ended[..6], after);
        assert_eq!(ended[6..], [Work(1), Shown]);
        let running = places(&layout(kinds.concat(), true), 8);
        assert_eq!(running[..6], after);
        assert_eq!(running[6..], [Shown, Shown]);
    }

    #[test]
    fn the_running_turn_is_not_folded_but_earlier_ones_are() {
        let layout = layout(
            vec![
                user(),
                ran("Read", "a"),
                says(),
                user(),
                thinks(),
                ran("Bash", "ls"),
                says(),
            ],
            true,
        );
        assert_eq!(
            places(&layout, 7),
            [Shown, Work(0), Shown, Shown, Shown, Shown, Shown]
        );
    }

    #[test]
    fn a_turn_the_harness_starts_itself_leaves_the_reply_before_it_alone() {
        let first = vec![user(), ran("Bash", "make"), says(), time(91_000)];
        let running = layout([first.clone(), vec![ran("Read", "log")]].concat(), true);
        assert_eq!(
            places(&running, 5),
            [Shown, Work(0), Shown, Hidden, Shown],
            "the first turn stays folded while the second runs"
        );

        let second = vec![ran("Read", "log"), says(), time(4_000)];
        let ended = layout([first, second].concat(), false);
        assert_eq!(
            places(&ended, 7),
            [Shown, Work(0), Shown, Hidden, Work(1), Shown, Hidden]
        );
        assert_eq!(ended.turn(0).unwrap().heading, "Worked for 1m 31s");
        assert_eq!(ended.turn(1).unwrap().heading, "Worked for 4s");
    }

    #[test]
    fn a_message_steered_into_the_running_turn_does_not_fold_it() {
        let kinds = vec![
            user(),
            ran("Read", "a"),
            tool("Bash", "sleep", ToolStatus::Running),
            says(),
            steer(),
            ran("Bash", "ls"),
            ran("Bash", "pwd"),
        ];
        let running = layout(kinds.clone(), true);
        assert_eq!(places(&running, 7), [Shown; 7]);
        assert_eq!(
            groups(&running),
            [
                (1..3, true, "Read 1 file, ran 1 command"),
                (5..7, true, "Ran 2 commands")
            ]
        );

        let ended = layout([kinds, vec![says(), time(36_000)]].concat(), false);
        assert_eq!(
            places(&ended, 9),
            [
                Shown,
                Work(0),
                Work(0),
                Shown,
                Shown,
                Work(1),
                Work(1),
                Shown,
                Hidden
            ]
        );
        assert_eq!(ended.turn(1).unwrap().heading, "Worked for 36s");
    }

    #[test]
    fn the_same_turn_folds_once_it_ends() {
        let layout = layout(vec![user(), thinks(), ran("Bash", "ls"), says()], false);
        assert_eq!(places(&layout, 4), [Shown, Work(0), Work(0), Shown]);
        assert_eq!(layout.turn(0).unwrap().heading, "Worked");
    }

    #[test]
    fn an_error_is_never_folded_and_nothing_after_it_is() {
        let layout = layout(
            vec![user(), ran("Bash", "ls"), says(), error(), time(2_000)],
            false,
        );
        assert_eq!(places(&layout, 5), [Shown, Work(0), Shown, Shown, Hidden]);

        let no_reply = super::tests::layout(
            vec![user(), thinks(), ran("Bash", "ls"), error(), time(2_000)],
            false,
        );
        assert_eq!(
            places(&no_reply, 5),
            [Shown, Work(0), Work(0), Shown, Hidden]
        );
    }

    #[test]
    fn work_after_the_last_reply_stays_in_view() {
        let layout = layout(
            vec![user(), ran("Read", "a"), says(), ran("Bash", "ls")],
            false,
        );
        assert_eq!(places(&layout, 4), [Shown, Work(0), Shown, Shown]);
    }

    #[test]
    fn each_turn_gets_its_own_fold() {
        let layout = layout(
            vec![
                user(),
                ran("Read", "a"),
                says(),
                time(1_000),
                user(),
                ran("Bash", "ls"),
                says(),
                time(61_000),
            ],
            false,
        );
        assert_eq!(
            places(&layout, 8),
            [Shown, Work(0), Shown, Hidden, Shown, Work(1), Shown, Hidden]
        );
        assert_eq!(layout.turn(1).unwrap().heading, "Worked for 1m 1s");
    }

    #[test]
    fn the_summary_counts_by_kind_in_order_of_first_use() {
        let layout = layout(
            vec![
                user(),
                ran("Read", "a.rs"),
                ran("Bash", "ls"),
                ran("Read", "a.rs"),
                ran("Read", "b.rs"),
                ran("Bash", "ls"),
                ran("Edit", "a.rs"),
                ran("Grep", "x"),
                ran("Fetch", "url"),
                ran("Mystery", ""),
                tool("Bash", "false", ToolStatus::Failed),
                tool("Edit", ".env", ToolStatus::Denied),
                says(),
            ],
            false,
        );
        assert_eq!(
            layout.turn(0).unwrap().summary,
            "read 2 files, ran 3 commands, edited 2 files, searched 1 time, \
             used the web 1 time, used 1 tool, 2 failed"
        );
    }

    #[test]
    fn work_with_no_tools_has_an_empty_summary() {
        let layout = layout(vec![user(), thinks(), says()], false);
        assert_eq!(layout.turn(0).unwrap().summary, "");
    }

    fn groups(layout: &Layout) -> Vec<(Range<usize>, bool, &str)> {
        layout
            .groups
            .iter()
            .map(|group| (group.steps.clone(), group.live, group.summary.as_str()))
            .collect()
    }

    #[test]
    fn steps_between_replies_group_while_the_turn_runs() {
        let layout = layout(
            vec![
                user(),
                says(),
                thinks(),
                ran("Bash", "ls"),
                ran("Bash", "pwd"),
                says(),
                ran("Read", "a"),
            ],
            true,
        );
        assert_eq!(
            groups(&layout),
            [(2..5, false, "Ran 2 commands"), (6..7, true, "Read 1 file")]
        );
        assert!(layout.group_at(1).is_none());
        assert_eq!(layout.group_at(4).unwrap().steps, 2..5);
    }

    #[test]
    fn a_lone_settled_step_stands_for_itself() {
        let layout = layout(vec![user(), ran("Bash", "ls"), says()], true);
        assert_eq!(groups(&layout), []);
    }

    #[test]
    fn a_group_with_a_running_tool_stays_live_under_a_reply() {
        let layout = layout(
            vec![user(), tool("Bash", "sleep", ToolStatus::Running), says()],
            true,
        );
        assert_eq!(groups(&layout), [(1..2, true, "Ran 1 command")]);
    }

    #[test]
    fn an_ended_turn_has_no_live_group() {
        let layout = layout(
            vec![
                user(),
                says(),
                tool("Bash", "a", ToolStatus::Running),
                ran("Bash", "b"),
            ],
            false,
        );
        assert_eq!(groups(&layout), [(2..4, false, "Ran 2 commands")]);
    }

    #[test]
    fn a_folded_turn_only_groups_work_that_replies_divide() {
        let undivided = layout(
            vec![user(), thinks(), ran("Bash", "ls"), says(), time(1)],
            false,
        );
        assert_eq!(groups(&undivided), []);

        let divided = layout(
            vec![
                user(),
                ran("Bash", "a"),
                ran("Bash", "b"),
                says(),
                thinks(),
                thinks(),
                says(),
            ],
            false,
        );
        assert_eq!(
            groups(&divided),
            [(1..3, false, "Ran 2 commands"), (4..6, false, "Thought")]
        );
    }

    #[test]
    fn a_live_group_is_headed_by_the_step_that_matters_now() {
        let items: Vec<Item> = [
            user(),
            ItemKind::Reasoning {
                text: "\nLook first.\nThen act.".into(),
            },
            tool("Bash", "rm -rf target", ToolStatus::Running),
            tool("Read", "a.rs", ToolStatus::Running),
            ran("Bash", "ls\npwd"),
        ]
        .into_iter()
        .enumerate()
        .map(|(id, kind)| item(id, kind))
        .collect();
        let layout = Layout::of(&items, true, kind_of);
        let group = layout.group_at(1).unwrap();
        let headline = |waiting: Option<&str>, items: &[Item]| {
            let is_waiting = |item: &Item| Some(item.id.as_str()) == waiting;
            let step = group.current(items, is_waiting).unwrap();
            let headline = Headline::of(step, is_waiting(step), kind_of);
            format!("{} {}", headline.action, headline.subject)
        };
        assert_eq!(headline(None, &items), "Reading a.rs");
        assert_eq!(headline(Some("i2"), &items), "Bash rm -rf target");
        assert_eq!(group.thought(&items), Some("Look first."));

        let mut finished = items.clone();
        for step in &mut finished {
            if let ItemKind::ToolCall { status, .. } = &mut step.kind {
                *status = ToolStatus::Succeeded;
            }
        }
        assert_eq!(headline(None, &finished), "Ran ls");

        let mut described = items.clone();
        if let ItemKind::ToolCall { description, .. } = &mut described[3].kind {
            *description = Some("Read the first file".into());
        }
        let step = group.current(&described, |_| false).unwrap();
        assert_eq!(
            Headline::of(step, false, kind_of).description.as_deref(),
            Some("Read the first file")
        );

        let thinking = [item(0, user()), item(1, thinks())];
        let layout = Layout::of(&thinking, true, kind_of);
        let step = layout
            .group_at(1)
            .unwrap()
            .current(&thinking, |_| false)
            .unwrap();
        assert_eq!(Headline::of(step, false, kind_of).action, "Thinking");
    }

    #[test]
    fn only_a_gap_between_steps_and_text_is_between() {
        use crate::event::{HarnessEvent, Request, RequestKind};

        let mut transcript = Transcript::default();
        let now = |transcript: &Transcript| {
            Layout::of(transcript.items(), transcript.is_turn_active(), kind_of).now(transcript)
        };
        assert_eq!(now(&transcript), None);
        transcript.push_user_message("hi", Vec::new(), None, None);
        assert_eq!(now(&transcript), Some(Now::Between));

        let mut after = |event: HarnessEvent| {
            transcript.apply(event);
            now(&transcript)
        };
        let started = |id, kind| HarnessEvent::ItemStarted {
            item: item(id, kind),
        };
        let completed = |id, kind| HarnessEvent::ItemCompleted {
            item: item(id, kind),
        };
        assert_eq!(after(started(1, says())), Some(Now::Writing));
        assert_eq!(after(completed(1, says())), Some(Now::Between));
        assert_eq!(after(started(2, thinks())), Some(Now::Step));
        let running = tool("Bash", "ls", ToolStatus::Running);
        assert_eq!(after(started(3, running)), Some(Now::Step));
        let request = Request {
            id: "r".into(),
            item_id: Some("i3".into()),
            kind: RequestKind::Question {
                prompt: "Go on?".into(),
                choices: Vec::new(),
                several: false,
                typed: true,
            },
        };
        assert_eq!(after(HarnessEvent::RequestOpened { request }), None);
        let request_id = "r".into();
        assert_eq!(
            after(HarnessEvent::RequestResolved { request_id }),
            Some(Now::Step)
        );
        assert_eq!(after(completed(3, ran("Bash", "ls"))), Some(Now::Step));
        assert_eq!(after(started(4, says())), Some(Now::Writing));
        let outcome = crate::event::TurnOutcome::Completed;
        assert_eq!(after(HarnessEvent::TurnEnded { outcome }), None);
    }

    #[test]
    fn durations_read_in_the_two_largest_units() {
        assert_eq!(duration_label(0), "1s");
        assert_eq!(duration_label(400), "1s");
        assert_eq!(duration_label(36_000), "36s");
        assert_eq!(duration_label(68_000), "1m 8s");
        assert_eq!(duration_label(3_600_000), "1h 0m");
        assert_eq!(duration_label(3_725_000), "1h 2m");
    }

    #[test]
    fn a_place_past_the_end_is_hidden() {
        assert_eq!(Layout::default().place(3), Hidden);
    }
}
