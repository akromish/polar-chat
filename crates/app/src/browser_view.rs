use std::future::Future;
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow, bail};
use gpui::{
    AnyElement, App, AsyncApp, Context, Entity, EventEmitter, FocusHandle, Focusable, NativeView,
    SharedString, Subscription, Task, WeakEntity, Window, actions, div, prelude::*, px, rgb,
};
use polar_browser::{Action, BrowserEvent, Color, Page, WebView};
use polar_mcp::{BrowserTool, Content, ToolOutput};

use crate::theme;
use crate::ui::{Icon, LineInput, LineInputEvent, icon};

actions!(browser, [FocusAddress, Reload, GoBack, GoForward]);

pub const CONTEXT: &str = "Browser";
const TOOLBAR_HEIGHT: f32 = 40.;
const NAV_BUTTON_SIZE: f32 = 28.;
const SETTLE: Duration = Duration::from_millis(250);
const POLL: Duration = Duration::from_millis(100);
const LOAD_TIMEOUT: Duration = Duration::from_secs(20);

pub enum BrowserViewEvent {
    AddToChat(String),
}

fn color_of(color: Color) -> gpui::Hsla {
    rgb(u32::from_be_bytes([0, color.r, color.g, color.b])).into()
}

struct Engine {
    web: WebView,
    native: NativeView,
}

pub struct BrowserView {
    engine: Option<Engine>,
    unavailable: Option<SharedString>,
    reader_start: Option<String>,
    address: Entity<LineInput>,
    page: Page,
    failure: Option<SharedString>,
    agent_calls: usize,
    focus_handle: FocusHandle,
    _events: Option<Task<()>>,
    _address_events: Subscription,
}

impl EventEmitter<BrowserViewEvent> for BrowserView {}

impl BrowserView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let address = cx.new(|cx| LineInput::new("Search or enter an address", window, cx));
        let _address_events = cx.subscribe_in(
            &address,
            window,
            |this, _, event: &LineInputEvent, window, cx| {
                if let LineInputEvent::Submitted(text) = event {
                    this.open(text, window, cx);
                }
            },
        );
        let (sender, events) = async_channel::unbounded();
        let (engine, unavailable) = match WebView::new(sender) {
            Ok(web) => match unsafe { NativeView::new(web.ns_view(), window, cx) } {
                Ok(native) => {
                    native.reserve_action::<crate::TogglePanel>();
                    native.reserve_action::<crate::ToggleSidebar>();
                    native.reserve_action::<crate::NewChat>();
                    native.reserve_action::<crate::SearchChats>();
                    native.reserve_action::<crate::ToggleDictation>();
                    native.reserve_action::<crate::ToggleQuran>();
                    native.reserve_action::<FocusAddress>();
                    native.reserve_action::<crate::panel::AddToChat>();
                    native.set_background(theme::background(), cx);
                    (Some(Engine { web, native }), None)
                }
                Err(error) => (None, Some(error)),
            },
            Err(error) => (None, Some(error)),
        };
        let _events = engine.is_some().then(|| {
            cx.spawn_in(window, async move |this, cx| {
                while let Ok(event) = events.recv().await {
                    let handled =
                        this.update_in(cx, |this, window, cx| this.handle(event, window, cx));
                    if handled.is_err() {
                        break;
                    }
                }
            })
        });
        Self {
            engine,
            unavailable: unavailable
                .map(|error| format!("The browser could not start: {error:#}").into()),
            reader_start: None,
            address,
            page: Page::default(),
            failure: None,
            agent_calls: 0,
            focus_handle: cx.focus_handle(),
            _events,
            _address_events,
        }
    }

    pub fn reader(start: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut this = Self::new(window, cx);
        if this.engine.is_some()
            && let Err(error) = this.navigate(&start, window, cx)
        {
            this.failure = Some(format!("{error:#}").into());
        }
        this.reader_start = Some(start);
        this
    }

    pub fn address(&self) -> Option<&str> {
        self.page.url.as_deref()
    }

    fn handle(&mut self, event: BrowserEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            BrowserEvent::Started => self.failure = None,
            BrowserEvent::Failed(message) => self.failure = Some(message.into()),
            BrowserEvent::Background(color) => {
                if let Some(engine) = &self.engine {
                    engine.native.set_background(color_of(color), cx);
                }
            }
            BrowserEvent::Changed => {}
        }
        self.refresh(window, cx);
    }

    fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(engine) = &self.engine else {
            return;
        };
        let page = engine.web.page();
        if page.url != self.page.url && !self.address.read(cx).is_focused(window, cx) {
            let shown = page.url.clone().unwrap_or_default();
            self.address
                .update(cx, |address, cx| address.set_text(&shown, window, cx));
        }
        self.page = page;
        cx.notify();
    }

    pub fn label(&self) -> SharedString {
        match (&self.page.title, self.page.host()) {
            (Some(title), _) => title.clone().into(),
            (None, Some(host)) => host.to_owned().into(),
            (None, None) => "New tab".into(),
        }
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        match &self.engine {
            Some(engine) if self.page.url.is_some() => {
                window.focus(&engine.native.focus_handle(cx), cx)
            }
            _ if self.reader_start.is_some() => window.focus(&self.focus_handle, cx),
            _ => self.focus_address(window, cx),
        }
    }

    pub fn focus_address(&self, window: &mut Window, cx: &mut App) {
        if self.reader_start.is_some() {
            return;
        }
        self.address
            .update(cx, |address, cx| address.focus(window, cx));
    }

    pub fn open(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        match self.navigate(text, window, cx) {
            Ok(()) => {
                if let Some(engine) = &self.engine {
                    window.focus(&engine.native.focus_handle(cx), cx);
                }
            }
            Err(error) => self.failure = Some(format!("{error:#}").into()),
        }
        cx.notify();
    }

    fn navigate(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) -> Result<()> {
        let Some(target) = polar_browser::resolve(text) else {
            bail!("there is no address to open");
        };
        let Some(engine) = &self.engine else {
            return Err(self.unavailable_error());
        };
        engine.web.load(&target)?;
        self.failure = None;
        self.page.url = Some(target.clone());
        self.address
            .update(cx, |address, cx| address.set_text(&target, window, cx));
        cx.notify();
        Ok(())
    }

    pub fn agent_working(&self) -> bool {
        self.agent_calls > 0
    }

    pub fn run_tool(
        &mut self,
        tool: BrowserTool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Task<ToolOutput> {
        self.agent_calls += 1;
        cx.notify();
        let started = match &tool {
            BrowserTool::Navigate { address } => self.navigate(address, window, cx),
            BrowserTool::Back => {
                self.go(WebView::back, cx);
                Ok(())
            }
            _ if self.engine.is_none() => Err(self.unavailable_error()),
            _ => Ok(()),
        };
        cx.spawn(async move |this, cx| {
            let output = match started {
                Ok(()) => agent_work(&this, tool, cx).await,
                Err(error) => Err(error),
            };
            this.update(cx, |this, cx| {
                this.agent_calls -= 1;
                cx.notify();
            })
            .ok();
            output.unwrap_or_else(|error| ToolOutput::error(format!("{error:#}")))
        })
    }

    fn location(&self) -> String {
        match (&self.page.title, &self.page.url) {
            (Some(title), Some(url)) => format!("\"{title}\" at {url}"),
            (None, Some(url)) => url.clone(),
            _ => "a blank page".into(),
        }
    }

    fn screenshot(&self) -> impl Future<Output = Result<Vec<u8>>> + use<> {
        let (sender, receiver) = async_channel::bounded(1);
        match &self.engine {
            Some(engine) => engine.web.screenshot(move |result| {
                sender.try_send(result).ok();
            }),
            None => {
                sender.try_send(Err(self.unavailable_error())).ok();
            }
        }
        async move {
            receiver
                .recv()
                .await
                .unwrap_or_else(|_| Err(anyhow!("the page was closed")))
        }
    }

    fn console(&self) -> Vec<String> {
        self.engine
            .as_ref()
            .map(|engine| engine.web.console())
            .unwrap_or_default()
    }

    pub fn has_page(&self) -> bool {
        self.engine.is_some() && self.page.url.is_some()
    }

    pub fn run(&self, action: Action) -> impl Future<Output = Result<String>> + use<> {
        let (sender, receiver) = async_channel::bounded(1);
        match &self.engine {
            Some(engine) => engine.web.act(&action, move |result| {
                sender.try_send(result).ok();
            }),
            None => {
                sender.try_send(Err(self.unavailable_error())).ok();
            }
        }
        async move {
            receiver
                .recv()
                .await
                .unwrap_or_else(|_| Err(anyhow!("the page was closed")))
        }
    }

    fn unavailable_error(&self) -> anyhow::Error {
        anyhow!(
            "{}",
            self.unavailable
                .clone()
                .unwrap_or_else(|| "The browser is not available.".into())
        )
    }

    pub fn add_to_chat(&mut self, cx: &mut Context<Self>) {
        if !self.has_page() {
            return;
        }
        let selection = self.run(Action::Selection);
        cx.spawn(async move |this, cx| {
            let selection = selection.await.unwrap_or_default();
            this.update(cx, |this, cx| {
                if let Some(block) = this.page.for_chat(&selection) {
                    cx.emit(BrowserViewEvent::AddToChat(block));
                }
            })
            .ok();
        })
        .detach();
    }

    fn go(&mut self, step: impl FnOnce(&WebView), cx: &mut Context<Self>) {
        if let Some(engine) = &self.engine {
            step(&engine.web);
        }
        cx.notify();
    }

    fn reload(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.reader_start.clone() {
            Some(start) if self.page.url.is_none() => self.open(&start, window, cx),
            _ => self.go(WebView::reload, cx),
        }
    }

    fn nav_button(
        &self,
        id: &'static str,
        glyph: Icon,
        enabled: bool,
        on_click: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        div()
            .id(id)
            .flex_none()
            .size(px(NAV_BUTTON_SIZE))
            .flex()
            .items_center()
            .justify_center()
            .rounded_md()
            .when(enabled, |button| {
                button
                    .cursor_pointer()
                    .hover(|style| style.bg(theme::hover()))
                    .on_click(cx.listener(move |this, _, window, cx| on_click(this, window, cx)))
            })
            .child(icon(glyph).text_color(match enabled {
                true => theme::muted(),
                false => theme::border(),
            }))
            .into_any_element()
    }

    pub fn nav_buttons(&self, cx: &mut Context<Self>) -> [AnyElement; 3] {
        let ready = self.engine.is_some();
        [
            self.nav_button(
                "back",
                Icon::ArrowLeft,
                ready && self.page.can_go_back,
                |this, _, cx| this.go(WebView::back, cx),
                cx,
            ),
            self.nav_button(
                "forward",
                Icon::ArrowRight,
                ready && self.page.can_go_forward,
                |this, _, cx| this.go(WebView::forward, cx),
                cx,
            ),
            match self.page.loading {
                true => self.nav_button(
                    "stop",
                    Icon::Close,
                    ready,
                    |this, _, cx| this.go(WebView::stop, cx),
                    cx,
                ),
                false => self.nav_button(
                    "reload",
                    Icon::Reload,
                    ready && (self.page.url.is_some() || self.reader_start.is_some()),
                    |this, window, cx| this.reload(window, cx),
                    cx,
                ),
            },
        ]
    }

    fn render_toolbar(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let address_focused = self.address.read(cx).is_focused(window, cx);
        div()
            .flex_none()
            .h(px(TOOLBAR_HEIGHT))
            .flex()
            .items_center()
            .gap_1()
            .px_2()
            .border_b_1()
            .border_color(theme::border())
            .children(self.nav_buttons(cx))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h(px(NAV_BUTTON_SIZE))
                    .flex()
                    .items_center()
                    .px_2()
                    .ml_1()
                    .rounded_md()
                    .border_1()
                    .border_color(match address_focused {
                        true => theme::accent(),
                        false => theme::border(),
                    })
                    .bg(theme::surface())
                    .text_sm()
                    .child(self.address.clone()),
            )
    }

    fn render_body(&self) -> impl IntoElement {
        let notice = |text: SharedString, color| {
            div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .p_6()
                .child(
                    div()
                        .max_w(px(360.))
                        .text_center()
                        .text_sm()
                        .text_color(color)
                        .child(text),
                )
        };
        if let Some(problem) = &self.unavailable {
            return notice(problem.clone(), theme::danger()).into_any_element();
        }
        match (&self.engine, &self.page.url) {
            (Some(engine), Some(_)) => div()
                .flex_1()
                .min_h_0()
                .child(engine.native.clone())
                .into_any_element(),
            _ if self.reader_start.is_some() => div().flex_1().into_any_element(),
            _ => notice(
                "Type an address, a local server such as localhost:3000, or a search.".into(),
                theme::muted(),
            )
            .into_any_element(),
        }
    }
}

async fn settle(this: &WeakEntity<BrowserView>, cx: &mut AsyncApp) -> Result<()> {
    cx.background_executor().timer(SETTLE).await;
    let deadline = Instant::now() + LOAD_TIMEOUT;
    loop {
        let (loading, failure) =
            this.read_with(cx, |this, _| (this.page.loading, this.failure.clone()))?;
        if let Some(failure) = failure {
            bail!("The page could not be opened: {failure}");
        }
        if !loading {
            return Ok(());
        }
        if Instant::now() > deadline {
            bail!(
                "The page is still loading after {} seconds.",
                LOAD_TIMEOUT.as_secs()
            );
        }
        cx.background_executor().timer(POLL).await;
    }
}

async fn act(this: &WeakEntity<BrowserView>, action: Action, cx: &mut AsyncApp) -> Result<String> {
    this.read_with(cx, |this, _| this.run(action))?.await
}

async fn agent_work(
    this: &WeakEntity<BrowserView>,
    tool: BrowserTool,
    cx: &mut AsyncApp,
) -> Result<ToolOutput> {
    let text = match tool {
        BrowserTool::Navigate { .. } | BrowserTool::Back => {
            settle(this, cx).await?;
            act(this, Action::Snapshot, cx).await?
        }
        BrowserTool::Snapshot => act(this, Action::Snapshot, cx).await?,
        BrowserTool::Click { reference } => {
            let before = this.read_with(cx, |this, _| this.page.url.clone())?;
            let done = act(this, Action::Click { reference }, cx).await?;
            settle(this, cx).await?;
            moved(this, before, done, cx)?
        }
        BrowserTool::Type {
            reference,
            text,
            submit,
        } => {
            let before = this.read_with(cx, |this, _| this.page.url.clone())?;
            let done = act(
                this,
                Action::Type {
                    reference,
                    text,
                    submit,
                },
                cx,
            )
            .await?;
            settle(this, cx).await?;
            moved(this, before, done, cx)?
        }
        BrowserTool::PressKey { key } => {
            let before = this.read_with(cx, |this, _| this.page.url.clone())?;
            let done = act(this, Action::Press { key }, cx).await?;
            settle(this, cx).await?;
            moved(this, before, done, cx)?
        }
        BrowserTool::Scroll { pixels } => act(this, Action::Scroll { pixels }, cx).await?,
        BrowserTool::WaitFor { text, timeout_ms } => {
            act(this, Action::WaitFor { text, timeout_ms }, cx).await?
        }
        BrowserTool::Screenshot => {
            let png = this.read_with(cx, |this, _| this.screenshot())?.await?;
            return Ok(ToolOutput {
                content: vec![Content::png(&png)],
                is_error: false,
            });
        }
        BrowserTool::Console => {
            let lines = this.read_with(cx, |this, _| this.console())?;
            match lines.is_empty() {
                true => "The page has written nothing to its console.".to_owned(),
                false => lines.join("\n"),
            }
        }
    };
    Ok(ToolOutput::text(text))
}

fn moved(
    this: &WeakEntity<BrowserView>,
    before: Option<String>,
    done: String,
    cx: &mut AsyncApp,
) -> Result<String> {
    this.read_with(cx, |this, _| match this.page.url != before {
        true => format!("{done} The page is now {}.", this.location()),
        false => done,
    })
}

impl Render for BrowserView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .key_context(CONTEXT)
            .track_focus(&self.focus_handle)
            .on_action(
                cx.listener(|this, _: &FocusAddress, window, cx| this.focus_address(window, cx)),
            )
            .on_action(cx.listener(|this, _: &Reload, window, cx| this.reload(window, cx)))
            .on_action(cx.listener(|this, _: &GoBack, _, cx| this.go(WebView::back, cx)))
            .on_action(cx.listener(|this, _: &GoForward, _, cx| this.go(WebView::forward, cx)))
            .flex()
            .flex_col()
            .size_full()
            .bg(theme::background())
            .when(self.reader_start.is_none(), |view| {
                view.child(self.render_toolbar(window, cx))
            })
            .children(self.failure.clone().map(crate::ui::problem_banner))
            .child(self.render_body())
    }
}
