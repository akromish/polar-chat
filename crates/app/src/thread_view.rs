use std::cell::Cell;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::Path;
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    AnyElement, App, Bounds, ClickEvent, ClipboardItem, Context, Div, Entity, EventEmitter,
    FontWeight, Pixels, Point, Rgba, Role, SharedString, Stateful, Subscription, Task, Window,
    canvas, div, list, point, prelude::*, px, relative,
};
use polar_core::{
    Activity, Answer, Attachment, ChatState, Choice, CodingScores, DEFAULT_TITLE, Decision,
    FileChange, FileLink, FollowUp, Group, HarnessId, Headline, Image, Item, ItemKind, Layout,
    Message, ModelPick, Moment, Now, Origin, PermissionMode, Place, PlanStep, Preparing, Queued,
    Request, RequestKind, Response, ThreadId, ThreadMeta, ToolStatus, Turn, duration_label, paths,
};
use polar_engine::{ModelLists, Taken};

use crate::chat_menu::KnownChats;
use crate::composer;
use crate::dictation::Dictation;
use crate::family::{self, Family};
use crate::known_scores::KnownScores;
use crate::message_input::{MessageInput, MessageInputEvent};
use crate::model_menu::{Change, ModelMenuEvent, ModelPicker, Offer, RailItem};
use crate::panel::{self, Kind};
use crate::plan_card::plan_card;
use crate::search_menu::Searched;
use crate::theme;
use crate::thread::{NOT_CONNECTED, Thread, ThreadEvent};
use crate::ui::{
    self, Control, Folders, Icon, LineInputEvent, OpenFile, Submit, TallList, attachment_chip,
    button, compact_icon_button, control, disclosure, harness_logo, hinted_label, icon,
    icon_button, icon_control, live_disclosure, markdown, problem_banner, round_button,
    selectable_text, title_bar, working,
};

pub struct ThreadView {
    thread: Entity<Thread>,
    rows: TallList,
    input: Entity<MessageInput>,
    mode_menu_open: bool,
    model_menu_open: bool,
    sidebar_hidden: bool,
    panel_open: bool,
    page_width: f32,
    beside: bool,
    family: Family,
    known: Entity<KnownChats>,
    follow_up: FollowUp,
    model_picker: ModelPicker,
    scores: Entity<KnownScores>,
    models: Rc<ModelLists>,
    layout: Layout,
    open_turns: HashSet<usize>,
    open_groups: HashSet<String>,
    open_items: HashSet<String>,
    picked: HashMap<String, BTreeSet<usize>>,
    now: Option<Now>,
    plan: Vec<PlanStep>,
    clock: Option<Task<()>>,
    copied: Option<(String, Task<()>)>,
    wanted: Option<String>,
    menu_button: Rc<Cell<Bounds<Pixels>>>,
    menu_open: bool,
    says_what_is_still_asked: bool,
    _subscriptions: [Subscription; 5],
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Standing {
    previous: Option<usize>,
    next: Option<usize>,
    far_from_end: bool,
    scrolls: bool,
}

pub enum ThreadViewEvent {
    EditRequested(String),
    StopRequested(ThreadId),
    MenuRequested(Point<Pixels>),
    BringBack,
    ShowBackground,
    ShowSubagents,
    OpenOnPage,
}

impl EventEmitter<ThreadViewEvent> for ThreadView {}

impl ThreadView {
    pub fn new(
        thread: Entity<Thread>,
        dictation: Entity<Dictation>,
        known: Entity<KnownChats>,
        scores: Entity<KnownScores>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let item_count = thread.read(cx).state().transcript().items().len();
        let rows = TallList::new(item_count);
        let id = thread.read(cx).state().meta().id.clone();
        let input = cx.new(|cx| {
            MessageInput::new("Message", 1, dictation, known.clone(), window, cx).in_chat(id)
        });

        let transcript_changes = cx.subscribe_in(
            &thread,
            window,
            |this, _, event: &ThreadEvent, window, cx| match event {
                ThreadEvent::TranscriptChanged { updated } => this.sync_list(updated, cx),
                ThreadEvent::Returned(message) => this.input.update(cx, |input, cx| {
                    input.put_back(message.clone(), window, cx);
                }),
                ThreadEvent::MetaChanged | ThreadEvent::Stopped => {}
            },
        );
        let redraw = cx.observe(&thread, |_, _, cx| cx.notify());
        let submitted = cx.subscribe_in(
            &input,
            window,
            |this, _, event: &MessageInputEvent, window, cx| {
                if let MessageInputEvent::Submitted(message, how) = event {
                    this.submit(message.clone(), *how, window, cx);
                }
            },
        );

        let scored = cx.observe(&scores, |_, _, cx| cx.notify());
        let model_picker = ModelPicker::new(window, cx);
        let searched = cx.subscribe_in(
            model_picker.input(),
            window,
            |this, _, event: &LineInputEvent, window, cx| this.search_models(event, window, cx),
        );

        let mut view = Self {
            thread,
            rows,
            input,
            mode_menu_open: false,
            model_menu_open: false,
            sidebar_hidden: false,
            panel_open: false,
            page_width: 0.,
            beside: false,
            family: Family::default(),
            known,
            follow_up: FollowUp::default(),
            model_picker,
            scores,
            models: Rc::default(),
            layout: Layout::default(),
            open_turns: HashSet::new(),
            open_groups: HashSet::new(),
            open_items: HashSet::new(),
            picked: HashMap::new(),
            now: None,
            plan: Vec::new(),
            clock: None,
            copied: None,
            wanted: None,
            menu_button: Rc::default(),
            menu_open: false,
            says_what_is_still_asked: false,
            _subscriptions: [transcript_changes, redraw, submitted, searched, scored],
        };
        view.refresh_layout(cx);
        view
    }

    pub fn set_sidebar_hidden(&mut self, hidden: bool, cx: &mut Context<Self>) {
        self.sidebar_hidden = hidden;
        cx.notify();
    }

    pub fn set_page_width(&mut self, width: f32) {
        self.page_width = width;
    }

    pub fn set_beside(&mut self, beside: bool) {
        self.beside = beside;
    }

    pub fn set_menu_open(&mut self, open: bool) {
        self.menu_open = open;
    }

    pub fn chat(&self, cx: &App) -> ThreadId {
        self.thread.read(cx).state().meta().id.clone()
    }

    pub fn title(&self, cx: &App) -> SharedString {
        let meta = self.thread.read(cx).state().meta();
        match meta.beside.is_some() && meta.title == DEFAULT_TITLE {
            true => Kind::SideChat.name().into(),
            false => SharedString::from(meta.title.clone()),
        }
    }

    pub fn is_side_chat(&self, cx: &App) -> bool {
        self.thread.read(cx).state().meta().beside.is_some()
    }

    pub fn activity(&self, cx: &App) -> Activity {
        self.thread.read(cx).state().activity()
    }

    pub fn has_keyboard(&self, window: &Window, cx: &App) -> bool {
        self.input.read(cx).has_keyboard(window, cx)
    }

    pub fn set_family(&mut self, family: Family) {
        self.family = family;
    }

    #[cfg(test)]
    pub(crate) fn family(&self) -> &Family {
        &self.family
    }

    pub fn set_panel_open(&mut self, open: bool, cx: &mut Context<Self>) {
        self.panel_open = open;
        cx.notify();
    }

    pub fn set_follow_up(&mut self, follow_up: FollowUp) {
        self.follow_up = follow_up;
    }

    pub fn set_models(&mut self, models: Rc<ModelLists>, cx: &mut Context<Self>) {
        self.models = models;
        cx.notify();
    }

    fn change_pick(&mut self, change: Change, cx: &mut Context<Self>) {
        let (current, settings) = self.thread.read(cx).state().chosen();
        let mut pick = ModelPick::from(settings);
        let models_of =
            |harness: &HarnessId| self.models.get(harness).map_or(&[][..], Vec::as_slice);
        let harness = match change {
            Change::Model(harness, None) if harness == current => return,
            Change::Model(harness, model) => {
                if harness != current {
                    pick = pick.for_another_harness(models_of(&harness));
                }
                pick.select_model(model.as_deref());
                harness
            }
            Change::Effort(Some(effort)) => {
                pick.select_effort(models_of(&current), effort);
                current
            }
            Change::Effort(None) => {
                pick.leave_effort_to_model();
                current
            }
            Change::Toggle(toggle, on) => {
                pick.set_toggle(&toggle, on);
                current
            }
        };
        let settings = pick.settle(models_of(&harness));
        self.thread
            .update(cx, |thread, cx| thread.switch(&harness, settings, cx));
    }

    pub(crate) fn handle_model_menu(
        &mut self,
        event: &ModelMenuEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let scores = self.scores.read(cx).scores();
        let offer = offer(&self.models, scores, self.thread.read(cx).state());
        if let Some(change) = self.model_picker.handle(event, &offer, window, cx) {
            self.change_pick(change, cx);
        }
        cx.notify();
    }

    pub(crate) fn open_models(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.model_menu_open = true;
        self.mode_menu_open = false;
        let scores = self.scores.read(cx).scores();
        let offer = offer(&self.models, scores, self.thread.read(cx).state());
        self.model_picker.open(&offer, window, cx);
        cx.notify();
    }

    fn close_models(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.model_menu_open = false;
        self.model_picker.close();
        self.focus_input(window, cx);
        cx.notify();
    }

    fn search_models(
        &mut self,
        event: &LineInputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let scores = self.scores.read(cx).scores();
        let offer = offer(&self.models, scores, self.thread.read(cx).state());
        match self.model_picker.typed(event, &offer) {
            Some(Searched::Chose(change)) => {
                self.change_pick(change, cx);
                self.close_models(window, cx);
            }
            Some(Searched::Cancelled) => self.close_models(window, cx),
            None => {}
        }
        cx.notify();
    }

    fn render_model_picker(&self, window: &Window, cx: &mut Context<Self>) -> Option<Div> {
        let scores = self.scores.read(cx).scores();
        let offer = offer(&self.models, scores, self.thread.read(cx).state());
        offer.has_choices().then(|| {
            self.model_picker.render(
                &offer,
                self.model_menu_open,
                window,
                cx.listener(|this, _, window, cx| this.open_models(window, cx)),
                cx.listener(|this, event: &ModelMenuEvent, window, cx| {
                    this.handle_model_menu(event, window, cx)
                }),
                cx.listener(|this, _, window, cx| this.close_models(window, cx)),
            )
        })
    }

    pub fn focus_input(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |input, cx| input.focus(window, cx));
    }

    pub fn reveal(&mut self, item_id: &str, cx: &mut Context<Self>) {
        let items = self.thread.read(cx).state().transcript().items();
        let Some(index) = items.iter().position(|item| item.id == item_id) else {
            self.wanted = self.thread.read(cx).is_unread().then(|| item_id.to_owned());
            return;
        };
        if let Place::Work(turn) = self.layout.place(index)
            && !self.open_turns.contains(&turn)
        {
            self.toggle_turn(turn, cx);
        }
        self.rows.go_to(index);
        cx.notify();
    }

    fn standing(&self, cx: &App) -> Standing {
        let transcript = self.thread.read(cx).state().transcript();
        let top = self.rows.state().logical_scroll_top();
        let is_inside = top.offset_in_item > px(1.);
        let next = transcript.own_message_after(top.item_ix);
        Standing {
            previous: transcript.own_message_before(top.item_ix + usize::from(is_inside)),
            next: next.filter(|_| !self.rows.is_at_end()),
            far_from_end: self.rows.left_below() > px(FAR_FROM_END),
            scrolls: self.rows.is_taller_than_its_room(),
        }
    }

    fn go_to_message(&mut self, index: usize, cx: &mut Context<Self>) {
        self.rows.go_to(index);
        cx.notify();
    }

    fn go_to_end(&mut self, cx: &mut Context<Self>) {
        self.rows.go_to_end();
        cx.notify();
    }

    fn expected_heights(&self, cx: &App) -> Vec<f32> {
        let transcript = self.thread.read(cx).state().transcript();
        let width = composer::column_room(self.page_width);
        let items = transcript.items().iter().enumerate();
        let mut heights: Vec<f32> = items
            .map(|(index, item)| self.expected_height(index, item, width))
            .collect();
        if let (Some(first), Some(still_asked)) = (heights.first_mut(), self.still_asked(cx)) {
            *first += TRANSCRIPT_START + note_height(&still_asked, width);
        }
        heights
    }

    pub(crate) fn still_asked(&self, cx: &App) -> Option<String> {
        let runtime = self.thread.read(cx).state();
        let is_full = runtime.capabilities().permission_modes.len() > 1
            && runtime.permission_mode() == PermissionMode::FullAccess;
        let still_asks = runtime.full_access_still_asks().filter(|_| is_full)?;
        Some(format!(
            "{}. {still_asks}",
            PermissionMode::FullAccess.label()
        ))
    }

    fn follow_what_is_still_asked(&mut self, cx: &App) {
        let says = self.still_asked(cx).is_some();
        if says != self.says_what_is_still_asked {
            self.says_what_is_still_asked = says;
            if self.rows.state().item_count() > 0 {
                self.rows.state().remeasure_items(0..1);
            }
        }
    }

    fn expected_height(&self, index: usize, item: &Item, width: f32) -> f32 {
        let line = match self.layout.place(index) {
            Place::Hidden => return 0.,
            Place::Work(turn) if !self.open_turns.contains(&turn) => {
                let is_head = self
                    .layout
                    .turn(turn)
                    .is_some_and(|fold| fold.work.start == index);
                return if is_head { STEP_HEIGHT } else { 0. };
            }
            Place::Shown | Place::Work(_) => STEP_HEIGHT,
        };
        match &item.kind {
            ItemKind::UserMessage {
                origin: Some(Origin::Reports { .. }),
                ..
            } => line,
            ItemKind::UserMessage { text, .. } => {
                MESSAGE_FRAME_HEIGHT + prose_height(text, width * BUBBLE_SHARE)
            }
            ItemKind::AssistantMessage { text } => line + prose_height(text, width),
            _ => match self.layout.group_at(index) {
                Some(group) if group.steps.start != index => 0.,
                _ => line,
            },
        }
    }

    #[cfg(test)]
    pub(crate) fn offers(&self, cx: &App) -> (bool, bool, bool) {
        let standing = self.standing(cx);
        (
            standing.previous.is_some(),
            standing.next.is_some(),
            standing.far_from_end,
        )
    }

    fn render_message_arrows(&self, standing: Standing, cx: &Context<Self>) -> Option<Div> {
        let transcript = self.thread.read(cx).state().transcript();
        let last = transcript.own_message_before(transcript.items().len());
        last.filter(|_| standing.scrolls)?;
        let arrow = |id, glyph, name, to: Option<usize>| {
            let glyph = icon(glyph).size(px(theme::SMALL_ICON_SIZE));
            let arrow = icon_control(id, Role::Button, name)
                .flex_none()
                .size(px(MESSAGE_ARROW_SIZE))
                .flex()
                .items_center()
                .justify_center()
                .rounded_full();
            match to {
                Some(to) => arrow
                    .hover(|style| style.bg(theme::button()))
                    .child(glyph.text_color(theme::muted()))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.go_to_message(to, cx);
                    })),
                None => arrow.unavailable().child(glyph.text_color(theme::border())),
            }
        };
        let beside_column = (self.page_width - composer::column_room(self.page_width)) / 2.;
        let inset = ((beside_column - MESSAGE_ARROWS_WIDTH) / 2.).clamp(0., MESSAGE_ARROWS_INSET);
        Some(
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .left(px(inset))
                .flex()
                .flex_col()
                .justify_center()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .p(px(MESSAGE_ARROWS_PADDING))
                        .rounded_full()
                        .border_1()
                        .border_color(theme::border())
                        .bg(theme::surface())
                        .occlude()
                        .child(arrow(
                            "previous-message",
                            Icon::ChevronUp,
                            "Your previous message",
                            standing.previous,
                        ))
                        .child(arrow(
                            "next-message",
                            Icon::ChevronDown,
                            "Your next message",
                            standing.next,
                        )),
                ),
        )
    }

    fn watch_standing(&self, drawn: Standing, cx: &Context<Self>) -> impl IntoElement {
        let view = cx.entity().downgrade();
        canvas(
            move |_, window, cx| {
                let now = view.read_with(cx, |this, cx| this.standing(cx));
                if now.is_ok_and(|now| now != drawn) {
                    window.defer(cx, move |_, cx| {
                        view.update(cx, |_, cx| cx.notify()).ok();
                    });
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_0()
    }

    fn render_jump_to_end(&self, cx: &Context<Self>) -> Div {
        div()
            .absolute()
            .bottom_2()
            .left_0()
            .right_0()
            .flex()
            .justify_center()
            .child(
                round_button("jump-to-end", Icon::ArrowDown, "Jump to the end", false)
                    .bg(theme::surface())
                    .border_1()
                    .border_color(theme::border())
                    .occlude()
                    .on_click(cx.listener(|this, _, _, cx| this.go_to_end(cx))),
            )
    }

    #[cfg(test)]
    pub(crate) fn top_row(&self) -> usize {
        self.rows.state().logical_scroll_top().item_ix
    }

    #[cfg(test)]
    pub(crate) fn scroll_place(&self) -> (usize, gpui::Pixels) {
        let top = self.rows.state().logical_scroll_top();
        (top.item_ix, top.offset_in_item)
    }

    #[cfg(test)]
    pub(crate) fn transcript_height(&self) -> gpui::Pixels {
        self.rows.state().viewport_bounds().size.height
    }

    pub fn add_to_composer(&mut self, block: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |input, cx| {
            input.append_paragraph(&format!("{block}\n"), window, cx);
            input.focus(window, cx);
        });
    }

    pub fn edit(&mut self, item_id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let message = self
            .thread
            .update(cx, |thread, cx| thread.rewind_to(item_id, cx));
        self.input.update(cx, |input, cx| match message {
            Some(message) => input.restore(message, window, cx),
            None => input.focus(window, cx),
        });
    }

    fn edit_queued(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let message = self
            .thread
            .update(cx, |thread, cx| thread.edit_queued(id, cx));
        if let Some(message) = message {
            self.input
                .update(cx, |input, cx| input.restore(message, window, cx));
        }
    }

    fn copy_message(&mut self, id: &str, text: &str, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(text.to_owned()));
        let reset = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(crate::ui::COPIED_FOR).await;
            this.update(cx, |this, cx| {
                this.copied = None;
                cx.notify();
            })
            .ok();
        });
        self.copied = Some((id.to_owned(), reset));
        cx.notify();
    }

    fn submit(
        &mut self,
        message: Message,
        how: Submit,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let follow_up = match how {
            Submit::Usual => self.follow_up,
            Submit::Alternate => self.follow_up.opposite(),
        };
        let taken = self
            .thread
            .update(cx, |thread, cx| thread.submit(message, follow_up, cx));
        self.input.update(cx, |input, cx| match taken {
            Taken::Nothing => {}
            Taken::Answer => input.clear_text(window, cx),
            Taken::Message => input.clear(window, cx),
        });
    }

    #[cfg(test)]
    pub(crate) fn type_and_submit(
        &mut self,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.input.update(cx, |input, cx| {
            input.set_text(text, window, cx);
            input.submit(cx);
        });
    }

    pub(crate) fn input(&self) -> Entity<MessageInput> {
        self.input.clone()
    }

    #[cfg(test)]
    pub(crate) fn type_text(&self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.input
            .update(cx, |input, cx| input.set_text(text, window, cx));
    }

    #[cfg(test)]
    pub(crate) fn input_text(&self, cx: &App) -> String {
        self.input.read(cx).text(cx)
    }

    fn sync_list(&mut self, updated: &[usize], cx: &mut Context<Self>) {
        let item_count = self.thread.read(cx).state().transcript().items().len();
        let known = self.rows.state().item_count();
        if item_count < known {
            self.rows.state().splice(item_count..known, 0);
            self.rows
                .state()
                .remeasure_items(item_count.saturating_sub(1)..item_count);
        }
        if item_count > known {
            self.rows.state().splice(known..known, item_count - known);
            if known > 0 {
                self.rows.state().remeasure_items(known - 1..known);
            }
        }
        for &index in updated {
            self.rows.state().remeasure_items(index..index + 1);
        }
        self.refresh_layout(cx);
        if item_count < known {
            let layout = &self.layout;
            self.open_turns.retain(|turn| layout.turn(*turn).is_some());
        }
        for &index in updated {
            if let Some(group) = self.layout.group_at(index) {
                let head = group.steps.start;
                self.rows.state().remeasure_items(head..head + 1);
            }
        }
        if let Some(wanted) = self.wanted.take() {
            self.reveal(&wanted, cx);
        }
    }

    fn refresh_layout(&mut self, cx: &mut Context<Self>) {
        let runtime = self.thread.read(cx).state();
        let transcript = runtime.transcript();
        let layout = Layout::of(transcript.items(), transcript.is_turn_active(), |name| {
            runtime.tool_kind(name)
        });
        let now = layout.now(transcript);
        let plan = transcript.plan().to_vec();
        let known = self.rows.state().item_count();
        let moved = (0..known).any(|index| !layout.arranges_like(&self.layout, index));
        self.layout = layout;
        if moved {
            self.rows.state().remeasure();
        } else if (now != self.now || plan != self.plan) && known > 0 {
            self.rows.state().remeasure_items(known - 1..known);
        }
        self.now = now;
        self.plan = plan;
        match now {
            None => self.clock = None,
            Some(_) if self.clock.is_none() => self.clock = Some(redraw_each_second(cx)),
            Some(_) => {}
        }
    }

    fn toggle_turn(&mut self, turn: usize, cx: &mut Context<Self>) {
        if !self.open_turns.remove(&turn) {
            self.open_turns.insert(turn);
        }
        if let Some(fold) = self.layout.turn(turn) {
            self.rows.state().remeasure_items(fold.work.clone());
        }
        cx.notify();
    }

    #[cfg(test)]
    pub(crate) fn now(&self) -> Option<Now> {
        self.now
    }

    #[cfg(test)]
    pub(crate) fn drawn_steps(&self, cx: &Context<Self>) -> Vec<usize> {
        let items = self.thread.read(cx).state().transcript().items();
        let is_drawn = |index: usize| match self.layout.group_at(index) {
            Some(group) => self.open_groups.contains(&items[group.steps.start].id),
            None => matches!(
                items[index].kind,
                ItemKind::ToolCall { .. } | ItemKind::Reasoning { .. }
            ),
        };
        (0..items.len()).filter(|&index| is_drawn(index)).collect()
    }

    fn toggle_group(&mut self, id: &str, index: usize, cx: &mut Context<Self>) {
        if !self.open_groups.remove(id) {
            self.open_groups.insert(id.to_owned());
        }
        if let Some(group) = self.layout.group_at(index) {
            self.rows.state().remeasure_items(group.steps.clone());
        }
        cx.notify();
    }

    fn toggle_item(&mut self, id: &str, index: usize, cx: &mut Context<Self>) {
        if !self.open_items.remove(id) {
            self.open_items.insert(id.to_owned());
        }
        self.rows.state().remeasure_items(index..index + 1);
        cx.notify();
    }

    #[cfg(test)]
    pub(crate) fn open_everything(&mut self, cx: &mut Context<Self>) {
        let items = self.thread.read(cx).state().transcript().items();
        let ids: Vec<String> = items.iter().map(|item| item.id.clone()).collect();
        self.open_turns = (0..ids.len()).collect();
        self.open_groups = ids.iter().cloned().collect();
        self.open_items = ids.into_iter().collect();
        self.rows.state().remeasure();
        cx.notify();
    }

    fn render_item(&self, index: usize, cx: &Context<Self>) -> AnyElement {
        let row = self.render_row(index, cx);
        let still_asked = self.still_asked(cx).filter(|_| index == 0);
        let row = match still_asked {
            Some(still_asked) => div()
                .child(render_still_asked(still_asked))
                .child(row)
                .into_any_element(),
            None => row,
        };
        let runtime = self.thread.read(cx).state();
        let count = runtime.transcript().items().len();
        match index + 1 == count {
            true => div()
                .pb(px(TRANSCRIPT_END))
                .child(row)
                .children(self.now.and_then(|now| {
                    let words = match (runtime.preparing(), now) {
                        (Some(preparing), _) => Some(preparing_label(preparing)),
                        (None, Now::Step) => return None,
                        (None, Now::Writing) => None,
                        (None, Now::Between) => Some(DIVING),
                    };
                    let is_working = runtime.preparing().is_none();
                    Some(now_row(words, is_working.then(|| runtime.turn_for())))
                }))
                .children(plan_card(
                    &self.plan,
                    !runtime.transcript().requests().is_empty(),
                ))
                .into_any_element(),
            false => row,
        }
    }

    fn render_row(&self, index: usize, cx: &Context<Self>) -> AnyElement {
        let (fold, shown, in_fold) = match self.layout.place(index) {
            Place::Hidden => return div().into_any_element(),
            Place::Shown => (None, true, false),
            Place::Work(turn) => {
                let Some(fold) = self.layout.turn(turn) else {
                    return div().into_any_element();
                };
                let open = self.open_turns.contains(&turn);
                let head =
                    (index == fold.work.start).then(|| self.render_fold(turn, fold, open, cx));
                (head, open, true)
            }
        };
        let body = match shown {
            true => self.render_step_or_body(index, cx),
            false => None,
        };
        if fold.is_none() && body.is_none() {
            return div().into_any_element();
        }
        let body = body.map(|body| match in_fold {
            true => ruled(body),
            false => body,
        });
        div()
            .w_full()
            .flex()
            .justify_center()
            .child(
                composer::column()
                    .when(index == 0, |first| first.pt(px(TRANSCRIPT_START)))
                    .children(fold)
                    .children(body),
            )
            .into_any_element()
    }

    fn render_fold(&self, turn: usize, fold: &Turn, open: bool, cx: &Context<Self>) -> AnyElement {
        let name = match fold.summary.is_empty() {
            true => fold.heading.clone(),
            false => format!("{}, {}", fold.heading, fold.summary),
        };
        let summary = (!fold.summary.is_empty()).then(|| {
            div()
                .min_w_0()
                .truncate()
                .child(SharedString::from(format!("\u{b7} {}", fold.summary)))
        });
        div()
            .pt_1()
            .child(
                disclosure(("fold", turn), name, open)
                    .child(
                        div()
                            .flex_none()
                            .child(SharedString::from(fold.heading.clone())),
                    )
                    .children(summary)
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle_turn(turn, cx))),
            )
            .into_any_element()
    }

    fn render_step_or_body(&self, index: usize, cx: &Context<Self>) -> Option<AnyElement> {
        let Some(group) = self.layout.group_at(index) else {
            return self.render_body(index, cx);
        };
        let runtime = self.thread.read(cx).state();
        let items = runtime.transcript().items();
        let id = &items.get(group.steps.start)?.id;
        let open = self.open_groups.contains(id);
        let head =
            (index == group.steps.start).then(|| self.render_group(group, id.clone(), open, cx));
        let body = match open {
            true => self.render_body(index, cx).map(ruled),
            false => render_images(items.get(index)?, runtime),
        };
        if head.is_none() && body.is_none() {
            return None;
        }
        Some(div().children(head).children(body).into_any_element())
    }

    fn render_group(
        &self,
        group: &Group,
        id: String,
        open: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        let index = group.steps.start;
        let line = |name: String| {
            let id = id.clone();
            disclosure(("group", index), name, open).on_click(cx.listener(
                move |this, _: &ClickEvent, _, cx| {
                    this.toggle_group(&id, index, cx);
                },
            ))
        };
        let runtime = self.thread.read(cx).state();
        let transcript = runtime.transcript();
        let items = transcript.items();
        let is_waiting = |item: &Item| transcript.request_for_item(&item.id).is_some();
        let step = group
            .current(items, is_waiting)
            .filter(|_| group.live && !open);
        let is_now = self.now == Some(Now::Step) && group.is_at_end(items);
        let live_line = |name: String, words: Div| {
            let id = id.clone();
            let words = words.children(seconds(runtime.turn_for()));
            live_disclosure(("group", index), name, open, words).on_click(cx.listener(
                move |this, _: &ClickEvent, _, cx| {
                    this.toggle_group(&id, index, cx);
                },
            ))
        };
        let Some(step) = step else {
            if is_now {
                let (name, words) = step_words(Some(&group.summary), "", "", None);
                return live_line(name, words).into_any_element();
            }
            return line(group.summary.clone())
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .child(SharedString::from(group.summary.clone())),
                )
                .into_any_element();
        };

        let headline = Headline::of(step, is_waiting(step), |name| runtime.tool_kind(name));
        let status = match &step.kind {
            ItemKind::ToolCall { status, .. } => {
                ToolState::of(*status, transcript.request_for_item(&step.id))
            }
            _ => None,
        };
        let thought = group.thought(items).map(|thought| {
            div()
                .pl(px(DETAIL_INDENT))
                .pt_1()
                .text_color(theme::muted())
                .line_height(relative(1.5))
                .line_clamp(MAX_THOUGHT_LINES)
                .child(SharedString::from(thought.replace("**", "")))
        });
        let (name, words) = step_words(
            headline.description.as_deref(),
            &headline.action,
            &headline.subject,
            status,
        );
        let line = match is_now {
            true => {
                let outcome = status.filter(|status| !status.working);
                live_line(name, words.children(outcome.map(ToolState::mark)))
            }
            false => line(name)
                .child(words.flex_1())
                .children(status.map(ToolState::mark)),
        };
        div().children(thought).child(line).into_any_element()
    }

    fn render_body(&self, index: usize, cx: &Context<Self>) -> Option<AnyElement> {
        let runtime = self.thread.read(cx).state();
        let transcript = runtime.transcript();
        let item = transcript.items().get(index)?;
        let working_dir = &runtime.meta().working_dir;
        let folders = vec![working_dir.clone()];
        let folders = &match runtime.meta().machine {
            None => Folders::Here(folders),
            Some(_) => Folders::Elsewhere(folders),
        };
        let open = self.open_items.contains(&item.id);
        let id = item.id.clone();
        let toggle = cx.listener(move |this, _: &ClickEvent, _, cx| {
            this.toggle_item(&id, index, cx);
        });

        let body = match &item.kind {
            ItemKind::TurnTime { .. } => return None,

            ItemKind::HarnessSwitched { from, to } => {
                let rule = || div().flex_1().h(px(1.)).bg(theme::border());
                div()
                    .pt_2()
                    .flex()
                    .items_center()
                    .gap_3()
                    .text_size(px(theme::LABEL_SIZE))
                    .text_color(theme::muted())
                    .child(rule())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .children(harness_logo(to.as_str()))
                            .child(format!(
                                "Switched from {} to {}",
                                runtime.name_of(from),
                                runtime.name_of(to)
                            )),
                    )
                    .child(rule())
            }

            ItemKind::UserMessage {
                text,
                origin: Some(Origin::Reports { chats }),
                ..
            } => {
                let label = SharedString::from(family::reported_back(chats));
                div()
                    .pt_2()
                    .child(
                        disclosure(("reports", index), label.clone(), open)
                            .child(div().min_w_0().truncate().child(label))
                            .on_click(toggle),
                    )
                    .when(open, |reports| {
                        reports.child(
                            div()
                                .pl(px(DETAIL_INDENT))
                                .pb_2()
                                .text_color(theme::muted())
                                .line_height(relative(1.5))
                                .child(markdown(("report", index), text.clone(), folders)),
                        )
                    })
            }

            ItemKind::UserMessage {
                text,
                attachments,
                origin,
                ..
            } => div()
                .group(USER_MESSAGE)
                .pt_2()
                .flex()
                .flex_col()
                .items_end()
                .gap_2()
                .children(origin.as_ref().and_then(|origin| match origin {
                    Origin::Chat { chat } => {
                        let title = self.known.read(cx).title_now(chat);
                        Some(family::sent_from(index, chat, title))
                    }
                    Origin::Reports { .. } => None,
                }))
                .when(!attachments.is_empty(), |message| {
                    let known = self.known.read(cx);
                    message.child(render_attachments(&item.id, attachments, runtime, known))
                })
                .when(!text.trim().is_empty(), |message| {
                    message.child(
                        div()
                            .max_w(relative(BUBBLE_SHARE))
                            .px_3()
                            .py_2()
                            .rounded(px(theme::PANEL_RADIUS))
                            .bg(theme::user_bubble())
                            .text_size(px(theme::PROSE_SIZE))
                            .line_height(px(theme::PROSE_LINE_HEIGHT))
                            .child(selectable_text(
                                SharedString::from(format!("said-{}", item.id)),
                                text.clone(),
                                theme::bubble_selection(),
                            )),
                    )
                })
                .child(self.render_message_actions(&item.id, text, cx)),

            ItemKind::AssistantMessage { text } => {
                let answer = self
                    .layout
                    .answer_at(index)
                    .filter(|_| !text.trim().is_empty());
                div()
                    .group(REPLY)
                    .pt_2()
                    .child(
                        div()
                            .pb_2()
                            .text_size(px(theme::PROSE_SIZE))
                            .line_height(px(theme::PROSE_LINE_HEIGHT))
                            .child(ui::reply(
                                ("message", index),
                                text.clone(),
                                folders,
                                self.chat(cx),
                            )),
                    )
                    .children(
                        answer.map(|answer| self.render_reply_actions(&item.id, text, answer, cx)),
                    )
            }

            ItemKind::Error { message } => div()
                .py_2()
                .text_color(theme::danger())
                .child(SharedString::from(message.clone())),

            ItemKind::Reasoning { text } => {
                let thinking = transcript.is_turn_active() && index + 1 == transcript.items().len();
                let label = match thinking {
                    true => "Thinking",
                    false => "Thought",
                };
                div()
                    .child(
                        disclosure(("thought", index), label, open)
                            .child(label)
                            .on_click(toggle),
                    )
                    .when(open, |step| {
                        step.child(
                            div()
                                .pl(px(DETAIL_INDENT))
                                .pb_1()
                                .text_color(theme::muted())
                                .line_height(relative(1.5))
                                .child(markdown(("reasoning", index), text.clone(), folders)),
                        )
                    })
            }

            ItemKind::ToolCall {
                name,
                input,
                output,
                status,
                changes,
                ..
            } => {
                let state = ToolState::of(*status, transcript.request_for_item(&item.id));
                let (spoken, words) =
                    step_words(item.kind.description(), name, &first_line(input), state);
                let output = output
                    .as_deref()
                    .filter(|_| changes.is_empty() || *status == ToolStatus::Failed);
                div()
                    .child(
                        disclosure(("tool", index), spoken, open)
                            .child(words.flex_1())
                            .children(state.map(ToolState::mark))
                            .on_click(toggle),
                    )
                    .when(open, |step| {
                        step.child(render_tool_detail(
                            index,
                            input,
                            output,
                            changes,
                            working_dir,
                        ))
                    })
                    .children(render_images(item, runtime))
            }
        };
        Some(body.into_any_element())
    }

    fn render_message_actions(&self, id: &str, text: &str, cx: &Context<Self>) -> impl IntoElement {
        let runtime = self.thread.read(cx).state();
        let copy =
            (!text.trim().is_empty()).then(|| self.render_copy(id, text, "Copy message", cx));
        let edit = runtime.can_rewind_to(id).then(|| {
            let edit = SharedString::from(format!("edit-{id}"));
            let id = id.to_owned();
            match runtime.transcript().is_turn_active() {
                true => control(edit, Role::Button, EDIT_MESSAGE)
                    .unavailable()
                    .size(px(ui::COMPACT_ICON_BUTTON_SIZE))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        icon(Icon::Pencil)
                            .size(px(theme::COMPACT_ICON_SIZE))
                            .text_color(theme::border()),
                    ),
                false => compact_icon_button(edit, Icon::Pencil, EDIT_MESSAGE).on_click(
                    cx.listener(move |_, _, _, cx| {
                        cx.emit(ThreadViewEvent::EditRequested(id.clone()));
                    }),
                ),
            }
        });
        actions_under(id, USER_MESSAGE)
            .children(copy)
            .children(edit)
    }

    fn render_reply_actions(
        &self,
        id: &str,
        text: &str,
        answer: Answer,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let time = answer
            .ended_at
            .and_then(|ended_at| Moment::of(ended_at, &jiff::ZonedDateTime::now()))
            .map(|moment| {
                let id = SharedString::from(format!("time-{id}"));
                hinted_label(id, moment.relative, moment.exact)
                    .text_size(px(theme::SMALL_SIZE))
                    .text_color(theme::muted())
            });
        actions_under(id, REPLY)
            .ml(px(-COMPACT_ICON_INSET))
            .child(self.render_copy(id, text, "Copy reply", cx))
            .children(time)
    }

    fn render_copy(
        &self,
        id: &str,
        text: &str,
        name: &'static str,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let copied = self.copied.as_ref().is_some_and(|(copied, _)| copied == id);
        let (glyph, name) = match copied {
            true => (Icon::Check, "Copied"),
            false => (Icon::Copy, name),
        };
        let (id, text) = (id.to_owned(), text.to_owned());
        compact_icon_button(SharedString::from(format!("copy-{id}")), glyph, name)
            .on_click(cx.listener(move |this, _, _, cx| this.copy_message(&id, &text, cx)))
    }

    fn answer(&mut self, request_id: &str, response: Response, cx: &mut Context<Self>) {
        self.picked.remove(request_id);
        self.thread.update(cx, |thread, cx| {
            thread.respond(request_id, response, cx);
        });
    }

    fn render_decisions(
        &self,
        request: &Request,
        options: &[Decision],
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let buttons = options.iter().enumerate().map(|(option, decision)| {
            let request_id = request.id.clone();
            let decision = *decision;
            button(("answer", option), decision_label(decision)).on_click(cx.listener(
                move |this, _, _, cx| {
                    this.answer(&request_id, Response::Decision(decision), cx);
                },
            ))
        });
        div().flex().flex_wrap().gap_2().children(buttons)
    }

    fn render_choices(
        &self,
        request: &Request,
        choices: &[Choice],
        several: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let picked = self.picked.get(&request.id).cloned().unwrap_or_default();
        let rows: Vec<_> = choices
            .iter()
            .enumerate()
            .map(|(option, choice)| {
                let request_id = request.id.clone();
                let label = choice.label.clone();
                ui::choice_button(
                    ("answer", option),
                    choice.label.clone(),
                    choice.description.clone(),
                    several.then(|| picked.contains(&option)),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    if several {
                        let picked = this.picked.entry(request_id.clone()).or_default();
                        if !picked.remove(&option) {
                            picked.insert(option);
                        }
                        cx.notify();
                        return;
                    }
                    this.answer(&request_id, Response::Answer(vec![label.clone()]), cx);
                }))
            })
            .collect();
        let labels: Vec<String> = picked
            .iter()
            .filter_map(|option| Some(choices.get(*option)?.label.clone()))
            .collect();
        let request_id = request.id.clone();
        div()
            .flex()
            .flex_col()
            .gap_2()
            .children(rows)
            .when(several, |column| {
                let answer = button("answer-picked", "Answer");
                let answer = match labels.is_empty() {
                    true => answer.unavailable().opacity(0.5),
                    false => answer.on_click(cx.listener(move |this, _, _, cx| {
                        let answer = Response::Answer(labels.clone());
                        this.answer(&request_id, answer, cx);
                    })),
                };
                column.child(div().flex().child(answer))
            })
    }

    fn render_requests(
        &self,
        requests: &[Request],
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if requests.is_empty() {
            return None;
        }
        let max_height = window.viewport_size().height * REQUESTS_MAX_SHARE;
        let detail_max_height =
            (max_height - px(REQUEST_FRAME_HEIGHT)).min(px(REQUEST_DETAIL_MAX_HEIGHT));
        let answered_by_typing = self
            .thread
            .read(cx)
            .state()
            .transcript()
            .text_question()
            .map(|request| request.id.clone());
        let cards: Vec<AnyElement> = requests
            .iter()
            .enumerate()
            .map(|(index, request)| {
                let heading = match &request.kind {
                    RequestKind::Approval { title, .. } => format!("Allow {title}?"),
                    RequestKind::Question { prompt, .. } => prompt.clone(),
                };
                let card = div()
                    .id(("request", index))
                    .role(Role::Group)
                    .aria_label(heading.clone())
                    .flex()
                    .flex_col()
                    .gap_2()
                    .p_3()
                    .rounded(px(theme::CARD_RADIUS))
                    .border_1()
                    .border_color(theme::accent())
                    .bg(theme::surface());
                match &request.kind {
                    RequestKind::Approval {
                        detail, options, ..
                    } => card
                        .child(request_heading(heading))
                        .child(ui::scroll_box(
                            SharedString::from(format!("detail-{}", request.id)),
                            detail_max_height,
                            div()
                                .pr_3()
                                .text_size(px(theme::LABEL_SIZE))
                                .font_family(theme::MONO_FONT)
                                .text_color(theme::muted())
                                .child(SharedString::from(detail.clone())),
                        ))
                        .child(self.render_decisions(request, options, cx))
                        .into_any_element(),
                    RequestKind::Question {
                        choices, several, ..
                    } => card
                        .child(request_heading(heading))
                        .when(!choices.is_empty(), |card| {
                            card.child(self.render_choices(request, choices, *several, cx))
                        })
                        .when(
                            answered_by_typing.as_deref() == Some(request.id.as_str()),
                            |card| {
                                card.child(
                                    div()
                                        .text_size(px(theme::LABEL_SIZE))
                                        .text_color(theme::muted())
                                        .child(match choices.is_empty() {
                                            true => "Type your answer below.",
                                            false => "Or type your own answer below.",
                                        }),
                                )
                            },
                        )
                        .into_any_element(),
                }
            })
            .collect();

        Some(
            ui::scroll_box(
                "requests",
                max_height,
                div().flex().flex_col().gap_2().children(cards),
            )
            .into_any_element(),
        )
    }

    fn render_queued(
        &self,
        index: usize,
        entry: &Queued,
        send_label: Option<&'static str>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let row = div()
            .flex()
            .items_center()
            .gap_1()
            .min_h(px(QUEUE_ROW_HEIGHT))
            .pl_3()
            .pr_1p5()
            .when(!entry.attachments.is_empty(), |row| {
                row.child(
                    icon(Icon::Paperclip)
                        .size(px(theme::SMALL_ICON_SIZE))
                        .text_color(theme::muted()),
                )
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(SharedString::from(first_line(&entry.headline()))),
            );
        if entry.steering {
            return row
                .child(
                    div()
                        .flex_none()
                        .pr_1p5()
                        .text_color(theme::muted())
                        .child(STEERING),
                )
                .into_any_element();
        }
        let send = send_label.map(|label| {
            let id = entry.id.clone();
            button(("send-queued", index), label)
                .px_2()
                .py_0p5()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.thread
                        .update(cx, |thread, cx| thread.send_queued(&id, cx));
                }))
        });
        let (edited, removed) = (entry.id.clone(), entry.id.clone());
        row.children(send)
            .child(
                compact_icon_button(("edit-queued", index), Icon::Pencil, "Edit waiting message")
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.edit_queued(&edited, window, cx);
                    })),
            )
            .child(
                compact_icon_button(
                    ("remove-queued", index),
                    Icon::Close,
                    "Remove waiting message",
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.thread
                        .update(cx, |thread, cx| thread.remove_queued(&removed, cx));
                })),
            )
            .into_any_element()
    }

    fn render_subagents(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let view = cx.entity().downgrade();
        family::subagents_box(&self.family, move |chat, _, cx| {
            let stopped = ThreadViewEvent::StopRequested(chat.clone());
            view.update(cx, |_, cx| cx.emit(stopped)).ok();
        })
    }

    fn render_background(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let work = self.thread.read(cx).state().background();
        if work.is_idle() {
            return None;
        }
        let tasks: Vec<_> = work.running().map(|run| run.task.clone()).collect();
        let rows = tasks.into_iter().enumerate().map(|(index, task)| {
            div()
                .flex()
                .items_center()
                .gap_2()
                .min_h(px(QUEUE_ROW_HEIGHT))
                .pl_3()
                .pr_1p5()
                .child(
                    control(
                        ("show-background", index),
                        Role::Button,
                        format!("{}, {IN_BACKGROUND}", task.label),
                    )
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap_2()
                    .with_room_for_focus()
                    .rounded(px(theme::CONTROL_RADIUS))
                    .on_click(cx.listener(|_, _, _, cx| {
                        cx.emit(ThreadViewEvent::ShowBackground);
                    }))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(SharedString::from(task.label)),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_color(theme::muted())
                            .child(IN_BACKGROUND),
                    ),
                )
                .child(
                    button(("stop-background", index), "Stop")
                        .px_2()
                        .py_0p5()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.thread
                                .update(cx, |thread, cx| thread.stop_background(&task.id, cx));
                        })),
                )
        });
        let rows: Vec<_> = rows.collect();
        Some(
            div()
                .id("background")
                .max_h(px(QUEUE_MAX_HEIGHT))
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .py_1()
                .rounded(px(theme::CARD_RADIUS))
                .border_1()
                .border_color(theme::border())
                .bg(theme::surface())
                .text_size(px(theme::LABEL_SIZE))
                .children(rows)
                .into_any_element(),
        )
    }

    fn render_queue(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let thread = self.thread.read(cx);
        let runtime = thread.state();
        let queue = runtime.queue().to_vec();
        let on_their_way: Vec<String> = thread.on_their_way().map(Message::headline).collect();
        if queue.is_empty() && on_their_way.is_empty() {
            return None;
        }
        let paused = runtime.is_queue_paused();
        let send_label = match runtime.transcript().is_turn_active() {
            false => Some("Send"),
            true => runtime.can_steer().then_some("Steer"),
        };
        let rows: Vec<AnyElement> = queue
            .iter()
            .enumerate()
            .map(|(index, entry)| self.render_queued(index, entry, send_label, cx))
            .collect();
        Some(
            div()
                .id("queue")
                .max_h(px(QUEUE_MAX_HEIGHT))
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .py_1()
                .rounded(px(theme::CARD_RADIUS))
                .border_1()
                .border_color(theme::border())
                .bg(theme::surface())
                .text_size(px(theme::LABEL_SIZE))
                .when(paused, |queue| {
                    queue.child(
                        div()
                            .px_3()
                            .py_1()
                            .text_color(theme::muted())
                            .child(QUEUE_PAUSED),
                    )
                })
                .children(rows)
                .children(on_their_way.iter().map(|text| row_on_its_way(text)))
                .into_any_element(),
        )
    }

    fn render_composer(
        &self,
        turn_active: bool,
        can_interrupt: bool,
        awaiting_typed_answer: bool,
        permission_mode: Option<PermissionMode>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let mode_control = permission_mode.map(|mode| {
            composer::permission_picker(
                composer::Permissions {
                    current: mode,
                    choices: self.thread.read(cx).permission_choices(),
                    still_asks: self.thread.read(cx).state().full_access_still_asks(),
                },
                self.mode_menu_open,
                window,
                cx.listener(|this, _, _, cx| {
                    this.mode_menu_open = !this.mode_menu_open;
                    this.model_menu_open = false;
                    cx.notify();
                }),
                cx.listener(|this, mode: &PermissionMode, _, cx| {
                    this.mode_menu_open = false;
                    this.thread
                        .update(cx, |thread, cx| thread.select_permission_mode(*mode, cx));
                    cx.notify();
                }),
                cx.listener(|this, _, _, cx| {
                    this.mode_menu_open = false;
                    cx.notify();
                }),
            )
        });

        let submit = cx.listener(|this, _: &gpui::ClickEvent, _, cx| {
            this.input.update(cx, |input, cx| input.submit(cx));
        });
        let sends = awaiting_typed_answer || !turn_active || self.input.read(cx).has_draft(cx);
        let send =
            sends.then(|| round_button("send", Icon::ArrowUp, "Send", true).on_click(submit));
        let stops = turn_active && can_interrupt && !awaiting_typed_answer;
        let stop = stops.then(|| {
            round_button("stop", Icon::Stop, "Stop", false).on_click(cx.listener(
                |this, _, _, cx| {
                    this.thread.update(cx, |thread, cx| thread.interrupt(cx));
                },
            ))
        });
        let offers_other_way = turn_active
            && !awaiting_typed_answer
            && self.input.read(cx).has_draft(cx)
            && self.thread.read(cx).state().can_steer();
        let other_way = offers_other_way.then(|| {
            composer::Action::other_way(self.follow_up.opposite()).on_click(cx.listener(
                |this, _, _, cx| {
                    this.input
                        .update(cx, |input, cx| input.submit_as(Submit::Alternate, cx));
                },
            ))
        });
        let round = send.into_iter().chain(stop).map(composer::Action::round);
        let actions = other_way.into_iter().chain(round).collect();
        let handing_over = handing_over(self.thread.read(cx).state()).map(|notice| {
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .px_2()
                .text_size(px(theme::LABEL_SIZE))
                .text_color(theme::muted())
                .child(notice)
        });

        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(composer::frame(
                &self.input,
                actions,
                Some(composer::composer_room(self.page_width)),
                window,
                cx,
            ))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap_1()
                    .children(handing_over)
                    .children(self.render_model_picker(window, cx))
                    .children(mode_control),
            )
    }
}

fn render_still_asked(still_asked: String) -> Div {
    div().w_full().flex().justify_center().child(
        composer::column().pt(px(TRANSCRIPT_START)).child(
            div()
                .flex()
                .gap_1p5()
                .text_size(px(theme::SMALL_SIZE))
                .line_height(px(NOTE_LINE_HEIGHT))
                .text_color(theme::muted())
                .child(
                    div()
                        .flex_none()
                        .h(px(NOTE_LINE_HEIGHT))
                        .flex()
                        .items_center()
                        .child(
                            icon(Icon::Unlock)
                                .size(px(theme::SMALL_ICON_SIZE))
                                .text_color(theme::muted()),
                        ),
                )
                .child(div().min_w_0().child(SharedString::from(still_asked))),
        ),
    )
}

fn note_height(text: &str, width: f32) -> f32 {
    let letters = (width / NOTE_LETTER_WIDTH).max(1.);
    (text.len() as f32 / letters).ceil() * NOTE_LINE_HEIGHT
}

fn row_on_its_way(text: &str) -> Div {
    div()
        .flex()
        .items_center()
        .gap_1()
        .min_h(px(QUEUE_ROW_HEIGHT))
        .px_3()
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .child(SharedString::from(first_line(text))),
        )
        .child(div().flex_none().text_color(theme::muted()).child(SENDING))
}

fn offer<'a>(models: &'a ModelLists, scores: Rc<CodingScores>, runtime: &ChatState) -> Offer<'a> {
    let (current, settings) = runtime.chosen();
    Offer {
        harnesses: runtime.harness_choices().map(RailItem::of).collect(),
        models,
        current_name: runtime.name_of(&current),
        current,
        is_off: false,
        pick: settings.into(),
        scores,
    }
}

pub fn running_on(meta: &ThreadMeta, harness_name: &str, models: &ModelLists) -> SharedString {
    let mut parts = match harness_logo(meta.harness.as_str()) {
        Some(_) => Vec::new(),
        None => vec![harness_name.to_owned()],
    };
    parts.extend(meta.model.as_ref().map(|id| {
        let listed = models.get(&meta.harness);
        match listed.and_then(|models| models.iter().find(|model| model.id == *id)) {
            Some(model) => model.name.clone(),
            None => id.clone(),
        }
    }));
    let effort = meta.effort.map(composer::effort_label);
    parts.extend(effort.map(str::to_owned));
    parts.extend(meta.toggles.iter().cloned());
    parts.join(" \u{b7} ").into()
}

fn handing_over(runtime: &ChatState) -> Option<String> {
    if !runtime.hands_over() {
        return None;
    }
    let next = runtime.name_of(&runtime.chosen().0);
    Some(match runtime.is_switch_waiting() {
        true => format!("{next} takes over when this turn ends"),
        false => format!("{next} reads this chat with your next message"),
    })
}

impl ThreadView {
    fn render_header(&self, window: &Window, cx: &Context<Self>) -> Div {
        let runtime = self.thread.read(cx).state();
        let machine = self.machine_label(cx);
        let is_reached = machine.is_some() && !self.thread.read(cx).is_offline();
        let can_bring_back = is_reached && runtime.meta().repo.is_some();
        let repo = runtime.meta().repo.clone().map(SharedString::from);
        let branch = runtime.meta().worktree.as_ref();
        let branch = branch.map(|worktree| SharedString::from(worktree.branch.clone()));
        let logo = harness_logo(runtime.meta().harness.as_str());
        let running_on = running_on(runtime.meta(), &runtime.harness_name(), &self.models);
        title_bar()
            .px_6()
            .when(self.sidebar_hidden, |header| {
                header.pl(ui::after_sidebar_toggle(window))
            })
            .when(!self.panel_open, |header| header.pr(px(panel::TOGGLE_ROOM)))
            .gap_3()
            .border_b_1()
            .border_color(theme::border())
            .child(
                div()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap_2()
                    .children(self.family.parent.as_ref().map(family::parent_link))
                    .child(
                        div()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(ui::title_text(self.title(cx)).font_weight(FontWeight::MEDIUM))
                            .child(self.render_menu_button(cx)),
                    ),
            )
            .children([machine, repo, branch].into_iter().flatten().map(|place| {
                div()
                    .flex_none()
                    .max_w(px(REPO_MAX_WIDTH))
                    .truncate()
                    .text_size(px(theme::LABEL_SIZE))
                    .text_color(theme::muted())
                    .child(place)
            }))
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .text_size(px(theme::LABEL_SIZE))
                    .text_color(theme::muted())
                    .children(logo)
                    .child(running_on),
            )
            .children(can_bring_back.then(|| {
                icon_button("bring-back", Icon::Download, "Bring back as a branch")
                    .on_mouse_down(gpui::MouseButton::Left, ui::keep_double_click)
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(ThreadViewEvent::BringBack)))
            }))
    }

    #[cfg(test)]
    pub(crate) fn menu_button_center(&self) -> Point<Pixels> {
        self.menu_button.get().center()
    }

    fn render_menu_button(&self, cx: &Context<Self>) -> Control {
        let seen = self.menu_button.clone();
        let place = canvas(move |bounds, _, _| seen.set(bounds), |_, _, _, _| {})
            .absolute()
            .inset_0();
        icon_button("chat-menu", Icon::More, CHAT_MENU)
            .aria_expanded(self.menu_open)
            .when(self.menu_open, |button| {
                button.without_hint().bg(theme::button())
            })
            .on_mouse_down(gpui::MouseButton::Left, ui::keep_double_click)
            .on_click(cx.listener(|this, _, _, cx| {
                let button = this.menu_button.get();
                let under = point(button.left(), button.bottom() + px(MENU_GAP));
                cx.emit(ThreadViewEvent::MenuRequested(under));
            }))
            .child(place)
    }

    fn machine_label(&self, cx: &App) -> Option<SharedString> {
        let thread = self.thread.read(cx);
        let name = &thread.place()?.name;
        Some(match thread.is_offline() {
            true => format!("{name}, {NOT_CONNECTED}").into(),
            false => name.clone().into(),
        })
    }

    fn render_header_beside(&self, cx: &Context<Self>) -> Div {
        let runtime = self.thread.read(cx).state();
        let is_side_chat = runtime.meta().beside.is_some();
        let is_empty = runtime.transcript().items().is_empty();
        ui::toolbar()
            .gap_2()
            .when(is_side_chat, |toolbar| toolbar.pl_3())
            .when(!is_side_chat, |toolbar| {
                toolbar.child(
                    icon_button("all-subagents", Icon::ArrowLeft, "All subagents").on_click(
                        cx.listener(|_, _, _, cx| cx.emit(ThreadViewEvent::ShowSubagents)),
                    ),
                )
            })
            .children(harness_logo(runtime.meta().harness.as_str()))
            .child(
                ui::title_text(self.title(cx))
                    .flex_1()
                    .font_weight(FontWeight::MEDIUM),
            )
            .when(!is_empty, |toolbar| {
                let outline = runtime.outline();
                toolbar.children(family::progress(runtime.activity(), Some(&outline)))
            })
            .when(!is_empty, |toolbar| {
                toolbar.child(
                    icon_button("open-on-page", Icon::ArrowUpRight, "Open in main view")
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(ThreadViewEvent::OpenOnPage))),
                )
            })
    }
}

impl Render for ThreadView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.follow_what_is_still_asked(cx);
        self.rows.expect(self.expected_heights(cx));
        let standing = self.standing(cx);
        let thread = self.thread.read(cx);
        let runtime = thread.state();
        let can_interrupt = runtime.can_interrupt();
        let turn_active = runtime.transcript().is_turn_active();
        let is_empty = runtime.transcript().items().is_empty();
        let requests = runtime.transcript().requests().to_vec();
        let awaiting_typed_answer = runtime.transcript().text_question().is_some();
        let permission_mode =
            (runtime.capabilities().permission_modes.len() > 1).then(|| runtime.permission_mode());
        let problem = thread.problem();
        let header = match self.beside {
            true => self.render_header_beside(cx).into_any_element(),
            false => self.render_header(window, cx).into_any_element(),
        };

        let transcript = if is_empty {
            let words = match (thread.is_unread(), thread.is_offline()) {
                (false, _) if runtime.meta().beside.is_some() => SIDE_CHAT_IS_EMPTY,
                (true, true) => "This chat can be read once its machine is connected.",
                (true, false) => "Loading\u{2026}",
                (false, _) => "No messages yet.",
            };
            div()
                .flex_1()
                .min_h_0()
                .child(ui::centered_words(words))
                .into_any_element()
        } else {
            let rows = list(
                self.rows.state().clone(),
                cx.processor(|this, index: usize, _window, cx| {
                    ui::set_reply_width(composer::column_room(this.page_width));
                    this.render_item(index, cx)
                }),
            )
            .size_full();
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .child(rows)
                .child(self.watch_standing(standing, cx))
                .child(ui::list_scrollbar(&self.rows))
                .children(self.render_message_arrows(standing, cx))
                .when(standing.far_from_end, |transcript| {
                    transcript.child(self.render_jump_to_end(cx))
                })
                .into_any_element()
        };

        composer::drop_zone(div(), &self.input)
            .flex()
            .flex_col()
            .size_full()
            .min_w_0()
            .bg(theme::background())
            .text_size(px(theme::TEXT_SIZE))
            .child(header)
            .child(transcript)
            .children(problem.map(problem_banner))
            .child(
                div().flex_none().flex().justify_center().child(
                    composer::composer_column()
                        .flex()
                        .flex_col()
                        .gap_3()
                        .pt_2()
                        .pb_3()
                        .children(self.render_requests(&requests, window, cx))
                        .children(self.render_subagents(cx))
                        .children(self.render_background(cx))
                        .children(self.render_queue(cx))
                        .child(self.render_composer(
                            turn_active,
                            can_interrupt,
                            awaiting_typed_answer,
                            permission_mode,
                            window,
                            cx,
                        )),
                ),
            )
    }
}

const REQUESTS_MAX_SHARE: f32 = 0.45;

const REQUEST_DETAIL_MAX_HEIGHT: f32 = 200.;

const REQUEST_FRAME_HEIGHT: f32 = 100.;

const QUEUE_ROW_HEIGHT: f32 = 32.;

const QUEUE_MAX_HEIGHT: f32 = 178.;

const STEERING: &str = "steering";

const SENDING: &str = "sending";

const IN_BACKGROUND: &str = "running in background";

const QUEUE_PAUSED: &str = "Paused. Send one, or write a new message, to go on.";

pub const DIVING: &str = "Diving\u{2026}";

const SHOW_SECONDS_FROM: u64 = 2;

fn redraw_each_second(cx: &Context<ThreadView>) -> Task<()> {
    cx.spawn(async move |this, cx| {
        loop {
            cx.background_executor().timer(Duration::from_secs(1)).await;
            if this.update(cx, |_, cx| cx.notify()).is_err() {
                return;
            }
        }
    })
}

fn seconds_label(time: Duration) -> Option<String> {
    let seconds = time.as_secs();
    (seconds >= SHOW_SECONDS_FROM).then(|| duration_label(seconds * 1000))
}

fn seconds(time: Duration) -> Option<Div> {
    seconds_label(time).map(|label| div().flex_none().child(SharedString::from(label)))
}

pub fn preparing_label(preparing: Preparing) -> &'static str {
    match preparing {
        Preparing::Making => "Making the worktree\u{2026}",
        Preparing::MakingAgain => "Making the worktree again\u{2026}",
        Preparing::Removing => "Removing the worktree\u{2026}",
    }
}

fn now_row(words: Option<&'static str>, working_for: Option<Duration>) -> impl IntoElement {
    div().w_full().flex().justify_center().child(
        composer::column().child(
            div()
                .flex()
                .items_center()
                .gap_1p5()
                .py_1()
                .text_color(theme::muted())
                .when(working_for.is_some(), |row| {
                    row.child(working(px(theme::COMPACT_ICON_SIZE), theme::muted()))
                })
                .children(words)
                .children(working_for.and_then(seconds)),
        ),
    )
}

fn decision_label(decision: Decision) -> &'static str {
    match decision {
        Decision::Accept => "Allow",
        Decision::AcceptForSession => "Allow for this session",
        Decision::AcceptAlways => "Always allow",
        Decision::Decline => "Deny",
    }
}

fn request_heading(text: String) -> impl IntoElement {
    div()
        .font_weight(FontWeight::MEDIUM)
        .child(SharedString::from(text))
}

#[derive(Clone, Copy)]
struct ToolState {
    label: &'static str,
    color: Rgba,
    working: bool,
}

impl ToolState {
    fn of(status: ToolStatus, awaiting: Option<&Request>) -> Option<Self> {
        let waiting = awaiting.map(|request| match request.kind {
            RequestKind::Approval { .. } => "needs approval",
            RequestKind::Question { .. } => "needs your answer",
        });
        let (label, color) = match (waiting, status) {
            (Some(waiting), _) => (waiting, theme::accent()),
            (None, ToolStatus::Succeeded) => return None,
            (None, ToolStatus::Running) => ("running", theme::muted()),
            (None, ToolStatus::Failed) => ("failed", theme::danger()),
            (None, ToolStatus::Denied) => ("denied", theme::danger()),
            (None, ToolStatus::Cancelled) => ("cancelled", theme::muted()),
        };
        Some(Self {
            label,
            color,
            working: waiting.is_none() && status == ToolStatus::Running,
        })
    }

    fn mark(self) -> AnyElement {
        if self.working {
            return working(px(12.), self.color).into_any_element();
        }
        div()
            .flex_none()
            .text_color(self.color)
            .child(self.label)
            .into_any_element()
    }
}

fn step_name(action: &str, subject: &str, state: Option<ToolState>) -> String {
    let mut name = action.to_owned();
    if !subject.is_empty() {
        name.push(' ');
        name.push_str(subject);
    }
    if let Some(state) = state {
        name.push_str(", ");
        name.push_str(state.label);
    }
    name
}

const EDIT_MESSAGE: &str = "Edit message";

const CHAT_MENU: &str = "More";

const MENU_GAP: f32 = 4.;

const USER_MESSAGE: &str = "user-message";

const REPLY: &str = "reply";

const COMPACT_ICON_INSET: f32 = (ui::COMPACT_ICON_BUTTON_SIZE - theme::COMPACT_ICON_SIZE) / 2.;

fn actions_under(id: &str, message: &'static str) -> Stateful<Div> {
    div()
        .id(SharedString::from(format!("actions-{id}")))
        .focusable()
        .on_any_mouse_down(|_, window, _| window.prevent_default())
        .h(px(ui::COMPACT_ICON_BUTTON_SIZE))
        .mt(px(-4.))
        .flex()
        .items_center()
        .gap_1()
        .opacity(0.)
        .in_focus(|actions| actions.opacity(1.))
        .group_hover(message, |actions| actions.opacity(1.))
}

const SIDE_CHAT_IS_EMPTY: &str = "This chat knows what was said in the main one and works in the same folder. What you say here stays out of the main one.";

fn prose_height(text: &str, width: f32) -> f32 {
    let letters = (width / LETTER_WIDTH).max(1.);
    let breaks = text.bytes().filter(|byte| *byte == b'\n').count();
    let lines = (text.len() as f32 / letters).ceil() + breaks as f32;
    lines * theme::PROSE_LINE_HEIGHT
}

const LETTER_WIDTH: f32 = 7.;

const NOTE_LETTER_WIDTH: f32 = 6.;

const NOTE_LINE_HEIGHT: f32 = 18.;

const BUBBLE_SHARE: f32 = 0.8;

const STEP_HEIGHT: f32 = 32.;

const MESSAGE_FRAME_HEIGHT: f32 = 52.;

const FAR_FROM_END: f32 = 240.;

const MESSAGE_ARROW_SIZE: f32 = 22.;

const MESSAGE_ARROWS_PADDING: f32 = 2.;

const MESSAGE_ARROWS_WIDTH: f32 = MESSAGE_ARROW_SIZE + 2. * (MESSAGE_ARROWS_PADDING + 1.);

const MESSAGE_ARROWS_INSET: f32 = 12.;

const REPO_MAX_WIDTH: f32 = 200.;

const TRANSCRIPT_START: f32 = 16.;

const TRANSCRIPT_END: f32 = 16.;

const DETAIL_INDENT: f32 = 22.;

const MONO_SIZE: f32 = 12.;

const MAX_DIFF_LINES: usize = 40;

const MAX_OUTPUT_LINES: usize = 400;

const MAX_OUTPUT_LINE_LENGTH: usize = 2000;

const MAX_OUTPUT_HEIGHT: f32 = 240.;

const MAX_IMAGE_SIZE: (f32, f32) = (480., 320.);

const MAX_ATTACHED_IMAGE_SIZE: (f32, f32) = (320., 240.);

const MAX_THOUGHT_LINES: usize = 3;

fn ruled(body: AnyElement) -> AnyElement {
    div()
        .ml(px(5.))
        .pl_3()
        .border_l_1()
        .border_color(theme::border())
        .child(body)
        .into_any_element()
}

fn step_words(
    description: Option<&str>,
    action: &str,
    subject: &str,
    state: Option<ToolState>,
) -> (String, Div) {
    let line = div().min_w_0().flex().items_center().gap_1p5();
    match description {
        Some(description) => (
            step_name(description, "", state),
            line.child(step_description(description.to_owned())),
        ),
        None => (
            step_name(action, subject, state),
            line.child(step_label(action.to_owned()))
                .when(!subject.is_empty(), |line| {
                    line.child(step_input(subject.to_owned()))
                }),
        ),
    }
}

fn step_description(text: String) -> impl IntoElement {
    div().min_w_0().truncate().child(SharedString::from(text))
}

fn step_label(text: String) -> impl IntoElement {
    div()
        .flex_none()
        .font_weight(FontWeight::MEDIUM)
        .child(SharedString::from(text))
}

fn step_input(text: String) -> impl IntoElement {
    div()
        .min_w_0()
        .truncate()
        .font_family(theme::MONO_FONT)
        .text_size(px(MONO_SIZE))
        .child(SharedString::from(text))
}

fn render_images(item: &Item, runtime: &ChatState) -> Option<AnyElement> {
    let ItemKind::ToolCall { images, .. } = &item.kind else {
        return None;
    };
    (!images.is_empty()).then(|| {
        div()
            .id(SharedString::from(format!("images-{}", item.id)))
            .children(
                images
                    .iter()
                    .enumerate()
                    .map(|(index, image)| render_image(index, image, runtime)),
            )
            .into_any_element()
    })
}

fn first_line(text: &str) -> String {
    text.lines().next().unwrap_or_default().to_owned()
}

fn clipped_output(output: &str) -> (String, usize) {
    let lines: Vec<&str> = output
        .lines()
        .take(MAX_OUTPUT_LINES)
        .map(
            |line| match line.char_indices().nth(MAX_OUTPUT_LINE_LENGTH) {
                Some((end, _)) => &line[..end],
                None => line,
            },
        )
        .collect();
    let hidden = output.lines().count().saturating_sub(lines.len());
    (lines.join("\n"), hidden)
}

fn render_tool_detail(
    index: usize,
    input: &str,
    output: Option<&str>,
    changes: &[FileChange],
    working_dir: &Path,
) -> impl IntoElement {
    let named_by_its_change = matches!(changes, [change] if change.path == input);
    let output = output.map(|output| {
        let (text, hidden) = clipped_output(output);
        div()
            .id(("output", index))
            .max_h(px(MAX_OUTPUT_HEIGHT))
            .overflow_y_scroll()
            .px_3()
            .py_2()
            .border_t_1()
            .border_color(theme::border())
            .text_color(theme::muted())
            .child(SharedString::from(text))
            .when(hidden > 0, |output| {
                output.child(
                    div()
                        .pt_1()
                        .child(SharedString::from(format!("\u{2026} {hidden} more lines"))),
                )
            })
    });
    div()
        .ml(px(DETAIL_INDENT))
        .mb_1()
        .rounded(px(theme::CARD_RADIUS))
        .border_1()
        .border_color(theme::border())
        .bg(theme::surface())
        .overflow_hidden()
        .font_family(theme::MONO_FONT)
        .text_size(px(MONO_SIZE))
        .when(!named_by_its_change, |detail| {
            detail.child(
                div()
                    .px_3()
                    .py_2()
                    .child(SharedString::from(input.to_owned())),
            )
        })
        .children(changes.iter().enumerate().map(|(nth, change)| {
            render_change((index, nth), change, working_dir)
                .when(nth > 0 || !named_by_its_change, |change| {
                    change.border_t_1()
                })
        }))
        .children(output)
}

fn render_change((step, nth): (usize, usize), change: &FileChange, working_dir: &Path) -> Div {
    let link = FileLink::new(Path::new(&change.path), working_dir);
    let id = SharedString::from(format!("changed-{step}-{nth}"));
    let path = control(id, Role::Link, change.path.clone())
        .flex()
        .items_center()
        .gap_2()
        .px_3()
        .py_0p5()
        .hover(|path| path.underline())
        .on_click(move |_, window, cx| {
            window.dispatch_action(Box::new(OpenFile(link.clone())), cx);
        })
        .child(
            icon(Icon::File)
                .size(px(theme::COMPACT_ICON_SIZE))
                .text_color(theme::muted()),
        )
        .child(ui::title_text(change.path.clone()));
    let total = change.diff.lines().count();
    let rows = change.diff.lines().take(MAX_DIFF_LINES).map(|line| {
        let row = div().px_3().child(SharedString::from(line.to_owned()));
        match line.chars().next() {
            Some('+') => row.bg(theme::added()).text_color(theme::success()),
            Some('-') => row.bg(theme::removed()).text_color(theme::danger()),
            _ => row.text_color(theme::muted()),
        }
    });
    let hidden = total.saturating_sub(MAX_DIFF_LINES);
    div()
        .py_1p5()
        .border_color(theme::border())
        .child(path)
        .children(rows)
        .when(hidden > 0, |diff| {
            diff.child(
                div()
                    .px_3()
                    .pt_1()
                    .text_color(theme::muted())
                    .child(SharedString::from(format!("\u{2026} {hidden} more lines"))),
            )
        })
}

fn render_attachments(
    item_id: &str,
    attachments: &[Attachment],
    runtime: &ChatState,
    known: &KnownChats,
) -> impl IntoElement {
    let file_chip = |name: String, folder: Option<String>| {
        attachment_chip(ui::chip_icon(Icon::File), name, folder).into_any_element()
    };
    let mut images = Vec::new();
    let mut chips = Vec::new();
    for attachment in attachments {
        match attachment {
            Attachment::Image { name, file, .. } => match runtime.image_path(file) {
                Some(path) => {
                    let id = ("attached-image", images.len());
                    images.push(ui::open_image(
                        id,
                        name.clone(),
                        path,
                        MAX_ATTACHED_IMAGE_SIZE,
                    ));
                }
                None => chips.push(file_chip(name.clone(), None)),
            },
            Attachment::File { path } => {
                let folder = path.parent().map(paths::abbreviate_home);
                chips.push(file_chip(attachment.name(), folder));
            }
            Attachment::Chat(chat) => {
                let chip = family::chat_chip(chips.len(), chat, known.title_now(chat));
                chips.push(chip.into_any_element());
            }
        }
    }
    let row = || div().flex().flex_wrap().justify_end().gap_2();
    div()
        .id(SharedString::from(format!("attached-{item_id}")))
        .flex()
        .flex_col()
        .items_end()
        .gap_2()
        .when(!images.is_empty(), |shown| {
            shown.child(row().children(images))
        })
        .when(!chips.is_empty(), |shown| {
            shown.child(row().children(chips))
        })
}

fn render_image(index: usize, image: &Image, runtime: &ChatState) -> AnyElement {
    let path = match image {
        Image::Saved { file, .. } => runtime.image_path(file),
        Image::Inline { .. } => None,
    };
    let frame = div().pl(px(DETAIL_INDENT)).py_1();
    match path {
        Some(path) => frame
            .flex()
            .child(ui::open_image(
                ("image", index),
                "image",
                path,
                MAX_IMAGE_SIZE,
            ))
            .into_any_element(),
        None => frame
            .text_size(px(theme::SMALL_SIZE))
            .text_color(theme::muted())
            .child(match (&runtime.meta().machine, image) {
                (Some(_), Image::Saved { .. }) => "An image that has not arrived here yet.",
                _ => "An image came back that could not be saved, so it is not shown.",
            })
            .into_any_element(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_time_is_told_once_it_is_worth_telling() {
        let label = |millis| seconds_label(Duration::from_millis(millis));
        assert_eq!(label(1_999), None);
        assert_eq!(label(2_999).as_deref(), Some("2s"));
        assert_eq!(label(61_500).as_deref(), Some("1m 1s"));
    }

    #[test]
    fn long_output_is_cut_by_lines_and_by_line_length() {
        let (text, hidden) = clipped_output("a\nb");
        assert_eq!((text.as_str(), hidden), ("a\nb", 0));

        let many = "x\n".repeat(MAX_OUTPUT_LINES + 7);
        let (text, hidden) = clipped_output(&many);
        assert_eq!(text.lines().count(), MAX_OUTPUT_LINES);
        assert_eq!(hidden, 7);

        let wide = "\u{e9}".repeat(MAX_OUTPUT_LINE_LENGTH + 5);
        let (text, hidden) = clipped_output(&wide);
        assert_eq!(text.chars().count(), MAX_OUTPUT_LINE_LENGTH);
        assert_eq!(hidden, 0);
    }
}
