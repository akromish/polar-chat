use std::path::PathBuf;

use gpui::{
    Context, Div, Entity, EventEmitter, SharedString, Subscription, Window, div, prelude::*, px,
};
use polar_core::{Draft, HarnessId, Model, PermissionMode, ThreadMeta, paths};

use crate::composer::{self, HOME_WIDTH};
use crate::theme;
use crate::ui::{
    Choice, Icon, Placement, TextInput, TextInputEvent, choice_row, harness_logo, popup,
    round_button,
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
    browsing: Option<HarnessId>,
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
            browsing: None,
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
        self.browsing = None;
        cx.notify();
    }

    pub fn set_models(&mut self, harness: &HarnessId, models: Vec<Model>, cx: &mut Context<Self>) {
        self.draft.set_models(harness, models);
        cx.notify();
    }

    fn render_harness_picker(&self, window: &Window, cx: &mut Context<Self>) -> Option<Div> {
        let harness = self.draft.harness()?;
        let logo = harness_logo(harness.id().as_str());
        let name = match self.draft.model() {
            Some(model) => model.name.clone(),
            None => harness.name().to_owned(),
        };
        let label = match self.draft.effort() {
            Some(effort) => format!("{name} \u{b7} {}", composer::effort_label(effort)),
            None => name,
        };
        let trigger = composer::picker("harness", logo, label, theme::muted())
            .on_click(cx.listener(|this, _, _, cx| this.toggle_menu(HomeMenu::Harness, cx)));
        let open = self.open_menu == Some(HomeMenu::Harness);
        Some(div().relative().child(trigger).when(open, |wrapper| {
            let dismiss = cx.listener(|this, _, _, cx| this.close_menu(cx));
            wrapper.child(popup(
                Placement::AboveRight,
                self.render_model_picker(harness.id(), cx),
                window,
                dismiss,
            ))
        }))
    }

    fn render_model_picker(&self, current: HarnessId, cx: &mut Context<Self>) -> Div {
        let browsing = self.browsing.clone().unwrap_or_else(|| current.clone());
        let on_current = browsing == current;

        let rail = self.draft.harnesses().enumerate().map(|(index, harness)| {
            let id = harness.id();
            let mark = match harness_logo(id.as_str()) {
                Some(logo) => logo.into_any_element(),
                None => {
                    let initial: String = harness.name().chars().take(1).collect();
                    div()
                        .text_sm()
                        .text_color(theme::muted())
                        .child(initial)
                        .into_any_element()
                }
            };
            div()
                .id(("rail", index))
                .size_8()
                .flex()
                .items_center()
                .justify_center()
                .rounded_md()
                .cursor_pointer()
                .when(id == browsing, |item| item.bg(theme::button()))
                .hover(|style| style.bg(theme::button()))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.browsing = Some(id.clone());
                    cx.notify();
                }))
                .child(mark)
        });

        let models = self.draft.models(&browsing);
        let selected_model = self.draft.model().map(|model| model.id.clone());
        let model_rows: Vec<_> = match models.is_empty() {
            true => {
                let name = self
                    .draft
                    .harnesses()
                    .find(|harness| harness.id() == browsing)
                    .map(|harness| harness.name().to_owned())
                    .unwrap_or_default();
                let harness = browsing.clone();
                vec![
                    choice_row(
                        "harness-only",
                        Choice::new(name)
                            .lead(harness_logo(browsing.as_str()))
                            .selected(on_current),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.draft.select_model(&harness, None);
                        cx.notify();
                    })),
                ]
            }
            false => models
                .iter()
                .enumerate()
                .map(|(index, model)| {
                    let harness = browsing.clone();
                    let id = model.id.clone();
                    let selected = on_current && selected_model.as_ref() == Some(&model.id);
                    choice_row(
                        ("model", index),
                        Choice::new(model.name.clone())
                            .description(model.description.clone())
                            .lead(harness_logo(browsing.as_str()))
                            .selected(selected),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.draft.select_model(&harness, Some(&id));
                        cx.notify();
                    }))
                })
                .collect(),
        };

        let effort = self.draft.effort();
        let efforts = self.draft.effort_choices();
        let effort_rows: Vec<_> = std::iter::once(None)
            .chain(efforts.iter().copied().map(Some))
            .enumerate()
            .map(|(index, choice)| {
                let label = choice.map_or("Default", composer::effort_label);
                choice_row(
                    ("effort", index),
                    Choice::new(label).selected(choice == effort),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.draft.select_effort(choice);
                    cx.notify();
                }))
            })
            .collect();
        let effort_model = self
            .draft
            .model()
            .map(|model| SharedString::from(model.name.clone()));

        div()
            .flex()
            .rounded_lg()
            .border_1()
            .border_color(theme::border())
            .bg(theme::surface())
            .shadow_lg()
            .text_color(theme::text())
            .child(
                div()
                    .flex_none()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .p_1p5()
                    .border_r_1()
                    .border_color(theme::border())
                    .children(rail),
            )
            .child(
                div()
                    .w(px(300.))
                    .flex_none()
                    .flex()
                    .flex_col()
                    .p_1()
                    .children(model_rows),
            )
            .child(
                div()
                    .w(px(190.))
                    .flex_none()
                    .flex()
                    .flex_col()
                    .p_1()
                    .border_l_1()
                    .border_color(theme::border())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .px_3()
                            .pt_1p5()
                            .pb_1()
                            .text_sm()
                            .text_color(theme::muted())
                            .child("Reasoning")
                            .children(effort_model.map(|name| div().truncate().child(name))),
                    )
                    .when(efforts.is_empty(), |column| {
                        column.child(
                            div()
                                .px_3()
                                .py_1p5()
                                .text_sm()
                                .text_color(theme::muted())
                                .child("No levels to choose from."),
                        )
                    })
                    .when(!efforts.is_empty(), |column| column.children(effort_rows)),
            )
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
        self.draft.select_effort(effort);
        cx.notify();
    }

    #[cfg(test)]
    pub(crate) fn model_id(&self) -> Option<String> {
        Some(self.draft.model()?.id.clone())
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
