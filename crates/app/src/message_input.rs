use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context as _, Result};
use gpui::{
    AnyElement, App, Context, Entity, EventEmitter, Image, ImageFormat, PathPromptOptions,
    SharedString, Subscription, Window, div, prelude::*,
};
use polar_core::{Message, Upload, paths};

use crate::theme;
use crate::ui::{Icon, TextInput, TextInputEvent, attachment_chip, chip_image, icon};

const PASTED_IMAGE: &str = "Pasted image";

pub enum MessageInputEvent {
    Submitted(Message),
}

struct Staged {
    upload: Upload,
    preview: Option<Arc<Image>>,
}

pub struct MessageInput {
    input: Entity<TextInput>,
    staged: Vec<Staged>,
    problem: Option<SharedString>,
    _input_events: Subscription,
}

impl EventEmitter<MessageInputEvent> for MessageInput {}

impl MessageInput {
    pub fn new(
        placeholder: impl Into<SharedString>,
        min_rows: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = cx.new(|cx| TextInput::new(placeholder, min_rows, window, cx));
        let _input_events = cx.subscribe_in(
            &input,
            window,
            |this, _, event: &TextInputEvent, window, cx| match event {
                TextInputEvent::Submitted(text) => this.submitted(text, cx),
                TextInputEvent::PastedFiles(paths) => this.attach_paths(paths, window, cx),
                TextInputEvent::PastedImage(image) => this.attach_pasted(image, cx),
            },
        );
        Self {
            input,
            staged: Vec::new(),
            problem: None,
            _input_events,
        }
    }

    fn submitted(&mut self, text: &str, cx: &mut Context<Self>) {
        let message = Message {
            text: text.to_owned(),
            uploads: self.uploads().cloned().collect(),
        };
        if !message.is_blank() {
            cx.emit(MessageInputEvent::Submitted(message));
        }
    }

    fn uploads(&self) -> impl Iterator<Item = &Upload> {
        self.staged.iter().map(|staged| &staged.upload)
    }

    pub fn attach_paths(&mut self, paths: &[PathBuf], window: &mut Window, cx: &mut Context<Self>) {
        self.problem = None;
        for path in paths {
            self.stage(Upload::from_path(path), &paths::file_name(path), cx);
        }
        self.focus(window, cx);
        cx.notify();
    }

    fn attach_pasted(&mut self, image: &Image, cx: &mut Context<Self>) {
        self.problem = None;
        self.stage(pasted_upload(image), "the pasted image", cx);
        cx.notify();
    }

    fn stage(&mut self, upload: Result<Upload>, name: &str, cx: &mut Context<Self>) {
        match upload {
            Ok(upload) if self.uploads().any(|staged| *staged == upload) => {}
            Ok(upload) => {
                let preview = preview(&upload);
                if let Some(preview) = &preview {
                    preview.claim_asset(cx);
                }
                self.staged.push(Staged { upload, preview });
            }
            Err(error) => {
                self.problem = Some(format!("Could not attach {name}: {error:#}").into());
            }
        }
    }

    fn remove(&mut self, index: usize, cx: &mut Context<Self>) {
        if index < self.staged.len() {
            release(self.staged.remove(index), cx);
        }
        self.problem = None;
        cx.notify();
    }

    pub fn choose_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: true,
            multiple: true,
            prompt: Some("Attach".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(chosen) = chosen.await else {
                return;
            };
            this.update_in(cx, |this, window, cx| match chosen {
                Ok(Some(paths)) => this.attach_paths(&paths, window, cx),
                Ok(None) => {}
                Err(error) => {
                    this.problem = Some(format!("{error:#}").into());
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    pub fn text(&self, cx: &App) -> String {
        self.input.read(cx).text(cx)
    }

    #[cfg(test)]
    pub fn set_text(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.input
            .update(cx, |input, cx| input.set_text(text, window, cx));
    }

    #[cfg(test)]
    pub fn attached(&self) -> Vec<String> {
        self.uploads().map(Upload::name).collect()
    }

    #[cfg(test)]
    pub fn problem(&self) -> Option<SharedString> {
        self.problem.clone()
    }

    pub fn append_paragraph(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let typed = self.text(cx);
        let separator = match () {
            _ if typed.is_empty() || typed.ends_with("\n\n") => "",
            _ if typed.ends_with('\n') => "\n",
            _ => "\n\n",
        };
        self.input.update(cx, |input, cx| {
            input.append(&format!("{separator}{text}"), window, cx)
        });
    }

    pub fn restore(&mut self, message: Message, window: &mut Window, cx: &mut Context<Self>) {
        self.problem = None;
        if !message.text.is_empty() {
            self.append_paragraph(&message.text, window, cx);
        }
        for upload in message.uploads {
            let name = upload.name();
            self.stage(Ok(upload), &name, cx);
        }
        self.focus(window, cx);
        cx.notify();
    }

    pub fn clear_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |input, cx| input.clear(window, cx));
    }

    pub fn clear(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.clear_text(window, cx);
        for staged in std::mem::take(&mut self.staged) {
            release(staged, cx);
        }
        self.problem = None;
        cx.notify();
    }

    pub fn submit(&mut self, cx: &mut Context<Self>) {
        self.input.update(cx, |input, cx| input.submit(cx));
    }

    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |input, cx| input.focus(window, cx));
    }

    fn render_staged(&self, index: usize, staged: &Staged, cx: &Context<Self>) -> AnyElement {
        let folder = staged
            .upload
            .path()
            .and_then(Path::parent)
            .map(paths::abbreviate_home);
        attachment_chip(
            staged.preview.clone().map(chip_image),
            staged.upload.name(),
            folder,
        )
        .child(
            div()
                .id(("remove-attachment", index))
                .group("remove-attachment")
                .flex_none()
                .p_1()
                .rounded_md()
                .cursor_pointer()
                .hover(|style| style.bg(theme::button()))
                .child(
                    icon(Icon::Close)
                        .size_3()
                        .text_color(theme::muted())
                        .group_hover("remove-attachment", |style| style.text_color(theme::text())),
                )
                .on_click(cx.listener(move |this, _, _, cx| this.remove(index, cx))),
        )
        .into_any_element()
    }
}

impl Render for MessageInput {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let staged: Vec<AnyElement> = self
            .staged
            .iter()
            .enumerate()
            .map(|(index, staged)| self.render_staged(index, staged, cx))
            .collect();
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap_2()
            .when(!staged.is_empty(), |input| {
                input.child(div().flex().flex_wrap().gap_2().children(staged))
            })
            .child(self.input.clone())
            .children(self.problem.clone().map(|problem| {
                div()
                    .px_2()
                    .text_sm()
                    .text_color(theme::danger())
                    .child(problem)
            }))
    }
}

fn preview(upload: &Upload) -> Option<Arc<Image>> {
    let Upload::Image(image) = upload else {
        return None;
    };
    let format = ImageFormat::from_mime_type(image.media_type)?;
    Some(Arc::new(Image::from_bytes(format, image.bytes.to_vec())))
}

fn release(staged: Staged, cx: &mut App) {
    if let Some(preview) = staged.preview {
        preview.release_asset(cx);
    }
}

fn pasted_upload(image: &Image) -> Result<Upload> {
    if let Some(upload) = Upload::from_image(PASTED_IMAGE, image.bytes.clone()) {
        return Ok(upload);
    }
    let mut png = Cursor::new(Vec::new());
    image::load_from_memory(&image.bytes)
        .and_then(|decoded| decoded.write_to(&mut png, image::ImageFormat::Png))
        .context("it is not an image this app can read")?;
    Upload::from_image(PASTED_IMAGE, png.into_inner()).context("it could not be converted")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pasted_image_in_another_format_becomes_a_png() {
        let mut tiff = Cursor::new(Vec::new());
        image::DynamicImage::new_rgba8(4, 2)
            .write_to(&mut tiff, image::ImageFormat::Tiff)
            .unwrap();
        let pasted = Image::from_bytes(ImageFormat::Tiff, tiff.into_inner());
        let Upload::Image(upload) = pasted_upload(&pasted).unwrap() else {
            panic!("a pasted image is an image");
        };
        assert_eq!(upload.media_type, "image/png");
        let decoded = image::load_from_memory(&upload.bytes).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (4, 2));

        let unreadable = Image::from_bytes(ImageFormat::Svg, b"<svg/>".to_vec());
        assert!(pasted_upload(&unreadable).is_err());
    }
}
