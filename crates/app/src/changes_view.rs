use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use anyhow::Result;
use gpui::{
    AnyElement, App, Context, Entity, FocusHandle, ListAlignment, ListOffset, ListState, Role,
    SharedString, Task, WeakEntity, Window, div, list, prelude::*, px,
};
use polar_core::FileLink;
use polar_core::changes::{ChangedFile, Changes, DiffLine, How, LineKind, Look, Shown, lines_of};

use crate::panel::WORKTREE_IS_AWAY;
use crate::theme;
use crate::thread::Thread;
use crate::ui::{self, Icon, OpenFile, compact_icon_button, control, pane, segments};

pub const LOOK_AGAIN: Duration = Duration::from_secs(2);
const TIMES_AS_LONG: u32 = 10;
const OVERDRAW: f32 = 600.;
const LINES_THAT_START_OPEN: usize = 400;
const FILE_ROW_HEIGHT: f32 = 36.;
const LINE_HEIGHT: f32 = 18.;
const NUMBER_WIDTH: f32 = 44.;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Since {
    Start,
    Commit,
}

enum Row {
    File(usize),
    Line(DiffLine),
    Note(&'static str),
}

pub struct ChangesView {
    thread: Entity<Thread>,
    since: Since,
    changes: Option<Rc<Changes>>,
    instead: Option<SharedString>,
    opened: HashMap<String, bool>,
    rows: Vec<Row>,
    list: ListState,
    is_drawn: bool,
    focus_handle: FocusHandle,
    _watch: Task<()>,
}

impl ChangesView {
    pub fn new(thread: Entity<Thread>, cx: &mut Context<Self>) -> Self {
        Self {
            thread,
            since: Since::Start,
            changes: None,
            instead: None,
            opened: HashMap::new(),
            rows: Vec::new(),
            list: ListState::new(0, ListAlignment::Top, px(OVERDRAW)),
            is_drawn: true,
            focus_handle: cx.focus_handle(),
            _watch: cx.spawn(async move |this, cx| watch(this, cx).await),
        }
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        window.focus(&self.focus_handle, cx);
    }

    pub fn has_keyboard(&self, window: &Window, cx: &App) -> bool {
        self.focus_handle.contains_focused(window, cx)
    }

    #[cfg(test)]
    pub(crate) fn told(&self) -> Vec<String> {
        let row = |row: &Row| match row {
            Row::File(index) => self
                .changes
                .as_ref()
                .map(|changes| changes.files[*index].path.clone())
                .unwrap_or_default(),
            Row::Line(line) => line.text.clone(),
            Row::Note(note) => (*note).to_owned(),
        };
        self.rows.iter().map(row).collect()
    }

    #[cfg(test)]
    pub(crate) fn has_looked(&self) -> bool {
        self.changes.is_some() || self.instead.is_some()
    }

    #[cfg(test)]
    pub(crate) fn instead(&self) -> Option<SharedString> {
        self.instead.clone()
    }

    fn start(&self, cx: &App) -> Option<String> {
        let worktree = self.thread.read(cx).state().meta().worktree.as_ref()?;
        Some(worktree.base.clone())
    }

    fn compare_since(&mut self, since: Since, cx: &mut Context<Self>) {
        self.since = since;
        self.look_now(cx);
    }

    fn look_now(&mut self, cx: &mut Context<Self>) {
        self._watch = cx.spawn(async move |this, cx| watch(this, cx).await);
        cx.notify();
    }

    fn look(&self, cx: &mut Context<Self>) -> Task<Result<Look>> {
        let thread = self.thread.read(cx);
        let (disk, folder) = (thread.disk(), thread.state().meta().working_dir.clone());
        let since = self.start(cx).filter(|_| self.since == Since::Start);
        let seen = self.changes.as_ref().map(|changes| changes.mark());
        cx.background_spawn(async move { disk.changes(folder, since, seen).await })
    }

    fn saw(&mut self, look: Result<Look>, cx: &mut Context<Self>) {
        self.is_drawn = false;
        cx.notify();
        let instead = match look {
            Ok(Look::Same) => return,
            Ok(Look::Changes(changes)) => {
                self.instead = None;
                self.changes = Some(Rc::new(changes));
                return self.lay_out();
            }
            Ok(Look::NotARepository) => {
                "This chat's folder is not in a git repository, so there is nothing to compare it \
                 with."
                    .into()
            }
            Ok(Look::Gone) => match self.start(cx) {
                Some(_) => WORKTREE_IS_AWAY.into(),
                None => "This chat's folder is not there any more.".into(),
            },
            Err(_) if self.changes.is_some() => return,
            Err(error) => format!("{error:#}").into(),
        };
        self.instead = Some(instead);
        self.changes = None;
        self.lay_out();
    }

    fn is_open(&self, file: &ChangedFile) -> bool {
        let starts_open = file.added + file.removed <= LINES_THAT_START_OPEN;
        self.opened.get(&file.path).copied().unwrap_or(starts_open)
    }

    fn lay_out(&mut self) {
        let mut rows = Vec::new();
        let files = self.changes.iter().flat_map(|changes| &changes.files);
        for (index, file) in files.enumerate() {
            rows.push(Row::File(index));
            if !self.is_open(file) {
                continue;
            }
            match &file.shown {
                Shown::Diff(diff) if diff.is_empty() => rows.push(Row::Note(match file.how {
                    How::Renamed => "Only its name changed.",
                    How::Added | How::Deleted => "It is empty.",
                    How::Changed => "None of its lines changed.",
                })),
                Shown::Diff(diff) => rows.extend(lines_of(diff).into_iter().map(Row::Line)),
                Shown::NotText => rows.push(Row::Note("It is not text.")),
                Shown::TooLong => rows.push(Row::Note("Too much changed to show here.")),
            }
        }
        let top = self.list.logical_scroll_top();
        self.rows = rows;
        self.list.reset(self.rows.len());
        self.list.scroll_to(match top.item_ix < self.rows.len() {
            true => top,
            false => ListOffset::default(),
        });
    }

    fn toggle(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(changes) = self.changes.clone() else {
            return;
        };
        let Some(file) = changes.files.get(index) else {
            return;
        };
        self.opened.insert(file.path.clone(), !self.is_open(file));
        self.lay_out();
        cx.notify();
    }

    fn render_row(&self, row: usize, cx: &mut Context<Self>) -> AnyElement {
        match self.rows.get(row) {
            Some(Row::File(index)) => self.render_file(*index, cx),
            Some(Row::Line(line)) => render_line(line),
            Some(Row::Note(note)) => div()
                .px_3()
                .py_2()
                .text_size(px(theme::LABEL_SIZE))
                .text_color(theme::muted())
                .child(*note)
                .into_any_element(),
            None => div().into_any_element(),
        }
    }

    fn render_file(&self, index: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some(changes) = self.changes.clone() else {
            return div().into_any_element();
        };
        let file = &changes.files[index];
        let is_open = self.is_open(file);
        let (name, about) = match (&file.was, file.how) {
            (Some(was), _) => (format!("{was} \u{2192} {}", file.path), Some("renamed")),
            (None, How::Added) => (file.path.clone(), Some("new")),
            (None, How::Deleted) => (file.path.clone(), Some("deleted")),
            (None, _) => (file.path.clone(), None),
        };
        let counts = format!("{} added, {} removed", file.added, file.removed);
        let said = [Some(name.as_str()), about, Some(&counts)];
        let said: Vec<&str> = said.into_iter().flatten().collect();
        let toggle = control("changed-file", Role::DisclosureTriangle, said.join(", "))
            .aria_expanded(is_open)
            .aria_value(match is_open {
                true => "expanded",
                false => "collapsed",
            })
            .covering()
            .on_click(cx.listener(move |this, _, _, cx| this.toggle(index, cx)));
        let link = FileLink {
            path: changes.root.join(&file.path),
            line: None,
        };
        let chevron = match is_open {
            true => Icon::ChevronDown,
            false => Icon::ChevronRight,
        };
        div()
            .id(("changed", index))
            .relative()
            .w_full()
            .h(px(FILE_ROW_HEIGHT))
            .flex()
            .items_center()
            .gap_2()
            .px_3()
            .when(index > 0, |row| row.border_t_1())
            .border_color(theme::border())
            .bg(theme::background())
            .hover(|row| row.bg(theme::hover()))
            .text_size(px(theme::LABEL_SIZE))
            .child(toggle)
            .child(
                ui::icon(chevron)
                    .size(px(theme::SMALL_ICON_SIZE))
                    .text_color(theme::muted()),
            )
            .child(ui::title_text(name).flex_1())
            .children(about.map(|about| {
                div()
                    .flex_none()
                    .text_size(px(theme::SMALL_SIZE))
                    .text_color(theme::muted())
                    .child(about)
            }))
            .child(counted(file.added, file.removed))
            .when(file.how != How::Deleted, |row| {
                row.child(
                    compact_icon_button("open-file", Icon::File, "Open the file").on_click(
                        move |_, window, cx| {
                            window.dispatch_action(Box::new(OpenFile(link.clone())), cx);
                        },
                    ),
                )
            })
            .into_any_element()
    }

    fn render_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.entity();
        let count = self.changes.as_ref().map(|changes| {
            let files = match changes.files.len() + changes.left_out {
                1 => "1 file".to_owned(),
                files => format!("{files} files"),
            };
            div()
                .flex()
                .items_center()
                .gap_3()
                .child(files)
                .child(counted(changes.added(), changes.removed()))
        });
        let has_start = self.start(cx).is_some();
        ui::toolbar()
            .gap_2()
            .pl_3()
            .text_size(px(theme::LABEL_SIZE))
            .text_color(theme::muted())
            .child(div().flex_1().min_w_0().children(count))
            .when(has_start, |toolbar| {
                toolbar.child(segments(
                    "changes-since",
                    "Compare with",
                    &[
                        (Since::Start, "All in this worktree"),
                        (Since::Commit, "Not committed"),
                    ],
                    self.since,
                    move |since, _, cx| {
                        this.update(cx, |this, cx| this.compare_since(since, cx));
                    },
                ))
            })
    }

    fn nothing(&self, cx: &App) -> Option<SharedString> {
        let changes = self.changes.as_ref();
        let words = match (&self.instead, changes) {
            (Some(instead), _) => instead.clone(),
            (None, Some(changes)) if changes.files.is_empty() => {
                match self.since == Since::Start && self.start(cx).is_some() {
                    true => "Nothing has changed in this worktree yet.".into(),
                    false => "Nothing has changed since the last commit.".into(),
                }
            }
            _ => return None,
        };
        Some(words)
    }
}

async fn watch(this: WeakEntity<ChangesView>, cx: &mut gpui::AsyncApp) {
    loop {
        let started = cx.background_executor().now();
        let Ok(look) = this.update(cx, |this, cx| this.look(cx)) else {
            return;
        };
        let look = look.await;
        if this.update(cx, |this, cx| this.saw(look, cx)).is_err() {
            return;
        }
        let took = cx.background_executor().now() - started;
        cx.background_executor()
            .timer(LOOK_AGAIN.max(took * TIMES_AS_LONG))
            .await;
        while let Ok(false) = this.update(cx, |this, _| this.is_drawn) {
            cx.background_executor().timer(LOOK_AGAIN).await;
        }
    }
}

fn counted(added: usize, removed: usize) -> impl IntoElement {
    div()
        .flex_none()
        .flex()
        .gap_1p5()
        .text_size(px(theme::SMALL_SIZE))
        .font_family(theme::MONO_FONT)
        .when(added > 0, |counts| {
            counts.child(
                div()
                    .text_color(theme::success())
                    .child(format!("+{added}")),
            )
        })
        .when(removed > 0, |counts| {
            counts.child(
                div()
                    .text_color(theme::danger())
                    .child(format!("\u{2212}{removed}")),
            )
        })
}

fn render_line(line: &DiffLine) -> AnyElement {
    let row = div()
        .w_full()
        .flex()
        .pr_3()
        .font_family(theme::MONO_FONT)
        .text_size(px(theme::SMALL_SIZE))
        .line_height(px(LINE_HEIGHT));
    let number = div()
        .flex_none()
        .w(px(NUMBER_WIDTH))
        .pr_2()
        .text_right()
        .text_color(theme::muted());
    let text = div().flex_1().min_w_0();
    let row = match line.kind {
        LineKind::Added => row.bg(theme::added()).text_color(theme::success()),
        LineKind::Removed => row.bg(theme::removed()).text_color(theme::danger()),
        LineKind::Same => row.text_color(theme::text()),
        LineKind::Skipped => row.py_1().bg(theme::surface()).text_color(theme::muted()),
    };
    let sign = match line.kind {
        LineKind::Added => "+",
        LineKind::Removed => "\u{2212}",
        LineKind::Same | LineKind::Skipped => "",
    };
    row.child(match line.number {
        Some(line) => number.child(line.to_string()),
        None => number.child("\u{22ef}"),
    })
    .child(div().flex_none().w_4().child(sign))
    .child(text.child(line.text.clone()))
    .into_any_element()
}

impl Render for ChangesView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.is_drawn = true;
        let body = match self.nothing(cx) {
            Some(words) => ui::centered_words(words)
                .text_size(px(theme::LABEL_SIZE))
                .into_any_element(),
            None => list(
                self.list.clone(),
                cx.processor(|this, row: usize, _, cx| this.render_row(row, cx)),
            )
            .size_full()
            .into_any_element(),
        };
        let has_toolbar = self.changes.is_some() || self.start(cx).is_some();
        let left_out = self.changes.as_ref().map_or(0, |changes| changes.left_out);
        pane("changes", Role::Region, "Changes", &self.focus_handle)
            .flex()
            .flex_col()
            .size_full()
            .bg(theme::background())
            .when(has_toolbar, |changes| {
                changes.child(self.render_toolbar(cx))
            })
            .child(div().flex_1().min_h_0().child(body))
            .when(left_out > 0, |changes| {
                changes.child(
                    div()
                        .flex_none()
                        .px_3()
                        .py_2()
                        .border_t_1()
                        .border_color(theme::border())
                        .text_size(px(theme::SMALL_SIZE))
                        .text_color(theme::muted())
                        .child(match left_out {
                            1 => "1 more file is not listed.".to_owned(),
                            _ => format!("{left_out} more files are not listed."),
                        }),
                )
            })
    }
}
