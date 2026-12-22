use std::rc::Rc;

use gpui::{
    AccessibleAction, App, Bounds, DispatchPhase, KeyDownEvent, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, Pixels, Role, SharedString, Window, canvas, div, prelude::*, px,
};

use super::{Control, control};
use crate::theme;

pub const SLIDER_WIDTH: f32 = 150.;
const HEIGHT: f32 = 20.;
const KNOB: f32 = 16.;
const DOT: f32 = 4.;
const MARK: f32 = 8.;
const INSET: f32 = HEIGHT / 2.;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SliderEvent {
    Moved(f32),
    Released(f32),
}

pub fn stop_position(stop: usize, stops: usize) -> f32 {
    match stops {
        0 | 1 => 0.,
        _ => stop.min(stops - 1) as f32 / (stops - 1) as f32,
    }
}

pub fn nearest_stop(position: f32, stops: usize) -> usize {
    match stops {
        0 | 1 => 0,
        _ => (position.clamp(0., 1.) * (stops - 1) as f32).round() as usize,
    }
}

fn offset(position: f32) -> f32 {
    INSET + position.clamp(0., 1.) * (SLIDER_WIDTH - 2. * INSET)
}

fn position_at(x: Pixels, track: Bounds<Pixels>) -> f32 {
    let travel = track.size.width - px(2. * INSET);
    ((x - track.left() - px(INSET)) / travel).clamp(0., 1.)
}

#[cfg(test)]
thread_local! {
    static LAST_PAINTED: std::cell::Cell<Option<Bounds<Pixels>>> = const { std::cell::Cell::new(None) };
}

#[cfg(test)]
pub fn last_painted_slider() -> Option<Bounds<Pixels>> {
    LAST_PAINTED.with(std::cell::Cell::get)
}

fn stepped(position: f32, stops: usize, step: isize) -> SliderEvent {
    let last = stops.saturating_sub(1);
    let stop = nearest_stop(position, stops).saturating_add_signed(step);
    SliderEvent::Released(stop_position(stop.min(last), stops))
}

pub fn slider(
    name: &'static str,
    value: impl Into<SharedString>,
    stops: usize,
    position: f32,
    marked: Option<usize>,
    dragging: bool,
    on_event: impl Fn(&SliderEvent, &mut Window, &mut App) + 'static,
) -> Control {
    let knob_at = offset(position);
    let on_marked =
        marked.is_some_and(|stop| (offset(stop_position(stop, stops)) - knob_at).abs() < 0.5);
    let dots = (0..stops).map(|stop| {
        let at = offset(stop_position(stop, stops));
        let size = match marked == Some(stop) {
            true => MARK,
            false => DOT,
        };
        let color = if marked == Some(stop) && at <= knob_at {
            theme::aurora_on_text()
        } else if marked == Some(stop) {
            theme::aurora()
        } else if at <= knob_at {
            theme::background()
        } else {
            theme::muted()
        };
        div()
            .absolute()
            .left(px(at - size / 2.))
            .top(px((HEIGHT - size) / 2.))
            .size(px(size))
            .rounded_full()
            .bg(color)
    });

    let on_event = Rc::new(on_event);
    let step_by = {
        let on_event = on_event.clone();
        move |step: isize, window: &mut Window, cx: &mut App| {
            on_event(&stepped(position, stops, step), window, cx)
        }
    };
    let (raise, lower) = (step_by.clone(), step_by.clone());
    let mouse = canvas(
        |_, _, _| (),
        move |track, (), window, _| {
            #[cfg(test)]
            LAST_PAINTED.with(|last| last.set(Some(track)));
            window.on_mouse_event({
                let on_event = on_event.clone();
                move |event: &MouseDownEvent, phase, window, cx| {
                    if phase == DispatchPhase::Bubble
                        && event.button == MouseButton::Left
                        && track.contains(&event.position)
                    {
                        let moved = SliderEvent::Moved(position_at(event.position.x, track));
                        on_event(&moved, window, cx);
                    }
                }
            });
            if !dragging {
                return;
            }
            window.on_mouse_event({
                let on_event = on_event.clone();
                move |event: &MouseMoveEvent, phase, window, cx| {
                    if phase != DispatchPhase::Capture {
                        return;
                    }
                    let at = position_at(event.position.x, track);
                    let event = match event.pressed_button {
                        Some(MouseButton::Left) => SliderEvent::Moved(at),
                        _ => SliderEvent::Released(at),
                    };
                    on_event(&event, window, cx);
                }
            });
            window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
                if phase == DispatchPhase::Capture && event.button == MouseButton::Left {
                    let released = SliderEvent::Released(position_at(event.position.x, track));
                    on_event(&released, window, cx);
                }
            });
        },
    )
    .absolute()
    .size_full();

    control("slider", Role::Slider, name)
        .aria_value(value)
        .aria_numeric_value(nearest_stop(position, stops) as f64)
        .aria_min_numeric_value(0.)
        .aria_max_numeric_value(stops.saturating_sub(1) as f64)
        .aria_numeric_value_step(1.)
        .on_a11y_action(AccessibleAction::Increment, move |_, window, cx| {
            raise(1, window, cx)
        })
        .on_a11y_action(AccessibleAction::Decrement, move |_, window, cx| {
            lower(-1, window, cx)
        })
        .on_key_down(move |event: &KeyDownEvent, window, cx| {
            let step = match event.keystroke.key.as_str() {
                "left" | "down" => -1,
                "right" | "up" => 1,
                _ => return,
            };
            cx.stop_propagation();
            step_by(step, window, cx);
        })
        .relative()
        .flex_none()
        .w(px(SLIDER_WIDTH))
        .h(px(HEIGHT))
        .rounded_full()
        .bg(theme::button())
        .child(
            div()
                .absolute()
                .left_0()
                .top_0()
                .h_full()
                .w(px(knob_at + INSET))
                .rounded_full()
                .bg(theme::text()),
        )
        .children(dots)
        .child(
            div()
                .absolute()
                .left(px(knob_at - KNOB / 2.))
                .top(px((HEIGHT - KNOB) / 2.))
                .size(px(KNOB))
                .rounded_full()
                .border_2()
                .when(on_marked, |knob| {
                    knob.bg(theme::aurora()).border_color(theme::background())
                })
                .when(!on_marked, |knob| {
                    knob.bg(theme::background()).border_color(theme::text())
                }),
        )
        .child(mouse)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stops_are_spread_evenly_from_end_to_end() {
        let positions: Vec<f32> = (0..5).map(|stop| stop_position(stop, 5)).collect();
        assert_eq!(positions, [0., 0.25, 0.5, 0.75, 1.]);
        assert_eq!(stop_position(0, 1), 0.);
        assert_eq!(stop_position(9, 5), 1.);
    }

    #[test]
    fn a_release_lands_on_the_nearest_stop() {
        assert_eq!(nearest_stop(0., 5), 0);
        assert_eq!(nearest_stop(0.12, 5), 0);
        assert_eq!(nearest_stop(0.13, 5), 1);
        assert_eq!(nearest_stop(0.6, 5), 2);
        assert_eq!(nearest_stop(0.9, 5), 4);
        assert_eq!(nearest_stop(7., 5), 4);
        assert_eq!(nearest_stop(-1., 5), 0);
        assert_eq!(nearest_stop(0.7, 1), 0);
        assert_eq!(nearest_stop(0.7, 0), 0);
    }

    #[test]
    fn a_step_lands_on_the_next_stop_and_stays_on_the_track() {
        let after = |position, step| match stepped(position, 5, step) {
            SliderEvent::Released(position) => position,
            SliderEvent::Moved(_) => panic!("a step is a choice made"),
        };
        assert_eq!(after(0.25, 1), 0.5);
        assert_eq!(after(0.25, -1), 0.);
        assert_eq!(after(0., -1), 0.);
        assert_eq!(after(1., 1), 1.);
    }

    #[test]
    fn a_point_on_the_track_maps_to_where_the_knob_can_reach() {
        let track = Bounds::new(
            gpui::point(px(100.), px(40.)),
            gpui::size(px(150.), px(20.)),
        );
        assert_eq!(
            position_at(px(100.), track),
            0.,
            "left of the knob's travel"
        );
        assert_eq!(position_at(px(110.), track), 0.);
        assert_eq!(position_at(px(175.), track), 0.5);
        assert_eq!(position_at(px(240.), track), 1.);
        assert_eq!(position_at(px(900.), track), 1., "dragged past the end");
    }
}
