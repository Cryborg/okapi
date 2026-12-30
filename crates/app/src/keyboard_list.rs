//! What every long list is held to: the line chosen with the keyboard shows
//! whole, wherever the keys or the wheel took the list, and a screen reader
//! can tell which one it is.

use std::time::Duration;

use i_slint_backend_testing::{AccessibleRole, ElementHandle, ElementRoot as _};
use slint::ComponentHandle as _;
use slint::platform::{Key, WindowEvent};

use crate::cleaner::tests::press;
use crate::ui;

/// Long enough for the wheel's scrolling to end.
const SCROLLED: Duration = Duration::from_secs(1);

/// What rounding may take from a line at the edge of the list.
pub(crate) const ROUNDING: f32 = 1.0;

/// A list of the window, driven with the keyboard.
pub(crate) struct KeyboardList<'a> {
    pub window: &'a ui::AppWindow,
    /// The element that scrolls, `Component::id`.
    pub view: &'static str,
    /// How many lines it has: several screens of them.
    pub lines: usize,
    /// What the line at this place, and no other, has in its spoken words.
    pub words: &'a dyn Fn(usize) -> String,
}

impl KeyboardList<'_> {
    fn view(&self) -> ElementHandle {
        ElementHandle::find_by_element_id(self.window, self.view)
            .next()
            .unwrap_or_else(|| panic!("no {} shown", self.view))
    }

    /// Where `line` shows, from the top of the list: its own top and bottom.
    fn edges(&self, line: usize) -> Option<(f32, f32)> {
        let words = (self.words)(line);
        let view = self.view();
        let line = view
            .query_descendants()
            .match_predicate(move |element| {
                element
                    .accessible_label()
                    .is_some_and(|label| label.contains(&words))
            })
            .find_first()?;
        let top = line.absolute_position().y - view.absolute_position().y;
        Some((top, top + line.size().height))
    }

    /// Whether `line` shows whole.
    pub(crate) fn in_view(&self, line: usize) -> bool {
        let height = self.view().size().height;
        self.edges(line)
            .is_some_and(|(top, bottom)| top > -ROUNDING && bottom < height + ROUNDING)
    }

    /// What shows of the list above `line`.
    pub(crate) fn room_above(&self, line: usize) -> f32 {
        self.edges(line).unwrap().0
    }

    /// Presses `key`, which leads to `line`: it shows whole.
    pub(crate) fn press_to(&self, key: Key, line: usize) {
        press(self.window, key);
        slint::platform::update_timers_and_animations();
        assert!(
            self.in_view(line),
            "{}: line {line} cut or out of view after {key:?}",
            self.view
        );
    }

    /// Reaches the list with Tab, on its first line.
    pub(crate) fn focus_with_tab(&self) {
        /// More than Tab has stops in the window.
        const STOPS: usize = 100;
        let reached = (0..STOPS).any(|_| {
            press(self.window, Key::Tab);
            press(self.window, Key::End);
            slint::platform::update_timers_and_animations();
            !self.in_view(0)
        });
        assert!(reached, "{} never has the focus", self.view);
        press(self.window, Key::Home);
    }

    fn scroll(&self, delta_y: f32) {
        let view = self.view().absolute_position();
        self.window
            .window()
            .dispatch_event(WindowEvent::PointerScrolled {
                position: slint::LogicalPosition::new(view.x + 50.0, view.y + 50.0),
                delta_x: 0.0,
                delta_y,
            });
        i_slint_backend_testing::mock_elapsed_time(SCROLLED);
        slint::platform::update_timers_and_animations();
    }

    /// What the backend finds the keyboard's line by (`accessible-delegate-focus`,
    /// which nothing here can read): the list says how many lines it has, each
    /// line in view its place, and nothing it reads stands between them.
    pub(crate) fn says_the_place_of_each_line(&self) {
        let lists = self
            .window
            .root_element()
            .query_descendants()
            .match_accessible_role(AccessibleRole::List)
            .match_predicate(|list| list.accessible_item_count().is_some())
            .find_all();
        let [list] = lists.as_slice() else {
            panic!("{}: {} lists say their lines", self.view, lists.len());
        };
        assert_eq!(list.accessible_item_count(), Some(self.lines));
        let is_line = |element: &ElementHandle| {
            matches!(
                element.accessible_role(),
                Some(AccessibleRole::ListItem | AccessibleRole::Checkbox)
            )
        };
        let between = list
            .query_descendants()
            .match_predicate(move |element| {
                element.accessible_role() != Some(AccessibleRole::None)
                    && !is_line(element)
                    && element
                        .query_descendants()
                        .match_predicate(is_line)
                        .find_first()
                        .is_some()
            })
            .find_first();
        assert!(
            between.is_none(),
            "{}: {:?} between the list and its lines",
            self.view,
            between.and_then(|element| element.accessible_role())
        );
        for (key, reached) in [(Key::End, self.lines - 1), (Key::Home, 0)] {
            self.press_to(key, reached);
            let places: Vec<usize> = self
                .view()
                .query_descendants()
                .match_predicate(is_line)
                .find_all()
                .iter()
                .map(|line| {
                    let label = line.accessible_label().unwrap();
                    let place = line
                        .accessible_item_index()
                        .unwrap_or_else(|| panic!("{}: no place for {label}", self.view));
                    assert!(
                        label.contains(&(self.words)(place)),
                        "{}: {label} at {place}",
                        self.view
                    );
                    place
                })
                .collect();
            assert!(
                places.contains(&reached),
                "{}: {reached} not in {places:?}",
                self.view
            );
        }
    }

    /// From its first line: each key through the whole list, then from
    /// wherever the wheel left it, between two lines too.
    pub(crate) fn keeps_the_line_of_the_keyboard_in_view(&self) {
        let last = self.lines - 1;
        for line in 1..=last {
            self.press_to(Key::DownArrow, line);
        }
        let middle = last / 2;
        for line in (middle..last).rev() {
            self.press_to(Key::UpArrow, line);
        }
        // At the top of the list, the next one in view already.
        let place = self.room_above(middle);
        self.press_to(Key::DownArrow, middle + 1);
        assert!(
            (self.room_above(middle) - place).abs() <= ROUNDING,
            "{}: moved for a line in view",
            self.view
        );
        for line in (0..=middle).rev() {
            self.press_to(Key::UpArrow, line);
        }
        // One of the two at least shows no whole number of lines.
        // These steps are ones where Slint's rounding falls short of a line.
        for (height, step) in [800, 783]
            .into_iter()
            .flat_map(|height| (7_u8..=9).map(move |step| (height, step)))
        {
            self.window
                .window()
                .set_size(slint::PhysicalSize::new(1280, height));
            let between = f32::from(step) * 1.37;
            self.press_to(Key::Home, 0);
            self.scroll(-(between + 100.0));
            assert!(!self.in_view(0), "scrolled off the first line");
            self.press_to(Key::End, last);
            self.scroll(between + 1500.0);
            assert!(!self.in_view(last), "scrolled off the last line");
            self.press_to(Key::UpArrow, last - 1);
        }
    }
}
