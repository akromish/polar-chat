use gpui::{
    Context, Entity, EventEmitter, FocusHandle, FontWeight, KeyDownEvent, MouseButton,
    SharedString, Subscription, Window, div, prelude::*, px, relative,
};
use std::sync::Arc;

use polar_core::{
    Harness, HarnessId, HarnessRegistry, Model, PermissionChoice, PermissionMode, ThemeChoice,
    TitleChoice, title,
};

use crate::composer;
use crate::dictation::parse_words;
use crate::theme;
use crate::ui::{
    Choice, Icon, Placement, TextInput, TextInputEvent, harness_logo, icon, menu, popup,
    title_bar_over_dialog,
};

pub enum SettingsEvent {
    ThemeChosen(ThemeChoice),
    DefaultHarnessChosen(Option<HarnessId>),
    PermissionModeChosen(PermissionChoice),
    TitleModelChosen(TitleChoice),
    DictationWordsChosen(Vec<String>),
    Closed,
}

pub struct SavedChoices {
    pub theme: ThemeChoice,
    pub default_harness: Option<HarnessId>,
    pub permission_choice: PermissionChoice,
    pub title_choice: TitleChoice,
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
    title_choice: TitleChoice,
    title_harness: Option<Arc<dyn Harness>>,
    title_models: Vec<Model>,
    title_menu_open: bool,
    words: Entity<TextInput>,
    chosen_words: Vec<String>,
    focus: FocusHandle,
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
            title_choice,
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
            let mut input = TextInput::new("GPUI, serde, Better Auth", 1, window, cx);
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
            title_choice,
            title_harness: None,
            title_models: Vec::new(),
            title_menu_open: false,
            words,
            chosen_words: dictation_words,
            focus: cx.focus_handle(),
            _words_typed,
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

    pub(crate) fn choose_title_model(&mut self, choice: TitleChoice, cx: &mut Context<Self>) {
        self.title_menu_open = false;
        if self.title_choice != choice {
            self.title_choice = choice.clone();
            cx.emit(SettingsEvent::TitleModelChosen(choice));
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
                    menu(None, rows, pick),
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
        div()
            .flex()
            .flex_none()
            .p_0p5()
            .gap_0p5()
            .rounded_lg()
            .bg(theme::button())
            .children(
                options
                    .into_iter()
                    .enumerate()
                    .map(|(index, (choice, label))| {
                        let chosen = self.theme == choice;
                        div()
                            .id(("theme", index))
                            .px_3()
                            .py_1()
                            .rounded_md()
                            .cursor_pointer()
                            .text_sm()
                            .when(chosen, |option| option.bg(theme::surface()))
                            .when(!chosen, |option| {
                                option
                                    .text_color(theme::muted())
                                    .hover(|style| style.text_color(theme::text()))
                            })
                            .on_click(
                                cx.listener(move |this, _, _, cx| this.choose_theme(choice, cx)),
                            )
                            .child(label)
                    }),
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
                    menu(None, rows, pick),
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
        let trigger = composer::picker("default-harness", logo, label, None, theme::text())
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
                    menu(None, rows, pick),
                    window,
                    dismiss,
                ))
            })
    }
}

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
                .text_sm()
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
        let header = div()
            .flex()
            .flex_none()
            .items_center()
            .justify_between()
            .child(
                div()
                    .text_xl()
                    .font_weight(FontWeight::MEDIUM)
                    .child("Settings"),
            )
            .child(
                div()
                    .id("close-settings")
                    .p_1p5()
                    .rounded_md()
                    .cursor_pointer()
                    .hover(|style| style.bg(theme::button()))
                    .on_click(cx.listener(|this, _, _, cx| this.close(cx)))
                    .child(icon(Icon::Close).text_color(theme::muted())),
            );

        let panel = div()
            .w(relative(0.8))
            .h(relative(0.8))
            .max_w(px(860.))
            .max_h(px(640.))
            .flex()
            .flex_col()
            .gap_2()
            .px_8()
            .py_6()
            .rounded_xl()
            .border_1()
            .border_color(theme::border())
            .bg(theme::background())
            .shadow_lg()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(header)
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
                "Title model",
                "Names each new chat from its first message, using the default harness.",
                self.render_title_model(window, cx),
            ))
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
                            .rounded_md()
                            .border_1()
                            .border_color(theme::border())
                            .bg(theme::surface())
                            .child(self.words.clone()),
                    ),
            );

        div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(theme::scrim())
            .text_color(theme::text())
            .occlude()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    this.close(cx);
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.close(cx)),
            )
            .child(title_bar_over_dialog())
            .child(panel)
    }
}
