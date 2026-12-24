use std::collections::BTreeMap;
use std::io::{self, BufRead, Read, Write};
use std::marker::PhantomData;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use anyhow::{Context as _, Result, anyhow};
use polar_core::ThreadId;
use polar_mcp::ToolOutput;
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::wire::{Ask, Greeting, ToApp, ToHost, Welcome, read_frame, write_frame};

const TICK: Duration = Duration::from_secs(5);
const PING_EVERY: Duration = Duration::from_secs(10);
const SILENCE_MEANS_LOST: Duration = Duration::from_secs(30);
const ANSWER_AFTER_SLEEP: Duration = Duration::from_secs(6);
const LONGEST_WELCOME: Duration = Duration::from_secs(40);
const COUNTS_AS_ARRIVED_AFTER: usize = 1024 * 1024;
const RETRY_AFTER: [Duration; 5] = [
    Duration::from_millis(500),
    Duration::from_secs(2),
    Duration::from_secs(5),
    Duration::from_secs(15),
    Duration::from_secs(30),
];
const NOT_CONNECTED: &str = "This machine is not connected right now.";
const UNKNOWN_OUTCOME: &str = "The machine was restarted before it answered, so this may not have been done. Look before you try again.";
const CONNECTING_AGAIN: &str = "Connecting again.";
pub const APP_IS_NEWER: &str = "The app is newer";
const NO_ANSWER: &str = "The connection to this machine was closed.";

pub struct Wire {
    pub reader: Box<dyn BufRead + Send>,
    pub writer: Box<dyn Write + Send>,
    pub starts_after: Option<&'static str>,
    pub hang_up: Box<dyn FnOnce() -> Option<Trouble> + Send>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Trouble {
    pub problem: String,
    pub wants_install: bool,
}

impl From<String> for Trouble {
    fn from(problem: String) -> Self {
        Self {
            problem,
            wants_install: false,
        }
    }
}

pub trait Connector: Send + 'static {
    fn connect(&self) -> Result<Wire>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Standing {
    Connecting,
    Online,
    Offline {
        trouble: Trouble,
        retry_in: Duration,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub enum LinkEvent {
    Standing(Standing),
    Welcome(Box<Welcome>),
    Frame(ToApp),
}

#[derive(Clone)]
pub struct Link {
    inbox: Sender<Event>,
    _closer: Arc<Closer>,
}

struct Closer(Sender<Event>);

impl Drop for Closer {
    fn drop(&mut self) {
        self.0.send(Event::Close).ok();
    }
}

type Answer = Result<Value, String>;

enum Event {
    Ask {
        ask: Ask,
        reply: async_channel::Sender<Answer>,
    },
    Send(ToHost),
    Retry,
    Reconnect,
    Close,
    Frame {
        connection: u64,
        frame: ToApp,
    },
    Ended {
        connection: u64,
        problem: Option<String>,
    },
}

pub struct Reply<T> {
    answer: async_channel::Receiver<Answer>,
    kind: PhantomData<fn() -> T>,
}

fn decoded<T: DeserializeOwned>(answer: Option<Answer>) -> Result<T> {
    let value = answer
        .unwrap_or_else(|| Err(NO_ANSWER.to_owned()))
        .map_err(|problem| anyhow!(problem))?;
    serde_json::from_value(value).context("the machine's answer was not understood")
}

impl<T: DeserializeOwned> Reply<T> {
    pub async fn get(self) -> Result<T> {
        decoded(self.answer.recv().await.ok())
    }

    pub fn wait(self) -> Result<T> {
        decoded(self.answer.recv_blocking().ok())
    }
}

impl Link {
    pub fn open(
        connector: impl Connector,
        greeting: Greeting,
    ) -> (Self, async_channel::Receiver<LinkEvent>) {
        let (sender, inbox) = mpsc::channel();
        let (events, told) = async_channel::unbounded();
        let driver = Driver {
            connector: Box::new(connector),
            greeting,
            inbox,
            sender: sender.clone(),
            events,
            pending: BTreeMap::new(),
            last_ask: 0,
            last_connection: 0,
        };
        thread::spawn(move || driver.run());
        let link = Self {
            inbox: sender.clone(),
            _closer: Arc::new(Closer(sender)),
        };
        (link, told)
    }

    pub fn ask<T: DeserializeOwned>(&self, ask: Ask) -> Reply<T> {
        let (reply, answer) = async_channel::bounded(1);
        self.inbox.send(Event::Ask { ask, reply }).ok();
        Reply {
            answer,
            kind: PhantomData,
        }
    }

    pub fn watch(&self, chat: ThreadId) {
        self.inbox.send(Event::Send(ToHost::Watch(chat))).ok();
    }

    pub fn unwatch(&self, chat: ThreadId) {
        self.inbox.send(Event::Send(ToHost::Unwatch(chat))).ok();
    }

    pub fn answer_panel(&self, call: u64, output: ToolOutput) {
        self.inbox
            .send(Event::Send(ToHost::PanelAnswer { call, output }))
            .ok();
    }

    pub fn retry_now(&self) {
        self.inbox.send(Event::Retry).ok();
    }

    pub fn reconnect(&self) {
        self.inbox.send(Event::Reconnect).ok();
    }

    pub fn close(&self) {
        self.inbox.send(Event::Close).ok();
    }
}

#[derive(Clone)]
struct Pulse(Arc<Mutex<Instant>>);

impl Pulse {
    fn new() -> Self {
        Self(Arc::new(Mutex::new(Instant::now())))
    }

    fn beat(&self) {
        self.set(Instant::now());
    }

    fn set(&self, at: Instant) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = at;
    }

    fn silence(&self) -> Duration {
        let last = *self.0.lock().unwrap_or_else(PoisonError::into_inner);
        last.elapsed()
    }
}

struct Heard<R> {
    reader: R,
    pulse: Pulse,
}

impl<R: BufRead> Read for Heard<R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let read = self.reader.read(buffer)?;
        self.pulse.beat();
        Ok(read)
    }
}

impl<R: BufRead> BufRead for Heard<R> {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        let filled = self.reader.fill_buf()?;
        self.pulse.beat();
        Ok(filled)
    }

    fn consume(&mut self, amount: usize) {
        self.reader.consume(amount);
    }
}

struct Sending<W> {
    writer: W,
    pulse: Pulse,
    in_this_frame: usize,
}

impl<W: Write> Write for Sending<W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let written = self.writer.write(bytes)?;
        self.in_this_frame += written;
        if self.in_this_frame > COUNTS_AS_ARRIVED_AFTER {
            self.pulse.beat();
        }
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.in_this_frame = 0;
        self.writer.flush()
    }
}

struct Pending {
    ask: Ask,
    reply: async_channel::Sender<Answer>,
    sent_to: String,
}

struct Driver {
    connector: Box<dyn Connector>,
    greeting: Greeting,
    inbox: Receiver<Event>,
    sender: Sender<Event>,
    events: async_channel::Sender<LinkEvent>,
    pending: BTreeMap<u64, Pending>,
    last_ask: u64,
    last_connection: u64,
}

enum End {
    Closed,
    Lost { trouble: Trouble, was_online: bool },
}

struct Talk {
    connection: u64,
    frames: Sender<ToHost>,
    run: Option<String>,
    pulse: Pulse,
    pinged: Instant,
    looked: SystemTime,
    since: Instant,
}

impl Driver {
    fn run(mut self) {
        let mut attempt = 0;
        loop {
            self.tell(LinkEvent::Standing(Standing::Connecting));
            let (trouble, was_online) = match self.talk() {
                End::Closed => return,
                End::Lost {
                    trouble,
                    was_online,
                } => (trouble, was_online),
            };
            attempt = if was_online { 0 } else { attempt + 1 };
            let retry_in = RETRY_AFTER[attempt.min(RETRY_AFTER.len() - 1)];
            self.tell(LinkEvent::Standing(Standing::Offline { trouble, retry_in }));
            if !self.wait(retry_in) {
                return;
            }
        }
    }

    fn tell(&self, event: LinkEvent) {
        self.events.send_blocking(event).ok();
    }

    fn wait(&mut self, time: Duration) -> bool {
        let until = Instant::now() + time;
        loop {
            let left = until.saturating_duration_since(Instant::now());
            match self.inbox.recv_timeout(left) {
                Ok(Event::Ask { reply, .. }) => {
                    reply.try_send(Err(NOT_CONNECTED.to_owned())).ok();
                }
                Ok(Event::Retry | Event::Reconnect) | Err(RecvTimeoutError::Timeout) => {
                    return true;
                }
                Ok(Event::Close) | Err(RecvTimeoutError::Disconnected) => return false,
                Ok(Event::Send(_) | Event::Frame { .. } | Event::Ended { .. }) => {}
            }
        }
    }

    fn talk(&mut self) -> End {
        self.last_connection += 1;
        let connection = self.last_connection;
        let wire = match self.connector.connect() {
            Ok(wire) => wire,
            Err(error) => {
                return End::Lost {
                    trouble: format!("{error:#}").into(),
                    was_online: false,
                };
            }
        };
        let pulse = Pulse::new();
        let reader = Heard {
            reader: wire.reader,
            pulse: pulse.clone(),
        };
        let writer = Sending {
            writer: wire.writer,
            pulse: pulse.clone(),
            in_this_frame: 0,
        };
        let frames = self.start_threads(connection, reader, writer, wire.starts_after);
        frames.send(ToHost::Hello(self.greeting.clone())).ok();
        let mut talk = Talk {
            connection,
            frames,
            run: None,
            pulse,
            pinged: Instant::now(),
            looked: SystemTime::now(),
            since: Instant::now(),
        };
        let ended = self.listen(&mut talk);
        let explained = (wire.hang_up)();
        match ended {
            None => End::Closed,
            Some(trouble) => End::Lost {
                trouble: explained.unwrap_or(trouble),
                was_online: talk.run.is_some(),
            },
        }
    }

    fn start_threads(
        &self,
        connection: u64,
        mut reader: impl BufRead + Send + 'static,
        mut writer: impl Write + Send + 'static,
        starts_after: Option<&'static str>,
    ) -> Sender<ToHost> {
        let (frames, waiting) = mpsc::channel::<ToHost>();
        thread::spawn(move || {
            for frame in waiting {
                if write_frame(&mut writer, &frame).is_err() {
                    return;
                }
            }
        });
        let sender = self.sender.clone();
        thread::spawn(move || {
            let is_ready = starts_after.is_none_or(|marker| skip_past(&mut reader, marker));
            let problem = loop {
                if !is_ready {
                    break None;
                }
                match read_frame(&mut reader) {
                    Ok(Some(frame)) => {
                        if sender.send(Event::Frame { connection, frame }).is_err() {
                            return;
                        }
                    }
                    Ok(None) => break None,
                    Err(error) => break Some(format!("{error:#}")),
                }
            };
            sender
                .send(Event::Ended {
                    connection,
                    problem,
                })
                .ok();
        });
        frames
    }

    fn listen(&mut self, talk: &mut Talk) -> Option<Trouble> {
        loop {
            let event = match self.inbox.recv_timeout(TICK) {
                Ok(event) => Some(event),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => return None,
            };
            match event {
                Some(Event::Close) => return None,
                Some(Event::Reconnect) => return Some(CONNECTING_AGAIN.to_owned().into()),
                Some(Event::Ask { ask, reply }) => self.asked(talk, ask, reply),
                Some(Event::Send(frame)) if talk.run.is_some() => {
                    talk.frames.send(frame).ok();
                }
                Some(Event::Frame { connection, frame }) if connection == talk.connection => {
                    if let Some(problem) = self.heard(talk, frame) {
                        return Some(problem);
                    }
                }
                Some(Event::Ended {
                    connection,
                    problem,
                }) if connection == talk.connection => {
                    let problem = problem.unwrap_or_else(|| "The connection was closed.".into());
                    return Some(problem.into());
                }
                Some(Event::Retry | Event::Send(_) | Event::Frame { .. } | Event::Ended { .. })
                | None => {}
            }
            if let Some(problem) = talk.look_at_the_clock() {
                return Some(problem.into());
            }
        }
    }

    fn asked(&mut self, talk: &Talk, ask: Ask, reply: async_channel::Sender<Answer>) {
        let Some(run) = &talk.run else {
            reply.try_send(Err(NOT_CONNECTED.to_owned())).ok();
            return;
        };
        self.last_ask += 1;
        let pending = Pending {
            ask,
            reply,
            sent_to: run.clone(),
        };
        self.pending.insert(self.last_ask, pending);
        self.send_ask(talk, self.last_ask);
    }

    fn send_ask(&self, talk: &Talk, id: u64) {
        let Some(pending) = self.pending.get(&id) else {
            return;
        };
        let settled = self.pending.keys().next().copied().unwrap_or(id);
        talk.frames
            .send(ToHost::Ask {
                id,
                settled,
                ask: pending.ask.clone(),
            })
            .ok();
    }

    fn heard(&mut self, talk: &mut Talk, frame: ToApp) -> Option<Trouble> {
        match frame {
            ToApp::Welcome(welcome) => {
                let run = welcome.run.clone();
                talk.run = Some(run.clone());
                self.tell(LinkEvent::Welcome(welcome));
                self.tell(LinkEvent::Standing(Standing::Online));
                self.pending.retain(|_, pending| {
                    let is_unknown = pending.sent_to != run && pending.ask.changes_something();
                    if is_unknown {
                        pending.reply.try_send(Err(UNKNOWN_OUTCOME.to_owned())).ok();
                    }
                    pending.sent_to = run.clone();
                    !is_unknown
                });
                for id in self.pending.keys().copied().collect::<Vec<_>>() {
                    self.send_ask(talk, id);
                }
            }
            ToApp::Refused(problem) => {
                return Some(Trouble {
                    wants_install: problem.starts_with(APP_IS_NEWER),
                    problem,
                });
            }
            ToApp::Reply { id, result } => {
                if let Some(pending) = self.pending.remove(&id) {
                    pending.reply.try_send(result).ok();
                }
            }
            ToApp::Pong | ToApp::Status(_) | ToApp::Retiring(_) => {}
            frame => self.tell(LinkEvent::Frame(frame)),
        }
        None
    }
}

impl Talk {
    fn look_at_the_clock(&mut self) -> Option<String> {
        if self.run.is_none() {
            return (self.since.elapsed() > LONGEST_WELCOME)
                .then(|| "The machine did not answer in time.".to_owned());
        }
        let passed = self.looked.elapsed().unwrap_or_default();
        self.looked = SystemTime::now();
        let slept = passed > SILENCE_MEANS_LOST;
        if slept {
            let heard = Instant::now().checked_sub(SILENCE_MEANS_LOST - ANSWER_AFTER_SLEEP);
            if let Some(heard) = heard {
                self.pulse.set(heard);
            }
        }
        if slept || self.pinged.elapsed() >= PING_EVERY {
            self.pinged = Instant::now();
            self.frames.send(ToHost::Ping).ok();
        }
        (self.pulse.silence() > SILENCE_MEANS_LOST)
            .then(|| "The machine stopped answering.".to_owned())
    }
}

fn skip_past(reader: &mut impl BufRead, marker: &str) -> bool {
    let mut line = Vec::new();
    loop {
        line.clear();
        match reader.read_until(b'\n', &mut line) {
            Ok(0) | Err(_) => return false,
            Ok(_) if line.trim_ascii() == marker.as_bytes() => return true,
            Ok(_) => {}
        }
    }
}
