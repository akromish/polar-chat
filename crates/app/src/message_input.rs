use std::cmp::Ordering;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context as _, Result};
use gpui::{
    AnyElement, App, Context, Entity, EventEmitter, Image, ImageFormat, KeyDownEvent,
    PathPromptOptions, Pixels, Role, SharedString, Subscription, Task, Window, div, prelude::*, px,
};
use polar_core::{
    ChatRef, Message, ThreadId, Upload, image_mark, image_marks, linked_chat, mention_at, paths,
    renumbered,
};
use polar_speech::{Event, Recording};

use crate::chat_menu::{ChatMenu, KnownChats, Picking};
use crate::dictation::Dictation;
use crate::family::CHAT;
use crate::theme;
use crate::ui::{
    Icon, MenuKey, Placement, Submit, TextInput, TextInputEvent, attachment_chip, chip_icon,
    chip_image, icon, icon_control, popup,
};

const MODEL_READY: &str = "The speech model is ready. Press the microphone to dictate.";

const NOTHING_HEARD: &str = "No words were heard.";

const LONGEST_LIVE_TEXT: usize = 240;

const PASTED_IMAGE: &str = "Pasted image";

pub enum MessageInputEvent {
    Submitted(Message, Submit),
    Changed,
    DictationOver,
}

struct Staged {
    upload: Upload,
    preview: Option<Arc<Image>>,
}

#[derive(Debug, Clone, PartialEq)]
enum Phase {
    Starting,
    Downloading { received: u64, total: u64 },
    Listening,
    Finishing,
}

struct Dictating {
    recording: Recording,
    phase: Phase,
    heard: String,
    send: Option<Submit>,
    _events: Task<()>,
}

pub struct MessageInput {
    dictation: Entity<Dictation>,
    known: Entity<KnownChats>,
    own_chat: Option<ThreadId>,
    machine: Option<String>,
    menu: Option<ChatMenu>,
    menu_closed_at: Option<usize>,
    dictating: Option<Dictating>,
    note: Option<SharedString>,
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
        dictation: Entity<Dictation>,
        known: Entity<KnownChats>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = cx.new(|cx| TextInput::new(placeholder, min_rows, window, cx));
        let _input_events = cx.subscribe_in(
            &input,
            window,
            |this, _, event: &TextInputEvent, window, cx| match event {
                TextInputEvent::Submitted(text, how) => this.submitted(text, *how, cx),
                TextInputEvent::Changed => {
                    this.show_marks(cx);
                    this.look_for_mention(cx);
                    cx.emit(MessageInputEvent::Changed);
                }
                TextInputEvent::Menu(key) => this.pressed_in_menu(*key, window, cx),
                TextInputEvent::PastedChat(text) => this.pasted_chat(text, window, cx),
                TextInputEvent::PastedFiles(paths) => this.paste_paths(paths, window, cx),
                TextInputEvent::PastedImage(image) => this.attach_pasted(image, window, cx),
            },
        );
        Self {
            dictation,
            known,
            own_chat: None,
            machine: None,
            menu: None,
            menu_closed_at: None,
            dictating: None,
            note: None,
            input,
            staged: Vec::new(),
            problem: None,
            _input_events,
        }
    }

    pub fn in_chat(mut self, chat: ThreadId) -> Self {
        self.own_chat = Some(chat);
        self
    }

    pub fn set_machine(&mut self, machine: Option<String>, cx: &mut Context<Self>) {
        self.machine = machine;
        self.show_menu(None, cx);
    }

    fn machine<'a>(&'a self, known: &'a KnownChats) -> Option<&'a str> {
        match &self.own_chat {
            Some(chat) => known.machine_of(chat),
            None => self.machine.as_deref(),
        }
    }

    fn look_for_mention(&mut self, cx: &mut Context<Self>) {
        let input = self.input.read(cx);
        let (text, cursor) = (input.text(cx), input.cursor(cx));
        let typed_at = mention_at(&text, cursor);
        let starts_at = typed_at.as_ref().map(|range| range.start);
        if self.menu_closed_at != starts_at {
            self.menu_closed_at = None;
        }
        let menu = typed_at
            .filter(|_| self.menu_closed_at.is_none())
            .and_then(|range| {
                let typed = text[range.start + 1..range.end].to_owned();
                let known = self.known.read(cx);
                let machine = self.machine(known);
                ChatMenu::of(range, &typed, known, machine, self.own_chat.as_ref())
            });
        self.show_menu(menu, cx);
    }

    fn show_menu(&mut self, menu: Option<ChatMenu>, cx: &mut Context<Self>) {
        let open = menu.is_some();
        self.menu = menu;
        self.input.update(cx, |input, cx| {
            input.set_menu_open(open);
            cx.notify();
        });
        cx.notify();
    }

    fn close_menu(&mut self, cx: &mut Context<Self>) {
        self.menu_closed_at = self.menu.as_ref().map(ChatMenu::starts_at);
        self.show_menu(None, cx);
    }

    fn pressed_in_menu(&mut self, key: MenuKey, window: &mut Window, cx: &mut Context<Self>) {
        let Some(menu) = &mut self.menu else {
            return;
        };
        match menu.press(key) {
            Picking::On => cx.notify(),
            Picking::Chose(chat) => self.mention(chat, window, cx),
            Picking::Closed => self.close_menu(cx),
        }
    }

    fn picked_in_menu(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let menu = self.menu.as_ref();
        if let Some(chat) = menu.and_then(|menu| menu.chat(index)).cloned() {
            self.mention(chat, window, cx);
        }
        self.focus(window, cx);
    }

    fn mention(&mut self, chat: ChatRef, window: &mut Window, cx: &mut Context<Self>) {
        let input = self.input.read(cx);
        let typed_at = mention_at(&input.text(cx), input.cursor(cx));
        self.show_menu(None, cx);
        if let Some(typed_at) = typed_at {
            let title = format!("{} ", quoted(&chat));
            self.input
                .update(cx, |input, cx| input.replace(typed_at, &title, window, cx));
            self.stage_chat(chat, cx);
        }
    }

    fn pasted_chat(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let known = self.known.read(cx);
        let machine = self.machine(known);
        let chat = linked_chat(text)
            .filter(|id| known.machine_of(id) == machine)
            .and_then(|id| known.get(&id).cloned());
        let written = match &chat {
            Some(chat) => quoted(chat),
            None => text.to_owned(),
        };
        self.input
            .update(cx, |input, cx| input.write(&written, window, cx));
        if let Some(chat) = chat {
            self.stage_chat(chat, cx);
        }
    }

    fn stage_chat(&mut self, chat: ChatRef, cx: &mut Context<Self>) {
        self.problem = None;
        let title = chat.title.clone();
        self.stage(Ok(Upload::Chat(chat)), &title, cx);
        cx.notify();
    }

    #[cfg(test)]
    pub fn chats_offered(&self) -> Option<Vec<String>> {
        let menu = self.menu.as_ref()?;
        Some(
            (0..)
                .map_while(|index| menu.chat(index))
                .map(|chat| chat.title.clone())
                .collect(),
        )
    }

    fn submitted(&mut self, text: &str, how: Submit, cx: &mut Context<Self>) {
        if let Some(dictating) = &mut self.dictating {
            match dictating.phase {
                Phase::Listening | Phase::Finishing => {
                    dictating.send = Some(how);
                    dictating.recording.finish();
                    return;
                }
                Phase::Starting => self.cancel_dictation(cx),
                Phase::Downloading { .. } => {}
            }
        }
        let message = self.message_with(text.to_owned());
        if !message.is_blank() {
            cx.emit(MessageInputEvent::Submitted(message, how));
        }
    }

    fn message_with(&self, text: String) -> Message {
        Message {
            text,
            uploads: self.uploads().cloned().collect(),
            ..Message::default()
        }
    }

    pub fn message(&self, cx: &App) -> Message {
        self.message_with(self.text(cx))
    }

    pub fn offers_dictation(&self, cx: &App) -> bool {
        self.dictation.read(cx).is_offered()
    }

    pub fn has_keyboard(&self, window: &Window, cx: &App) -> bool {
        self.input.read(cx).is_focused(window, cx)
    }

    pub fn is_dictating(&self) -> bool {
        self.dictating.is_some()
    }

    pub fn is_hearing(&self) -> bool {
        self.dictating
            .as_ref()
            .is_some_and(|dictating| matches!(dictating.phase, Phase::Listening | Phase::Finishing))
    }

    pub fn prepare_dictation(&self, cx: &App) {
        self.dictation.read(cx).prepare();
    }

    pub fn toggle_dictation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match &self.dictating {
            None => self.start_dictation(window, cx),
            Some(dictating) => match dictating.phase {
                Phase::Listening => dictating.recording.finish(),
                Phase::Finishing => {}
                Phase::Starting | Phase::Downloading { .. } => self.cancel_dictation(cx),
            },
        }
    }

    pub fn leave_dictation(&mut self, cx: &mut Context<Self>) {
        if let Some(dictating) = &self.dictating {
            match dictating.phase {
                Phase::Listening => dictating.recording.finish(),
                Phase::Starting => self.cancel_dictation(cx),
                Phase::Finishing | Phase::Downloading { .. } => {}
            }
        }
    }

    fn cancel_dictation(&mut self, cx: &mut Context<Self>) {
        self.dictating = None;
        cx.emit(MessageInputEvent::DictationOver);
        cx.notify();
    }

    fn start_dictation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let this = cx.entity();
        let started = self.dictation.update(cx, |dictation, _| {
            let recording = dictation.start()?;
            Some((recording, dictation.hand_to(&this)))
        });
        let Some((recording, earlier)) = started else {
            return;
        };
        if let Some(earlier) = earlier {
            earlier.update(cx, |earlier, cx| earlier.leave_dictation(cx));
        }
        self.problem = None;
        self.note = None;
        let events = recording.events();
        let _events = cx.spawn_in(window, async move |this, cx| {
            while let Ok(event) = events.recv().await {
                let handled =
                    this.update_in(cx, |this, window, cx| this.dictated(event, window, cx));
                if handled.is_err() {
                    break;
                }
            }
        });
        self.dictating = Some(Dictating {
            recording,
            phase: Phase::Starting,
            heard: String::new(),
            send: None,
            _events,
        });
        self.focus(window, cx);
        cx.notify();
    }

    fn dictated(&mut self, event: Event, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dictating) = &mut self.dictating else {
            return;
        };
        match event {
            Event::Downloading { received, total } => {
                dictating.phase = Phase::Downloading { received, total };
            }
            Event::Listening => dictating.phase = Phase::Listening,
            Event::Heard(text) => dictating.heard = text,
            Event::Finishing => dictating.phase = Phase::Finishing,
            Event::Downloaded => {
                self.note = Some(MODEL_READY.into());
                self.end_dictation(cx);
            }
            Event::Failed(problem) => {
                self.problem = Some(problem.into());
                self.end_dictation(cx);
                cx.emit(MessageInputEvent::DictationOver);
            }
            Event::Finished(text) => {
                let send = dictating.send;
                self.end_dictation(cx);
                match text.is_empty() {
                    true if send.is_none() => self.note = Some(NOTHING_HEARD.into()),
                    true => {}
                    false => self
                        .input
                        .update(cx, |input, cx| input.insert_spoken(&text, window, cx)),
                }
                match send {
                    Some(how) if self.has_draft(cx) => self.submit_as(how, cx),
                    _ => cx.emit(MessageInputEvent::DictationOver),
                }
            }
        }
        cx.notify();
    }

    fn end_dictation(&mut self, cx: &mut Context<Self>) {
        if let Some(ended) = self.dictating.take() {
            cx.defer(move |_| drop(ended));
        }
    }

    fn dictation_line(&self) -> Option<SharedString> {
        let Some(dictating) = &self.dictating else {
            return self.note.clone();
        };
        Some(match &dictating.phase {
            Phase::Starting => "Starting the microphone\u{2026}".into(),
            Phase::Downloading { received, total } => format!(
                "Downloading the speech model, this once: {} of {} MB",
                received / 1_000_000,
                total / 1_000_000
            )
            .into(),
            Phase::Listening if dictating.heard.is_empty() => {
                "Listening. Return sends, Escape discards.".into()
            }
            Phase::Listening => live_text(&dictating.heard).into(),
            Phase::Finishing => "Writing it down\u{2026}".into(),
        })
    }

    #[cfg(test)]
    pub fn dictation_text(&self) -> Option<String> {
        self.dictation_line().map(|line| line.to_string())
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

    fn paste_paths(&mut self, paths: &[PathBuf], window: &mut Window, cx: &mut Context<Self>) {
        self.problem = None;
        for path in paths {
            self.paste(Upload::from_path(path), &paths::file_name(path), window, cx);
        }
        self.focus(window, cx);
        cx.notify();
    }

    fn attach_pasted(&mut self, image: &Image, window: &mut Window, cx: &mut Context<Self>) {
        self.problem = None;
        self.paste(pasted_upload(image), "the pasted image", window, cx);
        cx.notify();
    }

    fn paste(
        &mut self,
        upload: Result<Upload>,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let pasted = upload.as_ref().ok().cloned();
        self.stage(upload, name, cx);
        let number = pasted.and_then(|upload| self.image_number(&upload));
        if let Some(number) = number
            && !self.input.read(cx).is_blank(cx)
        {
            let mark = image_mark(number);
            self.input
                .update(cx, |input, cx| input.insert_mark(&mark, window, cx));
        }
    }

    fn images(&self) -> impl Iterator<Item = &Upload> {
        self.uploads()
            .filter(|upload| matches!(upload, Upload::Image(_)))
    }

    fn image_number(&self, upload: &Upload) -> Option<usize> {
        let index = self.images().position(|image| image == upload)?;
        Some(index + 1)
    }

    fn show_marks(&self, cx: &mut Context<Self>) {
        let marks = image_marks(&self.text(cx), self.images().count());
        let places: Vec<_> = marks.into_iter().map(|(place, _)| place).collect();
        self.input
            .update(cx, |input, cx| input.show_as_one(&places, cx));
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
                cx.emit(MessageInputEvent::Changed);
            }
            Err(error) => {
                self.problem = Some(format!("Could not attach {name}: {error:#}").into());
            }
        }
    }

    pub(crate) fn remove(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if index < self.staged.len() {
            let images = self.images().count();
            let number = self.image_number(&self.staged[index].upload);
            release(self.staged.remove(index), cx);
            if let Some(removed) = number {
                let text = self.text(cx);
                let kept = renumbered(&text, images, |number| match number.cmp(&removed) {
                    Ordering::Less => Some(number),
                    Ordering::Equal => None,
                    Ordering::Greater => Some(number - 1),
                });
                if kept != text {
                    self.input
                        .update(cx, |input, cx| input.rewrite(&kept, window, cx));
                }
                self.show_marks(cx);
            }
            cx.emit(MessageInputEvent::Changed);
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
    pub fn marked(&self, cx: &App) -> Vec<String> {
        self.input.read(cx).shown_as_one(cx)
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
        self.put_back(message, window, cx);
        self.focus(window, cx);
    }

    pub fn put_back(&mut self, message: Message, window: &mut Window, cx: &mut Context<Self>) {
        self.problem = None;
        for upload in message.uploads.iter().cloned() {
            let name = upload.name();
            self.stage(Ok(upload), &name, cx);
        }
        if !message.text.is_empty() {
            let images: Vec<&Upload> = message
                .uploads
                .iter()
                .filter(|upload| matches!(upload, Upload::Image(_)))
                .collect();
            let text = renumbered(&message.text, images.len(), |number| {
                self.image_number(images[number - 1])
            });
            self.append_paragraph(&text, window, cx);
        }
        self.show_marks(cx);
        cx.notify();
    }

    pub fn clear_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |input, cx| input.clear(window, cx));
        self.menu_closed_at = None;
        self.show_menu(None, cx);
    }

    pub fn clear(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.clear_text(window, cx);
        for staged in std::mem::take(&mut self.staged) {
            release(staged, cx);
        }
        self.problem = None;
        self.note = None;
        cx.notify();
    }

    pub fn submit(&mut self, cx: &mut Context<Self>) {
        self.submit_as(Submit::Usual, cx);
    }

    pub fn submit_as(&mut self, how: Submit, cx: &mut Context<Self>) {
        self.input.update(cx, |input, cx| input.submit(how, cx));
    }

    pub fn has_draft(&self, cx: &App) -> bool {
        self.is_dictating() || !self.staged.is_empty() || !self.input.read(cx).is_blank(cx)
    }

    pub fn fits_one_line(&self, width: Pixels, window: &Window, cx: &App) -> bool {
        self.staged.is_empty()
            && self.problem.is_none()
            && self.dictation_line().is_none()
            && self.input.read(cx).fits_one_line(width, window, cx)
    }

    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |input, cx| input.focus(window, cx));
    }

    fn render_staged(
        &self,
        index: usize,
        staged: &Staged,
        typed: &str,
        cx: &Context<Self>,
    ) -> AnyElement {
        let (lead, detail) = match &staged.upload {
            Upload::Chat(_) => (
                chip_icon(Icon::Chat).into_any_element(),
                Some(CHAT.to_owned()),
            ),
            upload => {
                let folder = upload.path().and_then(Path::parent);
                let lead = match staged.preview.clone() {
                    Some(preview) => chip_image(preview).into_any_element(),
                    None => chip_icon(Icon::File).into_any_element(),
                };
                let marks = image_marks(typed, self.images().count());
                let number = self
                    .image_number(upload)
                    .filter(|number| marks.iter().any(|(_, marked)| marked == number));
                let detail = match number {
                    Some(number) => Some(format!("Image {number}")),
                    None => folder.map(paths::abbreviate_home),
                };
                (lead, detail)
            }
        };
        let name = staged.upload.name();
        let remove = format!("Remove {name}");
        attachment_chip(lead, name, detail)
            .child(
                icon_control(("remove-attachment", index), Role::Button, remove)
                    .group("remove-attachment")
                    .flex_none()
                    .p_1()
                    .rounded(px(theme::SMALL_RADIUS))
                    .hover(|style| style.bg(theme::button()))
                    .child(
                        icon(Icon::Close)
                            .size(px(theme::SMALL_ICON_SIZE))
                            .text_color(theme::muted())
                            .group_hover("remove-attachment", |style| {
                                style.text_color(theme::text())
                            }),
                    )
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.remove(index, window, cx)),
                    ),
            )
            .into_any_element()
    }
}

impl Render for MessageInput {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let menu = self.menu.as_ref().map(|menu| {
            let input = cx.entity().downgrade();
            let list = menu.render(move |index, window, cx| {
                input
                    .update(cx, |this, cx| this.picked_in_menu(*index, window, cx))
                    .ok();
            });
            popup(
                Placement::AboveLeft,
                list,
                window,
                cx.listener(|this, _, _, cx| this.close_menu(cx)),
            )
        });
        let typed = self.text(cx);
        let staged: Vec<AnyElement> = self
            .staged
            .iter()
            .enumerate()
            .map(|(index, staged)| self.render_staged(index, staged, &typed, cx))
            .collect();
        div()
            .relative()
            .w_full()
            .flex()
            .flex_col()
            .gap_2()
            .children(menu)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" && this.dictating.is_some() {
                    this.cancel_dictation(cx);
                    cx.stop_propagation();
                }
            }))
            .when(!staged.is_empty(), |input| {
                input.child(div().flex().flex_wrap().gap_2().children(staged))
            })
            .child(self.input.clone())
            .children(self.dictation_line().map(|line| {
                div()
                    .px_2()
                    .text_size(px(theme::LABEL_SIZE))
                    .text_color(theme::muted())
                    .child(line)
            }))
            .children(self.problem.clone().map(|problem| {
                div()
                    .px_2()
                    .text_size(px(theme::LABEL_SIZE))
                    .text_color(theme::danger())
                    .child(problem)
            }))
    }
}

fn quoted(chat: &ChatRef) -> String {
    format!("\"{}\"", chat.title.replace('"', "'"))
}

fn live_text(heard: &str) -> String {
    let length = heard.chars().count();
    if length <= LONGEST_LIVE_TEXT {
        return heard.to_owned();
    }
    let tail: String = heard.chars().skip(length - LONGEST_LIVE_TEXT).collect();
    let words = tail.split_once(' ').map_or(tail.as_str(), |(_, rest)| rest);
    format!("\u{2026} {words}")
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
    fn long_live_text_keeps_its_newest_words() {
        assert_eq!(live_text("Fix the bug"), "Fix the bug");
        let long = "one two three ".repeat(40) + "end";
        let shown = live_text(&long);
        assert!(shown.starts_with("\u{2026} ") && shown.ends_with("three end"));
        assert!(shown.chars().count() <= LONGEST_LIVE_TEXT + 2);
        let first = shown.split(' ').nth(1).unwrap();
        assert!(["one", "two", "three"].contains(&first));
    }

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
