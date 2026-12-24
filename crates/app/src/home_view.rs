mod bringing;

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    App, Context, Div, Entity, EventEmitter, PathPromptOptions, SharedString, Subscription, Task,
    Window, div, prelude::*, px, relative, size,
};
use polar_core::{
    Cancel, Choices, CodingScores, Draft, Drafts, HarnessId, Lacks, Load, Message, Model,
    PermissionMode, Query, Source, ThreadId, ThreadMeta, Unsent, paths,
};

use polar_remote::{Ask, Link, ReadLoad};

use self::bringing::Bringing;
pub use self::bringing::FromHere;
use crate::chat_menu::KnownChats;
use crate::composer::{self, HOME_WIDTH};
use crate::dictation::Dictation;
use crate::greeting;
use crate::known_scores::KnownScores;
use crate::message_input::{MessageInput, MessageInputEvent};
use crate::model_menu::{Change, ModelMenuEvent, ModelPicker, Offer, RailItem};
use crate::search_menu::{self, ListSearch, Searchable, Searched};
use crate::theme;
use crate::ui::{
    Choice, Icon, LineInputEvent, Placement, button, menu, polar_scene, popup, round_button, switch,
};

const NO_REPO: &str = "No repo";
const NO_REPO_MEANS: &str = "A folder of its own";
const BASE_MEANS: &str = "The folder that holds them all";
const ONLY_HERE_MEANS: &str = "Copied from this Mac";
const CHOOSE_FOLDER: &str = "Choose folder\u{2026}";
const THIS_MAC: &str = "This Mac";
const FROM_THIS_MAC: &str = "From this Mac";
const ANY_MACHINE: &str = "Any machine";
const ANY_MACHINE_MEANS: &str = "Starts where there is the most room.";
const MEASURING: &str = "Measuring how busy it is\u{2026}";
const LOOKING_FOR_ROOM: &str = "Looking for the machine with the most room\u{2026}";
pub(crate) const NO_ROOM_FOUND: &str =
    "No machine could take this chat right now. Pick one yourself, or try again.";
const NEW_WORKTREE: &str = "New worktree";
const ADD_MACHINE: &str = "Add a machine\u{2026}";

const REPO_MENU_WIDTH: f32 = 320.;

const FEWEST_REPO_ROWS: usize = 3;

const LONGEST_PARENT: usize = 24;

pub(crate) const KEEP_AFTER: Duration = Duration::from_millis(500);
pub(crate) const ROOM_IS_KNOWN_WITHIN: Duration = Duration::from_secs(3);

#[derive(Clone, PartialEq, Eq)]
enum RepoChoice {
    None,
    There(String),
    OnlyHere(String),
    Base(PathBuf),
    Elsewhere {
        folder: PathBuf,
        lies_in: Option<SharedString>,
    },
    Other,
}

impl RepoChoice {
    fn label(&self) -> String {
        match self {
            Self::None => NO_REPO.to_owned(),
            Self::There(repo) | Self::OnlyHere(repo) => repo.clone(),
            Self::Base(folder) | Self::Elsewhere { folder, .. } => paths::file_name(folder),
            Self::Other => CHOOSE_FOLDER.to_owned(),
        }
    }

    fn means(&self) -> Option<SharedString> {
        match self {
            Self::None => Some(NO_REPO_MEANS.into()),
            Self::There(_) | Self::Other => None,
            Self::OnlyHere(_) => Some(ONLY_HERE_MEANS.into()),
            Self::Base(_) => Some(BASE_MEANS.into()),
            Self::Elsewhere { lies_in, .. } => lies_in.clone(),
        }
    }
}

impl Searchable for RepoChoice {
    fn matches(&self, query: &Query) -> bool {
        query.matches(&self.label())
    }
}

fn in_base(base: &Option<PathBuf>, repo: Option<String>) -> Option<PathBuf> {
    Some(base.as_ref()?.join(repo?))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HomeMenu {
    Machine,
    Repo,
    Harness,
    Permission,
}

pub struct ThisMac {
    pub draft: Draft,
    pub base: Option<PathBuf>,
    pub own_folders: PathBuf,
    pub read_load: ReadLoad,
}

pub struct Candidate {
    pub meta: ThreadMeta,
    pub load: Option<Load>,
}

pub enum HomeEvent {
    Started {
        meta: Box<ThreadMeta>,
        message: Message,
        bring: Option<FromHere>,
    },
    CopyCancelled,
    RoomFound {
        candidates: Vec<Candidate>,
        message: Message,
    },
    DraftsChanged,
    MachineWanted,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Turn {
    ToBlank(PermissionMode),
    ToDraft(ThreadId, PermissionMode),
}

struct Page {
    id: ThreadId,
    is_listed: bool,
}

impl Page {
    fn blank() -> Self {
        Self {
            id: ThreadId::generate(),
            is_listed: false,
        }
    }
}

struct Site {
    machine: Option<String>,
    link: Option<Link>,
    home: Option<PathBuf>,
    waiting: Option<SharedString>,
    draft: Draft,
    held: Option<Choices>,
    base: Option<PathBuf>,
    own_folders: Option<PathBuf>,
    repos: Vec<String>,
    bringing: Option<Bringing>,
    load: Option<Load>,
    is_measuring: bool,
}

struct Placing {
    message: Message,
    awaited: usize,
    candidates: Vec<Candidate>,
    _asking: Vec<Task<()>>,
    _deadline: Task<()>,
}

impl Site {
    fn label(&self) -> SharedString {
        match &self.machine {
            Some(name) => name.clone().into(),
            None => THIS_MAC.into(),
        }
    }

    fn choices(&self) -> Choices {
        let choices = self.held.clone();
        Choices {
            machine: self.machine.clone(),
            brings: self.wanted_from_here().map(|repo| repo.name.clone()),
            ..choices.unwrap_or_else(|| self.draft.choices())
        }
    }

    fn restore(&mut self, choices: Choices) {
        self.held = self.draft.harness().is_none().then(|| choices.clone());
        self.draft.restore(choices, self.base.as_deref());
    }

    fn start_over(&mut self, mode: PermissionMode) {
        self.held = None;
        self.bringing = None;
        self.draft.start_over(mode);
    }

    fn shown(&self, folder: &Path) -> String {
        match &self.machine {
            Some(_) => paths::abbreviate(folder, self.home.as_deref()),
            None => paths::abbreviate_home(folder),
        }
    }

    fn place(&self) -> String {
        match (self.draft.folder(), &self.own_folders) {
            (Some(folder), _) => self.shown(folder),
            (None, Some(own_folders)) => format!("New folder in {}", self.shown(own_folders)),
            (None, None) => NO_REPO_MEANS.to_owned(),
        }
    }

    fn repo(&self) -> Option<&str> {
        self.draft.repo_in(self.base.as_deref())
    }

    fn select_repo(&mut self, repo: Option<String>) {
        self.draft.select_folder(in_base(&self.base, repo));
    }

    fn choice_at(&self, folder: &Path) -> RepoChoice {
        let base = self.base.as_deref();
        let name = folder.file_name().and_then(|name| name.to_str());
        match name {
            _ if Some(folder) == base => RepoChoice::Base(folder.to_owned()),
            Some(name) if base.is_some() && folder.parent() == base => {
                RepoChoice::There(name.to_owned())
            }
            _ => RepoChoice::Elsewhere {
                folder: folder.to_owned(),
                lies_in: folder
                    .parent()
                    .map(|parent| paths::brief(&self.shown(parent), LONGEST_PARENT).into()),
            },
        }
    }

    fn choice(&self) -> RepoChoice {
        let folder = self.draft.folder();
        folder.map_or(RepoChoice::None, |folder| self.choice_at(folder))
    }

    fn carried(&self) -> Option<Choices> {
        let is_known = self.held.is_some() || self.draft.harness().is_some();
        is_known.then(|| Choices {
            folder: None,
            repo: self.repo().map(str::to_owned),
            ..self.choices()
        })
    }

    fn has_repo(&self, repo: &str) -> bool {
        self.repos.iter().any(|known| known == repo)
    }

    fn measure(&self, read_load: &ReadLoad, cx: &gpui::App) -> Task<Option<Load>> {
        match &self.link {
            Some(link) => {
                let reply = link.ask::<Load>(Ask::Load);
                cx.background_spawn(async move { reply.get().await.ok() })
            }
            None => {
                let read_load = read_load.clone();
                cx.background_spawn(async move { read_load().ok() })
            }
        }
    }

    fn room_for(
        &self,
        meta: &ThreadMeta,
        is_chosen: bool,
        read_load: &ReadLoad,
        cx: &gpui::App,
    ) -> Task<Option<Option<Load>>> {
        let repo = meta.repo.clone().filter(|_| !is_chosen);
        let folder = (meta.wants_worktree && !is_chosen).then(|| meta.working_dir.clone());
        let load = self.measure(read_load, cx);
        match &self.link {
            Some(link) => {
                let repos = repo.map(|repo| {
                    let base = self.base.clone();
                    let listed = base.map(|base| link.ask::<Vec<String>>(Ask::Folders(base)));
                    (repo, listed)
                });
                let source = folder.map(|folder| link.ask::<Option<Source>>(Ask::Source(folder)));
                cx.background_spawn(async move {
                    if let Some((repo, listed)) = repos {
                        listed?.get().await.ok()?.contains(&repo).then_some(())?;
                    }
                    if let Some(source) = source {
                        source.get().await.ok()??;
                    }
                    Some(load.await)
                })
            }
            None => {
                let base = self.base.clone();
                cx.background_spawn(async move {
                    if let Some(repo) = repo {
                        paths::visible_folders(&base?)
                            .contains(&repo)
                            .then_some(())?;
                    }
                    if let Some(folder) = folder {
                        Source::of(&folder).ok()?;
                    }
                    Some(load.await)
                })
            }
        }
    }
}

pub struct HomeView {
    site: Site,
    others: Vec<Site>,
    any: bool,
    read_load: ReadLoad,
    placing: Option<Placing>,
    measuring: Vec<Task<()>>,
    drafts: Drafts,
    page: Page,
    turning: Option<Turn>,
    keeping: Option<Task<()>>,
    input: Entity<MessageInput>,
    problem: Option<SharedString>,
    open_menu: Option<HomeMenu>,
    model_picker: ModelPicker,
    scores: Entity<KnownScores>,
    repo_search: ListSearch,
    greeting: &'static str,
    greeting_turn: usize,
    looking: Option<Task<()>>,
    waiting: Option<Message>,
    starting: Option<SharedString>,
    copying: Option<Cancel>,
    repositories_here: Vec<String>,
    listing: Vec<Task<()>>,
    _subscriptions: [Subscription; 5],
}

impl EventEmitter<HomeEvent> for HomeView {}

impl HomeView {
    pub fn new(
        here: ThisMac,
        drafts: Drafts,
        dictation: Entity<Dictation>,
        known: Entity<KnownChats>,
        scores: Entity<KnownScores>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let ThisMac {
            draft,
            base,
            own_folders,
            read_load,
        } = here;
        let input = cx.new(|cx| MessageInput::new("Ask anything", 2, dictation, known, window, cx));
        let submitted = cx.subscribe_in(
            &input,
            window,
            |this, _, event: &MessageInputEvent, window, cx| match event {
                MessageInputEvent::Submitted(message, _) => this.start(message.clone(), cx),
                MessageInputEvent::Changed => this.keep_soon(cx),
                MessageInputEvent::DictationOver => {
                    if let Some(turn) = this.turning.take() {
                        this.turn(turn, window, cx);
                    }
                }
            },
        );
        let quitting = cx.on_app_quit(|this, cx| {
            this.keep(cx);
            async {}
        });
        let scored = cx.observe(&scores, |_, _, cx| cx.notify());
        let model_picker = ModelPicker::new(window, cx);
        let searched = cx.subscribe_in(
            model_picker.input(),
            window,
            |this, _, event: &LineInputEvent, window, cx| this.search_models(event, window, cx),
        );
        let repo_search = ListSearch::new("Search repos", window, cx);
        let repo_searched = cx.subscribe_in(
            repo_search.input(),
            window,
            |this, _, event: &LineInputEvent, window, cx| this.search_repos(event, window, cx),
        );
        let mut home = Self {
            site: Site {
                machine: None,
                link: None,
                home: None,
                waiting: None,
                draft,
                held: None,
                base,
                own_folders: Some(own_folders),
                repos: Vec::new(),
                bringing: None,
                load: None,
                is_measuring: false,
            },
            others: Vec::new(),
            any: false,
            read_load,
            placing: None,
            measuring: Vec::new(),
            drafts,
            page: Page::blank(),
            turning: None,
            keeping: None,
            starting: None,
            copying: None,
            repositories_here: Vec::new(),
            listing: Vec::new(),
            input,
            problem: None,
            open_menu: None,
            model_picker,
            scores,
            repo_search,
            greeting: "",
            greeting_turn: greeting::first_turn(),
            looking: None,
            waiting: None,
            _subscriptions: [submitted, searched, repo_searched, quitting, scored],
        };
        home.refresh(cx);
        home
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        self.list_repos(cx);
        self.greeting = greeting::quip(greeting::local_hour(), self.greeting_turn);
        self.greeting_turn = self.greeting_turn.wrapping_add(1);
        self.look_for_a_repository(cx);
    }

    fn list_repos(&mut self, cx: &mut Context<Self>) {
        self.list_repositories_here();
        self.listing.clear();
        let listed: Vec<Option<String>> = match self.any {
            true => self.sites().map(|site| site.machine.clone()).collect(),
            false => vec![self.site.machine.clone()],
        };
        for machine in listed {
            self.list_repos_of(machine, cx);
        }
    }

    fn list_repos_of(&mut self, asked: Option<String>, cx: &mut Context<Self>) {
        let Some(site) = self.site_of(asked.as_deref()) else {
            return;
        };
        let Some(link) = site.link.clone() else {
            let base = site.base.as_deref();
            site.repos = base.map(paths::visible_folders).unwrap_or_default();
            site.draft.drop_folders_unless(Path::is_dir);
            return;
        };
        if site.waiting.is_some() {
            return;
        }
        let Some(base) = site.base.clone() else {
            return;
        };
        let reply = link.ask::<Vec<String>>(Ask::Folders(base.clone()));
        self.listing.push(cx.spawn(async move |this, cx| {
            let Ok(repos) = reply.get().await else {
                return;
            };
            this.update(cx, |this, cx| {
                if let Some(site) = this.site_of(asked.as_deref()) {
                    site.draft.drop_folders_not_in(&base, &repos);
                    site.repos = repos;
                    cx.notify();
                }
            })
            .ok();
        }));
    }

    fn look_for_a_repository(&mut self, cx: &mut Context<Self>) {
        let folder = self.site.draft.folder().map(Path::to_owned);
        let link = self.site.link.clone();
        if link.is_some() && self.site.waiting.is_some() {
            self.looking = None;
            return;
        }
        let looked = cx.background_spawn(async move {
            let folder = folder?;
            match link {
                None => Source::of(&folder).ok(),
                Some(link) => {
                    let reply = link.ask::<Option<Source>>(Ask::Source(folder));
                    reply.get().await.ok().flatten()
                }
            }
        });
        self.looking = Some(cx.spawn(async move |this, cx| {
            let source = looked.await;
            this.update(cx, |this, cx| {
                this.looking = None;
                this.site.draft.set_source(source);
                if let Some(message) = this.waiting.take() {
                    this.start(message, cx);
                }
                cx.notify();
            })
            .ok();
        }));
    }

    pub fn still_asks(&self) -> Option<String> {
        let draft = &self.site.draft;
        let is_full = draft.offers_permission_modes()
            && draft.permission_mode() == PermissionMode::FullAccess;
        let harness = draft.harness().filter(|_| is_full)?;
        harness.full_access_still_asks().map(str::to_owned)
    }

    pub fn focus_input(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |input, cx| input.focus(window, cx));
    }

    fn keep_soon(&mut self, cx: &mut Context<Self>) {
        if self.keeping.is_some() {
            return;
        }
        self.keeping = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(KEEP_AFTER).await;
            this.update(cx, |this, cx| this.keep(cx)).ok();
        }));
    }

    fn keep(&mut self, cx: &mut Context<Self>) -> bool {
        self.keeping = None;
        let message = self.input.read(cx).message(cx);
        let choices = Choices {
            any_machine: self.any,
            ..self.site.choices()
        };
        let kept = self.drafts.keep(&self.page.id, &message, choices);
        match kept {
            Ok(changed) => {
                if changed && self.page.is_listed {
                    cx.emit(HomeEvent::DraftsChanged);
                }
                true
            }
            Err(error) => {
                self.problem = Some(format!("Could not keep this draft: {error:#}").into());
                cx.notify();
                false
            }
        }
    }

    pub fn turn(&mut self, turn: Turn, window: &mut Window, cx: &mut Context<Self>) {
        if self.waiting.is_some() || self.starting.is_some() {
            return;
        }
        if matches!(&turn, Turn::ToDraft(id, _) if *id == self.page.id) {
            self.turning = None;
            return;
        }
        if self.input.read(cx).is_hearing() {
            self.turning = Some(turn);
            self.input.update(cx, |input, cx| input.leave_dictation(cx));
            return;
        }
        if !self.keep(cx) {
            return;
        }
        let was_blank = self.input.read(cx).message(cx).is_blank();
        match turn {
            Turn::ToBlank(mode) if was_blank && !self.page.is_listed => {
                for site in self.sites() {
                    site.draft.reset_permission_mode(mode);
                }
            }
            Turn::ToBlank(mode) => {
                self.empty(window, cx);
                self.start_over(mode);
                self.look_for_a_repository(cx);
            }
            Turn::ToDraft(id, mode) => {
                let Some(reopened) = self.drafts.reopen(&id) else {
                    return;
                };
                self.empty(window, cx);
                self.page = Page {
                    id,
                    is_listed: true,
                };
                self.start_over(mode);
                let machine = reopened.choices.machine.clone();
                let is_known = self.go_to(machine.as_deref(), cx) || self.go_to(None, cx);
                debug_assert!(is_known, "this Mac is always there");
                let moved = (self.site.machine != machine)
                    .then_some(machine)
                    .flatten()
                    .map(|name| format!("{name} was removed, so this draft is now for this Mac."));
                self.any = reopened.choices.any_machine && !self.others.is_empty();
                let brings = reopened.choices.brings.clone().filter(|_| !self.any);
                self.site.restore(reopened.choices);
                self.keep_to_a_connected_machine(cx);
                if let Some(repo) = brings {
                    self.bring(repo, true, cx);
                }
                self.list_repos(cx);
                self.look_for_a_repository(cx);
                self.input.update(cx, |input, cx| {
                    input.put_back(reopened.message, window, cx);
                });
                self.problem = reopened.problem.or(moved).map(Into::into);
            }
        }
        cx.emit(HomeEvent::DraftsChanged);
        cx.notify();
    }

    fn start_over(&mut self, mode: PermissionMode) {
        for site in self.sites() {
            site.start_over(mode);
        }
    }

    fn empty(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |input, cx| input.clear(window, cx));
        self.keeping = None;
        self.problem = None;
        self.open_menu = None;
        self.page = Page::blank();
    }

    pub fn discard(
        &mut self,
        id: &ThreadId,
        mode: PermissionMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<()> {
        self.drafts.discard(id)?;
        if *id == self.page.id {
            self.empty(window, cx);
            self.start_over(mode);
        }
        cx.emit(HomeEvent::DraftsChanged);
        cx.notify();
        Ok(())
    }

    pub fn listed_drafts(&self) -> impl Iterator<Item = &Unsent> {
        self.drafts
            .iter()
            .filter(|unsent| self.page.is_listed || unsent.id != self.page.id)
    }

    pub fn written_page(&self, cx: &App) -> Option<&ThreadId> {
        let input = self.input.read(cx);
        let is_written = input.is_hearing() || !input.message(cx).is_blank();
        is_written.then_some(&self.page.id)
    }

    pub fn has_page(&self, id: &ThreadId) -> bool {
        *id == self.page.id || self.drafts.get(id).is_some()
    }

    pub fn open_draft(&self) -> Option<&ThreadId> {
        self.page.is_listed.then_some(&self.page.id)
    }

    fn start(&mut self, message: Message, cx: &mut Context<Self>) {
        if self.starting.is_some() {
            return;
        }
        if let Some(waiting) = self.site.waiting.clone().filter(|_| !self.any) {
            self.failed(waiting, cx);
            return;
        }
        self.turning = None;
        let is_looking = self.looking.is_some() && self.site.draft.may_want_worktree();
        if is_looking || self.site.is_looking_for_copy() {
            self.waiting = Some(message);
            return;
        }
        let Some(own_folders) = self.site.own_folders.clone() else {
            let problem = format!(
                "{} has not said where its home folder is.",
                self.site.label()
            );
            self.failed(problem.into(), cx);
            return;
        };
        let Some(mut meta) = self.site.draft.start(&own_folders) else {
            self.failed("No harness is available to chat with.".into(), cx);
            return;
        };
        meta.machine = self.site.machine.clone();
        if self.any {
            return self.find_room(&meta, message, cx);
        }
        cx.emit(HomeEvent::Started {
            meta: Box::new(meta),
            message,
            bring: self.what_to_bring(),
        });
    }

    fn find_room(&mut self, chosen: &ThreadMeta, message: Message, cx: &mut Context<Self>) {
        let mut asking = Vec::new();
        let mentions_a_chat = message.chats().next().is_some();
        let from = self.site.base.as_deref();
        for site in std::iter::once(&self.site).chain(&self.others) {
            let is_chosen = site.machine == chosen.machine;
            let meta = match is_chosen {
                true => Some(chosen.clone()),
                false if mentions_a_chat => None,
                false => site.own_folders.as_deref().and_then(|own_folders| {
                    let base = site.base.as_deref();
                    site.draft.start_as(chosen, from, base, own_folders).ok()
                }),
            };
            let Some(mut meta) = meta.filter(|_| site.waiting.is_none()) else {
                continue;
            };
            meta.machine = site.machine.clone();
            let room = site.room_for(&meta, is_chosen, &self.read_load, cx);
            asking.push(cx.spawn(async move |this, cx| {
                let room = room.await;
                this.update(cx, |this, cx| this.heard_of_room(meta, room, cx))
                    .ok();
            }));
        }
        let deadline = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(ROOM_IS_KNOWN_WITHIN).await;
            this.update(cx, |this, cx| this.hand_over(cx)).ok();
        });
        let nobody_is_asked = asking.is_empty();
        self.starting(LOOKING_FOR_ROOM.into(), cx);
        self.placing = Some(Placing {
            message,
            awaited: asking.len(),
            candidates: Vec::new(),
            _asking: asking,
            _deadline: deadline,
        });
        if nobody_is_asked {
            self.hand_over(cx);
        }
    }

    fn heard_of_room(
        &mut self,
        meta: ThreadMeta,
        room: Option<Option<Load>>,
        cx: &mut Context<Self>,
    ) {
        let Some(placing) = &mut self.placing else {
            return;
        };
        placing.awaited -= 1;
        if let Some(load) = room {
            placing.candidates.push(Candidate { meta, load });
        }
        if placing.awaited == 0 {
            self.hand_over(cx);
        }
    }

    fn hand_over(&mut self, cx: &mut Context<Self>) {
        let Some(placing) = self.placing.take() else {
            return;
        };
        let Placing {
            message,
            mut candidates,
            ..
        } = placing;
        if candidates.is_empty() {
            return self.failed(NO_ROOM_FOUND.into(), cx);
        }
        candidates.sort_by(|one, other| one.meta.machine.cmp(&other.meta.machine));
        cx.emit(HomeEvent::RoomFound {
            candidates,
            message,
        });
    }

    fn toggle_worktree(&mut self, cx: &mut Context<Self>) {
        self.site
            .draft
            .set_new_worktree(!self.site.draft.wants_worktree());
        self.keep_soon(cx);
        self.problem = None;
        self.look_for_a_repository(cx);
        cx.notify();
    }

    fn place(&self) -> SharedString {
        if let Some(waiting) = &self.site.waiting {
            return waiting.clone();
        }
        if let Some(place) = self.site.place_of_copy() {
            return place.into();
        }
        match self.site.draft.source() {
            Some(source) if self.site.draft.wants_worktree() => {
                let left_behind = match source.has_changes() {
                    true => ", without the uncommitted changes",
                    false => "",
                };
                format!("{NEW_WORKTREE} from {}{left_behind}", source.starts_from()).into()
            }
            _ => self.site.place().into(),
        }
    }

    pub fn starting(&mut self, on: SharedString, cx: &mut Context<Self>) {
        self.problem = None;
        self.starting = Some(on);
        cx.notify();
    }

    pub fn started(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.starting = None;
        self.copying = None;
        if let Some(repo) = &mut self.site.bringing {
            repo.is_wanted = false;
        }
        let discarded = self.drafts.discard(&self.page.id);
        self.empty(window, cx);
        self.site.draft.set_new_worktree(false);
        if let Err(error) = discarded {
            self.problem = Some(format!("Could not remove the draft: {error:#}").into());
        }
        cx.emit(HomeEvent::DraftsChanged);
        cx.notify();
    }

    pub fn failed(&mut self, problem: SharedString, cx: &mut Context<Self>) {
        self.starting = None;
        self.copying = None;
        self.problem = Some(problem);
        cx.notify();
    }

    pub fn select_harness(&mut self, harness: &HarnessId, cx: &mut Context<Self>) {
        for site in self.sites() {
            site.draft.select_harness(harness);
        }
        cx.notify();
    }

    fn sites(&mut self) -> impl Iterator<Item = &mut Site> {
        std::iter::once(&mut self.site).chain(&mut self.others)
    }

    fn site_of(&mut self, machine: Option<&str>) -> Option<&mut Site> {
        self.sites().find(|site| site.machine.as_deref() == machine)
    }

    pub fn add_machine(
        &mut self,
        name: &str,
        link: Link,
        draft: Draft,
        base: PathBuf,
        waiting: Option<SharedString>,
        cx: &mut Context<Self>,
    ) {
        self.others.push(Site {
            machine: Some(name.to_owned()),
            link: Some(link),
            home: None,
            waiting,
            draft,
            held: None,
            base: Some(base),
            own_folders: None,
            repos: Vec::new(),
            bringing: None,
            load: None,
            is_measuring: false,
        });
        cx.notify();
    }

    pub fn remove_machine(&mut self, name: &str, cx: &mut Context<Self>) {
        if self.site.machine.as_deref() == Some(name) {
            self.move_to(None, cx);
            self.close_menu(cx);
        }
        self.others
            .retain(|site| site.machine.as_deref() != Some(name));
        self.any &= !self.others.is_empty();
        cx.notify();
    }

    pub fn machine_ready(
        &mut self,
        name: &str,
        draft: Draft,
        base: PathBuf,
        home: PathBuf,
        cx: &mut Context<Self>,
    ) {
        let Some(site) = self.site_of(Some(name)) else {
            return;
        };
        let names = |draft: &Draft| {
            draft
                .harnesses()
                .map(|known| known.id())
                .collect::<Vec<_>>()
        };
        site.base = Some(base);
        site.own_folders = Some(paths::chat_folders_in(&home));
        site.home = Some(home);
        if names(&site.draft) != names(&draft) {
            let chosen = site.held.take().or_else(|| {
                let has_harness = site.draft.harness().is_some();
                has_harness.then(|| site.draft.choices())
            });
            site.draft = draft;
            if let Some(chosen) = chosen {
                site.restore(chosen);
            }
        }
        cx.notify();
    }

    pub fn machine_waits(
        &mut self,
        name: &str,
        waiting: Option<SharedString>,
        cx: &mut Context<Self>,
    ) {
        let Some(site) = self.site_of(Some(name)) else {
            return;
        };
        let is_reached = waiting.is_none();
        site.waiting = waiting;
        site.load = None;
        site.is_measuring = false;
        let is_shown = self.site.machine.as_deref() == Some(name);
        if is_shown && is_reached {
            self.problem = None;
            self.list_repos(cx);
            self.look_for_a_repository(cx);
            self.look_for_the_copy(cx);
        } else if is_shown {
            self.keep_to_a_connected_machine(cx);
        } else if self.any && is_reached {
            self.list_repos_of(Some(name.to_owned()), cx);
        }
        cx.notify();
    }

    pub fn begin_on(&mut self, name: Option<&str>, cx: &mut Context<Self>) {
        if self.go_to(name, cx) {
            self.list_repos(cx);
            self.look_for_a_repository(cx);
            cx.notify();
        }
    }

    pub fn select_machine(&mut self, name: Option<&str>, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.any) {
            self.keep_soon(cx);
        }
        self.move_to(name, cx);
        self.close_menu(cx);
    }

    pub fn select_any_machine(&mut self, cx: &mut Context<Self>) {
        if !self.any && !self.others.is_empty() {
            let along = self.repo_to_take_along();
            self.any = true;
            self.problem = None;
            self.keep_soon(cx);
            self.keep_to_a_connected_machine(cx);
            self.copy_nothing(along, cx);
            self.list_repos(cx);
        }
        self.close_menu(cx);
    }

    fn move_to(&mut self, name: Option<&str>, cx: &mut Context<Self>) {
        let along = self.repo_to_take_along();
        if self.site.machine.as_deref() != name && self.go_to(name, cx) {
            self.problem = None;
            self.keep_soon(cx);
            self.list_repos(cx);
            match along {
                Some(repo) => self.take_repo_along(repo, cx),
                None => self.offer_from_here(cx),
            }
            self.look_for_a_repository(cx);
        }
    }

    fn move_with_choices(&mut self, name: Option<&str>, cx: &mut Context<Self>) {
        let carried = self.site.carried();
        if self.site.machine.as_deref() != name && self.go_to(name, cx) {
            if let Some(choices) = carried {
                self.site.restore(choices);
            }
            self.problem = None;
            self.keep_soon(cx);
            self.list_repos(cx);
            self.look_for_a_repository(cx);
        }
    }

    fn keep_to_a_connected_machine(&mut self, cx: &mut Context<Self>) {
        if self.any && self.site.waiting.is_some() {
            self.move_with_choices(None, cx);
        }
    }

    fn why_not_on(&self, site: &Site) -> Option<SharedString> {
        if !self.any || site.machine == self.site.machine {
            return None;
        }
        let chosen = self.site.draft.start(self.site.own_folders.as_deref()?)?;
        let (from, base) = (self.site.base.as_deref(), site.base.as_deref());
        let started = site
            .draft
            .start_as(&chosen, from, base, site.own_folders.as_deref()?);
        let missing = match started.err() {
            Some(Lacks::Harness) => self.site.draft.harness()?.name().to_owned(),
            Some(Lacks::Model) => self.site.draft.model()?.name.clone(),
            Some(Lacks::PermissionMode) => "This permission mode".to_owned(),
            Some(Lacks::Repo) => chosen.repo?,
            None => chosen.repo.filter(|repo| !site.has_repo(repo))?,
        };
        Some(format!("{missing} is not there.").into())
    }

    fn measure(&mut self, cx: &mut Context<Self>) {
        self.measuring.clear();
        for site in std::iter::once(&mut self.site).chain(&mut self.others) {
            site.is_measuring = site.waiting.is_none();
            if !site.is_measuring {
                continue;
            }
            let machine = site.machine.clone();
            let measured = site.measure(&self.read_load, cx);
            self.measuring.push(cx.spawn(async move |this, cx| {
                let load = measured.await;
                this.update(cx, |this, cx| {
                    if let Some(site) = this.site_of(machine.as_deref()) {
                        site.load = load;
                        site.is_measuring = false;
                        cx.notify();
                    }
                })
                .ok();
            }));
        }
    }

    pub(crate) fn open_machines(&mut self, cx: &mut Context<Self>) {
        self.toggle_menu(HomeMenu::Machine, cx);
        if self.open_menu == Some(HomeMenu::Machine) {
            self.measure(cx);
        }
    }

    fn go_to(&mut self, name: Option<&str>, cx: &mut Context<Self>) -> bool {
        if self.site.machine.as_deref() == name {
            return true;
        }
        let mut others = self.others.iter();
        let Some(index) = others.position(|site| site.machine.as_deref() == name) else {
            return false;
        };
        std::mem::swap(&mut self.site, &mut self.others[index]);
        self.others.sort_by_key(|site| site.machine.is_some());
        let machine = self.site.machine.clone();
        self.input
            .update(cx, |input, cx| input.set_machine(machine, cx));
        true
    }

    fn render_machine_picker(&self, window: &Window, cx: &mut Context<Self>) -> Option<Div> {
        if self.others.is_empty() {
            return None;
        }
        let open = self.open_menu == Some(HomeMenu::Machine);
        let label = match self.any {
            true => ANY_MACHINE.into(),
            false => self.site.label(),
        };
        let trigger = composer::picker(
            "machine",
            "Machine",
            None::<Div>,
            label,
            None,
            theme::text(),
        )
        .on_click(cx.listener(|this, _, _, cx| this.open_machines(cx)));
        let wrapper = div().relative().child(trigger);
        Some(wrapper.when(open, |wrapper| {
            let mut sites: Vec<&Site> = std::iter::once(&self.site).chain(&self.others).collect();
            sites.sort_by_key(|site| site.machine.clone());
            let names: Vec<Option<String>> =
                sites.iter().map(|site| site.machine.clone()).collect();
            let any = Choice::new(ANY_MACHINE)
                .description(ANY_MACHINE_MEANS)
                .selected(self.any);
            let machines = sites.iter().map(|site| {
                let is_shown = !self.any && site.machine == self.site.machine;
                let row = Choice::new(site.label()).selected(is_shown);
                let said = site.waiting.clone();
                let said = said.or_else(|| self.why_not_on(site));
                let said = said.or_else(|| site.load.map(|load| load.describe().into()));
                match said.or_else(|| site.is_measuring.then(|| MEASURING.into())) {
                    Some(said) => row.description(said),
                    None => row,
                }
            });
            let rows = std::iter::once(any)
                .chain(machines)
                .chain([Choice::new(ADD_MACHINE)])
                .collect();
            let pick = cx.listener(move |this, index: &usize, window, cx| {
                match index.checked_sub(1).map(|index| names.get(index)) {
                    None => this.select_any_machine(cx),
                    Some(Some(name)) => this.select_machine(name.as_deref(), cx),
                    Some(None) => {
                        this.close_menu(cx);
                        cx.emit(HomeEvent::MachineWanted);
                        return;
                    }
                }
                this.focus_input(window, cx);
            });
            let dismiss = cx.listener(|this, _, _, cx| this.close_menu(cx));
            let list = menu("Machine", Some("Machine"), rows, pick);
            wrapper.child(popup(Placement::AboveRight, list, window, dismiss))
        }))
    }

    #[cfg(test)]
    pub(crate) fn is_waiting_for(&self, machine: &str) -> Option<bool> {
        let mut sites = std::iter::once(&self.site).chain(&self.others);
        let site = sites.find(|site| site.machine.as_deref() == Some(machine))?;
        Some(site.waiting.is_some())
    }

    fn toggle_menu(&mut self, menu: HomeMenu, cx: &mut Context<Self>) {
        self.open_menu = match self.open_menu {
            Some(open) if open == menu => None,
            _ => Some(menu),
        };
        cx.notify();
    }

    fn close_menu(&mut self, cx: &mut Context<Self>) {
        self.open_menu = None;
        self.model_picker.close();
        cx.notify();
    }

    pub fn set_models(
        &mut self,
        machine: Option<&str>,
        harness: &HarnessId,
        models: Vec<Model>,
        cx: &mut Context<Self>,
    ) {
        if let Some(site) = self.site_of(machine) {
            site.draft.set_models(harness, models);
        }
        cx.notify();
    }

    fn select_repo(&mut self, choice: RepoChoice, cx: &mut Context<Self>) {
        match choice {
            RepoChoice::OnlyHere(repo) => {
                self.site.draft.select_folder(None);
                self.bring(repo, true, cx);
            }
            RepoChoice::There(repo) => {
                self.go_where_it_is(&repo, cx);
                self.site.select_repo(Some(repo));
                self.offer_from_here(cx);
            }
            RepoChoice::Base(folder) | RepoChoice::Elsewhere { folder, .. } => {
                self.site.draft.select_folder(Some(folder));
                self.site.bringing = None;
            }
            RepoChoice::None => {
                self.site.draft.select_folder(None);
                self.site.bringing = None;
            }
            RepoChoice::Other => return,
        }
        self.keep_soon(cx);
        self.problem = None;
        self.look_for_a_repository(cx);
        self.close_menu(cx);
    }

    fn choose_repo(&mut self, choice: RepoChoice, window: &mut Window, cx: &mut Context<Self>) {
        if choice == RepoChoice::Other {
            return self.choose_folder(window, cx);
        }
        self.select_repo(choice, cx);
        self.focus_input(window, cx);
    }

    fn choose_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_repos(window, cx);
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Choose".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(chosen) = chosen.await else {
                return;
            };
            this.update_in(cx, |this, window, cx| match chosen {
                Ok(Some(folders)) if this.site.machine.is_none() => {
                    if let Some(folder) = folders.into_iter().next() {
                        let choice = this.site.choice_at(&folder);
                        this.select_repo(choice, cx);
                        this.focus_input(window, cx);
                    }
                }
                Ok(_) => {}
                Err(error) => {
                    this.problem = Some(format!("{error:#}").into());
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    fn go_where_it_is(&mut self, repo: &str, cx: &mut Context<Self>) {
        if !self.any || self.site.has_repo(repo) {
            return;
        }
        let mut having = self.others.iter().filter(|site| site.has_repo(repo));
        let having = having
            .find(|site| site.waiting.is_none())
            .map(|site| site.machine.clone());
        if let Some(machine) = having {
            self.move_with_choices(machine.as_deref(), cx);
        }
    }

    fn offered_repos(&self) -> Vec<String> {
        if !self.any {
            return self.site.repos.clone();
        }
        let sites = std::iter::once(&self.site).chain(&self.others);
        let connected = sites.filter(|site| site.waiting.is_none());
        let repos: BTreeSet<&String> = connected.flat_map(|site| &site.repos).collect();
        repos.into_iter().cloned().collect()
    }

    fn repo_choices(&self) -> Vec<RepoChoice> {
        let site = &self.site;
        let there: Vec<RepoChoice> = match self.any {
            true => {
                let repos = self.offered_repos().into_iter();
                repos.map(RepoChoice::There).collect()
            }
            false => {
                let folders = site.draft.folders(site.base.as_deref(), &site.repos);
                let folders = folders.iter();
                folders
                    .map(|folder| site.choice_at(folder.path()))
                    .collect()
            }
        };
        let only_here = self.only_here().into_iter().map(RepoChoice::OnlyHere);
        let other = (!self.any && site.machine.is_none()).then_some(RepoChoice::Other);
        std::iter::once(RepoChoice::None)
            .chain(there)
            .chain(only_here)
            .chain(other)
            .collect()
    }

    fn current_repo(&self) -> RepoChoice {
        match self.site.copied_repo() {
            Some(repo) => RepoChoice::OnlyHere(repo.to_owned()),
            None => self.site.choice(),
        }
    }

    fn open_repos(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.list_repos(cx);
        self.toggle_menu(HomeMenu::Repo, cx);
        self.repo_search.clear(window, cx);
        let current = self.current_repo();
        self.repo_search
            .rest_on(&self.repo_choices(), |choice| *choice == current);
        self.repo_search.focus(window, cx);
    }

    fn close_repos(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_menu(cx);
        self.focus_input(window, cx);
    }

    fn search_repos(
        &mut self,
        event: &LineInputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.repo_search.handle(event, &self.repo_choices()) {
            Some(Searched::Chose(choice)) => self.choose_repo(choice, window, cx),
            Some(Searched::Cancelled) => self.close_repos(window, cx),
            None => {}
        }
        cx.notify();
    }

    fn render_repo_picker(&self, window: &Window, cx: &mut Context<Self>) -> Option<Div> {
        let current = self.site.chosen_repo();
        if self.repo_choices().len() == 1 && current.is_none() {
            return None;
        }
        let (label, color) = match current {
            Some(repo) => (repo.to_owned(), theme::text()),
            None => (NO_REPO.to_owned(), theme::muted()),
        };
        let open = self.open_menu == Some(HomeMenu::Repo);
        let place = self.site.place();
        let trigger = composer::picker("repo", "Repo", None::<Div>, label, None, color)
            .flex_shrink(1.)
            .min_w_0()
            .when(!open, |trigger| trigger.hint(place))
            .on_click(cx.listener(|this, _, window, cx| this.open_repos(window, cx)));
        let wrapper = div().relative().flex().min_w_0().child(trigger);
        Some(wrapper.when(open, |wrapper| {
            let current = self.current_repo();
            let this = cx.entity();
            let choices = self.repo_choices();
            let rows =
                self.repo_search
                    .rows("repos", &choices, "No repos found", move |index, choice| {
                        let this = this.clone();
                        let picked = choice.clone();
                        let name = SharedString::from(choice.label());
                        let (spoken, detail) = match choice.means() {
                            Some(means) => (
                                format!("{name}, {means}").into(),
                                Some(div().text_color(theme::muted()).child(means)),
                            ),
                            None => (name.clone(), None),
                        };
                        let is_current = *choice == current;
                        search_menu::row(("repo", index), name, spoken, detail, None, is_current)
                            .on_click(move |_, window, cx| {
                                this.update(cx, |this, cx| {
                                    this.choose_repo(picked.clone(), window, cx);
                                });
                            })
                    });
            let height = offer(&self.site.draft, self.scores.read(cx).scores())
                .map_or(0., |offer| offer.menu_height())
                .max(search_menu::height_for(FEWEST_REPO_ROWS));
            let size = size(px(REPO_MENU_WIDTH), px(height));
            let list = search_menu::frame("repo-menu", "Repo", size)
                .child(self.repo_search.field())
                .child(search_menu::list("repo-list", "Repos", rows));
            let dismiss = cx.listener(|this, _, window, cx| this.close_repos(window, cx));
            wrapper.child(popup(Placement::AboveRight, list, window, dismiss))
        }))
    }

    fn render_model_picker(&self, window: &Window, cx: &mut Context<Self>) -> Option<Div> {
        Some(self.model_picker.render(
            &offer(&self.site.draft, self.scores.read(cx).scores())?,
            self.open_menu == Some(HomeMenu::Harness),
            window,
            cx.listener(|this, _, window, cx| this.open_models(window, cx)),
            cx.listener(|this, event: &ModelMenuEvent, window, cx| {
                this.handle_menu(event, window, cx)
            }),
            cx.listener(|this, _, window, cx| this.close_models(window, cx)),
        ))
    }

    pub(crate) fn open_models(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.toggle_menu(HomeMenu::Harness, cx);
        if let Some(offer) = offer(&self.site.draft, self.scores.read(cx).scores()) {
            self.model_picker.open(&offer, window, cx);
        }
    }

    fn close_models(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_menu(cx);
        self.focus_input(window, cx);
    }

    fn search_models(
        &mut self,
        event: &LineInputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(offer) = offer(&self.site.draft, self.scores.read(cx).scores()) else {
            return;
        };
        match self.model_picker.typed(event, &offer) {
            Some(Searched::Chose(change)) => {
                self.change_pick(change);
                self.keep_soon(cx);
                self.close_models(window, cx);
            }
            Some(Searched::Cancelled) => self.close_models(window, cx),
            None => {}
        }
        cx.notify();
    }

    fn handle_menu(&mut self, event: &ModelMenuEvent, window: &mut Window, cx: &mut Context<Self>) {
        let change = offer(&self.site.draft, self.scores.read(cx).scores())
            .and_then(|offer| self.model_picker.handle(event, &offer, window, cx));
        if let Some(change) = change {
            self.change_pick(change);
            self.keep_soon(cx);
        }
        cx.notify();
    }

    fn change_pick(&mut self, change: Change) {
        match change {
            Change::Model(harness, model) => {
                self.site.draft.select_model(&harness, model.as_deref())
            }
            Change::Effort(effort) => self.site.draft.select_effort(effort),
            Change::Toggle(toggle, on) => self.site.draft.set_toggle(&toggle, on),
        }
    }

    #[cfg(test)]
    pub(crate) fn offers_worktree(&self) -> bool {
        self.site.draft.source().is_some()
    }

    #[cfg(test)]
    pub(crate) fn wants_worktree(&self) -> bool {
        self.site.draft.wants_worktree()
    }

    #[cfg(test)]
    pub(crate) fn want_worktree(&mut self, cx: &mut Context<Self>) {
        self.toggle_worktree(cx);
    }

    #[cfg(test)]
    pub(crate) fn is_looking(&self) -> bool {
        self.looking.is_some()
    }

    #[cfg(test)]
    pub(crate) fn machine(&self) -> Option<&str> {
        self.site.machine.as_deref()
    }

    #[cfg(test)]
    pub(crate) fn is_for_any_machine(&self) -> bool {
        self.any
    }

    #[cfg(test)]
    pub(crate) fn is_starting(&self) -> bool {
        self.starting.is_some()
    }

    #[cfg(test)]
    pub(crate) fn knows_models_of(&self, machine: Option<&str>) -> bool {
        let mut sites = std::iter::once(&self.site).chain(&self.others);
        let site = sites.find(|site| site.machine.as_deref() == machine);
        site.is_some_and(|site| {
            site.draft
                .all_models()
                .values()
                .any(|models| !models.is_empty())
        })
    }

    #[cfg(test)]
    pub(crate) fn said_of(&self, machine: Option<&str>) -> Option<String> {
        let mut sites = std::iter::once(&self.site).chain(&self.others);
        let site = sites.find(|site| site.machine.as_deref() == machine)?;
        Some(self.why_not_on(site)?.to_string())
    }

    #[cfg(test)]
    pub(crate) fn offered(&self) -> Vec<String> {
        self.offered_repos()
    }

    #[cfg(test)]
    pub(crate) fn load_of(&self, machine: Option<&str>) -> Option<Load> {
        let mut sites = std::iter::once(&self.site).chain(&self.others);
        sites.find(|site| site.machine.as_deref() == machine)?.load
    }

    #[cfg(test)]
    pub(crate) fn repo(&self) -> Option<&str> {
        self.site.chosen_repo()
    }

    #[cfg(test)]
    pub(crate) fn place_shown(&self) -> SharedString {
        self.place()
    }

    #[cfg(test)]
    pub(crate) fn repos(&self) -> &[String] {
        &self.site.repos
    }

    #[cfg(test)]
    pub(crate) fn folder(&self) -> Option<&Path> {
        self.site.draft.folder()
    }

    #[cfg(test)]
    pub(crate) fn offered_rows(&self) -> Vec<(String, Option<String>)> {
        let choices = self.repo_choices().into_iter();
        choices
            .map(|choice| (choice.label(), choice.means().map(Into::into)))
            .collect()
    }

    #[cfg(test)]
    pub(crate) fn pick_folder(&mut self, folder: Option<&Path>, cx: &mut Context<Self>) {
        let choice = folder.map_or(RepoChoice::None, |folder| self.site.choice_at(folder));
        self.select_repo(choice, cx);
    }

    #[cfg(test)]
    pub(crate) fn pick_repo(&mut self, repo: Option<&str>, cx: &mut Context<Self>) {
        let choice = match repo {
            Some(repo) if self.only_here().iter().any(|here| here == repo) => {
                RepoChoice::OnlyHere(repo.to_owned())
            }
            Some(repo) => RepoChoice::There(repo.to_owned()),
            None => RepoChoice::None,
        };
        self.select_repo(choice, cx);
    }

    #[cfg(test)]
    pub(crate) fn open(&mut self, menu: Option<HomeMenu>, cx: &mut Context<Self>) {
        self.open_menu = menu;
        cx.notify();
    }

    #[cfg(test)]
    pub(crate) fn choose(
        &mut self,
        harness: &HarnessId,
        model: Option<&str>,
        effort: Option<polar_core::Effort>,
        cx: &mut Context<Self>,
    ) {
        self.site.draft.select_model(harness, model);
        if let Some(effort) = effort {
            self.site.draft.select_effort(effort);
        }
        cx.notify();
    }

    #[cfg(test)]
    pub(crate) fn switch_on(&mut self, toggle: &str, cx: &mut Context<Self>) {
        self.site.draft.set_toggle(toggle, true);
        cx.notify();
    }

    #[cfg(test)]
    pub(crate) fn effort(&self) -> Option<polar_core::Effort> {
        self.site.draft.effort()
    }

    #[cfg(test)]
    pub(crate) fn effort_drag(&self) -> Option<f32> {
        self.model_picker.effort_drag()
    }

    #[cfg(test)]
    pub(crate) fn model_names(&self) -> Vec<String> {
        let models = self.site.draft.all_models().values().flatten();
        models.map(|model| model.name.clone()).collect()
    }

    #[cfg(test)]
    pub(crate) fn model_id(&self) -> Option<String> {
        Some(self.site.draft.model()?.id.clone())
    }

    pub fn reset_permission_mode(&mut self, mode: PermissionMode, cx: &mut Context<Self>) {
        for site in self.sites() {
            site.draft.reset_permission_mode(mode);
        }
        cx.notify();
    }

    #[cfg(test)]
    pub(crate) fn permission_mode(&self) -> PermissionMode {
        self.site.draft.permission_mode()
    }

    pub(crate) fn harness_id(&self) -> Option<HarnessId> {
        let mut sites = std::iter::once(&self.site).chain(&self.others);
        let here = sites.find(|site| site.machine.is_none())?;
        Some(here.draft.harness()?.id())
    }

    #[cfg(test)]
    pub(crate) fn type_and_submit(
        &mut self,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.input.update(cx, |input, cx| {
            input.set_text(text, window, cx);
            input.submit(cx);
        });
    }

    pub(crate) fn input(&self) -> Entity<MessageInput> {
        self.input.clone()
    }

    #[cfg(test)]
    pub(crate) fn input_text(&self, cx: &gpui::App) -> String {
        self.input.read(cx).text(cx)
    }

    #[cfg(test)]
    pub(crate) fn problem(&self) -> Option<SharedString> {
        self.problem.clone()
    }
}

fn offer(draft: &Draft, scores: Rc<CodingScores>) -> Option<Offer<'_>> {
    let harness = draft.harness()?;
    Some(Offer {
        harnesses: draft.harnesses().map(RailItem::of).collect(),
        models: draft.all_models(),
        current: harness.id(),
        current_name: harness.name().to_owned(),
        is_off: false,
        pick: draft.pick().clone(),
        scores,
    })
}

impl Render for HomeView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let machine = self.render_machine_picker(window, cx);
        let repo = self.render_repo_picker(window, cx);
        let from_here = self.site.copy_choice().map(|on| {
            let hint = match on {
                true => "Start from the copy on the other machine",
                false => "Send the commits this Mac has and start from them",
            };
            div().px_1().child(
                switch("from-this-mac", FROM_THIS_MAC, on)
                    .hint(hint)
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_from_here(cx))),
            )
        });
        let is_brought = self.site.wanted_from_here().is_some();
        let offers_worktree = self.site.draft.source().is_some() && !is_brought;
        let new_worktree = offers_worktree.then(|| {
            let wanted = self.site.draft.wants_worktree();
            let hint = match wanted {
                true => "Start in the repo itself",
                false => "Start in a new worktree",
            };
            div().px_1().child(
                switch("new-worktree", NEW_WORKTREE, wanted)
                    .hint(hint)
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_worktree(cx))),
            )
        });
        let model = self.render_model_picker(window, cx);
        let action = round_button("send", Icon::ArrowUp, "Send", true).on_click(cx.listener(
            |this, _, _, cx| {
                this.input.update(cx, |input, cx| input.submit(cx));
            },
        ));
        let harness = self.site.draft.harness();
        let still_asks = harness
            .as_ref()
            .and_then(|harness| harness.full_access_still_asks());
        let permission_mode = self.site.draft.offers_permission_modes().then(|| {
            composer::permission_picker(
                composer::Permissions {
                    current: self.site.draft.permission_mode(),
                    choices: self.site.draft.permission_choices(),
                    still_asks,
                },
                self.open_menu == Some(HomeMenu::Permission),
                window,
                cx.listener(|this, _, _, cx| this.toggle_menu(HomeMenu::Permission, cx)),
                cx.listener(|this, mode: &PermissionMode, _, cx| {
                    this.site.draft.select_permission_mode(*mode);
                    this.keep_soon(cx);
                    this.close_menu(cx);
                }),
                cx.listener(|this, _, _, cx| this.close_menu(cx)),
            )
        });

        let heading = div()
            .flex()
            .flex_col()
            .items_center()
            .gap_2()
            .child(
                div()
                    .text_size(px(theme::GREETING_SIZE))
                    .line_height(relative(1.25))
                    .text_center()
                    .child(self.greeting),
            )
            .child(
                div()
                    .max_w_full()
                    .map(|place| match self.site.waiting {
                        Some(_) => place.text_center(),
                        None => place.truncate().font_family(theme::MONO_FONT),
                    })
                    .text_size(px(theme::LABEL_SIZE))
                    .text_color(theme::muted())
                    .child(self.place()),
            );

        let choices = div()
            .flex()
            .items_center()
            .gap_1()
            .justify_end()
            .children(machine)
            .children(repo)
            .children(from_here)
            .children(new_worktree)
            .children(model)
            .children(permission_mode);
        let still_asks = self.still_asks().map(|still_asks| {
            div()
                .px_2()
                .text_size(px(theme::SMALL_SIZE))
                .text_color(theme::muted())
                .text_right()
                .child(still_asks)
        });
        let problem = self.problem.clone().map(|problem| {
            div()
                .px_2()
                .text_size(px(theme::LABEL_SIZE))
                .text_color(theme::danger())
                .child(problem)
        });
        let starting = self.starting.clone().map(|starting| {
            div()
                .px_2()
                .text_size(px(theme::LABEL_SIZE))
                .text_color(theme::muted())
                .flex()
                .items_center()
                .gap_2()
                .child(starting)
                .children(self.copying.is_some().then(|| {
                    button("cancel-copy", "Cancel").on_click(cx.listener(|this, _, _, cx| {
                        if let Some(cancel) = this.copying.take() {
                            cancel.cancel();
                        }
                        cx.emit(HomeEvent::CopyCancelled);
                    }))
                }))
        });

        composer::drop_zone(div(), &self.input)
            .relative()
            .size_full()
            .overflow_hidden()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .pb(px(72.))
            .bg(theme::background())
            .child(polar_scene())
            .child(
                div()
                    .w_full()
                    .max_w(px(HOME_WIDTH + 48.))
                    .px_6()
                    .flex()
                    .flex_col()
                    .gap_6()
                    .child(heading)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(composer::frame(
                                &self.input,
                                vec![composer::Action::round(action)],
                                None,
                                window,
                                cx,
                            ))
                            .child(choices)
                            .children(still_asks)
                            .children(starting)
                            .children(problem),
                    ),
            )
    }
}
