use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    AnyElement, App, Context, Entity, EventEmitter, FocusHandle, Role, SharedString, Task,
    WeakEntity, Window, div, prelude::*, px, uniform_list,
};
use polar_core::files::Entry;
use polar_core::{FileLink, paths};

use crate::panel::WORKTREE_IS_AWAY;
use crate::theme;
use crate::thread::Thread;
use crate::ui::{self, Icon, OpenFile, control, pane, quiet_icon_button};

pub const LOOK_AGAIN: Duration = Duration::from_secs(2);
const ROW_HEIGHT: f32 = 28.;
const INDENT: f32 = 16.;
const EDGE: f32 = 12.;

type Listing = Result<Vec<Entry>, SharedString>;

pub enum FilesViewEvent {
    ChooseAnother,
}

#[derive(Clone)]
enum Row {
    Folder { path: PathBuf, is_open: bool },
    File(PathBuf),
    Note(SharedString),
}

pub struct FilesView {
    thread: Entity<Thread>,
    open: BTreeSet<PathBuf>,
    listings: HashMap<PathBuf, Listing>,
    rows: Rc<Vec<(usize, Row)>>,
    is_drawn: bool,
    focus_handle: FocusHandle,
    _watch: Task<()>,
}

impl EventEmitter<FilesViewEvent> for FilesView {}

impl FilesView {
    pub fn new(thread: Entity<Thread>, cx: &mut Context<Self>) -> Self {
        Self {
            thread,
            open: BTreeSet::new(),
            listings: HashMap::new(),
            rows: Rc::default(),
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
        let name = |(depth, row): &(usize, Row)| {
            let name = match row {
                Row::Folder { path, .. } => format!("{}/", paths::file_name(path)),
                Row::File(path) => paths::file_name(path),
                Row::Note(note) => note.to_string(),
            };
            format!("{}{name}", "  ".repeat(*depth))
        };
        self.rows.iter().map(name).collect()
    }

    fn root(&self, cx: &App) -> PathBuf {
        self.thread.read(cx).state().meta().working_dir.clone()
    }

    fn wanted(&self, cx: &App) -> Vec<PathBuf> {
        let root = self.root(cx);
        let is_shown = |path: &&PathBuf| {
            let mut above = path.ancestors().skip(1);
            above
                .by_ref()
                .take_while(|above| *above != root)
                .all(|above| self.open.contains(above))
        };
        let open = self.open.iter().filter(|path| path.starts_with(&root));
        let open: Vec<PathBuf> = open.filter(is_shown).cloned().collect();
        std::iter::once(root).chain(open).collect()
    }

    fn look(&self, cx: &mut Context<Self>) -> Task<Vec<(PathBuf, Listing)>> {
        let wanted = self.wanted(cx);
        let disk = self.thread.read(cx).disk();
        cx.background_spawn(async move {
            let mut found = Vec::with_capacity(wanted.len());
            for folder in wanted {
                let listing = match disk.list(folder.clone()).await {
                    Ok(Ok(entries)) => Ok(entries),
                    Ok(Err(problem)) => Err(problem.to_string().into()),
                    Err(error) => Err(format!("{error:#}").into()),
                };
                found.push((folder, listing));
            }
            found
        })
    }

    fn saw(&mut self, found: Vec<(PathBuf, Listing)>, cx: &mut Context<Self>) {
        self.is_drawn = false;
        self.listings = found.into_iter().collect();
        self.lay_out(cx);
        cx.notify();
    }

    fn lay_out(&mut self, cx: &App) {
        let root = self.root(cx);
        let mut rows = Vec::new();
        self.lay_out_folder(&root, 0, &mut rows);
        self.rows = Rc::new(rows);
    }

    fn lay_out_folder(&self, folder: &Path, depth: usize, rows: &mut Vec<(usize, Row)>) {
        let entries = match self.listings.get(folder) {
            None => return,
            Some(Err(problem)) => return rows.push((depth, Row::Note(problem.clone()))),
            Some(Ok(entries)) if entries.is_empty() => {
                return rows.push((depth, Row::Note("Empty".into())));
            }
            Some(Ok(entries)) => entries,
        };
        for entry in entries {
            let path = folder.join(&entry.name);
            if entry.is_file {
                rows.push((depth, Row::File(path)));
                continue;
            }
            let is_open = self.open.contains(&path);
            let row = Row::Folder {
                path: path.clone(),
                is_open,
            };
            rows.push((depth, row));
            if is_open {
                self.lay_out_folder(&path, depth + 1, rows);
            }
        }
    }

    fn toggle(&mut self, folder: &Path, cx: &mut Context<Self>) {
        if !self.open.remove(folder) {
            self.open.insert(folder.to_owned());
            self._watch = cx.spawn(async move |this, cx| watch(this, cx).await);
        }
        self.lay_out(cx);
        cx.notify();
    }

    fn render_row(&self, index: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some((depth, row)) = self.rows.get(index).cloned() else {
            return div().into_any_element();
        };
        let place = px(EDGE + INDENT * depth as f32);
        let glyph = |glyph: Icon| {
            ui::icon(glyph)
                .size(px(theme::COMPACT_ICON_SIZE))
                .text_color(theme::muted())
        };
        let chevron_slot = || div().flex_none().w(px(theme::SMALL_ICON_SIZE));
        let (path, is_open) = match row {
            Row::Note(note) => {
                return div()
                    .h(px(ROW_HEIGHT))
                    .flex()
                    .items_center()
                    .pl(place + px(theme::SMALL_ICON_SIZE))
                    .text_color(theme::muted())
                    .child(note)
                    .into_any_element();
            }
            Row::Folder { path, is_open } => (path, Some(is_open)),
            Row::File(path) => (path, None),
        };
        let name = SharedString::from(paths::file_name(&path));
        let role = match is_open {
            Some(_) => Role::DisclosureTriangle,
            None => Role::Link,
        };
        let id = SharedString::from(path.display().to_string());
        let row = control(id, role, name.clone())
            .h(px(ROW_HEIGHT))
            .w_full()
            .flex()
            .items_center()
            .gap_1p5()
            .pl(place)
            .pr_3()
            .hover(|row| row.bg(theme::hover()));
        let row = match is_open {
            Some(is_open) => {
                let (chevron, state) = match is_open {
                    true => (Icon::ChevronDown, "expanded"),
                    false => (Icon::ChevronRight, "collapsed"),
                };
                row.aria_expanded(is_open)
                    .aria_value(state)
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle(&path, cx)))
                    .child(
                        chevron_slot().child(
                            ui::icon(chevron)
                                .size(px(theme::SMALL_ICON_SIZE))
                                .text_color(theme::muted()),
                        ),
                    )
                    .child(glyph(Icon::Folder))
            }
            None => row
                .on_click(move |_, window, cx| {
                    let link = FileLink {
                        path: path.clone(),
                        line: None,
                    };
                    window.dispatch_action(Box::new(OpenFile(link)), cx);
                })
                .child(chevron_slot())
                .child(glyph(Icon::File)),
        };
        row.child(ui::title_text(name).flex_1()).into_any_element()
    }

    fn render_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let thread = self.thread.read(cx);
        let root = &thread.state().meta().working_dir;
        let (shown, is_here) = match thread.place() {
            Some(place) => (format!("{}: {}", place.name, root.display()), false),
            None => (paths::abbreviate_home(root), true),
        };
        ui::toolbar()
            .gap_2()
            .pl_3()
            .child(
                ui::title_text(shown)
                    .flex_1()
                    .font_family(theme::MONO_FONT)
                    .text_size(px(theme::SMALL_SIZE))
                    .text_color(theme::muted()),
            )
            .when(is_here, |toolbar| {
                toolbar.child(
                    quiet_icon_button("choose-file", Icon::File, "Open another")
                        .flex_none()
                        .on_click(cx.listener(|_, _, _, cx| {
                            cx.emit(FilesViewEvent::ChooseAnother);
                        })),
                )
            })
    }
}

async fn watch(this: WeakEntity<FilesView>, cx: &mut gpui::AsyncApp) {
    loop {
        let Ok(look) = this.update(cx, |this, cx| this.look(cx)) else {
            return;
        };
        let found = look.await;
        if this.update(cx, |this, cx| this.saw(found, cx)).is_err() {
            return;
        }
        cx.background_executor().timer(LOOK_AGAIN).await;
        while let Ok(false) = this.update(cx, |this, _| this.is_drawn) {
            cx.background_executor().timer(LOOK_AGAIN).await;
        }
    }
}

impl Render for FilesView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.is_drawn = true;
        let is_away = self
            .listings
            .get(&self.root(cx))
            .is_some_and(Result::is_err)
            && self.thread.read(cx).state().meta().worktree.is_some();
        let body = match is_away {
            true => ui::centered_words(WORKTREE_IS_AWAY).into_any_element(),
            false => uniform_list(
                "files-list",
                self.rows.len(),
                cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                    range
                        .map(|index| this.render_row(index, cx))
                        .collect::<Vec<_>>()
                }),
            )
            .size_full()
            .py_1()
            .into_any_element(),
        };
        pane("files", Role::Region, "Files", &self.focus_handle)
            .flex()
            .flex_col()
            .size_full()
            .bg(theme::background())
            .text_size(px(theme::LABEL_SIZE))
            .child(self.render_toolbar(cx))
            .child(div().flex_1().min_h_0().child(body))
    }
}
