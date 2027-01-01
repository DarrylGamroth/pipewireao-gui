//! Host-time navigation shared by the graphical and terminal waterfalls.
//! Only the viewport is fractional, so it can follow a live invocation.
//! Measurements are integer nanoseconds from the start of a frozen section.

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TimeView {
    pub offset: f64,
    pub zoom: f64,
}

impl Default for TimeView {
    fn default() -> Self {
        Self {
            offset: 0.,
            zoom: 1.,
        }
    }
}

impl TimeView {
    pub fn window(start: u64, end: u64, duration: u64) -> Self {
        if end <= start || end > duration {
            return Self::default();
        }
        Self {
            offset: start as f64 / duration as f64,
            zoom: duration as f64 / (end - start) as f64,
        }
    }
    pub fn at(self, x: f64, duration: u64) -> u64 {
        (((self.offset + x.clamp(0., 1.) / self.zoom) * duration as f64).round() as u64)
            .min(duration)
    }
    pub fn position(self, ns: u64, duration: u64) -> f64 {
        (ns as f64 / duration.max(1) as f64 - self.offset) * self.zoom
    }
    pub fn label(self, duration: u64) -> String {
        format!(
            "{}–{} µs",
            time(self.at(0., duration)),
            time(self.at(1., duration))
        )
    }
}

pub fn time(ns: u64) -> String {
    format!("{}.{:03}", ns / 1000, ns % 1000)
}

#[derive(Default)]
pub struct Timeline {
    view: TimeView,
    parents: Vec<TimeView>,
    pub cursor: Option<u64>,
    anchor: Option<u64>,
    selecting: bool,
}

impl Timeline {
    pub fn view(&self) -> TimeView {
        self.view
    }

    pub fn levels(&self) -> &[TimeView] {
        &self.parents
    }

    pub fn clear(&mut self) {
        self.anchor = None;
        self.selecting = false;
        self.cursor = None;
    }

    pub fn fit(&mut self) {
        self.parents.clear();
        self.view = TimeView::default();
        self.clear();
    }

    pub fn back_to(&mut self, index: usize) {
        if let Some(&view) = self.parents.get(index) {
            self.view = view;
            self.parents.truncate(index);
            self.clear();
        }
    }

    // Keep the full trace reachable even after many successive zooms.
    // Continuous gestures and live follow updates replace the current level.
    pub fn set(&mut self, view: TimeView, push: bool) {
        if view.zoom <= 1. {
            self.fit();
            return;
        }
        if self.view == view {
            return;
        }
        if push || self.parents.is_empty() {
            if self.parents.len() == 16 {
                self.parents.remove(1);
            }
            self.parents.push(self.view);
        }
        self.view = view;
        self.clear();
    }

    pub fn start(&mut self, ns: u64) {
        self.anchor = Some(ns);
        self.cursor = Some(ns);
        self.selecting = true;
    }

    pub fn selecting(&self) -> bool {
        self.selecting
    }

    pub fn finish(&mut self) {
        self.selecting = false;
        if self.anchor == self.cursor {
            self.anchor = None;
        }
    }

    pub fn range(&self) -> Option<(u64, u64)> {
        let (a, b) = (self.anchor?, self.cursor?);
        (a != b).then_some((a.min(b), a.max(b)))
    }

    pub fn measurement(&self) -> Option<String> {
        let (a, b) = self.range()?;
        Some(format!("{}–{} µs   Δ {} µs", time(a), time(b), time(b - a)))
    }

    pub fn zoom_range(&mut self, duration: u64) {
        if let Some((a, b)) = self.range() {
            self.set(TimeView::window(a, b, duration), true);
            self.clear();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reversed_nested_selections_round_trip_to_nanoseconds() {
        let mut t = Timeline::default();
        for (a, b) in [(800_000, 300_001), (422_000, 422_003)] {
            t.start(a);
            t.cursor = Some(b);
            t.finish();
            assert_eq!(t.range(), Some((a.min(b), a.max(b))));
            t.zoom_range(900_000);
            assert_eq!(t.view().at(-1., 900_000), a.min(b));
            assert_eq!(t.view().at(2., 900_000), a.max(b));
            assert!(t.range().is_none());
        }
        assert_eq!(t.view().label(900_000), "422.000–422.003 µs");
        t.back_to(1);
        assert_eq!(t.view().label(900_000), "300.001–800.000 µs");
        t.start(300_001);
        t.finish();
        t.zoom_range(900_000);
        assert_eq!(t.levels().len(), 1);
        t.back_to(0);
        assert_eq!(t.view(), TimeView::default());
    }

    #[test]
    fn gestures_do_not_flood_the_history() {
        let mut t = Timeline::default();
        for i in 2..40 {
            t.set(TimeView::window(0, 1, i), false);
        }
        assert_eq!(t.levels().len(), 1);
        for i in 40..80 {
            t.set(TimeView::window(0, 1, i), true);
        }
        assert_eq!(t.levels().len(), 16);
        t.back_to(0);
        assert_eq!(t.view(), TimeView::default());
    }
}
