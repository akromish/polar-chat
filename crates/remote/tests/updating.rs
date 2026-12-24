use std::io::BufReader;
use std::os::unix::net::UnixStream;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Result, bail};
use polar_core::{
    Capabilities, Channel, Harness, HarnessId, HarnessRegistry, How, Installed, InstalledBy, Model,
    SessionHandle, SessionOptions, ThreadStore, Version,
};
use polar_remote::wire::{HostStatus, ToApp, ToHost, read_frame, write_frame};
use polar_remote::{
    Connector, Greeting, Host, HostOptions, Link, LinkEvent, Naming, PROTOCOL, Standing, Wire,
    remote_harnesses,
};

const PATIENCE: Duration = Duration::from_secs(10);
const OLD: Version = Version::new(2, 1, 352);
const NEW: Version = Version::new(2, 1, 357);

struct Dated {
    version: Mutex<Version>,
    asked: Sender<Version>,
    ends: Mutex<Receiver<bool>>,
}

impl Harness for Dated {
    fn id(&self) -> HarnessId {
        HarnessId::new("claude")
    }

    fn name(&self) -> &str {
        "Claude Code"
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities::default()
    }

    fn models(&self) -> Result<Vec<Model>> {
        Ok(vec![Model {
            id: self.version.lock().unwrap().to_string(),
            name: "A model".into(),
            description: String::new(),
            is_default: true,
            efforts: Vec::new(),
            default_effort: None,
            toggles: Vec::new(),
        }])
    }

    fn installed(&self) -> Result<Option<Installed>> {
        Ok(Some(Installed {
            version: *self.version.lock().unwrap(),
            by: InstalledBy::Itself,
            channel: Channel::Latest,
        }))
    }

    fn update(&self, wanted: Version) -> Result<Version> {
        self.asked.send(wanted).unwrap();
        if !self.ends.lock().unwrap().recv_timeout(PATIENCE).unwrap() {
            bail!("The disk is full.");
        }
        *self.version.lock().unwrap() = wanted;
        Ok(wanted)
    }

    fn start(&self, _: SessionOptions) -> Result<SessionHandle> {
        bail!("nobody chats here")
    }
}

struct Pc {
    host: Host,
    asked: Receiver<Version>,
    end: Sender<bool>,
    _dir: tempfile::TempDir,
}

impl Pc {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let (asked, was_asked) = mpsc::channel();
        let (end, ends) = mpsc::channel();
        let harness = Arc::new(Dated {
            version: Mutex::new(OLD),
            asked,
            ends: Mutex::new(ends),
        });
        let options = HostOptions {
            store: ThreadStore::open(dir.path()).unwrap(),
            discover: Box::new(move || {
                let mut harnesses = HarnessRegistry::default();
                harnesses.register(harness.clone());
                harnesses
            }),
            tools: None,
            home: dir.path().to_owned(),
            load: Arc::new(polar_core::Load::read),
        };
        Self {
            host: Host::start(options).unwrap().0,
            asked: was_asked,
            end,
            _dir: dir,
        }
    }

    fn is_idle(&self) -> bool {
        let (mut here, there) = UnixStream::pair().unwrap();
        self.host.serve(there).unwrap();
        write_frame(&mut here, &ToHost::Status).unwrap();
        match read_frame(&mut BufReader::new(here)).unwrap() {
            Some(ToApp::Status(HostStatus { is_idle, .. })) => is_idle,
            other => panic!("{other:?} is no status"),
        }
    }
}

#[derive(Clone)]
struct Cable {
    host: Host,
    plugged: Arc<Mutex<Option<UnixStream>>>,
}

impl Connector for Cable {
    fn connect(&self) -> Result<Wire> {
        let (here, there) = UnixStream::pair()?;
        self.host.serve(there)?;
        *self.plugged.lock().unwrap() = Some(here.try_clone()?);
        Ok(Wire {
            reader: Box::new(BufReader::new(here.try_clone()?)),
            writer: Box::new(here),
            starts_after: None,
            hang_up: Box::new(|| None),
        })
    }
}

struct Mac {
    link: Link,
    events: async_channel::Receiver<LinkEvent>,
    cable: Cable,
    harness: Arc<dyn Harness>,
}

impl Mac {
    fn connect(pc: &Pc) -> Self {
        let cable = Cable {
            host: pc.host.clone(),
            plugged: Arc::default(),
        };
        let greeting = Greeting {
            protocol: PROTOCOL,
            client: uuid::Uuid::new_v4().to_string(),
            folder: "~".into(),
            naming: Naming::default(),
        };
        let (link, events) = Link::open(cable.clone(), greeting);
        let infos = until(&events, |event| match event {
            LinkEvent::Welcome(welcome) => Some(welcome.harnesses),
            _ => None,
        });
        let harnesses = remote_harnesses(&infos, "pc", &link);
        let harness = harnesses.get(&HarnessId::new("claude")).unwrap();
        until_online(&events);
        Self {
            link,
            events,
            cable,
            harness,
        }
    }

    fn update(&self) -> std::thread::JoinHandle<Result<Version>> {
        let harness = self.harness.clone();
        std::thread::spawn(move || harness.update(NEW))
    }

    fn lose_the_connection(&self) {
        let stream = self.cable.plugged.lock().unwrap().take().unwrap();
        stream.shutdown(std::net::Shutdown::Both).unwrap();
        until(&self.events, |event| {
            matches!(event, LinkEvent::Standing(Standing::Offline { .. })).then_some(())
        });
    }
}

fn until<T>(
    events: &async_channel::Receiver<LinkEvent>,
    wanted: impl Fn(LinkEvent) -> Option<T>,
) -> T {
    let deadline = Instant::now() + PATIENCE;
    loop {
        match events.try_recv() {
            Ok(event) => {
                if let Some(found) = wanted(event) {
                    return found;
                }
            }
            Err(_) if Instant::now() > deadline => panic!("this never happened"),
            Err(_) => std::thread::sleep(Duration::from_millis(1)),
        }
    }
}

fn until_online(events: &async_channel::Receiver<LinkEvent>) {
    until(events, |event| {
        matches!(event, LinkEvent::Standing(Standing::Online)).then_some(())
    });
}

#[test]
fn a_harness_there_is_updated_once_though_the_connection_was_lost() {
    let pc = Pc::new();
    let mac = Mac::connect(&pc);
    let installed = mac.harness.installed().unwrap().unwrap();
    assert_eq!(installed.version, OLD);
    let way = mac.harness.way_to_update(&installed).unwrap();
    assert_eq!(way.how, How::ByTheApp);
    assert!(pc.is_idle());

    let updating = mac.update();
    assert_eq!(pc.asked.recv_timeout(PATIENCE).unwrap(), NEW);
    assert!(!pc.is_idle(), "the host must not be replaced now");
    let problem = Mac::connect(&pc).harness.update(NEW).unwrap_err();
    assert_eq!(
        problem.to_string(),
        "Claude Code is already being updated there."
    );

    mac.lose_the_connection();
    pc.end.send(true).unwrap();
    mac.link.retry_now();
    assert_eq!(updating.join().unwrap().unwrap(), NEW);
    assert!(pc.asked.try_recv().is_err(), "it was asked for once");
    assert!(pc.is_idle());
    let new_models = |event: LinkEvent| {
        let models = match event {
            LinkEvent::Welcome(welcome) => welcome.models.into_iter().next()?.1,
            LinkEvent::Frame(ToApp::Models { models, .. }) => models,
            _ => return None,
        };
        (models[0].id == NEW.to_string()).then_some(())
    };
    until(&mac.events, new_models);
}

#[test]
fn a_failed_update_there_says_why_and_can_be_tried_again() {
    let pc = Pc::new();
    let mac = Mac::connect(&pc);
    pc.end.send(false).unwrap();
    let problem = mac.update().join().unwrap().unwrap_err();
    assert_eq!(problem.to_string(), "The disk is full.");
    assert!(pc.is_idle());
    pc.end.send(true).unwrap();
    assert_eq!(mac.update().join().unwrap().unwrap(), NEW);
}
