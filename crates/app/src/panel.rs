use std::path::PathBuf;

use gpui::{
    AnyElement, App, Context, Entity, EventEmitter, FocusHandle, MouseButton, SharedString,
    Subscription, Window, actions, div, prelude::*, px,
};
use polar_terminal::{Command, Options, Terminal};

use crate::browser_view::{BrowserView, BrowserViewEvent};
use crate::terminal_view::{self, TerminalView, TerminalViewEvent};
use crate::theme;
use crate::ui::{self, Icon, icon_button, problem_banner, quiet_icon_button, title_bar};

actions!(panel, [OpenTerminal, OpenBrowser, AddToChat]);

pub const PICKER_CONTEXT: &str = "SurfacePicker";
pub const TOGGLE_ROOM: f32 = 48.;
const TAB_MAX_WIDTH: f32 = 180.;

pub enum PanelEvent {
    AddToChat(String),
}

#[derive(Clone)]
enum Surface {
    Terminal(Entity<TerminalView>),
    Browser(Entity<BrowserView>),
}

impl Surface {
    fn icon(&self) -> Icon {
        match self {
            Surface::Terminal(_) => Icon::Terminal,
            Surface::Browser(_) => Icon::Globe,
        }
    }

    fn label(&self, cx: &App) -> SharedString {
        match self {
            Surface::Terminal(terminal) => terminal
                .read(cx)
                .title()
                .unwrap_or_else(|| "Terminal".into()),
            Surface::Browser(browser) => browser.read(cx).label(),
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
        }
    }

    fn agent_working(&self, cx: &App) -> bool {
        match self {
            Surface::Terminal(_) => false,
            Surface::Browser(browser) => browser.read(cx).agent_working(),
        }
    }

    fn is(&self, other: &Surface) -> bool {
        match (self, other) {
            (Surface::Terminal(a), Surface::Terminal(b)) => a == b,
            (Surface::Browser(a), Surface::Browser(b)) => a == b,
            _ => false,
        }
    }

    fn element(&self) -> AnyElement {
        match self {
            Surface::Terminal(terminal) => terminal.clone().into_any_element(),
            Surface::Browser(browser) => browser.clone().into_any_element(),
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

struct Tab {
    surface: Surface,
    _subscriptions: Vec<Subscription>,
}

pub struct Panel {
    working_dir: PathBuf,
    command: Option<Command>,
    tabs: Vec<Tab>,
    active: Option<usize>,
    focus_handle: FocusHandle,
    problem: Option<SharedString>,
}

impl EventEmitter<PanelEvent> for Panel {}

pub fn fence(text: &str) -> String {
    let longest_run = text
        .split(|character| character != '`')
        .map(str::len)
        .max()
        .unwrap_or(0);
    let fence = "`".repeat((longest_run + 1).max(3));
    format!("{fence}\n{}\n{fence}", text.trim_end())
}

impl Panel {
    pub fn new(working_dir: PathBuf, command: Option<Command>, cx: &mut Context<Self>) -> Self {
        Self {
            working_dir,
            command,
            tabs: Vec::new(),
            active: None,
            focus_handle: cx.focus_handle(),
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
            Surface::Browser(_) => None,
        }
    }

    #[cfg(test)]
    pub(crate) fn browser(&self) -> Option<Entity<BrowserView>> {
        match self.active_surface()? {
            Surface::Browser(browser) => Some(browser.clone()),
            Surface::Terminal(_) => None,
        }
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

    pub fn open_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let started = Terminal::spawn(Options {
            working_dir: self.working_dir.clone(),
            command: self.command.clone(),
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
            Surface::Terminal(_) => unreachable!("the index was found or made for a browser"),
        }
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
            None => return,
        };
        if let Some(text) = terminal.update(cx, |terminal, cx| terminal.take_selection(cx)) {
            cx.emit(PanelEvent::AddToChat(fence(&text)));
        }
    }

    fn render_tab(&self, index: usize, cx: &mut Context<Self>) -> AnyElement {
        let surface = &self.tabs[index].surface;
        let active = self.active == Some(index);
        div()
            .id(("tab", index))
            .flex()
            .min_w_0()
            .max_w(px(TAB_MAX_WIDTH))
            .h(px(ui::ICON_BUTTON_SIZE))
            .items_center()
            .gap_1p5()
            .pl_2()
            .pr_1()
            .rounded_md()
            .cursor_pointer()
            .text_sm()
            .when(active, |tab| {
                tab.bg(theme::selected()).text_color(theme::text())
            })
            .when(!active, |tab| {
                tab.text_color(theme::muted())
                    .hover(|style| style.bg(theme::hover()).text_color(theme::text()))
            })
            .on_mouse_down(MouseButton::Left, ui::keep_double_click)
            .on_click(cx.listener(move |this, _, window, cx| this.activate(index, window, cx)))
            .child(match surface.agent_working(cx) {
                true => ui::working(px(14.), theme::muted()).into_any_element(),
                false => ui::icon(surface.icon())
                    .size_3p5()
                    .text_color(theme::muted())
                    .into_any_element(),
            })
            .child(div().flex_1().min_w_0().truncate().child(surface.label(cx)))
            .child(
                div()
                    .id(("close-tab", index))
                    .flex_none()
                    .size_5()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_md()
                    .hover(|style| style.bg(theme::button_hover()))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.close(index, window, cx);
                    }))
                    .child(ui::icon(Icon::Close).size_3().text_color(theme::muted())),
            )
            .into_any_element()
    }

    fn render_header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let can_add_to_chat = match self.active_surface() {
            Some(Surface::Terminal(terminal)) => terminal.read(cx).has_selection(),
            Some(Surface::Browser(browser)) => browser.read(cx).has_page(),
            None => false,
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
            .children(tabs)
            .when(!self.tabs.is_empty(), |header| {
                header.child(
                    icon_button("new-tab", Icon::Plus)
                        .on_mouse_down(MouseButton::Left, ui::keep_double_click)
                        .on_click(cx.listener(|this, _, window, cx| this.show_picker(window, cx))),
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
        div()
            .id(id)
            .flex()
            .items_center()
            .gap_2()
            .px_3()
            .py_2()
            .rounded_md()
            .cursor_pointer()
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
        let working_dir = SharedString::from(self.working_dir.display().to_string());
        let detail = |text: SharedString, mono: bool| {
            div()
                .text_xs()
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
                detail: detail("Web pages and local servers".into(), false).into_any_element(),
                key: "B",
            },
            |this, window, cx| this.open_browser(window, cx),
            cx,
        );

        div()
            .id("surfaces")
            .key_context(PICKER_CONTEXT)
            .track_focus(&self.focus_handle)
            .on_action(
                cx.listener(|this, _: &OpenTerminal, window, cx| this.open_terminal(window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &OpenBrowser, window, cx| this.open_browser(window, cx)),
            )
            .flex_1()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .p_6()
            .child(
                div()
                    .w_full()
                    .max_w(px(360.))
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .px_3()
                            .text_sm()
                            .text_color(theme::muted())
                            .child("Open beside this chat"),
                    )
                    .child(terminal)
                    .child(browser),
            )
    }
}

impl Render for Panel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = match self.active_surface() {
            Some(surface) => div()
                .flex_1()
                .min_h_0()
                .on_action(cx.listener(|this, _: &AddToChat, _, cx| this.add_to_chat(cx)))
                .child(surface.element())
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
