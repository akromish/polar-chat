//! Draws one thread: its transcript, any requests waiting on the user, and
//! the composer. All state lives in the [`Thread`] it observes.

use gpui::{
    AnyElement, App, Context, Entity, FollowMode, FontWeight, ListAlignment, ListState, Rgba,
    SharedString, Subscription, Window, div, img, list, prelude::*, px, relative,
};
use polar_core::{
    Decision, FileChange, Image, Item, ItemKind, PermissionMode, Request, RequestKind, Response,
    ThreadRuntime, ToolStatus,
};

use crate::composer::{self, CONTENT_WIDTH};
use crate::theme;
use crate::thread::{Thread, ThreadEvent};
use crate::ui::{TextInput, TextInputEvent, button, markdown, problem_banner, title_bar};

pub struct ThreadView {
    thread: Entity<Thread>,
    list_state: ListState,
    input: Entity<TextInput>,
    _subscriptions: [Subscription; 3],
}

impl ThreadView {
    pub fn new(thread: Entity<Thread>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let item_count = thread.read(cx).runtime().transcript().items().len();
        let list_state = ListState::new(item_count, ListAlignment::Top, px(1000.));
        list_state.set_follow_mode(FollowMode::Tail);
        let input = cx.new(|cx| TextInput::new("Message", 1, window, cx));

        let transcript_changes = cx.subscribe(&thread, |this, _, event: &ThreadEvent, cx| {
            if let ThreadEvent::TranscriptChanged { updated } = event {
                this.sync_list(updated, cx);
            }
        });
        let redraw = cx.observe(&thread, |_, _, cx| cx.notify());
        let submitted = cx.subscribe_in(
            &input,
            window,
            |this, _, event: &TextInputEvent, window, cx| {
                let TextInputEvent::Submitted(text) = event;
                this.submit(text, window, cx);
            },
        );

        Self {
            thread,
            list_state,
            input,
            _subscriptions: [transcript_changes, redraw, submitted],
        }
    }

    pub fn focus_input(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |input, cx| input.focus(window, cx));
    }

    /// Hands submitted text to the thread, and clears the field if the
    /// thread took it. Text it did not take stays for another try.
    fn submit(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let taken = self.thread.update(cx, |thread, cx| thread.submit(text, cx));
        if taken {
            self.input.update(cx, |input, cx| input.clear(window, cx));
        }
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
    pub(crate) fn input_text(&self, cx: &App) -> String {
        self.input.read(cx).text(cx)
    }

    /// Tells the list which rows were added and which changed height, so it
    /// keeps its scroll position instead of starting over.
    fn sync_list(&mut self, updated: &[usize], cx: &mut Context<Self>) {
        let item_count = self.thread.read(cx).runtime().transcript().items().len();
        let known = self.list_state.item_count();
        if item_count > known {
            self.list_state.splice(known..known, item_count - known);
        }
        for &index in updated {
            self.list_state.remeasure_items(index..index + 1);
        }
    }

    fn render_item(&self, index: usize, cx: &App) -> AnyElement {
        let runtime = self.thread.read(cx).runtime();
        let transcript = runtime.transcript();
        let Some(item) = transcript.items().get(index) else {
            return div().into_any_element();
        };
        let awaiting_approval = transcript.request_for_item(&item.id).is_some();
        div()
            .w_full()
            .flex()
            .justify_center()
            .child(
                div()
                    .w_full()
                    .max_w(px(CONTENT_WIDTH))
                    .px_6()
                    .py_2()
                    .child(render_item_body(index, item, awaiting_approval, runtime)),
            )
            .into_any_element()
    }

    /// The requests the harness is waiting on, docked above the composer so
    /// they stay in view wherever the transcript is scrolled.
    fn render_requests(&self, requests: &[Request], cx: &mut Context<Self>) -> Option<AnyElement> {
        if requests.is_empty() {
            return None;
        }
        let cards = requests.iter().enumerate().map(|(index, request)| {
            let (heading, detail, answers) = match &request.kind {
                RequestKind::Approval {
                    title,
                    detail,
                    options,
                } => (
                    format!("Allow {title}?"),
                    Some(detail.clone()),
                    options
                        .iter()
                        .map(|decision| {
                            (
                                decision_label(*decision).to_owned(),
                                Response::Decision(*decision),
                            )
                        })
                        .collect::<Vec<_>>(),
                ),
                RequestKind::Question { prompt, choices } => (
                    prompt.clone(),
                    choices
                        .is_empty()
                        .then(|| "Type your answer below.".to_owned()),
                    choices
                        .iter()
                        .map(|choice| (choice.clone(), Response::Answer(choice.clone())))
                        .collect(),
                ),
            };
            let buttons = answers
                .into_iter()
                .enumerate()
                .map(|(option, (label, response))| {
                    let request_id = request.id.clone();
                    button(("answer", option), label).on_click(cx.listener(
                        move |this, _, _, cx| {
                            this.thread.update(cx, |thread, cx| {
                                thread.respond(&request_id, response.clone(), cx);
                            });
                        },
                    ))
                });

            div()
                .id(("request", index))
                .flex()
                .flex_col()
                .gap_2()
                .p_3()
                .rounded_md()
                .border_1()
                .border_color(theme::accent())
                .bg(theme::surface())
                .child(
                    div()
                        .font_weight(FontWeight::MEDIUM)
                        .child(SharedString::from(heading)),
                )
                .when_some(detail, |card, detail| {
                    let is_approval = matches!(request.kind, RequestKind::Approval { .. });
                    card.child(
                        div()
                            .text_sm()
                            .when(is_approval, |detail| detail.font_family(theme::MONO_FONT))
                            .text_color(theme::muted())
                            .child(SharedString::from(detail)),
                    )
                })
                .child(div().flex().flex_wrap().gap_2().children(buttons))
        });

        Some(
            div()
                .flex()
                .flex_col()
                .gap_2()
                .children(cards)
                .into_any_element(),
        )
    }

    /// The text field and its one button, with the permission mode under
    /// them. The button answers a typed question if one is open, stops a
    /// running turn, or sends.
    fn render_composer(
        &self,
        turn_active: bool,
        can_interrupt: bool,
        awaiting_typed_answer: bool,
        permission_mode: Option<PermissionMode>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        // Shown only when the harness has modes to choose between. Clicking
        // steps through them, but never into full access.
        let mode_control = permission_mode.map(|mode| {
            composer::permission_mode_option(mode).on_click(cx.listener(|this, _, _, cx| {
                this.thread
                    .update(cx, |thread, cx| thread.cycle_permission_mode(cx));
            }))
        });

        let submit = cx.listener(|this, _: &gpui::ClickEvent, _, cx| {
            this.input.update(cx, |input, cx| input.submit(cx));
        });
        let action = if awaiting_typed_answer {
            Some(button("answer", "Answer").on_click(submit))
        } else if !turn_active {
            Some(button("send", "Send").on_click(submit))
        } else if can_interrupt {
            Some(
                button("stop", "Stop").on_click(cx.listener(|this, _, _, cx| {
                    this.thread.update(cx, |thread, cx| thread.interrupt(cx));
                })),
            )
        } else {
            None
        };

        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(composer::frame(self.input.clone(), action))
            .child(div().flex().justify_end().children(mode_control))
    }
}

impl Render for ThreadView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Copy out what the frame needs, so the thread is not borrowed while
        // building elements that capture `cx`.
        let thread = self.thread.read(cx);
        let runtime = thread.runtime();
        let title = SharedString::from(runtime.meta().title.clone());
        let harness_name = runtime.harness_name();
        let can_interrupt = runtime.capabilities().interrupt;
        let turn_active = runtime.transcript().is_turn_active();
        let is_empty = runtime.transcript().items().is_empty();
        let requests = runtime.transcript().requests().to_vec();
        let awaiting_typed_answer = runtime.transcript().text_question().is_some();
        let permission_mode =
            (runtime.capabilities().permission_modes.len() > 1).then(|| runtime.permission_mode());
        let problem = thread.problem();

        let header = title_bar()
            .px_6()
            .border_b_1()
            .border_color(theme::border())
            .child(
                div()
                    .min_w_0()
                    .flex()
                    .items_baseline()
                    .gap_3()
                    .child(
                        div()
                            .font_weight(FontWeight::MEDIUM)
                            .truncate()
                            .child(title),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_sm()
                            .text_color(theme::muted())
                            .child(SharedString::from(harness_name.clone())),
                    ),
            );

        let transcript = if is_empty {
            div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .text_color(theme::muted())
                .child("No messages yet.")
                .into_any_element()
        } else {
            list(
                self.list_state.clone(),
                cx.processor(|this, index: usize, _window, cx| this.render_item(index, cx)),
            )
            .flex_1()
            .into_any_element()
        };

        div()
            .flex()
            .flex_col()
            .size_full()
            .min_w_0()
            .bg(theme::background())
            .child(header)
            .child(transcript)
            .children(problem.map(problem_banner))
            // The same column as the messages above, so everything lines up.
            .child(
                div().flex_none().flex().justify_center().child(
                    div()
                        .w_full()
                        .max_w(px(CONTENT_WIDTH))
                        .flex()
                        .flex_col()
                        .gap_3()
                        .px_6()
                        .pt_2()
                        .pb_3()
                        .children(self.render_requests(&requests, cx))
                        .child(self.render_composer(
                            turn_active,
                            can_interrupt,
                            awaiting_typed_answer,
                            permission_mode,
                            cx,
                        )),
                ),
            )
    }
}

fn decision_label(decision: Decision) -> &'static str {
    match decision {
        Decision::Accept => "Allow",
        Decision::AcceptForSession => "Allow for this session",
        Decision::AcceptAlways => "Always allow",
        Decision::Decline => "Deny",
    }
}

fn tool_status(status: ToolStatus, awaiting_approval: bool) -> (&'static str, Rgba) {
    if awaiting_approval {
        return ("needs approval", theme::accent());
    }
    match status {
        ToolStatus::Running => ("running", theme::muted()),
        ToolStatus::Succeeded => ("done", theme::success()),
        ToolStatus::Failed => ("failed", theme::danger()),
        ToolStatus::Denied => ("denied", theme::danger()),
        ToolStatus::Cancelled => ("cancelled", theme::muted()),
    }
}

/// The most lines of one file's diff a tool call shows.
const MAX_DIFF_LINES: usize = 40;

/// The largest a tool's image is drawn.
const MAX_IMAGE_SIZE: (f32, f32) = (480., 320.);

/// One file's diff, a line to a row, colored by what the line does.
fn render_change(change: &FileChange) -> impl IntoElement {
    let total = change.diff.lines().count();
    let rows = change.diff.lines().take(MAX_DIFF_LINES).map(|line| {
        let row = div().px_3().child(SharedString::from(line.to_owned()));
        match line.chars().next() {
            Some('+') => row.bg(theme::added()).text_color(theme::success()),
            Some('-') => row.bg(theme::removed()).text_color(theme::danger()),
            _ => row.text_color(theme::muted()),
        }
    });
    let hidden = total.saturating_sub(MAX_DIFF_LINES);
    div()
        .py_1p5()
        .border_t_1()
        .border_color(theme::border())
        .font_family(theme::MONO_FONT)
        .text_xs()
        .children(rows)
        .when(hidden > 0, |diff| {
            diff.child(
                div()
                    .px_3()
                    .pt_1()
                    .text_color(theme::muted())
                    .child(SharedString::from(format!("… {hidden} more lines"))),
            )
        })
}

/// An image a tool returned, drawn from the file the thread saved it to.
fn render_image(image: &Image, runtime: &ThreadRuntime) -> AnyElement {
    let path = match image {
        Image::Saved { file, .. } => runtime.image_path(file),
        // Only an image that could not be saved is still inline.
        Image::Inline { .. } => None,
    };
    let frame = div()
        .px_3()
        .py_2()
        .border_t_1()
        .border_color(theme::border());
    match path {
        Some(path) => frame
            .child(
                img(path)
                    .max_w(px(MAX_IMAGE_SIZE.0))
                    .max_h(px(MAX_IMAGE_SIZE.1))
                    .rounded_md(),
            )
            .into_any_element(),
        None => frame
            .text_xs()
            .text_color(theme::muted())
            .child("An image came back that could not be saved, so it is not shown.")
            .into_any_element(),
    }
}

fn render_item_body(
    index: usize,
    item: &Item,
    awaiting_approval: bool,
    runtime: &ThreadRuntime,
) -> AnyElement {
    let working_dir = &runtime.meta().working_dir;
    match &item.kind {
        ItemKind::UserMessage { text } => div()
            .flex()
            .justify_end()
            .child(
                div()
                    .max_w(relative(0.8))
                    .px_3()
                    .py_2()
                    .rounded_lg()
                    .bg(theme::user_bubble())
                    .child(SharedString::from(text.clone())),
            )
            .into_any_element(),

        ItemKind::AssistantMessage { text } => div()
            .line_height(relative(1.5))
            .child(markdown(("message", index), text.clone(), working_dir))
            .into_any_element(),

        ItemKind::Reasoning { text } => div()
            .flex()
            .flex_col()
            .gap_1()
            .pl_3()
            .border_l_2()
            .border_color(theme::border())
            .text_sm()
            .text_color(theme::muted())
            .child(div().font_weight(FontWeight::MEDIUM).child("Thinking"))
            .child(div().line_height(relative(1.5)).child(markdown(
                ("reasoning", index),
                text.clone(),
                working_dir,
            )))
            .into_any_element(),

        ItemKind::ToolCall {
            name,
            input,
            output,
            status,
            changes,
            images,
        } => {
            let (status_label, status_color) = tool_status(*status, awaiting_approval);
            // An edit's diff says what its output would ("file updated"),
            // so the output is shown only when there is something else to
            // learn from it: there is no diff, or the call failed.
            let output = output
                .clone()
                .filter(|_| changes.is_empty() || *status == ToolStatus::Failed);
            div()
                .rounded_md()
                .border_1()
                .border_color(theme::border())
                .bg(theme::surface())
                .text_sm()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .px_3()
                        .py_1p5()
                        .child(
                            div()
                                .flex_none()
                                .font_weight(FontWeight::MEDIUM)
                                .child(SharedString::from(name.clone())),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .font_family(theme::MONO_FONT)
                                .text_color(theme::muted())
                                .child(SharedString::from(input.clone())),
                        )
                        .child(
                            div()
                                .flex_none()
                                .text_color(status_color)
                                .child(status_label),
                        ),
                )
                .children(changes.iter().map(render_change))
                .when_some(output, |card, output| {
                    card.child(
                        div()
                            .px_3()
                            .py_2()
                            .border_t_1()
                            .border_color(theme::border())
                            .font_family(theme::MONO_FONT)
                            .text_xs()
                            .text_color(theme::muted())
                            .child(SharedString::from(output)),
                    )
                })
                .children(images.iter().map(|image| render_image(image, runtime)))
                .into_any_element()
        }

        ItemKind::Error { message } => div()
            .text_color(theme::danger())
            .child(SharedString::from(message.clone()))
            .into_any_element(),
    }
}
