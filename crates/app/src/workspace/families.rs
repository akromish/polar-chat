use std::collections::{HashMap, HashSet};

use gpui::{App, ClickEvent, Context, Div, Role, Stateful, Window, div, prelude::*, px};
use polar_core::{
    Activity, ChatRef, Section, Sections, ThreadId, ThreadMeta, age_label, delegation, now_millis,
};

use super::{ASKS, RowStatus, Workspace, row_button};
use crate::family::{Family, Subagent};
use crate::theme;
use crate::thread_view::running_on;
use crate::ui::{self, Icon, control};

const SUBAGENT_ROW_HEIGHT: f32 = 28.;

const SUBAGENT_INDENT: f32 = 24.;

const DEEPER_INDENT: f32 = 12.;

const DEEPEST_INDENT: usize = 4;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Stirring {
    working: usize,
    asking: usize,
    background: usize,
}

impl Stirring {
    pub(super) fn is_asking(self) -> bool {
        self.asking > 0
    }

    pub(super) fn has_background(self) -> bool {
        self.background > 0
    }

    pub(super) fn status(self) -> Option<RowStatus> {
        if self.is_asking() {
            let label = "A subagent needs your answer";
            return Some(RowStatus::new(label, theme::sidebar_accent()).briefly(ASKS));
        }
        let label = match self.working {
            0 => return None,
            1 => "1 subagent working".to_owned(),
            count => format!("{count} subagents working"),
        };
        Some(RowStatus::new(label, theme::sidebar_muted()).working())
    }
}

pub(super) struct Families {
    pub(super) now: u64,
    parents: HashSet<ThreadId>,
    stirring: HashMap<ThreadId, Stirring>,
}

impl Families {
    pub(super) fn under(&self, id: &ThreadId) -> Stirring {
        self.stirring.get(id).copied().unwrap_or_default()
    }

    pub(super) fn is_running(&self, id: &ThreadId, own: Activity) -> bool {
        let under = self.under(id);
        own != Activity::Asking
            && under.asking == 0
            && (own != Activity::Idle || under.working > 0 || under.has_background())
    }
}

impl Workspace {
    pub(super) fn families(&self, cx: &App) -> Families {
        let mut stirring: HashMap<ThreadId, Stirring> = HashMap::new();
        let elsewhere = self.machines.iter().flat_map(|known| known.glances.keys());
        let elsewhere = elsewhere.filter(|id| !self.open.contains_key(*id));
        for id in self.open.keys().chain(elsewhere) {
            let activity = self.activity(id, cx);
            if activity == Activity::Idle {
                continue;
            }
            for elder in delegation::elders(id, &self.threads) {
                let under = stirring.entry(elder.clone()).or_default();
                match activity {
                    Activity::Asking => under.asking += 1,
                    Activity::Background => under.background += 1,
                    Activity::Working | Activity::Idle => under.working += 1,
                }
            }
        }
        Families {
            now: now_millis(),
            parents: self
                .threads
                .iter()
                .filter_map(|meta| meta.parent.clone())
                .collect(),
            stirring,
        }
    }

    pub(super) fn sections(&self, families: &Families, cx: &App) -> Sections<'_> {
        let standing = self
            .threads
            .iter()
            .filter(|meta| self.stands_alone(meta, families, cx));
        Sections::of(standing, families.now, |id| {
            families.is_running(id, self.activity(id, cx))
        })
    }

    fn wants_attention(&self, meta: &ThreadMeta, families: &Families, cx: &App) -> bool {
        meta.unseen.is_some()
            || self.is_busy(&meta.id, cx)
            || self.activity(&meta.id, cx) == Activity::Background
            || families.under(&meta.id) != Stirring::default()
    }

    fn stands_alone(&self, meta: &ThreadMeta, families: &Families, cx: &App) -> bool {
        let Some(eldest) = delegation::elders(&meta.id, &self.threads).pop() else {
            return true;
        };
        let is_put_away = self
            .threads
            .iter()
            .find(|other| other.id == *eldest)
            .map(|eldest| eldest.section(families.now, false))
            .is_some_and(|section| matches!(section, Section::Snoozed | Section::Completed));
        is_put_away && self.wants_attention(meta, families, cx)
    }

    fn nested_under(
        &self,
        id: &ThreadId,
        families: &Families,
        cx: &App,
    ) -> Vec<(&ThreadMeta, usize)> {
        if !families.parents.contains(id) {
            return Vec::new();
        }
        let family = delegation::family_under(id, &self.threads);
        let is_active = |id: &ThreadId| self.active.as_ref() == Some(id);
        let is_at_hand = is_active(id) || family.iter().any(|(meta, _)| is_active(&meta.id));
        family
            .into_iter()
            .filter(|(meta, _)| match meta.is_completed() {
                true => is_active(&meta.id),
                false => is_at_hand || self.wants_attention(meta, families, cx),
            })
            .filter(|(meta, _)| !self.stands_alone(meta, families, cx))
            .collect()
    }

    pub(super) fn render_rows(
        &self,
        chats: &[&ThreadMeta],
        families: &Families,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Vec<Stateful<Div>> {
        let mut rows = Vec::new();
        for meta in chats {
            rows.push(self.render_thread_row(meta, families, None, false, window, cx));
            for (meta, depth) in self.nested_under(&meta.id, families, cx) {
                rows.push(self.render_subagent_row(meta, depth, families, window, cx));
            }
        }
        rows
    }

    #[cfg(test)]
    pub(crate) fn nested_titles(&self, title: &str, cx: &App) -> Vec<String> {
        let families = self.families(cx);
        let parent = self.threads.iter().find(|meta| meta.title == title);
        let nested = parent.map(|meta| self.nested_under(&meta.id, &families, cx));
        nested
            .into_iter()
            .flatten()
            .map(|(meta, _)| meta.title.clone())
            .collect()
    }

    fn render_subagent_row(
        &self,
        meta: &ThreadMeta,
        depth: usize,
        families: &Families,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let status = self.row_status(meta, families, cx);
        let age = age_label(meta.in_status_since(families.now), families.now);
        let told = status.as_ref().map(|status| status.label.to_string());
        let name = [
            Some(meta.title.clone()),
            Some("subagent".to_owned()),
            Some(told.unwrap_or_else(|| age.clone())),
            Some(self.harness_name(meta).to_string()),
        ];
        let name: Vec<String> = name.into_iter().flatten().collect();
        let corner = match status {
            _ if self.is_at_hand(&meta.id, window, cx) && !meta.is_completed() => {
                let id = meta.id.clone();
                row_button("complete", Icon::Check, "Complete", false)
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        cx.stop_propagation();
                        this.set_completed(&id, true, cx);
                    }))
                    .into_any_element()
            }
            Some(status) if status.working => {
                ui::working(px(theme::SMALL_ICON_SIZE), status.color).into_any_element()
            }
            Some(status) => div()
                .flex_none()
                .text_size(px(theme::SMALL_SIZE))
                .text_color(status.color)
                .child(status.brief.map_or(status.label, Into::into))
                .into_any_element(),
            None => div()
                .flex_none()
                .text_size(px(theme::SMALL_SIZE))
                .text_color(theme::sidebar_muted())
                .child(age)
                .into_any_element(),
        };
        let open = {
            let id = meta.id.clone();
            control("open-chat", Role::Button, name.join(", "))
                .on_sidebar()
                .aria_selected(self.active.as_ref() == Some(&meta.id))
                .covering()
                .rounded(px(theme::CONTROL_RADIUS))
                .on_click(
                    cx.listener(move |this, _, window, cx| this.select(id.clone(), window, cx)),
                )
        };
        let indent = SUBAGENT_INDENT + DEEPER_INDENT * depth.min(DEEPEST_INDENT) as f32;
        self.row_frame(&meta.id, false, cx)
            .flex_none()
            .h(px(SUBAGENT_ROW_HEIGHT))
            .pl(px(indent))
            .pr_3()
            .flex()
            .items_center()
            .gap_2()
            .child(open)
            .child(self.harness_badge(meta))
            .child(
                ui::title_text(meta.title.clone())
                    .flex_1()
                    .text_size(px(theme::LABEL_SIZE)),
            )
            .child(corner)
    }

    pub(super) fn family_of(&self, id: &ThreadId, cx: &App) -> Family {
        let Some(meta) = self.threads.iter().find(|meta| meta.id == *id) else {
            return Family::default();
        };
        let beside = meta.beside.as_ref().map(|beside| &beside.chat);
        let parent = meta.parent.as_ref().or(beside);
        let parent = parent.and_then(|parent| self.threads.iter().find(|meta| meta.id == *parent));
        let is_awaited = |meta: &ThreadMeta| {
            meta.parent.as_ref() == Some(id)
                && (meta.reports_to.contains(id) || self.is_busy(&meta.id, cx))
        };
        let subagent = |(meta, depth): (&ThreadMeta, usize)| Subagent {
            chat: ChatRef::from(meta),
            harness: meta.harness.clone(),
            runs_on: running_on(meta, &self.harness_name(meta), &self.models_of(meta)),
            activity: self.activity(&meta.id, cx),
            outline: self.outline_of(&meta.id, cx),
            depth,
            is_awaited: is_awaited(meta),
        };
        Family {
            parent: parent.map(ChatRef::from),
            subagents: delegation::family_under(id, &self.threads)
                .into_iter()
                .map(subagent)
                .collect(),
        }
    }
}
