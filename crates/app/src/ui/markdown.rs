use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::Duration;

use gpui::{
    AnyElement, App, ClipboardItem, ElementId, ImageSource, SharedString, SharedUri,
    StyleRefinement, Task, Window, prelude::*, px,
};
use gpui_component::text::{MarkdownExtensions, TextView, TextViewStyle};

use super::{Icon, icon_button};

pub const COPIED_FOR: Duration = Duration::from_secs(2);

const CODE_SIZE: f32 = 12.;
const CODE_LINE_HEIGHT: f32 = 16.;
const COPY_BUTTON_SIZE: f32 = 24.;
const COPY_BUTTON_ROOM: f32 = 40.;

static EXTENSIONS: LazyLock<MarkdownExtensions> =
    LazyLock::new(|| MarkdownExtensions::default().raw_html(false));

pub fn markdown(
    id: impl Into<ElementId>,
    text: impl Into<SharedString>,
    base_dir: &Path,
) -> AnyElement {
    let base_dir = base_dir.to_owned();
    TextView::markdown(id, text)
        .markdown_extensions(EXTENSIONS.clone())
        .image_source(move |uri| match local_image(uri, &base_dir) {
            Some(path) => ImageSource::from(path),
            None => ImageSource::from(|_: &mut Window, _: &mut App| None),
        })
        .style(TextViewStyle::default().code_block(code_block_style()))
        .code_block_actions(|block, _, _| CopyButton { text: block.code() })
        .selectable(true)
        .into_any_element()
}

fn code_block_style() -> StyleRefinement {
    StyleRefinement::default()
        .py_3()
        .pl_3()
        .pr(px(COPY_BUTTON_ROOM))
        .rounded_md()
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
        let glyph = match copied.read(cx) {
            Some(_) => Icon::Check,
            None => Icon::Copy,
        };
        icon_button("copy", glyph)
            .size(px(COPY_BUTTON_SIZE))
            .on_click(move |_, _, cx| {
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
