use std::cell::Cell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::time::Duration;

use gpui::{
    Action, AnyElement, App, ClickEvent, ClipboardItem, Context, ElementId, Entity, ImageSource,
    ListOffset, MouseButton, Role, SharedString, SharedUri, StyleRefinement, Task, Window, div,
    prelude::*, px, rems,
};
use gpui_base::text::editor_host::{BlockNode, Paragraph, parse_markdown};
use gpui_component::text::{
    FrontmatterPlugin, InlineElement, InlineRenderContext, MarkdownExtensions, MarkdownNode,
    MarkdownParseContext, MarkdownPlugin, TextView, TextViewState, TextViewStyle,
    markdown_ast::Node,
};
use polar_core::{CHAT_LINK, FileLink, ThreadId, linked_chat, paths, runnable};

use super::{Control, Icon, compact_icon_button, control, open_image};
use crate::theme;

pub const COPIED_FOR: Duration = Duration::from_secs(2);

const CODE_SIZE: f32 = 12.;
const CODE_LINE_HEIGHT: f32 = 16.;
const BUTTONS_ROOM: f32 = 68.;
const MENTION: &str = "file-mention";
const LOCAL_IMAGE: &str = "local-image";
const MENTION_SCALE: f32 = 0.875;
const PARAGRAPH_GAP: f32 = 0.8;
const DOCUMENT_PADDING: f32 = 24.;
const DOCUMENT_TOP: f32 = 12.;
const DOCUMENT_MAX_WIDTH: f32 = 720.;

#[derive(Debug, Clone, PartialEq, Action)]
#[action(namespace = files, no_json)]
pub struct OpenFile(pub FileLink);

#[derive(Debug, Clone, PartialEq, Action)]
#[action(namespace = chats, no_json)]
pub struct OpenChat(pub ThreadId);

#[derive(Debug, Clone, PartialEq, Action)]
#[action(namespace = files, no_json)]
pub struct FollowLink {
    pub url: String,
    pub folders: Vec<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Action)]
#[action(namespace = chats, no_json)]
pub struct RunCommand {
    pub command: String,
    pub chat: ThreadId,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Folders {
    Here(Vec<PathBuf>),
    Elsewhere(Vec<PathBuf>),
}

impl Folders {
    fn on_this_disk(&self) -> &[PathBuf] {
        match self {
            Self::Here(folders) => folders,
            Self::Elsewhere(_) => &[],
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Place {
    Reply,
    Document,
}

type Extensions = HashMap<(Place, Folders), MarkdownExtensions>;

static EXTENSIONS: LazyLock<Mutex<Extensions>> = LazyLock::new(Mutex::default);

thread_local! {
    static REPLY_WIDTH: Cell<f32> = const { Cell::new(f32::MAX) };
}

pub fn set_reply_width(width: f32) {
    REPLY_WIDTH.set(width);
}

fn extensions(place: Place, folders: &Folders) -> MarkdownExtensions {
    let mut made = EXTENSIONS.lock().unwrap_or_else(PoisonError::into_inner);
    made.entry((place, folders.clone()))
        .or_insert_with(|| {
            let extensions = MarkdownExtensions::default()
                .raw_html(false)
                .frontmatter()
                .plugin(FrontmatterPlugin::new());
            let Folders::Here(folders) = folders else {
                return extensions;
            };
            let extensions = extensions.plugin(FileMentions {
                folders: folders.clone(),
            });
            match place {
                Place::Reply => extensions.plugin(LocalImages {
                    folder: folders.first().cloned().unwrap_or_default(),
                }),
                Place::Document => extensions,
            }
        })
        .clone()
}

pub fn markdown(
    id: impl Into<ElementId>,
    text: impl Into<SharedString>,
    folders: &Folders,
) -> AnyElement {
    dressed(TextView::markdown(id, text), Place::Reply, folders).into_any_element()
}

pub fn reply(
    id: impl Into<ElementId>,
    text: impl Into<SharedString>,
    folders: &Folders,
    chat: ThreadId,
) -> AnyElement {
    dressed(TextView::markdown(id, text), Place::Reply, folders)
        .code_block_actions(move |block, _, _| {
            let language = block.lang().unwrap_or_default();
            let run = runnable(&language, &block.code()).map(|command| RunCommand {
                command,
                chat: chat.clone(),
            });
            div()
                .flex()
                .children(run.map(run_button))
                .child(CopyButton { text: block.code() })
        })
        .into_any_element()
}

fn run_button(run: RunCommand) -> Control {
    compact_icon_button("run", Icon::Play, "Run in the terminal").on_click(move |_, window, cx| {
        window.dispatch_action(Box::new(run.clone()), cx);
    })
}

fn dressed(view: TextView, place: Place, folders: &Folders) -> TextView {
    let image_folder = folders.on_this_disk().first().cloned();
    let link_folders = folders.clone();
    view.markdown_extensions(extensions(place, folders))
        .image_source(move |uri| {
            match image_folder
                .as_ref()
                .and_then(|folder| local_image(uri, folder))
            {
                Some(path) => ImageSource::from(path),
                None => ImageSource::from(|_: &mut Window, _: &mut App| None),
            }
        })
        .on_link_click(move |url, event, window, cx| {
            let is_place_in_the_text = url.starts_with('#');
            if is_place_in_the_text || !follows(event) {
                return;
            }
            if url.starts_with(CHAT_LINK) {
                if let Some(chat) = linked_chat(url) {
                    window.dispatch_action(Box::new(OpenChat(chat)), cx);
                }
                return;
            }
            let folders = match &link_folders {
                Folders::Here(folders) => folders,
                Folders::Elsewhere(folders) => {
                    let follow = FollowLink {
                        url: url.to_string(),
                        folders: folders.clone(),
                    };
                    return window.dispatch_action(Box::new(follow), cx);
                }
            };
            match FileLink::from_url(url, folders) {
                Some(link) => window.dispatch_action(Box::new(OpenFile(link)), cx),
                None => cx.open_url(url),
            }
        })
        .style(
            TextViewStyle::default()
                .paragraph_gap(rems(PARAGRAPH_GAP))
                .code_block(code_block_style()),
        )
        .code_block_actions(|block, _, _| CopyButton { text: block.code() })
        .selectable(true)
}

fn follows(event: &ClickEvent) -> bool {
    match event {
        ClickEvent::Mouse(click) => {
            matches!(click.up.button, MouseButton::Left | MouseButton::Middle)
        }
        ClickEvent::Keyboard(_) => true,
        ClickEvent::Touch(click) => !click.long_press,
    }
}

struct FileMentions {
    folders: Vec<PathBuf>,
}

impl MarkdownPlugin for FileMentions {
    fn name(&self) -> &str {
        MENTION
    }

    fn parse(&self, node: &Node, cx: &MarkdownParseContext<'_>) -> Option<MarkdownNode> {
        let Node::InlineCode(code) = node else {
            return None;
        };
        let link = FileLink::mentioned(&code.value, &self.folders)?;
        let source = cx.node_source(node).unwrap_or(&code.value).to_owned();
        Some(
            MarkdownNode::new(MENTION, link)
                .text(code.value.clone())
                .markdown(source),
        )
    }

    fn render_inline(
        &self,
        node: &MarkdownNode,
        context: &InlineRenderContext,
        window: &mut Window,
        _: &mut App,
    ) -> Option<InlineElement> {
        let link = node.data::<FileLink>()?.clone();
        let start = node.source_range().map_or(0, |range| range.start);
        let size = context.font_size() * MENTION_SCALE;
        let letters = window.text_system();
        let font = letters.resolve_font(&gpui::font(theme::MONO_FONT));
        let ascent = letters.ascent(font, size);
        let height = ascent + letters.descent(font, size).abs();
        let path = SharedString::from(node.as_text().to_owned());
        let mention = InlineElement::new(
            control((MENTION, start), Role::Link, path.clone())
                .max_w_full()
                .truncate()
                .px_1()
                .rounded(px(theme::SMALL_RADIUS))
                .bg(theme::button())
                .font_family(theme::MONO_FONT)
                .text_size(size)
                .line_height(height)
                .text_color(theme::link())
                .hover(|mention| mention.underline())
                .on_click(move |event, window, cx| {
                    if follows(event) {
                        window.dispatch_action(Box::new(OpenFile(link.clone())), cx);
                    }
                })
                .child(path),
        );
        Some(mention.with_baseline(ascent))
    }
}

struct LocalImages {
    folder: PathBuf,
}

impl MarkdownPlugin for LocalImages {
    fn name(&self) -> &str {
        LOCAL_IMAGE
    }

    fn parse(&self, node: &Node, cx: &MarkdownParseContext<'_>) -> Option<MarkdownNode> {
        let Node::Image(image) = node else {
            return None;
        };
        let path = local_image(&image.url.clone().into(), &self.folder)?;
        let source = cx.node_source(node).unwrap_or(&image.alt).to_owned();
        Some(
            MarkdownNode::new(LOCAL_IMAGE, path)
                .text(image.alt.clone())
                .markdown(source),
        )
    }

    fn render_inline(
        &self,
        node: &MarkdownNode,
        _: &InlineRenderContext,
        _: &mut Window,
        _: &mut App,
    ) -> Option<InlineElement> {
        let path = node.data::<PathBuf>()?.clone();
        let start = node.source_range().map_or(0, |range| range.start);
        let name = match node.as_text() {
            "" => paths::file_name(&path),
            alt => alt.to_owned(),
        };
        let room = (REPLY_WIDTH.get(), f32::MAX);
        Some(InlineElement::new(open_image(
            (LOCAL_IMAGE, start),
            name,
            path,
            room,
        )))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Heading {
    pub title: SharedString,
    pub level: u8,
    pub line: u32,
    block: usize,
}

fn words(paragraph: &Paragraph) -> String {
    let words = paragraph.children().iter().map(|part| part.text());
    words.collect::<String>().trim().to_owned()
}

fn headings(text: &str, extensions: MarkdownExtensions) -> Vec<Heading> {
    let blocks = parse_markdown(text, Arc::new(extensions)).unwrap_or_default();
    let found = blocks.iter().enumerate().filter_map(|(block, node)| {
        let BlockNode::Heading {
            level,
            children,
            span,
        } = node
        else {
            return None;
        };
        let before = text.get(..span.as_ref()?.start)?;
        let title = words(children);
        (!title.is_empty()).then(|| Heading {
            title: title.into(),
            level: *level,
            line: before.matches('\n').count() as u32 + 1,
            block,
        })
    });
    found.collect()
}

pub struct Document {
    state: Entity<TextViewState>,
    folders: Folders,
    place: Rc<Cell<Option<ListOffset>>>,
    headings: Vec<Heading>,
    _outline: Task<()>,
}

#[derive(IntoElement)]
struct KeepPlace {
    state: Entity<TextViewState>,
    place: Rc<Cell<Option<ListOffset>>>,
}

impl RenderOnce for KeepPlace {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = self.state.read(cx);
        if !state.is_parsing()
            && let Some(place) = self.place.take()
        {
            state.list_state().scroll_to(place);
        }
        gpui::Empty
    }
}

impl Document {
    pub fn new(text: &str, folders: Folders, cx: &mut Context<Self>) -> Self {
        Self {
            state: cx.new(|cx| TextViewState::markdown(text, cx)),
            _outline: Self::read_headings(text, &folders, cx),
            folders,
            place: Rc::default(),
            headings: Vec::new(),
        }
    }

    fn read_headings(text: &str, folders: &Folders, cx: &Context<Self>) -> Task<()> {
        let text = text.to_owned();
        let extensions = extensions(Place::Document, folders);
        cx.spawn(async move |this, cx| {
            let found = cx
                .background_spawn(async move { headings(&text, extensions) })
                .await;
            this.update(cx, |this, cx| {
                this.headings = found;
                cx.notify();
            })
            .ok();
        })
    }

    pub fn headings(&self) -> &[Heading] {
        &self.headings
    }

    pub fn show_heading(&mut self, heading: &Heading, cx: &mut Context<Self>) {
        self.place.take();
        let list = self.state.read(cx).list_state().clone();
        list.scroll_to(ListOffset {
            item_ix: heading.block,
            offset_in_item: px(0.),
        });
        self.state.update(cx, |_, cx| cx.notify());
        cx.notify();
    }

    pub fn set_text(&mut self, text: &str, cx: &mut Context<Self>) {
        if self.place.get().is_none() {
            let place = self.state.read(cx).list_state().logical_scroll_top();
            self.place.set(Some(place));
        }
        self._outline = Self::read_headings(text, &self.folders, cx);
        self.state.update(cx, |state, cx| state.set_text(text, cx));
    }

    pub fn selection(&self, cx: &App) -> String {
        self.state.read(cx).selected_text()
    }

    #[cfg(test)]
    pub fn text(&self, cx: &App) -> String {
        self.state.read(cx).rendered_text().as_str().to_owned()
    }

    #[cfg(test)]
    pub fn select_all(&self, cx: &mut App) {
        self.state.update(cx, |state, cx| state.select_all(cx));
    }

    #[cfg(test)]
    pub fn scroll_top(&self, cx: &App) -> ListOffset {
        self.state.read(cx).list_state().logical_scroll_top()
    }
}

impl Render for Document {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let view =
            dressed(TextView::new(&self.state), Place::Document, &self.folders).scrollable(true);
        div().size_full().flex().justify_center().child(
            div()
                .size_full()
                .max_w(px(DOCUMENT_MAX_WIDTH + 2. * DOCUMENT_PADDING))
                .child(view.px(px(DOCUMENT_PADDING)).pt(px(DOCUMENT_TOP)))
                .child(KeepPlace {
                    state: self.state.clone(),
                    place: self.place.clone(),
                }),
        )
    }
}

fn code_block_style() -> StyleRefinement {
    StyleRefinement::default()
        .py_3()
        .pl_3()
        .pr(px(BUTTONS_ROOM))
        .rounded(px(theme::CARD_RADIUS))
        .text_size(px(CODE_SIZE))
        .line_height(px(CODE_LINE_HEIGHT))
}

#[derive(IntoElement)]
struct CopyButton {
    text: SharedString,
}

impl RenderOnce for CopyButton {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let copied = window.use_keyed_state("copied", cx, |_, _| None::<Task<()>>);
        let (glyph, name) = match copied.read(cx) {
            Some(_) => (Icon::Check, "Copied"),
            None => (Icon::Copy, "Copy code"),
        };
        compact_icon_button("copy", glyph, name).on_click(move |_, _, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(self.text.to_string()));
            copied.update(cx, |copied, cx| {
                *copied = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(COPIED_FOR).await;
                    this.update(cx, |copied, cx| {
                        *copied = None;
                        cx.notify();
                    })
                    .ok();
                }));
                cx.notify();
            });
        })
    }
}

fn local_image(uri: &SharedUri, base_dir: &Path) -> Option<PathBuf> {
    let uri: &str = uri.as_ref();
    let path = match uri.strip_prefix("file://") {
        Some(path) => path,
        None if uri.contains("://") || uri.starts_with("data:") => return None,
        None => uri,
    };
    Some(base_dir.join(path))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn resolve(uri: &str) -> Option<PathBuf> {
        local_image(&SharedUri::from(uri.to_owned()), Path::new("/work"))
    }

    #[test]
    fn an_outline_has_the_headings_of_the_text_itself() {
        let text = "---\ntitle: x\n---\n\n# One `code`\n\ntext\n\n```sh\n# not one\n```\n\n> # quoted\n\nTwo\n---\n\n###\n";
        let found = headings(
            text,
            extensions(Place::Document, &Folders::Here(Vec::new())),
        );
        let found: Vec<_> = found
            .iter()
            .map(|heading| (heading.title.as_ref(), heading.level, heading.line))
            .collect();
        assert_eq!(found, [("One code", 1, 5), ("Two", 2, 15)]);
    }

    #[test]
    fn only_files_on_this_machine_are_images() {
        assert_eq!(resolve("chart.png"), Some("/work/chart.png".into()));
        assert_eq!(resolve("out/chart.png"), Some("/work/out/chart.png".into()));
        assert_eq!(resolve("/tmp/chart.png"), Some("/tmp/chart.png".into()));
        assert_eq!(resolve("file:///tmp/a.png"), Some("/tmp/a.png".into()));

        assert_eq!(resolve("https://example.com/a.png"), None);
        assert_eq!(resolve("http://example.com/a.png?q=secret"), None);
        assert_eq!(resolve("data:image/png;base64,iVBORw0KGgo="), None);
        assert_eq!(resolve("ftp://example.com/a.png"), None);
    }
}
