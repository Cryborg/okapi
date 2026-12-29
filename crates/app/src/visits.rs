//! The places shown one after the other, gone through again with « Back »
//! and « Forward », as in a web browser.

/// The places visited, and the one shown among them.
#[derive(Debug)]
pub(crate) struct Visits<Place> {
    behind: Vec<Place>,
    here: Place,
    ahead: Vec<Place>,
}

impl<Place: Clone + PartialEq> Visits<Place> {
    pub(crate) fn new(here: Place) -> Self {
        Self {
            behind: Vec::new(),
            here,
            ahead: Vec::new(),
        }
    }

    /// `place` is shown: what was ahead is forgotten, unless it is the place
    /// already here.
    pub(crate) fn visit(&mut self, place: Place) {
        if place != self.here {
            self.behind.push(std::mem::replace(&mut self.here, place));
            self.ahead.clear();
        }
    }

    /// One place back, now here; `None` at the first.
    pub(crate) fn back(&mut self) -> Option<Place> {
        let place = self.behind.pop()?;
        self.ahead
            .push(std::mem::replace(&mut self.here, place.clone()));
        Some(place)
    }

    /// One place forward, now here; `None` at the last.
    pub(crate) fn forward(&mut self) -> Option<Place> {
        let place = self.ahead.pop()?;
        self.behind
            .push(std::mem::replace(&mut self.here, place.clone()));
        Some(place)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_are_gone_through_both_ways() {
        let mut visits = Visits::new('a');
        assert_eq!((visits.back(), visits.forward()), (None, None));
        visits.visit('b');
        visits.visit('c');
        assert_eq!(visits.back(), Some('b'));
        assert_eq!(visits.back(), Some('a'));
        assert_eq!(visits.back(), None);
        assert_eq!(visits.forward(), Some('b'));
        assert_eq!(visits.forward(), Some('c'));
        assert_eq!(visits.forward(), None);
    }

    #[test]
    fn a_new_place_forgets_those_ahead_the_one_here_does_not() {
        let mut visits = Visits::new('a');
        visits.visit('b');
        visits.back();
        visits.visit('a');
        assert_eq!(visits.forward(), Some('b'));
        visits.back();
        visits.visit('c');
        assert_eq!(visits.forward(), None);
        assert_eq!(visits.back(), Some('a'));
    }
}
