use std::sync::Arc;

use anyhow::{Context as _, Result, bail};
use gpui::{App, AppContext, Context, Window};
use polar_core::chats::{Listed, Page, Reading, find_chat, list};
use polar_core::delegation::{
    self, Choice, Ended, MOST_WORKING_SUBAGENTS, Offered, Report, Wish, mode_in_effect,
    reports_message,
};
use polar_core::{
    Activity, ChatRef, DEFAULT_TITLE, Harness, Message, MessageSearch, Origin, Query, RequestKind,
    RunSettings, Snooze, Source, ThreadId, ThreadMeta, Transcript, now_millis,
};
use polar_mcp::{Call, ChatState, ChatTool, StartChat, ToolOutput};

use super::Workspace;

const HOUR_MILLIS: f64 = 3_600_000.;
const LONGEST_QUESTION: usize = 400;

type Then = Box<dyn FnOnce(&mut Workspace, &mut Window, &mut Context<Workspace>)>;

fn output(answer: Result<String>) -> ToolOutput {
    match answer {
        Ok(text) => ToolOutput::text(text),
        Err(error) => ToolOutput::error(format!("{error:#}")),
    }
}

impl Workspace {
    pub(super) fn answer_chat_tool(
        &mut self,
        call: Call,
        caller: ThreadId,
        tool: ChatTool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match tool {
            ChatTool::Options => self.when_models_are_known(
                Box::new(move |this, _, cx| {
                    let caller = this.choice_of(&caller, cx);
                    let options =
                        caller.map(|caller| delegation::options(&caller, &this.offered()));
                    call.answer(output(options));
                }),
                window,
                cx,
            ),
            ChatTool::Start(start) => self.start_for_agent(call, caller, start, window, cx),
            ChatTool::List { query, limit } => self.list_for_agent(call, &caller, query, limit, cx),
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
                self.read_for_agent(call, &chat, page, cx);
            }
            ChatTool::Send {
                chat,
                message,
                report_back,
            } => {
                let sent = self.send_for_agent(&caller, &chat, message, report_back, window, cx);
                call.answer(output(sent));
            }
            ChatTool::Stop { chat } => {
                let stopped = self.stop_for_agent(&caller, &chat, cx);
                call.answer(output(stopped));
            }
            ChatTool::Update { chat, title, state } => {
                let updated = self.update_for_agent(&chat, title, state, cx);
                call.answer(output(updated));
            }
        }
    }

    pub(super) fn offered(&self) -> Vec<Offered> {
        self.harnesses
            .iter()
            .map(|harness| Offered {
                id: harness.id(),
                name: harness.name().to_owned(),
                modes: harness.capabilities().permission_modes,
                models: self.models.get(&harness.id()).cloned().unwrap_or_default(),
            })
            .collect()
    }

    fn unlisted(&self) -> Vec<Arc<dyn Harness>> {
        self.harnesses
            .iter()
            .filter(|harness| !self.models.contains_key(&harness.id()))
            .cloned()
            .collect()
    }

    fn when_models_are_known(&self, then: Then, window: &Window, cx: &mut Context<Self>) {
        let listings: Vec<_> = self
            .unlisted()
            .into_iter()
            .map(|harness| {
                let id = harness.id();
                (id, cx.background_spawn(async move { harness.models() }))
            })
            .collect();
        cx.spawn_in(window, async move |this, cx| {
            let mut found = Vec::new();
            for (id, listing) in listings {
                found.extend(listing.await.ok().map(|models| (id, models)));
            }
            this.update_in(cx, |this, window, cx| {
                for (id, models) in found {
                    this.models_loaded(id, models, cx);
                }
                then(this, window, cx);
            })
            .ok();
        })
        .detach();
    }

    fn meta_of(&self, id: &ThreadId) -> Result<&ThreadMeta> {
        let meta = self.threads.iter().find(|meta| meta.id == *id);
        meta.context("This chat has been deleted.")
    }

    fn settings_of(meta: &ThreadMeta) -> RunSettings {
        RunSettings {
            model: meta.model.clone(),
            effort: meta.effort,
            toggles: meta.toggles.clone(),
        }
    }

    fn choice_of(&self, id: &ThreadId, cx: &App) -> Result<Choice> {
        let meta = self.meta_of(id)?;
        let mode = match self.open.get(id) {
            Some(open) => open.thread.read(cx).runtime().meta().permission_mode,
            None => meta.permission_mode,
        };
        let harness = self.harnesses.get(&meta.harness);
        let modes = harness.map_or(&[][..], |harness| harness.capabilities().permission_modes);
        Ok(Choice {
            harness: meta.harness.clone(),
            settings: Self::settings_of(meta),
            permission_mode: mode_in_effect(mode, modes),
        })
    }

    fn within_reach(&self, caller: &ThreadId, chat: &ThreadId, cx: &App) -> Result<()> {
        let ours = self.choice_of(caller, cx)?.permission_mode;
        let theirs = self.choice_of(chat, cx)?.permission_mode;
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

    pub(super) fn is_busy(&self, id: &ThreadId, cx: &App) -> bool {
        self.open
            .get(id)
            .is_some_and(|open| open.thread.read(cx).runtime().is_busy())
    }

    pub(super) fn activity(&self, id: &ThreadId, cx: &App) -> Activity {
        match self.open.get(id) {
            Some(open) => open.thread.read(cx).runtime().activity(),
            None => Activity::Idle,
        }
    }

    fn start_for_agent(
        &mut self,
        call: Call,
        caller: ThreadId,
        start: StartChat,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let unlisted = self.unlisted();
        let own_harness = self.meta_of(&caller).ok().map(|meta| meta.harness.clone());
        let must_know = !unlisted.is_empty()
            && (start.harness.is_some()
                || unlisted.iter().any(|other| Some(other.id()) == own_harness)
                || self.choose_for(&caller, &start, cx).is_err());
        let then: Then = Box::new(move |this, window, cx| {
            let folder = this.meta_of(&caller).map(|meta| meta.working_dir.clone());
            let folder = match folder {
                Ok(folder) => folder,
                Err(error) => return call.answer(output(Err(error))),
            };
            let source = cx.background_spawn({
                let wanted = start.worktree;
                async move { wanted.then(|| Source::of(&folder)).transpose() }
            });
            cx.spawn_in(window, async move |this, cx| {
                let source = source.await;
                let mut call = Some(call);
                this.update_in(cx, |this, window, cx| {
                    let started = source
                        .context("No worktree can be made from your folder")
                        .and_then(|source| this.start_subagent(&caller, start, source, window, cx));
                    if let Some(call) = call.take() {
                        call.answer(output(started));
                    }
                })
                .ok();
            })
            .detach();
        });
        match must_know {
            true => self.when_models_are_known(then, window, cx),
            false => then(self, window, cx),
        }
    }

    fn choose_for(&self, caller: &ThreadId, start: &StartChat, cx: &App) -> Result<Choice> {
        let wish = Wish {
            harness: start.harness.clone(),
            model: start.model.clone(),
            effort: start.effort.clone(),
            switches: start.switches.clone(),
            permission_mode: start.permission_mode.clone(),
        };
        delegation::choose(&wish, &self.choice_of(caller, cx)?, &self.offered())
    }

    fn start_subagent(
        &mut self,
        caller: &ThreadId,
        start: StartChat,
        source: Option<Source>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<String> {
        let choice = self.choose_for(caller, &start, cx)?;
        self.has_room_for_another(caller, start.independent, cx)?;
        let parent = self.meta_of(caller)?;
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
        let open = self.open_thread(meta, window, cx)?;
        let thread = open.thread.clone();
        if !thread.update(cx, |thread, cx| thread.receive(message, cx)) {
            if let Some(tools) = &mut self.app_tools {
                tools.forget(&id);
            }
            let problem = thread.read(cx).problem();
            bail!(
                "The chat could not be started. {}",
                problem.unwrap_or_default()
            );
        }
        if start.title.is_none() {
            self.name_chat(&thread, &task, cx);
        }
        let meta = thread.read(cx).runtime().meta().clone();
        let chat = ChatRef::from(&meta);
        self.threads.insert(0, meta);
        self.open.insert(id, open);
        cx.notify();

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
            delegation::runs_on(&choice.harness, &choice.settings, &self.offered()),
            choice.permission_mode.word()
        ))
    }

    fn has_room_for_another(&self, caller: &ThreadId, independent: bool, cx: &App) -> Result<()> {
        let working = match independent {
            true => self
                .threads
                .iter()
                .filter(|meta| self.is_busy(&meta.id, cx))
                .count(),
            false => {
                let eldest = delegation::eldest(caller, &self.threads);
                delegation::family_under(eldest, &self.threads)
                    .iter()
                    .filter(|(meta, _)| self.is_busy(&meta.id, cx))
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
        cx: &App,
    ) -> Listed<'a> {
        let parent = meta.parent.as_ref();
        Listed {
            meta,
            activity: self.activity(&meta.id, cx),
            runs_on: delegation::runs_on(&meta.harness, &Self::settings_of(meta), offered),
            parent: parent
                .and_then(|parent| self.meta_of(parent).ok())
                .map(ChatRef::from),
            excerpt,
        }
    }

    fn list_for_agent(
        &self,
        call: Call,
        caller: &ThreadId,
        query: Option<String>,
        limit: usize,
        cx: &mut Context<Self>,
    ) {
        let query = query.as_deref().and_then(Query::parse);
        let others = self.threads.iter().map(|meta| meta.id.clone());
        let others: Vec<ThreadId> = others.filter(|id| id != caller).collect();
        let found = cx.background_spawn({
            let mut messages = MessageSearch::new(self.store.clone());
            let (query, others) = (query.clone(), others.clone());
            async move { query.map(|query| messages.find(&others, &query)) }
        });
        cx.spawn(async move |this, cx| {
            let found = found.await;
            this.update(cx, |this, cx| {
                let offered = this.offered();
                let mut chats: Vec<Listed> = this
                    .threads
                    .iter()
                    .filter(|meta| others.contains(&meta.id))
                    .filter_map(|meta| {
                        let (Some(query), Some(found)) = (&query, &found) else {
                            return Some(this.listed(meta, &offered, None, cx));
                        };
                        let excerpt = found.get(&meta.id).map(|excerpt| excerpt.text.clone());
                        (excerpt.is_some() || query.matches(&meta.title))
                            .then(|| this.listed(meta, &offered, excerpt, cx))
                    })
                    .collect();
                let left_out = chats.len().saturating_sub(limit);
                chats.truncate(limit);
                call.answer(ToolOutput::text(list(&chats, left_out, now_millis())));
            })
            .ok();
        })
        .detach();
    }

    fn read_for_agent(&self, call: Call, chat: &str, page: Page, cx: &mut Context<Self>) {
        let id = match find_chat(&self.threads, chat) {
            Ok(meta) => meta.id.clone(),
            Err(error) => return call.answer(output(Err(error))),
        };
        let loading = cx.background_spawn({
            let (store, id) = (self.store.clone(), id.clone());
            async move { store.load_items(&id) }
        });
        cx.spawn(async move |this, cx| {
            let items = loading.await;
            this.update(cx, |this, cx| {
                let written = items.and_then(|items| {
                    let meta = this.meta_of(&id)?;
                    let subagents = delegation::subagents_of(&id, &this.threads);
                    Reading {
                        chat: this.listed(meta, &this.offered(), None, cx),
                        items: &items,
                        subagents: subagents.map(ChatRef::from).collect(),
                        questions: this.questions_of(&id, cx),
                    }
                    .written(&page, now_millis())
                });
                call.answer(output(written));
            })
            .ok();
        })
        .detach();
    }

    fn questions_of(&self, id: &ThreadId, cx: &App) -> Vec<String> {
        let Some(open) = self.open.get(id) else {
            return Vec::new();
        };
        let requests = open.thread.read(cx).runtime().transcript().requests();
        requests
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
        let chat = ChatRef::from(find_chat(&self.threads, chat)?);
        if chat.id == *caller {
            bail!("That is this chat itself.");
        }
        Ok(chat)
    }

    fn send_for_agent(
        &mut self,
        caller: &ThreadId,
        chat: &str,
        text: String,
        report_back: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<String> {
        let chat = self.other_chat(caller, chat)?;
        self.within_reach(caller, &chat.id, cx)?;
        let from = ChatRef::from(self.meta_of(caller)?);
        let thread = self.ensure_open(&chat.id, window, cx)?;
        let runtime = thread.read(cx).runtime();
        let was_working = runtime.transcript().is_turn_active();
        let is_held = !was_working && runtime.is_queue_paused();
        let already_owed = runtime.meta().reports_to.contains(caller);
        let expects = report_back && !is_held;
        let message = Message {
            text,
            origin: Some(Origin::Chat { chat: from }),
            ..Message::default()
        };
        let sent = thread.update(cx, |thread, cx| {
            if expects {
                thread.set_reports_to(caller, cx);
            }
            let sent = thread.receive(message, cx);
            if !sent && !already_owed {
                thread.forget_report_to(caller, cx);
            }
            sent
        });
        self.update_meta(thread.read(cx).runtime().meta().clone());
        if !sent {
            let problem = thread.read(cx).problem().unwrap_or_default();
            bail!("The message was not sent. {problem}");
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

    fn stop_for_agent(
        &mut self,
        caller: &ThreadId,
        chat: &str,
        cx: &mut Context<Self>,
    ) -> Result<String> {
        let chat = self.other_chat(caller, chat)?;
        self.within_reach(caller, &chat.id, cx)?;
        self.change_chat(
            &chat.id,
            |thread, cx| thread.forget_report_to(caller, cx),
            |meta| meta.forget_report_to(caller),
            cx,
        );
        Ok(match self.stop_chat(&chat.id, cx) {
            true => format!("Stopped {chat}. It does not report back to you."),
            false => format!("{chat} was not working. It does not report back to you."),
        })
    }

    fn update_for_agent(
        &mut self,
        chat: &str,
        title: Option<String>,
        state: Option<ChatState>,
        cx: &mut Context<Self>,
    ) -> Result<String> {
        let id = find_chat(&self.threads, chat)?.id.clone();
        if let Some(title) = &title {
            self.change_chat(
                &id,
                |thread, cx| thread.rename(title, cx),
                |meta| meta.rename(title),
                cx,
            );
        }
        match state {
            None => {}
            Some(ChatState::Completed) => self.set_completed(&id, true, cx),
            Some(ChatState::Open) => {
                self.set_completed(&id, false, cx);
                self.set_snoozed(&id, None, cx);
            }
            Some(ChatState::Snoozed { hours }) => {
                let snooze = match hours {
                    Some(hours) => {
                        Snooze::Until(now_millis().saturating_add((hours * HOUR_MILLIS) as u64))
                    }
                    None => Snooze::UntilWoken,
                };
                self.set_completed(&id, false, cx);
                self.set_snoozed(&id, Some(snooze), cx);
            }
        }
        let meta = self.meta_of(&id)?;
        let state = self.activity(&id, cx).describe(meta, now_millis());
        Ok(format!("{} is up to date: {state}.", ChatRef::from(meta)))
    }

    pub(super) fn stop_chat(&mut self, id: &ThreadId, cx: &mut Context<Self>) -> bool {
        let thread = self.open.get(id).map(|open| open.thread.clone());
        let working = thread.filter(|thread| {
            let runtime = thread.read(cx).runtime();
            runtime.transcript().is_turn_active()
        });
        match &working {
            Some(thread) => thread.update(cx, |thread, cx| thread.interrupt(cx)),
            None => self.stop_subagents(id, cx),
        }
        working.is_some()
    }

    pub(super) fn stop_subagents(&mut self, id: &ThreadId, cx: &mut Context<Self>) {
        let owing: Vec<(ThreadId, bool)> = self
            .threads
            .iter()
            .filter(|meta| meta.reports_to.contains(id))
            .map(|meta| (meta.id.clone(), meta.parent.as_ref() == Some(id)))
            .collect();
        for (other, is_subagent) in owing {
            self.change_chat(
                &other,
                |thread, cx| thread.forget_report_to(id, cx),
                |meta| meta.forget_report_to(id),
                cx,
            );
            if is_subagent {
                self.stop_chat(&other, cx);
            }
        }
    }

    pub(super) fn forget_reports_to(&mut self, id: &ThreadId, cx: &mut Context<Self>) {
        let owing = self
            .threads
            .iter()
            .filter(|meta| meta.reports_to.contains(id));
        let owing: Vec<ThreadId> = owing.map(|meta| meta.id.clone()).collect();
        for other in owing {
            self.change_chat(
                &other,
                |thread, cx| thread.forget_report_to(id, cx),
                |meta| meta.forget_report_to(id),
                cx,
            );
        }
    }

    pub(super) fn reports_owed_by(&self, id: &ThreadId) -> Vec<ThreadId> {
        let mut found: Vec<ThreadId> = Vec::new();
        let mut from = vec![id.clone()];
        while let Some(id) = from.pop() {
            let owes = self.threads.iter().find(|meta| meta.id == id);
            for receiver in owes.into_iter().flat_map(|meta| &meta.reports_to) {
                if !found.contains(receiver) {
                    found.push(receiver.clone());
                    from.push(receiver.clone());
                }
            }
        }
        found
    }

    pub(super) fn look_for_reports(
        &mut self,
        id: &ThreadId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut receivers = self.reports_owed_by(id);
        let is_running = self.activity(id, cx) != Activity::Idle;
        if is_running && !receivers.contains(id) {
            receivers.push(id.clone());
        }
        self.deliver_reports(receivers, window, cx);
    }

    pub(super) fn deliver_reports(
        &mut self,
        receivers: Vec<ThreadId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        for receiver in receivers {
            let due: Vec<ThreadMeta> =
                delegation::due_reports(&receiver, &self.threads, |id| self.is_busy(id, cx))
                    .into_iter()
                    .cloned()
                    .collect();
            if due.is_empty() {
                continue;
            }
            let offered = self.offered();
            let reports: Vec<Report> = due
                .iter()
                .map(|meta| self.report_of(meta, &offered, cx))
                .collect();
            let thread = match self.ensure_open(&receiver, window, cx) {
                Ok(thread) => thread,
                Err(error) => {
                    self.problem = Some(format!("{error:#}").into());
                    continue;
                }
            };
            let message = reports_message(&reports);
            if !thread.update(cx, |thread, cx| thread.receive(message, cx)) {
                continue;
            }
            for meta in due {
                self.change_chat(
                    &meta.id,
                    |thread, cx| thread.reported_to(&receiver, cx),
                    |meta| meta.reported_to(&receiver),
                    cx,
                );
            }
        }
    }

    fn report_of(&self, meta: &ThreadMeta, offered: &[Offered], cx: &App) -> Report {
        let runs_on = delegation::runs_on(&meta.harness, &Self::settings_of(meta), offered);
        let Some(open) = self.open.get(&meta.id) else {
            let items = self.store.load_items(&meta.id).unwrap_or_default();
            let transcript = Transcript::from_items(items);
            let turn = transcript.last_turn();
            return Report::new(meta, runs_on, turn, Ended::of(turn));
        };
        let runtime = open.thread.read(cx).runtime();
        let turn = runtime.transcript().last_turn();
        let mut report = Report::new(meta, runs_on, turn, runtime.ended());
        report.still_running = runtime
            .background()
            .running()
            .map(|run| run.task.label.clone())
            .collect();
        report
    }
}
