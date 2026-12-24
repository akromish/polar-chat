use gpui::{ClickEvent, Context, Div, Role, Stateful, Window, div, prelude::*, px, relative};
use polar_core::{ThreadId, Unsent, Visit, age_label};

use super::{Question, Workspace, row_button, section_heading};
use crate::home_view::Turn;
use crate::theme;
use crate::ui::{self, Icon, control, icon};

const DRAFT_ROW_HEIGHT: f32 = 28.;

const DRAFTS_MAX_SHARE: f32 = 0.35;

impl Workspace {
    pub(crate) fn open_draft(
        &mut self,
        id: &ThreadId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.dialog.is_some() || self.asking.is_some() {
            return;
        }
        let mode = self.permission_choice.resolve(&self.threads);
        self.note_page_left(cx);
        self.show_home(Turn::ToDraft(id.clone(), mode), window, cx);
        self.visits.add(Visit::Draft(id.clone()));
    }

    pub(super) fn is_draft(&self, id: &ThreadId, cx: &gpui::App) -> bool {
        self.home
            .read(cx)
            .listed_drafts()
            .any(|unsent| unsent.id == *id)
    }

    pub(super) fn ask_to_discard(
        &mut self,
        id: ThreadId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.ask(Question::Discard { draft: id }, window, cx);
    }

    pub(crate) fn discard(&mut self, id: &ThreadId, window: &mut Window, cx: &mut Context<Self>) {
        let was_open = self.is_open_draft(id, cx);
        let mode = self.permission_choice.resolve(&self.threads);
        let discarded = self
            .home
            .update(cx, |home, cx| home.discard(id, mode, window, cx));
        match discarded {
            Ok(()) => {
                if was_open {
                    self.visits.replace(Visit::Blank);
                }
                self.row_focus.remove(id);
                self.hovered_row.take_if(|hovered| hovered == id);
            }
            Err(error) => {
                self.problem = Some(format!("Could not discard that draft: {error:#}").into());
            }
        }
        self.focus_current(window, cx);
        cx.notify();
    }

    pub(super) fn render_drafts(
        &self,
        now: u64,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let drafts: Vec<Unsent> = self.home.read(cx).listed_drafts().cloned().collect();
        if drafts.is_empty() {
            return None;
        }
        let heading = section_heading("Drafts").child(drafts.len().to_string());
        let rows: Vec<Stateful<Div>> = drafts
            .iter()
            .map(|unsent| self.render_draft_row(unsent, now, window, cx))
            .collect();
        Some(
            div()
                .flex_none()
                .max_h(relative(DRAFTS_MAX_SHARE))
                .flex()
                .flex_col()
                .pt_2()
                .child(div().flex_none().px_2().child(heading))
                .child(
                    div()
                        .id("drafts-list")
                        .min_h_0()
                        .overflow_y_scroll()
                        .flex()
                        .flex_col()
                        .gap_0p5()
                        .px_2()
                        .pt_0p5()
                        .children(rows),
                ),
        )
    }

    fn render_draft_row(
        &self,
        unsent: &Unsent,
        now: u64,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let title = unsent.title();
        let age = age_label(unsent.created_at, now);
        let is_open = self.is_open_draft(&unsent.id, cx);
        let corner = match self.is_at_hand(&unsent.id, window, cx) {
            true => {
                let id = unsent.id.clone();
                row_button("discard", Icon::Close, "Discard", false)
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        cx.stop_propagation();
                        this.ask_to_discard(id.clone(), window, cx);
                    }))
                    .into_any_element()
            }
            false => div()
                .flex_none()
                .text_size(px(theme::SMALL_SIZE))
                .text_color(theme::sidebar_muted())
                .child(age.clone())
                .into_any_element(),
        };
        let open = {
            let id = unsent.id.clone();
            control("open-draft", Role::Button, format!("{title}, draft, {age}"))
                .on_sidebar()
                .aria_selected(is_open)
                .covering()
                .rounded(px(theme::CONTROL_RADIUS))
                .on_click(cx.listener(move |this, _, window, cx| this.open_draft(&id, window, cx)))
        };
        self.row_frame(&unsent.id, false, cx)
            .flex_none()
            .h(px(DRAFT_ROW_HEIGHT))
            .px_3()
            .flex()
            .items_center()
            .gap_2()
            .child(open)
            .when(unsent.attachments() > 0, |row| {
                row.child(
                    icon(Icon::Paperclip)
                        .size(px(theme::SMALL_ICON_SIZE))
                        .text_color(theme::sidebar_muted()),
                )
            })
            .child(
                ui::title_text(title)
                    .flex_1()
                    .text_size(px(theme::LABEL_SIZE)),
            )
            .child(corner)
    }

    pub(super) fn is_open_draft(&self, id: &ThreadId, cx: &gpui::App) -> bool {
        self.active.is_none() && self.home.read(cx).open_draft() == Some(id)
    }

    #[cfg(test)]
    pub(crate) fn draft_titles(&self, cx: &gpui::App) -> Vec<String> {
        let home = self.home.read(cx);
        home.listed_drafts().map(Unsent::title).collect()
    }

    #[cfg(test)]
    pub(crate) fn draft_called(&self, title: &str, cx: &gpui::App) -> Option<ThreadId> {
        let home = self.home.read(cx);
        let unsent = home.listed_drafts().find(|unsent| unsent.title() == title);
        unsent.map(|unsent| unsent.id.clone())
    }
}
