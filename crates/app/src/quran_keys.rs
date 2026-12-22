use std::sync::Arc;

use gpui::{
    App, Context, Div, Entity, EventEmitter, FontWeight, Subscription, Task, Window, div,
    prelude::*, px,
};
use polar_quran::{Keys, Problem, QuranSource};

use crate::theme;
use crate::ui::{self, LineInput, LineInputEvent};

const GET_KEYS: &str = "https://api-docs.quran.foundation/request-access/";
const FORM_WIDTH: f32 = 420.;

pub struct KeysSaved;

pub struct QuranKeys {
    source: Arc<dyn QuranSource>,
    client_id: Entity<LineInput>,
    secret: Entity<LineInput>,
    problem: Option<String>,
    saving: Option<Task<()>>,
    _events: [Subscription; 2],
}

impl EventEmitter<KeysSaved> for QuranKeys {}

impl QuranKeys {
    pub fn new(
        source: Arc<dyn QuranSource>,
        were_refused: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let client_id = cx.new(|cx| LineInput::new("Client ID", window, cx));
        let secret = cx.new(|cx| LineInput::secret("Client secret", window, cx));
        let _events = [&client_id, &secret].map(|field| {
            cx.subscribe_in(
                field,
                window,
                |this, field, event, window, cx| match event {
                    LineInputEvent::Submitted(_) if *field == this.client_id => {
                        this.secret
                            .update(cx, |secret, cx| secret.focus(window, cx));
                    }
                    LineInputEvent::Submitted(_) => this.save(cx),
                    LineInputEvent::Changed(_) if this.problem.take().is_some() => cx.notify(),
                    _ => {}
                },
            )
        });
        Self {
            source,
            client_id,
            secret,
            problem: were_refused.then(refused),
            saving: None,
            _events,
        }
    }

    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.client_id
            .update(cx, |client_id, cx| client_id.focus(window, cx));
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        if self.saving.is_some() {
            return;
        }
        let client_id = self.client_id.read(cx).text(cx);
        let Some(keys) = Keys::new(&client_id, &self.secret.read(cx).text(cx)) else {
            self.problem = Some("Paste both the client ID and the client secret.".into());
            cx.notify();
            return;
        };
        let source = self.source.clone();
        let saving = cx.background_spawn(async move { source.save_keys(&keys) });
        self.problem = None;
        self.saving = Some(cx.spawn(async move |this, cx| {
            let saved = saving.await;
            this.update(cx, |this, cx| {
                this.saving = None;
                match saved {
                    Ok(()) => cx.emit(KeysSaved),
                    Err(Problem::KeysRefused) => this.problem = Some(refused()),
                    Err(problem) => this.problem = Some(problem.to_string()),
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }
}

fn refused() -> String {
    "quran.com refused these keys. Check both and save them again.".into()
}

fn field(input: &Entity<LineInput>, window: &Window, cx: &App) -> Div {
    div()
        .h(px(32.))
        .flex()
        .items_center()
        .rounded(px(theme::CONTROL_RADIUS))
        .border_1()
        .border_color(ui::field_border(input.read(cx).is_focused(window, cx)))
        .bg(theme::surface())
        .text_size(px(theme::LABEL_SIZE))
        .child(input.clone())
}

impl Render for QuranKeys {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let save = match self.saving.is_some() {
            true => "Checking…",
            false => "Save keys",
        };
        div()
            .w_full()
            .max_w(px(FORM_WIDTH))
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .font_weight(FontWeight::MEDIUM)
                    .child("Add your quran.com keys"),
            )
            .child(div().text_color(theme::muted()).child(
                "The Quran comes from quran.com, which asks for keys of your own. Create an app \
                 in Quran Foundation's Developer Console to get a client ID and a client \
                 secret. They are kept in this Mac's Keychain.",
            ))
            .child(field(&self.client_id, window, cx))
            .child(field(&self.secret, window, cx))
            .children(self.problem.clone().map(|problem| {
                div()
                    .text_size(px(theme::LABEL_SIZE))
                    .text_color(theme::danger())
                    .child(problem)
            }))
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(
                        ui::button("save-quran-keys", save)
                            .on_click(cx.listener(|this, _, _, cx| this.save(cx))),
                    )
                    .child(
                        ui::button("get-quran-keys", "Get keys")
                            .on_click(|_, _, cx| cx.open_url(GET_KEYS)),
                    ),
            )
    }
}

#[cfg(test)]
impl QuranKeys {
    pub(crate) fn fill(
        &mut self,
        client_id: &str,
        secret: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        for (field, text) in [(&self.client_id, client_id), (&self.secret, secret)] {
            field.update(cx, |field, cx| field.set_text(text, window, cx));
        }
        self.save(cx);
    }

    pub(crate) fn problem(&self) -> Option<&str> {
        self.problem.as_deref()
    }
}
