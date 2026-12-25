use gpui::{
    Context, Div, Entity, EventEmitter, FocusHandle, FontWeight, Role, SharedString, Stateful,
    Subscription, Window, div, prelude::*, px,
};
use std::rc::Rc;

use polar_core::{
    CompletedWorktrees, FollowUp, HarnessId, HarnessRegistry, Machine, ModelScores,
    PermissionChoice, PermissionMode, ThemeChoice, TitleChoice, UpdateChecks,
};
use polar_engine::ModelLists;

use crate::composer;
use crate::dictation::parse_words;
use crate::model_menu::{Change, ModelMenuEvent, ModelPicker};
use crate::search_menu::{self, Searched};
use crate::theme;
use crate::title_source::{TITLES_OFF, TitleSource};
use crate::ui::{
    self, Choice, Icon, LineInputEvent, Placement, TextInput, TextInputEvent, button, field_border,
    harness_logo, menu, modal, popup, segments, switch,
};

pub enum SettingsEvent {
    ThemeChosen(ThemeChoice),
    DefaultHarnessChosen(Option<HarnessId>),
    PermissionModeChosen(PermissionChoice),
    FollowUpChosen(FollowUp),
    TitleModelChosen(TitleChoice),
    CompletedWorktreesChosen(CompletedWorktrees),
    UpdateChecksChosen(UpdateChecks),
    ModelScoresChosen(ModelScores),
    DictationWordsChosen(Vec<String>),
    MachineWanted,
    MachineUpdated(String),
    MachineRemoved(String),
    MachineRetried(String),
    BrowserAllowed { machine: String, allowed: bool },
    Closed,
}

pub struct MachineRow {
    pub machine: Machine,
    pub status: SharedString,
    pub is_problem: bool,
    pub offer: Option<&'static str>,
}

pub struct SavedChoices {
    pub theme: ThemeChoice,
    pub default_harness: Option<HarnessId>,
    pub permission_choice: PermissionChoice,
    pub follow_up: FollowUp,
    pub title_choice: TitleChoice,
    pub completed_worktrees: CompletedWorktrees,
    pub update_checks: UpdateChecks,
    pub model_scores: ModelScores,
    pub dictation_words: Vec<String>,
}

pub struct SettingsView {
    theme: ThemeChoice,
    default_harness: Option<HarnessId>,
    harnesses: Vec<(HarnessId, SharedString)>,
    harness_menu_open: bool,
    permission_choice: PermissionChoice,
    permission_modes: Vec<PermissionMode>,
    permission_menu_open: bool,
    follow_up: FollowUp,
    titles: TitleSource,
    title_picker: ModelPicker,
    title_menu_open: bool,
    completed_worktrees: CompletedWorktrees,
    update_checks: UpdateChecks,
    model_scores: ModelScores,
    words: Entity<TextInput>,
    chosen_words: Vec<String>,
    machines: Vec<MachineRow>,
    focus: FocusHandle,
    _title_search: Subscription,
    _words_typed: Subscription,
}

impl EventEmitter<SettingsEvent> for SettingsView {}

impl SettingsView {
    pub fn new(
        saved: SavedChoices,
        harnesses: &HarnessRegistry,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let SavedChoices {
            theme,
            default_harness,
            permission_choice,
            follow_up,
            title_choice,
            completed_worktrees,
            update_checks,
            model_scores,
            dictation_words,
        } = saved;
        let titles = TitleSource::new(title_choice, default_harness.clone(), harnesses.clone());
        let title_picker = ModelPicker::new(window, cx);
        let _title_search = cx.subscribe_in(
            title_picker.input(),
            window,
            |this, _, event: &LineInputEvent, window, cx| {
                this.search_title_models(event, window, cx)
            },
        );
        let permission_modes = PermissionMode::ALL
            .into_iter()
            .filter(|mode| {
                harnesses
                    .iter()
                    .any(|harness| harness.capabilities().permission_modes.contains(mode))
            })
            .collect();
        let harnesses: Vec<(HarnessId, SharedString)> = harnesses
            .iter()
            .map(|harness| (harness.id(), harness.name().to_owned().into()))
            .collect();
        let words = cx.new(|cx| {
            let mut input =
                TextInput::new("GPUI, serde, Better Auth", 1, window, cx).named("Dictation words");
            input.set_text(&dictation_words.join(", "), window, cx);
            input
        });
        let _words_typed = cx.subscribe(&words, |this, words, event: &TextInputEvent, cx| {
            if let TextInputEvent::Changed = event {
                let typed = parse_words(&words.read(cx).text(cx));
                if this.chosen_words != typed {
                    this.chosen_words = typed.clone();
                    cx.emit(SettingsEvent::DictationWordsChosen(typed));
                }
            }
        });
        Self {
            theme,
            default_harness: default_harness
                .filter(|wanted| harnesses.iter().any(|(id, _)| id == wanted)),
            harnesses,
            harness_menu_open: false,
            permission_choice,
            permission_modes,
            permission_menu_open: false,
            follow_up,
            titles,
            title_picker,
            title_menu_open: false,
            completed_worktrees,
            update_checks,
            model_scores,
            words,
            chosen_words: dictation_words,
            machines: Vec::new(),
            focus: cx.focus_handle(),
            _title_search,
            _words_typed,
        }
    }

    pub fn set_title_source(
        &mut self,
        chat_harness: Option<HarnessId>,
        models: Rc<ModelLists>,
        cx: &mut Context<Self>,
    ) {
        self.titles.learn(chat_harness, models);
        cx.notify();
    }

    pub fn set_machines(&mut self, machines: Vec<MachineRow>, cx: &mut Context<Self>) {
        self.machines = machines;
        cx.notify();
    }

    fn render_machine(&self, index: usize, cx: &mut Context<Self>) -> impl IntoElement {
        let MachineRow {
            machine,
            status,
            is_problem,
            offer,
        } = &self.machines[index];
        let name = SharedString::from(machine.name.clone());
        let told = [machine.ssh.clone(), machine.folder.display().to_string()];
        let (removed, retried) = (machine.name.clone(), machine.name.clone());
        let updated = machine.name.clone();
        let (asked, allowed) = (machine.name.clone(), !machine.browser);
        div()
            .id(("machine", index))
            .role(Role::Group)
            .aria_label(name.clone())
            .flex()
            .flex_col()
            .gap_1()
            .p_3()
            .rounded(px(theme::CARD_RADIUS))
            .border_1()
            .border_color(theme::border())
            .bg(theme::surface())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(ui::title_text(name).flex_none())
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(theme::LABEL_SIZE))
                            .text_color(theme::muted())
                            .child(told.join(" \u{b7} ")),
                    )
                    .children(offer.map(|offer| {
                        button(("update-machine", index), offer).on_click(cx.listener(
                            move |_, _, _, cx| {
                                cx.emit(SettingsEvent::MachineUpdated(updated.clone()));
                            },
                        ))
                    }))
                    .when(*is_problem, |row| {
                        row.child(button(("retry-machine", index), "Try again").on_click(
                            cx.listener(move |_, _, _, cx| {
                                cx.emit(SettingsEvent::MachineRetried(retried.clone()));
                            }),
                        ))
                    })
                    .child(
                        button(("remove-machine", index), "Remove").on_click(cx.listener(
                            move |_, _, _, cx| {
                                cx.emit(SettingsEvent::MachineRemoved(removed.clone()));
                            },
                        )),
                    ),
            )
            .child(
                div()
                    .text_size(px(theme::LABEL_SIZE))
                    .text_color(match is_problem {
                        true => theme::danger(),
                        false => theme::muted(),
                    })
                    .child(status.clone()),
            )
            .child(
                div().flex().child(
                    switch(
                        ("machine-browser", index),
                        "Its chats may use the browser on this Mac",
                        machine.browser,
                    )
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.emit(SettingsEvent::BrowserAllowed {
                            machine: asked.clone(),
                            allowed,
                        });
                    })),
                ),
            )
    }

    fn render_machines(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let rows: Vec<_> = (0..self.machines.len())
            .map(|index| self.render_machine(index, cx).into_any_element())
            .collect();
        section("machines", "Machines")
            .child(section_means(
                "Other computers to run chats on, reached with ssh. Removing one here leaves its \
                 chats where they are.",
            ))
            .children(rows)
            .child(
                div()
                    .flex()
                    .child(button("add-machine", "Add a machine\u{2026}").on_click(
                        cx.listener(|_, _, _, cx| cx.emit(SettingsEvent::MachineWanted)),
                    )),
            )
    }

    pub fn focus_handle(&self) -> FocusHandle {
        self.focus.clone()
    }

    fn close_menus(&mut self) {
        self.harness_menu_open = false;
        self.permission_menu_open = false;
        self.title_menu_open = false;
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        self.close_menus();
        cx.emit(SettingsEvent::Closed);
        cx.notify();
    }

    pub(crate) fn choose_theme(&mut self, theme: ThemeChoice, cx: &mut Context<Self>) {
        if self.theme != theme {
            self.theme = theme;
            cx.emit(SettingsEvent::ThemeChosen(theme));
        }
        cx.notify();
    }

    pub(crate) fn choose_default_harness(
        &mut self,
        harness: Option<HarnessId>,
        cx: &mut Context<Self>,
    ) {
        self.harness_menu_open = false;
        if self.default_harness != harness {
            self.default_harness = harness.clone();
            self.titles.default_harness = harness.clone();
            cx.emit(SettingsEvent::DefaultHarnessChosen(harness));
        }
        cx.notify();
    }

    pub(crate) fn choose_permission_mode(
        &mut self,
        choice: PermissionChoice,
        cx: &mut Context<Self>,
    ) {
        self.permission_menu_open = false;
        if self.permission_choice != choice {
            self.permission_choice = choice;
            cx.emit(SettingsEvent::PermissionModeChosen(choice));
        }
        cx.notify();
    }

    pub(crate) fn choose_follow_up(&mut self, follow_up: FollowUp, cx: &mut Context<Self>) {
        if self.follow_up != follow_up {
            self.follow_up = follow_up;
            cx.emit(SettingsEvent::FollowUpChosen(follow_up));
        }
        cx.notify();
    }

    pub(crate) fn choose_title_model(&mut self, choice: TitleChoice, cx: &mut Context<Self>) {
        self.title_menu_open = false;
        if self.titles.choice != choice {
            self.titles.choice = choice.clone();
            cx.emit(SettingsEvent::TitleModelChosen(choice));
        }
        cx.notify();
    }

    pub(crate) fn choose_completed_worktrees(
        &mut self,
        choice: CompletedWorktrees,
        cx: &mut Context<Self>,
    ) {
        if self.completed_worktrees != choice {
            self.completed_worktrees = choice;
            cx.emit(SettingsEvent::CompletedWorktreesChosen(choice));
        }
        cx.notify();
    }

    pub(crate) fn choose_model_scores(&mut self, choice: ModelScores, cx: &mut Context<Self>) {
        if self.model_scores != choice {
            self.model_scores = choice;
            cx.emit(SettingsEvent::ModelScoresChosen(choice));
        }
        cx.notify();
    }

    pub(crate) fn choose_update_checks(&mut self, choice: UpdateChecks, cx: &mut Context<Self>) {
        if self.update_checks != choice {
            self.update_checks = choice;
            cx.emit(SettingsEvent::UpdateChecksChosen(choice));
        }
        cx.notify();
    }

    #[cfg(test)]
    pub(crate) fn words_input(&self) -> Entity<TextInput> {
        self.words.clone()
    }

    #[cfg(test)]
    pub(crate) fn title_label(&self) -> String {
        let (_, label, detail) = self.titles.shown();
        match detail {
            Some(detail) => format!("{label} {detail}"),
            None => label.to_string(),
        }
    }

    pub(crate) fn open_title_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_menus();
        self.title_menu_open = true;
        self.title_picker.open(&self.titles.offer(), window, cx);
        cx.notify();
    }

    #[cfg(test)]
    pub(crate) fn browse_title_models(
        &mut self,
        harness: HarnessId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.handle_title_menu(&ModelMenuEvent::Browse(harness), window, cx);
    }

    fn close_title_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.title_menu_open = false;
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn change_title_model(&mut self, change: Change, window: &mut Window, cx: &mut Context<Self>) {
        let Change::Model(harness, Some(model)) = change else {
            return;
        };
        self.choose_title_model(self.titles.choice_of(harness, model), cx);
        self.close_title_menu(window, cx);
    }

    fn handle_title_menu(
        &mut self,
        event: &ModelMenuEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let offer = self.titles.offer();
        if let Some(change) = self.title_picker.handle(event, &offer, window, cx) {
            self.change_title_model(change, window, cx);
        }
        cx.notify();
    }

    fn search_title_models(
        &mut self,
        event: &LineInputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.title_picker.typed(event, &self.titles.offer()) {
            Some(Searched::Chose(change)) => self.change_title_model(change, window, cx),
            Some(Searched::Cancelled) => self.close_title_menu(window, cx),
            None => {}
        }
        cx.notify();
    }

    fn render_title_model(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (harness, label, detail) = self.titles.shown();
        let logo = harness.and_then(|harness| harness_logo(harness.as_str()));
        let trigger = composer::picker(
            "title-model",
            "Title model",
            logo,
            label,
            detail,
            theme::text(),
        )
        .border_1()
        .border_color(theme::border())
        .on_click(cx.listener(|this, _, window, cx| this.open_title_menu(window, cx)));

        let wrapper = div().relative().flex_none().child(trigger);
        wrapper.when(self.title_menu_open, |wrapper| {
            let off = search_menu::row(
                "titles-off",
                TITLES_OFF.into(),
                format!("{TITLES_OFF}, {TITLES_OFF_MEANS}").into(),
                Some(div().text_color(theme::muted()).child(TITLES_OFF_MEANS)),
                None,
                self.titles.is_off(),
            )
            .on_click(cx.listener(|this, _, window, cx| {
                this.choose_title_model(TitleChoice::Off, cx);
                this.close_title_menu(window, cx);
            }));
            let menu = self.title_picker.menu(
                &self.titles.offer(),
                Some(
                    div()
                        .id("titles")
                        .role(Role::Menu)
                        .aria_label("Naming")
                        .child(off),
                ),
                cx.listener(|this, event: &ModelMenuEvent, window, cx| {
                    this.handle_title_menu(event, window, cx)
                }),
            );
            let dismiss = cx.listener(|this, _, window, cx| this.close_title_menu(window, cx));
            wrapper.child(popup(Placement::BelowRight, menu, window, dismiss))
        })
    }

    #[cfg(test)]
    pub(crate) fn open_harness_menu(&mut self, cx: &mut Context<Self>) {
        self.harness_menu_open = true;
        cx.notify();
    }

    fn render_theme_choice(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let options = [
            (ThemeChoice::System, "System"),
            (ThemeChoice::Light, "Light"),
            (ThemeChoice::Dark, "Dark"),
        ];
        let this = cx.entity();
        segments(
            "theme",
            "Appearance",
            &options,
            self.theme,
            move |choice, _, cx| this.update(cx, |this, cx| this.choose_theme(choice, cx)),
        )
    }

    fn render_follow_up(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let options = [(FollowUp::Steer, "Steer"), (FollowUp::Queue, "Queue")];
        let this = cx.entity();
        segments(
            "follow-up",
            "Messages while working",
            &options,
            self.follow_up,
            move |choice, _, cx| this.update(cx, |this, cx| this.choose_follow_up(choice, cx)),
        )
    }

    fn render_completed_worktrees(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let options = [
            (CompletedWorktrees::PutAway, "Put away"),
            (CompletedWorktrees::Keep, "Keep"),
        ];
        let this = cx.entity();
        segments(
            "completed-worktrees",
            "Worktrees of completed chats",
            &options,
            self.completed_worktrees,
            move |choice, _, cx| {
                this.update(cx, |this, cx| this.choose_completed_worktrees(choice, cx))
            },
        )
    }

    fn render_model_scores(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let options = [(ModelScores::On, "On"), (ModelScores::Off, "Off")];
        let this = cx.entity();
        segments(
            "model-scores",
            "Coding scores",
            &options,
            self.model_scores,
            move |choice, _, cx| this.update(cx, |this, cx| this.choose_model_scores(choice, cx)),
        )
    }

    fn render_update_checks(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let options = [(UpdateChecks::On, "On"), (UpdateChecks::Off, "Off")];
        let this = cx.entity();
        segments(
            "update-checks",
            "Look for harness updates",
            &options,
            self.update_checks,
            move |choice, _, cx| this.update(cx, |this, cx| this.choose_update_checks(choice, cx)),
        )
    }

    #[cfg(test)]
    pub(crate) fn open_permission_menu(&mut self, cx: &mut Context<Self>) {
        self.permission_menu_open = true;
        cx.notify();
    }

    fn render_permission_mode(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (lead, label) = match self.permission_choice {
            PermissionChoice::LastUsed => (None, LAST_USED),
            PermissionChoice::Mode(mode) => (Some(composer::permission_icon(mode)), mode.label()),
        };
        let trigger = composer::picker(
            "default-permission-mode",
            "Default permissions",
            lead,
            label,
            None,
            theme::text(),
        )
        .border_1()
        .border_color(theme::border())
        .on_click(cx.listener(|this, _, _, cx| {
            let open = !this.permission_menu_open;
            this.close_menus();
            this.permission_menu_open = open;
            cx.notify();
        }));

        div()
            .relative()
            .flex_none()
            .child(trigger)
            .when(self.permission_menu_open, |wrapper| {
                let mut choices = vec![PermissionChoice::LastUsed];
                choices.extend(
                    self.permission_modes
                        .iter()
                        .copied()
                        .map(PermissionChoice::Mode),
                );
                let rows = choices
                    .iter()
                    .map(|choice| {
                        let row = match choice {
                            PermissionChoice::LastUsed => Choice::new(LAST_USED)
                                .lead(Some(
                                    ui::icon(Icon::Clock)
                                        .size(px(theme::COMPACT_ICON_SIZE))
                                        .text_color(theme::muted()),
                                ))
                                .description("The mode of your most recent chat."),
                            PermissionChoice::Mode(mode) => {
                                composer::permission_choice(*mode, None)
                            }
                        };
                        row.selected(*choice == self.permission_choice)
                    })
                    .collect();
                let pick = cx.listener(move |this, index: &usize, _, cx| {
                    if let Some(choice) = choices.get(*index) {
                        this.choose_permission_mode(*choice, cx);
                    }
                });
                let dismiss = cx.listener(|this, _, _, cx| {
                    this.permission_menu_open = false;
                    cx.notify();
                });
                wrapper.child(popup(
                    Placement::BelowRight,
                    menu("Default permissions", None, rows, pick),
                    window,
                    dismiss,
                ))
            })
    }

    fn render_default_harness(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let current = self
            .default_harness
            .as_ref()
            .and_then(|wanted| self.harnesses.iter().find(|(id, _)| id == wanted));
        let (logo, label) = match current {
            Some((id, name)) => (harness_logo(id.as_str()), name.clone()),
            None => (None, LAST_USED.into()),
        };
        let trigger = composer::picker(
            "default-harness",
            "Default harness",
            logo,
            label,
            None,
            theme::text(),
        )
        .border_1()
        .border_color(theme::border())
        .on_click(cx.listener(|this, _, _, cx| {
            let open = !this.harness_menu_open;
            this.close_menus();
            this.harness_menu_open = open;
            cx.notify();
        }));

        div()
            .relative()
            .flex_none()
            .child(trigger)
            .when(self.harness_menu_open, |wrapper| {
                let mut rows = vec![
                    Choice::new(LAST_USED)
                        .description("Whichever harness you started your last chat with.")
                        .selected(current.is_none()),
                ];
                rows.extend(self.harnesses.iter().map(|(id, name)| {
                    Choice::new(name.clone())
                        .lead(harness_logo(id.as_str()))
                        .selected(self.default_harness.as_ref() == Some(id))
                }));
                let harnesses = self.harnesses.clone();
                let pick = cx.listener(move |this, index: &usize, _, cx| {
                    let harness = index
                        .checked_sub(1)
                        .and_then(|position| harnesses.get(position))
                        .map(|(id, _)| id.clone());
                    this.choose_default_harness(harness, cx);
                });
                let dismiss = cx.listener(|this, _, _, cx| {
                    this.harness_menu_open = false;
                    cx.notify();
                });
                wrapper.child(popup(
                    Placement::BelowRight,
                    menu("Default harness", None, rows, pick),
                    window,
                    dismiss,
                ))
            })
    }
}

const TITLES_OFF_MEANS: &str = "Keep the first line of the first message";

const LAST_USED: &str = "Last used";

fn setting_name(title: &'static str, description: &'static str) -> gpui::Div {
    div()
        .min_w_0()
        .flex()
        .flex_col()
        .gap_0p5()
        .child(title)
        .child(
            div()
                .text_size(px(theme::LABEL_SIZE))
                .text_color(theme::muted())
                .child(description),
        )
}

fn section(id: &'static str, name: &'static str) -> Stateful<Div> {
    div()
        .id(id)
        .role(Role::Group)
        .aria_label(name)
        .flex_none()
        .flex()
        .flex_col()
        .gap_2()
        .child(
            div()
                .px_1()
                .text_size(px(theme::LABEL_SIZE))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme::muted())
                .child(name),
        )
}

fn section_means(means: &'static str) -> Div {
    div()
        .px_1()
        .text_size(px(theme::LABEL_SIZE))
        .text_color(theme::muted())
        .child(means)
}

fn card(rows: Vec<Div>) -> Div {
    let ruled = rows.into_iter().enumerate().map(|(index, row)| {
        row.when(index > 0, |row| {
            row.border_t_1().border_color(theme::border())
        })
    });
    div()
        .flex()
        .flex_col()
        .rounded(px(theme::CARD_RADIUS))
        .border_1()
        .border_color(theme::border())
        .bg(theme::surface())
        .children(ruled)
}

fn row(title: &'static str, description: &'static str, control: impl IntoElement) -> Div {
    div()
        .flex()
        .items_center()
        .gap_6()
        .px_4()
        .py_3()
        .child(setting_name(title, description).flex_1())
        .child(control)
}

impl Render for SettingsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let view = cx.entity().downgrade();
        let words_border = field_border(self.words.read(cx).is_focused(window, cx));
        let general = section("general", "General").child(card(vec![
            row(
                "Appearance",
                "Light or dark, or whichever the system is using.",
                self.render_theme_choice(cx),
            ),
            row(
                "Look for harness updates",
                "Asks once an hour, where your harnesses are released, whether there is a newer version.",
                self.render_update_checks(cx),
            ),
            row(
                "Coding scores",
                "Shows in the model menu how well each model does as a coding agent. Asks OpenRouter once a day for scores by Artificial Analysis.",
                self.render_model_scores(cx),
            ),
        ]));
        let chats = section("chats", "Chats").child(card(vec![
            row(
                "Default harness",
                "What a new chat starts on. You can still change it for each chat.",
                self.render_default_harness(window, cx),
            ),
            row(
                "Default permissions",
                "How much a new chat may do without asking. You can still change it for each chat.",
                self.render_permission_mode(window, cx),
            ),
            row(
                "Title model",
                "Names each new chat from its first message. It need not be the harness the chat runs on.",
                self.render_title_model(window, cx),
            ),
            row(
                "Messages while working",
                "Steer adds a message to the turn that is running. Queue sends it after. \u{2318}Return does the other.",
                self.render_follow_up(cx),
            ),
            row(
                "Worktrees of completed chats",
                "Put away removes one after a day, if nothing in it would be lost. The chat\u{2019}s next message makes it again.",
                self.render_completed_worktrees(cx),
            ),
        ]));
        let dictation = section("dictation", "Dictation").child(card(vec![
            div()
                .flex()
                .flex_col()
                .gap_2()
                .px_4()
                .py_3()
                .child(setting_name(
                    "Words to expect",
                    "Names to expect when you dictate, separated by commas. The names of your projects are added for you.",
                ))
                .child(
                    div()
                        .px_1()
                        .py_0p5()
                        .rounded(px(theme::CONTROL_RADIUS))
                        .border_1()
                        .border_color(words_border)
                        .bg(theme::background())
                        .child(self.words.clone()),
                ),
        ]));
        let rows = div()
            .id("settings-rows")
            .size_full()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_6()
            .pt_2()
            .pb_4()
            .child(general)
            .child(chats)
            .child(self.render_machines(cx))
            .child(dictation);

        let menu_open = self.harness_menu_open || self.permission_menu_open || self.title_menu_open;
        modal(
            "Settings",
            &self.focus,
            menu_open,
            move |_, cx| {
                view.update(cx, |this, cx| this.close(cx)).ok();
            },
            div().child(rows),
        )
    }
}
