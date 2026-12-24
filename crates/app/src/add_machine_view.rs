use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui::{
    AnyElement, Context, Div, Entity, EventEmitter, FocusHandle, FontWeight, Role, SharedString,
    Subscription, Task, Window, div, prelude::*, px,
};
use polar_core::{Installed, Machine, ThreadId, paths};
use polar_remote::{
    Ask, BUILD, Found, Greeting, HostKey, KnownHost, Link, LinkEvent, Look, Naming, PROTOCOL,
    SetUp, Ssh, Standing, Welcome,
};

use crate::theme;
use crate::ui::{self, Icon, LineInput, LineInputEvent, button, control, icon, modal};
use crate::workspace::Connect;

const TITLE: &str = "Add a machine";
const SSH_NAME: &str = "Name for ssh, such as me@pc";
const USUAL_FOLDERS: [&str; 8] = [
    "git",
    "code",
    "Code",
    "projects",
    "Projects",
    "repos",
    "src",
    "Developer",
];
const HOME: &str = "~";

pub enum AddMachineEvent {
    Added(Machine),
    Closed,
}

enum Stage {
    Choosing,
    Busy(SharedString),
    UnknownKey(HostKey),
    OtherVersion(Found),
    PickingFolder(Picking),
}

struct Picking {
    home: PathBuf,
    folder: PathBuf,
    inside: Option<Vec<String>>,
    agents: Option<Vec<String>>,
}

pub struct AddMachineView {
    set_up: Arc<dyn SetUp>,
    connect: Connect,
    known: Vec<Machine>,
    base: Option<PathBuf>,
    hosts: Vec<KnownHost>,
    name: Entity<LineInput>,
    ssh: Option<Ssh>,
    has_git: bool,
    stage: Stage,
    problem: Option<SharedString>,
    link: Option<Link>,
    work: Option<Task<()>>,
    listing: Option<Task<()>>,
    asking: Option<Task<()>>,
    focus: FocusHandle,
    _typed: Subscription,
}

impl EventEmitter<AddMachineEvent> for AddMachineView {}

impl Drop for AddMachineView {
    fn drop(&mut self) {
        self.hang_up();
    }
}

impl AddMachineView {
    pub fn new(
        set_up: Arc<dyn SetUp>,
        connect: Connect,
        known: Vec<Machine>,
        base: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let name = cx.new(|cx| LineInput::new(SSH_NAME, window, cx));
        let _typed = cx.subscribe(&name, |this, _, event: &LineInputEvent, cx| match event {
            LineInputEvent::Submitted(name) => this.choose(name, cx),
            LineInputEvent::Changed(_) if this.problem.take().is_some() => cx.notify(),
            _ => {}
        });
        let finding = cx.background_spawn({
            let set_up = set_up.clone();
            async move { set_up.known_hosts() }
        });
        let listing = cx.spawn(async move |this, cx| {
            let hosts = finding.await;
            this.update(cx, |this, cx| {
                this.hosts = hosts;
                let is_added =
                    |host: &KnownHost| this.known.iter().any(|known| known.ssh == host.alias);
                this.hosts.retain(|host| !is_added(host));
                cx.notify();
            })
            .ok();
        });
        Self {
            set_up,
            connect,
            known,
            base,
            hosts: Vec::new(),
            name,
            ssh: None,
            has_git: true,
            stage: Stage::Choosing,
            problem: None,
            link: None,
            work: None,
            listing: Some(listing),
            asking: None,
            focus: cx.focus_handle(),
            _typed,
        }
    }

    pub fn focus_handle(&self) -> FocusHandle {
        self.focus.clone()
    }

    pub fn focus_name(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.name.update(cx, |name, cx| name.focus(window, cx));
    }

    fn hang_up(&mut self) {
        if let Some(link) = self.link.take() {
            link.close();
        }
    }

    fn start_over(&mut self, problem: Option<SharedString>, cx: &mut Context<Self>) {
        self.hang_up();
        self.work = None;
        self.asking = None;
        self.stage = Stage::Choosing;
        self.problem = problem;
        cx.notify();
    }

    fn host(&self) -> String {
        let ssh = self.ssh.as_ref();
        ssh.map(|ssh| ssh.host().to_owned()).unwrap_or_default()
    }

    fn choose(&mut self, name: &str, cx: &mut Context<Self>) {
        if name.trim().is_empty() || !matches!(self.stage, Stage::Choosing) {
            return;
        }
        let ssh = match Ssh::new(name) {
            Ok(ssh) => ssh,
            Err(error) => return self.start_over(Some(format!("{error:#}").into()), cx),
        };
        if let Some(known) = self.known.iter().find(|known| known.ssh == ssh.host()) {
            let problem = format!("{} is already added as {}.", known.ssh, known.name);
            return self.start_over(Some(problem.into()), cx);
        }
        self.ssh = Some(ssh);
        self.look(cx);
    }

    fn carry_out<T: Send + 'static>(
        &mut self,
        doing: String,
        work: impl FnOnce(&dyn SetUp, &Ssh) -> anyhow::Result<T> + Send + 'static,
        then: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let Some(ssh) = self.ssh.clone() else {
            return;
        };
        self.problem = None;
        self.stage = Stage::Busy(doing.into());
        let set_up = self.set_up.clone();
        let working = cx.background_spawn(async move { work(&*set_up, &ssh) });
        self.work = Some(cx.spawn(async move |this, cx| {
            let done = working.await;
            this.update(cx, |this, cx| {
                match done {
                    Ok(done) => then(this, done, cx),
                    Err(error) => this.start_over(Some(format!("{error:#}").into()), cx),
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn look(&mut self, cx: &mut Context<Self>) {
        let doing = format!("Connecting to {}\u{2026}", self.host());
        let look = |set_up: &dyn SetUp, ssh: &Ssh| set_up.look(ssh);
        self.carry_out(doing, look, Self::looked, cx);
    }

    fn looked(&mut self, look: Look, cx: &mut Context<Self>) {
        match look {
            Look::UnknownKey(key) => self.stage = Stage::UnknownKey(key),
            Look::Found(found) => {
                self.has_git = found.has_git;
                match found.build {
                    None => self.install(found, cx),
                    Some(_) if found.is_current() => self.open_link(cx),
                    Some(_) => self.stage = Stage::OtherVersion(found),
                }
            }
        }
    }

    fn trust(&mut self, cx: &mut Context<Self>) {
        let Stage::UnknownKey(key) = &self.stage else {
            return;
        };
        let key = key.clone();
        let doing = format!("Connecting to {}\u{2026}", self.host());
        let trust = move |set_up: &dyn SetUp, ssh: &Ssh| {
            set_up.trust(ssh, &key)?;
            set_up.look(ssh)
        };
        self.carry_out(doing, trust, Self::looked, cx);
    }

    fn update(&mut self, cx: &mut Context<Self>) {
        if let Stage::OtherVersion(found) = &self.stage {
            self.install(found.clone(), cx);
        }
    }

    fn install(&mut self, found: Found, cx: &mut Context<Self>) {
        let doing = format!("Installing Polar Code on {}\u{2026}", self.host());
        let install = move |set_up: &dyn SetUp, ssh: &Ssh| set_up.install(ssh, &found);
        self.carry_out(doing, install, |this, (), cx| this.open_link(cx), cx);
    }

    fn open_link(&mut self, cx: &mut Context<Self>) {
        let host = self.host();
        self.stage = Stage::Busy(format!("Connecting to {host}\u{2026}").into());
        let greeting = Greeting {
            protocol: PROTOCOL,
            client: ThreadId::generate().to_string(),
            folder: HOME.into(),
            naming: Naming::default(),
        };
        let machine = Machine::named_in(&host, HOME, &[]);
        let (link, events) = match (self.connect)(&machine, greeting) {
            Ok(opened) => opened,
            Err(error) => return self.start_over(Some(format!("{error:#}").into()), cx),
        };
        self.link = Some(link);
        self.work = Some(cx.spawn(async move |this, cx| {
            while let Ok(event) = events.recv().await {
                let goes_on = this.update(cx, |this, cx| match event {
                    LinkEvent::Welcome(welcome) => {
                        this.welcomed(*welcome, cx);
                        true
                    }
                    LinkEvent::Standing(Standing::Offline { trouble, .. }) => {
                        let problem = match trouble.wants_install {
                            true => format!(
                                "An older Polar Code is still at work on {}. The new one starts \
                                 when no chat is working there. Try again then.",
                                this.host()
                            ),
                            false => trouble.problem,
                        };
                        this.start_over(Some(problem.into()), cx);
                        false
                    }
                    _ => true,
                });
                if !goes_on.unwrap_or(false) {
                    return;
                }
            }
        }));
        cx.notify();
    }

    fn welcomed(&mut self, welcome: Welcome, cx: &mut Context<Self>) {
        let Some(link) = self.link.clone() else {
            return;
        };
        let home = welcome.home;
        self.stage = Stage::PickingFolder(Picking {
            folder: home.clone(),
            home: home.clone(),
            inside: None,
            agents: None,
        });
        let asked: Vec<_> = welcome
            .harnesses
            .iter()
            .map(|info| {
                let reply = link.ask::<Installed>(Ask::Installed(info.id.clone()));
                (info.name.clone(), reply)
            })
            .collect();
        self.asking = Some(cx.spawn(async move |this, cx| {
            let mut agents = Vec::new();
            for (name, reply) in asked {
                if reply.get().await.is_ok() {
                    agents.push(name);
                }
            }
            this.update(cx, |this, cx| {
                if let Stage::PickingFolder(picking) = &mut this.stage {
                    picking.agents = Some(agents);
                    cx.notify();
                }
            })
            .ok();
        }));
        self.list(home, true, cx);
    }

    fn usual_folder(&self, inside: &[String]) -> Option<String> {
        let same_as_here = self.base.as_deref().map(paths::file_name);
        same_as_here
            .as_deref()
            .into_iter()
            .chain(USUAL_FOLDERS)
            .find(|name| inside.iter().any(|folder| folder == name))
            .map(str::to_owned)
    }

    fn list(&mut self, folder: PathBuf, goes_on: bool, cx: &mut Context<Self>) {
        let (Some(link), Stage::PickingFolder(picking)) = (&self.link, &mut self.stage) else {
            return;
        };
        picking.folder = folder.clone();
        picking.inside = None;
        let reply = link.ask::<Vec<String>>(Ask::Folders(folder.clone()));
        self.listing = Some(cx.spawn(async move |this, cx| {
            let found = reply.get().await;
            this.update(cx, |this, cx| {
                let inside = match found {
                    Ok(inside) => inside,
                    Err(error) => {
                        this.problem = Some(format!("{error:#}").into());
                        Vec::new()
                    }
                };
                if goes_on && let Some(usual) = this.usual_folder(&inside) {
                    return this.list(folder.join(usual), false, cx);
                }
                if let Stage::PickingFolder(picking) = &mut this.stage {
                    picking.inside = Some(inside);
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn finish(&mut self, cx: &mut Context<Self>) {
        let Stage::PickingFolder(picking) = &self.stage else {
            return;
        };
        let folder = paths::abbreviate(&picking.folder, Some(&picking.home));
        let mut machine = Machine::named_in(&self.host(), &folder, &self.known);
        machine.host_build = Some(BUILD.to_owned());
        self.hang_up();
        cx.emit(AddMachineEvent::Added(machine));
    }

    fn render_choosing(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let field = div()
            .flex_1()
            .min_w_0()
            .rounded(px(theme::CONTROL_RADIUS))
            .border_1()
            .border_color(ui::field_border(self.name.read(cx).is_focused(window, cx)))
            .bg(theme::surface())
            .child(self.name.clone());
        let hosts = self.hosts.iter().enumerate().map(|(index, host)| {
            let alias = host.alias.clone();
            folder_row(
                ("ssh-host", index),
                Icon::ChevronRight,
                host.alias.clone().into(),
            )
            .children(host.address.clone().map(|address| {
                div()
                    .min_w_0()
                    .truncate()
                    .text_color(theme::muted())
                    .child(address)
            }))
            .on_click(cx.listener(move |this, _, _, cx| this.choose(&alias, cx)))
        });
        let hosts: Vec<_> = hosts.collect();
        step()
            .child(explained(
                "Chats can run on another computer that you reach with ssh and your SSH key. \
                 Polar Code puts what it needs there by itself.",
            ))
            .child(div().flex().items_center().gap_2().child(field).child(
                button("connect-machine", "Connect").on_click(cx.listener(|this, _, _, cx| {
                    let name = this.name.read(cx).text(cx);
                    this.choose(&name, cx);
                })),
            ))
            .children(self.told_problem())
            .when(!hosts.is_empty(), |step| {
                step.child(small_heading("From your SSH settings"))
                    .child(rows("ssh-hosts", "Machines in your SSH settings", hosts))
            })
    }

    fn render_key(&self, key: &HostKey, cx: &mut Context<Self>) -> Div {
        let host = self.host();
        let file = format!(
            "ssh-keygen -lf /etc/ssh/ssh_host_{}_key.pub",
            key.kind.to_lowercase()
        );
        step()
            .child(heading(format!(
                "This Mac has not connected to {host} before"
            )))
            .child(explained(
                "Compare this fingerprint with the one on the machine itself, and go on only if \
                 they are the same.",
            ))
            .child(code(
                "host-key",
                format!("{} {}", key.kind, key.fingerprint),
            ))
            .child(explained("This prints it there:"))
            .child(code("host-key-command", file))
            .child(
                self.actions(
                    button("trust-machine", "Trust and connect")
                        .on_click(cx.listener(|this, _, _, cx| this.trust(cx))),
                    cx,
                ),
            )
    }

    fn render_other_version(&self, cx: &mut Context<Self>) -> Div {
        step()
            .child(heading(format!(
                "{} has another version of Polar Code",
                self.host()
            )))
            .child(explained(
                "This app needs its own version there. The chats there are kept, and a chat that \
                 is working finishes first.",
            ))
            .child(
                self.actions(
                    button("update-host", "Update it")
                        .on_click(cx.listener(|this, _, _, cx| this.update(cx))),
                    cx,
                ),
            )
    }

    fn render_folder(&self, picking: &Picking, cx: &mut Context<Self>) -> Div {
        let host = self.host();
        let up = picking.folder.parent().map(|parent| {
            let parent = parent.to_owned();
            folder_row("folder-up", Icon::ArrowUp, "Up one folder".into())
                .on_click(cx.listener(move |this, _, _, cx| this.list(parent.clone(), false, cx)))
        });
        let inside = picking.inside.iter().flatten().enumerate();
        let inside = inside.map(|(index, name)| {
            let folder = picking.folder.join(name);
            folder_row(("folder", index), Icon::Folder, name.clone().into())
                .on_click(cx.listener(move |this, _, _, cx| this.list(folder.clone(), false, cx)))
        });
        let folders: Vec<_> = up.into_iter().chain(inside).collect();
        let agents = match &picking.agents {
            None => "Looking for coding agents there\u{2026}".to_owned(),
            Some(agents) if agents.is_empty() => format!(
                "No coding agent was found on {host}. Install Claude Code, Codex or OpenCode there \
                 and sign in to it."
            ),
            Some(agents) => format!("Installed there: {}", agents.join(", ")),
        };
        let without_git =
            "git was not found there. It is needed to copy a repo to it from this Mac.";
        step()
            .child(heading(format!("Which folder on {host} holds your repos?")))
            .child(code("folder-there", shown(&picking.folder, &picking.home)))
            .child(rows("folders-there", "Folders there", folders))
            .children(self.told_problem())
            .child(explained(agents))
            .when(!self.has_git, |step| step.child(explained(without_git)))
            .child(
                self.actions(
                    button("use-folder", "Use this folder")
                        .on_click(cx.listener(|this, _, _, cx| this.finish(cx))),
                    cx,
                ),
            )
    }

    fn actions(&self, action: ui::Control, cx: &mut Context<Self>) -> Div {
        div().flex().gap_2().pt_2().child(action).child(
            button("machine-back", "Back")
                .on_click(cx.listener(|this, _, _, cx| this.start_over(None, cx))),
        )
    }

    fn told_problem(&self) -> Option<Div> {
        self.problem.clone().map(|problem| {
            div()
                .text_size(px(theme::LABEL_SIZE))
                .text_color(theme::danger())
                .child(problem)
        })
    }
}

fn shown(folder: &Path, home: &Path) -> String {
    paths::abbreviate(folder, Some(home))
}

fn step() -> Div {
    div().size_full().pt_2().flex().flex_col().gap_3()
}

fn heading(text: String) -> Div {
    div()
        .flex_none()
        .font_weight(FontWeight::MEDIUM)
        .child(text)
}

fn small_heading(text: &'static str) -> Div {
    div()
        .flex_none()
        .text_size(px(theme::SMALL_SIZE))
        .text_color(theme::muted())
        .child(text)
}

fn explained(text: impl Into<SharedString>) -> Div {
    div()
        .flex_none()
        .text_size(px(theme::LABEL_SIZE))
        .text_color(theme::muted())
        .child(text.into())
}

fn code(id: &'static str, text: String) -> Div {
    div()
        .flex_none()
        .px_2p5()
        .py_1p5()
        .rounded(px(theme::CONTROL_RADIUS))
        .bg(theme::surface())
        .font_family(theme::MONO_FONT)
        .text_size(px(theme::LABEL_SIZE))
        .child(ui::selectable_text(id, text, theme::selection()))
}

fn folder_row(id: impl Into<gpui::ElementId>, glyph: Icon, name: SharedString) -> ui::Control {
    control(id, Role::Button, name.clone())
        .flex_none()
        .flex()
        .items_center()
        .gap_2()
        .px_2p5()
        .py_1()
        .rounded(px(theme::CONTROL_RADIUS))
        .text_size(px(theme::LABEL_SIZE))
        .hover(|style| style.bg(theme::button()))
        .child(icon(glyph).text_color(theme::muted()))
        .child(div().truncate().child(name))
}

fn rows(id: &'static str, name: &'static str, rows: Vec<ui::Control>) -> AnyElement {
    div()
        .id(id)
        .role(Role::Group)
        .aria_label(name)
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .flex()
        .flex_col()
        .p_1()
        .rounded(px(theme::CARD_RADIUS))
        .border_1()
        .border_color(theme::border())
        .children(rows)
        .into_any_element()
}

impl Render for AddMachineView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let view = cx.entity().downgrade();
        let body = match &self.stage {
            Stage::Choosing => self.render_choosing(window, cx),
            Stage::Busy(doing) => step().child(explained(doing.clone())).child(
                div().flex().child(
                    button("machine-back", "Cancel")
                        .on_click(cx.listener(|this, _, _, cx| this.start_over(None, cx))),
                ),
            ),
            Stage::UnknownKey(key) => self.render_key(key, cx),
            Stage::OtherVersion(_) => self.render_other_version(cx),
            Stage::PickingFolder(picking) => self.render_folder(picking, cx),
        };
        modal(
            TITLE,
            &self.focus,
            false,
            move |_, cx| {
                view.update(cx, |_, cx| cx.emit(AddMachineEvent::Closed))
                    .ok();
            },
            body,
        )
    }
}

#[cfg(test)]
impl AddMachineView {
    pub(crate) fn connect_with(&mut self, name: &str, cx: &mut Context<Self>) {
        self.choose(name, cx);
    }

    pub(crate) fn accept_key(&mut self, cx: &mut Context<Self>) {
        self.trust(cx);
    }

    pub(crate) fn accept_update(&mut self, cx: &mut Context<Self>) {
        self.update(cx);
    }

    pub(crate) fn use_folder(&mut self, cx: &mut Context<Self>) {
        self.finish(cx);
    }

    pub(crate) fn offered_hosts(&self) -> Vec<&str> {
        self.hosts.iter().map(|host| host.alias.as_str()).collect()
    }

    pub(crate) fn problem(&self) -> Option<&str> {
        self.problem.as_deref()
    }

    pub(crate) fn asks_about_key(&self) -> bool {
        matches!(self.stage, Stage::UnknownKey(_))
    }

    pub(crate) fn offers_update(&self) -> bool {
        matches!(self.stage, Stage::OtherVersion(_))
    }

    pub(crate) fn folder(&self) -> Option<&Path> {
        match &self.stage {
            Stage::PickingFolder(Picking {
                folder,
                inside: Some(_),
                agents: Some(_),
                ..
            }) => Some(folder),
            _ => None,
        }
    }
}
