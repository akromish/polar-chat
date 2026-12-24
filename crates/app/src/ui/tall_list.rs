use std::cell::RefCell;
use std::rc::Rc;

use gpui::{Bounds, FollowMode, ListAlignment, ListOffset, ListState, Pixels, Point, Size, px};
use gpui::{ParentElement, Styled, div, point, size};
use gpui_base::{Scrollbar, ScrollbarHandle, ScrollbarMode};

const OVERDRAW: f32 = 1000.;

#[derive(Clone, Copy)]
struct Row {
    expected: f32,
    seen: Option<f32>,
}

impl Row {
    fn height(self) -> f32 {
        self.seen.unwrap_or(self.expected)
    }
}

#[derive(Clone)]
pub struct TallList {
    list: ListState,
    rows: Rc<RefCell<Vec<Row>>>,
}

fn row_at(heights: impl Iterator<Item = f32>, y: f32) -> Option<(usize, f32)> {
    let mut top = 0.;
    for (index, height) in heights.enumerate() {
        if y < top + height {
            return Some((index, y - top));
        }
        top += height;
    }
    None
}

impl TallList {
    pub fn new(count: usize) -> Self {
        let list = ListState::new(count, ListAlignment::Top, px(OVERDRAW));
        list.set_follow_mode(FollowMode::Tail);
        Self {
            list,
            rows: Rc::default(),
        }
    }

    pub fn state(&self) -> &ListState {
        &self.list
    }

    pub fn expect(&self, heights: impl IntoIterator<Item = f32>) {
        if self.list.is_scrollbar_dragging() {
            return;
        }
        let mut rows = self.rows.borrow_mut();
        let known = std::mem::take(&mut *rows);
        rows.extend(heights.into_iter().enumerate().map(|(index, expected)| {
            let same = known.get(index).filter(|row| row.expected == expected);
            Row {
                expected,
                seen: same.and_then(|row| row.seen),
            }
        }));
    }

    pub fn go_to(&self, row: usize) {
        self.list.scroll_to(ListOffset {
            item_ix: row,
            offset_in_item: px(0.),
        });
    }

    pub fn go_to_end(&self) {
        self.list.set_follow_mode(FollowMode::Tail);
    }

    pub fn is_at_end(&self) -> bool {
        self.list.is_following_tail()
    }

    pub fn left_below(&self) -> Pixels {
        match self.is_at_end() {
            true => px(0.),
            false => px((self.most() - self.above()).max(0.)),
        }
    }

    pub fn is_taller_than_its_room(&self) -> bool {
        let room = self.list.viewport_bounds().size.height;
        room > px(0.) && self.most() > 0.
    }

    fn look(&self) {
        if self.list.is_scrollbar_dragging() {
            return;
        }
        let end = self.list.viewport_bounds().bottom();
        let first = self.list.logical_scroll_top().item_ix;
        for (index, row) in self.rows.borrow_mut().iter_mut().enumerate().skip(first) {
            let Some(bounds) = self.list.bounds_for_item(index) else {
                return;
            };
            if bounds.top() >= end {
                return;
            }
            row.seen = Some(bounds.size.height.into());
        }
    }

    fn total(&self) -> f32 {
        self.look();
        self.rows.borrow().iter().map(|row| row.height()).sum()
    }

    fn most(&self) -> f32 {
        let viewport: f32 = self.list.viewport_bounds().size.height.into();
        (self.total() - viewport).max(0.)
    }

    fn above(&self) -> f32 {
        let top = self.list.logical_scroll_top();
        let rows = self.rows.borrow();
        let before: f32 = rows.iter().take(top.item_ix).map(|row| row.height()).sum();
        before + f32::from(top.offset_in_item)
    }
}

impl ScrollbarHandle for TallList {
    fn viewport_bounds(&self) -> Bounds<Pixels> {
        self.list.viewport_bounds()
    }

    fn offset(&self) -> Point<Pixels> {
        point(px(0.), px(-self.above().min(self.most())))
    }

    fn set_offset(&self, offset: Point<Pixels>) {
        let y = -f32::from(offset.y);
        if y >= self.most() - 1. {
            self.list.scroll_to_end();
            return;
        }
        let found = row_at(self.rows.borrow().iter().map(|row| row.height()), y.max(0.));
        let (item_ix, offset_in_item) = found.unwrap_or_default();
        self.list.scroll_to(ListOffset {
            item_ix,
            offset_in_item: px(offset_in_item),
        });
    }

    fn content_size(&self) -> Size<Pixels> {
        size(self.list.viewport_bounds().size.width, px(self.total()))
    }

    fn start_drag(&self) {
        self.list.scrollbar_drag_started();
    }

    fn end_drag(&self) {
        self.list.scrollbar_drag_ended();
    }
}

pub fn list_scrollbar(list: &TallList) -> gpui::Div {
    div().absolute().inset_0().child(
        Scrollbar::vertical(list)
            .id("list-scrollbar")
            .mode(ScrollbarMode::Always),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_place_is_found_in_the_row_it_falls_in_and_never_in_a_hidden_one() {
        let heights = [30., 0., 0., 100., 20.];
        let at = |y| row_at(heights.into_iter(), y);
        assert_eq!(at(0.), Some((0, 0.)));
        assert_eq!(at(29.), Some((0, 29.)));
        assert_eq!(at(30.), Some((3, 0.)));
        assert_eq!(at(135.), Some((4, 5.)));
        assert_eq!(at(150.), None);
    }

    #[test]
    fn the_end_can_be_reached_before_any_row_was_drawn() {
        let list = TallList::new(3);
        list.expect([400., 400., 400.]);
        list.go_to(0);
        assert!(!list.is_at_end());
        assert_eq!(list.left_below(), px(1200.));
        list.set_offset(point(px(0.), px(-500.)));
        let top = list.state().logical_scroll_top();
        assert_eq!((top.item_ix, top.offset_in_item), (1, px(100.)));
        list.set_offset(point(px(0.), px(-1200.)));
        assert_eq!(list.state().logical_scroll_top().item_ix, 3);
    }

    #[test]
    fn a_row_that_changed_forgets_the_height_it_was_seen_with() {
        let list = TallList::new(2);
        list.expect([100., 100.]);
        for row in list.rows.borrow_mut().iter_mut() {
            row.seen = Some(250.);
        }
        list.expect([100., 180., 60.]);
        let heights: Vec<f32> = list.rows.borrow().iter().map(|row| row.height()).collect();
        assert_eq!(heights, [250., 180., 60.]);
    }
}
