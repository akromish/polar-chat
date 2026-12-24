use gpui::{
    Context, Entity, EventEmitter, FocusHandle, Role, SharedString, Subscription, Window, div,
    prelude::*, px,
};
use std::sync::Arc;

use polar_core::{
    CompletedWorktrees, FollowUp, Harness, HarnessId, HarnessRegistry, Machine, Model, ModelScores,
    PermissionChoice, PermissionMode, ThemeChoice, TitleChoice, UpdateChecks, title,
};

use crate::composer;
use crate::dictation::parse_words;
use crate::theme;
use crate::ui::{
    self, Choice, LineInput, LineInputEvent, Placement, TextInput, TextInputEvent, button,
    field_border, harness_logo, menu, modal, popup, segments, switch,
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
    MachineAdded { ssh: String, folder: String },
    MachineRemoved(String),
    MachineRetried(String),
    BrowserAllowed { machine: String, allowed: bool },
    Closed,
}

pub struct MachineRow {
    pub machine: Machine,
    pub status: SharedString,
    pub is_problem: bool,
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
    title_choice: TitleChoice,
    title_harness: Option<Arc<dyn Harness>>,
    title_models: Vec<Model>,
    title_menu_open: bool,
    completed_worktrees: CompletedWorktrees,
    update_checks: UpdateChecks,
    model_scores: ModelScores,
    words: Entity<TextInput>,
    chosen_words: Vec<String>,
    machines: Vec<MachineRow>,
    machine_ssh: Entity<LineInput>,
    machine_folder: Entity<LineInput>,
    machine_problem: Option<SharedString>,
    focus: FocusHandle,
    _words_typed: Subscription,
    _machine_typed: [Subscription; 2],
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
        let machine_ssh = cx.new(|cx| LineInput::new(SSH_NAME, window, cx));
        let machine_folder = cx.new(|cx| LineInput::new(MACHINE_FOLDER, window, cx));
        let _machine_typed = [&machine_ssh, &machine_folder].map(|field| {
            cx.subscribe(field, |this, _, event: &LineInputEvent, cx| match event {
                LineInputEvent::Submitted(_) => this.add_machine(cx),
                LineInputEvent::Changed(_) => {
                    this.machine_problem = None;
                    cx.notify();
                }
                LineInputEvent::Stepped(_) | LineInputEvent::Cancelled => {}
            })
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
            title_choice,
            title_harness: None,
            title_models: Vec::new(),
            title_menu_open: false,
            completed_worktrees,
            update_checks,
            model_scores,
            words,
            chosen_words: dictation_words,
            machines: Vec::new(),
            machine_ssh,
            machine_folder,
            machine_problem: None,
            focus: cx.focus_handle(),
            _words_typed,
            _machine_typed,
        }
    }

    pub fn set_title_source(
        &mut self,
        harness: Option<Arc<dyn Harness>>,
        models: Vec<Model>,
        cx: &mut Context<Self>,
    ) {
        self.title_harness = harness;
        self.title_models = models;
        cx.notify();
    }

    pub fn set_machines(&mut self, machines: Vec<MachineRow>, cx: &mut Context<Self>) {
        self.machines = machines;
        cx.notify();
    }

    fn add_machine(&mut self, cx: &mut Context<Self>) {
        let ssh = self.machine_ssh.read(cx).text(cx);
        let folder = self.machine_folder.read(cx).text(cx);
        if !ssh.trim().is_empty() {
            cx.emit(SettingsEvent::MachineAdded { ssh, folder });
        }
    }

    pub fn machine_added(
        &mut self,
        problem: Option<SharedString>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if problem.is_none() {
            for field in [&self.machine_ssh, &self.machine_folder] {
                field.update(cx, |field, cx| field.set_text("", window, cx));
            }
        }
        self.machine_problem = problem;
        cx.notify();
    }

    #[cfg(test)]
    pub(crate) fn type_machine(
        &mut self,
        ssh: &str,
        folder: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        for (field, text) in [(&self.machine_ssh, ssh), (&self.machine_folder, folder)] {
            field.update(cx, |field, cx| field.set_text(text, window, cx));
        }
        self.add_machine(cx);
    }

    fn render_machine(&self, index: usize, cx: &mut Context<Self>) -> impl IntoElement {
        let MachineRow {
            machine,
            status,
            is_problem,
        } = &self.machines[index];
        let name = SharedString::from(machine.name.clone());
        let told = [machine.ssh.clone(), machine.folder.display().to_string()];
        let (removed, retried) = (machine.name.clone(), machine.name.clone());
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

    fn render_machines(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let rows: Vec<_> = (0..self.machines.len())
            .map(|index| self.render_machine(index, cx).into_any_element())
            .collect();
        let field = |field: &Entity<LineInput>, cx: &Context<Self>| {
            let focused = field.read(cx).is_focused(window, cx);
            div()
                .flex_1()
                .min_w_0()
                .rounded(px(theme::CONTROL_RADIUS))
                .border_1()
                .border_color(field_border(focused))
                .bg(theme::surface())
                .child(field.clone())
        };
        let fields = [
            field(&self.machine_ssh, cx),
            field(&self.machine_folder, cx),
        ];
        div()
            .flex()
            .flex_col()
            .gap_2()
            .py_4()
            .border_b_1()
            .border_color(theme::border())
            .child(setting_name(
                "Machines",
                "Other computers to run chats on, reached with ssh. Install Polar Code there first \
                 with scripts/install-host.sh. Removing one here leaves its chats where they are.",
            ))
            .children(rows)
            .child(
                div().flex().items_center().gap_2().children(fields).child(
                    button("add-machine", "Add")
                        .on_click(cx.listener(|this, _, _, cx| this.add_machine(cx))),
                ),
            )
            .children(self.machine_problem.clone().map(|problem| {
                div()
                    .text_size(px(theme::LABEL_SIZE))
                    .text_color(theme::danger())
                    .child(problem)
            }))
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
        if self.title_choice != choice {
            self.title_choice = choice.clone();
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
    pub(crate) fn open_title_menu(&mut self, cx: &mut Context<Self>) {
        self.title_menu_open = true;
        cx.notify();
    }

    #[cfg(test)]
    pub(crate) fn title_label(&self) -> String {
        let (label, detail) = self.title_trigger_text();
        match detail {
            Some(detail) => format!("{label} {detail}"),
            None => label.to_string(),
        }
    }

    fn title_model(&self) -> Option<polar_core::ModelChoice> {
        let harness = self.title_harness.as_ref()?;
        title::model_for(&self.title_choice, harness.as_ref(), &self.title_models)
    }

    fn model_name(&self, id: &str) -> SharedString {
        match self.title_models.iter().find(|model| model.id == id) {
            Some(model) => model.name.clone().into(),
            None => id.to_owned().into(),
        }
    }

    fn title_trigger_text(&self) -> (SharedString, Option<SharedString>) {
        match self.title_model() {
            Some(choice) => (
                self.model_name(&choice.model),
                choice
                    .effort
                    .map(|effort| composer::effort_label(effort).into()),
            ),
            None => (TITLES_OFF.into(), None),
        }
    }

    fn render_title_model(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (label, detail) = self.title_trigger_text();
        let trigger = composer::picker(
            "title-model",
            "Title model",
            None::<gpui::Div>,
            label,
            detail,
            theme::text(),
        )
        .border_1()
        .border_color(theme::border())
        .on_click(cx.listener(|this, _, _, cx| {
            let open = !this.title_menu_open;
            this.close_menus();
            this.title_menu_open = open;
            cx.notify();
        }));

        div()
            .relative()
            .flex_none()
            .child(trigger)
            .when(self.title_menu_open, |wrapper| {
                let chosen = self.title_model().map(|choice| choice.model);
                let harness_default = self
                    .title_harness
                    .as_ref()
                    .and_then(|harness| harness.title_model())
                    .map(|choice| choice.model);
                let mut ids: Vec<String> = self
                    .title_models
                    .iter()
                    .map(|model| model.id.clone())
                    .collect();
                if let Some(default) = &harness_default
                    && !ids.contains(default)
                {
                    ids.insert(0, default.clone());
                }
                let mut rows: Vec<Choice> = ids
                    .iter()
                    .map(|id| {
                        let model = self.title_models.iter().find(|model| model.id == *id);
                        let mut row = Choice::new(self.model_name(id))
                            .badge((harness_default.as_ref() == Some(id)).then_some("Default"))
                            .selected(chosen.as_ref() == Some(id));
                        if let Some(model) = model.filter(|model| !model.description.is_empty()) {
                            row = row.description(model.description.clone());
                        }
                        row
                    })
                    .collect();
                rows.push(
                    Choice::new(TITLES_OFF)
                        .description("Keep the first line of the first message.")
                        .selected(chosen.is_none()),
                );
                let pick = cx.listener(move |this, index: &usize, _, cx| {
                    let choice = match ids.get(*index) {
                        Some(id) if harness_default.as_ref() == Some(id) => {
                            TitleChoice::HarnessDefault
                        }
                        Some(id) => TitleChoice::Model(id.clone()),
                        None => TitleChoice::Off,
                    };
                    this.choose_title_model(choice, cx);
                });
                let dismiss = cx.listener(|this, _, _, cx| {
                    this.title_menu_open = false;
                    cx.notify();
                });
                wrapper.child(popup(
                    Placement::BelowRight,
                    menu("Title model", None, rows, pick),
                    window,
                    dismiss,
                ))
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
        let (label, color) = match self.permission_choice {
            PermissionChoice::LastUsed => (LAST_USED, theme::text()),
            PermissionChoice::Mode(PermissionMode::FullAccess) => (
                composer::permission_label(PermissionMode::FullAccess),
                theme::danger(),
            ),
            PermissionChoice::Mode(mode) => (composer::permission_label(mode), theme::text()),
        };
        let trigger = composer::picker(
            "default-permission-mode",
            "Default permissions",
            None::<gpui::Div>,
            label,
            None,
            color,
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
                                .description("The mode of your most recent chat."),
                            PermissionChoice::Mode(mode) => {
                                Choice::new(composer::permission_label(*mode))
                                    .description(composer::permission_description(*mode))
                                    .danger(*mode == PermissionMode::FullAccess)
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

const SSH_NAME: &str = "Name for ssh, such as me@pc";

const MACHINE_FOLDER: &str = "Folder with your repos, such as ~/git";

const TITLES_OFF: &str = "Off";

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

fn row(
    title: &'static str,
    description: &'static str,
    control: impl IntoElement,
) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .gap_6()
        .py_4()
        .border_b_1()
        .border_color(theme::border())
        .child(setting_name(title, description).flex_1())
        .child(control)
}

impl Render for SettingsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let view = cx.entity().downgrade();
        let words_border = field_border(self.words.read(cx).is_focused(window, cx));
        let rows = div()
            .id("settings-rows")
            .size_full()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_2()
            .child(row(
                "Appearance",
                "Light or dark, or whichever the system is using.",
                self.render_theme_choice(cx),
            ))
            .child(row(
                "Default harness",
                "What a new chat starts on. You can still change it for each chat.",
                self.render_default_harness(window, cx),
            ))
            .child(row(
                "Default permissions",
                "How much a new chat may do without asking. You can still change it for each chat.",
                self.render_permission_mode(window, cx),
            ))
            .child(row(
                "Messages while working",
                "Steer adds a message to the turn that is running. Queue sends it after. \u{2318}Return does the other.",
                self.render_follow_up(cx),
            ))
            .child(row(
                "Title model",
                "Names each new chat from its first message, using the default harness.",
                self.render_title_model(window, cx),
            ))
            .child(row(
                "Worktrees of completed chats",
                "Put away removes one after a day, if nothing in it would be lost. The chat\u{2019}s next message makes it again.",
                self.render_completed_worktrees(cx),
            ))
            .child(row(
                "Look for harness updates",
                "Asks once an hour, where your harnesses are released, whether there is a newer version.",
                self.render_update_checks(cx),
            ))
            .child(row(
                "Coding scores",
                "Shows in the model menu how well each model does as a coding agent. Asks OpenRouter once a day for scores by Artificial Analysis.",
                self.render_model_scores(cx),
            ))
            .child(self.render_machines(window, cx))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .py_4()
                    .child(setting_name(
                        "Dictation words",
                        "Names to expect when you dictate, separated by commas. The names of your projects are added for you.",
                    ))
                    .child(
                        div()
                            .px_1()
                            .py_0p5()
                            .rounded(px(theme::CONTROL_RADIUS))
                            .border_1()
                            .border_color(words_border)
                            .bg(theme::surface())
                            .child(self.words.clone()),
                    ),
            );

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
