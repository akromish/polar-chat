//! One open conversation: its transcript, its harness session, and the view
//! that draws them.

use std::fs;
use std::sync::Arc;

use anyhow::{Context as _, Result, bail};
use gpui::{
    AnyElement, Context, EventEmitter, FollowMode, FontWeight, ListAlignment, ListState,
    SharedString, Task, Window, div, list, prelude::*, px, relative,
};
use polar_core::{
    Harness, HarnessEvent, Item, ItemKind, Session, SessionHandle, SessionOptions, ThreadMeta,
    ThreadStore, ToolStatus, Transcript,
};

use crate::theme;
use crate::ui::{button, problem_banner};

pub const DEFAULT_TITLE: &str = "New chat";

/// Sent by the placeholder composer until text input exists.
const DEMO_MESSAGE: &str = "Show me the demo";

const MAX_TITLE_CHARS: usize = 60;
const CONTENT_WIDTH: f32 = 760.;

/// Emitted when the thread's title, session id or timestamps change.
pub struct MetaChanged;

pub struct ThreadView {
    meta: ThreadMeta,
    store: ThreadStore,
    /// `None` when the thread was made with a harness this build lacks.
    harness: Option<Arc<dyn Harness>>,
    transcript: Transcript,
    session: Option<Box<dyn Session>>,
    list_state: ListState,
    problem: Option<SharedString>,
    _events: Option<Task<()>>,
}

impl EventEmitter<MetaChanged> for ThreadView {}

impl ThreadView {
    pub fn new(meta: ThreadMeta, store: ThreadStore, harness: Option<Arc<dyn Harness>>) -> Self {
        let (items, problem) = match store.load_items(&meta.id) {
            Ok(items) => (items, None),
            Err(error) => (
                Vec::new(),
                Some(format!("Could not load this chat: {error:#}").into()),
            ),
        };
        let list_state = ListState::new(items.len(), ListAlignment::Top, px(1000.));
        list_state.set_follow_mode(FollowMode::Tail);

        Self {
            meta,
            store,
            harness,
            transcript: Transcript::from_items(items),
            session: None,
            list_state,
            problem,
            _events: None,
        }
    }

    pub fn meta(&self) -> &ThreadMeta {
        &self.meta
    }

    #[cfg(test)]
    pub(crate) fn transcript(&self) -> &Transcript {
        &self.transcript
    }

    pub(crate) fn send(&mut self, text: &str, cx: &mut Context<Self>) {
        if self.transcript.is_turn_active() {
            return;
        }
        self.problem = None;
        if let Err(error) = self.try_send(text, cx) {
            self.report(error);
        }
        cx.notify();
    }

    fn try_send(&mut self, text: &str, cx: &mut Context<Self>) -> Result<()> {
        if self.session.is_none() {
            self.start_session(cx)?;
        }
        let Some(session) = self.session.as_mut() else {
            bail!("the session did not start");
        };
        session.send(text)?;

        let index = self.transcript.items().len();
        let item = self.transcript.push_user_message(text);
        self.list_state.splice(index..index, 1);

        if self.meta.title == DEFAULT_TITLE {
            self.meta.title = title_from(text);
        }
        self.meta.touch();
        // The meta is saved first because that is what creates the thread's
        // folder the first time.
        self.save_meta(cx)?;
        self.store.append_item(&self.meta.id, &item)
    }

    fn start_session(&mut self, cx: &mut Context<Self>) -> Result<()> {
        let Some(harness) = self.harness.clone() else {
            bail!(
                "This chat uses the \"{}\" harness, which this build does not include.",
                self.meta.harness
            );
        };
        fs::create_dir_all(&self.meta.working_dir)
            .with_context(|| format!("creating {}", self.meta.working_dir.display()))?;

        let SessionHandle { session, events } = harness.start(SessionOptions {
            working_dir: self.meta.working_dir.clone(),
            model: self.meta.model.clone(),
            resume_session_id: self.meta.harness_session_id.clone(),
        })?;
        self.session = Some(session);
        self._events = Some(cx.spawn(async move |this, cx| {
            while let Ok(event) = events.recv().await {
                if this
                    .update(cx, |this, cx| this.on_event(event, cx))
                    .is_err()
                {
                    return;
                }
            }
            this.update(cx, |this, cx| this.on_session_closed(cx)).ok();
        }));
        Ok(())
    }

    fn on_event(&mut self, event: HarnessEvent, cx: &mut Context<Self>) {
        let mut meta_changed = false;
        match &event {
            HarnessEvent::SessionStarted { session_id } => {
                if self.meta.harness_session_id.as_deref() != Some(session_id) {
                    self.meta.harness_session_id = Some(session_id.clone());
                    meta_changed = true;
                }
            }
            HarnessEvent::TurnCompleted | HarnessEvent::Error { .. } => {
                self.meta.touch();
                meta_changed = true;
            }
            _ => {}
        }
        let touched_id = match &event {
            HarnessEvent::ItemStarted { item } | HarnessEvent::ItemCompleted { item } => {
                Some(item.id.clone())
            }
            HarnessEvent::TextDelta { item_id, .. } => Some(item_id.clone()),
            _ => None,
        };

        let count_before = self.transcript.items().len();
        let completed = self.transcript.apply(event);
        self.sync_list(count_before, touched_id.as_deref());

        let mut saved = Ok(());
        if let Some(item) = completed {
            saved = self.store.append_item(&self.meta.id, &item);
        }
        if meta_changed {
            saved = saved.and(self.save_meta(cx));
        }
        if let Err(error) = saved {
            self.report(error);
        }
        cx.notify();
    }

    /// Tells the list which rows were added and which existing row changed
    /// height, so it keeps its scroll position instead of starting over.
    fn sync_list(&mut self, count_before: usize, touched_id: Option<&str>) {
        let items = self.transcript.items();
        if items.len() > count_before {
            self.list_state
                .splice(count_before..count_before, items.len() - count_before);
        }
        let touched_index = touched_id.and_then(|id| items.iter().rposition(|item| item.id == id));
        if let Some(index) = touched_index.filter(|index| *index < count_before) {
            self.list_state.remeasure_items(index..index + 1);
        }
    }

    fn on_session_closed(&mut self, cx: &mut Context<Self>) {
        self.session = None;
        if self.transcript.is_turn_active() {
            self.on_event(
                HarnessEvent::Error {
                    message: "The harness stopped before finishing the turn.".into(),
                },
                cx,
            );
        }
    }

    fn interrupt(&mut self, cx: &mut Context<Self>) {
        if let Some(session) = self.session.as_mut()
            && let Err(error) = session.interrupt()
        {
            self.report(error);
            cx.notify();
        }
    }

    fn save_meta(&mut self, cx: &mut Context<Self>) -> Result<()> {
        self.store.save_meta(&self.meta)?;
        cx.emit(MetaChanged);
        Ok(())
    }

    fn report(&mut self, error: anyhow::Error) {
        self.problem = Some(format!("{error:#}").into());
    }

    fn harness_name(&self) -> SharedString {
        match &self.harness {
            Some(harness) => harness.name().to_owned().into(),
            None => format!("{} (not available)", self.meta.harness).into(),
        }
    }

    fn render_item(&self, index: usize) -> AnyElement {
        let Some(item) = self.transcript.items().get(index) else {
            return div().into_any_element();
        };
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
                    .child(render_item_body(item)),
            )
            .into_any_element()
    }

    fn render_composer(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let turn_active = self.transcript.is_turn_active();
        let action = if turn_active {
            button("stop", "Stop").on_click(cx.listener(|this, _, _, cx| this.interrupt(cx)))
        } else {
            button("send-demo", "Send demo message")
                .on_click(cx.listener(|this, _, _, cx| this.send(DEMO_MESSAGE, cx)))
        };
        let hint: SharedString = if turn_active {
            format!("{} is responding…", self.harness_name()).into()
        } else {
            "Text input is not built yet. This sends a fixed message.".into()
        };

        div()
            .flex()
            .flex_none()
            .items_center()
            .gap_3()
            .px_4()
            .py_3()
            .border_t_1()
            .border_color(theme::border())
            .child(action)
            .child(div().text_sm().text_color(theme::muted()).child(hint))
    }
}

impl Render for ThreadView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let header = div()
            .flex()
            .flex_none()
            .items_baseline()
            .gap_3()
            .px_6()
            .py_3()
            .border_b_1()
            .border_color(theme::border())
            .child(
                div()
                    .font_weight(FontWeight::MEDIUM)
                    .truncate()
                    .child(SharedString::from(self.meta.title.clone())),
            )
            .child(
                div()
                    .flex_none()
                    .text_sm()
                    .text_color(theme::muted())
                    .child(self.harness_name()),
            );

        let transcript = if self.transcript.items().is_empty() {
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
                cx.processor(|this, index: usize, _window, _cx| this.render_item(index)),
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
            .children(self.problem.clone().map(problem_banner))
            .child(self.render_composer(cx))
    }
}

fn render_item_body(item: &Item) -> AnyElement {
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
            .child(SharedString::from(text.clone()))
            .into_any_element(),

        ItemKind::ToolCall {
            name,
            input,
            output,
            status,
        } => {
            let (status_label, status_color) = match status {
                ToolStatus::Running => ("running", theme::muted()),
                ToolStatus::Succeeded => ("done", theme::success()),
                ToolStatus::Failed => ("failed", theme::danger()),
            };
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
                .when_some(output.clone(), |card, output| {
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
                .into_any_element()
        }

        ItemKind::Error { message } => div()
            .text_color(theme::danger())
            .child(SharedString::from(message.clone()))
            .into_any_element(),
    }
}

/// A sidebar title from the first message: its first line, cut to a
/// reasonable length.
fn title_from(text: &str) -> String {
    let first_line = text.lines().next().unwrap_or_default().trim();
    if first_line.is_empty() {
        return DEFAULT_TITLE.to_owned();
    }
    let mut title: String = first_line.chars().take(MAX_TITLE_CHARS).collect();
    if first_line.chars().count() > MAX_TITLE_CHARS {
        title.push('…');
    }
    title
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn title_is_the_first_line() {
        assert_eq!(title_from("  Fix the build\nand more"), "Fix the build");
    }

    #[test]
    fn long_titles_are_cut_with_an_ellipsis() {
        let title = title_from(&"é".repeat(MAX_TITLE_CHARS + 5));
        assert_eq!(title.chars().count(), MAX_TITLE_CHARS + 1);
        assert!(title.ends_with('…'));
    }

    #[test]
    fn exactly_max_length_is_not_cut() {
        let text = "a".repeat(MAX_TITLE_CHARS);
        assert_eq!(title_from(&text), text);
    }

    #[test]
    fn blank_message_keeps_the_default_title() {
        assert_eq!(title_from("  \n"), DEFAULT_TITLE);
    }
}
