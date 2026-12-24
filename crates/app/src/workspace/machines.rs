use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use anyhow::{Result, bail};
use gpui::{App, AppContext as _, Context, Entity, SharedString, Subscription, Task, Window};
use polar_core::{
    Activity, Draft, Excerpt, Fate, FileLink, HarnessId, HarnessRegistry, Machine, Message,
    Settings, ThreadId, ThreadMeta, load,
};
use polar_engine::office::Change;
use polar_engine::{Action, Glance, ModelLists};
use polar_mcp::{AppTool, ToolOutput};
use polar_remote::wire::{ActReply, FoundMessages, FoundOutline, ToApp};
use polar_remote::{
    Ask, BUILD, Greeting, Link, LinkEvent, Look, Naming, PROTOCOL, Ssh, Standing, Welcome, deliver,
    remote_harnesses,
};
use serde_json::Value;

use super::{Dialog, Workspace};
use crate::add_machine_view::{AddMachineEvent, AddMachineView};
use crate::distant::Distant;
use crate::home_view::{Candidate, NO_ROOM_FOUND};
use crate::settings_view::MachineRow;
use crate::thread::NOT_CONNECTED;
use crate::ui::FollowLink;

pub type Connect =
    Rc<dyn Fn(&Machine, Greeting) -> Result<(Link, async_channel::Receiver<LinkEvent>)>>;

pub fn over_ssh() -> Connect {
    Rc::new(|machine, greeting| Ok(Link::open(Ssh::new(&machine.ssh)?, greeting)))
}

const UPDATING: &str = "Installing Polar Code there\u{2026}";
const STARTS_LATER: &str =
    "Polar Code there was updated. The new version starts when no chat is working there.";
const OTHER_VERSION: &str = "Connected, but Polar Code there is another version.";

enum HostUpdate {
    NotTried,
    Running { _work: Task<()> },
    Missing,
    Refused,
    Failed(String),
    Done,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Consent {
    Given,
    OnlyIfOurs,
}

pub(super) struct AddingMachine {
    pub(super) view: Entity<AddMachineView>,
    pub(super) from_settings: bool,
    _events: Subscription,
}

pub(super) struct Connection {
    pub(super) machine: Machine,
    pub(super) place: Distant,
    pub(super) harnesses: HarnessRegistry,
    pub(super) models: Rc<ModelLists>,
    pub(super) glances: HashMap<ThreadId, Glance>,
    standing: Standing,
    is_outdated: bool,
    build: Option<String>,
    host_update: HostUpdate,
    _events: Task<()>,
}

impl Connection {
    pub(super) fn is_online(&self) -> bool {
        self.standing == Standing::Online
    }

    fn waiting(&self) -> Option<SharedString> {
        let name = &self.machine.name;
        match &self.standing {
            Standing::Online => None,
            Standing::Connecting => Some(format!("Connecting to {name}\u{2026}").into()),
            Standing::Offline { trouble, .. } => {
                Some(format!("{name} is {NOT_CONNECTED}. {}", trouble.problem).into())
            }
        }
    }

    fn wants_update(&self) -> bool {
        match &self.standing {
            Standing::Offline { trouble, .. } => trouble.wants_install,
            Standing::Online => self.is_outdated,
            Standing::Connecting => false,
        }
    }

    fn row(&self) -> MachineRow {
        let wants_update = self.wants_update();
        let (status, is_problem) = match (&self.host_update, &self.standing) {
            (HostUpdate::Running { .. }, _) => (UPDATING.to_owned(), false),
            (HostUpdate::Failed(problem), _) if wants_update => (problem.clone(), true),
            (HostUpdate::Done, _) if wants_update => (STARTS_LATER.to_owned(), false),
            (_, Standing::Connecting) => ("Connecting\u{2026}".to_owned(), false),
            (_, Standing::Offline { trouble, .. }) => (trouble.problem.clone(), true),
            (_, Standing::Online) if self.is_outdated => (OTHER_VERSION.to_owned(), false),
            (_, Standing::Online) => ("Connected".to_owned(), false),
        };
        let offer = match self.host_update {
            HostUpdate::Running { .. } | HostUpdate::Done => None,
            HostUpdate::Missing => Some("Install"),
            _ => Some("Update"),
        };
        MachineRow {
            machine: self.machine.clone(),
            status: status.into(),
            is_problem,
            offer: offer.filter(|_| wants_update),
        }
    }
}

impl Workspace {
    fn naming(&self) -> Naming {
        Naming {
            harness: self.default_harness.clone(),
            model: self.title_choice.clone(),
        }
    }

    pub(super) fn machine(&self, name: &str) -> Option<&Connection> {
        let mut machines = self.machines.iter();
        machines.find(|known| known.machine.name == name)
    }

    fn machine_mut(&mut self, name: &str) -> Option<&mut Connection> {
        let mut machines = self.machines.iter_mut();
        machines.find(|known| known.machine.name == name)
    }

    pub(super) fn machine_of(&self, chat: &ThreadId) -> Option<&Connection> {
        self.machine(self.threads.get(chat)?.machine.as_deref()?)
    }

    pub(super) fn harnesses_of(&self, meta: &ThreadMeta) -> Option<&HarnessRegistry> {
        match &meta.machine {
            None => Some(&self.harnesses),
            Some(name) => self.machine(name).map(|known| &known.harnesses),
        }
    }

    pub(super) fn models_of(&self, meta: &ThreadMeta) -> Rc<ModelLists> {
        match &meta.machine {
            None => self.models.clone(),
            Some(name) => self
                .machine(name)
                .map(|known| known.models.clone())
                .unwrap_or_default(),
        }
    }

    pub(super) fn is_offline(&self, meta: &ThreadMeta) -> bool {
        let name = meta.machine.as_deref();
        name.is_some_and(|name| self.machine(name).is_none_or(|known| !known.is_online()))
    }

    pub(super) fn glance(&self, id: &ThreadId, cx: &App) -> Glance {
        match self.open.get(id).map(|open| open.thread.read(cx)) {
            Some(thread) if !thread.is_unread() => Glance::of(thread.state()),
            _ => self
                .machine_of(id)
                .and_then(|known| known.glances.get(id).cloned())
                .unwrap_or_default(),
        }
    }

    pub(super) fn connect_to(
        &mut self,
        machine: Machine,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let greeting = Greeting {
            protocol: PROTOCOL,
            client: ThreadId::generate().to_string(),
            folder: machine.folder.clone(),
            naming: self.naming(),
        };
        let ssh = Ssh::new(&machine.ssh)?;
        let (link, events) = (self.connect)(&machine, greeting)?;
        let name = machine.name.clone();
        let _events = cx.spawn_in(window, {
            let name = name.clone();
            async move |this, cx| {
                while let Ok(event) = events.recv().await {
                    let heard = this.update_in(cx, |this, window, cx| {
                        this.heard_from(&name, event, window, cx)
                    });
                    if heard.is_err() {
                        return;
                    }
                }
            }
        });
        let folder_name = polar_core::store::image_in(&self.machines_dir, &name);
        let connection = Connection {
            place: Distant {
                name: name.clone(),
                link,
                ssh,
                home: PathBuf::new(),
                images: folder_name.unwrap_or_else(|| self.machines_dir.join("other")),
            },
            harnesses: HarnessRegistry::default(),
            models: Rc::default(),
            glances: HashMap::new(),
            standing: Standing::Connecting,
            is_outdated: false,
            build: None,
            host_update: HostUpdate::NotTried,
            _events,
            machine,
        };
        let (base, waiting) = (connection.machine.folder.clone(), connection.waiting());
        let draft = self.new_draft(HarnessRegistry::default(), &[], None);
        let link = connection.place.link.clone();
        self.home.update(cx, |home, cx| {
            home.add_machine(&name, link, draft, base, waiting, cx)
        });
        self.machines.push(connection);
        self.show_machines(cx);
        Ok(())
    }

    fn new_draft(
        &self,
        harnesses: HarnessRegistry,
        chats: &[ThreadMeta],
        base: Option<&Path>,
    ) -> Draft {
        let mode = self.permission_choice.resolve(&self.threads);
        Draft::new(harnesses, chats, base, self.default_harness.clone(), mode)
    }

    fn show_machines(&self, cx: &mut Context<Self>) {
        let rows = self.machines.iter().map(Connection::row).collect();
        self.settings
            .update(cx, |settings, cx| settings.set_machines(rows, cx));
        cx.notify();
    }

    fn save_machines(&mut self) {
        let machines: Vec<&Machine> = self.machines.iter().map(|known| &known.machine).collect();
        let saved = Settings::write_one(&self.settings_file, "machines", machines);
        self.report_save(saved);
    }

    pub(super) fn open_add_machine(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let from_settings = self.dialog == Some(Dialog::Settings);
        let known = self
            .machines
            .iter()
            .map(|known| known.machine.clone())
            .collect();
        let (set_up, connect, base) =
            (self.set_up.clone(), self.connect.clone(), self.base.clone());
        let view = cx.new(|cx| AddMachineView::new(set_up, connect, known, base, window, cx));
        let _events = cx.subscribe_in(&view, window, |this, _, event, window, cx| match event {
            AddMachineEvent::Closed => this.close_dialog(window, cx),
            AddMachineEvent::Added(machine) => this.add_machine(machine.clone(), window, cx),
        });
        let focus = view.read(cx).focus_handle();
        self.open_dialog(Dialog::AddMachine, &focus, window, cx);
        view.update(cx, |view, cx| view.focus_name(window, cx));
        self.adding_machine = Some(AddingMachine {
            view,
            from_settings,
            _events,
        });
    }

    fn add_machine(&mut self, machine: Machine, window: &mut Window, cx: &mut Context<Self>) {
        let name = machine.name.clone();
        let from_settings = self
            .adding_machine
            .as_ref()
            .is_some_and(|adding| adding.from_settings);
        match self.connect_to(machine, window, cx) {
            Ok(()) => {
                self.save_machines();
                if !from_settings {
                    self.home
                        .update(cx, |home, cx| home.select_machine(Some(&name), cx));
                }
            }
            Err(error) => {
                self.problem = Some(format!("Could not add {name}: {error:#}").into());
            }
        }
        self.close_dialog(window, cx);
    }

    pub(super) fn update_host(&mut self, name: &str, consent: Consent, cx: &mut Context<Self>) {
        let set_up = self.set_up.clone();
        let Some(known) = self.machine_mut(name) else {
            return;
        };
        if matches!(known.host_update, HostUpdate::Running { .. }) {
            return;
        }
        let ssh = known.place.ssh.clone();
        let last_shared = known.machine.host_build.clone();
        let working = cx.background_spawn(async move {
            let found = match set_up.look(&ssh)? {
                Look::Found(found) => found,
                Look::UnknownKey(_) => bail!("This Mac does not know the key of {}.", ssh.host()),
            };
            let is_ours = found.build.is_some() && found.build == last_shared;
            if found.is_current() {
                return Ok(HostUpdate::Done);
            }
            if consent == Consent::OnlyIfOurs && !is_ours {
                return Ok(match found.build {
                    Some(_) => HostUpdate::Refused,
                    None => HostUpdate::Missing,
                });
            }
            set_up.install(&ssh, &found)?;
            Ok(HostUpdate::Done)
        });
        let name = name.to_owned();
        let _work = cx.spawn(async move |this, cx| {
            let ended = working.await;
            this.update(cx, |this, cx| {
                let Some(known) = this.machine_mut(&name) else {
                    return;
                };
                known.host_update =
                    ended.unwrap_or_else(|error| HostUpdate::Failed(format!("{error:#}")));
                if matches!(known.host_update, HostUpdate::Done) {
                    known.place.link.reconnect();
                }
                this.show_machines(cx);
            })
            .ok();
        });
        known.host_update = HostUpdate::Running { _work };
        self.show_machines(cx);
    }

    fn keep_host_current(&mut self, name: &str, cx: &mut Context<Self>) {
        let Some(known) = self.machine_mut(name) else {
            return;
        };
        if !known.wants_update() {
            let is_shared = known.is_online() && known.build.as_deref() == Some(BUILD);
            if is_shared && matches!(known.host_update, HostUpdate::Done) {
                known.host_update = HostUpdate::NotTried;
            }
            if is_shared && known.machine.host_build.as_deref() != Some(BUILD) {
                known.machine.host_build = Some(BUILD.to_owned());
                self.save_machines();
            }
            return;
        }
        if matches!(known.host_update, HostUpdate::NotTried) {
            self.update_host(name, Consent::OnlyIfOurs, cx);
        }
    }

    pub(super) fn remove_machine(
        &mut self,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(index) = self
            .machines
            .iter()
            .position(|known| known.machine.name == name)
        else {
            return;
        };
        let gone = self.machines.remove(index);
        gone.place.link.close();
        self.keep_only(name, &HashSet::new(), window, cx);
        self.threads.set_machine(name, Vec::new());
        self.home
            .update(cx, |home, cx| home.remove_machine(name, cx));
        self.updates
            .update(cx, |updates, cx| updates.forget_machine(name, cx));
        let images = gone.place.images;
        cx.background_spawn(async move { std::fs::remove_dir_all(images).ok() })
            .detach();
        self.save_machines();
        self.show_machines(cx);
    }

    pub(super) fn allow_browser(&mut self, name: &str, allowed: bool, cx: &mut Context<Self>) {
        if let Some(known) = self.machine_mut(name) {
            known.machine.browser = allowed;
        }
        self.save_machines();
        self.show_machines(cx);
    }

    pub(super) fn retry_machine(&self, name: &str) {
        if let Some(known) = self.machine(name) {
            known.place.link.retry_now();
        }
    }

    pub(super) fn tell_how_to_name(&self) {
        for known in &self.machines {
            let ask = Ask::NameWith(self.naming());
            drop(known.place.link.ask::<()>(ask));
        }
    }

    fn heard_from(
        &mut self,
        name: &str,
        event: LinkEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            LinkEvent::Standing(standing) => self.stands(name, standing, cx),
            LinkEvent::Welcome(welcome) => self.welcomed(name, *welcome, window, cx),
            LinkEvent::Frame(frame) => self.told_by(name, frame, window, cx),
        }
        cx.notify();
    }

    fn chats_open_on(&self, name: &str) -> Vec<ThreadId> {
        let is_there = |id: &&ThreadId| {
            let meta = self.threads.get(id);
            meta.is_some_and(|meta| meta.machine.as_deref() == Some(name))
        };
        self.open.keys().filter(is_there).cloned().collect()
    }

    fn stands(&mut self, name: &str, standing: Standing, cx: &mut Context<Self>) {
        let Some(known) = self.machine_mut(name) else {
            return;
        };
        known.standing = standing;
        let (is_online, waiting) = (known.is_online(), known.waiting());
        for id in self.chats_open_on(name) {
            if let Some(open) = self.open.get(&id) {
                open.thread
                    .update(cx, |thread, cx| thread.set_online(is_online, cx));
            }
        }
        self.home
            .update(cx, |home, cx| home.machine_waits(name, waiting, cx));
        self.updates
            .update(cx, |updates, cx| updates.set_online(name, is_online, cx));
        self.show_machines(cx);
        if is_online {
            self.mark_shown_chats_seen(cx);
        }
        self.keep_host_current(name, cx);
    }

    fn welcomed(
        &mut self,
        name: &str,
        welcome: Welcome,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let naming = self.naming();
        let taken: HashSet<ThreadId> = self
            .threads
            .iter()
            .filter(|meta| meta.machine.as_deref() != Some(name))
            .map(|meta| meta.id.clone())
            .collect();
        let Some(known) = self.machine_mut(name) else {
            return;
        };
        let Welcome {
            build,
            home,
            folder,
            harnesses,
            models,
            chats,
            ..
        } = welcome;
        let link = known.place.link.clone();
        drop(link.ask::<()>(Ask::NameWith(naming)));
        known.place.home = home.clone();
        known.is_outdated = build != BUILD;
        known.build = Some(build);
        known.harnesses = remote_harnesses(&harnesses, name, &link);
        known.models = Rc::new(models.into_iter().collect());
        known.glances.clear();
        let mut metas = Vec::new();
        for listed in chats {
            let is_plain = known.place.images_of(&listed.meta.id).is_some();
            if is_plain && !taken.contains(&listed.meta.id) {
                known.glances.insert(listed.meta.id.clone(), listed.glance);
                metas.push(ThreadMeta {
                    machine: Some(name.to_owned()),
                    ..*listed.meta
                });
            }
        }
        let (harnesses, models) = (known.harnesses.clone(), known.models.clone());
        let images = known.place.images.clone();
        let there: HashSet<ThreadId> = metas.iter().map(|meta| meta.id.clone()).collect();
        cx.background_spawn({
            let there = there.clone();
            async move { forget_images(&images, &there) }
        })
        .detach();

        self.updates.update(cx, |updates, cx| {
            updates.set_harnesses(name, &harnesses, cx)
        });
        let draft = self.new_draft(harnesses, &metas, Some(&folder));
        self.home.update(cx, |view, cx| {
            view.machine_ready(name, draft, folder, home, cx);
            for (harness, models) in models.iter() {
                view.set_models(Some(name), harness, models.clone(), cx);
            }
        });
        self.keep_only(name, &there, window, cx);
        for id in &there {
            self.outlines.remove(id);
        }
        self.threads.set_machine(name, metas);
        for id in self.chats_open_on(name) {
            link.watch(id);
        }
        self.show_models_of(name, cx);
        self.show_machines(cx);
        self.keep_host_current(name, cx);
    }

    fn show_models_of(&self, name: &str, cx: &mut Context<Self>) {
        let Some(models) = self.machine(name).map(|known| known.models.clone()) else {
            return;
        };
        for id in self.chats_open_on(name) {
            if let Some(open) = self.open.get(&id) {
                open.view
                    .update(cx, |view, cx| view.set_models(models.clone(), cx));
            }
        }
    }

    fn keep_only(
        &mut self,
        name: &str,
        there: &HashSet<ThreadId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        for id in self.chats_open_on(name) {
            if !there.contains(&id) {
                self.forget_chat(&id, window, cx);
            }
        }
    }

    pub(super) fn forget_chat(
        &mut self,
        id: &ThreadId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open.remove(id);
        self.threads.remove(id);
        self.row_focus.remove(id);
        self.close_tabs_of(id, window, cx);
        self.hovered_row.take_if(|hovered| hovered == id);
        if self.active.as_ref() == Some(id) {
            self.active = None;
            self.new_chat(window, cx);
        }
        cx.notify();
    }

    fn is_of_another(&self, chat: &ThreadId, name: &str) -> bool {
        let known = self.threads.get(chat);
        known.is_some_and(|meta| meta.machine.as_deref() != Some(name))
    }

    fn told_by(&mut self, name: &str, frame: ToApp, window: &mut Window, cx: &mut Context<Self>) {
        let about = match &frame {
            ToApp::Watched { chat, .. }
            | ToApp::NotWatched { chat, .. }
            | ToApp::Chat { chat, .. }
            | ToApp::Gone(chat) => Some(chat),
            ToApp::Listed(listed) => Some(&listed.meta.id),
            _ => None,
        };
        if about.is_some_and(|chat| self.is_of_another(chat, name)) {
            return;
        }
        match frame {
            ToApp::Watched { chat, watched } => {
                let harnesses = self.machine(name).map(|known| known.harnesses.clone());
                if let (Some(open), Some(harnesses)) = (self.open.get(&chat), harnesses) {
                    open.thread.update(cx, |thread, cx| {
                        thread.watched(*watched, harnesses, cx);
                    });
                }
            }
            ToApp::NotWatched { chat, problem } => {
                if let Some(open) = self.open.get(&chat) {
                    open.thread
                        .update(cx, |thread, cx| thread.not_watched(problem, cx));
                }
            }
            ToApp::Chat {
                chat,
                revision,
                news,
            } => {
                let heard = self.open.get(&chat).map(|open| {
                    open.thread
                        .update(cx, |thread, cx| thread.hear(revision, *news, cx))
                });
                if let (Some(Err(_)), Some(known)) = (heard, self.machine(name)) {
                    known.place.link.watch(chat);
                }
            }
            ToApp::Listed(listed) => {
                let Some(known) = self.machine_mut(name) else {
                    return;
                };
                let id = listed.meta.id.clone();
                if known.place.images_of(&id).is_none() {
                    return;
                }
                known.glances.insert(id.clone(), listed.glance);
                let meta = ThreadMeta {
                    machine: Some(name.to_owned()),
                    ..*listed.meta
                };
                self.outlines.remove(&id);
                match self.threads.get(&id) {
                    Some(_) => self.threads.update(meta),
                    None => self.threads.add(meta),
                }
            }
            ToApp::Gone(id) => {
                let is_there = self
                    .machine_of(&id)
                    .is_some_and(|known| known.machine.name == name);
                if is_there {
                    self.forget_chat(&id, window, cx);
                }
            }
            ToApp::Models { harness, models } => self.learn_models(name, harness, models, cx),
            ToApp::Problem(problem) => self.problem = Some(format!("{name}: {problem}").into()),
            ToApp::Panel {
                call,
                chat,
                tool,
                arguments,
            } => self.show_for_machine(name, call, chat, &tool, &arguments, window, cx),
            ToApp::Welcome(_)
            | ToApp::Refused(_)
            | ToApp::Status(_)
            | ToApp::Retiring(_)
            | ToApp::Reply { .. }
            | ToApp::Pong => {}
        }
    }

    fn learn_models(
        &mut self,
        name: &str,
        harness: HarnessId,
        models: Vec<polar_core::Model>,
        cx: &mut Context<Self>,
    ) {
        self.home.update(cx, |home, cx| {
            home.set_models(Some(name), &harness, models.clone(), cx)
        });
        if let Some(known) = self.machine_mut(name) {
            Rc::make_mut(&mut known.models).insert(harness, models);
        }
        self.show_models_of(name, cx);
    }

    #[expect(clippy::too_many_arguments, reason = "these are the parts of one call")]
    fn show_for_machine(
        &mut self,
        name: &str,
        call: u64,
        chat: ThreadId,
        tool: &str,
        arguments: &Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(known) = self.machine(name) else {
            return;
        };
        let link = known.place.link.clone();
        let refused = |why: String| link.answer_panel(call, ToolOutput::error(why));
        let is_there = self
            .machine_of(&chat)
            .is_some_and(|known| known.machine.name == name);
        if !is_there {
            return refused("This chat is not listed in Polar Code.".into());
        }
        let tool = match AppTool::parse(tool, arguments) {
            Ok(tool) => tool,
            Err(error) => return refused(error),
        };
        if matches!(tool, AppTool::Browser(_)) && !known.machine.browser {
            return refused(format!(
                "The browser belongs to the user's Mac and is off for chats on {name}. The user \
                 can allow it in Polar Code under Settings, Machines."
            ));
        }
        if let Err(error) = self.ensure_open(&chat, window, cx) {
            return refused(format!("{error:#}"));
        }
        match tool {
            AppTool::Browser(tool) => {
                let answer = self.run_browser_tool(&chat, tool, window, cx);
                cx.spawn(async move |_, _| {
                    let output = match answer {
                        Some(answer) => answer.await,
                        None => ToolOutput::error(super::NOT_OPEN),
                    };
                    link.answer_panel(call, output);
                })
                .detach();
            }
            AppTool::OpenFile { path, line } => {
                let link_to = FileLink {
                    path: path.into(),
                    line,
                };
                link.answer_panel(call, self.show_file_for_agent(&chat, link_to, window, cx));
            }
            AppTool::ReadTerminal => link.answer_panel(call, self.read_terminal(&chat, cx)),
            AppTool::Chat(_) | AppTool::UpdatePlan(_) => {
                refused("This tool is answered on the chat's own machine.".into())
            }
        }
    }

    fn ask_about(
        &mut self,
        id: &ThreadId,
        ask: Ask,
        what: &'static str,
        window: &Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, Value, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let Some(known) = self.machine_of(id) else {
            return;
        };
        let name = known.machine.name.clone();
        let reply = known.place.link.ask::<Value>(ask);
        cx.spawn_in(window, async move |this, cx| {
            let answer = reply.get().await;
            this.update_in(cx, |this, window, cx| {
                match answer {
                    Ok(answer) => then(this, answer, window, cx),
                    Err(error) => {
                        this.problem = Some(format!("{what} on {name}: {error:#}").into());
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn change_there(&mut self, id: &ThreadId, change: &Change, cx: &mut Context<Self>) {
        let action = match change {
            Change::Completed(completed) => Action::SetCompleted(*completed),
            Change::Snoozed(snoozed) => Action::SetSnoozed(*snoozed),
            Change::Seen => Action::MarkSeen,
            Change::Unread => Action::MarkUnread,
            Change::Renamed(title) => Action::Rename(title.clone()),
            Change::ForgetReportTo(_) | Change::ReportedTo(_) => return,
        };
        let Some(known) = self.machine_of(id) else {
            return;
        };
        let name = known.machine.name.clone();
        let reply = known.place.link.ask::<ActReply>(Ask::Act {
            chat: id.clone(),
            action,
        });
        cx.spawn(async move |this, cx| {
            let problem = match reply.get().await {
                Ok(reply) => reply.problem,
                Err(error) => Some(format!("{error:#}")),
            };
            this.update(cx, |this, cx| {
                if let Some(problem) = problem {
                    this.problem = Some(format!("Could not change it on {name}: {problem}").into());
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn stop_there(&mut self, id: &ThreadId, window: &Window, cx: &mut Context<Self>) {
        let ask = Ask::Stop(id.clone());
        self.ask_about(id, ask, "Could not stop it", window, cx, |_, _, _, _| {});
    }

    pub(super) fn delete_there(
        &mut self,
        id: &ThreadId,
        with_worktree: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let ask = Ask::Delete {
            chat: id.clone(),
            with_worktree,
        };
        let chat = id.clone();
        let what = "Could not delete it";
        self.ask_about(id, ask, what, window, cx, move |this, _, window, cx| {
            this.forget_chat(&chat, window, cx);
        });
    }

    pub(super) fn fate_there(&self, id: &ThreadId, cx: &Context<Self>) -> Option<Task<Fate>> {
        let link = &self.machine_of(id)?.place.link;
        let reply = link.ask::<Option<Fate>>(Ask::Fate(id.clone()));
        Some(cx.background_spawn(async move {
            match reply.get().await {
                Ok(Some(fate)) => fate,
                Ok(None) => Fate::Goes {
                    unmerged_commits: 0,
                },
                Err(error) => Fate::Stays {
                    because: format!("{error:#}"),
                },
            }
        }))
    }

    pub(super) fn outline_there(
        &self,
        id: &ThreadId,
        cx: &Context<Self>,
    ) -> Option<Task<FoundOutline>> {
        let link = &self.machine_of(id)?.place.link;
        let reply = link.ask::<FoundOutline>(Ask::Outline(id.clone()));
        Some(cx.background_spawn(async move { reply.get().await.ok().flatten() }))
    }

    pub(super) fn search_there(
        &self,
        text: &str,
        cx: &Context<Self>,
    ) -> Task<HashMap<ThreadId, Excerpt>> {
        let links: Vec<Link> = self
            .machines
            .iter()
            .map(|known| known.place.link.clone())
            .collect();
        let replies: Vec<_> = links
            .iter()
            .map(|link| link.ask::<FoundMessages>(Ask::Search(text.to_owned())))
            .collect();
        cx.background_spawn(async move {
            let mut found = HashMap::new();
            for reply in replies {
                found.extend(reply.get().await.unwrap_or_default());
            }
            found
        })
    }

    pub(super) fn start_there(
        &mut self,
        name: &str,
        meta: ThreadMeta,
        message: Message,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let Some(known) = self.machine(name).filter(|known| known.is_online()) else {
            let problem = format!("{name} is {NOT_CONNECTED} right now.").into();
            self.home.update(cx, |home, cx| home.failed(problem, cx));
            return;
        };
        let link = known.place.link.clone();
        let listed = meta.clone();
        let started = cx.background_spawn(async move {
            let message = deliver(&link, &meta.id, message, &HashSet::new()).await?;
            let ask = Ask::Start {
                meta: Box::new(meta),
                message,
            };
            link.ask::<()>(ask).get().await
        });
        self.home.update(cx, |home, cx| {
            home.starting(format!("Starting on {name}\u{2026}").into(), cx)
        });
        cx.spawn_in(window, async move |this, cx| {
            let started = started.await;
            this.update_in(cx, |this, window, cx| match started {
                Ok(()) => {
                    this.home.update(cx, |home, cx| home.started(window, cx));
                    let id = listed.id.clone();
                    if this.threads.get(&id).is_none() {
                        this.threads.add(listed);
                    }
                    this.remember_machine(&id);
                    if this.active.is_none() {
                        this.note_page_became(&id);
                        this.clear_search(window, cx);
                        this.select(id, window, cx);
                    }
                    cx.notify();
                }
                Err(error) => {
                    let problem = format!("{error:#}").into();
                    this.home.update(cx, |home, cx| home.failed(problem, cx));
                }
            })
            .ok();
        })
        .detach();
    }

    pub(crate) fn chats_working_on(&self, machine: Option<&str>, cx: &App) -> usize {
        let there = self
            .threads
            .iter()
            .filter(|meta| meta.machine.as_deref() == machine);
        there
            .filter(|meta| self.glance(&meta.id, cx).activity == Activity::Working)
            .count()
    }

    pub(super) fn start_where_there_is_room(
        &mut self,
        candidates: &[Candidate],
        message: Message,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let rooms: Vec<_> = candidates
            .iter()
            .map(|candidate| {
                let machine = candidate.meta.machine.as_deref();
                (candidate.load, self.chats_working_on(machine, cx))
            })
            .collect();
        match load::most_room(&rooms) {
            Some(roomiest) => {
                self.start_chat(candidates[roomiest].meta.clone(), message, window, cx);
            }
            None => self
                .home
                .update(cx, |home, cx| home.failed(NO_ROOM_FOUND.into(), cx)),
        }
    }

    pub(super) fn remember_any_machine(&mut self, any_machine: bool) {
        if self.any_machine != any_machine {
            let saved = Settings::write_one(&self.settings_file, "any_machine", any_machine);
            self.any_machine = any_machine;
            self.report_save(saved);
        }
    }

    pub(super) fn remember_machine(&mut self, started: &ThreadId) {
        let machine = self
            .threads
            .get(started)
            .and_then(|meta| meta.machine.clone());
        if self.last_machine != machine {
            let saved = Settings::write_one(&self.settings_file, "last_machine", &machine);
            self.last_machine = machine;
            self.report_save(saved);
        }
    }

    pub fn follow_link(&mut self, link: FollowLink, window: &Window, cx: &mut Context<Self>) {
        let FollowLink { url, folders } = link;
        let is_page = url.contains("://") && !url.starts_with("file://");
        if is_page || url.starts_with("mailto:") {
            return cx.open_url(&url);
        }
        let Some(id) = self.active.clone() else {
            return;
        };
        let ask = Ask::Locate {
            links: vec![url],
            folders,
        };
        let what = "Could not open the link";
        self.ask_about(&id, ask, what, window, cx, |this, found, window, cx| {
            let found: Vec<Option<FileLink>> = serde_json::from_value(found).unwrap_or_default();
            if let Some(link) = found.into_iter().flatten().next() {
                this.open_file(link, window, cx);
            }
        });
    }

    #[cfg(test)]
    pub(crate) fn machine_status(&self, name: &str) -> Option<String> {
        Some(self.machine(name)?.row().status.to_string())
    }
}

fn forget_images(images: &std::path::Path, there: &HashSet<ThreadId>) {
    for entry in std::fs::read_dir(images).into_iter().flatten().flatten() {
        let name = entry.file_name();
        if !there.iter().any(|id| name == id.as_str()) {
            std::fs::remove_dir_all(entry.path()).ok();
        }
    }
}
