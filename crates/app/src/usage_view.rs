use std::sync::Arc;

use gpui::{
    Context, Div, EventEmitter, FocusHandle, FontWeight, SharedString, Window, div, pattern_slash,
    prelude::*, px, relative,
};
use polar_core::{
    Harness, HarnessId, HarnessRegistry, Outlook, UsageLimit, countdown_label, now_millis,
};

use crate::theme;
use crate::ui::{harness_logo, modal};

const LABEL_WIDTH: f32 = 160.;
const BAR_HEIGHT: f32 = 24.;
const MARK_WIDTH: f32 = 2.;
const MARK_GAP: f32 = 3.;

pub struct UsageClosed;

struct Report {
    harness: Arc<dyn Harness>,
    limits: Option<Vec<UsageLimit>>,
    problem: Option<SharedString>,
}

pub struct UsageView {
    reports: Vec<Report>,
    focus: FocusHandle,
}

impl EventEmitter<UsageClosed> for UsageView {}

impl UsageView {
    pub fn new(harnesses: &HarnessRegistry, cx: &mut Context<Self>) -> Self {
        Self {
            reports: harnesses
                .iter()
                .filter(|harness| harness.capabilities().usage)
                .map(|harness| Report {
                    harness: harness.clone(),
                    limits: None,
                    problem: None,
                })
                .collect(),
            focus: cx.focus_handle(),
        }
    }

    pub fn has_reports(&self) -> bool {
        !self.reports.is_empty()
    }

    pub fn focus_handle(&self) -> FocusHandle {
        self.focus.clone()
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        for report in &self.reports {
            let id = report.harness.id();
            let harness = report.harness.clone();
            let reading = cx
                .background_executor()
                .spawn(async move { harness.usage() });
            cx.spawn(async move |this, cx| {
                let read = reading.await;
                this.update(cx, |this, cx| this.loaded(&id, read, cx)).ok();
            })
            .detach();
        }
    }

    fn loaded(
        &mut self,
        id: &HarnessId,
        read: anyhow::Result<Vec<UsageLimit>>,
        cx: &mut Context<Self>,
    ) {
        let Some(report) = self
            .reports
            .iter_mut()
            .find(|report| report.harness.id() == *id)
        else {
            return;
        };
        match read {
            Ok(limits) => {
                report.limits = Some(limits);
                report.problem = None;
            }
            Err(error) => {
                report.limits = None;
                report.problem = Some(format!("Could not read usage: {error:#}").into());
            }
        }
        cx.notify();
    }

    #[cfg(test)]
    pub(crate) fn limits_of(&self, id: &str) -> Option<&[UsageLimit]> {
        self.reports
            .iter()
            .find(|report| report.harness.id().as_str() == id)?
            .limits
            .as_deref()
    }

    #[cfg(test)]
    pub(crate) fn problem_of(&self, id: &str) -> Option<SharedString> {
        self.reports
            .iter()
            .find(|report| report.harness.id().as_str() == id)?
            .problem
            .clone()
    }
}

fn percent_left(limit: &UsageLimit) -> String {
    format!("{:.0}%", limit.share_left() * 100.)
}

fn bar(limit: &UsageLimit, now: u64) -> Div {
    let left = limit.share_left() as f32;
    let mark = limit.share_of_time_left(now).map(|time_left| {
        div()
            .absolute()
            .top_0()
            .bottom_0()
            .left(relative(time_left as f32))
            .ml(px(-(MARK_WIDTH / 2. + MARK_GAP)))
            .px(px(MARK_GAP))
            .bg(theme::surface())
            .child(div().w(px(MARK_WIDTH)).h_full().bg(theme::text()))
    });
    div()
        .relative()
        .h(px(BAR_HEIGHT))
        .rounded(px(theme::CONTROL_RADIUS))
        .overflow_hidden()
        .bg(theme::button())
        .child(
            div()
                .absolute()
                .inset_0()
                .rounded(px(theme::CONTROL_RADIUS))
                .bg(pattern_slash(theme::button_hover(), 2., 6.)),
        )
        .child(
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .left_0()
                .w(relative(left))
                .rounded(px(theme::CONTROL_RADIUS))
                .bg(theme::muted()),
        )
        .children(mark)
}

fn limit_card(limit: &UsageLimit, now: u64) -> Div {
    let outlook = limit.outlook(now).map(|outlook| match outlook {
        Outlook::Lasts => (theme::muted(), "Lasts until it resets".to_owned()),
        Outlook::RunsOutIn(millis) => (
            theme::text(),
            format!("Runs out in {} at this pace", countdown_label(millis)),
        ),
        Outlook::UsedUp => (theme::danger(), "Used up".to_owned()),
    });
    let reset = limit.millis_until_reset(now).map(|left| match left {
        0 => "Resets now".to_owned(),
        left => format!("Resets in {}", countdown_label(left)),
    });

    div()
        .flex_none()
        .flex()
        .items_center()
        .gap_6()
        .p_4()
        .rounded(px(theme::CARD_RADIUS))
        .border_1()
        .border_color(theme::border())
        .bg(theme::surface())
        .child(
            div()
                .flex_none()
                .w(px(LABEL_WIDTH))
                .flex()
                .flex_col()
                .gap_0p5()
                .text_size(px(theme::LABEL_SIZE))
                .child(
                    div()
                        .truncate()
                        .child(SharedString::from(limit.name.clone())),
                )
                .child(
                    div()
                        .flex()
                        .items_end()
                        .gap_1p5()
                        .child(
                            div()
                                .text_xl()
                                .font_weight(FontWeight::MEDIUM)
                                .child(percent_left(limit)),
                        )
                        .child(div().pb_0p5().text_color(theme::muted()).child("left")),
                ),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap_1p5()
                .child(bar(limit, now))
                .child(
                    div()
                        .flex()
                        .justify_between()
                        .gap_4()
                        .text_size(px(theme::SMALL_SIZE))
                        .child(div().children(
                            outlook.map(|(color, words)| div().text_color(color).child(words)),
                        ))
                        .children(reset.map(|reset| {
                            div().flex_none().text_color(theme::muted()).child(reset)
                        })),
                ),
        )
}

fn note(text: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(theme::LABEL_SIZE))
        .text_color(theme::muted())
        .child(text.into())
}

fn render_report(report: &Report, now: u64) -> Div {
    let name = report.harness.name().to_owned();
    let section = div().flex_none().flex().flex_col().gap_2().child(
        div()
            .flex()
            .items_center()
            .gap_2()
            .pb_1()
            .text_size(px(theme::LABEL_SIZE))
            .font_weight(FontWeight::MEDIUM)
            .children(harness_logo(report.harness.id().as_str()))
            .child(SharedString::from(name.clone())),
    );
    match (&report.problem, &report.limits) {
        (Some(problem), _) => section.child(note(problem.clone()).text_color(theme::danger())),
        (None, None) => section.child(note("Reading usage\u{2026}")),
        (None, Some(limits)) if limits.is_empty() => {
            section.child(note(format!("{name} reports no limits for this account.")))
        }
        (None, Some(limits)) => section
            .children(limits.iter().map(|limit| limit_card(limit, now)))
            .child(
                div()
                    .pt_1()
                    .text_size(px(theme::SMALL_SIZE))
                    .text_color(theme::muted())
                    .child("The line across a bar shows how much time is left before it resets."),
            ),
    }
}

impl Render for UsageView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let now = now_millis();
        let view = cx.entity().downgrade();
        let reports = div()
            .id("usage-reports")
            .size_full()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_6()
            .pt_2()
            .children(self.reports.iter().map(|report| render_report(report, now)));
        modal(
            "Usage",
            &self.focus,
            false,
            move |_, cx| {
                view.update(cx, |_, cx| cx.emit(UsageClosed)).ok();
            },
            div().child(reports),
        )
    }
}
