use std::path::PathBuf;
use std::time::Duration;

use gpui::{
    Context, Div, Entity, EventEmitter, SharedString, Subscription, Task, Window, div, prelude::*,
    px, relative, size,
};
use polar_core::{
    Draft, Drafts, HarnessId, Message, Model, PermissionMode, Query, Source, ThreadId, ThreadMeta,
    Unsent, paths,
};

use crate::chat_menu::KnownChats;
use crate::composer::{self, HOME_WIDTH};
use crate::dictation::Dictation;
use crate::greeting;
use crate::message_input::{MessageInput, MessageInputEvent};
use crate::model_menu::{Change, ModelMenuEvent, ModelPicker, Offer, RailItem};
use crate::search_menu::{self, ListSearch, Searchable, Searched};
use crate::theme;
use crate::ui::{Icon, LineInputEvent, Placement, polar_scene, popup, round_button, switch};

const NO_REPO: &str = "No repo";
const NO_REPO_MEANS: &str = "The folder that holds them all";
const NEW_WORKTREE: &str = "New worktree";

const REPO_MENU_SIDE: f32 = 320.;

pub(crate) const KEEP_AFTER: Duration = Duration::from_millis(500);

#[derive(Clone, PartialEq, Eq)]
struct RepoChoice(Option<String>);

impl RepoChoice {
    fn label(&self) -> &str {
        self.0.as_deref().unwrap_or(NO_REPO)
    }
}

impl Searchable for RepoChoice {
    fn matches(&self, query: &Query) -> bool {
        query.matches(self.label())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HomeMenu {
    Repo,
    Harness,
    Permission,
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

pub struct HomeView {
    draft: Draft,
    drafts: Drafts,
    page: Page,
    turning: Option<Turn>,
    keeping: Option<Task<()>>,
    base: PathBuf,
    repos: Vec<String>,
    input: Entity<MessageInput>,
    problem: Option<SharedString>,
    open_menu: Option<HomeMenu>,
    model_picker: ModelPicker,
    repo_search: ListSearch,
    greeting: &'static str,
    greeting_turn: usize,
    looking: Option<Task<()>>,
    waiting: Option<Message>,
    _subscriptions: [Subscription; 4],
}

impl EventEmitter<HomeEvent> for HomeView {}

impl HomeView {
    pub fn new(
        draft: Draft,
        drafts: Drafts,
        base: PathBuf,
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
            draft,
            drafts,
            page: Page::blank(),
            turning: None,
            keeping: None,
            base,
            repos: Vec::new(),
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
        self.repos = paths::visible_folders(&self.base);
        self.draft.drop_repo_unless_in(&self.repos);
        self.greeting = greeting::quip(greeting::local_hour(), self.greeting_turn);
        self.greeting_turn = self.greeting_turn.wrapping_add(1);
        self.look_for_a_repository(cx);
    }

    fn look_for_a_repository(&mut self, cx: &mut Context<Self>) {
        let folder = self.draft.working_dir(&self.base);
        let looked = cx.background_spawn(async move { Source::of(&folder).ok() });
        self.looking = Some(cx.spawn(async move |this, cx| {
            let source = looked.await;
            this.update(cx, |this, cx| {
                this.looking = None;
                this.draft.set_source(source);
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
            .keep(&self.page.id, &message, self.draft.choices());
        match kept {
            Ok(changed) => {
                if changed && self.page.is_listed {
                    cx.emit(HomeEvent::DraftsChanged);
                }
                true
            }
            Err(error) => {
                self.failed(format!("Could not keep this draft: {error:#}").into(), cx);
                false
            }
        }
    }

    pub fn turn(&mut self, turn: Turn, window: &mut Window, cx: &mut Context<Self>) {
        if self.waiting.is_some() {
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
                self.draft.reset_permission_mode(mode);
            }
            Turn::ToBlank(mode) => {
                self.empty(window, cx);
                self.draft.start_over(mode);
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
                self.draft.start_over(mode);
                self.draft.restore(reopened.choices);
                self.repos = paths::visible_folders(&self.base);
                self.draft.drop_repo_unless_in(&self.repos);
                self.look_for_a_repository(cx);
                self.input.update(cx, |input, cx| {
                    input.put_back(reopened.message, window, cx);
                });
                self.problem = reopened.problem.map(Into::into);
            }
        }
        cx.emit(HomeEvent::DraftsChanged);
        cx.notify();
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
            self.draft.start_over(mode);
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
        self.turning = None;
        if self.looking.is_some() && self.draft.may_want_worktree() {
            self.waiting = Some(message);
            return;
        }
        let Some(meta) = self.draft.start(&self.base) else {
            self.failed("No harness is available to chat with.".into(), cx);
            return;
        };
        cx.emit(HomeEvent::Started {
            meta: Box::new(meta),
            message,
        });
    }

    fn toggle_worktree(&mut self, cx: &mut Context<Self>) {
        self.draft.set_new_worktree(!self.draft.wants_worktree());
        self.keep_soon(cx);
        self.problem = None;
        self.look_for_a_repository(cx);
        cx.notify();
    }

    fn place(&self) -> SharedString {
        match self.draft.source() {
            Some(source) if self.draft.wants_worktree() => {
                let left_behind = match source.has_changes() {
                    true => ", without the uncommitted changes",
                    false => "",
                };
                format!("{NEW_WORKTREE} from {}{left_behind}", source.starts_from()).into()
            }
            _ => paths::abbreviate_home(&self.draft.working_dir(&self.base)).into(),
        }
    }

    pub fn started(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let discarded = self.drafts.discard(&self.page.id);
        self.empty(window, cx);
        self.draft.set_new_worktree(false);
        if let Err(error) = discarded {
            self.problem = Some(format!("Could not remove the draft: {error:#}").into());
        }
        cx.emit(HomeEvent::DraftsChanged);
        cx.notify();
    }

    pub fn failed(&mut self, problem: SharedString, cx: &mut Context<Self>) {
        self.problem = Some(problem);
        cx.notify();
    }

    pub fn select_harness(&mut self, harness: &HarnessId, cx: &mut Context<Self>) {
        self.draft.select_harness(harness);
        cx.notify();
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

    pub fn set_models(&mut self, harness: &HarnessId, models: Vec<Model>, cx: &mut Context<Self>) {
        self.draft.set_models(harness, models);
        cx.notify();
    }

    fn select_repo(&mut self, repo: Option<String>, cx: &mut Context<Self>) {
        self.draft.select_repo(repo);
        self.keep_soon(cx);
        self.problem = None;
        self.look_for_a_repository(cx);
        self.close_menu(cx);
    }

    fn repo_choices(&self) -> Vec<RepoChoice> {
        std::iter::once(RepoChoice(None))
            .chain(
                self.repos
                    .iter()
                    .cloned()
                    .map(|repo| RepoChoice(Some(repo))),
            )
            .collect()
    }

    fn open_repos(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.repos = paths::visible_folders(&self.base);
        self.toggle_menu(HomeMenu::Repo, cx);
        self.repo_search.clear(window, cx);
        let current = RepoChoice(self.draft.repo().map(str::to_owned));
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
            Some(Searched::Chose(RepoChoice(repo))) => {
                self.select_repo(repo, cx);
                self.focus_input(window, cx);
            }
            Some(Searched::Cancelled) => self.close_repos(window, cx),
            None => {}
        }
        cx.notify();
    }

    fn render_repo_picker(&self, window: &Window, cx: &mut Context<Self>) -> Option<Div> {
        let current = self.draft.repo();
        if self.repos.is_empty() && current.is_none() {
            return None;
        }
        let (label, color) = match current {
            Some(repo) => (repo.to_owned(), theme::text()),
            None => (NO_REPO.to_owned(), theme::muted()),
        };
        let open = self.open_menu == Some(HomeMenu::Repo);
        let folder = paths::abbreviate_home(&self.draft.working_dir(&self.base));
        let trigger = composer::picker("repo", "Repo", None::<Div>, label, None, color)
            .flex_shrink(1.)
            .min_w_0()
            .when(!open, |trigger| trigger.hint(folder))
            .on_click(cx.listener(|this, _, window, cx| this.open_repos(window, cx)));
        let wrapper = div().relative().flex().min_w_0().child(trigger);
        Some(wrapper.when(open, |wrapper| {
            let current = RepoChoice(current.map(str::to_owned));
            let this = cx.entity();
            let choices = self.repo_choices();
            let rows =
                self.repo_search
                    .rows("repos", &choices, "No repos found", move |index, choice| {
                        let this = this.clone();
                        let picked = choice.clone();
                        let name = SharedString::from(choice.label().to_owned());
                        let (spoken, detail) = match choice.0 {
                            None => (
                                format!("{name}, {NO_REPO_MEANS}").into(),
                                Some(div().text_color(theme::muted()).child(NO_REPO_MEANS)),
                            ),
                            Some(_) => (name.clone(), None),
                        };
                        let is_current = *choice == current;
                        search_menu::row(("repo", index), name, spoken, detail, is_current)
                            .on_click(move |_, window, cx| {
                                this.update(cx, |this, cx| {
                                    this.select_repo(picked.0.clone(), cx);
                                    this.focus_input(window, cx);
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
            &offer(&self.draft)?,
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
        if let Some(offer) = offer(&self.draft) {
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
        let Some(offer) = offer(&self.draft) else {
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
        let change = offer(&self.draft)
            .and_then(|offer| self.model_picker.handle(event, &offer, window, cx));
        if let Some(change) = change {
            self.change_pick(change);
            self.keep_soon(cx);
        }
        cx.notify();
    }

    fn change_pick(&mut self, change: Change) {
        match change {
            Change::Model(harness, model) => self.draft.select_model(&harness, model.as_deref()),
            Change::Effort(effort) => self.draft.select_effort(effort),
            Change::Toggle(toggle, on) => self.draft.set_toggle(&toggle, on),
        }
    }

    #[cfg(test)]
    pub(crate) fn offers_worktree(&self) -> bool {
        self.draft.source().is_some()
    }

    #[cfg(test)]
    pub(crate) fn wants_worktree(&self) -> bool {
        self.draft.wants_worktree()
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
    pub(crate) fn repo(&self) -> Option<&str> {
        self.draft.repo()
    }

    #[cfg(test)]
    pub(crate) fn repos(&self) -> &[String] {
        &self.repos
    }

    #[cfg(test)]
    pub(crate) fn pick_repo(&mut self, repo: Option<&str>, cx: &mut Context<Self>) {
        self.select_repo(repo.map(str::to_owned), cx);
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
        self.draft.select_model(harness, model);
        if let Some(effort) = effort {
            self.draft.select_effort(effort);
        }
        cx.notify();
    }

    #[cfg(test)]
    pub(crate) fn switch_on(&mut self, toggle: &str, cx: &mut Context<Self>) {
        self.draft.set_toggle(toggle, true);
        cx.notify();
    }

    #[cfg(test)]
    pub(crate) fn effort(&self) -> Option<polar_core::Effort> {
        self.draft.effort()
    }

    #[cfg(test)]
    pub(crate) fn effort_drag(&self) -> Option<f32> {
        self.model_picker.effort_drag()
    }

    #[cfg(test)]
    pub(crate) fn model_id(&self) -> Option<String> {
        Some(self.draft.model()?.id.clone())
    }

    pub fn reset_permission_mode(&mut self, mode: PermissionMode, cx: &mut Context<Self>) {
        self.draft.reset_permission_mode(mode);
        cx.notify();
    }

    #[cfg(test)]
    pub(crate) fn permission_mode(&self) -> PermissionMode {
        self.draft.permission_mode()
    }

    pub(crate) fn harness_id(&self) -> Option<HarnessId> {
        Some(self.draft.harness()?.id())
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
        let repo = self.render_repo_picker(window, cx);
        let new_worktree = self.draft.source().is_some().then(|| {
            let wanted = self.draft.wants_worktree();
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
        let permission_mode = self.draft.offers_permission_modes().then(|| {
            composer::permission_picker(
                self.draft.permission_mode(),
                self.draft.permission_choices(),
                self.open_menu == Some(HomeMenu::Permission),
                window,
                cx.listener(|this, _, _, cx| this.toggle_menu(HomeMenu::Permission, cx)),
                cx.listener(|this, mode: &PermissionMode, _, cx| {
                    this.draft.select_permission_mode(*mode);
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
                    .truncate()
                    .font_family(theme::MONO_FONT)
                    .text_size(px(theme::LABEL_SIZE))
                    .text_color(theme::muted())
                    .child(self.place()),
            );

        let choices = div()
            .flex()
            .items_center()
            .gap_1()
            .justify_end()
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
                            .children(problem),
                    ),
            )
    }
}
