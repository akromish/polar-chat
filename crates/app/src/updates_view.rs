use std::sync::Arc;

use anyhow::Result;
use gpui::{
    AnyElement, ClipboardItem, Context, Div, ElementId, EventEmitter, FocusHandle, FontWeight,
    Rgba, SharedString, Task, Window, div, prelude::*, px,
};
use polar_core::{Harness, HarnessId, HarnessRegistry, How, Offer, UpdateChecks, Version};

use crate::theme;
use crate::ui::{
    COPIED_FOR, Icon, button, compact_icon_button, harness_logo, modal, selectable_text,
};

const THIS_MACHINE: &str = "This Mac";

pub type FindOffer = Arc<dyn Fn(&dyn Harness) -> Result<Option<Offer>> + Send + Sync>;

pub enum UpdatesEvent {
    Closed,
    Updated(Target),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub machine: Option<String>,
    pub harness: HarnessId,
}

impl Target {
    fn element(&self, what: &str) -> ElementId {
        let machine = self.machine.as_deref().unwrap_or_default();
        ElementId::Name(format!("{what}-{}-{machine}", self.harness).into())
    }

    fn named(&self, harness: &str) -> String {
        match &self.machine {
            Some(machine) => format!("{harness} on {machine}"),
            None => harness.to_owned(),
        }
    }
}

enum State {
    Resting,
    Updating,
    Updated(Version),
    Failed(String),
}

struct Row {
    harness: Arc<dyn Harness>,
    offer: Option<Offer>,
    state: State,
    updates_ended: usize,
}

impl Row {
    fn new(harness: Arc<dyn Harness>) -> Self {
        Self {
            harness,
            offer: None,
            state: State::Resting,
            updates_ended: 0,
        }
    }

    fn is_updating(&self) -> bool {
        matches!(self.state, State::Updating)
    }
}

struct Site {
    machine: Option<String>,
    is_online: bool,
    rows: Vec<Row>,
}

impl Site {
    fn target(&self, row: &Row) -> Target {
        Target {
            machine: self.machine.clone(),
            harness: row.harness.id(),
        }
    }

    fn offered(&self) -> impl Iterator<Item = &Row> {
        self.rows
            .iter()
            .filter(|row| row.offer.is_some() && (self.is_online || row.is_updating()))
    }

    fn shown(&self) -> Vec<&Row> {
        self.rows
            .iter()
            .filter(|row| match row.state {
                State::Updated(_) | State::Updating => true,
                State::Resting | State::Failed(_) => self.is_online && row.offer.is_some(),
            })
            .collect()
    }
}

pub struct UpdatesView {
    sites: Vec<Site>,
    find_offer: FindOffer,
    checks: UpdateChecks,
    copied: Option<(Target, Task<()>)>,
    focus: FocusHandle,
}

impl EventEmitter<UpdatesEvent> for UpdatesView {}

impl UpdatesView {
    pub fn new(
        harnesses: &HarnessRegistry,
        find_offer: FindOffer,
        checks: UpdateChecks,
        cx: &mut Context<Self>,
    ) -> Self {
        let here = Site {
            machine: None,
            is_online: true,
            rows: harnesses.iter().cloned().map(Row::new).collect(),
        };
        Self {
            sites: vec![here],
            find_offer,
            checks,
            copied: None,
            focus: cx.focus_handle(),
        }
    }

    pub fn has_offers(&self) -> bool {
        self.sites
            .iter()
            .any(|site| site.offered().next().is_some())
    }

    pub fn focus_handle(&self) -> FocusHandle {
        self.focus.clone()
    }

    pub fn choose_checks(&mut self, checks: UpdateChecks, cx: &mut Context<Self>) {
        self.checks = checks;
        match checks {
            UpdateChecks::On => self.look(cx),
            UpdateChecks::Off => {
                let rows = self.sites.iter_mut().flat_map(|site| &mut site.rows);
                for row in rows.filter(|row| !row.is_updating()) {
                    row.offer = None;
                    row.state = State::Resting;
                }
            }
        }
        cx.notify();
    }

    pub fn forget_finished(&mut self) {
        for row in self.sites.iter_mut().flat_map(|site| &mut site.rows) {
            if let State::Updated(_) = row.state {
                row.state = State::Resting;
            }
        }
    }

    fn site(&mut self, machine: &str) -> &mut Site {
        let known = |site: &Site| site.machine.as_deref() == Some(machine);
        let at = self.sites.iter().position(known).unwrap_or_else(|| {
            self.sites.push(Site {
                machine: Some(machine.to_owned()),
                is_online: false,
                rows: Vec::new(),
            });
            self.sites.len() - 1
        });
        &mut self.sites[at]
    }

    pub fn set_online(&mut self, machine: &str, is_online: bool, cx: &mut Context<Self>) {
        self.site(machine).is_online = is_online;
        cx.notify();
    }

    pub fn set_harnesses(
        &mut self,
        machine: &str,
        harnesses: &HarnessRegistry,
        cx: &mut Context<Self>,
    ) {
        let site = self.site(machine);
        let mut before = std::mem::take(&mut site.rows);
        for harness in harnesses.iter() {
            let known = before
                .iter()
                .position(|row| row.harness.id() == harness.id());
            site.rows.push(match known {
                Some(at) => Row {
                    harness: harness.clone(),
                    ..before.swap_remove(at)
                },
                None => Row::new(harness.clone()),
            });
        }
        let targets: Vec<Target> = site.rows.iter().map(|row| site.target(row)).collect();
        for target in targets {
            self.look_at(target, cx);
        }
        cx.notify();
    }

    pub fn forget_machine(&mut self, machine: &str, cx: &mut Context<Self>) {
        self.sites
            .retain(|site| site.machine.as_deref() != Some(machine));
        cx.notify();
    }

    pub fn look(&mut self, cx: &mut Context<Self>) {
        let targets: Vec<Target> = self
            .sites
            .iter()
            .filter(|site| site.is_online)
            .flat_map(|site| site.rows.iter().map(|row| site.target(row)))
            .collect();
        for target in targets {
            self.look_at(target, cx);
        }
    }

    fn look_at(&mut self, target: Target, cx: &mut Context<Self>) {
        if self.checks == UpdateChecks::Off {
            return;
        }
        let find_offer = self.find_offer.clone();
        let Some(row) = self.row(&target).filter(|row| !row.is_updating()) else {
            return;
        };
        let (harness, updates_ended) = (row.harness.clone(), row.updates_ended);
        let looking = cx.background_spawn(async move { find_offer(harness.as_ref()) });
        cx.spawn(async move |this, cx| {
            if let Ok(offer) = looking.await {
                this.update(cx, |this, cx| {
                    this.found(&target, updates_ended, offer, cx);
                })
                .ok();
            }
        })
        .detach();
    }

    fn row(&mut self, target: &Target) -> Option<&mut Row> {
        let mut sites = self.sites.iter_mut();
        let site = sites.find(|site| site.machine == target.machine)?;
        let mut rows = site.rows.iter_mut();
        rows.find(|row| row.harness.id() == target.harness)
    }

    fn found(
        &mut self,
        target: &Target,
        updates_ended: usize,
        offer: Option<Offer>,
        cx: &mut Context<Self>,
    ) {
        if self.checks == UpdateChecks::Off {
            return;
        }
        let Some(row) = self.row(target) else {
            return;
        };
        if row.is_updating() || row.updates_ended != updates_ended || row.offer == offer {
            return;
        }
        row.offer = offer;
        row.state = State::Resting;
        cx.notify();
    }

    pub fn update_harness(&mut self, target: &Target, cx: &mut Context<Self>) {
        let Some(row) = self.row(target).filter(|row| !row.is_updating()) else {
            return;
        };
        let Some(offer) = row.offer.filter(|offer| offer.how == How::ByTheApp) else {
            return;
        };
        row.state = State::Updating;
        let (target, harness) = (target.clone(), row.harness.clone());
        let updating = cx.background_spawn(async move { harness.update(offer.latest) });
        cx.spawn(async move |this, cx| {
            let ended = updating.await;
            this.update(cx, |this, cx| this.update_ended(target, ended, cx))
                .ok();
        })
        .detach();
        cx.notify();
    }

    fn update_ended(&mut self, target: Target, ended: Result<Version>, cx: &mut Context<Self>) {
        let Some(row) = self.row(&target) else {
            return;
        };
        row.updates_ended += 1;
        match ended {
            Ok(version) => {
                row.offer = None;
                row.state = State::Updated(version);
                cx.emit(UpdatesEvent::Updated(target));
            }
            Err(error) => {
                row.state = State::Failed(format!("{error:#}"));
                self.look_at(target, cx);
            }
        }
        cx.notify();
    }

    fn copy(&mut self, target: &Target, command: &'static str, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(command.into()));
        let reset = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(COPIED_FOR).await;
            this.update(cx, |this, cx| {
                this.copied = None;
                cx.notify();
            })
            .ok();
        });
        self.copied = Some((target.clone(), reset));
        cx.notify();
    }

    fn render_command(
        &self,
        target: &Target,
        name: &str,
        command: &'static str,
        cx: &Context<Self>,
    ) -> Div {
        let copied = self.copied.as_ref();
        let (glyph, hint) = match copied.is_some_and(|(copied, _)| copied == target) {
            true => (Icon::Check, "Copied".to_owned()),
            false => (Icon::Copy, format!("Copy the command for {name}")),
        };
        let copy = cx.listener({
            let target = target.clone();
            move |this, _: &_, _, cx| this.copy(&target, command, cx)
        });
        let where_to = match &target.machine {
            Some(machine) => format!("Run this in a terminal on {machine} to update:"),
            None => "Run this in a terminal to update:".to_owned(),
        };
        div().flex().flex_col().gap_1().child(note(where_to)).child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .min_w_0()
                        .font_family(theme::MONO_FONT)
                        .text_size(px(theme::SMALL_SIZE))
                        .child(selectable_text(
                            target.element("command"),
                            command,
                            theme::selection(),
                        )),
                )
                .child(
                    compact_icon_button(target.element("copy-command"), glyph, hint).on_click(copy),
                ),
        )
    }

    fn render_row(&self, target: &Target, row: &Row, cx: &Context<Self>) -> Div {
        let name = target.named(row.harness.name());
        let versions = match (&row.state, row.offer) {
            (State::Updated(version), _) => version.to_string(),
            (_, Some(offer)) => format!("{} \u{2192} {}", offer.installed, offer.latest),
            (_, None) => String::new(),
        };
        let update = |label: &'static str, does: &str| {
            let target = target.clone();
            button(target.element("update"), label)
                .aria_label(format!("{does} {name}"))
                .on_click(cx.listener(move |this, _, _, cx| this.update_harness(&target, cx)))
                .into_any_element()
        };
        let command = row.offer.and_then(|offer| match offer.how {
            How::ByHand(command) => Some(command),
            How::ByTheApp => None,
        });
        let end = match &row.state {
            State::Updating => Some(status("updating", theme::muted())),
            State::Updated(_) => Some(status("updated", theme::success())),
            State::Failed(_) => Some(update("Try again", "Try again to update")),
            State::Resting if command.is_some() => None,
            State::Resting => Some(update("Update", "Update")),
        };
        let problem = match &row.state {
            State::Failed(problem) => Some(render_problem(target, problem)),
            _ => None,
        };
        div()
            .flex_none()
            .flex()
            .flex_col()
            .gap_2()
            .p_4()
            .rounded(px(theme::CARD_RADIUS))
            .border_1()
            .border_color(theme::border())
            .bg(theme::surface())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .min_h_8()
                    .text_size(px(theme::LABEL_SIZE))
                    .children(harness_logo(target.harness.as_str()))
                    .child(
                        div()
                            .flex_none()
                            .font_weight(FontWeight::MEDIUM)
                            .child(SharedString::from(row.harness.name().to_owned())),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(theme::muted())
                            .child(SharedString::from(versions)),
                    )
                    .children(end),
            )
            .children(command.map(|command| self.render_command(target, &name, command, cx)))
            .children(problem)
    }

    fn render_site(&self, site: &Site, cx: &Context<Self>) -> Option<Div> {
        let rows = site.shown();
        if rows.is_empty() {
            return None;
        }
        let heading = (self.sites.len() > 1).then(|| {
            let machine = site.machine.as_deref().unwrap_or(THIS_MACHINE);
            div()
                .text_size(px(theme::SMALL_SIZE))
                .text_color(theme::muted())
                .child(SharedString::from(machine.to_owned()))
        });
        let cards = rows
            .into_iter()
            .map(|row| self.render_row(&site.target(row), row, cx));
        Some(
            div()
                .flex_none()
                .flex()
                .flex_col()
                .gap_2()
                .children(heading)
                .children(cards),
        )
    }

    fn out_of_reach(&self) -> impl Iterator<Item = &str> {
        let away = self.sites.iter().filter(|site| !site.is_online);
        away.filter_map(|site| site.machine.as_deref())
    }

    #[cfg(test)]
    fn test_row(&self, machine: Option<&str>, harness: &str) -> Option<&Row> {
        let mut sites = self.sites.iter();
        let site = sites.find(|site| site.machine.as_deref() == machine)?;
        let mut rows = site.rows.iter();
        rows.find(|row| row.harness.id().as_str() == harness)
    }

    #[cfg(test)]
    pub(crate) fn offer_for(&self, machine: Option<&str>, harness: &str) -> Option<Offer> {
        self.test_row(machine, harness)?.offer
    }

    #[cfg(test)]
    pub(crate) fn updated_to(&self, machine: Option<&str>, harness: &str) -> Option<Version> {
        match self.test_row(machine, harness)?.state {
            State::Updated(version) => Some(version),
            _ => None,
        }
    }

    #[cfg(test)]
    pub(crate) fn problem_of(&self, machine: Option<&str>, harness: &str) -> Option<&str> {
        match &self.test_row(machine, harness)?.state {
            State::Failed(problem) => Some(problem),
            _ => None,
        }
    }
}

fn status(word: &'static str, color: Rgba) -> AnyElement {
    div()
        .flex_none()
        .text_color(color)
        .child(word)
        .into_any_element()
}

fn note(text: impl Into<SharedString>) -> Div {
    div()
        .flex_none()
        .text_size(px(theme::LABEL_SIZE))
        .text_color(theme::muted())
        .child(text.into())
}

fn render_problem(target: &Target, problem: &str) -> Div {
    let (what, said) = problem.split_once('\n').unwrap_or((problem, ""));
    let said = said.trim();
    div()
        .flex()
        .flex_col()
        .gap_2()
        .child(
            div()
                .text_size(px(theme::LABEL_SIZE))
                .text_color(theme::danger())
                .child(SharedString::from(what.to_owned())),
        )
        .when(!said.is_empty(), |problem| {
            problem.child(
                div()
                    .font_family(theme::MONO_FONT)
                    .text_size(px(theme::SMALL_SIZE))
                    .text_color(theme::muted())
                    .child(selectable_text(
                        target.element("update-said"),
                        said.to_owned(),
                        theme::selection(),
                    )),
            )
        })
}

impl Render for UpdatesView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let view = cx.entity().downgrade();
        let sites: Vec<Div> = self
            .sites
            .iter()
            .filter_map(|site| self.render_site(site, cx))
            .collect();
        let words = match sites.is_empty() {
            true => "Nothing to update.",
            false => "A chat that is working keeps its version until it is done.",
        };
        let away = self
            .out_of_reach()
            .map(|machine| note(format!("{machine} is not connected and was not looked at.")));
        let list = div()
            .id("updates")
            .size_full()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_4()
            .child(note(words))
            .children(sites)
            .children(away);
        modal(
            "Updates",
            &self.focus,
            false,
            move |_, cx| {
                view.update(cx, |_, cx| cx.emit(UpdatesEvent::Closed)).ok();
            },
            div().child(list),
        )
    }
}
