use std::time::Duration;

use gpui::{
    AnyElement, App, Div, FocusHandle, FontWeight, Rgba, Role, SharedString, Stateful, Window, div,
    prelude::*, px,
};
use polar_core::delegation::{Ended, Outline};
use polar_core::{Activity, ChatRef, HarnessId, ThreadId, duration_label};

use crate::theme;
use crate::ui::{
    Control, Icon, OpenChat, attachment_chip, button, chip_icon, control, harness_logo, icon, pane,
    title_text, working,
};

const ROW_HEIGHT: f32 = 32.;

const MAX_HEIGHT: f32 = 178.;

const PARENT_MAX_WIDTH: f32 = 200.;

const SENDER_MAX_WIDTH: f32 = 320.;

const RUNS_ON_MAX_WIDTH: f32 = 220.;

const GIVES_WAY: f32 = 1000.;

const INDENT: f32 = 20.;

const DEEPEST_INDENT: usize = 4;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Subagent {
    pub chat: ChatRef,
    pub harness: HarnessId,
    pub runs_on: SharedString,
    pub activity: Activity,
    pub outline: Option<Outline>,
    pub depth: usize,
    pub is_awaited: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Family {
    pub parent: Option<ChatRef>,
    pub subagents: Vec<Subagent>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Standing {
    Asks,
    Works,
    Done,
    Failed,
    Stopped,
    CutOff,
}

impl Standing {
    fn of(activity: Activity, outline: Option<&Outline>) -> Option<Self> {
        Some(match (activity, &outline?.ended) {
            (Activity::Working, _) => Self::Works,
            (Activity::Asking, _) => Self::Asks,
            (Activity::Idle, Ended::Finished) => Self::Done,
            (Activity::Idle, Ended::Failed(_)) => Self::Failed,
            (Activity::Idle, Ended::Stopped) => Self::Stopped,
            (Activity::Idle, Ended::CutOff) => Self::CutOff,
        })
    }

    fn word(self) -> &'static str {
        match self {
            Self::Asks => "needs your answer",
            Self::Works => "working",
            Self::Done => "done",
            Self::Failed => "failed",
            Self::Stopped => "stopped",
            Self::CutOff => "cut off",
        }
    }

    fn color(self) -> Rgba {
        match self {
            Self::Asks => theme::accent(),
            Self::Failed => theme::danger(),
            Self::Works | Self::Done | Self::Stopped | Self::CutOff => theme::muted(),
        }
    }

    fn mark(self) -> AnyElement {
        match self {
            Self::Works => working(px(theme::COMPACT_ICON_SIZE), theme::muted()).into_any_element(),
            _ => div()
                .flex_none()
                .text_color(self.color())
                .child(self.word())
                .into_any_element(),
        }
    }
}

impl Subagent {
    fn standing(&self) -> Option<Standing> {
        Standing::of(self.activity, self.outline.as_ref())
    }

    fn name(&self) -> String {
        let title = self.chat.title.as_str();
        let standing = self.standing().map(Standing::word);
        let parts = [Some(title), Some(self.runs_on.as_ref()), standing];
        let parts: Vec<&str> = parts.into_iter().flatten().collect();
        parts.join(", ")
    }
}

impl Family {
    pub fn awaited(&self) -> impl Iterator<Item = &Subagent> {
        self.subagents.iter().filter(|subagent| subagent.is_awaited)
    }

    pub fn summary(&self) -> Option<SharedString> {
        let count = self.subagents.len();
        let standings: Option<Vec<Standing>> =
            self.subagents.iter().map(Subagent::standing).collect();
        let mut standings = match (count, standings) {
            (0, _) => return None,
            (1, None) => return Some("1 subagent".into()),
            (_, None) => return Some(format!("{count} subagents").into()),
            (_, Some(standings)) => standings,
        };
        standings.sort();
        let counted: Vec<String> = standings
            .chunk_by(|one, other| one == other)
            .map(|alike| match (alike[0], alike.len()) {
                (Standing::Asks, 2..) => format!("{} need your answer", alike.len()),
                (standing, count) => format!("{count} {}", standing.word()),
            })
            .collect();
        Some(counted.join(", ").into())
    }
}

pub fn progress(activity: Activity, outline: Option<&Outline>) -> Option<Div> {
    let standing = Standing::of(activity, outline)?;
    let time = outline.and_then(|outline| outline.worked_for);
    let time = time.filter(|_| standing != Standing::Asks);
    let told = |time: Duration| duration_label(time.as_millis() as u64);
    Some(
        div()
            .flex_none()
            .flex()
            .items_center()
            .gap_1p5()
            .text_size(px(theme::LABEL_SIZE))
            .text_color(theme::muted())
            .child(standing.mark())
            .children(time.map(told)),
    )
}

fn opens(link: Control, chat: &ThreadId) -> Control {
    let chat = chat.clone();
    link.on_click(move |_, window, cx| {
        window.dispatch_action(Box::new(OpenChat(chat.clone())), cx);
    })
}

pub fn parent_link(parent: &ChatRef) -> Div {
    let name = format!("Back to {}", parent.title);
    let link = control("parent-chat", Role::Link, name)
        .min_w_0()
        .max_w(px(PARENT_MAX_WIDTH))
        .with_room_for_focus()
        .rounded(px(theme::SMALL_RADIUS))
        .text_color(theme::muted())
        .hover(|link| link.text_color(theme::text()))
        .child(title_text(parent.title.clone()));
    div()
        .min_w_0()
        .flex()
        .items_center()
        .gap_2()
        .child(opens(link, &parent.id))
        .child(
            icon(Icon::ChevronRight)
                .size(px(theme::SMALL_ICON_SIZE))
                .text_color(theme::muted()),
        )
}

pub fn sent_from(index: usize, chat: &ChatRef, title: SharedString) -> Control {
    let link = control(
        ("sent-from", index),
        Role::Link,
        format!("Sent from {title}"),
    )
    .max_w(px(SENDER_MAX_WIDTH))
    .flex()
    .items_center()
    .gap_1p5()
    .with_room_for_focus()
    .rounded(px(theme::SMALL_RADIUS))
    .text_size(px(theme::LABEL_SIZE))
    .text_color(theme::muted())
    .hover(|link| link.text_color(theme::text()))
    .child(
        icon(Icon::Chat)
            .size(px(theme::COMPACT_ICON_SIZE))
            .text_color(theme::muted()),
    )
    .child(title_text(format!("From {title}")));
    opens(link, &chat.id)
}

pub fn chat_chip(index: usize, chat: &ChatRef, title: SharedString) -> Control {
    let link = control(
        ("mentioned-chat", index),
        Role::Link,
        format!("Open {title}"),
    )
    .rounded(px(theme::CARD_RADIUS))
    .child(attachment_chip(
        chip_icon(Icon::Chat),
        title,
        Some(CHAT.to_owned()),
    ));
    opens(link, &chat.id)
}

pub const CHAT: &str = "Chat";

pub fn reported_back(chats: &[ChatRef]) -> String {
    match chats {
        [only] => format!("\u{201c}{}\u{201d} reported back", only.title),
        chats => format!("{} chats reported back", chats.len()),
    }
}

fn subagent_row(
    index: usize,
    subagent: &Subagent,
    on_stop: impl Fn(&ThreadId, &mut Window, &mut App) + 'static,
) -> Div {
    let show = control(("show-subagent", index), Role::Button, subagent.name())
        .flex_1()
        .min_w_0()
        .flex()
        .items_center()
        .gap_2()
        .with_room_for_focus()
        .rounded(px(theme::CONTROL_RADIUS))
        .children(harness_logo(subagent.harness.as_str()))
        .child(title_text(subagent.chat.title.clone()).flex_auto())
        .child(
            div()
                .min_w_0()
                .flex_shrink(GIVES_WAY)
                .max_w(px(RUNS_ON_MAX_WIDTH))
                .truncate()
                .text_color(theme::muted())
                .child(subagent.runs_on.clone()),
        )
        .children(subagent.standing().map(Standing::mark));
    let stop = stop_button(index, subagent, on_stop);
    div()
        .flex()
        .items_center()
        .gap_2()
        .min_h(px(ROW_HEIGHT))
        .pl_3()
        .pr(match stop {
            Some(_) => px(6.),
            None => px(12.),
        })
        .child(opens(show, &subagent.chat.id))
        .children(stop)
}

fn stop_button(
    index: usize,
    subagent: &Subagent,
    on_stop: impl Fn(&ThreadId, &mut Window, &mut App) + 'static,
) -> Option<Control> {
    let chat = subagent.chat.id.clone();
    (subagent.activity != Activity::Idle).then(|| {
        button(("stop-subagent", index), "Stop")
            .flex_none()
            .px_2()
            .py_0p5()
            .on_click(move |_, window, cx| on_stop(&chat, window, cx))
    })
}

pub fn subagents_box(
    family: &Family,
    on_stop: impl Fn(&ThreadId, &mut Window, &mut App) + Clone + 'static,
) -> Option<AnyElement> {
    family.awaited().next()?;
    let rows = family
        .awaited()
        .enumerate()
        .map(|(index, subagent)| subagent_row(index, subagent, on_stop.clone()));
    Some(
        div()
            .id("subagents")
            .role(Role::Group)
            .aria_label(SUBAGENTS)
            .max_h(px(MAX_HEIGHT))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .py_1()
            .rounded(px(theme::CARD_RADIUS))
            .border_1()
            .border_color(theme::border())
            .bg(theme::surface())
            .text_size(px(theme::LABEL_SIZE))
            .children(rows)
            .into_any_element(),
    )
}

fn listed_subagent(
    index: usize,
    subagent: &Subagent,
    on_stop: impl Fn(&ThreadId, &mut Window, &mut App) + 'static,
) -> Div {
    let said = subagent
        .outline
        .as_ref()
        .and_then(|outline| outline.said.clone());
    let detail = match said {
        Some(said) => format!("{} \u{b7} {said}", subagent.runs_on).into(),
        None => subagent.runs_on.clone(),
    };
    let show = control(("list-subagent", index), Role::Button, subagent.name())
        .flex_1()
        .min_w_0()
        .flex()
        .items_center()
        .gap_2()
        .px_2()
        .py_1p5()
        .rounded(px(theme::CONTROL_RADIUS))
        .hover(|row| row.bg(theme::hover()))
        .children(harness_logo(subagent.harness.as_str()))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(title_text(subagent.chat.title.clone()).flex_1())
                        .children(progress(subagent.activity, subagent.outline.as_ref())),
                )
                .child(
                    div()
                        .truncate()
                        .text_size(px(theme::SMALL_SIZE))
                        .text_color(theme::muted())
                        .child(detail),
                ),
        );
    div()
        .flex_none()
        .flex()
        .items_center()
        .gap_2()
        .pl(px(INDENT * subagent.depth.min(DEEPEST_INDENT) as f32))
        .child(opens(show, &subagent.chat.id))
        .children(stop_button(index, subagent, on_stop))
}

pub fn subagents_list(
    family: &Family,
    focus: &FocusHandle,
    on_stop: impl Fn(&ThreadId, &mut Window, &mut App) + Clone + 'static,
) -> Stateful<Div> {
    let rows = family
        .subagents
        .iter()
        .enumerate()
        .map(|(index, subagent)| listed_subagent(index, subagent, on_stop.clone()));
    let summary = family.summary();
    pane("all-subagents", Role::Region, SUBAGENTS, focus)
        .size_full()
        .overflow_y_scroll()
        .flex()
        .flex_col()
        .gap_0p5()
        .p_2()
        .child(
            div()
                .flex_none()
                .px_2()
                .py_1p5()
                .text_size(px(theme::LABEL_SIZE))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme::muted())
                .child(summary.unwrap_or_else(|| "This chat has no subagents.".into())),
        )
        .children(rows)
}

pub const SUBAGENTS: &str = "Subagents";
