#[cfg(target_os = "macos")]
pub use macos::Glass;
#[cfg(not(target_os = "macos"))]
pub use other::Glass;

pub const INSET: f32 = 6.;

#[cfg(target_os = "macos")]
mod macos {
    use std::ptr::NonNull;

    use gpui::{App, Div, NativeView, Window, WindowBackgroundAppearance, div, prelude::*, px};
    use objc2::MainThreadMarker;
    use objc2::rc::Retained;
    use objc2::runtime::AnyClass;
    use objc2_app_kit::{
        NSAppearance, NSAppearanceCustomization, NSAppearanceNameAqua, NSAppearanceNameDarkAqua,
        NSGlassEffectView, NSWorkspace,
    };

    use super::INSET;
    use crate::theme::{self, Scheme};

    const FRAME: f32 = 40.;

    pub struct Glass {
        effect: Retained<NSGlassEffectView>,
        view: NativeView,
    }

    impl Glass {
        fn is_available() -> bool {
            AnyClass::get(c"NSGlassEffectView").is_some()
        }

        pub fn window_background() -> WindowBackgroundAppearance {
            match Self::is_available() {
                true => WindowBackgroundAppearance::Transparent,
                false => WindowBackgroundAppearance::Opaque,
            }
        }

        pub fn new(window: &mut Window, cx: &mut App) -> Option<Self> {
            let main_thread = MainThreadMarker::new()?;
            if !Self::is_available() {
                return None;
            }
            let effect = NSGlassEffectView::new(main_thread);
            effect.setCornerRadius(theme::PANEL_RADIUS.into());
            let pointer = NonNull::from(&*effect).cast();
            let view = unsafe { NativeView::new(pointer, window, cx) }.ok()?;
            let glass = Self { effect, view };
            glass.follow_scheme();
            Some(glass)
        }

        pub fn follow_scheme(&self) {
            let name = unsafe {
                match theme::scheme() {
                    Scheme::Dark => NSAppearanceNameDarkAqua,
                    Scheme::Light => NSAppearanceNameAqua,
                }
            };
            self.effect
                .setAppearance(NSAppearance::appearanceNamed(name).as_deref());
        }

        pub fn is_allowed(&self) -> bool {
            !NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceTransparency()
        }

        pub fn backdrop(&self) -> Div {
            div()
                .absolute()
                .inset_0()
                .overflow_hidden()
                .child(div().absolute().inset(px(INSET)).child(self.view.clone()))
                .child(
                    div()
                        .absolute()
                        .inset(px(INSET))
                        .rounded(px(theme::PANEL_RADIUS))
                        .bg(theme::glass_tint()),
                )
                .child(
                    div()
                        .absolute()
                        .inset(px(INSET - FRAME))
                        .rounded(px(theme::PANEL_RADIUS + FRAME))
                        .border(px(FRAME))
                        .border_color(theme::background()),
                )
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod other {
    use gpui::{App, Div, Window, WindowBackgroundAppearance, div};

    pub struct Glass;

    impl Glass {
        pub fn window_background() -> WindowBackgroundAppearance {
            WindowBackgroundAppearance::Opaque
        }

        pub fn new(_: &mut Window, _: &mut App) -> Option<Self> {
            None
        }

        pub fn follow_scheme(&self) {}

        pub fn is_allowed(&self) -> bool {
            false
        }

        pub fn backdrop(&self) -> Div {
            div()
        }
    }
}
