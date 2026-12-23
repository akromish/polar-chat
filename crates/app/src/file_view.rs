use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use gpui::{
    AnyElement, App, Context, Entity, FocusHandle, Image, ImageFormat, ObjectFit, Role,
    SharedString, Task, WeakEntity, Window, div, img, prelude::*, px,
};
use polar_core::FileLink;
use polar_core::files::{self, Contents, Stamp, Unreadable};
use polar_core::paths;

use crate::distant::{Disk, Opened};
use crate::theme;
use crate::ui::{self, Document, Folders, Icon, SourceView, pane, quiet_icon_button, segments};

pub const CONTEXT: &str = "FileView";
pub const LOOK_AGAIN: Duration = Duration::from_secs(1);
const PICTURE_PADDING: f32 = 24.;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Reading {
    Preview,
    Source,
}

enum Shown {
    Nothing,
    Markdown {
        document: Entity<Document>,
        source: Entity<SourceView>,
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
            (Ok(Contents::Markdown(text)), Shown::Markdown { document, source }) => {
                document.update(cx, |document, cx| document.set_text(&text, cx));
                source.update(cx, |source, cx| source.set_text(&text, window, cx));
            }
            (Ok(Contents::Text(text)), Shown::Text(source)) => {
                source.update(cx, |source, cx| source.set_text(&text, window, cx));
            }
            (Ok(Contents::Markdown(text)), _) => {
                let folders = self.folders();
                self.shown = Shown::Markdown {
                    document: cx.new(|cx| Document::new(&text, folders, cx)),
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

    fn render_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let is_markdown = matches!(self.shown, Shown::Markdown { .. });
        let is_in_finder = self.can_add_to_chat() && self.disk.is_here();
        let this = cx.entity();
        let path = self.path.clone();
        ui::toolbar()
            .gap_2()
            .pl_3()
            .child(
                ui::title_text(self.shown_path())
                    .flex_1()
                    .font_family(theme::MONO_FONT)
                    .text_size(px(theme::SMALL_SIZE))
                    .text_color(theme::muted()),
            )
            .when(is_markdown, |toolbar| {
                toolbar.child(segments(
                    "file-reading",
                    "View",
                    &[(Reading::Preview, "Preview"), (Reading::Source, "Source")],
                    self.reading,
                    move |reading, _, cx| {
                        this.update(cx, |this, cx| {
                            this.reading = reading;
                            cx.notify();
                        });
                    },
                ))
            })
            .when(is_in_finder, |toolbar| {
                toolbar.child(
                    quiet_icon_button("show-in-finder", Icon::Folder, "Show in Finder")
                        .flex_none()
                        .on_click(move |_, _, cx| cx.reveal_path(&path)),
                )
            })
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
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        pane("file", Role::Region, self.label(), &self.focus_handle)
            .key_context(CONTEXT)
            .flex()
            .flex_col()
            .size_full()
            .bg(theme::background())
            .child(self.render_toolbar(cx))
            .child(div().flex_1().min_h_0().child(self.render_body()))
    }
}
