use std::path::PathBuf;

use gpui::{
    Context, Div, Entity, EventEmitter, SharedString, Subscription, Task, Window, div, prelude::*,
    px,
};
use polar_core::thread::title_from;
use polar_core::{
    Cancel, Draft, HarnessId, Message, Model, PermissionMode, Source, ThreadMeta, paths, worktree,
};

use crate::composer::{self, HOME_WIDTH};
use crate::dictation::Dictation;
use crate::greeting;
use crate::message_input::{MessageInput, MessageInputEvent};
use crate::model_menu::{
    self, ModelMenu, ModelMenuEvent, ModelSearch, RailItem, Searched, released_effort,
};
use crate::theme;
use crate::ui::{
    Choice, Icon, LineInputEvent, Placement, SliderEvent, menu, polar_scene, popup, round_button,
    switch,
};

const NO_REPO: &str = "No repo";
const NEW_WORKTREE: &str = "New worktree";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HomeMenu {
    Repo,
    Harness,
    Permission,
}

pub enum HomeEvent {
    Started {
        meta: ThreadMeta,
        message: Message,
        problems: Vec<String>,
    },
}

struct Making {
    cancel: Cancel,
    _task: Task<()>,
}

pub struct HomeView {
    draft: Draft,
    base: PathBuf,
    repos: Vec<String>,
    input: Entity<MessageInput>,
    problem: Option<SharedString>,
    open_menu: Option<HomeMenu>,
    browsing: Option<HarnessId>,
    effort_drag: Option<f32>,
    model_search: ModelSearch,
    greeting: &'static str,
    greeting_turn: usize,
    looking: Option<Task<()>>,
    waiting: Option<Message>,
    making: Option<Making>,
    _subscriptions: [Subscription; 2],
}

impl EventEmitter<HomeEvent> for HomeView {}

impl HomeView {
    pub fn new(
        draft: Draft,
        base: PathBuf,
        dictation: Entity<Dictation>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = cx.new(|cx| MessageInput::new("Ask anything", 2, dictation, window, cx));
        let submitted = cx.subscribe(&input, |this, _, event: &MessageInputEvent, cx| {
            let MessageInputEvent::Submitted(message, _) = event;
            this.start(message.clone(), cx);
        });
        let model_search = ModelSearch::new(window, cx);
        let searched = cx.subscribe_in(
            model_search.input(),
            window,
            |this, _, event: &LineInputEvent, window, cx| this.search_models(event, window, cx),
        );
        let mut home = Self {
            draft,
            base,
            repos: Vec::new(),
            input,
            problem: None,
            open_menu: None,
            browsing: None,
            effort_drag: None,
            model_search,
            greeting: "",
            greeting_turn: greeting::first_turn(),
            looking: None,
            waiting: None,
            making: None,
            _subscriptions: [submitted, searched],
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

    fn start(&mut self, message: Message, cx: &mut Context<Self>) {
        if self.making.is_some() {
            return;
        }
        if self.looking.is_some() && self.draft.may_want_worktree() {
            self.waiting = Some(message);
            return;
        }
        let Some(meta) = self.draft.start(&self.base) else {
            self.failed("No harness is available to chat with.".into(), cx);
            return;
        };
        if self.draft.wants_worktree() {
            self.make_worktree(meta, message, cx);
            return;
        }
        cx.emit(HomeEvent::Started {
            meta,
            message,
            problems: Vec::new(),
        });
    }

    fn make_worktree(&mut self, mut meta: ThreadMeta, message: Message, cx: &mut Context<Self>) {
        let cancel = Cancel::default();
        let making = cx.background_spawn({
            let cancel = cancel.clone();
            let folder = meta.working_dir.clone();
            let title = title_from(&message.headline());
            async move {
                let made = worktree::create(&folder, &title, &cancel);
                match made {
                    Ok(made) if cancel.is_cancelled() => {
                        made.worktree.remove().ok();
                        None
                    }
                    Err(_) if cancel.is_cancelled() => None,
                    made => Some(made),
                }
            }
        });
        let _task = cx.spawn(async move |this, cx| {
            let made = making.await;
            this.update(cx, |this, cx| {
                this.making = None;
                this.input
                    .update(cx, |input, cx| input.set_locked(false, cx));
                match made {
                    Some(Ok(made)) => {
                        meta.work_in(made.worktree, made.working_dir);
                        cx.emit(HomeEvent::Started {
                            meta,
                            message,
                            problems: made.problems,
                        });
                    }
                    Some(Err(error)) => this.failed(format!("{error:#}").into(), cx),
                    None => {}
                }
                cx.notify();
            })
            .ok();
        });
        self.problem = None;
        self.open_menu = None;
        self.input
            .update(cx, |input, cx| input.set_locked(true, cx));
        self.making = Some(Making { cancel, _task });
        cx.notify();
    }

    pub(crate) fn stop_making(&mut self, cx: &mut Context<Self>) {
        if let Some(making) = &self.making {
            making.cancel.cancel();
        }
        cx.notify();
    }

    fn toggle_worktree(&mut self, cx: &mut Context<Self>) {
        self.draft.set_new_worktree(!self.draft.wants_worktree());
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
        self.problem = None;
        self.draft.set_new_worktree(false);
        self.input.update(cx, |input, cx| input.clear(window, cx));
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
        if menu == HomeMenu::Repo {
            self.repos = paths::visible_folders(&self.base);
        }
        self.open_menu = match self.open_menu {
            Some(open) if open == menu => None,
            _ => Some(menu),
        };
        cx.notify();
    }

    fn close_menu(&mut self, cx: &mut Context<Self>) {
        self.open_menu = None;
        self.browsing = None;
        self.effort_drag = None;
        cx.notify();
    }

    pub fn set_models(&mut self, harness: &HarnessId, models: Vec<Model>, cx: &mut Context<Self>) {
        self.draft.set_models(harness, models);
        cx.notify();
    }

    fn select_repo(&mut self, repo: Option<String>, cx: &mut Context<Self>) {
        self.draft.select_repo(repo);
        self.problem = None;
        self.look_for_a_repository(cx);
        self.close_menu(cx);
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
        let trigger = composer::picker("repo", None::<Div>, label, None, color)
            .flex_shrink(1.)
            .min_w_0()
            .on_click(cx.listener(|this, _, _, cx| this.toggle_menu(HomeMenu::Repo, cx)));
        let open = self.open_menu == Some(HomeMenu::Repo);
        let wrapper = div().relative().flex().min_w_0().child(trigger);
        Some(wrapper.when(open, |wrapper| {
            let none = Choice::new(NO_REPO)
                .description("Starts in the folder that holds them all.")
                .selected(current.is_none());
            let rows =
                std::iter::once(none)
                    .chain(self.repos.iter().map(|repo| {
                        Choice::new(repo.clone()).selected(current == Some(repo.as_str()))
                    }))
                    .collect();
            let offered: Vec<Option<String>> = std::iter::once(None)
                .chain(self.repos.iter().cloned().map(Some))
                .collect();
            let list = menu(
                Some("Repo"),
                rows,
                cx.listener(move |this, index: &usize, _, cx| {
                    if let Some(repo) = offered.get(*index) {
                        this.select_repo(repo.clone(), cx);
                    }
                }),
            );
            let dismiss = cx.listener(|this, _, _, cx| this.close_menu(cx));
            wrapper.child(popup(Placement::AboveRight, list, window, dismiss))
        }))
    }

    fn render_harness_picker(&self, window: &Window, cx: &mut Context<Self>) -> Option<Div> {
        let harness = self.draft.harness()?;
        let current = harness.id();
        let models = self.draft.models(&current);
        let trigger = model_menu::trigger(
            "harness",
            &current,
            harness.name(),
            models,
            self.draft.pick(),
        )
        .on_click(cx.listener(|this, _, window, cx| this.open_models(window, cx)));
        let open = self.open_menu == Some(HomeMenu::Harness);
        Some(div().relative().child(trigger).when(open, |wrapper| {
            let browsing = self.browsed(&current);
            let browsing_name = self
                .draft
                .harnesses()
                .find(|harness| harness.id() == browsing)
                .map(|harness| harness.name().to_owned())
                .unwrap_or_default();
            let menu = ModelMenu {
                rail: self
                    .draft
                    .harnesses()
                    .map(|harness| RailItem {
                        id: harness.id(),
                        name: harness.name().to_owned(),
                    })
                    .collect(),
                browsing_models: self.draft.models(&browsing),
                current_models: models,
                current: current.clone(),
                browsing,
                browsing_name,
                pick: self.draft.pick(),
                effort_drag: self.effort_drag,
                search: &self.model_search,
            }
            .render(cx.listener(|this, event: &ModelMenuEvent, window, cx| {
                this.handle_menu(event, window, cx)
            }));
            let dismiss = cx.listener(|this, _, window, cx| this.close_models(window, cx));
            wrapper.child(popup(Placement::AboveRight, menu, window, dismiss))
        }))
    }

    pub(crate) fn open_models(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.toggle_menu(HomeMenu::Harness, cx);
        self.model_search.clear(window, cx);
        self.show_browsed(window, cx);
    }

    fn close_models(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_menu(cx);
        self.focus_input(window, cx);
    }

    fn browsed(&self, current: &HarnessId) -> HarnessId {
        self.browsing.clone().unwrap_or_else(|| current.clone())
    }

    fn show_browsed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(current) = self.harness_id() else {
            return;
        };
        let browsed = self.browsed(&current);
        let models = self.draft.models(&browsed);
        let selected = self.draft.model().filter(|_| browsed == current);
        self.model_search
            .rest_on(models, selected.map(|model| model.id.as_str()));
        if !models.is_empty() {
            self.model_search.focus(window, cx);
        }
    }

    fn search_models(
        &mut self,
        event: &LineInputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(current) = self.harness_id() else {
            return;
        };
        let browsed = self.browsed(&current);
        match self.model_search.handle(event, self.draft.models(&browsed)) {
            Some(Searched::Chose(model)) => {
                self.draft.select_model(&browsed, Some(&model));
                self.close_models(window, cx);
            }
            Some(Searched::Cancelled) => self.close_models(window, cx),
            None => {}
        }
        cx.notify();
    }

    fn handle_menu(&mut self, event: &ModelMenuEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            ModelMenuEvent::Browse(harness) => {
                self.browsing = Some(harness.clone());
                self.show_browsed(window, cx);
            }
            ModelMenuEvent::Model(harness, model) => {
                self.draft.select_model(harness, model.as_deref());
                self.show_browsed(window, cx);
            }
            ModelMenuEvent::Effort(SliderEvent::Moved(position)) => {
                self.effort_drag = Some(*position);
            }
            ModelMenuEvent::Effort(SliderEvent::Released(position)) => {
                self.effort_drag = None;
                let models = self.current_models();
                if let Some(level) = released_effort(&models, self.draft.pick(), *position) {
                    self.draft.select_effort(level);
                }
            }
            ModelMenuEvent::Toggle(toggle) => {
                let on = self.draft.is_on(toggle);
                self.draft.set_toggle(toggle, !on);
            }
        }
        cx.notify();
    }

    fn current_models(&self) -> Vec<Model> {
        match self.draft.harness() {
            Some(harness) => self.draft.models(&harness.id()).to_vec(),
            None => Vec::new(),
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
    pub(crate) fn is_making(&self) -> bool {
        self.making.is_some()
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
        self.effort_drag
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

impl Render for HomeView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let making = self.making.as_ref().map(|making| making.cancel.clone());
        let choosing = making.is_none();
        let repo = self.render_repo_picker(window, cx).filter(|_| choosing);
        let new_worktree = (choosing && self.draft.source().is_some()).then(|| {
            div().px_1().child(
                switch("new-worktree", NEW_WORKTREE, self.draft.wants_worktree())
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_worktree(cx))),
            )
        });
        let harness = self.render_harness_picker(window, cx).filter(|_| choosing);
        let action = match choosing {
            true => {
                round_button("send", Icon::ArrowUp, true).on_click(cx.listener(|this, _, _, cx| {
                    this.input.update(cx, |input, cx| input.submit(cx));
                }))
            }
            false => round_button("stop", Icon::Stop, false)
                .on_click(cx.listener(|this, _, _, cx| this.stop_making(cx))),
        };
        let progress = making.map(|cancel| match cancel.is_cancelled() {
            true => "Removing the worktree\u{2026}",
            false => "Making the worktree\u{2026}",
        });
        let permission_mode = (choosing && self.draft.offers_permission_modes()).then(|| {
            composer::permission_picker(
                self.draft.permission_mode(),
                self.draft.permission_choices(),
                self.open_menu == Some(HomeMenu::Permission),
                window,
                cx.listener(|this, _, _, cx| this.toggle_menu(HomeMenu::Permission, cx)),
                cx.listener(|this, mode: &PermissionMode, _, cx| {
                    this.draft.select_permission_mode(*mode);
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
            .child(div().text_size(px(30.)).text_center().child(self.greeting))
            .child(
                div()
                    .max_w_full()
                    .truncate()
                    .font_family(theme::MONO_FONT)
                    .text_sm()
                    .text_color(theme::muted())
                    .child(self.place()),
            );

        let choices = div()
            .flex()
            .items_center()
            .gap_1()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .px_2()
                    .py_1()
                    .text_sm()
                    .text_color(theme::muted())
                    .children(progress),
            )
            .children(repo)
            .children(new_worktree)
            .children(harness)
            .children(permission_mode);
        let problem = self.problem.clone().map(|problem| {
            div()
                .px_2()
                .text_sm()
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
                            .child(composer::frame(&self.input, [action], cx))
                            .child(choices)
                            .children(problem),
                    ),
            )
    }
}
