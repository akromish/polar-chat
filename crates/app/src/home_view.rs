use std::path::PathBuf;

use gpui::{
    Context, Div, Entity, EventEmitter, SharedString, Subscription, Window, div, prelude::*, px,
};
use polar_core::{Draft, HarnessId, PermissionMode, ThreadMeta, paths};

use crate::composer::{self, HOME_WIDTH};
use crate::theme;
use crate::ui::{
    Choice, Icon, Placement, TextInput, TextInputEvent, harness_logo, menu, popup, round_button,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HomeMenu {
    Harness,
    Permission,
}

pub enum HomeEvent {
    Started { meta: ThreadMeta, text: String },
}

pub struct HomeView {
    draft: Draft,
    working_dir: PathBuf,
    input: Entity<TextInput>,
    problem: Option<SharedString>,
    open_menu: Option<HomeMenu>,
    _submitted: Subscription,
}

impl EventEmitter<HomeEvent> for HomeView {}

impl HomeView {
    pub fn new(
        draft: Draft,
        working_dir: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = cx.new(|cx| TextInput::new("Ask anything", 2, window, cx));
        let _submitted = cx.subscribe(&input, |this, _, event: &TextInputEvent, cx| {
            let TextInputEvent::Submitted(text) = event;
            this.start(text, cx);
        });
        Self {
            draft,
            working_dir,
            input,
            problem: None,
            open_menu: None,
            _submitted,
        }
    }

    pub fn focus_input(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |input, cx| input.focus(window, cx));
    }

    fn start(&mut self, text: &str, cx: &mut Context<Self>) {
        match self.draft.start(self.working_dir.clone()) {
            Some(meta) => cx.emit(HomeEvent::Started {
                meta,
                text: text.to_owned(),
            }),
            None => self.failed("No harness is available to chat with.".into(), cx),
        }
    }

    pub fn started(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.problem = None;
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
        self.open_menu = match self.open_menu {
            Some(open) if open == menu => None,
            _ => Some(menu),
        };
        cx.notify();
    }

    fn close_menu(&mut self, cx: &mut Context<Self>) {
        self.open_menu = None;
        cx.notify();
    }

    fn render_harness_picker(&self, window: &Window, cx: &mut Context<Self>) -> Option<Div> {
        let current = self.draft.harness()?;
        let current_id = current.id();
        let name = SharedString::from(current.name().to_owned());
        let logo = harness_logo(current_id.as_str());
        let harnesses: Vec<(HarnessId, SharedString)> = self
            .draft
            .harnesses()
            .map(|harness| (harness.id(), harness.name().to_owned().into()))
            .collect();
        let trigger = composer::picker("harness", logo, name, theme::muted())
            .on_click(cx.listener(|this, _, _, cx| this.toggle_menu(HomeMenu::Harness, cx)));
        let open = self.open_menu == Some(HomeMenu::Harness);
        Some(div().relative().child(trigger).when(open, |wrapper| {
            let rows = harnesses
                .iter()
                .map(|(id, name)| {
                    Choice::new(name.clone())
                        .lead(harness_logo(id.as_str()))
                        .selected(*id == current_id)
                })
                .collect();
            let pick = cx.listener(move |this, index: &usize, _, cx| {
                if let Some((id, _)) = harnesses.get(*index) {
                    this.draft.select_harness(id);
                }
                this.close_menu(cx);
            });
            let dismiss = cx.listener(|this, _, _, cx| this.close_menu(cx));
            wrapper.child(popup(
                Placement::AboveRight,
                menu(Some("Harness"), rows, pick),
                window,
                dismiss,
            ))
        }))
    }

    #[cfg(test)]
    pub(crate) fn open(&mut self, menu: Option<HomeMenu>, cx: &mut Context<Self>) {
        self.open_menu = menu;
        cx.notify();
    }

    #[cfg(test)]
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
        let harness = self.render_harness_picker(window, cx);
        let send =
            round_button("send", Icon::ArrowUp, true).on_click(cx.listener(|this, _, _, cx| {
                this.input.update(cx, |input, cx| input.submit(cx));
            }));
        let permission_mode = self.draft.offers_permission_modes().then(|| {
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
            .child(div().text_size(px(30.)).child("What should we work on?"))
            .child(
                div()
                    .max_w_full()
                    .truncate()
                    .text_sm()
                    .text_color(theme::muted())
                    .child(SharedString::from(paths::abbreviate_home(
                        &self.working_dir,
                    ))),
            );

        let choices = div()
            .flex()
            .items_start()
            .gap_1()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .px_2()
                    .py_1()
                    .text_sm()
                    .text_color(theme::danger())
                    .children(self.problem.clone()),
            )
            .children(harness)
            .children(permission_mode);

        div()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .pb(px(72.))
            .bg(theme::background())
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
                            .child(composer::frame(self.input.clone(), [send]))
                            .child(choices),
                    ),
            )
    }
}
