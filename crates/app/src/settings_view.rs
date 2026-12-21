use gpui::{
    Context, EventEmitter, FocusHandle, FontWeight, KeyDownEvent, MouseButton, SharedString,
    Window, div, prelude::*, px, relative,
};
use polar_core::{HarnessId, HarnessRegistry, ThemeChoice};

use crate::composer;
use crate::theme;
use crate::ui::{Choice, Icon, Placement, harness_logo, icon, menu, popup};

pub enum SettingsEvent {
    ThemeChosen(ThemeChoice),
    DefaultHarnessChosen(Option<HarnessId>),
    Closed,
}

pub struct SettingsView {
    theme: ThemeChoice,
    default_harness: Option<HarnessId>,
    harnesses: Vec<(HarnessId, SharedString)>,
    harness_menu_open: bool,
    focus: FocusHandle,
}

impl EventEmitter<SettingsEvent> for SettingsView {}

impl SettingsView {
    pub fn new(
        theme: ThemeChoice,
        default_harness: Option<HarnessId>,
        harnesses: &HarnessRegistry,
        cx: &mut Context<Self>,
    ) -> Self {
        let harnesses: Vec<(HarnessId, SharedString)> = harnesses
            .iter()
            .map(|harness| (harness.id(), harness.name().to_owned().into()))
            .collect();
        Self {
            theme,
            default_harness: default_harness
                .filter(|wanted| harnesses.iter().any(|(id, _)| id == wanted)),
            harnesses,
            harness_menu_open: false,
            focus: cx.focus_handle(),
        }
    }

    pub fn focus_handle(&self) -> FocusHandle {
        self.focus.clone()
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        self.harness_menu_open = false;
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

    fn render_default_harness(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        const LAST_USED: &str = "Last used";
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
                this.harness_menu_open = !this.harness_menu_open;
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
        .child(
            div()
                .flex_1()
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
                ),
        )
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
            ));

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
            .child(panel)
    }
}
