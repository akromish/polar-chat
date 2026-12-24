use std::collections::BTreeMap;
use std::sync::Arc;

use anyhow::{Context as _, Result, bail};
use polar_core::chats::{Listed, Page, Reading, find_chat, list};
use polar_core::delegation::{
    self, Choice, Ended, MOST_WORKING_SUBAGENTS, Offered, Report, Wish, mode_in_effect,
    reports_message,
};
use polar_core::{
    Activity, ChatRef, ChatState, DEFAULT_TITLE, Harness, HarnessId, HarnessRegistry, Message,
    MessageSearch, Model, Origin, Query, RequestKind, RunSettings, Snooze, Source, ThreadId,
    ThreadMeta, ThreadStore, TitleChoice, Transcript, now_millis, title,
};
use polar_mcp::{Call, ChatState as WantedState, ChatTool, StartChat, ToolOutput};

use crate::chat::Chat;

const HOUR_MILLIS: f64 = 3_600_000.;
const LONGEST_QUESTION: usize = 400;

pub type ModelLists = BTreeMap<HarnessId, Vec<Model>>;

pub type Work = Box<dyn FnOnce() -> Then + Send>;

pub type Then = Box<dyn FnOnce(&mut dyn Office) + Send>;

pub trait Office {
    fn chats(&self) -> &[ThreadMeta];

    fn store(&self) -> &ThreadStore;

    fn harnesses(&self) -> &HarnessRegistry;

    fn models(&self) -> &ModelLists;

    fn learn_models(&mut self, harness: HarnessId, models: Vec<Model>);

    fn title_choice(&self) -> (Option<&HarnessId>, &TitleChoice);

    fn state(&self, id: &ThreadId) -> Option<&ChatState>;

    fn open(&mut self, id: &ThreadId) -> Result<()>;

    fn add(&mut self, meta: ThreadMeta) -> Result<()>;

    fn withdraw(&mut self, id: &ThreadId);

    fn with_chat(&mut self, id: &ThreadId, run: &mut dyn FnMut(&mut Chat)) -> Option<String>;

    fn change_closed(&mut self, id: &ThreadId, change: &mut dyn FnMut(&mut ThreadMeta) -> bool);

    fn in_background(&mut self, work: Work);

    fn report(&mut self, problem: String);
}

fn output(answer: Result<String>) -> ToolOutput {
    match answer {
        Ok(text) => ToolOutput::text(text),
        Err(error) => ToolOutput::error(format!("{error:#}")),
    }
}

pub fn answer_chat_tool(office: &mut dyn Office, call: Call, caller: ThreadId, tool: ChatTool) {
    match tool {
        ChatTool::Options => when_models_are_known(
            office,
            Box::new(move |office| {
                let options = office
                    .choice_of(&caller)
                    .map(|caller| delegation::options(&caller, &office.offered()));
                call.answer(output(options));
            }),
        ),
        ChatTool::Start(start) => start_for_agent(office, call, caller, start),
        ChatTool::List { query, limit } => list_for_agent(office, call, caller, query, limit),
        ChatTool::Read {
            chat,
            before,
            message,
            steps,
        } => {
            let page = Page {
                before,
                message,
                steps,
            };
            read_for_agent(office, call, &chat, page);
        }
        ChatTool::Send {
            chat,
            message,
            report_back,
        } => call.answer(output(send_for_agent(
            office,
            &caller,
            &chat,
            message,
            report_back,
        ))),
        ChatTool::Stop { chat } => call.answer(output(stop_for_agent(office, &caller, &chat))),
        ChatTool::Update { chat, title, state } => {
            call.answer(output(update_for_agent(office, &chat, title, state)));
        }
    }
}

fn settings_of(meta: &ThreadMeta) -> RunSettings {
    RunSettings {
        model: meta.model.clone(),
        effort: meta.effort,
        toggles: meta.toggles.clone(),
    }
}

impl dyn Office + '_ {
    pub fn offered(&self) -> Vec<Offered> {
        self.harnesses()
            .iter()
            .map(|harness| Offered {
                id: harness.id(),
                name: harness.name().to_owned(),
                modes: harness.capabilities().permission_modes,
                models: self
                    .models()
                    .get(&harness.id())
                    .cloned()
                    .unwrap_or_default(),
            })
            .collect()
    }

    fn unlisted(&self) -> Vec<Arc<dyn Harness>> {
        self.harnesses()
            .iter()
            .filter(|harness| !self.models().contains_key(&harness.id()))
            .cloned()
            .collect()
    }

    fn meta_of(&self, id: &ThreadId) -> Result<&ThreadMeta> {
        let meta = self.chats().iter().find(|meta| meta.id == *id);
        meta.context("This chat has been deleted.")
    }

    fn choice_of(&self, id: &ThreadId) -> Result<Choice> {
        let meta = self.meta_of(id)?;
        let mode = match self.state(id) {
            Some(state) => state.meta().permission_mode,
            None => meta.permission_mode,
        };
        let harness = self.harnesses().get(&meta.harness);
        let modes = harness.map_or(&[][..], |harness| harness.capabilities().permission_modes);
        Ok(Choice {
            harness: meta.harness.clone(),
            settings: settings_of(meta),
            permission_mode: mode_in_effect(mode, modes),
        })
    }

    fn within_reach(&self, caller: &ThreadId, chat: &ThreadId) -> Result<()> {
        let ours = self.choice_of(caller)?.permission_mode;
        let theirs = self.choice_of(chat)?.permission_mode;
        if theirs.reach() > ours.reach() {
            bail!(
                "That chat is in the permission mode {}, which allows more than yours, {}. Only \
                 the user can do that.",
                theirs.word(),
                ours.word()
            );
        }
        Ok(())
    }

    pub fn is_busy(&self, id: &ThreadId) -> bool {
        self.state(id).is_some_and(ChatState::is_busy)
    }

    pub fn activity(&self, id: &ThreadId) -> Activity {
        self.state(id).map_or(Activity::Idle, ChatState::activity)
    }

    fn choose_for(&self, caller: &ThreadId, start: &StartChat) -> Result<Choice> {
        let wish = Wish {
            harness: start.harness.clone(),
            model: start.model.clone(),
            effort: start.effort.clone(),
            switches: start.switches.clone(),
            permission_mode: start.permission_mode.clone(),
        };
        delegation::choose(&wish, &self.choice_of(caller)?, &self.offered())
    }

    fn has_room_for_another(&self, caller: &ThreadId, independent: bool) -> Result<()> {
        let working = match independent {
            true => self
                .chats()
                .iter()
                .filter(|meta| self.is_busy(&meta.id))
                .count(),
            false => {
                let eldest = delegation::eldest(caller, self.chats());
                delegation::family_under(eldest, self.chats())
                    .iter()
                    .filter(|(meta, _)| self.is_busy(&meta.id))
                    .count()
            }
        };
        if working >= MOST_WORKING_SUBAGENTS {
            bail!(
                "{working} chats are working already, and there can be no more at once. Start \
                 this one when they have reported, or tell the user."
            );
        }
        Ok(())
    }

    fn listed<'a>(
        &'a self,
        meta: &'a ThreadMeta,
        offered: &[Offered],
        excerpt: Option<String>,
    ) -> Listed<'a> {
        let parent = meta.parent.as_ref();
        Listed {
            meta,
            activity: self.activity(&meta.id),
            runs_on: delegation::runs_on(&meta.harness, &settings_of(meta), offered),
            parent: parent
                .and_then(|parent| self.meta_of(parent).ok())
                .map(ChatRef::from),
            excerpt,
        }
    }

    fn questions_of(&self, id: &ThreadId) -> Vec<String> {
        let Some(state) = self.state(id) else {
            return Vec::new();
        };
        state
            .transcript()
            .requests()
            .iter()
            .map(|request| {
                let asked = match &request.kind {
                    RequestKind::Approval { title, detail, .. } => format!("{title}: {detail}"),
                    RequestKind::Question { prompt, .. } => prompt.clone(),
                };
                let asked: Vec<&str> = asked.split_whitespace().collect();
                asked.join(" ").chars().take(LONGEST_QUESTION).collect()
            })
            .collect()
    }

    fn other_chat(&self, caller: &ThreadId, chat: &str) -> Result<ChatRef> {
        let chat = ChatRef::from(find_chat(self.chats(), chat)?);
        if chat.id == *caller {
            bail!("That is this chat itself.");
        }
        Ok(chat)
    }

    pub fn change(&mut self, id: &ThreadId, change: Change) {
        if self.state(id).is_some() {
            self.with_chat(id, &mut |chat| change.while_open(chat));
        } else {
            self.change_closed(id, &mut |meta| change.while_closed(meta));
        }
    }

    pub fn reports_owed_by(&self, id: &ThreadId) -> Vec<ThreadId> {
        let mut found: Vec<ThreadId> = Vec::new();
        let mut from = vec![id.clone()];
        while let Some(id) = from.pop() {
            let owes = self.chats().iter().find(|meta| meta.id == id);
            for receiver in owes.into_iter().flat_map(|meta| &meta.reports_to) {
                if !found.contains(receiver) {
                    found.push(receiver.clone());
                    from.push(receiver.clone());
                }
            }
        }
        found
    }

    fn report_of(&self, meta: &ThreadMeta, offered: &[Offered]) -> Report {
        let runs_on = delegation::runs_on(&meta.harness, &settings_of(meta), offered);
        let Some(state) = self.state(&meta.id) else {
            let items = self.store().load_items(&meta.id).unwrap_or_default();
            let transcript = Transcript::from_items(items);
            let turn = transcript.last_turn();
            return Report::new(meta, runs_on, turn, Ended::of(turn));
        };
        let turn = state.transcript().last_turn();
        let mut report = Report::new(meta, runs_on, turn, state.ended());
        report.still_running = state
            .background()
            .running()
            .map(|run| run.task.label.clone())
            .collect();
        report
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Change {
    Completed(bool),
    Snoozed(Option<Snooze>),
    Seen,
    Unread,
    Renamed(String),
    ForgetReportTo(ThreadId),
    ReportedTo(ThreadId),
}

impl Change {
    pub fn while_open(&self, chat: &mut Chat) {
        match self {
            Self::Completed(completed) => chat.set_completed(*completed),
            Self::Snoozed(snoozed) => chat.set_snoozed(*snoozed),
            Self::Seen => chat.mark_seen(),
            Self::Unread => chat.mark_unread(),
            Self::Renamed(title) => chat.rename(title),
            Self::ForgetReportTo(receiver) => chat.forget_report_to(receiver),
            Self::ReportedTo(receiver) => chat.reported_to(receiver),
        }
    }

    pub fn while_closed(&self, meta: &mut ThreadMeta) -> bool {
        match self {
            Self::Completed(completed) => meta.set_completed(*completed),
            Self::Snoozed(snoozed) => meta.set_snoozed(*snoozed),
            Self::Seen => meta.mark_seen(now_millis()),
            Self::Unread => meta.mark_unread(now_millis()),
            Self::Renamed(title) => meta.rename(title),
            Self::ForgetReportTo(receiver) => meta.forget_report_to(receiver),
            Self::ReportedTo(receiver) => meta.reported_to(receiver),
        }
    }
}

fn when_models_are_known(office: &mut dyn Office, then: Then) {
    let unlisted = office.unlisted();
    office.in_background(Box::new(move || {
        let found: Vec<(HarnessId, Vec<Model>)> = std::thread::scope(|scope| {
            let listings: Vec<_> = unlisted
                .iter()
                .map(|harness| scope.spawn(|| Some((harness.id(), harness.models().ok()?))))
                .collect();
            listings
                .into_iter()
                .filter_map(|listing| listing.join().ok().flatten())
                .collect()
        });
        Box::new(move |office: &mut dyn Office| {
            for (id, models) in found {
                office.learn_models(id, models);
            }
            then(office);
        })
    }));
}

fn start_for_agent(office: &mut dyn Office, call: Call, caller: ThreadId, start: StartChat) {
    let unlisted = office.unlisted();
    let own_harness = office
        .meta_of(&caller)
        .ok()
        .map(|meta| meta.harness.clone());
    let must_know = !unlisted.is_empty()
        && (start.harness.is_some()
            || unlisted.iter().any(|other| Some(other.id()) == own_harness)
            || office.choose_for(&caller, &start).is_err());
    let then: Then = Box::new(move |office| {
        let folder = office.meta_of(&caller).map(|meta| meta.working_dir.clone());
        let folder = match folder {
            Ok(folder) => folder,
            Err(error) => return call.answer(output(Err(error))),
        };
        office.in_background(Box::new(move || {
            let source = start
                .worktree
                .then(|| Source::of(&folder))
                .transpose()
                .context("No worktree can be made from your folder");
            Box::new(move |office: &mut dyn Office| {
                let started =
                    source.and_then(|source| start_subagent(office, &caller, start, source));
                call.answer(output(started));
            })
        }));
    });
    match must_know {
        true => when_models_are_known(office, then),
        false => then(office),
    }
}

fn start_subagent(
    office: &mut dyn Office,
    caller: &ThreadId,
    start: StartChat,
    source: Option<Source>,
) -> Result<String> {
    let choice = office.choose_for(caller, &start)?;
    office.has_room_for_another(caller, start.independent)?;
    let parent = office.meta_of(caller)?;
    let mut meta = ThreadMeta::new(
        ThreadId::generate(),
        DEFAULT_TITLE,
        choice.harness.clone(),
        parent.working_dir.clone(),
    );
    if let Some(title) = &start.title {
        meta.rename(title);
    }
    meta.repo = parent.repo.clone();
    meta.wants_worktree = source.is_some();
    meta.permission_mode = choice.permission_mode;
    meta.model = choice.settings.model.clone();
    meta.effort = choice.settings.effort;
    meta.toggles = choice.settings.toggles.clone();
    if !start.independent {
        meta.parent = Some(caller.clone());
        meta.set_reports_to(caller);
    }
    let message = Message {
        text: start.task,
        origin: Some(Origin::Chat {
            chat: ChatRef::from(parent),
        }),
        ..Message::default()
    };

    let id = meta.id.clone();
    let task = message.text.clone();
    office.add(meta)?;
    if let Err(problem) = deliver(office, &id, message) {
        office.withdraw(&id);
        bail!("The chat could not be started. {problem}");
    }
    if start.title.is_none() {
        name_chat(office, &id, &task);
    }
    let chat = ChatRef::from(office.meta_of(&id)?);

    let place = match &source {
        None => "in the same folder as you".to_owned(),
        Some(source) if source.has_changes() => format!(
            "in a new worktree made from {}. Your folder has changes that are not committed: \
             they are not in it",
            source.starts_from()
        ),
        Some(source) => format!("in a new worktree made from {}", source.starts_from()),
    };
    let next = match start.independent {
        true => "It does not report back to you.",
        false => {
            "Its report comes to you by itself when all your subagents are done, so do not \
             wait for it: start the others, if there are any, and end your turn."
        }
    };
    Ok(format!(
        "Started {chat} on {}, in the permission mode {}, {place}. {next}",
        delegation::runs_on(&choice.harness, &choice.settings, &office.offered()),
        choice.permission_mode.word()
    ))
}

fn deliver(office: &mut dyn Office, id: &ThreadId, message: Message) -> Result<(), String> {
    let mut message = Some(message);
    let mut received = false;
    let problem = office.with_chat(id, &mut |chat| {
        received = message.take().is_some_and(|message| chat.receive(message));
    });
    match received {
        true => Ok(()),
        false => Err(problem.unwrap_or_default()),
    }
}

pub fn name_chat(office: &mut dyn Office, id: &ThreadId, first_message: &str) {
    let Ok(meta) = office.meta_of(id) else {
        return;
    };
    let (preferred, choice) = office.title_choice();
    let harness = title::harness_for(office.harnesses(), choice, preferred, &meta.harness);
    let Some(harness) = harness else {
        return;
    };
    let models = office.models().get(&harness.id());
    let models = models.map_or(&[][..], Vec::as_slice);
    let Some(model) = title::model_for(choice, harness.as_ref(), models) else {
        return;
    };
    let provisional = meta.title.clone();
    let first_message = first_message.to_owned();
    let id = id.clone();
    office.in_background(Box::new(move || {
        let title = title::generate(harness.as_ref(), model, &first_message);
        Box::new(move |office: &mut dyn Office| {
            if let Ok(title) = title {
                office.with_chat(&id, &mut |chat| chat.retitle(&provisional, &title));
            }
        })
    }));
}

fn list_for_agent(
    office: &mut dyn Office,
    call: Call,
    caller: ThreadId,
    query: Option<String>,
    limit: usize,
) {
    let query = query.as_deref().and_then(Query::parse);
    let others = office.chats().iter().map(|meta| meta.id.clone());
    let others: Vec<ThreadId> = others.filter(|id| *id != caller).collect();
    let mut messages = MessageSearch::new(office.store().clone());
    office.in_background(Box::new(move || {
        let found = query.as_ref().map(|query| messages.find(&others, query));
        Box::new(move |office: &mut dyn Office| {
            let offered = office.offered();
            let mut chats: Vec<Listed> = office
                .chats()
                .iter()
                .filter(|meta| others.contains(&meta.id))
                .filter_map(|meta| {
                    let (Some(query), Some(found)) = (&query, &found) else {
                        return Some(office.listed(meta, &offered, None));
                    };
                    let excerpt = found.get(&meta.id).map(|excerpt| excerpt.text.clone());
                    (excerpt.is_some() || query.matches(&meta.title))
                        .then(|| office.listed(meta, &offered, excerpt))
                })
                .collect();
            let left_out = chats.len().saturating_sub(limit);
            chats.truncate(limit);
            call.answer(ToolOutput::text(list(&chats, left_out, now_millis())));
        })
    }));
}

fn read_for_agent(office: &mut dyn Office, call: Call, chat: &str, page: Page) {
    let id = match find_chat(office.chats(), chat) {
        Ok(meta) => meta.id.clone(),
        Err(error) => return call.answer(output(Err(error))),
    };
    let store = office.store().clone();
    office.in_background(Box::new(move || {
        let items = store.load_items(&id);
        Box::new(move |office: &mut dyn Office| {
            let written = items.and_then(|items| {
                let meta = office.meta_of(&id)?;
                let subagents = delegation::subagents_of(&id, office.chats());
                Reading {
                    chat: office.listed(meta, &office.offered(), None),
                    items: &items,
                    subagents: subagents.map(ChatRef::from).collect(),
                    questions: office.questions_of(&id),
                }
                .written(&page, now_millis())
            });
            call.answer(output(written));
        })
    }));
}

fn send_for_agent(
    office: &mut dyn Office,
    caller: &ThreadId,
    chat: &str,
    text: String,
    report_back: bool,
) -> Result<String> {
    let chat = office.other_chat(caller, chat)?;
    office.within_reach(caller, &chat.id)?;
    let from = ChatRef::from(office.meta_of(caller)?);
    office.open(&chat.id)?;
    let state = office.state(&chat.id).context("The chat did not open.")?;
    let was_working = state.transcript().is_turn_active();
    let is_held = !was_working && state.is_queue_paused();
    let already_owed = state.meta().reports_to.contains(caller);
    let expects = report_back && !is_held;
    let mut message = Some(Message {
        text,
        origin: Some(Origin::Chat { chat: from }),
        ..Message::default()
    });
    let mut sent = false;
    let problem = office.with_chat(&chat.id, &mut |chat| {
        if expects {
            chat.set_reports_to(caller);
        }
        sent = message.take().is_some_and(|message| chat.receive(message));
        if !sent && !already_owed {
            chat.forget_report_to(caller);
        }
    });
    if !sent {
        bail!("The message was not sent. {}", problem.unwrap_or_default());
    }
    let when = match (is_held, was_working) {
        (true, _) => {
            return Ok(format!(
                "The user has stopped {chat}, and messages are waiting there. Yours waits \
                 behind them until the user goes on, so no answer comes back to you."
            ));
        }
        (_, true) => "It is working, and gets the message during that turn or right after it.",
        (_, false) => "It is working on it now.",
    };
    let next = match expects {
        true => " Its answer comes to you by itself, so end your turn instead of waiting.",
        false => "",
    };
    Ok(format!("Sent to {chat}. {when}{next}"))
}

fn stop_for_agent(office: &mut dyn Office, caller: &ThreadId, chat: &str) -> Result<String> {
    let chat = office.other_chat(caller, chat)?;
    office.within_reach(caller, &chat.id)?;
    office.change(&chat.id, Change::ForgetReportTo(caller.clone()));
    Ok(match stop_chat(office, &chat.id) {
        true => format!("Stopped {chat}. It does not report back to you."),
        false => format!("{chat} was not working. It does not report back to you."),
    })
}

fn update_for_agent(
    office: &mut dyn Office,
    chat: &str,
    title: Option<String>,
    state: Option<WantedState>,
) -> Result<String> {
    let id = find_chat(office.chats(), chat)?.id.clone();
    if let Some(title) = title {
        office.change(&id, Change::Renamed(title));
    }
    match state {
        None => {}
        Some(WantedState::Completed) => office.change(&id, Change::Completed(true)),
        Some(WantedState::Open) => {
            office.change(&id, Change::Completed(false));
            office.change(&id, Change::Snoozed(None));
        }
        Some(WantedState::Snoozed { hours }) => {
            let snooze = match hours {
                Some(hours) => {
                    Snooze::Until(now_millis().saturating_add((hours * HOUR_MILLIS) as u64))
                }
                None => Snooze::UntilWoken,
            };
            office.change(&id, Change::Completed(false));
            office.change(&id, Change::Snoozed(Some(snooze)));
        }
    }
    let meta = office.meta_of(&id)?;
    let state = office.activity(&id).describe(meta, now_millis());
    Ok(format!("{} is up to date: {state}.", ChatRef::from(meta)))
}

pub fn stop_chat(office: &mut dyn Office, id: &ThreadId) -> bool {
    let is_working = office
        .state(id)
        .is_some_and(|state| state.transcript().is_turn_active());
    match is_working {
        true => {
            office.with_chat(id, &mut |chat| chat.interrupt());
        }
        false => stop_subagents(office, id),
    }
    is_working
}

pub fn stop_subagents(office: &mut dyn Office, id: &ThreadId) {
    let owing: Vec<(ThreadId, bool)> = office
        .chats()
        .iter()
        .filter(|meta| meta.reports_to.contains(id))
        .map(|meta| (meta.id.clone(), meta.parent.as_ref() == Some(id)))
        .collect();
    for (other, is_subagent) in owing {
        office.change(&other, Change::ForgetReportTo(id.clone()));
        if is_subagent {
            stop_chat(office, &other);
        }
    }
}

pub fn forget_reports_to(office: &mut dyn Office, id: &ThreadId) {
    let owing = office
        .chats()
        .iter()
        .filter(|meta| meta.reports_to.contains(id));
    let owing: Vec<ThreadId> = owing.map(|meta| meta.id.clone()).collect();
    for other in owing {
        office.change(&other, Change::ForgetReportTo(id.clone()));
    }
}

pub fn look_for_reports(office: &mut dyn Office, id: &ThreadId) {
    let mut receivers = office.reports_owed_by(id);
    if office.activity(id).is_in_turn() && !receivers.contains(id) {
        receivers.push(id.clone());
    }
    deliver_reports(office, receivers);
}

pub fn deliver_reports(office: &mut dyn Office, receivers: Vec<ThreadId>) {
    for receiver in receivers {
        let due: Vec<ThreadMeta> =
            delegation::due_reports(&receiver, office.chats(), |id| office.is_busy(id))
                .into_iter()
                .cloned()
                .collect();
        if due.is_empty() {
            continue;
        }
        let offered = office.offered();
        let reports: Vec<Report> = due
            .iter()
            .map(|meta| office.report_of(meta, &offered))
            .collect();
        if let Err(error) = office.open(&receiver) {
            office.report(format!("{error:#}"));
            continue;
        }
        if deliver(office, &receiver, reports_message(&reports)).is_err() {
            continue;
        }
        for meta in due {
            office.change(&meta.id, Change::ReportedTo(receiver.clone()));
        }
    }
}
