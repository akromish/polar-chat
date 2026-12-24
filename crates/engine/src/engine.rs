use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::thread;

use anyhow::{Context as _, Result};
use polar_core::delegation::Outline;
use polar_core::runtime::SessionEvents;
use polar_core::{
    Activity, ChatState, Created, Fate, Harness, HarnessId, HarnessRegistry, Message, Model, Order,
    Patch, Publisher, Snapshot, ThreadId, ThreadMeta, ThreadRuntime, ThreadStore, TitleChoice,
    Worktree, paths,
};
use polar_mcp::{AppTool, Call, ToolOutput};
use serde::{Deserialize, Serialize};

use crate::app_tools::AppTools;
use crate::chat::{Acted, Action, Chat, Effect};
use crate::office::{self, Change, ModelLists, Office, Then, Work};

const PLAN_SHOWN: &str = "The user sees the list.";

pub type Input = Box<dyn FnOnce(&mut Engine) + Send>;

pub type Post = Arc<dyn Fn(Input) + Send + Sync>;

pub struct EngineOptions {
    pub store: ThreadStore,
    pub harnesses: HarnessRegistry,
    pub tools: Option<AppTools>,
    pub post: Post,
}

pub struct Engine {
    store: ThreadStore,
    harnesses: HarnessRegistry,
    tools: Option<AppTools>,
    post: Post,
    models: ModelLists,
    default_harness: Option<HarnessId>,
    title_choice: TitleChoice,
    threads: Vec<ThreadMeta>,
    open: HashMap<ThreadId, Open>,
    glances: HashMap<ThreadId, (ThreadMeta, Glance)>,
    after: VecDeque<After>,
    notices: Vec<Notice>,
}

struct Open {
    chat: Chat,
    revision: u64,
    publisher: Option<Publisher>,
    problem: Option<String>,
    returned: Option<Message>,
}

enum After {
    MetaChanged(ThreadId),
    Stopped(ThreadId),
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Glance {
    pub activity: Activity,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub busy: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct News {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub patch: Option<Patch>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub has_returned: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Watched {
    pub revision: u64,
    pub snapshot: Snapshot,
    pub news: News,
}

pub enum Notice {
    Chat {
        id: ThreadId,
        revision: u64,
        news: Box<News>,
    },
    Listed {
        meta: Box<ThreadMeta>,
        glance: Glance,
    },
    Gone(ThreadId),
    Models(HarnessId, Vec<Model>),
    Problem(String),
    Panel {
        chat: ThreadId,
        call: Call,
    },
}

impl Glance {
    pub fn of(state: &ChatState) -> Self {
        Self {
            activity: state.activity(),
            busy: state.is_busy(),
        }
    }
}

impl Engine {
    pub fn new(options: EngineOptions) -> Result<Self> {
        let threads = options.store.list()?;
        Ok(Self {
            glances: threads
                .iter()
                .map(|meta| (meta.id.clone(), (meta.clone(), Glance::default())))
                .collect(),
            threads,
            store: options.store,
            harnesses: options.harnesses,
            tools: options.tools,
            post: options.post,
            models: ModelLists::new(),
            default_harness: None,
            title_choice: TitleChoice::default(),
            open: HashMap::new(),
            after: VecDeque::new(),
            notices: Vec::new(),
        })
    }

    pub fn list_models(&self) {
        for harness in self.harnesses.iter() {
            self.list_models_of(harness);
        }
    }

    fn list_models_of(&self, harness: &Arc<dyn Harness>) {
        let harness = harness.clone();
        let post = self.post.clone();
        thread::spawn(move || {
            if let Ok(models) = harness.models() {
                post(Box::new(move |engine| {
                    engine.learn_models(harness.id(), models);
                }));
            }
        });
    }

    pub fn harness_updated(&mut self, id: &HarnessId) {
        if let Some(harness) = self.harnesses.get(id) {
            self.list_models_of(&harness);
        }
        for chat in self.open.keys().cloned().collect::<Vec<_>>() {
            self.with_chat(&chat, &mut |chat| chat.harness_updated(id));
        }
    }

    pub fn name_chats_with(&mut self, harness: Option<HarnessId>, choice: TitleChoice) {
        self.default_harness = harness;
        self.title_choice = choice;
    }

    pub fn take(&mut self, input: Input) -> Vec<Notice> {
        input(self);
        while let Some(after) = self.after.pop_front() {
            match after {
                After::MetaChanged(id) => office::look_for_reports(self, &id),
                After::Stopped(id) => office::stop_subagents(self, &id),
            }
        }
        std::mem::take(&mut self.notices)
    }

    pub fn listed(&self) -> impl Iterator<Item = (&ThreadMeta, Glance)> {
        self.threads
            .iter()
            .map(|meta| (meta, self.glance(&meta.id)))
    }

    fn glance(&self, id: &ThreadId) -> Glance {
        self.state(id).map(Glance::of).unwrap_or_default()
    }

    pub fn is_idle(&self) -> bool {
        self.open.values().all(|open| {
            let state = open.chat.state();
            !state.is_busy() && state.background().is_idle()
        })
    }

    pub fn meta(&self, id: &ThreadId) -> Option<&ThreadMeta> {
        self.threads.iter().find(|meta| meta.id == *id)
    }

    pub fn outline(&self, id: &ThreadId) -> Option<Outline> {
        self.state(id).map(ChatState::outline)
    }

    pub fn take_returned(&mut self, id: &ThreadId) -> Option<Message> {
        self.open.get_mut(id)?.returned.take()
    }

    pub fn offer_harnesses(&mut self, harnesses: HarnessRegistry) {
        self.harnesses = harnesses;
    }

    pub fn watch(&mut self, id: &ThreadId) -> Result<Watched> {
        Office::open(self, id)?;
        let open = self.open.get_mut(id).context("The chat did not open.")?;
        let state = open.chat.state();
        open.publisher.get_or_insert_with(|| Publisher::new(state));
        Ok(Watched {
            revision: open.revision,
            snapshot: Snapshot::of(state),
            news: News {
                patch: None,
                problem: open.chat.problem().map(str::to_owned),
                has_returned: open.returned.is_some(),
            },
        })
    }

    pub fn unwatch(&mut self, id: &ThreadId) {
        if let Some(open) = self.open.get_mut(id) {
            open.publisher = None;
        }
    }

    pub fn start(&mut self, meta: ThreadMeta, message: Message) -> Result<()> {
        let id = meta.id.clone();
        let described = message.described();
        self.add(meta)?;
        let mut message = Some(message);
        let mut sent = false;
        let problem = self.with_chat(&id, &mut |chat| {
            sent = message.take().is_some_and(|message| chat.send(message));
        });
        if !sent {
            self.withdraw(&id);
            let problem = problem.unwrap_or_else(|| "The message could not be sent.".into());
            anyhow::bail!(problem);
        }
        office::name_chat(self, &id, &described);
        Ok(())
    }

    pub fn act(&mut self, id: &ThreadId, action: Action) -> Result<(Acted, Option<String>)> {
        let change = match action {
            Action::SetCompleted(completed) => Change::Completed(completed),
            Action::SetSnoozed(snoozed) => Change::Snoozed(snoozed),
            Action::MarkSeen => Change::Seen,
            Action::MarkUnread => Change::Unread,
            Action::Rename(title) => Change::Renamed(title),
            action => {
                Office::open(self, id)?;
                let mut action = Some(action);
                let mut acted = Acted::default();
                let problem = self.with_chat(id, &mut |chat| {
                    if let Some(action) = action.take() {
                        acted = chat.act(action);
                    }
                });
                return Ok((acted, problem));
            }
        };
        self.meta(id).context("This chat has been deleted.")?;
        let office: &mut dyn Office = self;
        office.change(id, change);
        Ok((Acted::default(), None))
    }

    pub fn stop(&mut self, id: &ThreadId) {
        office::stop_chat(self, id);
    }

    pub fn delete(&mut self, id: &ThreadId, with_worktree: bool) -> Result<()> {
        let office: &dyn Office = self;
        let receivers = office.reports_owed_by(id);
        let worktree = self.meta(id).and_then(|meta| meta.worktree.clone());
        if let Some(tools) = &mut self.tools {
            tools.forget(id);
        }
        match self.open.remove(id) {
            Some(mut open) => open.chat.delete()?,
            None => self.store.delete(id)?,
        }
        self.threads.retain(|meta| meta.id != *id);
        self.glances.remove(id);
        self.notices.push(Notice::Gone(id.clone()));
        if let Some(worktree) = worktree.filter(|_| with_worktree) {
            self.remove_worktree(worktree);
        }
        office::forget_reports_to(self, id);
        office::deliver_reports(self, receivers);
        Ok(())
    }

    fn remove_worktree(&self, worktree: Worktree) {
        let post = self.post.clone();
        thread::spawn(move || {
            let place = paths::abbreviate_home(&worktree.path);
            let problem = match worktree.remove() {
                Ok(Fate::Goes { .. }) => return,
                Ok(Fate::Stays { because }) => {
                    format!("The worktree at {place} was kept: {because}.")
                }
                Err(error) => format!("The worktree at {place} could not be removed. {error:#}"),
            };
            post(Box::new(move |engine| engine.report(problem)));
        });
    }

    pub fn answer_tool_call(&mut self, call: Call) {
        let request = &call.request;
        let found = self.open.keys().find(|id| id.as_str() == request.chat);
        let Some(id) = found.cloned() else {
            return call.answer(ToolOutput::error("This chat is not open in Polar Code."));
        };
        let tools = self.tools.as_ref();
        if !tools.is_some_and(|tools| tools.admits(&id, &request.token)) {
            return call.answer(ToolOutput::error(
                "The request did not carry this chat's token.",
            ));
        }
        match AppTool::parse(&request.tool, &request.arguments) {
            Ok(AppTool::Chat(tool)) => office::answer_chat_tool(self, call, id, tool),
            Ok(AppTool::Browser(_) | AppTool::OpenFile { .. } | AppTool::ReadTerminal) => {
                self.notices.push(Notice::Panel { chat: id, call });
            }
            Ok(AppTool::UpdatePlan(_)) => call.answer(ToolOutput::text(PLAN_SHOWN)),
            Err(error) => call.answer(ToolOutput::error(error)),
        }
    }

    fn listen(&self, id: &ThreadId, events: SessionEvents) {
        let (post, id) = (self.post.clone(), id.clone());
        let SessionEvents {
            generation,
            receiver,
        } = events;
        thread::spawn(move || {
            while let Ok(event) = receiver.recv_blocking() {
                let id = id.clone();
                post(Box::new(move |engine| {
                    let mut event = Some(event);
                    engine.with_chat(&id, &mut |chat| {
                        if let Some(event) = event.take() {
                            chat.event(generation, event);
                        }
                    });
                }));
            }
            post(Box::new(move |engine| {
                engine.with_chat(&id, &mut |chat| chat.session_closed(generation));
            }));
        });
    }

    fn make_worktree(&self, id: &ThreadId, order: Order) {
        let (post, id) = (self.post.clone(), id.clone());
        thread::spawn(move || {
            let made = order.carry_out();
            post(Box::new(move |engine| engine.worktree_made(&id, made)));
        });
    }

    fn worktree_made(&mut self, id: &ThreadId, made: Result<Created>) {
        let mut made = Some(made);
        let mut left_over = None;
        self.with_chat(id, &mut |chat| {
            left_over = made.take().and_then(|made| chat.worktree_made(made));
        });
        let unclaimed = made.and_then(Result::ok).and_then(Created::left_over);
        if let Some(worktree) = left_over.or(unclaimed) {
            thread::spawn(move || worktree.remove().ok());
        }
    }

    fn carry_out(&mut self, id: &ThreadId) {
        let Some(open) = self.open.get_mut(id) else {
            return;
        };
        let mut updated = Vec::new();
        let mut returned = false;
        let mut orders = Vec::new();
        let mut sessions = Vec::new();
        for effect in open.chat.take_effects() {
            match effect {
                Effect::Listen(events) => sessions.push(events),
                Effect::Make(order) => orders.push(order),
                Effect::MetaChanged => self.after.push_back(After::MetaChanged(id.clone())),
                Effect::Stopped => self.after.push_back(After::Stopped(id.clone())),
                Effect::TranscriptChanged { updated: more } => updated.extend(more),
                Effect::Returned(message) => {
                    open.returned = Some(message);
                    returned = true;
                }
            }
        }
        let state = open.chat.state();
        let problem = open.chat.problem().map(str::to_owned);
        let patch = open
            .publisher
            .as_mut()
            .and_then(|publisher| publisher.patch(state, &updated));
        let has_news = patch.is_some() || returned || problem != open.problem;
        open.problem = problem.clone();
        if has_news && open.publisher.is_some() {
            open.revision += 1;
            self.notices.push(Notice::Chat {
                id: id.clone(),
                revision: open.revision,
                news: Box::new(News {
                    patch,
                    problem,
                    has_returned: open.returned.is_some(),
                }),
            });
        }
        let meta = state.meta().clone();
        for events in sessions {
            self.listen(id, events);
        }
        for order in orders {
            self.make_worktree(id, order);
        }
        self.list(meta);
    }

    fn list(&mut self, meta: ThreadMeta) {
        let id = meta.id.clone();
        let Some(listed) = self.threads.iter_mut().find(|other| other.id == id) else {
            return;
        };
        if *listed != meta {
            *listed = meta;
            self.threads
                .sort_by_key(|meta| std::cmp::Reverse(meta.updated_at));
        }
        self.announce(&id);
    }

    fn announce(&mut self, id: &ThreadId) {
        let Some(meta) = self.meta(id) else {
            return;
        };
        let latest = (meta.clone(), self.glance(id));
        if self.glances.get(id) == Some(&latest) {
            return;
        }
        self.glances.insert(id.clone(), latest.clone());
        let (meta, glance) = latest;
        self.notices.push(Notice::Listed {
            meta: Box::new(meta),
            glance,
        });
    }

    fn open_new(&mut self, meta: ThreadMeta) -> Result<()> {
        let id = meta.id.clone();
        let harness = self.harnesses.get(&meta.harness);
        let mut runtime = ThreadRuntime::open(meta, self.store.clone(), harness)?;
        runtime.offer_harnesses(self.harnesses.clone());
        if let Some(tools) = &mut self.tools {
            runtime.offer_tools(tools.for_chat(&id)?);
        }
        let open = Open {
            chat: Chat::new(runtime),
            revision: 0,
            publisher: None,
            problem: None,
            returned: None,
        };
        self.open.insert(id, open);
        Ok(())
    }
}

impl Office for Engine {
    fn chats(&self) -> &[ThreadMeta] {
        &self.threads
    }

    fn store(&self) -> &ThreadStore {
        &self.store
    }

    fn harnesses(&self) -> &HarnessRegistry {
        &self.harnesses
    }

    fn models(&self) -> &ModelLists {
        &self.models
    }

    fn learn_models(&mut self, harness: HarnessId, models: Vec<Model>) {
        self.models.insert(harness.clone(), models.clone());
        self.notices.push(Notice::Models(harness, models));
    }

    fn title_choice(&self) -> (Option<&HarnessId>, &TitleChoice) {
        (self.default_harness.as_ref(), &self.title_choice)
    }

    fn state(&self, id: &ThreadId) -> Option<&ChatState> {
        Some(self.open.get(id)?.chat.state())
    }

    fn open(&mut self, id: &ThreadId) -> Result<()> {
        if self.open.contains_key(id) {
            return Ok(());
        }
        let meta = self.meta(id).context("This chat has been deleted.")?;
        let title = meta.title.clone();
        self.open_new(meta.clone())
            .with_context(|| format!("Could not open \"{title}\""))
    }

    fn add(&mut self, meta: ThreadMeta) -> Result<()> {
        self.open_new(meta.clone())?;
        self.threads.insert(0, meta);
        Ok(())
    }

    fn withdraw(&mut self, id: &ThreadId) {
        self.open.remove(id);
        self.threads.retain(|meta| meta.id != *id);
        if let Some(tools) = &mut self.tools {
            tools.forget(id);
        }
        if self.glances.remove(id).is_some() {
            self.notices.push(Notice::Gone(id.clone()));
        }
    }

    fn with_chat(&mut self, id: &ThreadId, run: &mut dyn FnMut(&mut Chat)) -> Option<String> {
        let open = self.open.get_mut(id)?;
        run(&mut open.chat);
        let problem = open.chat.problem().map(str::to_owned);
        self.carry_out(id);
        problem
    }

    fn change_closed(&mut self, id: &ThreadId, change: &mut dyn FnMut(&mut ThreadMeta) -> bool) {
        let Some(meta) = self.threads.iter_mut().find(|meta| meta.id == *id) else {
            return;
        };
        if !change(meta) {
            return;
        }
        if let Err(error) = self.store.save_meta(meta) {
            let problem = format!("Could not save \"{}\": {error:#}", meta.title);
            self.report(problem);
        }
        self.announce(id);
    }

    fn in_background(&mut self, work: Work) {
        let post = self.post.clone();
        thread::spawn(move || {
            let then: Then = work();
            post(Box::new(move |engine| then(engine)));
        });
    }

    fn report(&mut self, problem: String) {
        self.notices.push(Notice::Problem(problem));
    }
}
