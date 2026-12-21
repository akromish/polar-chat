//! The home screen: where a chat begins. It shows a composer and the choices
//! for the chat about to start. Nothing becomes a thread until the first
//! message is sent, so looking at this screen leaves no trace.

use std::path::PathBuf;

use gpui::{
    Context, Entity, EventEmitter, SharedString, Subscription, Window, div, prelude::*, px,
};
use polar_core::{Draft, ThreadMeta, paths};

use crate::composer::{self, CONTENT_WIDTH};
use crate::theme;
use crate::ui::{TextInput, TextInputEvent, button};

pub enum HomeEvent {
    /// The user sent the first message of a new chat. `meta` describes the
    /// thread to create for it.
    Started { meta: ThreadMeta, text: String },
}

pub struct HomeView {
    draft: Draft,
    /// The one folder every chat works in.
    working_dir: PathBuf,
    input: Entity<TextInput>,
    /// Why the last message could not start a chat, if it could not.
    problem: Option<SharedString>,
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
            _submitted,
        }
    }

    pub fn focus_input(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |input, cx| input.focus(window, cx));
    }

    /// Announces the chat to start. The text stays in the field until
    /// [`HomeView::started`] says the chat took it.
    fn start(&mut self, text: &str, cx: &mut Context<Self>) {
        match self.draft.start(self.working_dir.clone()) {
            Some(meta) => cx.emit(HomeEvent::Started {
                meta,
                text: text.to_owned(),
            }),
            None => self.failed("No harness is available to chat with.".into(), cx),
        }
    }

    /// The chat started: empties the field for the next one. The choices
    /// stay as they are.
    pub fn started(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.problem = None;
        self.input.update(cx, |input, cx| input.clear(window, cx));
        cx.notify();
    }

    /// The chat could not start. The text stays in the field for another try.
    pub fn failed(&mut self, problem: SharedString, cx: &mut Context<Self>) {
        self.problem = Some(problem);
        cx.notify();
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
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Which harness the chat will use. A click moves to the next one,
        // when there is a next one.
        let harness = self.draft.harness().map(|harness| {
            let name = SharedString::from(harness.name().to_owned());
            match self.draft.can_switch_harness() {
                true => composer::option("harness", name, theme::muted())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.draft.switch_harness();
                        cx.notify();
                    }))
                    .into_any_element(),
                false => composer::fixed_option(name).into_any_element(),
            }
        });
        let send = button("send", "Send").on_click(cx.listener(|this, _, _, cx| {
            this.input.update(cx, |input, cx| input.submit(cx));
        }));
        let permission_mode = self.draft.offers_permission_modes().then(|| {
            composer::permission_mode_option(self.draft.permission_mode()).on_click(cx.listener(
                |this, _, _, cx| {
                    this.draft.cycle_permission_mode();
                    cx.notify();
                },
            ))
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

        div()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            // Sits a little above the middle, where the eye expects it.
            .pb(px(72.))
            .bg(theme::background())
            .child(
                div()
                    .w_full()
                    .max_w(px(CONTENT_WIDTH))
                    // Padded inside the width, as a thread's column is, so
                    // the composer does not change size when a chat starts.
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
                                self.input.clone(),
                                harness.into_iter().chain([send.into_any_element()]),
                            ))
                            .child(
                                div()
                                    .flex()
                                    .items_start()
                                    .gap_3()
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
                                    .children(permission_mode),
                            ),
                    ),
            )
    }
}
