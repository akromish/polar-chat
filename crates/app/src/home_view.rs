use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui::{
    Context, Div, Entity, EventEmitter, PathPromptOptions, SharedString, Subscription, Task,
    Window, div, prelude::*, px, relative, size,
};
use polar_core::{
    Choices, Draft, Drafts, Folder, HarnessId, Message, Model, PermissionMode, Query, Source,
    ThreadId, ThreadMeta, Unsent, paths,
};

use polar_remote::{Ask, Link};

use crate::chat_menu::KnownChats;
use crate::composer::{self, HOME_WIDTH};
use crate::dictation::Dictation;
use crate::greeting;
use crate::message_input::{MessageInput, MessageInputEvent};
use crate::model_menu::{Change, ModelMenuEvent, ModelPicker, Offer, RailItem};
use crate::search_menu::{self, ListSearch, Searchable, Searched};
use crate::theme;
use crate::ui::{
    Choice, Icon, LineInputEvent, Placement, menu, polar_scene, popup, round_button, switch,
};

const NO_REPO: &str = "No repo";
const NO_REPO_MEANS: &str = "A folder of its own";
const BASE_MEANS: &str = "The folder that holds them all";
const CHOOSE_FOLDER: &str = "Choose folder\u{2026}";
const THIS_MAC: &str = "This Mac";
const NEW_WORKTREE: &str = "New worktree";

const REPO_MENU_SIDE: f32 = 320.;

const LONGEST_PARENT: usize = 24;

pub(crate) const KEEP_AFTER: Duration = Duration::from_millis(500);

#[derive(Clone, PartialEq, Eq)]
enum RepoChoice {
    None,
    In {
        folder: PathBuf,
        means: Option<SharedString>,
    },
    Other,
}

impl RepoChoice {
    fn folder(&self) -> Option<&Path> {
        match self {
            Self::In { folder, .. } => Some(folder),
            Self::None | Self::Other => None,
        }
    }

    fn label(&self) -> String {
        match self {
            Self::None => NO_REPO.to_owned(),
            Self::In { folder, .. } => paths::file_name(folder),
            Self::Other => CHOOSE_FOLDER.to_owned(),
        }
    }

    fn means(&self) -> Option<SharedString> {
        match self {
            Self::None => Some(NO_REPO_MEANS.into()),
            Self::In { means, .. } => means.clone(),
            Self::Other => None,
        }
    }
}

impl Searchable for RepoChoice {
    fn matches(&self, query: &Query) -> bool {
        query.matches(&self.label())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HomeMenu {
    Machine,
    Repo,
    Harness,
    Permission,
}

pub struct Places {
    pub base: Option<PathBuf>,
    pub own_folders: PathBuf,
}

pub enum HomeEvent {
    Started {
        meta: Box<ThreadMeta>,
        message: Message,
    },
    DraftsChanged,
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
            ..choices.unwrap_or_else(|| self.draft.choices())
        }
    }

    fn restore(&mut self, choices: Choices) {
        self.held = self.draft.harness().is_none().then(|| choices.clone());
        self.draft.restore(choices, self.base.as_deref());
    }

    fn start_over(&mut self, mode: PermissionMode) {
        self.held = None;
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

    fn repo_choices(&self) -> Vec<RepoChoice> {
        let folders = self.draft.folders(self.base.as_deref(), &self.repos);
        let folders = folders.into_iter().map(|folder| {
            let means = match &folder {
                Folder::Base(_) => Some(BASE_MEANS.into()),
                Folder::InBase(_) => None,
                Folder::Elsewhere(path) => path
                    .parent()
                    .map(|parent| paths::brief(&self.shown(parent), LONGEST_PARENT).into()),
            };
            let folder = folder.path().to_owned();
            RepoChoice::In { folder, means }
        });
        let other = self.machine.is_none().then_some(RepoChoice::Other);
        std::iter::once(RepoChoice::None)
            .chain(folders)
            .chain(other)
            .collect()
    }
}

pub struct HomeView {
    site: Site,
    others: Vec<Site>,
    drafts: Drafts,
    page: Page,
    turning: Option<Turn>,
    keeping: Option<Task<()>>,
    input: Entity<MessageInput>,
    problem: Option<SharedString>,
    open_menu: Option<HomeMenu>,
    model_picker: ModelPicker,
    repo_search: ListSearch,
    greeting: &'static str,
    greeting_turn: usize,
    looking: Option<Task<()>>,
    waiting: Option<Message>,
    starting: Option<SharedString>,
    listing: Option<Task<()>>,
    _subscriptions: [Subscription; 4],
}

impl EventEmitter<HomeEvent> for HomeView {}

impl HomeView {
    pub fn new(
        draft: Draft,
        drafts: Drafts,
        places: Places,
        dictation: Entity<Dictation>,
        known: Entity<KnownChats>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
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
                base: places.base,
                own_folders: Some(places.own_folders),
                repos: Vec::new(),
            },
            others: Vec::new(),
            drafts,
            page: Page::blank(),
            turning: None,
            keeping: None,
            starting: None,
            listing: None,
            input,
            problem: None,
            open_menu: None,
            model_picker,
            repo_search,
            greeting: "",
            greeting_turn: greeting::first_turn(),
            looking: None,
            waiting: None,
            _subscriptions: [submitted, searched, repo_searched, quitting],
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
        let Some(link) = self.site.link.clone() else {
            let base = self.site.base.as_deref();
            self.site.repos = base.map(paths::visible_folders).unwrap_or_default();
            self.site.draft.drop_folders_unless(Path::is_dir);
            return;
        };
        let Some(base) = self.site.base.clone() else {
            return;
        };
        if self.site.waiting.is_some() {
            return;
        }
        let asked = self.site.machine.clone();
        let reply = link.ask::<Vec<String>>(Ask::Folders(base.clone()));
        self.listing = Some(cx.spawn(async move |this, cx| {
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
        let kept = self
            .drafts
            .keep(&self.page.id, &message, self.site.choices());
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
                self.site.restore(reopened.choices);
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

    pub fn open_draft(&self) -> Option<&ThreadId> {
        self.page.is_listed.then_some(&self.page.id)
    }

    fn start(&mut self, message: Message, cx: &mut Context<Self>) {
        if self.starting.is_some() {
            return;
        }
        if let Some(waiting) = self.site.waiting.clone() {
            self.failed(waiting, cx);
            return;
        }
        self.turning = None;
        if self.looking.is_some() && self.site.draft.may_want_worktree() {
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
        cx.emit(HomeEvent::Started {
            meta: Box::new(meta),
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

    pub(crate) fn place(&self) -> SharedString {
        if let Some(waiting) = &self.site.waiting {
            return waiting.clone();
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
        });
        cx.notify();
    }

    pub fn remove_machine(&mut self, name: &str, cx: &mut Context<Self>) {
        if self.site.machine.as_deref() == Some(name) {
            self.select_machine(None, cx);
        }
        self.others
            .retain(|site| site.machine.as_deref() != Some(name));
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
        site.waiting = waiting;
        if self.site.machine.as_deref() == Some(name) && self.site.waiting.is_none() {
            self.problem = None;
            self.list_repos(cx);
            self.look_for_a_repository(cx);
        }
        cx.notify();
    }

    pub fn select_machine(&mut self, name: Option<&str>, cx: &mut Context<Self>) {
        if self.site.machine.as_deref() != name && self.go_to(name, cx) {
            self.problem = None;
            self.keep_soon(cx);
            self.list_repos(cx);
            self.look_for_a_repository(cx);
        }
        self.close_menu(cx);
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
        let trigger = composer::picker(
            "machine",
            "Machine",
            None::<Div>,
            self.site.label(),
            None,
            theme::text(),
        )
        .on_click(cx.listener(|this, _, _, cx| this.toggle_menu(HomeMenu::Machine, cx)));
        let wrapper = div().relative().child(trigger);
        Some(wrapper.when(open, |wrapper| {
            let mut sites: Vec<&Site> = std::iter::once(&self.site).chain(&self.others).collect();
            sites.sort_by_key(|site| site.machine.clone());
            let names: Vec<Option<String>> =
                sites.iter().map(|site| site.machine.clone()).collect();
            let rows = sites
                .iter()
                .map(|site| {
                    let row = Choice::new(site.label()).selected(site.machine == self.site.machine);
                    match &site.waiting {
                        Some(waiting) => row.description(waiting.clone()),
                        None => row,
                    }
                })
                .collect();
            let pick = cx.listener(move |this, index: &usize, window, cx| {
                if let Some(name) = names.get(*index) {
                    this.select_machine(name.as_deref(), cx);
                    this.focus_input(window, cx);
                }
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

    fn select_repo(&mut self, folder: Option<PathBuf>, cx: &mut Context<Self>) {
        self.site.draft.select_folder(folder);
        self.keep_soon(cx);
        self.problem = None;
        self.look_for_a_repository(cx);
        self.close_menu(cx);
    }

    fn choose_repo(&mut self, choice: &RepoChoice, window: &mut Window, cx: &mut Context<Self>) {
        match choice {
            RepoChoice::Other => self.choose_folder(window, cx),
            RepoChoice::None | RepoChoice::In { .. } => {
                self.select_repo(choice.folder().map(Path::to_owned), cx);
                self.focus_input(window, cx);
            }
        }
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
                        this.select_repo(Some(folder), cx);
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

    fn open_repos(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.list_repos(cx);
        self.toggle_menu(HomeMenu::Repo, cx);
        self.repo_search.clear(window, cx);
        let current = self.site.draft.folder();
        let is_current =
            |choice: &RepoChoice| *choice != RepoChoice::Other && choice.folder() == current;
        self.repo_search
            .rest_on(&self.site.repo_choices(), is_current);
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
        match self.repo_search.handle(event, &self.site.repo_choices()) {
            Some(Searched::Chose(choice)) => self.choose_repo(&choice, window, cx),
            Some(Searched::Cancelled) => self.close_repos(window, cx),
            None => {}
        }
        cx.notify();
    }

    fn render_repo_picker(&self, window: &Window, cx: &mut Context<Self>) -> Option<Div> {
        let current = self.site.draft.folder().map(Path::to_owned);
        let choices = self.site.repo_choices();
        if choices.len() == 1 && current.is_none() {
            return None;
        }
        let (label, color) = match &current {
            Some(folder) => (paths::file_name(folder), theme::text()),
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
            let this = cx.entity();
            let rows =
                self.repo_search
                    .rows("repos", &choices, "No repos found", move |index, choice| {
                        let this = this.clone();
                        let picked = choice.clone();
                        let name = SharedString::from(choice.label());
                        let means = choice.means();
                        let spoken = match &means {
                            Some(means) => format!("{name}, {means}").into(),
                            None => name.clone(),
                        };
                        let detail =
                            means.map(|means| div().text_color(theme::muted()).child(means));
                        let is_current =
                            *choice != RepoChoice::Other && choice.folder() == current.as_deref();
                        search_menu::row(("repo", index), name, spoken, detail, is_current)
                            .on_click(move |_, window, cx| {
                                this.update(cx, |this, cx| {
                                    this.choose_repo(&picked, window, cx);
                                });
                            })
                    });
            let size = size(px(REPO_MENU_SIDE), px(REPO_MENU_SIDE));
            let list = search_menu::frame("repo-menu", "Repo", size)
                .child(self.repo_search.field())
                .child(search_menu::list("repo-list", "Repos", rows));
            let dismiss = cx.listener(|this, _, window, cx| this.close_repos(window, cx));
            wrapper.child(popup(Placement::AboveRight, list, window, dismiss))
        }))
    }

    fn render_model_picker(&self, window: &Window, cx: &mut Context<Self>) -> Option<Div> {
        Some(self.model_picker.render(
            &offer(&self.site.draft)?,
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
        if let Some(offer) = offer(&self.site.draft) {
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
        let Some(offer) = offer(&self.site.draft) else {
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
        let change = offer(&self.site.draft)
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
    pub(crate) fn repo(&self) -> Option<&str> {
        self.site.draft.folder()?.file_name()?.to_str()
    }

    #[cfg(test)]
    pub(crate) fn folder(&self) -> Option<&Path> {
        self.site.draft.folder()
    }

    #[cfg(test)]
    pub(crate) fn offered_repos(&self) -> Vec<(String, Option<String>)> {
        let choices = self.site.repo_choices().into_iter();
        choices
            .map(|choice| (choice.label(), choice.means().map(Into::into)))
            .collect()
    }

    #[cfg(test)]
    pub(crate) fn pick_folder(&mut self, folder: Option<&Path>, cx: &mut Context<Self>) {
        self.select_repo(folder.map(Path::to_owned), cx);
    }

    #[cfg(test)]
    pub(crate) fn repos(&self) -> &[String] {
        &self.site.repos
    }

    #[cfg(test)]
    pub(crate) fn pick_repo(&mut self, repo: Option<&str>, cx: &mut Context<Self>) {
        let folder = repo.and_then(|repo| Some(self.site.base.as_ref()?.join(repo)));
        self.select_repo(folder, cx);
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

fn offer(draft: &Draft) -> Option<Offer<'_>> {
    let harness = draft.harness()?;
    Some(Offer {
        harnesses: draft.harnesses().map(RailItem::of).collect(),
        models: draft.all_models(),
        current: harness.id(),
        current_name: harness.name().to_owned(),
        pick: draft.pick().clone(),
    })
}

impl Render for HomeView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let machine = self.render_machine_picker(window, cx);
        let repo = self.render_repo_picker(window, cx);
        let new_worktree = self.site.draft.source().is_some().then(|| {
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
        let permission_mode = self.site.draft.offers_permission_modes().then(|| {
            composer::permission_picker(
                self.site.draft.permission_mode(),
                self.site.draft.permission_choices(),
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
            .children(new_worktree)
            .children(model)
            .children(permission_mode);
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
                .child(starting)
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
                            .child(composer::frame(&self.input, [action], None, window, cx))
                            .child(choices)
                            .children(starting)
                            .children(problem),
                    ),
            )
    }
}
