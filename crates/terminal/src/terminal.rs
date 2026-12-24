use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, mpsc};
use std::thread;

use anyhow::{Context as _, Result};
use async_channel::{Receiver, Sender};
use portable_pty::{ChildKiller, CommandBuilder, MasterPty, PtySize, native_pty_system};

use crate::keys::Key;
use crate::screen::{Palette, Screen};
use crate::vt::{Gesture, Pointer, Vt};

const READ_BUFFER: usize = 64 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TerminalEvent {
    Changed,
    Title(String),
    Exited,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Size {
    pub columns: u16,
    pub lines: u16,
    pub cell_width: u16,
    pub cell_height: u16,
}

impl Size {
    fn pty(self) -> PtySize {
        PtySize {
            rows: self.lines.max(1),
            cols: self.columns.max(1),
            pixel_width: self.columns.saturating_mul(self.cell_width),
            pixel_height: self.lines.saturating_mul(self.cell_height),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Command {
    pub program: String,
    pub args: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct Options {
    pub working_dir: PathBuf,
    pub command: Option<Command>,
    pub size: Size,
    pub palette: Palette,
}

struct Shared {
    vt: Mutex<Vt>,
    dirty: AtomicBool,
    events: Sender<TerminalEvent>,
}

impl Shared {
    fn vt(&self) -> MutexGuard<'_, Vt> {
        self.vt
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn changed(&self) {
        if !self.dirty.swap(true, Ordering::AcqRel) {
            self.events.try_send(TerminalEvent::Changed).ok();
        }
    }

    fn take_output(&self, input: Option<&mpsc::Sender<Vec<u8>>>, vt: &mut Vt) {
        let replies = vt.take_replies();
        if let Some(input) = input
            && !replies.is_empty()
        {
            input.send(replies).ok();
        }
        if let Some(title) = vt.take_title() {
            self.events.try_send(TerminalEvent::Title(title)).ok();
        }
    }
}

struct Process {
    input: mpsc::Sender<Vec<u8>>,
    master: Box<dyn MasterPty + Send>,
    shell: Option<u32>,
    killer: Box<dyn ChildKiller + Send + Sync>,
}

pub struct Terminal {
    shared: Arc<Shared>,
    process: Option<Process>,
}

impl Terminal {
    pub fn detached(size: Size, palette: &Palette) -> Result<(Self, Receiver<TerminalEvent>)> {
        let (sender, events) = async_channel::unbounded();
        let mut vt = Vt::new(size.columns, size.lines, palette)?;
        vt.resize(
            size.columns,
            size.lines,
            u32::from(size.cell_width),
            u32::from(size.cell_height),
        );
        let shared = Arc::new(Shared {
            vt: Mutex::new(vt),
            dirty: AtomicBool::new(false),
            events: sender,
        });
        Ok((
            Self {
                shared,
                process: None,
            },
            events,
        ))
    }

    pub fn spawn(options: Options) -> Result<(Self, Receiver<TerminalEvent>)> {
        let (mut terminal, events) = Self::detached(options.size, &options.palette)?;
        let pty = native_pty_system()
            .openpty(options.size.pty())
            .context("opening a pseudo-terminal")?;

        let mut command = match &options.command {
            Some(command) => {
                let mut builder = CommandBuilder::new(&command.program);
                builder.args(&command.args);
                builder
            }
            None => CommandBuilder::new_default_prog(),
        };
        command.cwd(&options.working_dir);
        command.env("TERM", "xterm-256color");
        command.env("COLORTERM", "truecolor");
        command.env("TERM_PROGRAM", "polar-code");
        command.env_remove("TERM_PROGRAM_VERSION");
        if std::env::var_os("LANG").is_none() {
            command.env("LANG", "en_US.UTF-8");
        }
        let mut child = pty
            .slave
            .spawn_command(command)
            .context("starting the shell")?;
        drop(pty.slave);

        let shell = child.process_id();
        let killer = child.clone_killer();
        let mut reader = pty.master.try_clone_reader()?;
        let mut writer = pty.master.take_writer()?;
        let (input, inputs) = mpsc::channel::<Vec<u8>>();

        thread::Builder::new()
            .name("terminal-input".into())
            .spawn(move || {
                for bytes in inputs {
                    if writer
                        .write_all(&bytes)
                        .and_then(|()| writer.flush())
                        .is_err()
                    {
                        break;
                    }
                }
            })?;

        let shared = terminal.shared.clone();
        let replies = input.clone();
        thread::Builder::new()
            .name("terminal-output".into())
            .spawn(move || {
                let mut buffer = vec![0u8; READ_BUFFER];
                while let Ok(read) = reader.read(&mut buffer) {
                    if read == 0 {
                        break;
                    }
                    {
                        let mut vt = shared.vt();
                        vt.write(&buffer[..read]);
                        shared.take_output(Some(&replies), &mut vt);
                    }
                    shared.changed();
                }
            })?;

        let exited = terminal.shared.events.clone();
        thread::Builder::new()
            .name("terminal-child".into())
            .spawn(move || {
                child.wait().ok();
                exited.try_send(TerminalEvent::Exited).ok();
            })?;

        terminal.process = Some(Process {
            input,
            master: pty.master,
            shell,
            killer,
        });
        Ok((terminal, events))
    }

    fn send(&self, bytes: Vec<u8>) {
        if let Some(process) = &self.process
            && !bytes.is_empty()
        {
            process.input.send(bytes).ok();
        }
    }

    pub fn feed(&self, bytes: &[u8]) {
        {
            let mut vt = self.shared.vt();
            vt.write(bytes);
            self.shared
                .take_output(self.process.as_ref().map(|process| &process.input), &mut vt);
        }
        self.shared.changed();
    }

    pub fn key(&self, key: &Key) -> bool {
        if key.command {
            return false;
        }
        let bytes = {
            let mut vt = self.shared.vt();
            let bytes = vt.encode_key(key);
            if !bytes.is_empty() {
                vt.scroll_to_bottom();
                vt.clear_selection();
            }
            bytes
        };
        if bytes.is_empty() {
            return false;
        }
        self.send(bytes);
        true
    }

    pub fn paste(&self, text: &str) {
        let bytes = {
            let mut vt = self.shared.vt();
            vt.scroll_to_bottom();
            vt.encode_paste(text)
        };
        self.send(bytes);
    }

    pub fn run(&self, command: &str) {
        self.paste(command);
        self.send(b"\r".to_vec());
    }

    pub fn awaits_a_command(&self) -> bool {
        self.shared.vt().takes_whole_pastes() && !self.is_running_something()
    }

    pub fn is_running_something(&self) -> bool {
        let Some(process) = &self.process else {
            return false;
        };
        let in_front = process.master.process_group_leader();
        let in_front = in_front.and_then(|leader| u32::try_from(leader).ok());
        in_front.is_some() && in_front != process.shell
    }

    pub fn resize(&self, size: Size) {
        let changed = {
            let mut vt = self.shared.vt();
            let before = vt.size();
            vt.resize(
                size.columns,
                size.lines,
                u32::from(size.cell_width),
                u32::from(size.cell_height),
            );
            vt.size() != before
        };
        if changed && let Some(process) = &self.process {
            process.master.resize(size.pty()).ok();
        }
    }

    pub fn scroll(&self, lines: i32) {
        if lines == 0 {
            return;
        }
        let mut vt = self.shared.vt();
        if vt.alternate_screen() {
            let name = if lines > 0 { "up" } else { "down" };
            let arrow = vt.encode_key(&Key {
                name,
                ..Key::default()
            });
            drop(vt);
            for _ in 0..lines.unsigned_abs() {
                self.send(arrow.clone());
            }
        } else {
            vt.scroll(-(lines as isize));
        }
    }

    pub fn select(&self, gesture: Gesture, pointer: Pointer) {
        self.shared.vt().select(gesture, pointer);
    }

    pub fn clear_selection(&self) {
        self.shared.vt().clear_selection();
    }

    pub fn has_selection(&self) -> bool {
        self.shared.vt().has_selection()
    }

    pub fn selection_text(&self) -> Option<String> {
        self.shared.vt().selection_text()
    }

    pub fn text(&self) -> String {
        self.shared.vt().text()
    }

    pub fn set_palette(&self, palette: &Palette) {
        self.shared.vt().set_palette(palette);
    }

    pub fn screen(&self) -> Screen {
        self.shared.dirty.store(false, Ordering::Release);
        self.shared.vt().screen()
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        if let Some(process) = &mut self.process {
            process.killer.kill().ok();
        }
    }
}
