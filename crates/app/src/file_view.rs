use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use gpui::{
    AnyElement, App, ClipboardItem, Context, Entity, FocusHandle, Image, ImageFormat, ObjectFit,
    Role, SharedString, Subscription, Task, WeakEntity, Window, div, img, prelude::*, px,
};
use polar_core::FileLink;
use polar_core::files::{self, Contents, Stamp, Unreadable};
use polar_core::paths;

use crate::distant::{Disk, Opened};
use crate::theme;
use crate::ui::{
    self, Choice, Document, Folders, Heading, Icon, Placement, SourceView, icon_button,
    icon_segments, menu, pane, popup,
};

pub const CONTEXT: &str = "FileView";
pub const LOOK_AGAIN: Duration = Duration::from_secs(1);
const PICTURE_PADDING: f32 = 24.;
const FOLDERS_GIVE_WAY: f32 = 1000.;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Reading {
    Preview,
    Source,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FileMenu {
    Outline,
    More,
}

#[derive(Clone, Copy)]
enum More {
    CopyPath,
    CopyPathInFolder,
    ShowInFinder,
}

impl More {
    fn label(self) -> &'static str {
        match self {
            Self::CopyPath => "Copy path",
            Self::CopyPathInFolder => "Copy path in the chat\u{2019}s folder",
            Self::ShowInFinder => "Show in Finder",
        }
    }

    fn icon(self) -> Icon {
        match self {
            Self::CopyPath | Self::CopyPathInFolder => Icon::Copy,
            Self::ShowInFinder => Icon::Folder,
        }
    }
}

enum Shown {
    Nothing,
    Markdown {
        document: Entity<Document>,
        source: Entity<SourceView>,
        _outline: Subscription,
    },
    Text(Entity<SourceView>),
    Picture(Arc<Image>),
    Problem(SharedString),
}

pub struct FileView {
    path: PathBuf,
    disk: Disk,
    working_dir: PathBuf,
    shown: Shown,
    reading: Reading,
    wanted_line: Option<u32>,
    menu: Option<FileMenu>,
    copied: Option<Task<()>>,
    focus_handle: FocusHandle,
    _watch: Task<()>,
}

impl FileView {
    pub fn new(
        link: FileLink,
        disk: Disk,
        working_dir: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (path, looked_at) = (link.path.clone(), disk.clone());
        let _watch = cx.spawn_in(window, async move |this, cx| {
            watch(this, looked_at, path, cx).await;
        });
        Self {
            path: link.path,
            disk,
            working_dir,
            shown: Shown::Nothing,
            reading: Reading::Preview,
            wanted_line: link.line,
            menu: None,
            copied: None,
            focus_handle: cx.focus_handle(),
            _watch,
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn label(&self) -> SharedString {
        paths::file_name(&self.path).into()
    }

    pub fn show_line(&mut self, line: Option<u32>, cx: &mut Context<Self>) {
        self.wanted_line = line;
        self.go_to_wanted_line(cx);
        cx.notify();
    }

    fn go_to_wanted_line(&mut self, cx: &mut Context<Self>) {
        let source = match &self.shown {
            Shown::Markdown { source, .. } | Shown::Text(source) => source.clone(),
            _ => return,
        };
        if let Some(line) = self.wanted_line.take() {
            self.reading = Reading::Source;
            source.update(cx, |source, cx| source.show_line(line, cx));
        }
    }

    fn show(
        &mut self,
        contents: Result<Contents, Unreadable>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match (contents, &self.shown) {
            (
                Ok(Contents::Markdown(text)),
                Shown::Markdown {
                    document, source, ..
                },
            ) => {
                document.update(cx, |document, cx| document.set_text(&text, cx));
                source.update(cx, |source, cx| source.set_text(&text, window, cx));
            }
            (Ok(Contents::Text(text)), Shown::Text(source)) => {
                source.update(cx, |source, cx| source.set_text(&text, window, cx));
            }
            (Ok(Contents::Markdown(text)), _) => {
                let folders = self.folders();
                let document = cx.new(|cx| Document::new(&text, folders, cx));
                self.shown = Shown::Markdown {
                    _outline: cx.observe(&document, |_, _, cx| cx.notify()),
                    document,
                    source: cx.new(|cx| SourceView::new(&text, window, cx)),
                };
            }
            (Ok(Contents::Text(text)), _) => {
                self.shown = Shown::Text(cx.new(|cx| SourceView::new(&text, window, cx)));
            }
            (Ok(Contents::Image { media_type, bytes }), _) => {
                self.shown = match ImageFormat::from_mime_type(media_type) {
                    Some(format) => {
                        Shown::Picture(Arc::new(Image::from_bytes(format, bytes.to_vec())))
                    }
                    None => Shown::Problem(Unreadable::NotText.to_string().into()),
                };
            }
            (Err(problem), _) => self.shown = Shown::Problem(problem.to_string().into()),
        }
        self.go_to_wanted_line(cx);
        cx.notify();
    }

    fn opened(
        &mut self,
        opened: Result<Opened>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Option<Stamp>> {
        match opened {
            Ok((stamp, contents)) => {
                self.show(contents, window, cx);
                Some(stamp)
            }
            Err(error) => {
                if let Shown::Nothing = self.shown {
                    self.shown = Shown::Problem(format!("{error:#}").into());
                    cx.notify();
                }
                None
            }
        }
    }

    fn folders(&self) -> Folders {
        let beside = self.path.parent().map(Path::to_owned);
        let folders = beside
            .into_iter()
            .chain([self.working_dir.clone()])
            .collect();
        match self.disk.is_here() {
            true => Folders::Here(folders),
            false => Folders::Elsewhere(folders),
        }
    }

    fn shown_path(&self) -> String {
        match self.path.strip_prefix(&self.working_dir) {
            Ok(inside) => inside.display().to_string(),
            Err(_) => paths::abbreviate_home(&self.path),
        }
    }

    pub fn can_add_to_chat(&self) -> bool {
        !matches!(self.shown, Shown::Nothing | Shown::Problem(_))
    }

    pub fn for_chat(&self, cx: &App) -> Option<String> {
        let (selection, formatted) = match (&self.shown, self.reading) {
            (Shown::Nothing | Shown::Problem(_), _) => return None,
            (Shown::Markdown { document, .. }, Reading::Preview) => {
                (document.read(cx).selection(cx), true)
            }
            (Shown::Markdown { source, .. }, Reading::Source) | (Shown::Text(source), _) => {
                (source.read(cx).selection(cx), false)
            }
            (Shown::Picture(_), _) => (String::new(), false),
        };
        Some(files::quoted(&self.shown_path(), &selection, formatted))
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        match (&self.shown, self.reading) {
            (Shown::Markdown { source, .. }, Reading::Source) | (Shown::Text(source), _) => {
                source.update(cx, |source, cx| source.focus(window, cx));
            }
            _ => window.focus(&self.focus_handle, cx),
        }
    }

    pub fn has_keyboard(&self, window: &Window, cx: &App) -> bool {
        self.focus_handle.contains_focused(window, cx)
    }

    #[cfg(test)]
    pub(crate) fn document(&self) -> Option<Entity<Document>> {
        match (&self.shown, self.reading) {
            (Shown::Markdown { document, .. }, Reading::Preview) => Some(document.clone()),
            _ => None,
        }
    }

    #[cfg(test)]
    pub(crate) fn source(&self) -> Option<Entity<SourceView>> {
        match (&self.shown, self.reading) {
            (Shown::Markdown { source, .. }, Reading::Source) | (Shown::Text(source), _) => {
                Some(source.clone())
            }
            _ => None,
        }
    }

    #[cfg(test)]
    pub(crate) fn problem(&self) -> Option<SharedString> {
        match &self.shown {
            Shown::Problem(problem) => Some(problem.clone()),
            _ => None,
        }
    }

    fn is_inside_folder(&self) -> bool {
        self.path.starts_with(&self.working_dir)
    }

    fn headings<'a>(&self, cx: &'a App) -> &'a [Heading] {
        match &self.shown {
            Shown::Markdown { document, .. } => document.read(cx).headings(),
            _ => &[],
        }
    }

    pub(crate) fn go_to_heading(&mut self, index: usize, cx: &mut Context<Self>) {
        self.menu = None;
        cx.notify();
        let Some(heading) = self.headings(cx).get(index).cloned() else {
            return;
        };
        match (&self.shown, self.reading) {
            (Shown::Markdown { document, .. }, Reading::Preview) => {
                document.update(cx, |document, cx| document.show_heading(&heading, cx));
            }
            (Shown::Markdown { source, .. }, Reading::Source) => {
                source.update(cx, |source, cx| source.show_line(heading.line, cx));
            }
            _ => {}
        }
    }

    pub(crate) fn open_menu(&mut self, menu: Option<FileMenu>, cx: &mut Context<Self>) {
        self.menu = menu;
        cx.notify();
    }

    fn contents(&self, cx: &App) -> Option<ClipboardItem> {
        match &self.shown {
            Shown::Markdown { source, .. } | Shown::Text(source) => {
                Some(ClipboardItem::new_string(source.read(cx).text(cx)))
            }
            Shown::Picture(picture) => Some(ClipboardItem::new_image(picture)),
            Shown::Nothing | Shown::Problem(_) => None,
        }
    }

    pub(crate) fn copy_contents(&mut self, cx: &mut Context<Self>) {
        let Some(contents) = self.contents(cx) else {
            return;
        };
        cx.write_to_clipboard(contents);
        self.copied = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(ui::COPIED_FOR).await;
            this.update(cx, |this, cx| {
                this.copied = None;
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn more(&self) -> Vec<More> {
        let mut more = vec![More::CopyPath];
        if self.is_inside_folder() {
            more.push(More::CopyPathInFolder);
        }
        if self.can_add_to_chat() && self.disk.is_here() {
            more.push(More::ShowInFinder);
        }
        more
    }

    fn do_more(&mut self, more: More, cx: &mut Context<Self>) {
        let copy = |path: String, cx: &mut Context<Self>| {
            cx.write_to_clipboard(ClipboardItem::new_string(path));
        };
        match more {
            More::CopyPath => copy(self.path.display().to_string(), cx),
            More::CopyPathInFolder => copy(self.shown_path(), cx),
            More::ShowInFinder => cx.reveal_path(&self.path),
        }
        self.menu = None;
        cx.notify();
    }

    fn render_breadcrumb(&self) -> impl IntoElement {
        let shown = self.shown_path();
        let name = paths::file_name(&self.path);
        let folders = shown.strip_suffix(&name).unwrap_or_default();
        let folders = folders.trim_end_matches('/').replace('/', " / ");
        div()
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .gap_1()
            .text_size(px(theme::LABEL_SIZE))
            .when(!folders.is_empty(), |crumbs| {
                crumbs
                    .child(
                        ui::title_text(folders)
                            .flex_shrink(FOLDERS_GIVE_WAY)
                            .text_color(theme::muted()),
                    )
                    .child(div().flex_none().text_color(theme::muted()).child("/"))
            })
            .child(ui::title_text(name))
    }

    fn render_menu_button(
        &self,
        opens: FileMenu,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let (id, glyph, name) = match opens {
            FileMenu::Outline => ("outline", Icon::Outline, "Outline"),
            FileMenu::More => ("more", Icon::More, "More"),
        };
        let is_open = self.menu == Some(opens);
        let button = icon_button(id, glyph, name)
            .aria_expanded(is_open)
            .when(is_open, |button| button.without_hint().bg(theme::button()))
            .on_click(cx.listener(move |this, _, _, cx| this.open_menu(Some(opens), cx)));
        div()
            .relative()
            .flex_none()
            .child(button)
            .when(is_open, |button| {
                let list = match opens {
                    FileMenu::Outline => self.render_outline(cx),
                    FileMenu::More => self.render_more(cx),
                };
                let close = cx.listener(|this, _, _, cx| this.open_menu(None, cx));
                button.child(popup(Placement::BelowRight, list, window, close))
            })
    }

    fn render_outline(&self, cx: &mut Context<Self>) -> AnyElement {
        let headings = self.headings(cx);
        let top = headings.iter().map(|heading| heading.level).min();
        let top = top.unwrap_or_default();
        let rows = headings.iter().map(|heading| {
            Choice::new(heading.title.clone()).depth(usize::from(heading.level - top))
        });
        let go = cx.listener(|this, index: &usize, _, cx| this.go_to_heading(*index, cx));
        menu("Outline", None, rows.collect(), go).into_any_element()
    }

    fn render_more(&self, cx: &mut Context<Self>) -> AnyElement {
        let more = self.more();
        let rows = more.iter().map(|more| {
            let lead = ui::icon(more.icon())
                .size(px(theme::COMPACT_ICON_SIZE))
                .text_color(theme::muted());
            Choice::new(more.label()).lead(Some(lead))
        });
        let rows = rows.collect();
        let pick = cx.listener(move |this, index: &usize, _, cx| {
            if let Some(chosen) = more.get(*index) {
                this.do_more(*chosen, cx);
            }
        });
        menu("More", None, rows, pick).into_any_element()
    }

    fn render_toolbar(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let is_markdown = matches!(self.shown, Shown::Markdown { .. });
        let has_headings = !self.headings(cx).is_empty();
        let this = cx.entity();
        let copy = self.can_add_to_chat().then(|| {
            let (glyph, name) = match self.copied {
                Some(_) => (Icon::Check, "Copied"),
                None => (Icon::Copy, "Copy contents"),
            };
            icon_button("copy-contents", glyph, name)
                .on_click(cx.listener(|this, _, _, cx| this.copy_contents(cx)))
        });
        ui::toolbar()
            .gap_1()
            .pl_3()
            .child(self.render_breadcrumb())
            .when(is_markdown, |toolbar| {
                toolbar.child(icon_segments(
                    "file-reading",
                    "View",
                    &[
                        (Reading::Preview, Icon::Eye, "Preview"),
                        (Reading::Source, Icon::Code, "Source"),
                    ],
                    self.reading,
                    move |reading, _, cx| {
                        this.update(cx, |this, cx| {
                            this.reading = reading;
                            cx.notify();
                        });
                    },
                ))
            })
            .children(copy)
            .when(has_headings, |toolbar| {
                toolbar.child(self.render_menu_button(FileMenu::Outline, window, cx))
            })
            .child(self.render_menu_button(FileMenu::More, window, cx))
    }

    fn render_body(&self) -> AnyElement {
        match (&self.shown, self.reading) {
            (Shown::Nothing, _) => div().into_any_element(),
            (Shown::Markdown { document, .. }, Reading::Preview) => {
                document.clone().into_any_element()
            }
            (Shown::Markdown { source, .. }, Reading::Source) | (Shown::Text(source), _) => {
                source.clone().into_any_element()
            }
            (Shown::Picture(picture), _) => div()
                .size_full()
                .p(px(PICTURE_PADDING))
                .child(
                    img(picture.clone())
                        .size_full()
                        .object_fit(ObjectFit::ScaleDown),
                )
                .into_any_element(),
            (Shown::Problem(problem), _) => div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .p_6()
                .text_center()
                .text_size(px(theme::LABEL_SIZE))
                .text_color(theme::muted())
                .child(problem.clone())
                .into_any_element(),
        }
    }
}

async fn watch(
    this: WeakEntity<FileView>,
    disk: Disk,
    path: PathBuf,
    cx: &mut gpui::AsyncWindowContext,
) {
    loop {
        let (reading, on) = (path.clone(), disk.clone());
        let opened = cx
            .background_spawn(async move { on.open(reading).await })
            .await;
        let seen = this.update_in(cx, |this, window, cx| this.opened(opened, window, cx));
        let Ok(seen) = seen else {
            return;
        };
        loop {
            cx.background_executor().timer(LOOK_AGAIN).await;
            let (looking, on) = (path.clone(), disk.clone());
            let now = cx
                .background_spawn(async move { on.stamp(looking).await })
                .await;
            if now.is_ok_and(|now| seen.as_ref() != Some(&now)) {
                break;
            }
        }
    }
}

impl Render for FileView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        pane("file", Role::Region, self.label(), &self.focus_handle)
            .key_context(CONTEXT)
            .flex()
            .flex_col()
            .size_full()
            .bg(theme::background())
            .child(self.render_toolbar(window, cx))
            .child(div().flex_1().min_h_0().child(self.render_body()))
    }
}
