use std::path::{Path, PathBuf};

use gpui::{
    AnyElement, App, Context, Entity, EventEmitter, FocusHandle, MouseButton, PathPromptOptions,
    Role, SharedString, Subscription, Window, actions, div, prelude::*, px,
};
use polar_core::{Activity, FileLink, ThreadId, files, paths};
use polar_terminal::{Command, Options, Terminal};

use crate::background_view::BackgroundView;
use crate::browser_view::{BrowserView, BrowserViewEvent};
use crate::family::{self, Family};
use crate::file_view::FileView;
use crate::terminal_view::{self, TerminalView, TerminalViewEvent};
use crate::theme;
use crate::thread::Thread;
use crate::thread_view::ThreadView;
use crate::ui::{
    self, Icon, OpenFile, control, icon_button, icon_control, pane, problem_banner,
    quiet_icon_button, title_bar,
};

actions!(
    panel,
    [
        OpenTerminal,
        OpenBrowser,
        ChooseFile,
        OpenBackground,
        OpenSubagents,
        AddToChat
    ]
);

pub const PICKER_CONTEXT: &str = "SurfacePicker";

const OPEN_BESIDE: &str = "Open beside this chat";
pub const TOGGLE_ROOM: f32 = 48.;
const WORKTREE_IS_AWAY: &str =
    "This chat's worktree was put away. Send a message to bring it back.";

const TAB_MAX_WIDTH: f32 = 180.;
const CHANGED_FILES_SHOWN: usize = 5;

pub enum PanelEvent {
    AddToChat(String),
    StopRequested(ThreadId),
}

#[derive(Clone)]
enum Surface {
    Terminal(Entity<TerminalView>),
    Browser(Entity<BrowserView>),
    File(Entity<FileView>),
    Background(Entity<BackgroundView>),
    Chat(Entity<ThreadView>),
    Subagents(FocusHandle),
}

impl Surface {
    fn icon(&self) -> Icon {
        match self {
            Surface::Terminal(_) => Icon::Terminal,
            Surface::Browser(_) => Icon::Globe,
            Surface::File(_) => Icon::File,
            Surface::Background(_) => Icon::Layers,
            Surface::Chat(_) => Icon::Chat,
            Surface::Subagents(_) => Icon::Subagents,
        }
    }

    fn label(&self, cx: &App) -> SharedString {
        match self {
            Surface::Terminal(terminal) => terminal
                .read(cx)
                .title()
                .unwrap_or_else(|| "Terminal".into()),
            Surface::Browser(browser) => browser.read(cx).label(),
            Surface::File(file) => file.read(cx).label(),
            Surface::Background(work) => work.read(cx).label(cx),
            Surface::Chat(chat) => chat.read(cx).title(cx),
            Surface::Subagents(_) => family::SUBAGENTS.into(),
        }
    }

    fn focus(&self, window: &mut Window, cx: &mut App) {
        match self {
            Surface::Terminal(terminal) => {
                let handle = terminal.read(cx).focus_handle();
                window.focus(&handle, cx);
            }
            Surface::Browser(browser) => {
                browser.update(cx, |browser, cx| browser.focus(window, cx));
            }
            Surface::File(file) => file.update(cx, |file, cx| file.focus(window, cx)),
            Surface::Background(work) => work.update(cx, |work, cx| work.focus(window, cx)),
            Surface::Chat(chat) => chat.update(cx, |chat, cx| chat.focus_input(window, cx)),
            Surface::Subagents(focus) => window.focus(focus, cx),
        }
    }

    fn has_keyboard(&self, window: &Window, cx: &App) -> bool {
        match self {
            Surface::Terminal(terminal) => terminal
                .read(cx)
                .focus_handle()
                .contains_focused(window, cx),
            Surface::Browser(browser) => browser.read(cx).has_keyboard(window, cx),
            Surface::File(file) => file.read(cx).has_keyboard(window, cx),
            Surface::Background(work) => work.read(cx).has_keyboard(window, cx),
            Surface::Chat(chat) => chat.read(cx).has_keyboard(window, cx),
            Surface::Subagents(focus) => focus.contains_focused(window, cx),
        }
    }

    fn agent_working(&self, cx: &App) -> bool {
        match self {
            Surface::Terminal(_)
            | Surface::File(_)
            | Surface::Background(_)
            | Surface::Subagents(_) => false,
            Surface::Browser(browser) => browser.read(cx).agent_working(),
            Surface::Chat(chat) => chat.read(cx).activity(cx) == Activity::Working,
        }
    }

    fn is(&self, other: &Surface) -> bool {
        match (self, other) {
            (Surface::Terminal(a), Surface::Terminal(b)) => a == b,
            (Surface::Browser(a), Surface::Browser(b)) => a == b,
            (Surface::File(a), Surface::File(b)) => a == b,
            (Surface::Background(a), Surface::Background(b)) => a == b,
            (Surface::Chat(a), Surface::Chat(b)) => a == b,
            (Surface::Subagents(_), Surface::Subagents(_)) => true,
            _ => false,
        }
    }

    fn belongs_to(&self, chat: &ThreadId, cx: &App) -> bool {
        match self {
            Surface::Background(work) => work.read(cx).chat(cx) == *chat,
            Surface::Chat(view) => view.read(cx).chat(cx) == *chat,
            _ => false,
        }
    }
}

struct Offer {
    id: &'static str,
    glyph: Icon,
    name: &'static str,
    detail: AnyElement,
    key: &'static str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Opened {
    InFront,
    Behind,
}

struct Tab {
    surface: Surface,
    _subscriptions: Vec<Subscription>,
}

pub struct Panel {
    thread: Entity<Thread>,
    working_dir: PathBuf,
    command: Option<Command>,
    tabs: Vec<Tab>,
    active: Option<usize>,
    focus_handle: FocusHandle,
    family: Family,
    problem: Option<SharedString>,
}

impl EventEmitter<PanelEvent> for Panel {}

impl Panel {
    pub fn new(thread: Entity<Thread>, command: Option<Command>, cx: &mut Context<Self>) -> Self {
        let working_dir = thread.read(cx).state().meta().working_dir.clone();
        Self {
            thread,
            working_dir,
            command,
            tabs: Vec::new(),
            active: None,
            focus_handle: cx.focus_handle(),
            family: Family::default(),
            problem: None,
        }
    }

    fn active_surface(&self) -> Option<&Surface> {
        Some(&self.tabs.get(self.active?)?.surface)
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        match self.active_surface() {
            Some(surface) => surface.focus(window, cx),
            None => window.focus(&self.focus_handle, cx),
        }
    }

    #[cfg(test)]
    pub(crate) fn terminal(&self) -> Option<Entity<TerminalView>> {
        match self.active_surface()? {
            Surface::Terminal(terminal) => Some(terminal.clone()),
            _ => None,
        }
    }

    #[cfg(test)]
    pub(crate) fn browser(&self) -> Option<Entity<BrowserView>> {
        match self.active_surface()? {
            Surface::Browser(browser) => Some(browser.clone()),
            _ => None,
        }
    }

    #[cfg(test)]
    pub(crate) fn file(&self) -> Option<Entity<FileView>> {
        match self.active_surface()? {
            Surface::File(file) => Some(file.clone()),
            _ => None,
        }
    }

    #[cfg(test)]
    pub(crate) fn background(&self) -> Option<Entity<BackgroundView>> {
        match self.active_surface()? {
            Surface::Background(work) => Some(work.clone()),
            _ => None,
        }
    }

    #[cfg(test)]
    pub(crate) fn tab_labels(&self, cx: &App) -> Vec<String> {
        let label = |tab: &Tab| tab.surface.label(cx).to_string();
        self.tabs.iter().map(label).collect()
    }

    #[cfg(test)]
    pub(crate) fn tab_count(&self) -> usize {
        self.tabs.len()
    }

    fn add(
        &mut self,
        surface: Surface,
        subscriptions: Vec<Subscription>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.push(surface, subscriptions);
        self.activate(self.tabs.len() - 1, window, cx);
    }

    fn push(&mut self, surface: Surface, subscriptions: Vec<Subscription>) {
        self.problem = None;
        self.tabs.push(Tab {
            surface,
            _subscriptions: subscriptions,
        });
    }

    pub fn work_in(&mut self, working_dir: PathBuf, cx: &mut Context<Self>) {
        if self.working_dir != working_dir {
            self.working_dir = working_dir;
            cx.notify();
        }
    }

    pub fn has_terminal(&self) -> bool {
        let is_terminal = |tab: &Tab| matches!(tab.surface, Surface::Terminal(_));
        self.tabs.iter().any(is_terminal)
    }

    pub fn open_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let place = self.thread.read(cx).place();
        let worktree = self.thread.read(cx).state().meta().worktree.as_ref();
        if place.is_none() && worktree.is_some_and(|worktree| !worktree.is_there()) {
            self.problem = Some(WORKTREE_IS_AWAY.into());
            cx.notify();
            return;
        }
        let (working_dir, command) = match place {
            Some(place) => {
                let folder = self.working_dir.to_string_lossy();
                (std::env::temp_dir(), Some(place.shell(&folder)))
            }
            None => (self.working_dir.clone(), self.command.clone()),
        };
        let started = Terminal::spawn(Options {
            working_dir,
            command,
            size: terminal_view::initial_size(),
            palette: terminal_view::palette(),
        });
        match started {
            Ok((terminal, events)) => {
                let view = cx.new(|cx| TerminalView::new(terminal, events, cx));
                let surface = Surface::Terminal(view.clone());
                let subscriptions = vec![
                    cx.subscribe_in(&view, window, {
                        let surface = surface.clone();
                        move |this, _, event, window, cx| {
                            let TerminalViewEvent::Exited = event;
                            this.close_surface(&surface, window, cx);
                        }
                    }),
                    cx.observe(&view, |_, _, cx| cx.notify()),
                ];
                self.add(surface, subscriptions, window, cx);
            }
            Err(error) => {
                self.problem = Some(format!("Could not start the shell: {error:#}").into());
                cx.notify();
            }
        }
    }

    pub fn open_browser(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (view, subscriptions) = self.new_browser(window, cx);
        self.add(Surface::Browser(view), subscriptions, window, cx);
    }

    pub fn browser_for_agent(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<BrowserView> {
        let found = self
            .active
            .into_iter()
            .chain(0..self.tabs.len())
            .find(|index| matches!(self.tabs[*index].surface, Surface::Browser(_)));
        let index = match found {
            Some(index) => index,
            None => {
                let (view, subscriptions) = self.new_browser(window, cx);
                self.push(Surface::Browser(view), subscriptions);
                self.tabs.len() - 1
            }
        };
        self.active = Some(index);
        cx.notify();
        match &self.tabs[index].surface {
            Surface::Browser(browser) => browser.clone(),
            _ => unreachable!("the index was found or made for a browser"),
        }
    }

    pub fn open_file(&mut self, link: FileLink, window: &mut Window, cx: &mut Context<Self>) {
        let index = self.file_tab(link, window, cx);
        self.active = Some(index);
        cx.notify();
    }

    pub fn open_file_for_agent(
        &mut self,
        link: FileLink,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Opened {
        let in_use = self
            .active_surface()
            .is_some_and(|surface| surface.has_keyboard(window, cx));
        let index = self.file_tab(link, window, cx);
        cx.notify();
        if in_use && self.active != Some(index) {
            return Opened::Behind;
        }
        self.active = Some(index);
        Opened::InFront
    }

    fn file_tab(&mut self, link: FileLink, window: &mut Window, cx: &mut Context<Self>) -> usize {
        let found = self.tabs.iter().position(|tab| match &tab.surface {
            Surface::File(file) => file.read(cx).path() == link.path,
            _ => false,
        });
        if let Some(index) = found {
            if let Surface::File(file) = &self.tabs[index].surface {
                file.update(cx, |file, cx| file.show_line(link.line, cx));
            }
            return index;
        }
        let working_dir = self.working_dir.clone();
        let disk = self.thread.read(cx).disk();
        let view = cx.new(|cx| FileView::new(link, disk, working_dir, window, cx));
        let subscriptions = vec![cx.observe(&view, |_, _, cx| cx.notify())];
        self.push(Surface::File(view), subscriptions);
        self.tabs.len() - 1
    }

    pub fn open_background(&mut self, of: Option<Entity<Thread>>, cx: &mut Context<Self>) {
        let chat = of.as_ref().unwrap_or(&self.thread).clone();
        let chat = chat.read(cx).state().meta().id.clone();
        let found = self.tabs.iter().position(|tab| {
            matches!(tab.surface, Surface::Background(_)) && tab.surface.belongs_to(&chat, cx)
        });
        let index = found.unwrap_or_else(|| {
            let own = self.thread.clone();
            let view = cx.new(|cx| match of {
                Some(other) if other != own => BackgroundView::of_another_chat(other, cx),
                _ => BackgroundView::new(own, cx),
            });
            self.push(Surface::Background(view), Vec::new());
            self.tabs.len() - 1
        });
        self.active = Some(index);
        cx.notify();
    }

    pub fn open_chat(&mut self, chat: Entity<ThreadView>, cx: &mut Context<Self>) {
        self.show_surface(Surface::Chat(chat), cx);
    }

    pub fn open_subagents(&mut self, cx: &mut Context<Self>) {
        self.show_surface(Surface::Subagents(cx.focus_handle()), cx);
    }

    fn show_surface(&mut self, surface: Surface, cx: &mut Context<Self>) {
        let found = self.tabs.iter().position(|tab| tab.surface.is(&surface));
        let index = found.unwrap_or_else(|| {
            self.push(surface, Vec::new());
            self.tabs.len() - 1
        });
        self.active = Some(index);
        cx.notify();
    }

    pub fn chat_shown(&self) -> Option<&Entity<ThreadView>> {
        match self.active_surface()? {
            Surface::Chat(chat) => Some(chat),
            _ => None,
        }
    }

    pub fn shows_subagents(&self) -> bool {
        matches!(self.active_surface(), Some(Surface::Subagents(_)))
    }

    pub fn close_chat(&mut self, chat: &ThreadId, window: &mut Window, cx: &mut Context<Self>) {
        while let Some(index) = self
            .tabs
            .iter()
            .position(|tab| tab.surface.belongs_to(chat, cx))
        {
            self.close(index, window, cx);
        }
    }

    pub fn set_family(&mut self, family: Family) {
        self.family = family;
    }

    fn element(&self, surface: &Surface, cx: &Context<Self>) -> AnyElement {
        match surface {
            Surface::Terminal(terminal) => terminal.clone().into_any_element(),
            Surface::Browser(browser) => browser.clone().into_any_element(),
            Surface::File(file) => file.clone().into_any_element(),
            Surface::Background(work) => work.clone().into_any_element(),
            Surface::Chat(chat) => chat.clone().into_any_element(),
            Surface::Subagents(focus) => {
                let panel = cx.entity().downgrade();
                family::subagents_list(&self.family, focus, move |chat, _, cx| {
                    let stopped = PanelEvent::StopRequested(chat.clone());
                    panel.update(cx, |_, cx| cx.emit(stopped)).ok();
                })
                .into_any_element()
            }
        }
    }

    fn background_summary(&self, cx: &App) -> Option<SharedString> {
        let runtime = self.thread.read(cx).state();
        if !runtime.capabilities().background {
            return None;
        }
        let work = runtime.background();
        let (running, finished) = (work.running().count(), work.finished().count());
        let summary = match (running, finished) {
            (0, 0) => "Nothing is running".to_owned(),
            (0, finished) => format!("{finished} finished"),
            (running, 0) => format!("{running} running"),
            (running, finished) => format!("{running} running, {finished} finished"),
        };
        Some(summary.into())
    }

    fn is_here(&self, cx: &App) -> bool {
        self.thread.read(cx).place().is_none()
    }

    pub fn choose_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_here(cx) {
            return;
        }
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Open".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(chosen) = chosen.await else {
                return;
            };
            this.update_in(cx, |this, window, cx| match chosen {
                Ok(paths) => {
                    for path in paths.into_iter().flatten() {
                        this.open_file(FileLink { path, line: None }, window, cx);
                    }
                    this.focus(window, cx);
                }
                Err(error) => {
                    this.problem = Some(format!("Could not choose a file: {error:#}").into());
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    fn changed_files(&self, cx: &App) -> Vec<FileLink> {
        let is_here = self.is_here(cx);
        self.thread
            .read(cx)
            .state()
            .transcript()
            .changed_files()
            .into_iter()
            .map(|path| FileLink::new(Path::new(path), &self.working_dir))
            .filter(|link| !is_here || link.path.is_file())
            .take(CHANGED_FILES_SHOWN)
            .collect()
    }

    fn new_browser(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Entity<BrowserView>, Vec<Subscription>) {
        let view = cx.new(|cx| BrowserView::new(window, cx));
        let subscriptions = vec![
            cx.observe(&view, |_, _, cx| cx.notify()),
            cx.subscribe(&view, |_, _, event, cx| {
                let BrowserViewEvent::AddToChat(block) = event;
                cx.emit(PanelEvent::AddToChat(block.clone()));
            }),
        ];
        (view, subscriptions)
    }

    pub fn activate(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if index < self.tabs.len() {
            self.active = Some(index);
            self.focus(window, cx);
            cx.notify();
        }
    }

    pub fn show_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.active = None;
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    fn close_surface(&mut self, surface: &Surface, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(index) = self.tabs.iter().position(|tab| tab.surface.is(surface)) {
            self.close(index, window, cx);
        }
    }

    pub fn close(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if index >= self.tabs.len() {
            return;
        }
        let was_active = self.active == Some(index);
        self.tabs.remove(index);
        self.active = match self.active {
            Some(active) if active > index => Some(active - 1),
            Some(active) if active == index && !self.tabs.is_empty() => {
                Some(active.min(self.tabs.len() - 1))
            }
            Some(active) if active == index => None,
            other => other,
        };
        if was_active {
            self.focus(window, cx);
        }
        cx.notify();
    }

    pub fn add_to_chat(&mut self, cx: &mut Context<Self>) {
        let terminal = match self.active_surface().cloned() {
            Some(Surface::Terminal(terminal)) => terminal,
            Some(Surface::Browser(browser)) => {
                browser.update(cx, |browser, cx| browser.add_to_chat(cx));
                return;
            }
            Some(Surface::File(file)) => {
                if let Some(block) = file.read(cx).for_chat(cx) {
                    cx.emit(PanelEvent::AddToChat(block));
                }
                return;
            }
            Some(Surface::Background(_) | Surface::Chat(_) | Surface::Subagents(_)) | None => {
                return;
            }
        };
        if let Some(text) = terminal.update(cx, |terminal, cx| terminal.take_selection(cx)) {
            cx.emit(PanelEvent::AddToChat(files::fenced(&text)));
        }
    }

    fn render_tab(&self, index: usize, cx: &mut Context<Self>) -> AnyElement {
        let surface = &self.tabs[index].surface;
        let active = self.active == Some(index);
        let label = surface.label(cx);
        let close = format!("Close {label}");
        let show = control("show-tab", Role::Tab, label.clone())
            .aria_selected(active)
            .covering()
            .rounded(px(theme::CONTROL_RADIUS))
            .on_click(cx.listener(move |this, _, window, cx| this.activate(index, window, cx)));
        div()
            .id(("tab", index))
            .relative()
            .flex()
            .min_w_0()
            .max_w(px(TAB_MAX_WIDTH))
            .h(px(ui::ICON_BUTTON_SIZE))
            .items_center()
            .gap_1p5()
            .pl_2()
            .pr_1()
            .rounded(px(theme::CONTROL_RADIUS))
            .text_size(px(theme::LABEL_SIZE))
            .when(active, |tab| {
                tab.bg(theme::selected()).text_color(theme::text())
            })
            .when(!active, |tab| {
                tab.text_color(theme::muted())
                    .hover(|style| style.bg(theme::hover()).text_color(theme::text()))
            })
            .on_mouse_down(MouseButton::Left, ui::keep_double_click)
            .child(show)
            .child(match surface.agent_working(cx) {
                true => {
                    ui::working(px(theme::COMPACT_ICON_SIZE), theme::muted()).into_any_element()
                }
                false => ui::icon(surface.icon())
                    .size(px(theme::COMPACT_ICON_SIZE))
                    .text_color(theme::muted())
                    .into_any_element(),
            })
            .child(match surface {
                Surface::Chat(_) => ui::title_text(label).flex_1(),
                _ => div().flex_1().min_w_0().truncate().child(label),
            })
            .child(
                icon_control("close-tab", Role::Button, close)
                    .flex_none()
                    .size_5()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(theme::SMALL_RADIUS))
                    .hover(|style| style.bg(theme::button_hover()))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.close(index, window, cx);
                    }))
                    .child(
                        ui::icon(Icon::Close)
                            .size(px(theme::SMALL_ICON_SIZE))
                            .text_color(theme::muted()),
                    ),
            )
            .into_any_element()
    }

    fn render_header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let can_add_to_chat = match self.active_surface() {
            Some(Surface::Terminal(terminal)) => terminal.read(cx).has_selection(),
            Some(Surface::Browser(browser)) => browser.read(cx).has_page(),
            Some(Surface::File(file)) => file.read(cx).can_add_to_chat(),
            Some(Surface::Background(_) | Surface::Chat(_) | Surface::Subagents(_)) | None => false,
        };
        let mut tabs = Vec::with_capacity(self.tabs.len());
        for index in 0..self.tabs.len() {
            tabs.push(self.render_tab(index, cx));
        }
        title_bar()
            .pl_2()
            .pr(px(TOGGLE_ROOM))
            .gap_1()
            .border_b_1()
            .border_color(theme::border())
            .when(!self.tabs.is_empty(), |header| {
                header
                    .child(
                        div()
                            .id("tabs")
                            .role(Role::TabList)
                            .aria_label("Open in the panel")
                            .min_w_0()
                            .flex()
                            .gap_1()
                            .children(tabs),
                    )
                    .child(
                        icon_button("new-tab", Icon::Plus, "New tab")
                            .on_mouse_down(MouseButton::Left, ui::keep_double_click)
                            .on_click(
                                cx.listener(|this, _, window, cx| this.show_picker(window, cx)),
                            ),
                    )
            })
            .child(div().flex_1())
            .when(can_add_to_chat, |header| {
                header.child(
                    quiet_icon_button("add-to-chat", Icon::Plus, "Add to chat")
                        .on_mouse_down(MouseButton::Left, ui::keep_double_click)
                        .on_click(cx.listener(|this, _, _, cx| this.add_to_chat(cx))),
                )
            })
    }

    fn render_offer(
        &self,
        offer: Offer,
        open: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Offer {
            id,
            glyph,
            name,
            detail,
            key,
        } = offer;
        control(id, Role::Button, name)
            .aria_keyshortcuts(key)
            .flex()
            .items_center()
            .gap_2()
            .px_3()
            .py_2()
            .rounded(px(theme::CONTROL_RADIUS))
            .hover(|row| row.bg(theme::hover()))
            .on_click(cx.listener(move |this, _, window, cx| open(this, window, cx)))
            .child(ui::icon(glyph).text_color(theme::muted()))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(name)
                    .child(detail),
            )
            .child(ui::key_hint(key))
            .into_any_element()
    }

    fn render_surfaces(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let place = self.thread.read(cx).place().map(|place| place.name.clone());
        let working_dir = self.working_dir.display();
        let working_dir = SharedString::from(match &place {
            Some(machine) => format!("{machine}: {working_dir}"),
            None => working_dir.to_string(),
        });
        let web = match place {
            Some(_) => "Web pages, opened from this Mac",
            None => "Web pages and local servers",
        };
        let detail = |text: SharedString, mono: bool| {
            div()
                .text_size(px(theme::SMALL_SIZE))
                .text_color(theme::muted())
                .truncate()
                .when(mono, |detail| detail.font_family(theme::MONO_FONT))
                .child(text)
        };
        let terminal = self.render_offer(
            Offer {
                id: "open-terminal",
                glyph: Icon::Terminal,
                name: "Terminal",
                detail: detail(working_dir, true).into_any_element(),
                key: "T",
            },
            |this, window, cx| this.open_terminal(window, cx),
            cx,
        );
        let browser = self.render_offer(
            Offer {
                id: "open-browser",
                glyph: Icon::Globe,
                name: "Browser",
                detail: detail(web.into(), false).into_any_element(),
                key: "B",
            },
            |this, window, cx| this.open_browser(window, cx),
            cx,
        );
        let file = self.is_here(cx).then(|| {
            self.render_offer(
                Offer {
                    id: "open-file",
                    glyph: Icon::File,
                    name: "File",
                    detail: detail("Documents, code and images".into(), false).into_any_element(),
                    key: "F",
                },
                |this, window, cx| this.choose_file(window, cx),
                cx,
            )
        });
        let background = self.background_summary(cx).map(|summary| {
            self.render_offer(
                Offer {
                    id: "open-background",
                    glyph: Icon::Layers,
                    name: "Background work",
                    detail: detail(summary, false).into_any_element(),
                    key: "W",
                },
                |this, window, cx| {
                    this.open_background(None, cx);
                    this.focus(window, cx);
                },
                cx,
            )
        });
        let subagents = self.family.summary().map(|summary| {
            self.render_offer(
                Offer {
                    id: "open-subagents",
                    glyph: Icon::Subagents,
                    name: family::SUBAGENTS,
                    detail: detail(summary, false).into_any_element(),
                    key: "S",
                },
                |this, window, cx| {
                    this.open_subagents(cx);
                    this.focus(window, cx);
                },
                cx,
            )
        });
        let changed = self.render_changed_files(cx);

        pane("surfaces", Role::Region, OPEN_BESIDE, &self.focus_handle)
            .key_context(PICKER_CONTEXT)
            .on_action(
                cx.listener(|this, _: &OpenTerminal, window, cx| this.open_terminal(window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &OpenBrowser, window, cx| this.open_browser(window, cx)),
            )
            .on_action(cx.listener(|this, _: &ChooseFile, window, cx| this.choose_file(window, cx)))
            .on_action(cx.listener(|this, _: &OpenBackground, window, cx| {
                if this.background_summary(cx).is_some() {
                    this.open_background(None, cx);
                    this.focus(window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &OpenSubagents, window, cx| {
                if this.family.summary().is_some() {
                    this.open_subagents(cx);
                    this.focus(window, cx);
                }
            }))
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .items_center()
            .p_6()
            .child(
                div()
                    .flex_none()
                    .my_auto()
                    .w_full()
                    .max_w(px(360.))
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(picker_heading(OPEN_BESIDE))
                    .child(terminal)
                    .child(browser)
                    .children(file)
                    .children(background)
                    .children(subagents)
                    .children(changed),
            )
    }

    fn render_changed_files(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let links = self.changed_files(cx);
        if links.is_empty() {
            return None;
        }
        let rows = links.into_iter().enumerate().map(|(index, link)| {
            let folder = link.path.parent().unwrap_or(Path::new(""));
            let folder = match folder.strip_prefix(&self.working_dir) {
                Ok(inside) => inside.display().to_string(),
                Err(_) => paths::abbreviate_home(folder),
            };
            let file = paths::file_name(&link.path);
            let name = format!("{file}, {folder}");
            control(("changed-file", index), Role::Link, name)
                .flex()
                .items_center()
                .gap_2()
                .px_3()
                .py_1p5()
                .rounded(px(theme::CONTROL_RADIUS))
                .hover(|row| row.bg(theme::hover()))
                .child(ui::icon(Icon::File).text_color(theme::muted()))
                .child(
                    div()
                        .flex_none()
                        .max_w(px(TAB_MAX_WIDTH))
                        .truncate()
                        .child(SharedString::from(file)),
                )
                .child(
                    ui::title_text(folder)
                        .flex_1()
                        .font_family(theme::MONO_FONT)
                        .text_size(px(theme::SMALL_SIZE))
                        .text_color(theme::muted()),
                )
                .on_click(move |_, window, cx| {
                    window.dispatch_action(Box::new(OpenFile(link.clone())), cx);
                })
        });
        Some(
            div()
                .flex()
                .flex_col()
                .child(picker_heading("Changed in this chat").pt_4().pb_2())
                .children(rows)
                .into_any_element(),
        )
    }
}

fn picker_heading(text: &'static str) -> gpui::Div {
    div()
        .px_3()
        .text_size(px(theme::LABEL_SIZE))
        .text_color(theme::muted())
        .child(text)
}

impl Render for Panel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = match self.active_surface() {
            Some(surface) => div()
                .flex_1()
                .min_h_0()
                .on_action(cx.listener(|this, _: &AddToChat, _, cx| this.add_to_chat(cx)))
                .child(self.element(surface, cx))
                .into_any_element(),
            None => self.render_surfaces(cx).into_any_element(),
        };
        div()
            .flex()
            .flex_col()
            .size_full()
            .bg(theme::background())
            .text_size(px(theme::TEXT_SIZE))
            .child(self.render_header(cx))
            .child(body)
            .children(self.problem.clone().map(problem_banner))
    }
}
