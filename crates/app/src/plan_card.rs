use gpui::{AnyElement, Role, SharedString, div, prelude::*, px};
use polar_core::{PlanStatus, PlanStep};

use crate::composer;
use crate::theme;
use crate::ui::{Icon, icon, working};

const ROW_HEIGHT: f32 = 20.;

const DOT_SIZE: f32 = 8.;

pub fn plan_card(steps: &[PlanStep], is_waiting: bool) -> Option<AnyElement> {
    if steps.is_empty() {
        return None;
    }
    let card = div()
        .id("plan")
        .role(Role::List)
        .aria_label(progress(steps))
        .mt_2()
        .px_3()
        .py_2()
        .flex()
        .flex_col()
        .gap_1()
        .rounded(px(theme::CARD_RADIUS))
        .border_1()
        .border_color(theme::border())
        .bg(theme::surface())
        .text_size(px(theme::TEXT_SIZE))
        .line_height(px(ROW_HEIGHT))
        .children(
            steps
                .iter()
                .enumerate()
                .map(|(index, step)| row(index, step, is_waiting)),
        );
    let column = composer::column().child(card);
    let centered = div().w_full().flex().justify_center().child(column);
    Some(centered.into_any_element())
}

fn row(index: usize, step: &PlanStep, is_waiting: bool) -> impl IntoElement {
    let color = match step.status {
        PlanStatus::Working => theme::text(),
        PlanStatus::Pending | PlanStatus::Done => theme::muted(),
    };
    div()
        .id(("plan-step", index))
        .role(Role::ListItem)
        .aria_label(format!("{}, {}", step.text, word(step.status)))
        .flex()
        .gap_2()
        .text_color(color)
        .child(
            div()
                .flex_none()
                .w(px(theme::COMPACT_ICON_SIZE))
                .h(px(ROW_HEIGHT))
                .flex()
                .items_center()
                .justify_center()
                .child(mark(step.status, is_waiting)),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(SharedString::from(step.text.clone())),
        )
}

fn mark(status: PlanStatus, is_waiting: bool) -> AnyElement {
    let dot = div().size(px(DOT_SIZE)).rounded_full();
    match status {
        PlanStatus::Pending => dot
            .border_1()
            .border_color(theme::muted())
            .into_any_element(),
        PlanStatus::Working if is_waiting => dot.bg(theme::text()).into_any_element(),
        PlanStatus::Working => {
            working(px(theme::COMPACT_ICON_SIZE), theme::text()).into_any_element()
        }
        PlanStatus::Done => icon(Icon::Check)
            .size(px(theme::COMPACT_ICON_SIZE))
            .text_color(theme::muted())
            .into_any_element(),
    }
}

fn word(status: PlanStatus) -> &'static str {
    match status {
        PlanStatus::Pending => "to do",
        PlanStatus::Working => "in progress",
        PlanStatus::Done => "done",
    }
}

fn progress(steps: &[PlanStep]) -> String {
    let done = steps
        .iter()
        .filter(|step| step.status == PlanStatus::Done)
        .count();
    format!("Plan, {done} of {} done", steps.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_counts_what_is_done() {
        let step = |status| PlanStep {
            text: "Look".into(),
            status,
        };
        let steps = [PlanStatus::Done, PlanStatus::Working, PlanStatus::Pending].map(step);
        assert_eq!(progress(&steps), "Plan, 1 of 3 done");
        assert!(plan_card(&[], false).is_none());
    }
}
