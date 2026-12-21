use std::time::Duration;

use gpui::{
    Context, Entity, EventEmitter, FontWeight, SharedString, Subscription, Task, Window, div,
    prelude::*, px,
};
use polar_browser::Page;

use crate::browser_view::BrowserView;
use crate::panel::TOGGLE_ROOM;
use crate::theme;
use crate::ui::{Icon, icon, title_bar};

const HOST: &str = "quran.com";
const START: &str = "https://quran.com";
const SIGN_IN: &str = "/login";
const PLACE_PAUSE: Duration = Duration::from_secs(1);

pub struct PlaceChanged(pub String);

pub struct QuranView {
    browser: Entity<BrowserView>,
    place: String,
    saving: Option<Task<()>>,
    _changes: Subscription,
}

impl EventEmitter<PlaceChanged> for QuranView {}

fn place_of(address: &str) -> Option<&str> {
    let page = Page {
        url: Some(address.to_owned()),
        ..Page::default()
    };
    let path = address.strip_prefix(START)?;
    (page.host() == Some(HOST) && !path.starts_with(SIGN_IN)).then_some(address)
}

impl QuranView {
    pub fn new(place: Option<&str>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let place = place.and_then(place_of).unwrap_or(START).to_owned();
        let browser = cx.new(|cx| BrowserView::reader(place.clone(), window, cx));
        let _changes = cx.observe(&browser, |this, browser, cx| {
            let address = browser.read(cx).address().map(str::to_owned);
            if let Some(place) = address.as_deref().and_then(place_of) {
                this.moved_to(place, cx);
            }
            cx.notify();
        });
        Self {
            browser,
            place,
            saving: None,
            _changes,
        }
    }

    fn moved_to(&mut self, place: &str, cx: &mut Context<Self>) {
        if self.place == place {
            return;
        }
        self.place = place.to_owned();
        self.saving = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(PLACE_PAUSE).await;
            this.update(cx, |this, cx| cx.emit(PlaceChanged(this.place.clone())))
                .ok();
        }));
    }

    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.browser
            .update(cx, |browser, cx| browser.focus(window, cx));
    }

    #[cfg(test)]
    pub(crate) fn place(&self) -> &str {
        &self.place
    }

    #[cfg(test)]
    pub(crate) fn turn_to(&mut self, place: &str, cx: &mut Context<Self>) {
        self.moved_to(place, cx);
    }
}

impl Render for QuranView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let navigation = self
            .browser
            .update(cx, |browser, cx| browser.nav_buttons(cx));
        div()
            .flex()
            .flex_col()
            .size_full()
            .bg(theme::background())
            .text_size(px(theme::TEXT_SIZE))
            .child(
                title_bar()
                    .pl_4()
                    .pr(px(TOGGLE_ROOM))
                    .gap_1()
                    .border_b_1()
                    .border_color(theme::border())
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(icon(Icon::Book).text_color(theme::muted()))
                            .child(
                                div()
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(SharedString::from("Quran")),
                            ),
                    )
                    .children(navigation),
            )
            .child(div().flex_1().min_h_0().child(self.browser.clone()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_page_to_read_is_kept_as_the_place() {
        let kept = [
            "https://quran.com",
            "https://quran.com/al-araf?readingMode=translation&startingVerse=24",
            "https://quran.com/7/24",
        ];
        for address in kept {
            assert_eq!(place_of(address), Some(address));
        }
        let left_out = [
            "https://quran.com/login?r=%2Fal-araf",
            "https://quran.com.example.org/7",
            "https://quranreflect.com/posts/1",
            "http://quran.com/7",
            "about:blank",
            "",
        ];
        for address in left_out {
            assert_eq!(place_of(address), None, "{address}");
        }
    }
}
