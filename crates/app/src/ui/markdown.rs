use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use gpui::{AnyElement, App, ElementId, ImageSource, SharedString, SharedUri, Window, prelude::*};
use gpui_component::text::{MarkdownExtensions, TextView};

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
        .selectable(true)
        .into_any_element()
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
