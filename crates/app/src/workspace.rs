mod beside;
mod bringing;
mod desk;
mod drafts;
mod families;
mod machines;
mod roster;
mod updates;
mod visits;
mod worktrees;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use anyhow::Context as _;
use gpui::{
    Animation, AnimationExt, AnyElement, App, ClickEvent, ClipboardItem, Context, DispatchPhase,
    Div, ElementId, Entity, FocusHandle, FontWeight, HighlightStyle, KeyDownEvent, MouseButton,
    MouseDownEvent, MouseExitEvent, MouseMoveEvent, MouseUpEvent, NavigationDirection, Pixels,
    Point, Rgba, Role, ScrollHandle, SharedString, Stateful, StyledText, Subscription, Task,
    Window, canvas, div, ease_in_out, prelude::*, px, relative,
};
use polar_core::delegation::Outline;
use polar_core::{
    Activity, ChatRef, CompletedWorktrees, Direction, Draft, Drafts, Excerpt, Fate, FileLink,
    FollowUp, HarnessId, HarnessRegistry, Machine, Matches, Message, MessageSearch, Model,
    ModelScores, PermissionChoice, Query, Section, Sections, Settings, Snooze, SnoozeChoice,
    ThemeChoice, ThreadId, ThreadMeta, ThreadRuntime, ThreadStore, TitleChoice, Unseen,
    UpdateChecks, Visit, Visits, Worktree, age_label, delegation, files, now_millis, paths,
    snooze_choices, worktree,
};
use polar_engine::office::{self, Change};
use polar_engine::{AppTools, ModelLists, Office};
use polar_mcp::{AppTool, BrowserTool, Call, ToolOutput};
use polar_quran::QuranSource;
use polar_remote::{ReadLoad, SetUp};
use polar_speech::Dictate;
use polar_terminal::Command;

use self::beside::see_news;
use self::bringing::{Copying, Packing};
use self::families::Families;
use self::machines::{AddingMachine, Connection, Consent};
pub use self::machines::{Connect, over_ssh};
use self::roster::Roster;
use crate::chat_menu::KnownChats;
use crate::dictation::Dictation;
use crate::glass::{self, Glass};
use crate::home_view::{HomeEvent, HomeView, ThisMac, Turn};
use crate::known_scores::{FindScores, KnownScores};
use crate::message_input::MessageInput;
use crate::panel::{Kind, Opened, Panel, PanelEvent};
use crate::quran_view::{LOOK_AGAIN, QuranEvent, QuranView};
use crate::settings_view::{SavedChoices, SettingsEvent, SettingsView};
use crate::theme;
use crate::thread::{Thread, ThreadEvent};
use crate::thread_view::{self, ThreadView, ThreadViewEvent};
use crate::ui::{
    self, Choice, Control, Icon, LineInput, LineInputEvent, Placement, RunCommand, button, control,
    danger_button, disclosure_in, icon, icon_button, icon_button_in, icon_control, menu, popup,
    problem_banner, quiet_icon_button_in, shortcut_on_hover, small_icon_button, title_bar,
};
use crate::updates_view::{FindOffer, UpdatesEvent, UpdatesView};
use crate::usage_view::{UsageClosed, UsageView};

const SIDEBAR_WIDTH: f32 = 260.;
const MACHINE_MAX_WIDTH: f32 = 96.;
const SIDEBAR_MIN_WIDTH: f32 = 240.;
const SIDEBAR_MAX_WIDTH: f32 = 480.;
const MAIN_MIN_WIDTH: f32 = 420.;
const PANEL_WIDTH: f32 = 480.;
const PANEL_MIN_WIDTH: f32 = 320.;
const PANEL_MAX_WIDTH: f32 = 960.;
const PANEL_BORDER: f32 = 1.;
pub const WINDOW_MIN_WIDTH: f32 = SIDEBAR_MIN_WIDTH + MAIN_MIN_WIDTH;
pub const WINDOW_MIN_HEIGHT: f32 = 480.;
const RESIZE_HANDLE_WIDTH: f32 = 6.;

const PEEK_EDGE: f32 = 8.;
const PEEK_INSET: f32 = 6.;
const PEEK_SHADOW: f32 = 16.;
const PEEK_SHOW: Duration = Duration::from_millis(250);
const PEEK_HIDE: Duration = Duration::from_millis(150);
const PEEK_LINGER: Duration = Duration::from_millis(150);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Peek {
    Closed,
    Open,
    Leaving,
}

fn spring_out(t: f32) -> f32 {
    const STIFFNESS: f32 = 8.4;
    let settle = |t: f32| 1. - (1. + STIFFNESS * t) * (-STIFFNESS * t).exp();
    settle(t.clamp(0., 1.)) / settle(1.)
}

fn sidebar_width_within(wanted: f32, window_width: f32) -> f32 {
    let room = (window_width - MAIN_MIN_WIDTH).min(SIDEBAR_MAX_WIDTH);
    wanted.clamp(SIDEBAR_MIN_WIDTH, room.max(SIDEBAR_MIN_WIDTH))
}

fn panel_width_within(wanted: f32, room_beside_sidebar: f32) -> f32 {
    let room = (room_beside_sidebar - MAIN_MIN_WIDTH).min(PANEL_MAX_WIDTH);
    wanted.clamp(PANEL_MIN_WIDTH, room.max(PANEL_MIN_WIDTH))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Edge {
    Sidebar,
    Panel,
}

const AGE_REFRESH: Duration = Duration::from_secs(20);

const SEARCH_PAUSE: Duration = Duration::from_millis(80);

const PROMPT_WIDTH: f32 = 380.;

const PUT_AWAY_MAX_SHARE: f32 = 0.5;

const PUT_AWAY_HEADING_HEIGHT: f32 = 40.;

const RUNNING_MAX_SHARE: f32 = 0.55;

const RUNNING_SHOWN_CLOSED: usize = 2;

const ASKS: &str = "Asks";

const SUBAGENTS_STAY: &str = "Its subagents stay as chats of their own.";

const ATTACHED_FILES_STAY: &str = "Attached files stay where they are.";

const CHAT_IS_GONE: &str = "That chat has been deleted.";

const NOT_OPEN: &str = "This chat is not open in Polar Code.";
const NOTHING_WAS_RUN: &str = "The user has not run a command from this chat's replies, or has closed the terminal it ran in.";

const NEW_CHAT: &str = "new-chat";
const SEARCH_CHATS: &str = "search-chats";
const SEARCH_FIELD_HEIGHT: f32 = 32.;

fn search_note(text: &'static str) -> Div {
    div()
        .flex_none()
        .px_3()
        .py_1()
        .text_size(px(theme::SMALL_SIZE))
        .text_color(theme::sidebar_muted())
        .child(text)
}

fn section_heading(label: &'static str) -> Div {
    div()
        .flex_none()
        .flex()
        .gap_1p5()
        .px_3()
        .py_1()
        .text_size(px(theme::LABEL_SIZE))
        .text_color(theme::sidebar_muted())
        .child(label)
}

fn section_disclosure(label: &'static str, count: usize, open: bool) -> Control {
    let name = format!("{label}, {count}");
    disclosure_in(theme::sidebar_muted(), label, name, open)
        .on_sidebar()
        .px_3()
        .text_size(px(theme::LABEL_SIZE))
        .child(label)
        .child(SharedString::from(count.to_string()))
}

fn pinned_section(id: &'static str, heading: AnyElement, rows: Vec<Stateful<Div>>) -> Div {
    div()
        .flex_none()
        .flex()
        .flex_col()
        .child(div().flex_none().mx_2().h_px().bg(theme::border()))
        .child(div().flex_none().px_2().pt_2().child(heading))
        .child(
            div()
                .id(id)
                .min_h_0()
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .gap_0p5()
                .px_2()
                .pt_0p5()
                .children(rows),
        )
}

fn row_button(id: &'static str, glyph: Icon, name: &'static str, shows_name: bool) -> Control {
    let button = match shows_name {
        true => control(id, Role::Button, name),
        false => icon_control(id, Role::Button, name),
    };
    button
        .on_sidebar()
        .group(id)
        .flex_none()
        .flex()
        .items_center()
        .gap_1()
        .px_1p5()
        .rounded(px(theme::SMALL_RADIUS))
        .text_size(px(theme::SMALL_SIZE))
        .text_color(theme::sidebar_muted())
        .hover(|style| style.bg(theme::button_hover()).text_color(theme::text()))
        .child(
            icon(glyph)
                .size(px(theme::SMALL_ICON_SIZE))
                .text_color(theme::sidebar_muted())
                .group_hover(id, |style| style.text_color(theme::text())),
        )
        .children(shows_name.then_some(name))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
}

fn excerpt_text(excerpt: &Excerpt) -> StyledText {
    let found = HighlightStyle {
        color: Some(theme::text().into()),
        ..HighlightStyle::default()
    };
    StyledText::new(excerpt.text.clone())
        .with_highlights(excerpt.marks.iter().cloned().map(|mark| (mark, found)))
}

pub struct WorkspaceOptions {
    pub store: ThreadStore,
    pub drafts: Drafts,
    pub harnesses: HarnessRegistry,
    pub default_harness: Option<HarnessId>,
    pub working_dir: Option<PathBuf>,
    pub chat_folders: PathBuf,
    pub permission_mode: PermissionChoice,
    pub theme: ThemeChoice,
    pub follow_up: FollowUp,
    pub title_model: TitleChoice,
    pub completed_worktrees: CompletedWorktrees,
    pub update_checks: UpdateChecks,
    pub model_scores: ModelScores,
    pub sidebar_width: Option<f32>,
    pub sidebar_hidden: bool,
    pub panel_width: Option<f32>,
    pub quran: Arc<dyn QuranSource>,
    pub quran_verse: Option<String>,
    pub quran_reading: Option<String>,
    pub terminal_command: Option<Command>,
    pub app_tools: Option<(AppTools, async_channel::Receiver<Call>)>,
    pub dictation: Option<Arc<dyn Dictate>>,
    pub dictation_words: Vec<String>,
    pub machines: Vec<Machine>,
    pub last_machine: Option<String>,
    pub any_machine: bool,
    pub read_load: ReadLoad,
    pub machines_dir: PathBuf,
    pub connect: Connect,
    pub set_up: Arc<dyn SetUp>,
    pub find_offer: FindOffer,
    pub find_scores: FindScores,
    pub settings_file: PathBuf,
    pub startup_problem: Option<SharedString>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Dialog {
    Settings,
    Usage,
    Updates,
    AddMachine,
    Quran,
    Image(ui::ShowImage),
}

pub struct Workspace {
    store: ThreadStore,
    harnesses: HarnessRegistry,
    threads: Roster,
    open: HashMap<ThreadId, OpenThread>,
    active: Option<ThreadId>,
    visits: Visits,
    home: Entity<HomeView>,
    dictation: Entity<Dictation>,
    known_chats: Entity<KnownChats>,
    known_scores: Entity<KnownScores>,
    settings: Entity<SettingsView>,
    usage: Entity<UsageView>,
    updates: Entity<UpdatesView>,
    dialog: Option<Dialog>,
    adding_machine: Option<AddingMachine>,
    settings_file: PathBuf,
    machines: Vec<Connection>,
    last_machine: Option<String>,
    any_machine: bool,
    machines_dir: PathBuf,
    connect: Connect,
    set_up: Arc<dyn SetUp>,
    base: Option<PathBuf>,
    theme: ThemeChoice,
    default_harness: Option<HarnessId>,
    permission_choice: PermissionChoice,
    follow_up: FollowUp,
    title_choice: TitleChoice,
    completed_worktrees: CompletedWorktrees,
    models: Rc<ModelLists>,
    sidebar_width: f32,
    sidebar_hidden: bool,
    glass: Option<Glass>,
    panel_width: f32,
    quran: Option<(Entity<QuranView>, Subscription)>,
    quran_open: bool,
    quran_source: Arc<dyn QuranSource>,
    quran_verse: Option<String>,
    quran_reading: Option<String>,
    terminal_command: Option<Command>,
    app_tools: Option<AppTools>,
    resizing: Option<Edge>,
    peek: Peek,
    peek_epoch: usize,
    peek_armed: bool,
    peek_timer: Option<Task<()>>,
    problem: Option<SharedString>,
    notice: Option<SharedString>,
    copying: Option<Copying>,
    returning: HashMap<ThreadId, Task<()>>,
    hovered_row: Option<ThreadId>,
    row_menu: Option<RowMenu>,
    asking: Option<Question>,
    prompt_focus: FocusHandle,
    image_focus: FocusHandle,
    quran_focus: FocusHandle,
    row_focus: HashMap<ThreadId, FocusHandle>,
    was_beside: Option<ThreadId>,
    outlines: HashMap<ThreadId, Option<Outline>>,
    subagents_clock: Option<Task<()>>,
    running_open: bool,
    snoozed_open: bool,
    completed_open: bool,
    search_input: Entity<LineInput>,
    search_focused: bool,
    search: Option<Search>,
    search_scroll: ScrollHandle,
    _subscriptions: [Subscription; 9],
}

struct Search {
    query: Query,
    messages: Arc<Mutex<MessageSearch>>,
    excerpts: HashMap<ThreadId, Excerpt>,
    cursor: usize,
    reading: Option<Task<()>>,
}

#[derive(Clone)]
struct RowMenu {
    id: ThreadId,
    position: Point<Pixels>,
    offers: Offers,
    under_title: bool,
}

#[derive(Clone)]
enum Offers {
    Actions(Vec<RowAction>),
    Snoozes(Vec<SnoozeChoice>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RowAction {
    Complete,
    Reopen,
    Snooze,
    Wake,
    MarkUnread,
    Rename,
    CopyLink,
    BringBack,
    Delete,
    Discard,
}

impl RowAction {
    fn is_risky(self) -> bool {
        matches!(self, Self::Delete | Self::Discard)
    }

    fn offered_in(section: Section, can_mark_unread: bool) -> Vec<Self> {
        let first: &[Self] = match section {
            Section::Ready | Section::Running => &[Self::Complete, Self::Snooze],
            Section::Snoozed => &[Self::Wake, Self::Complete],
            Section::Completed => &[Self::Reopen],
        };
        let mark = can_mark_unread.then_some(Self::MarkUnread);
        let rest = [Self::Rename, Self::CopyLink, Self::Delete];
        first.iter().copied().chain(mark).chain(rest).collect()
    }

    fn label(self) -> &'static str {
        match self {
            Self::Complete => "Complete",
            Self::Reopen => "Reopen",
            Self::Snooze => "Snooze\u{2026}",
            Self::Wake => "Wake",
            Self::MarkUnread => "Mark as unread",
            Self::Rename => "Rename\u{2026}",
            Self::CopyLink => "Copy link",
            Self::BringBack => "Bring back as a branch",
            Self::Delete => "Delete",
            Self::Discard => "Discard",
        }
    }
}

enum Question {
    Delete {
        chat: ThreadId,
        worktree: Option<Doomed>,
    },
    Edit {
        chat: ThreadId,
        item_id: String,
    },
    Discard {
        draft: ThreadId,
    },
    Bring(Box<Packing>),
    Rename {
        chat: ThreadId,
        name: Entity<LineInput>,
        _submitted: Subscription,
    },
}

struct Doomed {
    worktree: Worktree,
    is_there: bool,
    fate: Option<Fate>,
}

impl Doomed {
    fn stays(&self) -> bool {
        matches!(self.fate, Some(Fate::Stays { .. }))
    }

    fn may_be_kept(&self) -> bool {
        self.is_there && !self.stays()
    }

    fn consequence(&self) -> Option<String> {
        if !self.is_there {
            return self.kept_branch();
        }
        Some(match &self.fate {
            None => "Its worktree goes too, unless something in it would be lost. Looking\u{2026}"
                .to_owned(),
            Some(Fate::Goes {
                unmerged_commits: 0,
            }) => "Its worktree goes too. Nothing in it is uncommitted or unmerged.".to_owned(),
            Some(Fate::Goes { .. }) => {
                let branch = self.kept_branch().unwrap_or_default();
                format!("Its worktree goes too. {branch}")
            }
            Some(Fate::Stays { because }) => format!(
                "Its worktree stays at {}: {because}.",
                paths::abbreviate_home(&self.worktree.path)
            ),
        })
    }

    fn kept_branch(&self) -> Option<String> {
        let commits = match self.fate {
            Some(Fate::Goes {
                unmerged_commits: 1,
            }) => "a commit that is".to_owned(),
            Some(Fate::Goes {
                unmerged_commits: count @ 2..,
            }) => format!("{count} commits that are"),
            _ => return None,
        };
        Some(format!(
            "The branch {} stays, because it has {commits} not merged yet.",
            self.worktree.branch
        ))
    }
}

struct RowStatus {
    label: SharedString,
    brief: Option<&'static str>,
    color: Rgba,
    working: bool,
}

impl RowStatus {
    fn new(label: impl Into<SharedString>, color: Rgba) -> Self {
        Self {
            label: label.into(),
            brief: None,
            color,
            working: false,
        }
    }

    fn briefly(self, brief: &'static str) -> Self {
        Self {
            brief: Some(brief),
            ..self
        }
    }

    fn working(self) -> Self {
        Self {
            working: true,
            ..self
        }
    }
}

struct OpenThread {
    thread: Entity<Thread>,
    view: Entity<ThreadView>,
    panel: Entity<Panel>,
    panel_open: bool,
    panel_full: bool,
    _events: [Subscription; 3],
}

impl OpenThread {
    fn show_panel(&mut self, cx: &mut Context<Workspace>) {
        if !self.panel_open {
            self.panel_open = true;
            self.view
                .update(cx, |view, cx| view.set_panel_open(true, cx));
        }
    }
}

impl Workspace {
    pub fn new(options: WorkspaceOptions, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let WorkspaceOptions {
            store,
            drafts,
            harnesses,
            default_harness,
            working_dir,
            chat_folders,
            permission_mode,
            theme,
            follow_up,
            title_model,
            completed_worktrees,
            update_checks,
            model_scores,
            sidebar_width,
            sidebar_hidden,
            panel_width,
            quran: quran_source,
            quran_verse,
            quran_reading,
            terminal_command,
            app_tools,
            dictation,
            dictation_words,
            machines,
            last_machine,
            any_machine,
            read_load,
            machines_dir,
            connect,
            set_up,
            find_offer,
            find_scores,
            settings_file,
            startup_problem,
        } = options;
        let (threads, list_problem) = match store.list() {
            Ok(threads) => (threads, None),
            Err(error) => (
                Vec::new(),
                Some(format!("Could not list chats: {error:#}").into()),
            ),
        };
        let draft = Draft::new(
            harnesses.clone(),
            &threads,
            working_dir.as_deref(),
            default_harness.clone(),
            permission_mode.resolve(&threads),
        );
        let dictation =
            cx.new(|_| Dictation::new(dictation, dictation_words.clone(), working_dir.as_deref()));
        let base = working_dir.clone();
        let repositories = threads.iter().filter_map(|meta| meta.worktree.as_ref());
        let mut tidied: Vec<PathBuf> = working_dir
            .iter()
            .cloned()
            .chain(repositories.map(|worktree| worktree.source.clone()))
            .collect();
        tidied.sort();
        tidied.dedup();
        let known_chats = cx.new(|_| KnownChats::default());
        let known_scores = cx.new(|cx| KnownScores::new(find_scores, model_scores, cx));
        let home = cx.new(|cx| {
            let (dictation, known_chats) = (dictation.clone(), known_chats.clone());
            let scores = known_scores.clone();
            let here = ThisMac {
                draft,
                base: working_dir,
                own_folders: chat_folders,
                read_load,
            };
            HomeView::new(here, drafts, dictation, known_chats, scores, window, cx)
        });
        for harness in harnesses.iter() {
            Self::load_models(harness, cx);
        }
        let _home_events = cx.subscribe_in(
            &home,
            window,
            |this, _, event: &HomeEvent, window, cx| match event {
                HomeEvent::Started {
                    meta,
                    message,
                    bring,
                } => {
                    this.remember_any_machine(false);
                    match bring {
                        Some(from) => {
                            this.pack(*meta.clone(), message.clone(), from.clone(), window, cx)
                        }
                        None => this.start_chat(*meta.clone(), message.clone(), window, cx),
                    }
                }
                HomeEvent::RoomFound {
                    candidates,
                    message,
                } => {
                    this.remember_any_machine(true);
                    this.start_where_there_is_room(candidates, message.clone(), window, cx);
                }
                HomeEvent::DraftsChanged => cx.notify(),
                HomeEvent::CopyCancelled => this.stop_copying(cx),
                HomeEvent::MachineWanted => this.open_add_machine(window, cx),
            },
        );

        let settings = cx.new(|cx| {
            SettingsView::new(
                SavedChoices {
                    theme,
                    default_harness: default_harness.clone(),
                    permission_choice: permission_mode,
                    follow_up,
                    title_choice: title_model.clone(),
                    completed_worktrees,
                    update_checks,
                    model_scores,
                    dictation_words,
                },
                &harnesses,
                window,
                cx,
            )
        });
        let settings_events = cx.subscribe_in(
            &settings,
            window,
            |this, _, event: &SettingsEvent, window, cx| this.handle_settings(event, window, cx),
        );
        let usage = cx.new(|cx| UsageView::new(&harnesses, cx));
        let usage_events =
            cx.subscribe_in(&usage, window, |this, _, _: &UsageClosed, window, cx| {
                this.close_dialog(window, cx)
            });
        let updates = cx.new(|cx| UpdatesView::new(&harnesses, find_offer, update_checks, cx));
        let updates_events = cx.subscribe_in(
            &updates,
            window,
            |this, _, event: &UpdatesEvent, window, cx| this.handle_updates(event, window, cx),
        );
        let updates_changes = cx.observe(&updates, |_, _, cx| cx.notify());
        let search_input = cx.new(|cx| {
            LineInput::new("Search chats", window, cx).placeholder_ink(theme::sidebar_muted)
        });
        let focus_lost =
            cx.on_focus_lost(window, |this, window, cx| this.recover_focus(window, cx));
        let search_events = cx.subscribe_in(
            &search_input,
            window,
            |this, _, event: &LineInputEvent, window, cx| this.handle_search(event, window, cx),
        );
        let activation = cx.observe_window_activation(window, |_, _, cx| cx.notify());
        let appearance = cx.observe_window_appearance(window, |this, window, cx| {
            this.apply_theme(window, cx);
        });
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(AGE_REFRESH).await;
                let refreshed = this.update(cx, |this, cx| {
                    this.mark_shown_chats_seen(cx);
                    cx.notify();
                });
                if refreshed.is_err() {
                    break;
                }
            }
        })
        .detach();

        let (app_tools, tool_calls) = match app_tools {
            Some((tools, calls)) => (Some(tools), Some(calls)),
            None => (None, None),
        };
        if let Some(calls) = tool_calls {
            cx.spawn_in(window, async move |this, cx| {
                while let Ok(call) = calls.recv().await {
                    let handled = this.update_in(cx, |this, window, cx| {
                        this.answer_tool_call(call, window, cx)
                    });
                    if handled.is_err() {
                        break;
                    }
                }
            })
            .detach();
        }
        let mut workspace = Self {
            store,
            harnesses,
            threads: Roster::new(threads),
            open: HashMap::new(),
            active: None,
            visits: Visits::default(),
            home,
            dictation,
            known_chats,
            known_scores,
            settings,
            usage,
            updates,
            dialog: None,
            adding_machine: None,
            settings_file,
            machines: Vec::new(),
            last_machine: last_machine.clone(),
            any_machine,
            machines_dir,
            connect,
            set_up,
            base,
            theme,
            default_harness,
            permission_choice: permission_mode,
            follow_up,
            title_choice: title_model,
            completed_worktrees,
            models: Rc::default(),
            sidebar_width: sidebar_width
                .filter(|width| width.is_finite())
                .unwrap_or(SIDEBAR_WIDTH),
            sidebar_hidden,
            glass: Glass::new(window, cx),
            panel_width: panel_width
                .filter(|width| width.is_finite())
                .unwrap_or(PANEL_WIDTH),
            quran: None,
            quran_open: false,
            quran_source,
            quran_verse,
            quran_reading,
            terminal_command,
            app_tools,
            resizing: None,
            peek: Peek::Closed,
            peek_epoch: 0,
            peek_armed: true,
            peek_timer: None,
            problem: startup_problem.or(list_problem),
            notice: None,
            copying: None,
            returning: HashMap::new(),
            hovered_row: None,
            row_focus: HashMap::new(),
            was_beside: None,
            outlines: HashMap::new(),
            subagents_clock: None,
            row_menu: None,
            asking: None,
            prompt_focus: cx.focus_handle(),
            image_focus: cx.focus_handle(),
            quran_focus: cx.focus_handle(),
            running_open: false,
            snoozed_open: false,
            completed_open: false,
            search_input,
            search_focused: false,
            search: None,
            search_scroll: ScrollHandle::new(),
            _subscriptions: [
                _home_events,
                settings_events,
                usage_events,
                updates_events,
                updates_changes,
                activation,
                appearance,
                search_events,
                focus_lost,
            ],
        };
        for machine in machines {
            let name = machine.name.clone();
            if let Err(error) = workspace.connect_to(machine, window, cx) {
                workspace.problem = Some(format!("{name} was left out: {error:#}").into());
            }
        }
        workspace.home.update(cx, |home, cx| {
            home.begin_on(last_machine.as_deref(), cx);
            if any_machine {
                home.select_any_machine(cx);
            }
        });
        workspace.keep_quran_current(cx);
        workspace.keep_worktrees_tidy(tidied, cx);
        workspace.keep_updates_known(cx);
        workspace.apply_theme(window, cx);
        workspace.focus_home(window, cx);
        workspace.refresh_title_source(cx);
        workspace
    }

    #[cfg(test)]
    pub(crate) fn known_scores(&self) -> Entity<KnownScores> {
        self.known_scores.clone()
    }

    pub fn toggle_sidebar(&mut self, cx: &mut Context<Self>) {
        self.sidebar_hidden = !self.sidebar_hidden;
        self.peek = Peek::Closed;
        self.peek_timer = None;
        self.peek_armed = false;
        for open in self.open.values() {
            let hidden = self.sidebar_hidden;
            open.view
                .update(cx, |view, cx| view.set_sidebar_hidden(hidden, cx));
        }
        let saved = Settings::write_one(&self.settings_file, "sidebar_hidden", self.sidebar_hidden);
        self.report_save(saved);
        cx.notify();
    }

    fn pointer_moved(&mut self, event: &MouseMoveEvent, window: &Window, cx: &mut Context<Self>) {
        if !self.sidebar_hidden || self.dialog.is_some() {
            return;
        }
        let x = f32::from(event.position.x);
        let reach = self.peek_reach(window);
        if x > PEEK_EDGE {
            self.peek_armed = true;
        }
        match self.peek {
            Peek::Closed if self.peek_armed && x <= PEEK_EDGE && event.pressed_button.is_none() => {
                self.open_peek(cx)
            }
            Peek::Closed => {}
            Peek::Open if x <= reach || self.holds_peek_open(window, cx) => self.peek_timer = None,
            Peek::Open => self.linger_then_close(cx),
            Peek::Leaving if x <= reach => self.open_peek(cx),
            Peek::Leaving => {}
        }
    }

    fn peek_reach(&self, window: &Window) -> f32 {
        let window_width = f32::from(window.viewport_size().width);
        PEEK_INSET + sidebar_width_within(self.sidebar_width, window_width)
    }

    fn pointer_left_window(
        &mut self,
        event: &MouseExitEvent,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let through_left_edge = f32::from(event.position.x) <= PEEK_EDGE;
        if self.peek == Peek::Open && !through_left_edge && !self.holds_peek_open(window, cx) {
            self.linger_then_close(cx);
        }
    }

    fn holds_peek_open(&self, window: &Window, cx: &App) -> bool {
        self.row_menu.is_some()
            || self.asking.is_some()
            || self.search_input.read(cx).is_focused(window, cx)
    }

    fn open_peek(&mut self, cx: &mut Context<Self>) {
        self.peek = Peek::Open;
        self.peek_epoch += 1;
        self.peek_timer = None;
        cx.notify();
    }

    fn linger_then_close(&mut self, cx: &mut Context<Self>) {
        if self.peek_timer.is_some() {
            return;
        }
        self.peek_timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(PEEK_LINGER).await;
            this.update(cx, |this, cx| this.close_peek(cx)).ok();
        }));
    }

    fn close_peek(&mut self, cx: &mut Context<Self>) {
        self.peek = Peek::Leaving;
        self.peek_epoch += 1;
        self.peek_timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(PEEK_HIDE).await;
            this.update(cx, |this, cx| {
                this.peek = Peek::Closed;
                this.peek_timer = None;
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    #[cfg(test)]
    pub(crate) fn peek(&self) -> Peek {
        self.peek
    }

    fn resize(&mut self, edge: Edge, pointer_x: f32, window_width: f32, cx: &mut Context<Self>) {
        match edge {
            Edge::Sidebar => {
                self.sidebar_width = pointer_x.clamp(SIDEBAR_MIN_WIDTH, SIDEBAR_MAX_WIDTH);
            }
            Edge::Panel => {
                self.panel_width =
                    (window_width - pointer_x).clamp(PANEL_MIN_WIDTH, PANEL_MAX_WIDTH);
            }
        }
        cx.notify();
    }

    fn finish_resizing(&mut self, cx: &mut Context<Self>) {
        let saved = match self.resizing.take() {
            Some(Edge::Sidebar) => {
                Settings::write_one(&self.settings_file, "sidebar_width", self.sidebar_width)
            }
            Some(Edge::Panel) => {
                Settings::write_one(&self.settings_file, "panel_width", self.panel_width)
            }
            None => Ok(()),
        };
        self.report_save(saved);
        cx.notify();
    }

    fn reset_width(&mut self, edge: Edge, cx: &mut Context<Self>) {
        let key = match edge {
            Edge::Sidebar => {
                self.sidebar_width = SIDEBAR_WIDTH;
                "sidebar_width"
            }
            Edge::Panel => {
                self.panel_width = PANEL_WIDTH;
                "panel_width"
            }
        };
        let saved = Settings::write_one(&self.settings_file, key, None::<f32>);
        self.report_save(saved);
        cx.notify();
    }

    pub fn toggle_quran(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.quran_is_large() {
            self.close_dialog(window, cx);
        }
        if self.dialog.is_some() || self.asking.is_some() {
            return;
        }
        self.quran_open = !self.quran_open;
        self.make_room_for_toggle(cx);
        match self.quran_open {
            true => self
                .quran(window, cx)
                .update(cx, |quran, cx| quran.focus(window, cx)),
            false => self.focus_current(window, cx),
        }
        cx.notify();
    }

    fn quran_is_large(&self) -> bool {
        matches!(self.dialog, Some(Dialog::Quran))
    }

    pub(crate) fn toggle_quran_size(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.quran_is_large() {
            self.close_dialog(window, cx);
            return;
        }
        if !self.quran_open || self.dialog.is_some() || self.asking.is_some() {
            return;
        }
        let focus = self.quran_focus.clone();
        self.open_dialog(Dialog::Quran, &focus, window, cx);
        self.quran(window, cx)
            .update(cx, |quran, cx| quran.focus(window, cx));
    }

    fn render_large_quran(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (quran, _) = self.quran.as_ref()?;
        let close = cx.listener(|this, _: &(), window, cx| this.close_dialog(window, cx));
        Some(ui::modal_frame(
            "Quran",
            &self.quran_focus,
            quran.read(cx).menu_open(),
            ui::PanelHeight::Tall,
            move |window, cx| close(&(), window, cx),
            div().child(quran.clone()),
        ))
    }

    fn keep_quran_current(&self, cx: &mut Context<Self>) {
        let source = self.quran_source.clone();
        cx.spawn(async move |this, cx| {
            while let Ok(true) = this.update(cx, |this, _| this.quran.is_none()) {
                let source = source.clone();
                cx.background_spawn(async move {
                    if source.saved().is_some_and(|saved| saved.is_due()) {
                        source.refresh().ok();
                    }
                })
                .await;
                cx.background_executor().timer(LOOK_AGAIN).await;
            }
        })
        .detach();
    }

    fn quran(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<QuranView> {
        if let Some((quran, _)) = &self.quran {
            return quran.clone();
        }
        let quran = cx.new(|cx| {
            QuranView::new(
                self.quran_source.clone(),
                self.quran_verse.as_deref(),
                self.quran_reading.as_deref(),
                cx,
            )
        });
        let changes = cx.subscribe_in(&quran, window, |this, _, event: &QuranEvent, window, cx| {
            let saved = match event {
                QuranEvent::PlaceChanged(place) => {
                    Settings::write_one(&this.settings_file, "quran_verse", place.to_string())
                }
                QuranEvent::ReadingChanged(reading) => {
                    Settings::write_one(&this.settings_file, "quran_reading", reading.key())
                }
                QuranEvent::SizeToggled => {
                    this.toggle_quran_size(window, cx);
                    Ok(())
                }
            };
            this.report_save(saved);
            cx.notify();
        });
        self.quran = Some((quran.clone(), changes));
        quran
    }

    fn make_room_for_toggle(&self, cx: &mut Context<Self>) {
        for open in self.open.values() {
            let beside = self.quran_open || open.panel_open;
            open.view
                .update(cx, |view, cx| view.set_panel_open(beside, cx));
        }
    }

    pub fn toggle_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.dialog.is_some() || self.asking.is_some() {
            return;
        }
        if self.quran_open {
            self.toggle_quran(window, cx);
            return;
        }
        let Some(open) = self
            .active
            .as_ref()
            .and_then(|active| self.open.get_mut(active))
        else {
            return;
        };
        open.panel_open = !open.panel_open;
        open.panel_full = false;
        let panel_open = open.panel_open;
        let (view, panel) = (open.view.clone(), open.panel.clone());
        view.update(cx, |view, cx| view.set_panel_open(panel_open, cx));
        match panel_open {
            true => panel.update(cx, |panel, cx| panel.focus(window, cx)),
            false => view.update(cx, |view, cx| view.focus_input(window, cx)),
        }
        cx.notify();
    }

    fn answer_tool_call(&mut self, call: Call, window: &mut Window, cx: &mut Context<Self>) {
        let request = &call.request;
        let Some(id) = self
            .open
            .keys()
            .find(|id| id.as_str() == request.chat)
            .cloned()
        else {
            call.answer(ToolOutput::error(NOT_OPEN));
            return;
        };
        let admitted = self
            .app_tools
            .as_ref()
            .is_some_and(|tools| tools.admits(&id, &request.token));
        if !admitted {
            call.answer(ToolOutput::error(
                "The request did not carry this chat's token.",
            ));
            return;
        }
        let tool = match AppTool::parse(&request.tool, &request.arguments) {
            Ok(AppTool::Browser(tool)) => tool,
            Ok(AppTool::Chat(tool)) => {
                office::answer_chat_tool(&mut self.desk(window, cx), call, id, tool);
                return;
            }
            Ok(AppTool::OpenFile { path, line }) => {
                self.open_file_for_agent(call, id, path, line, window, cx);
                return;
            }
            Ok(AppTool::ReadTerminal) => {
                call.answer(self.read_terminal(&id, cx));
                return;
            }
            Ok(AppTool::UpdatePlan(_)) => {
                call.answer(ToolOutput::text("The user sees the list."));
                return;
            }
            Err(error) => {
                call.answer(ToolOutput::error(error));
                return;
            }
        };
        if let Some(answer) = self.run_browser_tool(&id, tool, window, cx) {
            cx.spawn(async move |_, _| call.answer(answer.await))
                .detach();
        }
    }

    fn run_browser_tool(
        &mut self,
        chat: &ThreadId,
        tool: BrowserTool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Task<ToolOutput>> {
        let open = self.open.get_mut(chat)?;
        open.show_panel(cx);
        let browser = open
            .panel
            .update(cx, |panel, cx| panel.browser_for_agent(window, cx));
        cx.notify();
        Some(browser.update(cx, |browser, cx| browser.run_tool(tool, window, cx)))
    }

    fn show_file_for_agent(
        &mut self,
        chat: &ThreadId,
        link: FileLink,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> ToolOutput {
        let shown = link.path.display().to_string();
        let Some(open) = self.open.get_mut(chat) else {
            return ToolOutput::error(NOT_OPEN);
        };
        open.show_panel(cx);
        cx.notify();
        let opened = open
            .panel
            .update(cx, |panel, cx| panel.open_file_for_agent(link, window, cx));
        ToolOutput::text(match opened {
            Opened::InFront => format!("{shown} is open in the panel beside the chat."),
            Opened::Behind => format!(
                "{shown} is open in a new tab of the panel, behind the one the user is typing in."
            ),
        })
    }

    fn open_file_for_agent(
        &mut self,
        call: Call,
        chat: ThreadId,
        path: String,
        line: Option<u32>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(open) = self.open.get(&chat) else {
            return;
        };
        let working_dir = &open.thread.read(cx).state().meta().working_dir;
        let link = FileLink {
            line,
            ..FileLink::new(Path::new(&path), working_dir)
        };
        cx.spawn_in(window, async move |this, cx| {
            let path = link.path.clone();
            let read = cx.background_spawn(async move { files::read(&path) }).await;
            let shown = link.path.display().to_string();
            let output = match read {
                Err(problem) => ToolOutput::error(format!("{shown} was not opened. {problem}")),
                Ok(_) => this
                    .update_in(cx, |this, window, cx| {
                        this.show_file_for_agent(&chat, link, window, cx)
                    })
                    .unwrap_or_else(|_| ToolOutput::error(NOT_OPEN)),
            };
            call.answer(output);
        })
        .detach();
    }

    pub(super) fn read_terminal(&self, chat: &ThreadId, cx: &App) -> ToolOutput {
        let read = |open: &OpenThread| open.panel.read(cx).read_for(chat, cx);
        match self.open.values().find_map(read) {
            Some(text) => ToolOutput::text(text),
            None => ToolOutput::error(NOTHING_WAS_RUN),
        }
    }

    pub fn run_command(&mut self, run: RunCommand, window: &mut Window, cx: &mut Context<Self>) {
        let RunCommand { command, chat } = run;
        let Some(thread) = self.open.get(&chat).map(|open| open.thread.clone()) else {
            return;
        };
        self.open_in_panel(window, cx, |panel, window, cx| {
            panel.run_command(command, thread, window, cx);
        });
    }

    pub fn show_in_panel(&mut self, kind: Kind, window: &mut Window, cx: &mut Context<Self>) {
        if self.dialog.is_some() || self.asking.is_some() || self.active.is_none() {
            return;
        }
        match kind {
            Kind::SideChat => self.open_side_chat(window, cx),
            _ => self.open_in_panel(window, cx, |panel, window, cx| {
                panel.show(kind, window, cx);
            }),
        }
    }

    pub fn open_file(&mut self, link: FileLink, window: &mut Window, cx: &mut Context<Self>) {
        self.open_in_panel(window, cx, |panel, window, cx| {
            panel.open_file(link, window, cx);
        });
    }

    fn open_in_panel(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        open_surface: impl FnOnce(&mut Panel, &mut Window, &mut Context<Panel>),
    ) {
        if self.quran_open {
            self.toggle_quran(window, cx);
        }
        let Some(open) = self
            .active
            .as_ref()
            .and_then(|active| self.open.get_mut(active))
        else {
            return;
        };
        open.show_panel(cx);
        open.panel.update(cx, |panel, cx| {
            open_surface(panel, window, cx);
            panel.focus(window, cx);
        });
        cx.notify();
    }

    #[cfg(test)]
    pub(crate) fn tool_server_for(&mut self, chat: &ThreadId) -> Option<polar_core::ToolServer> {
        self.app_tools.as_mut()?.for_chat(chat).ok()
    }

    #[cfg(test)]
    pub(crate) fn thread(&self, id: &ThreadId) -> Option<Entity<Thread>> {
        self.open.get(id).map(|open| open.thread.clone())
    }

    #[cfg(test)]
    pub(crate) fn active_panel(&self) -> Option<(Entity<Panel>, bool)> {
        let open = self.active_open()?;
        Some((open.panel.clone(), open.panel_open))
    }

    #[cfg(test)]
    pub(crate) fn panel_is_in_place_of_the_chat(&self) -> bool {
        self.panel_fills_window()
    }

    #[cfg(test)]
    pub(crate) fn open_quran(&self) -> Option<Entity<QuranView>> {
        let (quran, _) = self.quran.as_ref()?;
        self.quran_open.then(|| quran.clone())
    }

    #[cfg(test)]
    pub(crate) fn panel_width(&self) -> f32 {
        self.panel_width
    }

    fn report_save(&mut self, saved: anyhow::Result<()>) {
        if let Err(error) = saved {
            self.problem = Some(format!("Could not save that setting: {error:#}").into());
        }
    }

    #[cfg(test)]
    pub(crate) fn sidebar(&self) -> (f32, bool) {
        (self.sidebar_width, self.sidebar_hidden)
    }

    fn models_loaded(&mut self, harness: HarnessId, models: Vec<Model>, cx: &mut Context<Self>) {
        self.home.update(cx, |home, cx| {
            home.set_models(None, &harness, models.clone(), cx)
        });
        Rc::make_mut(&mut self.models).insert(harness, models);
        for open in self.open.values() {
            if open.thread.read(cx).place().is_some() {
                continue;
            }
            open.view
                .update(cx, |view, cx| view.set_models(self.models.clone(), cx));
        }
        self.refresh_title_source(cx);
    }

    fn refresh_title_source(&self, cx: &mut Context<Self>) {
        let chat_harness = self.home.read(cx).harness_id();
        let models = self.models.clone();
        self.settings.update(cx, |settings, cx| {
            settings.set_title_source(chat_harness, models, cx)
        });
    }

    fn apply_theme(&self, window: &Window, cx: &mut Context<Self>) {
        let scheme = theme::Scheme::resolve(self.theme, window.appearance());
        if scheme != theme::scheme() {
            ui::apply_theme(scheme, cx);
        }
        if let Some(glass) = &self.glass {
            glass.follow_scheme();
        }
    }

    pub fn open_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.refresh_title_source(cx);
        let focus = self.settings.read(cx).focus_handle();
        self.open_dialog(Dialog::Settings, &focus, window, cx);
    }

    pub fn open_usage(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.usage.update(cx, |usage, cx| usage.refresh(cx));
        let focus = self.usage.read(cx).focus_handle();
        self.open_dialog(Dialog::Usage, &focus, window, cx);
    }

    pub fn show_image(
        &mut self,
        image: ui::ShowImage,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let focus = self.image_focus.clone();
        self.open_dialog(Dialog::Image(image), &focus, window, cx);
    }

    fn render_full_image(
        &self,
        image: ui::ShowImage,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let close = cx.listener(|this, _: &(), window, cx| this.close_dialog(window, cx));
        ui::full_image(image, &self.image_focus, window, move |window, cx| {
            close(&(), window, cx)
        })
    }

    fn open_dialog(
        &mut self,
        dialog: Dialog,
        focus: &FocusHandle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.peek = Peek::Closed;
        self.peek_timer = None;
        self.dialog = Some(dialog);
        window.focus(focus, cx);
        cx.notify();
    }

    #[cfg(test)]
    pub(crate) fn adding_machine(&self) -> Option<Entity<crate::add_machine_view::AddMachineView>> {
        Some(self.adding_machine.as_ref()?.view.clone())
    }

    pub(crate) fn close_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let closed = self.dialog.take();
        let adding = self.adding_machine.take();
        let was_adding = closed == Some(Dialog::AddMachine);
        if was_adding && adding.is_some_and(|adding| adding.from_settings) {
            return self.open_settings(window, cx);
        }
        match (closed, &self.quran) {
            (Some(Dialog::Quran), Some((quran, _))) => {
                quran.update(cx, |quran, cx| quran.focus(window, cx))
            }
            _ => self.focus_current(window, cx),
        }
        cx.notify();
    }

    fn handle_settings(
        &mut self,
        event: &SettingsEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let saved = match event {
            SettingsEvent::ThemeChosen(theme) => {
                self.theme = *theme;
                self.apply_theme(window, cx);
                Settings::write_one(&self.settings_file, "theme", theme)
            }
            SettingsEvent::DefaultHarnessChosen(harness) => {
                if let Some(harness) = harness {
                    self.home
                        .update(cx, |home, cx| home.select_harness(harness, cx));
                }
                self.default_harness = harness.clone();
                self.tell_how_to_name();
                self.refresh_title_source(cx);
                Settings::write_one(&self.settings_file, "default_harness", harness)
            }
            SettingsEvent::PermissionModeChosen(choice) => {
                self.permission_choice = *choice;
                self.reset_home_permission_mode(cx);
                Settings::write_one(&self.settings_file, "permission_mode", choice)
            }
            SettingsEvent::FollowUpChosen(follow_up) => {
                self.follow_up = *follow_up;
                for open in self.open.values() {
                    open.view
                        .update(cx, |view, _| view.set_follow_up(*follow_up));
                }
                Settings::write_one(&self.settings_file, "follow_up", follow_up)
            }
            SettingsEvent::TitleModelChosen(choice) => {
                self.title_choice = choice.clone();
                self.tell_how_to_name();
                Settings::write_one(&self.settings_file, "title_model", choice)
            }
            SettingsEvent::CompletedWorktreesChosen(choice) => {
                self.choose_completed_worktrees(*choice, cx);
                Settings::write_one(&self.settings_file, "completed_worktrees", choice)
            }
            SettingsEvent::UpdateChecksChosen(choice) => {
                self.updates
                    .update(cx, |updates, cx| updates.choose_checks(*choice, cx));
                Settings::write_one(&self.settings_file, "update_checks", choice)
            }
            SettingsEvent::ModelScoresChosen(choice) => {
                self.known_scores
                    .update(cx, |scores, cx| scores.choose(*choice, cx));
                Settings::write_one(&self.settings_file, "model_scores", choice)
            }
            SettingsEvent::DictationWordsChosen(words) => {
                self.dictation
                    .update(cx, |dictation, _| dictation.set_words(words.clone()));
                Settings::write_one(&self.settings_file, "dictation_words", words)
            }
            SettingsEvent::MachineWanted => {
                self.open_add_machine(window, cx);
                Ok(())
            }
            SettingsEvent::MachineUpdated(name) => {
                self.update_host(name, Consent::Given, cx);
                Ok(())
            }
            SettingsEvent::MachineRemoved(name) => {
                self.remove_machine(name, window, cx);
                Ok(())
            }
            SettingsEvent::MachineRetried(name) => {
                self.retry_machine(name);
                Ok(())
            }
            SettingsEvent::BrowserAllowed { machine, allowed } => {
                self.allow_browser(machine, *allowed, cx);
                Ok(())
            }
            SettingsEvent::Closed => {
                self.close_dialog(window, cx);
                Ok(())
            }
        };
        if let Err(error) = saved {
            self.problem = Some(format!("Could not save that setting: {error:#}").into());
        }
        cx.notify();
    }

    fn reset_home_permission_mode(&self, cx: &mut Context<Self>) {
        let mode = self.permission_choice.resolve(&self.threads);
        self.home
            .update(cx, |home, cx| home.reset_permission_mode(mode, cx));
    }

    fn composer(&self, cx: &App) -> Entity<MessageInput> {
        match self.active_open() {
            Some(open) => open.view.read(cx).input(),
            None => self.home.read(cx).input(),
        }
    }

    fn leave_dictation(&self, cx: &mut Context<Self>) {
        self.composer(cx)
            .update(cx, |input, cx| input.leave_dictation(cx));
    }

    pub fn toggle_dictation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.dialog.is_some() || self.asking.is_some() {
            return;
        }
        self.composer_in_use(window, cx)
            .update(cx, |input, cx| input.toggle_dictation(window, cx));
    }

    pub fn new_chat(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.dialog.is_some() || self.asking.is_some() {
            return;
        }
        self.note_page_left(cx);
        self.show_blank(window, cx);
        self.visits.add(Visit::Blank);
    }

    fn show_blank(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mode = self.permission_choice.resolve(&self.threads);
        self.show_home(Turn::ToBlank(mode), window, cx);
        self.home.update(cx, |home, cx| {
            home.refresh(cx);
            cx.notify();
        });
    }

    fn show_home(&mut self, turn: Turn, window: &mut Window, cx: &mut Context<Self>) {
        self.leave_dictation(cx);
        self.active = None;
        self.home.update(cx, |home, cx| home.turn(turn, window, cx));
        self.focus_home(window, cx);
        cx.notify();
    }

    fn focus_home(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.home
            .update(cx, |home, cx| home.focus_input(window, cx));
    }

    fn start_chat(
        &mut self,
        meta: ThreadMeta,
        message: Message,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(machine) = meta.machine.clone() {
            self.start_there(&machine, meta, message, window, cx);
            return;
        }
        let id = meta.id.clone();
        let moved_on = meta.wants_worktree && self.active.is_some();
        let described = message.described();
        let open = match self.open_thread(meta, window, cx) {
            Ok(open) => open,
            Err(error) => {
                let problem = format!("{error:#}").into();
                self.home.update(cx, |home, cx| home.failed(problem, cx));
                return;
            }
        };
        if !open
            .thread
            .update(cx, |thread, cx| thread.send(message, cx))
        {
            let problem = open.thread.read(cx).problem();
            let problem = problem.unwrap_or_else(|| "The message could not be sent.".into());
            self.home.update(cx, |home, cx| home.failed(problem, cx));
            return;
        }
        self.home.update(cx, |home, cx| home.started(window, cx));
        self.threads
            .add(open.thread.read(cx).state().meta().clone());
        self.open.insert(id.clone(), open);
        self.remember_machine(&id);
        office::name_chat(&mut self.desk(window, cx), &id, &described);
        if !moved_on {
            self.note_page_became(&id);
            self.clear_search(window, cx);
            self.select(id, window, cx);
        }
        cx.notify();
    }

    fn remove_worktree(&mut self, worktree: Option<Worktree>, cx: &mut Context<Self>) {
        let Some(worktree) = worktree else {
            return;
        };
        let place = paths::abbreviate_home(&worktree.path);
        let removed = cx.background_spawn(async move { worktree.remove() });
        cx.spawn(async move |this, cx| {
            let problem = match removed.await {
                Ok(Fate::Goes { .. }) => return,
                Ok(Fate::Stays { because }) => {
                    format!("The worktree at {place} was kept: {because}.")
                }
                Err(error) => {
                    format!("The worktree at {place} could not be removed. {error:#}")
                }
            };
            this.update(cx, |this, cx| {
                this.problem = Some(problem.into());
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn open_thread(
        &mut self,
        meta: ThreadMeta,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<OpenThread> {
        let id = meta.id.clone();
        let models = self.models_of(&meta);
        let thread = match meta.machine.clone() {
            None => Thread::new(self.runtime_of(meta)?),
            Some(name) => {
                let known = self.machine(&name).context("Its machine was removed.")?;
                let is_online = !self.is_offline(&meta);
                let (place, harnesses) = (known.place.clone(), known.harnesses.clone());
                let thread = match meta.beside.is_some() && self.threads.get(&id).is_none() {
                    true => Thread::not_started_there(meta, place, harnesses),
                    false => {
                        place.link.watch(id.clone());
                        Thread::there(meta, place, harnesses)
                    }
                };
                thread.online(is_online)
            }
        };
        let thread = cx.new(|_| thread);
        self.show_thread(id, thread, models, window, cx)
    }

    fn runtime_of(&mut self, meta: ThreadMeta) -> anyhow::Result<ThreadRuntime> {
        let harness = self.harnesses.get(&meta.harness);
        let id = meta.id.clone();
        let mut runtime = ThreadRuntime::open(meta, self.store.clone(), harness)?;
        runtime.offer_harnesses(self.harnesses.clone());
        if let Some(tools) = &mut self.app_tools {
            match tools.for_chat(&id) {
                Ok(server) => runtime.offer_tools(server),
                Err(error) => {
                    self.problem =
                        Some(format!("The panel's tools are off for this chat: {error:#}").into())
                }
            }
        }
        Ok(runtime)
    }

    fn show_thread(
        &mut self,
        id: ThreadId,
        thread: Entity<Thread>,
        models: Rc<ModelLists>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<OpenThread> {
        let sidebar_hidden = self.sidebar_hidden;
        let quran_open = self.quran_open;
        let follow_up = self.follow_up;
        let view = cx.new(|cx| {
            let (dictation, known_chats) = (self.dictation.clone(), self.known_chats.clone());
            let scores = self.known_scores.clone();
            let mut view =
                ThreadView::new(thread.clone(), dictation, known_chats, scores, window, cx);
            view.set_models(models, cx);
            view.set_follow_up(follow_up);
            view.set_sidebar_hidden(sidebar_hidden, cx);
            view.set_panel_open(quran_open, cx);
            view
        });
        let thread_events = cx.subscribe_in(
            &thread,
            window,
            |this, thread, event: &ThreadEvent, window, cx| {
                if let ThreadEvent::Stopped = event {
                    let id = thread.read(cx).state().meta().id.clone();
                    office::stop_subagents(&mut this.desk(window, cx), &id);
                }
                if let ThreadEvent::MetaChanged = event {
                    if this.is_on_screen(&thread.read(cx).state().meta().id, cx) {
                        see_news(thread, cx);
                    }
                    let meta = thread.read(cx).state().meta().clone();
                    if let Some(open) = this.open.get(&meta.id) {
                        let working_dir = meta.working_dir.clone();
                        open.panel
                            .update(cx, |panel, cx| panel.work_in(working_dir, cx));
                    }
                    let (id, is_here) = (meta.id.clone(), meta.machine.is_none());
                    this.threads.update(meta);
                    this.list_once_started(&id, window, cx);
                    if is_here {
                        office::look_for_reports(&mut this.desk(window, cx), &id);
                    }
                }
                cx.notify();
            },
        );
        let view_events = cx.subscribe_in(
            &view,
            window,
            move |this, _, event: &ThreadViewEvent, window, cx| match event {
                ThreadViewEvent::EditRequested(item_id) => {
                    let question = Question::Edit {
                        chat: id.clone(),
                        item_id: item_id.clone(),
                    };
                    this.ask(question, window, cx);
                }
                ThreadViewEvent::StopRequested(subagent) => {
                    this.stop_chat(subagent, window, cx);
                }
                ThreadViewEvent::MenuRequested(position) => {
                    this.open_title_menu(id.clone(), *position, cx);
                }
                ThreadViewEvent::BringBack => this.bring_back(&id, cx),
                ThreadViewEvent::ShowBackground => this.show_background(&id, window, cx),
                ThreadViewEvent::ShowSubagents => this.show_subagents(window, cx),
                ThreadViewEvent::OpenOnPage => this.select(id.clone(), window, cx),
            },
        );
        let panel = cx.new(|cx| Panel::new(thread.clone(), self.terminal_command.clone(), cx));
        let panel_events = cx.subscribe_in(&panel, window, {
            let view = view.downgrade();
            move |this, _, event: &PanelEvent, window, cx| match event {
                PanelEvent::AddToChat(block) => {
                    if this.panel_fills_window() {
                        this.show_session(window, cx);
                    }
                    view.update(cx, |view, cx| view.add_to_composer(block, window, cx))
                        .ok();
                }
                PanelEvent::StopRequested(subagent) => {
                    this.stop_chat(subagent, window, cx);
                }
                PanelEvent::SideChatRequested => this.open_side_chat(window, cx),
                PanelEvent::FillWindow => this.fill_window(window, cx),
                PanelEvent::ShowSession => this.show_session(window, cx),
            }
        });
        Ok(OpenThread {
            thread,
            view,
            panel,
            panel_open: false,
            panel_full: false,
            _events: [thread_events, view_events, panel_events],
        })
    }

    fn ensure_open(
        &mut self,
        id: &ThreadId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<Entity<Thread>> {
        if let Some(open) = self.open.get(id) {
            return Ok(open.thread.clone());
        }
        let meta = self.threads.iter().find(|meta| meta.id == *id).cloned();
        let meta = meta.context("This chat has been deleted.")?;
        let title = meta.title.clone();
        let open = self
            .open_thread(meta, window, cx)
            .with_context(|| format!("Could not open \"{title}\""))?;
        let thread = open.thread.clone();
        self.open.insert(id.clone(), open);
        Ok(thread)
    }

    pub(crate) fn select(&mut self, id: ThreadId, window: &mut Window, cx: &mut Context<Self>) {
        self.note_page_left(cx);
        if self.show_chat(id.clone(), window, cx) {
            self.visits.add(Visit::Chat(id));
        }
    }

    fn show_chat(&mut self, id: ThreadId, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.threads.iter().any(|meta| meta.id == id) {
            return false;
        }
        if let Err(error) = self.ensure_open(&id, window, cx) {
            self.problem = Some(format!("{error:#}").into());
            cx.notify();
            return false;
        }
        if let Some(open) = self.open.get_mut(&id) {
            open.panel_full = false;
            open.thread.update(cx, |thread, cx| thread.mark_seen(cx));
            open.view
                .update(cx, |view, cx| view.focus_input(window, cx));
        }
        if self.active.as_ref() != Some(&id) {
            self.leave_dictation(cx);
        }
        if self.active.is_none() {
            let mode = self.permission_choice.resolve(&self.threads);
            self.home
                .update(cx, |home, cx| home.turn(Turn::ToBlank(mode), window, cx));
        }
        self.problem.take_if(|problem| problem == CHAT_IS_GONE);
        self.active = Some(id);
        cx.notify();
        true
    }

    pub fn focus_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.dialog.is_some() || self.asking.is_some() {
            return;
        }
        if self.sidebar_hidden && self.peek != Peek::Open {
            self.open_peek(cx);
        }
        self.search_input
            .update(cx, |input, cx| input.focus(window, cx));
        cx.notify();
    }

    fn follow_search_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let focused = self.search_input.read(cx).is_focused(window, cx);
        let left = std::mem::replace(&mut self.search_focused, focused) && !focused;
        let pointer_away = f32::from(window.mouse_position().x) > self.peek_reach(window);
        match self.peek {
            Peek::Open if left && pointer_away => self.linger_then_close(cx),
            Peek::Closed if focused && self.sidebar_hidden => {
                cx.defer_in(window, |this, window, cx| this.focus_current(window, cx));
            }
            _ => {}
        }
    }

    fn clear_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search = None;
        self.search_input
            .update(cx, |input, cx| input.set_text("", window, cx));
        cx.notify();
    }

    fn is_over_found(&self, position: Point<Pixels>) -> bool {
        let list = &self.search_scroll;
        let in_list = position - list.offset();
        self.search.is_some()
            && list.bounds().contains(&position)
            && (0..)
                .map_while(|row| list.bounds_for_item(row))
                .any(|row| row.contains(&in_list))
    }

    fn pressed_beside_search(
        &mut self,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let searching = self.search_input.read(cx).is_focused(window, cx);
        if !searching || self.row_menu.is_some() || self.is_over_found(position) {
            return;
        }
        cx.defer_in(window, |this, window, cx| {
            if this.resizing.is_some() {
                return;
            }
            this.clear_search(window, cx);
            if this.search_input.read(cx).is_focused(window, cx) {
                this.focus_current(window, cx);
            }
        });
    }

    fn handle_search(
        &mut self,
        event: &LineInputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            LineInputEvent::Changed(text) => self.search_for(text, cx),
            LineInputEvent::Stepped(step) => self.step_search(*step, cx),
            LineInputEvent::Submitted(_) => self.open_found(window, cx),
            LineInputEvent::Cancelled => {
                self.clear_search(window, cx);
                self.focus_current(window, cx);
            }
        }
    }

    fn search_for(&mut self, text: &str, cx: &mut Context<Self>) {
        let Some(query) = Query::parse(text) else {
            self.search = None;
            cx.notify();
            return;
        };
        let (messages, excerpts) = match self.search.take() {
            Some(search) if search.query == query => {
                self.search = Some(search);
                return;
            }
            Some(search) => (search.messages, search.excerpts),
            None => (
                Arc::new(Mutex::new(MessageSearch::new(self.store.clone()))),
                HashMap::new(),
            ),
        };
        let reading = cx.spawn({
            let here = self.threads.here().iter();
            let chats: Vec<ThreadId> = here.map(|meta| meta.id.clone()).collect();
            let text = text.to_owned();
            let (messages, query) = (messages.clone(), query.clone());
            async move |this, cx| {
                cx.background_executor().timer(SEARCH_PAUSE).await;
                let excerpts = cx
                    .background_executor()
                    .spawn(async move {
                        messages
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner)
                            .find(&chats, &query)
                    })
                    .await;
                let elsewhere = this.update(cx, |this, cx| {
                    if let Some(search) = &mut this.search {
                        search.excerpts = excerpts;
                        cx.notify();
                    }
                    this.search_there(&text, cx)
                });
                let Ok(elsewhere) = elsewhere else {
                    return;
                };
                let elsewhere = elsewhere.await;
                this.update(cx, |this, cx| {
                    if let Some(search) = &mut this.search {
                        search.excerpts.extend(elsewhere);
                        search.reading = None;
                        cx.notify();
                    }
                })
                .ok();
            }
        });
        self.search = Some(Search {
            query,
            messages,
            excerpts,
            cursor: 0,
            reading: Some(reading),
        });
        self.search_scroll.scroll_to_item(0);
        cx.notify();
    }

    fn matches<'a>(&'a self, search: &'a Search) -> Matches<'a> {
        Matches::of(&self.threads, &search.query, &search.excerpts, now_millis())
    }

    fn step_search(&mut self, step: isize, cx: &mut Context<Self>) {
        let Some(search) = &self.search else {
            return;
        };
        let matches = self.matches(search);
        let last = matches.len().saturating_sub(1);
        let cursor = search
            .cursor
            .min(last)
            .saturating_add_signed(step)
            .min(last);
        let snoozed_from = matches.open.len();
        let completed_from = snoozed_from + matches.snoozed.len();
        let headings = [
            (&matches.snoozed, snoozed_from),
            (&matches.completed, completed_from),
        ]
        .into_iter()
        .filter(|(group, from)| !group.is_empty() && cursor >= *from)
        .count();
        self.search_scroll.scroll_to_item(cursor + headings);
        if let Some(search) = &mut self.search {
            search.cursor = cursor;
        }
        cx.notify();
    }

    fn open_found(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(search) = &self.search else {
            return;
        };
        let matches = self.matches(search);
        let cursor = search.cursor.min(matches.len().saturating_sub(1));
        let Some(found) = matches.get(cursor) else {
            return;
        };
        let id = found.meta.id.clone();
        let item = found.excerpt.map(|excerpt| excerpt.item_id.clone());
        self.open_at(id, item, window, cx);
    }

    fn open_at(
        &mut self,
        id: ThreadId,
        item: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.select(id.clone(), window, cx);
        if let (Some(open), Some(item)) = (self.open.get(&id), item) {
            open.view.update(cx, |view, cx| view.reveal(&item, cx));
        }
    }

    #[cfg(test)]
    pub(crate) fn found(&self) -> Option<Vec<(String, Option<String>)>> {
        let search = self.search.as_ref()?;
        let matches = self.matches(search);
        Some(
            (0..matches.len())
                .filter_map(|index| matches.get(index))
                .map(|found| {
                    let excerpt = found.excerpt.map(|excerpt| excerpt.text.clone());
                    (found.meta.title.clone(), excerpt)
                })
                .collect(),
        )
    }

    #[cfg(test)]
    pub(crate) fn is_reading_messages(&self) -> bool {
        self.search
            .as_ref()
            .is_some_and(|search| search.reading.is_some())
    }

    #[cfg(test)]
    pub(crate) fn search_focused(&self, window: &Window, cx: &App) -> bool {
        self.search_input.read(cx).is_focused(window, cx)
    }

    fn focus_current(&self, window: &mut Window, cx: &mut Context<Self>) {
        match self.active_open() {
            Some(open) if self.panel_fills_window() => {
                open.panel.update(cx, |panel, cx| panel.focus(window, cx));
            }
            Some(open) => open
                .view
                .update(cx, |view, cx| view.focus_input(window, cx)),
            None => self.focus_home(window, cx),
        }
    }

    fn recover_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match window.focus_lost_restore_target(cx) {
            Some(nearest) => window.focus(&nearest, cx),
            None => self.focus_current(window, cx),
        }
    }

    fn follow_rows(&mut self, cx: &mut Context<Self>) {
        let drafts = self.home.read(cx).listed_drafts();
        let drafts: Vec<ThreadId> = drafts.map(|unsent| unsent.id.clone()).collect();
        let chats = self.threads.iter().map(|meta| meta.id.clone());
        for id in chats.chain(drafts) {
            self.row_focus
                .entry(id)
                .or_insert_with(|| cx.focus_handle());
        }
    }

    pub(crate) fn set_completed(&mut self, id: &ThreadId, completed: bool, cx: &mut Context<Self>) {
        self.change(id, &Change::Completed(completed), cx);
    }

    pub(crate) fn set_snoozed(
        &mut self,
        id: &ThreadId,
        snoozed: Option<Snooze>,
        cx: &mut Context<Self>,
    ) {
        self.change(id, &Change::Snoozed(snoozed), cx);
    }

    fn open_title_menu(&mut self, id: ThreadId, position: Point<Pixels>, cx: &mut Context<Self>) {
        self.open_row_menu(id, position, cx);
        if let Some(menu) = &mut self.row_menu {
            menu.under_title = true;
        }
    }

    fn open_row_menu(&mut self, id: ThreadId, position: Point<Pixels>, cx: &mut Context<Self>) {
        if self.is_draft(&id, cx) {
            self.row_menu = Some(RowMenu {
                id,
                position,
                offers: Offers::Actions(vec![RowAction::Discard]),
                under_title: false,
            });
            cx.notify();
            return;
        }
        let Some(meta) = self.threads.iter().find(|meta| meta.id == id) else {
            return;
        };
        let families = self.families(cx);
        let activity = self.activity(&id, cx);
        let section = meta.section(families.now, families.is_running(&id, activity));
        let can_mark_unread = !activity.is_in_turn() && meta.can_mark_unread(families.now);
        let mut offered = RowAction::offered_in(section, can_mark_unread);
        if self.can_bring_back(&id) {
            offered.insert(offered.len() - 1, RowAction::BringBack);
        }
        self.row_menu = Some(RowMenu {
            id,
            position,
            offers: Offers::Actions(offered),
            under_title: false,
        });
        cx.notify();
    }

    fn open_snooze_menu(&mut self, id: ThreadId, position: Point<Pixels>, cx: &mut Context<Self>) {
        self.row_menu = Some(RowMenu {
            id,
            position,
            offers: Offers::Snoozes(snooze_choices(&jiff::ZonedDateTime::now())),
            under_title: false,
        });
        cx.notify();
    }

    fn pick_from_row_menu(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(RowMenu {
            id,
            position,
            offers,
            under_title,
        }) = self.row_menu.take()
        else {
            return;
        };
        match offers {
            Offers::Snoozes(choices) => {
                if let Some(choice) = choices.get(index) {
                    self.set_snoozed(&id, Some(choice.snooze), cx);
                }
            }
            Offers::Actions(actions) => match actions.get(index) {
                Some(RowAction::Complete) => self.set_completed(&id, true, cx),
                Some(RowAction::Reopen) => self.set_completed(&id, false, cx),
                Some(RowAction::Snooze) => {
                    self.open_snooze_menu(id, position, cx);
                    if let Some(menu) = &mut self.row_menu {
                        menu.under_title = under_title;
                    }
                }
                Some(RowAction::Wake) => self.set_snoozed(&id, None, cx),
                Some(RowAction::MarkUnread) => self.change(&id, &Change::Unread, cx),
                Some(RowAction::Rename) => self.ask_to_rename(id, window, cx),
                Some(RowAction::CopyLink) => self.copy_link(&id, cx),
                Some(RowAction::BringBack) => self.bring_back(&id, cx),
                Some(RowAction::Delete) => self.ask_to_delete(id, window, cx),
                Some(RowAction::Discard) => self.ask_to_discard(id, window, cx),
                None => {}
            },
        }
        cx.notify();
    }

    fn copy_link(&self, id: &ThreadId, cx: &mut Context<Self>) {
        if let Some(meta) = self.threads.iter().find(|meta| meta.id == *id) {
            let link = ChatRef::from(meta).link();
            cx.write_to_clipboard(ClipboardItem::new_string(link));
        }
    }

    fn worktree_of(&self, id: &ThreadId) -> Option<Worktree> {
        let meta = self.threads.iter().find(|meta| meta.id == *id)?;
        let worktree = meta.worktree.as_ref()?;
        let beside: Vec<ThreadMeta> = self
            .threads
            .iter()
            .filter(|other| other.machine == meta.machine)
            .cloned()
            .collect();
        let holder = worktree::holder(&worktree.path, &beside)?;
        (holder.id == *id).then(|| worktree.clone())
    }

    pub(crate) fn ask_to_delete(
        &mut self,
        id: ThreadId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let worktree = self.worktree_of(&id);
        if let Some(worktree) = worktree.clone() {
            let looked = self
                .fate_there(&id, cx)
                .unwrap_or_else(|| cx.background_spawn(async move { worktree.fate() }));
            let asked_about = id.clone();
            cx.spawn(async move |this, cx| {
                let fate = looked.await;
                this.update(cx, |this, cx| {
                    if let Some(Question::Delete {
                        chat,
                        worktree: Some(doomed),
                    }) = &mut this.asking
                        && *chat == asked_about
                    {
                        doomed.fate = Some(fate);
                        cx.notify();
                    }
                })
                .ok();
            })
            .detach();
        }
        let is_elsewhere = self.machine_of(&id).is_some();
        let question = Question::Delete {
            chat: id,
            worktree: worktree.map(|worktree| Doomed {
                is_there: is_elsewhere || worktree.is_there(),
                worktree,
                fate: None,
            }),
        };
        self.ask(question, window, cx);
    }

    pub(crate) fn ask_to_rename(
        &mut self,
        id: ThreadId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(meta) = self.threads.iter().find(|meta| meta.id == id) else {
            return;
        };
        let title = meta.title.clone();
        let name = cx.new(|cx| {
            let mut name = LineInput::new("Name", window, cx);
            name.set_text(&title, window, cx);
            name
        });
        let _submitted = cx.subscribe_in(
            &name,
            window,
            |this, _, event: &LineInputEvent, window, cx| {
                if let LineInputEvent::Submitted(_) = event {
                    this.confirm_question(window, cx);
                }
            },
        );
        self.asking = Some(Question::Rename {
            chat: id,
            name: name.clone(),
            _submitted,
        });
        name.update(cx, |name, cx| name.focus(window, cx));
        cx.notify();
    }

    fn ask(&mut self, question: Question, window: &mut Window, cx: &mut Context<Self>) {
        self.asking = Some(question);
        window.focus(&self.prompt_focus, cx);
        cx.notify();
    }

    fn cancel_question(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(Question::Bring(_)) = self.asking.take() {
            self.home.update(cx, |home, cx| home.given_up(cx));
        }
        self.focus_current(window, cx);
        cx.notify();
    }

    pub(crate) fn confirm_question(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(Question::Rename { name, .. }) = &self.asking
            && name.read(cx).text(cx).trim().is_empty()
        {
            return;
        }
        match self.asking.take() {
            Some(Question::Delete { chat, worktree }) => {
                let worktree = match worktree {
                    Some(doomed) => (!doomed.stays()).then_some(doomed.worktree),
                    None => self.worktree_of(&chat),
                };
                self.delete(chat, worktree, window, cx);
            }
            Some(Question::Edit { chat, item_id }) => {
                if let Some(open) = self.open.get(&chat) {
                    open.view
                        .update(cx, |view, cx| view.edit(&item_id, window, cx));
                }
                cx.notify();
            }
            Some(Question::Discard { draft }) => self.discard(&draft, window, cx),
            Some(Question::Bring(packing)) => {
                self.send_along(*packing, window, cx);
                self.focus_current(window, cx);
            }
            Some(Question::Rename { chat, name, .. }) => {
                let title = name.read(cx).text(cx);
                self.change(&chat, &Change::Renamed(title), cx);
                self.focus_current(window, cx);
                cx.notify();
            }
            None => {}
        }
    }

    pub(crate) fn keep_worktree(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(Question::Delete { chat, .. }) = self.asking.take() {
            self.delete(chat, None, window, cx);
        }
    }

    fn delete(
        &mut self,
        id: ThreadId,
        worktree: Option<Worktree>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.machine_of(&id).is_some() {
            self.delete_there(&id, worktree.is_some(), window, cx);
            self.focus_current(window, cx);
            return;
        }
        let title = self
            .threads
            .iter()
            .find(|meta| meta.id == id)
            .map(|meta| meta.title.clone())
            .unwrap_or_default();
        let receivers = (&self.desk(window, cx) as &dyn Office).reports_owed_by(&id);
        if let Some(tools) = &mut self.app_tools {
            tools.forget(&id);
        }
        let deleted = match self.open.remove(&id) {
            Some(open) => open.thread.update(cx, |thread, _| thread.delete()),
            None => self.store.delete(&id),
        };
        match deleted {
            Ok(()) => {
                self.threads.remove(&id);
                self.row_focus.remove(&id);
                self.close_tabs_of(&id, window, cx);
                self.remove_worktree(worktree, cx);
                let mut desk = self.desk(window, cx);
                office::forget_reports_to(&mut desk, &id);
                office::deliver_reports(&mut desk, receivers);
            }
            Err(error) => {
                self.problem = Some(format!("Could not delete \"{title}\": {error:#}").into());
            }
        }
        if self.hovered_row.as_ref() == Some(&id) {
            self.hovered_row = None;
        }
        match self.active.as_ref() == Some(&id) {
            true => self.new_chat(window, cx),
            false => self.focus_current(window, cx),
        }
        cx.notify();
    }

    #[cfg(test)]
    pub(crate) fn row_menu_offers(&self) -> Option<Vec<&'static str>> {
        Some(match &self.row_menu.as_ref()?.offers {
            Offers::Actions(actions) => actions.iter().map(|action| action.label()).collect(),
            Offers::Snoozes(choices) => choices.iter().map(|choice| choice.label).collect(),
        })
    }

    #[cfg(test)]
    pub(crate) fn asking_to_delete(&self) -> bool {
        matches!(self.asking, Some(Question::Delete { .. }))
    }

    #[cfg(test)]
    pub(crate) fn asking_to_rename(&self) -> bool {
        matches!(self.asking, Some(Question::Rename { .. }))
    }

    #[cfg(test)]
    pub(crate) fn fate_of_worktree(&self) -> Option<Fate> {
        match &self.asking {
            Some(Question::Delete { worktree, .. }) => worktree.as_ref()?.fate.clone(),
            _ => None,
        }
    }

    #[cfg(test)]
    pub(crate) fn problem(&self) -> Option<SharedString> {
        self.problem.clone()
    }

    #[cfg(test)]
    pub(crate) fn asking_to_edit(&self) -> bool {
        matches!(self.asking, Some(Question::Edit { .. }))
    }

    fn active_open_mut(&mut self) -> Option<&mut OpenThread> {
        self.open.get_mut(self.active.as_ref()?)
    }

    fn active_open(&self) -> Option<&OpenThread> {
        self.open.get(self.active.as_ref()?)
    }

    #[cfg(test)]
    pub(crate) fn active_thread(&self) -> Option<Entity<Thread>> {
        Some(self.active_open()?.thread.clone())
    }

    #[cfg(test)]
    pub(crate) fn active_view(&self) -> Option<Entity<ThreadView>> {
        Some(self.active_open()?.view.clone())
    }

    #[cfg(test)]
    pub(crate) fn settings(&self) -> Entity<SettingsView> {
        self.settings.clone()
    }

    #[cfg(test)]
    pub(crate) fn usage(&self) -> Entity<UsageView> {
        self.usage.clone()
    }

    #[cfg(test)]
    pub(crate) fn dialog(&self) -> Option<Dialog> {
        self.dialog.clone()
    }

    #[cfg(test)]
    pub(crate) fn home(&self) -> Entity<HomeView> {
        self.home.clone()
    }

    #[cfg(test)]
    pub(crate) fn threads(&self) -> &[ThreadMeta] {
        &self.threads
    }

    fn harness_name(&self, meta: &ThreadMeta) -> SharedString {
        let harnesses = self.harnesses_of(meta);
        match harnesses.and_then(|harnesses| harnesses.get(&meta.harness)) {
            Some(harness) => harness.name().to_owned().into(),
            None => meta.harness.to_string().into(),
        }
    }

    #[cfg(test)]
    pub(crate) fn section_titles(&self, cx: &App) -> [Vec<String>; 3] {
        let Sections {
            ready,
            running,
            completed,
            ..
        } = self.sections(&self.families(cx), cx);
        [ready, running, completed]
            .map(|metas| metas.into_iter().map(|meta| meta.title.clone()).collect())
    }

    #[cfg(test)]
    pub(crate) fn snoozed_titles(&self, cx: &App) -> Vec<String> {
        let snoozed = self.sections(&self.families(cx), cx).snoozed.into_iter();
        snoozed.map(|meta| meta.title.clone()).collect()
    }

    #[cfg(test)]
    pub(crate) fn running_titles_shown(&self, cx: &App) -> Vec<String> {
        let running = self.sections(&self.families(cx), cx).running;
        running[..self.running_shown(running.len())]
            .iter()
            .map(|meta| meta.title.clone())
            .collect()
    }

    fn running_shown(&self, count: usize) -> usize {
        match self.running_open {
            true => count,
            false => count.min(RUNNING_SHOWN_CLOSED),
        }
    }

    fn render_ready(
        &self,
        chats: &[&ThreadMeta],
        families: &Families,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let rows = self.render_rows(chats, families, window, cx);
        (!rows.is_empty()).then(|| {
            div()
                .min_h_0()
                .flex()
                .flex_col()
                .pt_2()
                .child(div().flex_none().px_2().child(section_heading("Ready")))
                .child(
                    div()
                        .id("ready-list")
                        .min_h_0()
                        .overflow_y_scroll()
                        .flex()
                        .flex_col()
                        .gap_0p5()
                        .px_2()
                        .pt_0p5()
                        .children(rows),
                )
        })
    }

    fn render_running(
        &self,
        chats: &[&ThreadMeta],
        families: &Families,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let heading = match chats.len() {
            0 => return None,
            1..=RUNNING_SHOWN_CLOSED => section_heading("Running")
                .child(SharedString::from(chats.len().to_string()))
                .into_any_element(),
            count => section_disclosure("Running", count, self.running_open)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.running_open = !this.running_open;
                    cx.notify();
                }))
                .into_any_element(),
        };
        let shown = &chats[..self.running_shown(chats.len())];
        let rows = self.render_rows(shown, families, window, cx);
        Some(pinned_section("running-list", heading, rows).max_h(relative(RUNNING_MAX_SHARE)))
    }

    fn render_put_away(
        &self,
        snoozed: &[&ThreadMeta],
        completed: &[&ThreadMeta],
        families: &Families,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let snoozed_heading = section_disclosure("Snoozed", snoozed.len(), self.snoozed_open)
            .on_click(cx.listener(|this, _, _, cx| {
                this.snoozed_open = !this.snoozed_open;
                cx.notify();
            }));
        let completed_heading =
            section_disclosure("Completed", completed.len(), self.completed_open).on_click(
                cx.listener(|this, _, _, cx| {
                    this.completed_open = !this.completed_open;
                    cx.notify();
                }),
            );
        let sections = [
            ("snoozed-list", snoozed_heading, snoozed, self.snoozed_open),
            (
                "completed-list",
                completed_heading,
                completed,
                self.completed_open,
            ),
        ]
        .into_iter()
        .filter(|(_, _, chats, _)| !chats.is_empty())
        .map(|(id, heading, chats, open)| {
            let rows = match open {
                true => self.render_rows(chats, families, window, cx),
                false => Vec::new(),
            };
            pinned_section(id, heading.into_any_element(), rows)
                .flex_shrink(1.)
                .min_h(px(PUT_AWAY_HEADING_HEIGHT))
        })
        .collect::<Vec<_>>();
        div()
            .flex_none()
            .max_h(relative(PUT_AWAY_MAX_SHARE))
            .flex()
            .flex_col()
            .children(sections)
    }

    fn row_status(&self, meta: &ThreadMeta, families: &Families, cx: &App) -> Option<RowStatus> {
        if self.is_offline(meta) {
            let label = "Not connected";
            return Some(RowStatus::new(label, theme::sidebar_muted()).briefly("Offline"));
        }
        let under = families.under(&meta.id);
        let glance = self.glance(&meta.id, cx);
        if let Some(open) = self.open.get(&meta.id) {
            let runtime = open.thread.read(cx).state();
            if let Some(preparing) = runtime.preparing() {
                return Some(
                    RowStatus::new(
                        thread_view::preparing_label(preparing),
                        theme::sidebar_muted(),
                    )
                    .briefly("Starting\u{2026}"),
                );
            }
        }
        if glance.activity == Activity::Asking {
            return Some(
                RowStatus::new("Needs your answer", theme::sidebar_accent()).briefly(ASKS),
            );
        }
        if glance.activity == Activity::Working && !under.is_asking() {
            return Some(RowStatus::new(thread_view::DIVING, theme::sidebar_muted()).working());
        }
        if let Some(status) = under.status() {
            return Some(status);
        }
        let unseen = meta.unseen.map(|unseen| match unseen {
            Unseen::Reply => RowStatus::new("New reply", theme::sidebar_success()),
            Unseen::Failure => RowStatus::new("Failed", theme::sidebar_danger()),
            Unseen::Marked => RowStatus::new("Unread", theme::sidebar_accent()),
        });
        let woke = meta
            .woke_at(families.now)
            .map(|_| RowStatus::new("Woke up", theme::sidebar_accent()));
        unseen.or(woke).or_else(|| {
            let has_background = under.has_background() || glance.activity == Activity::Background;
            has_background.then(|| {
                RowStatus::new("Running in background", theme::sidebar_muted())
                    .briefly("In background")
            })
        })
    }

    fn harness_badge(&self, meta: &ThreadMeta) -> gpui::AnyElement {
        match ui::harness_logo(meta.harness.as_str()) {
            Some(logo) => logo.size(px(theme::SMALL_ICON_SIZE)).into_any_element(),
            None => div()
                .flex_none()
                .text_size(px(theme::SMALL_SIZE))
                .text_color(theme::sidebar_muted())
                .child(self.harness_name(meta))
                .into_any_element(),
        }
    }

    #[expect(
        clippy::disallowed_methods,
        reason = "the field inside is the control, and this widens where a press reaches it"
    )]
    fn render_search_field(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let focused = self.search_input.read(cx).is_focused(window, cx);
        let in_use = focused || self.search.is_some();
        div()
            .id("search-chats")
            .group(SEARCH_CHATS)
            .h(px(SEARCH_FIELD_HEIGHT))
            .flex()
            .items_center()
            .gap_2()
            .pl(px(11.))
            .pr_1()
            .rounded(px(theme::CONTROL_RADIUS))
            .border_1()
            .border_color(match (focused, in_use) {
                (true, _) => theme::accent(),
                (false, true) => theme::border(),
                (false, false) => gpui::transparent_black().into(),
            })
            .when(in_use, |field| field.bg(theme::surface()))
            .when(!in_use, |field| {
                field.hover(|style| style.bg(theme::hover()))
            })
            .cursor_text()
            .text_size(px(theme::LABEL_SIZE))
            .on_any_mouse_down(|_, window, _| window.prevent_default())
            .on_mouse_down_out(cx.listener(|this, event: &MouseDownEvent, window, cx| {
                this.pressed_beside_search(event.position, window, cx)
            }))
            .on_click(cx.listener(|this, _, window, cx| {
                if !this.search_input.read(cx).is_focused(window, cx) {
                    this.focus_search(window, cx);
                }
            }))
            .child(icon(Icon::Search).text_color(theme::sidebar_muted()))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .ml(px(-ui::LINE_INPUT_PADDING))
                    .child(self.search_input.clone()),
            )
            .when(!in_use, |field| {
                field.children(
                    shortcut_on_hover(SEARCH_CHATS, &crate::SearchChats, window)
                        .map(|hint| hint.mr(px(7.))),
                )
            })
            .when(self.search.is_some(), |field| {
                field.child(
                    small_icon_button("clear-search", Icon::Close, "Clear search")
                        .on_sidebar()
                        .on_click(cx.listener(|this, _, window, cx| {
                            cx.stop_propagation();
                            this.clear_search(window, cx);
                            this.focus_current(window, cx);
                        })),
                )
            })
    }

    fn render_found(
        &self,
        search: &Search,
        families: &Families,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let matches = self.matches(search);
        let cursor = self
            .search_input
            .read(cx)
            .is_focused(window, cx)
            .then(|| search.cursor.min(matches.len().saturating_sub(1)));
        let mut rows: Vec<AnyElement> = Vec::new();
        let mut index = 0;
        for (heading, group) in [
            (None, &matches.open),
            (Some("Snoozed"), &matches.snoozed),
            (Some("Completed"), &matches.completed),
        ] {
            if !group.is_empty() {
                rows.extend(heading.map(|heading| search_note(heading).into_any_element()));
            }
            for found in group {
                let under_cursor = cursor == Some(index);
                rows.push(
                    self.render_thread_row(
                        found.meta,
                        families,
                        found.excerpt,
                        under_cursor,
                        window,
                        cx,
                    )
                    .into_any_element(),
                );
                index += 1;
            }
        }
        if matches.is_empty() && search.reading.is_none() {
            rows.push(search_note("No chats found").into_any_element());
        }
        div()
            .id("search-results")
            .track_scroll(&self.search_scroll)
            .children(rows)
    }

    fn sidebar_panel(&self, top_bar: Div, window: &Window, cx: &mut Context<Self>) -> Div {
        let new_chat =
            quiet_icon_button_in(theme::sidebar_muted(), "new-chat", Icon::Plus, "New chat")
                .on_sidebar()
                .group(NEW_CHAT)
                .children(shortcut_on_hover(NEW_CHAT, &crate::NewChat, window))
                .on_click(cx.listener(|this, _, window, cx| this.new_chat(window, cx)));
        let settings = icon_button_in(
            theme::sidebar_muted(),
            "settings",
            Icon::Settings,
            "Settings",
        )
        .on_sidebar()
        .on_click(cx.listener(|this, _, window, cx| this.open_settings(window, cx)));

        let usage = self.usage.read(cx).has_reports().then(|| {
            icon_button_in(theme::sidebar_muted(), "usage", Icon::Gauge, "Usage")
                .on_sidebar()
                .on_click(cx.listener(|this, _, window, cx| this.open_usage(window, cx)))
        });

        let quran = icon_button_in(theme::sidebar_muted(), "quran", Icon::Book, "Quran")
            .hint_with_shortcut("Quran", crate::ToggleQuran)
            .on_sidebar()
            .on_click(cx.listener(|this, _, window, cx| this.toggle_quran(window, cx)));

        let updates = self.updates.read(cx).has_offers().then(|| {
            icon_button_in(theme::sidebar_muted(), "updates", Icon::Download, "Updates")
                .on_sidebar()
                .on_click(cx.listener(|this, _, window, cx| this.open_updates(window, cx)))
        });

        let families = self.families(cx);
        let Sections {
            ready,
            running,
            snoozed,
            completed,
        } = self.sections(&families, cx);
        let list = match &self.search {
            Some(search) => self
                .render_found(search, &families, window, cx)
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .gap_0p5()
                .px_2()
                .py_2()
                .into_any_element(),
            None => div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .pb_2()
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .flex()
                        .flex_col()
                        .children(self.render_drafts(families.now, window, cx))
                        .children(self.render_ready(&ready, &families, window, cx)),
                )
                .children(self.render_running(&running, &families, window, cx))
                .into_any_element(),
        };
        let put_away = match self.search {
            Some(_) => None,
            None => Some(self.render_put_away(&snoozed, &completed, &families, window, cx)),
        };

        div()
            .flex()
            .flex_col()
            .overflow_hidden()
            .on_mouse_down(MouseButton::Left, ui::move_window_by_empty_space)
            .child(top_bar)
            .child(
                div()
                    .flex_none()
                    .flex()
                    .flex_col()
                    .gap_0p5()
                    .px_2()
                    .pb_2()
                    .child(new_chat)
                    .child(self.render_search_field(window, cx)),
            )
            .child(div().flex_none().mx_2().h_px().bg(theme::border()))
            .child(list)
            .children(put_away)
            .child(
                div()
                    .flex_none()
                    .flex()
                    .gap_2()
                    .px_4()
                    .py_2()
                    .child(settings)
                    .children(usage)
                    .child(quran)
                    .children(updates),
            )
    }

    fn is_at_hand(&self, id: &ThreadId, window: &Window, cx: &App) -> bool {
        let focus = self.row_focus.get(id);
        let has_keyboard = focus.is_some_and(|focus| focus.contains_focused(window, cx));
        has_keyboard || self.hovered_row.as_ref() == Some(id)
    }

    fn row_frame(
        &self,
        id: &ThreadId,
        under_cursor: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let is_active = self.active.as_ref() == Some(id) || self.is_open_draft(id, cx);
        div()
            .id(ElementId::Name(format!("thread-{id}").into()))
            .when_some(self.row_focus.get(id), |row, focus| row.track_focus(focus))
            .relative()
            .rounded(px(theme::CONTROL_RADIUS))
            .when(is_active, |row| row.bg(theme::selected()))
            .when(!is_active, |row| {
                row.when(under_cursor, |row| row.bg(theme::hover()))
                    .hover(|style| style.bg(theme::hover()))
            })
            .on_hover({
                let id = id.clone();
                cx.listener(move |this, hovered: &bool, _, cx| {
                    match *hovered {
                        true => this.hovered_row = Some(id.clone()),
                        false if this.hovered_row.as_ref() == Some(&id) => this.hovered_row = None,
                        false => return,
                    }
                    cx.notify();
                })
            })
            .on_mouse_down(MouseButton::Right, {
                let id = id.clone();
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.open_row_menu(id.clone(), event.position, cx);
                })
            })
    }

    fn render_thread_row(
        &self,
        meta: &ThreadMeta,
        families: &Families,
        excerpt: Option<&Excerpt>,
        under_cursor: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let id = meta.id.clone();
        let found_item = excerpt.map(|excerpt| excerpt.item_id.clone());
        let now = families.now;
        let is_active = self.active.as_ref() == Some(&meta.id);
        let at_hand = self.is_at_hand(&meta.id, window, cx);
        let status = match excerpt {
            Some(_) => None,
            None => self.row_status(meta, families, cx),
        };
        let is_running = families.is_running(&id, self.activity(&id, cx));
        let section = meta.section(now, is_running);
        let time = match (section, meta.snoozed) {
            (Section::Snoozed, Some(snooze)) => snooze.wake_label(now),
            _ => Some(age_label(meta.in_status_since(now), now)),
        };
        let told = match excerpt {
            Some(excerpt) => Some(excerpt.text.clone()),
            None => status.as_ref().map(|status| status.label.to_string()),
        };
        let name = [
            Some(meta.title.clone()),
            told,
            time.clone(),
            Some(self.harness_name(meta).to_string()),
            meta.machine.as_ref().map(|name| format!("on {name}")),
        ];
        let name: Vec<String> = name.into_iter().flatten().collect();
        let corner = match section {
            Section::Ready | Section::Running if at_hand => {
                let (snoozed, completed) = (id.clone(), id.clone());
                div()
                    .flex_none()
                    .flex()
                    .child(row_button("snooze", Icon::Clock, "Snooze", false).on_click(
                        cx.listener(move |this, event: &ClickEvent, _, cx| {
                            cx.stop_propagation();
                            this.open_snooze_menu(snoozed.clone(), event.position(), cx);
                        }),
                    ))
                    .child(
                        row_button("complete", Icon::Check, "Complete", true).on_click(
                            cx.listener(move |this, _: &ClickEvent, _, cx| {
                                cx.stop_propagation();
                                this.set_completed(&completed, true, cx);
                            }),
                        ),
                    )
                    .into_any_element()
            }
            Section::Snoozed if at_hand => {
                let id = id.clone();
                row_button("wake", Icon::Clock, "Wake", true)
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        cx.stop_propagation();
                        this.set_snoozed(&id, None, cx);
                    }))
                    .into_any_element()
            }
            _ => div()
                .flex_none()
                .text_size(px(theme::SMALL_SIZE))
                .text_color(theme::sidebar_muted())
                .children(time)
                .into_any_element(),
        };
        let open = {
            let id = id.clone();
            control("open-chat", Role::Button, name.join(", "))
                .on_sidebar()
                .aria_selected(is_active)
                .covering()
                .rounded(px(theme::CONTROL_RADIUS))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.open_at(id.clone(), found_item.clone(), window, cx)
                }))
        };
        self.row_frame(&id, under_cursor, cx)
            .px_3()
            .py_2()
            .child(open)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        ui::title_text(meta.title.clone())
                            .flex_1()
                            .text_size(px(theme::LABEL_SIZE)),
                    )
                    .child(corner),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .h_5()
                    .text_size(px(theme::SMALL_SIZE))
                    .children(status.map(|status| {
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .text_color(status.color)
                            .when(status.working, |line| {
                                line.child(ui::working(px(12.), status.color))
                            })
                            .child(status.label)
                    }))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(theme::sidebar_muted())
                            .children(excerpt.map(excerpt_text)),
                    )
                    .children(meta.machine.clone().map(|name| {
                        div()
                            .flex_none()
                            .max_w(px(MACHINE_MAX_WIDTH))
                            .truncate()
                            .text_color(theme::sidebar_muted())
                            .child(SharedString::from(name))
                    }))
                    .child(self.harness_badge(meta)),
            )
            .when(under_cursor, |row| {
                row.child(
                    div()
                        .absolute()
                        .inset_0()
                        .rounded(px(theme::CONTROL_RADIUS))
                        .border_1()
                        .border_color(theme::sidebar_accent()),
                )
            })
    }

    fn render_row_menu(&self, window: &Window, cx: &mut Context<Self>) -> Option<Div> {
        let RowMenu {
            position, offers, ..
        } = self.row_menu.clone()?;
        let (name, title, choices) = match offers {
            Offers::Actions(actions) => {
                let choices = actions
                    .iter()
                    .map(|action| Choice::new(action.label()).danger(action.is_risky()));
                ("Chat", None, choices.collect())
            }
            Offers::Snoozes(snoozes) => {
                let choices = snoozes.into_iter().map(|offered| {
                    let choice = Choice::new(offered.label);
                    match offered.when {
                        Some(when) => choice.description(when),
                        None => choice,
                    }
                });
                ("Snooze", Some("Snooze"), choices.collect())
            }
        };
        let list = menu(
            name,
            title,
            choices,
            cx.listener(|this, index: &usize, window, cx| {
                this.pick_from_row_menu(*index, window, cx)
            }),
        );
        Some(popup(
            Placement::Pointer(position),
            list,
            window,
            cx.listener(|this, _, _, cx| {
                this.row_menu = None;
                cx.notify();
            }),
        ))
    }

    fn render_question(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let doomed = match self.asking.as_ref()? {
            Question::Delete { worktree, .. } => worktree.as_ref(),
            Question::Edit { .. }
            | Question::Discard { .. }
            | Question::Rename { .. }
            | Question::Bring(_) => None,
        };
        let packing = match self.asking.as_ref()? {
            Question::Bring(packing) => Some(packing),
            _ => None,
        };
        let name = match self.asking.as_ref()? {
            Question::Rename { name, .. } => Some(name.clone()),
            _ => None,
        };
        let mut leaves_subagents = false;
        let mut has_attachments = false;
        let mut own_folder = None;
        let (question, consequence, action) = match self.asking.as_ref()? {
            Question::Delete { chat, .. } => {
                leaves_subagents = delegation::subagents_of(chat, &self.threads)
                    .next()
                    .is_some();
                let meta = self.threads.iter().find(|meta| meta.id == *chat)?;
                let place = meta.machine.as_deref().unwrap_or("this Mac");
                own_folder = meta.own_folder.then(|| {
                    let folder = match meta.machine {
                        Some(_) => meta.working_dir.display().to_string(),
                        None => paths::abbreviate_home(&meta.working_dir),
                    };
                    format!("Its folder, {folder}, goes too only if it is empty.")
                });
                (
                    format!("Delete \u{201c}{}\u{201d}?", meta.title),
                    format!(
                        "The chat and everything in it are removed from {place}. This cannot be \
                         undone."
                    ),
                    "Delete",
                )
            }
            Question::Edit { .. } => (
                "Edit this message?".to_owned(),
                "It goes back to the composer, and the chat forgets it and everything after it. \
                 Files that were changed stay as they are."
                    .to_owned(),
                "Edit",
            ),
            Question::Discard { draft } => {
                has_attachments = self
                    .home
                    .read(cx)
                    .listed_drafts()
                    .any(|unsent| unsent.id == *draft && unsent.attachments() > 0);
                (
                    "Discard this draft?".to_owned(),
                    "What you wrote is removed from this Mac. This cannot be undone.".to_owned(),
                    "Discard",
                )
            }
            Question::Bring(packing) => (packing.question(), packing.consequence(), "Send"),
            Question::Rename { .. } => ("Rename this chat".to_owned(), String::new(), "Rename"),
        };
        let question = SharedString::from(question);
        let explained = [
            (!consequence.is_empty()).then_some(consequence),
            leaves_subagents.then(|| SUBAGENTS_STAY.to_owned()),
            has_attachments.then(|| ATTACHED_FILES_STAY.to_owned()),
            own_folder,
            doomed.and_then(Doomed::consequence),
        ];
        let about_files = packing.map(|packing| packing.more()).unwrap_or_default();
        let explained: Vec<String> = explained.into_iter().flatten().chain(about_files).collect();
        let description = explained.join(" ");
        let role = match name {
            Some(_) => Role::Dialog,
            None => Role::AlertDialog,
        };
        let confirm = match name.is_some() || packing.is_some() {
            true => button("confirm-question", action),
            false => danger_button("confirm-question", action),
        };
        let panel = div()
            .w(px(PROMPT_WIDTH))
            .flex()
            .flex_col()
            .gap_2()
            .p_6()
            .rounded(px(theme::PANEL_RADIUS))
            .border_1()
            .border_color(theme::border())
            .bg(theme::background())
            .shadow_lg()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .font_weight(FontWeight::MEDIUM)
                    .child(question.clone()),
            )
            .children(
                explained
                    .into_iter()
                    .map(|consequence| div().text_color(theme::muted()).child(consequence)),
            )
            .children(packing.map(|packing| self.render_packing(packing, cx)))
            .children(name.map(|name| {
                div()
                    .h(px(32.))
                    .flex()
                    .items_center()
                    .rounded(px(theme::CONTROL_RADIUS))
                    .border_1()
                    .border_color(ui::field_border(name.read(cx).is_focused(window, cx)))
                    .bg(theme::surface())
                    .child(name)
            }))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .pt_2()
                    .child(button("cancel-question", "Cancel").on_click(
                        cx.listener(|this, _, window, cx| this.cancel_question(window, cx)),
                    ))
                    .children(doomed.filter(|doomed| doomed.may_be_kept()).map(|_| {
                        button("keep-worktree", "Keep worktree").on_click(
                            cx.listener(|this, _, window, cx| this.keep_worktree(window, cx)),
                        )
                    }))
                    .child(confirm.on_click(
                        cx.listener(|this, _, window, cx| this.confirm_question(window, cx)),
                    )),
            );
        let cancel = cx.listener(|this, _: &(), window, cx| this.cancel_question(window, cx));
        let dialog = div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(theme::scrim())
            .text_size(px(theme::TEXT_SIZE))
            .text_color(theme::text())
            .occlude()
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                match event.keystroke.key.as_str() {
                    "escape" => this.cancel_question(window, cx),
                    "enter" if this.prompt_focus.is_focused(window) => {
                        this.confirm_question(window, cx)
                    }
                    _ => {}
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| this.cancel_question(window, cx)),
            )
            .child(ui::title_bar_over_dialog(move |window, cx| {
                cancel(&(), window, cx)
            }))
            .child(panel);
        let dialog = ui::keep_focus(
            "question",
            role,
            question,
            &self.prompt_focus,
            false,
            dialog,
        );
        Some(
            dialog
                .when(!description.is_empty(), |dialog| {
                    dialog.aria_description(description)
                })
                .into_any_element(),
        )
    }

    fn sidebar_title(&self, top_bar: Div) -> Div {
        top_bar
            .gap_2()
            .font_weight(FontWeight::MEDIUM)
            .child(ui::mark().text_color(theme::text()))
            .child("Polar Code")
    }

    fn render_sidebar(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let width =
            sidebar_width_within(self.sidebar_width, f32::from(window.viewport_size().width));
        let resize_handle = div()
            .id("sidebar-resize")
            .group("sidebar-resize")
            .absolute()
            .top_0()
            .bottom_0()
            .right_0()
            .w(px(RESIZE_HANDLE_WIDTH))
            .cursor_col_resize()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    match event.click_count {
                        2 => this.reset_width(Edge::Sidebar, cx),
                        _ => {
                            this.resizing = Some(Edge::Sidebar);
                            cx.notify();
                        }
                    }
                }),
            )
            .child(
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .right_0()
                    .w(px(2.))
                    .when(self.resizing == Some(Edge::Sidebar), |line| {
                        line.bg(theme::muted())
                    })
                    .group_hover("sidebar-resize", |line| line.bg(theme::muted())),
            );

        let glass = self.glass_shown();
        let inset = match glass {
            Some(_) => px(glass::INSET),
            None => px(0.),
        };
        let top_bar =
            self.sidebar_title(ui::title_row().pl(ui::after_sidebar_toggle(window) - inset));
        let panel = self
            .sidebar_panel(top_bar, window, cx)
            .relative()
            .size_full();
        let sidebar = div().relative().w(px(width)).h_full().flex_none();
        match glass {
            Some(glass) => sidebar
                .child(glass.backdrop())
                .child(panel.occlude().px(inset).pb(inset)),
            None => sidebar
                .bg(theme::sidebar())
                .border_r_1()
                .border_color(theme::border())
                .child(panel),
        }
        .child(resize_handle)
    }

    fn glass_shown(&self) -> Option<&Glass> {
        self.glass
            .as_ref()
            .filter(|glass| !self.sidebar_hidden && glass.is_allowed())
    }

    fn render_peek(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let leaving = match self.peek {
            Peek::Closed => return None,
            Peek::Open => false,
            Peek::Leaving => true,
        };
        let width =
            sidebar_width_within(self.sidebar_width, f32::from(window.viewport_size().width));
        let travel = width + PEEK_INSET + PEEK_SHADOW;
        let top_bar = self.sidebar_title(
            ui::title_row()
                .h(px(ui::TITLE_BAR_HEIGHT - 2. * PEEK_INSET))
                .pl(ui::after_sidebar_toggle(window) - px(PEEK_INSET)),
        );
        let card = self
            .sidebar_panel(top_bar, window, cx)
            .id("sidebar-peek")
            .absolute()
            .top(px(PEEK_INSET))
            .bottom(px(PEEK_INSET))
            .left(px(PEEK_INSET))
            .w(px(width))
            .rounded(px(theme::PANEL_RADIUS))
            .border_1()
            .border_color(theme::border())
            .bg(theme::sidebar())
            .shadow_lg()
            .occlude();
        let card = match leaving {
            false => card
                .with_animation(
                    ("peek-open", self.peek_epoch),
                    Animation::new(PEEK_SHOW).with_easing(spring_out),
                    move |card, shown| card.left(px(PEEK_INSET - (1. - shown) * travel)),
                )
                .into_any_element(),
            true => card
                .with_animation(
                    ("peek-close", self.peek_epoch),
                    Animation::new(PEEK_HIDE).with_easing(ease_in_out),
                    move |card, gone| card.left(px(PEEK_INSET - gone * travel)),
                )
                .into_any_element(),
        };
        Some(card)
    }

    fn render_pointer_watch(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let workspace = cx.entity().downgrade();
        canvas(
            |_, _, _| (),
            move |_, (), window, _| {
                window.on_mouse_event({
                    let workspace = workspace.clone();
                    move |event: &MouseMoveEvent, phase, window, cx| {
                        if phase != DispatchPhase::Capture {
                            return;
                        }
                        workspace
                            .update(cx, |this, cx| this.pointer_moved(event, window, cx))
                            .ok();
                    }
                });
                window.on_mouse_event(move |event: &MouseExitEvent, phase, window, cx| {
                    if phase != DispatchPhase::Capture {
                        return;
                    }
                    workspace
                        .update(cx, |this, cx| this.pointer_left_window(event, window, cx))
                        .ok();
                });
            },
        )
        .absolute()
        .size_full()
    }

    fn beside_chat(&self) -> Option<AnyElement> {
        match &self.quran {
            Some(_) if self.quran_is_large() => {
                Some(div().size_full().bg(theme::background()).into_any_element())
            }
            Some((quran, _)) if self.quran_open => Some(quran.clone().into_any_element()),
            _ => self
                .active_open()
                .filter(|open| open.panel_open)
                .map(|open| open.panel.clone().into_any_element()),
        }
    }

    fn width_beside_sidebar(&self, window: &Window) -> f32 {
        let window_width = f32::from(window.viewport_size().width);
        match self.sidebar_hidden {
            true => window_width,
            false => window_width - sidebar_width_within(self.sidebar_width, window_width),
        }
    }

    fn shown_panel_width(&self, window: &Window) -> f32 {
        panel_width_within(self.panel_width, self.width_beside_sidebar(window))
    }

    fn render_panel(&self, content: AnyElement, window: &Window, cx: &mut Context<Self>) -> Div {
        if self.panel_fills_window() {
            return div().flex_1().min_w_0().h_full().child(content);
        }
        let resizing = self.resizing == Some(Edge::Panel);
        let resize_handle = div()
            .id("panel-resize")
            .group("panel-resize")
            .absolute()
            .top_0()
            .bottom_0()
            .left_0()
            .w(px(RESIZE_HANDLE_WIDTH))
            .cursor_col_resize()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    match event.click_count {
                        2 => this.reset_width(Edge::Panel, cx),
                        _ => {
                            this.resizing = Some(Edge::Panel);
                            cx.notify();
                        }
                    }
                }),
            )
            .child(
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left_0()
                    .w(px(2.))
                    .when(resizing, |line| line.bg(theme::muted()))
                    .group_hover("panel-resize", |line| line.bg(theme::muted())),
            );
        div()
            .relative()
            .flex_none()
            .w(px(self.shown_panel_width(window)))
            .h_full()
            .border_l_1()
            .border_color(theme::border())
            .child(content)
            .child(resize_handle)
    }

    fn render_panel_toggle(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let inset = (ui::TITLE_BAR_HEIGHT - ui::ICON_BUTTON_SIZE) / 2.;
        let name = match self.active_open().is_some_and(|open| open.panel_open) {
            true => "Hide panel",
            false => "Show panel",
        };
        div().absolute().top(px(inset)).right(px(inset)).child(
            icon_button("toggle-panel", Icon::Panel, name)
                .hint_with_shortcut(name, crate::TogglePanel)
                .occlude()
                .on_click(cx.listener(|this, _, window, cx| this.toggle_panel(window, cx))),
        )
    }

    fn render_sidebar_toggle(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let name = match self.sidebar_hidden {
            true => "Show sidebar",
            false => "Hide sidebar",
        };
        div()
            .absolute()
            .top(px((ui::TITLE_BAR_HEIGHT - ui::ICON_BUTTON_SIZE) / 2.))
            .left(ui::sidebar_toggle_left(window))
            .child(
                icon_button_in(
                    theme::sidebar_muted(),
                    "toggle-sidebar",
                    Icon::Sidebar,
                    name,
                )
                .hint_with_shortcut(name, crate::ToggleSidebar)
                .on_sidebar()
                .occlude()
                .on_click(cx.listener(|this, _, _, cx| this.toggle_sidebar(cx))),
            )
    }

    fn render_resizing(&self, edge: Edge, cx: &mut Context<Self>) -> impl IntoElement {
        let workspace = cx.entity().downgrade();
        let follow = canvas(
            |_, _, _| (),
            move |_, (), window, _| {
                window.on_mouse_event({
                    let workspace = workspace.clone();
                    move |event: &MouseMoveEvent, phase, window, cx| {
                        if phase != DispatchPhase::Capture {
                            return;
                        }
                        let x = f32::from(event.position.x);
                        let window_width = f32::from(window.viewport_size().width);
                        workspace
                            .update(cx, |this, cx| match event.pressed_button {
                                Some(MouseButton::Left) => this.resize(edge, x, window_width, cx),
                                _ => this.finish_resizing(cx),
                            })
                            .ok();
                    }
                });
                window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
                    if phase == DispatchPhase::Capture && event.button == MouseButton::Left {
                        let x = f32::from(event.position.x);
                        let window_width = f32::from(window.viewport_size().width);
                        workspace
                            .update(cx, |this, cx| {
                                this.resize(edge, x, window_width, cx);
                                this.finish_resizing(cx);
                            })
                            .ok();
                    }
                });
            },
        )
        .size_full();
        div()
            .absolute()
            .inset_0()
            .cursor_col_resize()
            .occlude()
            .child(follow)
    }
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.follow_search_focus(window, cx);
        self.follow_rows(cx);
        self.known_chats
            .update(cx, |known, _| known.refresh(&self.threads));
        self.follow_beside(window, cx);
        let on_glass = self.glass_shown().is_some();
        theme::set_sidebar_on_glass(on_glass);
        let quran_is_large = self.quran_is_large();
        if let Some((quran, _)) = &self.quran {
            quran.update(cx, |quran, _| quran.set_large(quran_is_large));
        }
        let panel = self
            .beside_chat()
            .map(|content| self.render_panel(content, window, cx));
        let fills_window = self.panel_fills_window();
        let beside_page = match panel {
            Some(_) if fills_window => self.width_beside_sidebar(window),
            Some(_) => self.shown_panel_width(window),
            None => 0.,
        };
        let page_width = self.width_beside_sidebar(window) - beside_page;
        let main = div().relative().flex_1().min_w_0().h_full();
        if let Some(beside) = self.view_beside(cx) {
            let family = self.family_of(&beside.read(cx).chat(cx), cx);
            beside.update(cx, |view, _| {
                view.set_beside(true);
                view.set_page_width(beside_page - PANEL_BORDER);
                view.set_family(family);
            });
        }
        let shown = self.active_open();
        let main = match shown.map(|open| (open.view.clone(), open.panel.clone())) {
            Some((view, panel)) => {
                let family = self.active.as_ref().map(|id| self.family_of(id, cx));
                let family = family.unwrap_or_default();
                let starts_at_edge = self.sidebar_hidden;
                panel.update(cx, |panel, _| {
                    panel.set_family(family.clone());
                    panel.set_place(fills_window, starts_at_edge);
                });
                let menu_open = self.row_menu.as_ref().is_some_and(|menu| menu.under_title);
                view.update(cx, |view, _| {
                    view.set_beside(false);
                    view.set_page_width(page_width);
                    view.set_family(family);
                    view.set_menu_open(menu_open);
                });
                main.child(view)
            }
            None => main
                .child(self.home.clone())
                .child(title_bar().absolute().top_0().left_0().right_0()),
        };
        let has_toggle = self.quran_open || self.active_open().is_some();

        div()
            .relative()
            .size_full()
            .on_mouse_down(
                MouseButton::Navigate(NavigationDirection::Back),
                cx.listener(|this, _, window, cx| this.go(Direction::Back, window, cx)),
            )
            .on_mouse_down(
                MouseButton::Navigate(NavigationDirection::Forward),
                cx.listener(|this, _, window, cx| this.go(Direction::Forward, window, cx)),
            )
            .flex()
            .flex_col()
            .when(!on_glass, |root| root.bg(theme::background()))
            .text_color(theme::text())
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .when(!self.sidebar_hidden, |row| {
                        row.child(self.render_sidebar(window, cx))
                    })
                    .when(!fills_window, |row| row.child(main))
                    .children(panel),
            )
            .children(self.render_notice(cx))
            .children(self.problem.clone().map(problem_banner))
            .when(self.sidebar_hidden, |root| {
                root.child(self.render_pointer_watch(cx))
                    .children(self.render_peek(window, cx))
            })
            .child(self.render_sidebar_toggle(window, cx))
            .when(has_toggle, |root| root.child(self.render_panel_toggle(cx)))
            .children(self.resizing.map(|edge| self.render_resizing(edge, cx)))
            .children(self.dialog.clone().and_then(|dialog| match dialog {
                Dialog::Settings => Some(self.settings.clone().into_any_element()),
                Dialog::Usage => Some(self.usage.clone().into_any_element()),
                Dialog::Updates => Some(self.updates.clone().into_any_element()),
                Dialog::AddMachine => {
                    let adding = self.adding_machine.as_ref()?;
                    Some(adding.view.clone().into_any_element())
                }
                Dialog::Quran => self.render_large_quran(cx),
                Dialog::Image(image) => Some(self.render_full_image(image, window, cx)),
            }))
            .children(self.render_row_menu(window, cx))
            .children(self.render_question(window, cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_peek_springs_out_and_settles_exactly() {
        assert_eq!(spring_out(0.), 0.);
        assert!((spring_out(1.) - 1.).abs() < 1e-6);
        assert!((spring_out(0.2) - 0.5).abs() < 0.05, "{}", spring_out(0.2));
        let steps: Vec<f32> = (0..=20).map(|step| spring_out(step as f32 / 20.)).collect();
        assert!(steps.windows(2).all(|pair| pair[0] <= pair[1]));
    }

    #[test]
    fn the_panel_keeps_within_its_limits_and_leaves_room_for_the_chat() {
        assert_eq!(panel_width_within(480., 1400.), 480.);
        assert_eq!(panel_width_within(100., 1400.), PANEL_MIN_WIDTH);
        assert_eq!(panel_width_within(1200., 2400.), PANEL_MAX_WIDTH);
        assert_eq!(panel_width_within(480., 840.), 840. - MAIN_MIN_WIDTH);
        assert_eq!(
            panel_width_within(480., 500.),
            PANEL_MIN_WIDTH,
            "a narrow window still gets the narrowest panel"
        );
    }

    #[test]
    fn the_sidebar_keeps_within_its_limits_and_leaves_room_for_the_chat() {
        assert_eq!(sidebar_width_within(260., 1100.), 260.);
        assert_eq!(sidebar_width_within(50., 1100.), SIDEBAR_MIN_WIDTH);
        assert_eq!(sidebar_width_within(900., 1600.), SIDEBAR_MAX_WIDTH);
        assert_eq!(sidebar_width_within(400., 700.), 700. - MAIN_MIN_WIDTH);
        assert_eq!(
            sidebar_width_within(400., 300.),
            SIDEBAR_MIN_WIDTH,
            "a tiny window still gets the narrowest sidebar"
        );
    }
}
