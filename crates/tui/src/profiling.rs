//! Projection of the same measured sections and spans as the desktop waterfall.
mod monitor;
mod settings;
pub(crate) use settings::ProfileSettings;
use std::collections::BTreeSet;

use crossterm::event::KeyCode;
use pipewireao_gui::profiling::{
    Distribution, Profile, RangeBreakdown, Role, TimeView, Timeline, TimingField, WaterfallSection,
    WaterfallSpan, histogram_bars, histogram_tick, sections, timeline_time, waterfall_legend,
};
use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Style, Stylize},
    text::{Line, Span},
};

use crate::{mouse::MouseTargets, text_input::TextInput};

#[derive(Default)]
pub struct Waterfall {
    comparison: Option<std::sync::Arc<pipewireao_gui::profiling::Comparison>>,
    pub(crate) heat: Vec<HeatCursor>,
    pub(crate) heat_focus: usize,
    pub(crate) heat_anchor: Option<HeatCell>,
    pub window: pipewireao_gui::profiling::LatencyWindow,
    folded: BTreeSet<String>,
    selected: String,
    top: usize,
    page: usize,
    search: TextInput,
    editing: bool,
    hide_async: bool,
    replays_only: bool,
    zoom: Zoom,
    timeline: Timeline,
    duration: u64,
    plot_width: u16,
    mouse_drag: bool,
    breakdown_top: Option<usize>,
    breakdown_page: usize,
    hover: Option<(f64, u16)>,
}

#[derive(Default, Clone, Copy, PartialEq)]
enum Zoom {
    #[default]
    Fit,
    Later,
    Selected,
    Range,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct HeatCell {
    pub chart: usize,
    pub from: u64,
    pub to: u64,
    pub low: usize,
    pub high: usize,
}

#[derive(Default)]
pub(crate) struct HeatCursor {
    cells: std::collections::BTreeMap<(usize, usize), HeatCell>,
    position: Option<(usize, usize)>,
    pub(crate) hover: Option<(usize, usize)>,
}

impl HeatCursor {
    // Keep the side histogram to the right of every history column, even
    // after resizing. Initially select the newest occupied time column.
    const HISTOGRAM: usize = usize::MAX;

    fn current(&self) -> Option<(usize, usize)> {
        if self.hover.is_some() {
            return self.hover;
        }
        self.position
            .filter(|p| self.cells.contains_key(p))
            .or_else(|| {
                let x = self.cells.range(..(Self::HISTOGRAM, 0)).next_back()?.0.0;
                self.cells.range((x, 0)..).next().map(|(p, _)| *p)
            })
    }
    pub fn selected(&self) -> Option<HeatCell> {
        self.cells.get(&self.current()?).copied()
    }
    pub fn navigate(&mut self, key: KeyCode) {
        let Some((x, y)) = self.current() else { return };
        let next = self
            .cells
            .keys()
            .copied()
            .filter(|&(u, v)| match key {
                KeyCode::Left => u < x,
                KeyCode::Right => u > x,
                KeyCode::Up => u == x && v < y,
                KeyCode::Down => u == x && v > y,
                _ => false,
            })
            .min_by_key(|&(u, v)| (u.abs_diff(x), v.abs_diff(y)));
        self.hover = None;
        self.position = next.or(Some((x, y)));
    }
}

struct Row<'a> {
    key: String,
    label: String,
    parent: Option<usize>,
    branch: bool,
    span: Option<&'a WaterfallSpan<'a>>,
    bounds: (u64, u64),
}

fn rows<'a>(
    sections: &'a [WaterfallSection<'a>],
    folded: &BTreeSet<String>,
    query: &str,
    histogram: bool,
) -> Vec<Row<'a>> {
    let mut rows = Vec::new();
    let mut async_root = None;
    for section in sections {
        let first = section.spans[0].row;
        let visible = if histogram {
            section.visible(query, &BTreeSet::new())
        } else {
            section.visible(query, folded)
        };
        if !visible.iter().any(|&v| v) {
            continue;
        }
        // Group previous activations for navigation only. Each keeps its own origin.
        let root = if histogram {
            None
        } else if first.role == Role::Async {
            let root = *async_root.get_or_insert_with(|| {
                rows.push(Row {
                    key: "async".into(),
                    label: "Async nodes".into(),
                    parent: None,
                    branch: true,
                    span: None,
                    bounds: (0, 0),
                });
                rows.len() - 1
            });
            if query.is_empty() && folded.contains("async") {
                continue;
            }
            Some(root)
        } else if first.role == Role::Stage {
            // Unmatched stages have an invocation, but no measured parent duration.
            let key = format!("invocation/{}", first.group);
            let closed = folded.contains(&key) && query.is_empty();
            rows.push(Row {
                key,
                label: if sections.len() == 1 {
                    "Host stages".into()
                } else {
                    first.source_name()
                },
                parent: None,
                branch: true,
                span: None,
                bounds: section.bounds(),
            });
            if closed {
                continue;
            }
            Some(rows.len() - 1)
        } else {
            None
        };
        let bounds = section.bounds();
        let gpu_scale = section.gpu_scale();
        let mut indices = vec![0; section.spans.len()];
        for (i, s) in section.spans.iter().enumerate() {
            if !visible[i] {
                continue;
            }
            indices[i] = rows.len();
            let label = if !histogram {
                s.name()
            } else if let Some(f) = &s.row.frame {
                if f.cumulative {
                    s.row
                        .display_name
                        .clone()
                        .unwrap_or_else(|| "WFS → command · all".into())
                } else {
                    "WFS → command · trace".into()
                }
            } else if s.gpu.is_none() && !s.wake {
                match s.row.role {
                    Role::Driver => format!("Cycle · {}", s.name()),
                    Role::Follower => format!("Processing · {}", s.name()),
                    Role::Async => format!("Previous · {}", s.name()),
                    _ => s.name(),
                }
            } else {
                s.name()
            };
            rows.push(Row {
                key: s.key(),
                label,
                parent: s.parent.map(|p| indices[p]).or(root),
                branch: section.is_branch(i),
                span: Some(s),
                bounds: s.gpu.map_or(bounds, |_| (0, gpu_scale)),
            });
        }
    }
    if histogram {
        rows.retain_mut(|r| {
            r.parent = None;
            r.branch = false;
            !r.stats().1.is_empty()
                && !r.span.is_some_and(|s| {
                    s.row
                        .duplicates_monitor(sections.iter().map(|section| section.spans[0].row))
                })
        });
    }
    rows
}

impl Waterfall {
    fn visible_sections<'a>(&self, p: &'a Profile, histogram: bool) -> Vec<WaterfallSection<'a>> {
        let mut result = if histogram {
            p.distribution_sections()
        } else if self.replays_only {
            p.replay_sections()
        } else {
            sections(p)
        };
        if histogram && self.hide_async {
            result.retain(|s| s.spans[0].row.role != Role::Async);
        }
        result
    }
    pub fn click(&mut self, key: &str, toggle: bool) {
        self.selected = key.to_owned();
        if toggle && self.search.text().trim().is_empty() && !self.folded.remove(key) {
            self.folded.insert(key.to_owned());
        }
    }

    fn index(&self, rows: &[Row<'_>]) -> usize {
        rows.iter()
            .position(|r| r.key == self.selected)
            .unwrap_or(0)
    }

    pub fn fit(&mut self) {
        self.breakdown_top = None;
        self.timeline.fit();
        self.hover = None;
        self.zoom = Zoom::Fit;
        self.mouse_drag = false;
    }

    pub fn measuring(&self) -> bool {
        self.timeline.selecting()
    }

    pub fn dragging(&self) -> bool {
        self.mouse_drag
    }

    fn begin(&mut self, ns: u64) {
        self.breakdown_top = None;
        self.zoom = Zoom::Range;
        self.timeline.start(ns);
    }

    pub fn back_to(&mut self, level: usize) {
        self.breakdown_top = None;
        self.timeline.back_to(level);
        self.zoom = if level == 0 { Zoom::Fit } else { Zoom::Range };
        self.mouse_drag = false;
    }

    pub fn leave_plot(&mut self) -> bool {
        if self.hover.take().is_none() {
            return false;
        }
        self.timeline.clear();
        true
    }

    pub fn pointer(
        &mut self,
        fraction: f64,
        row: u16,
        kind: crossterm::event::MouseEventKind,
    ) -> bool {
        use crossterm::event::MouseEventKind::*;
        let ns = self.timeline.view().at(fraction, self.duration);
        match kind {
            Down(_) => {
                self.hover = None;
                self.mouse_drag = true;
                self.begin(ns);
            }
            Drag(_) | Up(_) if self.mouse_drag => {
                self.timeline.cursor = Some(ns);
                if matches!(kind, Up(_)) {
                    self.timeline.finish();
                    self.mouse_drag = false;
                }
            }
            Moved if !self.measuring() && self.timeline.range().is_none() => {
                self.timeline.cursor = Some(ns);
                self.hover = Some((fraction, row));
            }
            _ => return false,
        }
        true
    }

    fn navigate_time(&mut self, key: KeyCode) -> bool {
        let view = self.timeline.view();
        let cursor = self
            .timeline
            .cursor
            .unwrap_or_else(|| view.at(0.5, self.duration));
        match key {
            KeyCode::Char('R') => {
                if self.measuring() {
                    self.timeline.finish();
                } else {
                    self.begin(cursor);
                }
            }
            KeyCode::Char(c @ (',' | '.')) => {
                if !self.measuring() {
                    self.timeline.clear();
                }
                let left = view.at(0., self.duration);
                let right = view.at(1., self.duration);
                let step =
                    ((right - left) / u64::from(self.plot_width.saturating_sub(1).max(1))).max(1);
                self.timeline.cursor = Some(if c == ',' {
                    cursor.saturating_sub(step).max(left)
                } else {
                    cursor.saturating_add(step).min(right)
                });
            }
            KeyCode::Enter if self.timeline.range().is_some() => {
                self.timeline.zoom_range(self.duration);
                self.zoom = Zoom::Range;
            }
            KeyCode::Backspace if !self.timeline.levels().is_empty() => {
                self.back_to(self.timeline.levels().len() - 1);
            }
            KeyCode::Char('0') => self.fit(),
            KeyCode::Esc if self.timeline.cursor.is_some() => self.timeline.clear(),
            _ => return false,
        }
        self.mouse_drag = false;
        self.hover = None;
        true
    }

    pub fn scroll_breakdown(&mut self, forward: bool, amount: usize) {
        if let Some(top) = &mut self.breakdown_top {
            *top = if forward {
                top.saturating_add(amount)
            } else {
                top.saturating_sub(amount)
            };
        }
    }

    pub fn key(&mut self, key: KeyCode, profile: &Profile, histogram: bool) -> bool {
        if self.editing {
            match key {
                KeyCode::Enter => self.editing = false,
                KeyCode::Esc => {
                    self.search = TextInput::default();
                    self.editing = false;
                }
                _ => {
                    self.search.key(key, 80);
                }
            }
            return true;
        }
        if !histogram && self.duration > 0 {
            if let Some(top) = &mut self.breakdown_top
                && self.breakdown_page > 0
            {
                match key {
                    KeyCode::Home => {
                        *top = 0;
                        return true;
                    }
                    KeyCode::End => {
                        *top = usize::MAX;
                        return true;
                    }
                    KeyCode::PageUp | KeyCode::PageDown => {
                        self.scroll_breakdown(key == KeyCode::PageDown, self.breakdown_page);
                        return true;
                    }
                    _ => {}
                }
            }
            if self.navigate_time(key) {
                return true;
            }
        }
        match key {
            KeyCode::Char(c @ ('J' | 'Z')) if !histogram => {
                let target = if c == 'J' {
                    Zoom::Later
                } else {
                    Zoom::Selected
                };
                self.timeline.fit();
                self.mouse_drag = false;
                self.zoom = if self.zoom == target {
                    Zoom::Fit
                } else {
                    target
                };
                return true;
            }
            KeyCode::Char('/') => {
                self.editing = true;
                self.search.select_all();
                return true;
            }
            KeyCode::Esc if !self.search.text().is_empty() => {
                self.search = TextInput::default();
                return true;
            }
            KeyCode::Left
            | KeyCode::Right
            | KeyCode::Up
            | KeyCode::Down
            | KeyCode::PageUp
            | KeyCode::PageDown
            | KeyCode::Enter
            | KeyCode::Home
            | KeyCode::End => {}
            _ => return false,
        }
        let sections = self.visible_sections(profile, histogram);
        let rows = rows(
            &sections,
            &self.folded,
            &self.search.text().trim().to_lowercase(),
            histogram,
        );
        if rows.is_empty() {
            return true;
        }
        let i = self.index(&rows);
        let r = &rows[i];
        let last = rows.len() - 1;
        let open = rows.get(i + 1).is_some_and(|next| next.parent == Some(i));
        let to = match key {
            KeyCode::Up => i.saturating_sub(1),
            KeyCode::Down => (i + 1).min(last),
            KeyCode::Home => 0,
            KeyCode::End => last,
            KeyCode::PageUp => i.saturating_sub(self.page.max(1)),
            KeyCode::PageDown => (i + self.page.max(1)).min(last),
            KeyCode::Left if !open => r.parent.unwrap_or(i),
            KeyCode::Right if open => i + 1,
            _ if r.branch && self.search.text().trim().is_empty() => {
                if !self.folded.remove(&r.key) {
                    self.folded.insert(r.key.clone());
                }
                i
            }
            _ => i,
        };
        self.selected = rows[to].key.clone();
        true
    }
}

fn draw_breakdown(frame: &mut Frame<'_>, area: Rect, report: &RangeBreakdown, top: &mut usize) {
    let [stage, start, end, elapsed, shared] = RangeBreakdown::HEADERS;
    let narrow = area.width < 68;
    let header = if narrow {
        format!("{elapsed:>10} {shared:>10}  {stage}")
    } else {
        format!("{start:>10} {end:>10} {elapsed:>10} {shared:>10}  {stage}")
    };
    let mut lines = Vec::new();
    for [name, a, b, total, overlap] in report.rows() {
        let values = if narrow {
            format!("{total:>10} {overlap:>10}  ")
        } else {
            format!("{a:>10} {b:>10} {total:>10} {overlap:>10}  ")
        };
        let indent = values.len();
        let space = usize::from(area.width).saturating_sub(indent);
        for (i, mut line) in crate::settings::wrapped_lines(name, space.max(12))
            .into_iter()
            .enumerate()
        {
            let prefix = if i == 0 {
                values.clone()
            } else {
                " ".repeat(indent)
            };
            if space < 12 {
                if i == 0 {
                    lines.push(Line::raw(prefix));
                }
            } else {
                line.spans.insert(0, prefix.into());
            }
            lines.push(line);
        }
        if narrow {
            lines.push(Line::raw(format!("  {a}–{b} µs")).gray());
        }
    }
    let height = area.height.saturating_sub(1) as usize;
    *top = (*top).min(lines.len().saturating_sub(height));
    frame.render_widget(
        Line::raw(header).gray().bold(),
        Rect::new(area.x, area.y, area.width, 1),
    );
    for (i, line) in lines.into_iter().skip(*top).take(height).enumerate() {
        frame.render_widget(
            line,
            Rect::new(area.x, area.y + 1 + i as u16, area.width, 1),
        );
    }
}

fn micros(ns: u64) -> String {
    let us = ns as f64 / 1000.;
    if us < 10000. {
        format!("{us:.3}")
    } else if us < 100000. {
        format!("{us:.2}")
    } else if us < 1000000. {
        format!("{us:.1}")
    } else {
        format!("{us:.0}")
    }
}

impl Row<'_> {
    fn color(&self, histogram: bool) -> Color {
        let Some(span) = self.span else {
            return Color::Gray;
        };
        let [r, g, b, _] = if histogram {
            span.row
                .distribution_color(span.gpu.is_some(), span.algorithm.map(|a| a.first))
        } else {
            span.color()
        }
        .to_array();
        Color::Rgb(r, g, b)
    }

    fn stats(&self) -> (Distribution, &[u64]) {
        let Some(s) = self.span else {
            return (Distribution::default(), &[]);
        };
        s.distribution()
    }

    fn latest(&self) -> String {
        let Some(s) = self.span else {
            return String::new();
        };
        let total = s.total();
        if Span::raw(&total).width() <= 8 {
            total
        } else if s.row.status.is_empty() || s.gpu.is_some() {
            let (start, end) = s.interval();
            micros(end.saturating_sub(start))
        } else {
            "—".into()
        }
    }

    fn bars(
        &self,
        width: usize,
        hist: Option<(usize, usize)>,
        focus: Option<(u64, u64)>,
    ) -> String {
        let Some(s) = self.span else {
            return if self.bounds.1 == 0 {
                "Previous activations".into()
            } else {
                format!("{} µs from first stage", micros(self.bounds.1))
            };
        };
        if let Some(range) = hist {
            let (stats, bins) = self.stats();
            if bins.is_empty() {
                return "—".into();
            }
            return histogram_bars(bins, stats.n, range, width);
        }
        let (start, end) = s.interval();
        if end <= start || width == 0 {
            return s.row.status.clone();
        }
        let (origin, ns) = focus.filter(|_| s.gpu.is_none()).unwrap_or(self.bounds);
        if end <= origin || start >= origin.saturating_add(ns) {
            return String::new();
        }
        let x = |t: u64| t.saturating_sub(origin).min(ns) as f64 / ns as f64 * width as f64;
        let left = (x(start) as usize).min(width - 1);
        let right = (x(end).round() as usize).clamp(left + 1, width);
        format!(
            "{}{}",
            " ".repeat(left),
            if s.wake { "░" } else { "█" }.repeat(right - left)
        )
    }
}

// Align ticks with host spans. Device spans keep their own replay time base.
fn ruler(width: usize, offset: u64, duration: u64) -> String {
    let tick = |ns: u64| {
        format!(
            "{:.prec$}",
            ns as f64 / 1000.,
            prec = if duration < 10_000 { 3 } else { 2 }
        )
    };
    let right = tick(offset + duration);
    let spacing = right.len() + 4;
    if width < 2 * spacing {
        return "Elapsed µs".into();
    }
    let steps = ((width - right.len()) / spacing).min(12);
    let mut text = String::new();
    for i in 0..=steps {
        let label = tick(offset + (duration as u128 * i as u128 / steps as u128) as u64);
        let x = (i * width / steps)
            .saturating_sub(label.len() / 2)
            .min(width - label.len());
        text.push_str(&" ".repeat(x.saturating_sub(text.len())));
        text.push_str(&label);
    }
    text
}

fn prefix(rows: &[Row<'_>], i: usize) -> String {
    let mut parts = Vec::new();
    let mut child = i;
    while let Some(parent) = rows[child].parent {
        let last = !rows[child + 1..].iter().any(|r| r.parent == Some(parent));
        parts.push(match (last, child == i) {
            (true, true) => "└─",
            (false, true) => "├─",
            (true, false) => "  ",
            (false, false) => "│ ",
        });
        child = parent;
    }
    let mut prefix: String = parts.into_iter().rev().collect();
    prefix.push_str(if !rows[i].branch {
        "  "
    } else if rows.get(i + 1).is_some_and(|r| r.parent == Some(i)) {
        "▼ "
    } else {
        "▶ "
    });
    prefix
}

// Keep the label and latest value on small tiles. Use extra columns for the
// distribution only when they leave enough room to see the shape of a trace.
struct Columns {
    name: u16,
    plot: u16,
    count: usize,
}
const METRICS: [&str; 6] = ["Now", "p50", "p99", "p99.9", "Max", "Samples"];
impl Columns {
    fn new(width: u16, pinned: bool) -> Self {
        if pinned {
            let count = usize::from(width >= 9) + usize::from(width >= 80);
            let space = width.saturating_sub(9 * count as u16);
            let name = (width / 2).clamp(18, 48).min(space);
            return Self {
                name,
                plot: space - name,
                count,
            };
        }
        let count = [9, 54, 70, 89, 111, 126]
            .iter()
            .filter(|&&w| width >= w)
            .count();
        let space = width.saturating_sub(9 * count as u16);
        let name = (width / 3).clamp(18, 48).min(space);
        Self {
            name,
            plot: space - name,
            count,
        }
    }

    fn indices(&self) -> impl Iterator<Item = usize> + '_ {
        (0..METRICS.len()).filter(|&i| match i {
            1 => self.count >= 3,
            2 => self.count >= 2,
            3 => self.count >= 5,
            4 => self.count >= 4,
            _ => i < self.count,
        })
    }

    fn render(
        &self,
        frame: &mut Frame<'_>,
        area: Rect,
        label: Line<'_>,
        plot: Span<'_>,
        values: &[String],
    ) {
        let mut at = area;
        at.width = self.name.saturating_sub(1);
        frame.render_widget(label, at);
        at.x += self.name;
        at.width = self.plot;
        frame.render_widget(plot, at);
        at.x += self.plot;
        at.width = 9;
        for index in self.indices() {
            let Some(value) = values.get(index) else {
                break;
            };
            frame.render_widget(Line::raw(value.as_str()).right_aligned(), at);
            at.x += at.width;
        }
    }
}

// Align values with the same labelled fields used by the egui panels.
fn draw_fields(frame: &mut Frame<'_>, area: Rect, fields: &[TimingField]) {
    // Round the column boundaries, so rows of four and eight line up.
    let edge = |i: usize| area.x + (i * area.width as usize / fields.len()) as u16;
    for (i, field) in fields.iter().enumerate() {
        let at = Rect::new(
            edge(i),
            area.y,
            (edge(i + 1) - edge(i)).saturating_sub(1),
            1,
        );
        let label = if field.label.chars().count() > at.width as usize {
            field.label.strip_suffix(" · µs").unwrap_or(field.label)
        } else {
            field.label
        };
        frame.render_widget(label.gray(), at);
        let value = field.value.as_str().bold();
        frame.render_widget(
            if field.alert { value.yellow() } else { value },
            Rect { y: at.y + 1, ..at },
        );
    }
}

impl Waterfall {
    pub fn draw(
        &mut self,
        frame: &mut Frame<'_>,
        mut area: Rect,
        profile: &Profile,
        histogram: bool,
        windows: &pipewireao_gui::profiling::LatencyWindows,
        mouse: &mut MouseTargets,
    ) {
        if area.is_empty() {
            return;
        }
        let has_windows = histogram && windows.available();
        let window = if has_windows {
            self.window
        } else {
            Default::default()
        };
        let p = windows.select(profile, window);
        let sections = self.visible_sections(p, histogram);
        let query = self.search.text().trim().to_lowercase();
        let rows = rows(&sections, &self.folded, &query, histogram);
        let current = self.index(&rows);
        let line = |y| Rect::new(area.x, area.y + y, area.width, 1);
        let mut head = 0;
        if self.editing {
            self.search.draw(
                frame,
                line(head),
                "Find spans · Enter apply · Esc clear   ",
                Style::new().yellow(),
            );
            head += 1;
        } else if histogram || !query.is_empty() {
            let mut title = Vec::new();
            if histogram {
                title.push("Log histogram".bold());
                if has_windows {
                    title.push(format!("  W: WFS [{}]", window.label()).into());
                }
                title.push("  processing order · log duration & share".gray());
            }
            if !query.is_empty() {
                title.push(format!(" /{query} · Esc clear ").yellow());
            }
            frame.render_widget(Line::from(title), line(head));
            head += 1;
        }
        if area.height <= head {
            return;
        }
        if rows.is_empty() {
            let text = if query.is_empty() {
                p.summary_for(window)
            } else {
                "No matching spans · Esc clears search".into()
            };
            frame.render_widget(Line::raw(text).gray(), line(head));
            return;
        }
        if histogram {
            if area.height >= head + 6 {
                frame.render_widget(Line::raw(p.summary_for(window)).gray(), line(head));
                head += 1;
            }
        } else if p.parents.is_empty() && area.height >= head + 6 && area.width >= 48 {
            let first = sections[0].spans[0].row;
            draw_fields(frame, line(head), &first.trace_header());
            head += 2;
        }
        if area.height >= head + 6
            && area.width >= 88
            && let Some((r, f)) = p
                .rows
                .iter()
                .filter_map(|r| r.frame.as_ref().map(|f| (r, f)))
                .max_by_key(|(_, f)| f.cumulative)
        {
            draw_fields(frame, line(head), &r.frame_fields(f));
            head += 2;
        }
        let follow = match sections.as_slice() {
            [section] if !histogram => match self.zoom {
                Zoom::Later => section.later_stages(),
                Zoom::Selected => rows[current]
                    .span
                    .filter(|s| s.gpu.is_none())
                    .and_then(|s| {
                        let (start, end) = s.interval();
                        (end > start).then(|| (start, end - start))
                    }),
                Zoom::Fit | Zoom::Range => None,
            },
            _ => None,
        };
        let pinned = !p.parents.is_empty();
        let columns = Columns::new(area.width, pinned);
        self.plot_width = columns.plot;
        let mut focus = follow;
        self.duration = 0;
        if !histogram && let [section] = sections.as_slice() {
            let (origin, ns) = section.bounds();
            self.duration = ns;
            if matches!(self.zoom, Zoom::Selected | Zoom::Later) {
                let view = follow.map_or_else(TimeView::default, |(start, d)| {
                    let a = start.saturating_sub(origin);
                    TimeView::window(a, a + d, ns)
                });
                self.timeline.set(view, false);
            }
            if let Some((fraction, _)) = self.hover {
                self.timeline.cursor = Some(self.timeline.view().at(fraction, ns));
            } else if let Some(t) = self.timeline.cursor {
                self.timeline.cursor = Some(t.clamp(
                    self.timeline.view().at(0., ns),
                    self.timeline.view().at(1., ns),
                ));
            }
            if self.zoom == Zoom::Range && !self.timeline.levels().is_empty() {
                let view = self.timeline.view();
                let start = view.at(0., ns);
                focus = Some((origin + start, view.at(1., ns) - start));
            }
            if area.height >= head + 4 {
                let mut controls = Vec::new();
                let mut left = area.x;
                for (index, level) in self.timeline.levels().iter().enumerate() {
                    let label = if index == 0 {
                        "Full".into()
                    } else {
                        level.label(ns)
                    };
                    let w = label.chars().count() as u16;
                    if left
                        + w
                        + 3
                        + if self.timeline.range().is_some() {
                            41
                        } else {
                            24
                        }
                        > area.right()
                    {
                        break;
                    }
                    mouse
                        .breadcrumbs
                        .push((Rect::new(left, area.y + head, w, 1), index));
                    controls.push(label.light_blue().underlined());
                    controls.push(" › ".gray());
                    left += w + 3;
                }
                if let Some(label) = self.timeline.measurement() {
                    controls.push(label.bold());
                    controls.push("   Enter zoom · Esc clear".gray());
                } else if let Some(cursor) = self.timeline.cursor {
                    controls.push(format!("{} µs", timeline_time(cursor)).bold());
                    controls.push(
                        if self.measuring() {
                            "   , . Move end · Enter zoom"
                        } else {
                            "   , . Move · R mark"
                        }
                        .gray(),
                    );
                } else if !self.timeline.levels().is_empty() {
                    controls.push(self.timeline.view().label(ns).bold());
                    controls.push("   Backspace up · 0 fit".gray());
                } else {
                    controls.push("Drag to measure · , . Move cursor · R Mark range".gray());
                }
                frame.render_widget(Line::from(controls), line(head));
                head += 1;
            }
        }
        if !histogram
            && !self.measuring()
            && area.height >= head + 2
            && let [section] = sections.as_slice()
            && let Some(report) = self.timeline.breakdown(section)
        {
            let summary_height = if area.width >= 56 && area.height >= head + 6 {
                2
            } else {
                1
            };
            let remaining = area.height - head - summary_height;
            let mut table_height = 0;
            self.breakdown_page = 0;
            if let Some(top) = &mut self.breakdown_top
                && remaining >= 4
            {
                // Leave room for the ruler, visible spans and selection details.
                let chart = (usize::from(remaining) * 3 / 5).min(rows.len() + 3) as u16;
                table_height = remaining - chart;
                let table = Rect::new(
                    area.x,
                    area.bottom() - table_height,
                    area.width,
                    table_height,
                );
                self.breakdown_page = usize::from(table.height - 1);
                mouse.breakdown = Some(table);
                draw_breakdown(frame, table, &report, top);
            }
            area.height -= summary_height + table_height;
            let key = if self.breakdown_top.is_some() {
                "[D] Summary"
            } else {
                "[D] Breakdown"
            };
            frame.render_widget(key.light_blue(), line(area.height));
            let summary = Rect::new(
                area.x + 15,
                area.bottom(),
                area.width.saturating_sub(15),
                summary_height,
            );
            if summary_height == 2 {
                draw_fields(frame, summary, &report.fields());
            } else {
                let [solo, overlap, gap] = report.fields();
                frame.render_widget(
                    format!(
                        "Solo {}  Overlap {}  Gap {} µs",
                        solo.value, overlap.value, gap.value
                    ),
                    summary,
                );
            }
        } else if !histogram && area.height >= head + 5 {
            let mut key = Vec::new();
            let mut used = 0;
            for (label, color) in waterfall_legend(&sections) {
                let width = label.len() + 4;
                if used + width > area.width as usize && used > 0 && area.height >= head + 6 {
                    frame.render_widget(Line::from(std::mem::take(&mut key)), line(head));
                    head += 1;
                    used = 0;
                }
                let [r, g, b, _] = color.to_array();
                key.push("■ ".fg(Color::Rgb(r, g, b)));
                key.push(format!("{label}  ").gray());
                used += width;
            }
            frame.render_widget(Line::from(key), line(head));
            head += 1;
        }
        let hist = histogram.then(|| {
            p.visible_histogram_range(!self.hide_async)
                .unwrap_or((0, 0))
        });
        if area.height > head + 1 {
            let scale = if let Some((lo, hi)) = hist {
                if lo == hi {
                    "No bins".into()
                } else {
                    let w = columns.plot as usize;
                    let left = histogram_tick(lo as f64);
                    let right = histogram_tick(hi as f64);
                    let mid = histogram_tick((lo + hi) as f64 / 2.);
                    if w >= 27 {
                        let a = (w - mid.len()) / 2;
                        format!("{left:<a$}{mid}{right:>b$}", b = w - a - mid.len())
                    } else {
                        format!("{left}–{right}")
                    }
                }
            } else if let [section] = sections.as_slice() {
                let bounds = section.bounds();
                let (start, duration) = focus.unwrap_or(bounds);
                ruler(
                    columns.plot as usize,
                    start.saturating_sub(bounds.0),
                    duration,
                )
            } else {
                "Elapsed µs".into()
            };
            frame
                .buffer_mut()
                .set_style(line(head), Style::new().gray().bold());
            let mut headers = METRICS.map(String::from);
            if pinned {
                headers[0] = "Total".into();
                headers[2] = if self.comparison.is_some() {
                    "Δ"
                } else {
                    "Start"
                }
                .into();
            }
            columns.render(
                frame,
                line(head),
                match (focus, self.zoom) {
                    (Some(_), Zoom::Later) => "Later stages · µs",
                    (Some(_), Zoom::Selected) => "Selected span · µs",
                    _ => "Span · µs",
                }
                .into(),
                scale.into(),
                &headers,
            );
            head += 1;
        }
        let detail = area
            .height
            .saturating_sub(head + 1)
            .min(if area.height >= 12 { 2 } else { 1 });
        self.page = (area.height - head - detail) as usize;
        self.top = self
            .top
            .min(current)
            .min(rows.len().saturating_sub(self.page))
            .max((current + 1).saturating_sub(self.page));
        if self.duration > 0 && columns.plot > 1 {
            mouse.timeline = Some(Rect::new(
                area.x + columns.name,
                area.y + head,
                columns.plot,
                self.page.min(rows.len()) as u16,
            ));
        }
        for (i, r) in rows.iter().enumerate().skip(self.top).take(self.page) {
            let at = line(head + (i - self.top) as u16);
            let color = r.color(hist.is_some());
            let selected = i == current;
            let mut style = Style::new();
            if selected {
                style = style.bg(Color::Rgb(38, 49, 65)).white().bold();
            }
            frame.buffer_mut().set_style(at, style);
            let marker = if selected { "›".white() } else { " ".into() };
            let indent = prefix(&rows, i);
            let toggle_width = if r.branch {
                1 + indent.chars().count() as u16
            } else {
                0
            };
            mouse.profile_rows.push((at, r.key.clone(), toggle_width));
            let label = Line::from(vec![marker, indent.gray(), Span::raw(r.label.as_str())]);
            let (d, _) = r.stats();
            let stat = |ns| if d.n == 0 { "—".into() } else { micros(ns) };
            let values = [
                r.latest(),
                stat(d.p50),
                if let Some(reference) = &self.comparison {
                    r.span.map(|s| reference.delta(s)).unwrap_or_default()
                } else if pinned {
                    r.span
                        .map(|s| micros(s.start_offset(r.bounds.0)))
                        .unwrap_or_default()
                } else {
                    stat(d.p99)
                },
                if d.n >= 1000 {
                    stat(d.p999)
                } else {
                    "—".into()
                },
                stat(d.max),
                d.n.to_string(),
            ];
            columns.render(
                frame,
                at,
                label,
                r.bars(columns.plot as usize, hist, focus).fg(color),
                if r.span.is_some() { &values } else { &[] },
            );
            if self.duration > 0
                && let Some(plot) = mouse.timeline
            {
                if r.span.is_none_or(|s| s.gpu.is_some()) {
                    mouse.independent_rows.push(at.y);
                    continue;
                }
                let column = |ns| {
                    plot.x
                        + (self
                            .timeline
                            .view()
                            .position(ns, self.duration)
                            .clamp(0., 1.)
                            * f64::from(plot.width - 1))
                        .round() as u16
                };
                if self.hover.is_some_and(|(_, row)| row == at.y) {
                    frame.buffer_mut().set_style(
                        Rect::new(plot.x, at.y, plot.width, 1),
                        Style::new().bg(Color::Rgb(44, 58, 76)),
                    );
                }
                if let Some((a, b)) = self.timeline.range() {
                    let left = column(a);
                    frame.buffer_mut().set_style(
                        Rect::new(left, at.y, column(b) - left + 1, 1),
                        Style::new().bg(Color::Rgb(48, 77, 108)),
                    );
                }
                if let Some(ns) = self.timeline.cursor {
                    let cell = &mut frame.buffer_mut()[(column(ns), at.y)];
                    cell.set_symbol("│")
                        .set_fg(Color::White)
                        .set_bg(if selected {
                            Color::Blue
                        } else {
                            Color::DarkGray
                        });
                }
            }
        }
        let row = &rows[current];
        if detail == 0 {
            return;
        }
        let y = area.height - detail;
        let mut caption = vec![
            format!("{}/{}  ", current + 1, rows.len()).gray(),
            row.label.as_str().bold(),
        ];
        if let Some(s) = row.span {
            let (start, end) = s.interval();
            let clock = if s.gpu.is_some() { "CUDA" } else { "host" };
            if !s.row.status.is_empty() {
                caption.push(format!("  {}", s.row.status).light_red());
            }
            if histogram && s.gpu.is_none() {
                caption.push(format!("  ·  {}", s.row.measurement()).into());
            } else {
                caption.push(
                    format!(
                        "  ·  {clock} {}–{} µs",
                        micros(start.saturating_sub(row.bounds.0)),
                        micros(end.saturating_sub(row.bounds.0)),
                    )
                    .into(),
                );
            }
            if let Some(f) = &s.row.frame {
                caption.push(format!("  ·  generation {}", f.generation).into());
            }
            if s.wake {
                caption.push("  ·  PipeWire scheduling delay before processing".into());
            }
            if s.row.xruns > 0 {
                caption.push(format!("  {} xruns", s.row.xruns).yellow());
            }
            for node in s.nodes() {
                caption.push(format!("  ·  {} {}", node.name, node.algorithm).into());
            }
        }
        frame.render_widget(Line::from(caption), line(y));
        if detail == 2 {
            let (d, _) = row.stats();
            if d.n > 0 {
                // The detail line has room for nanoseconds even when the
                // fixed-width table columns round longer measurements.
                let precise = |ns: u64| format!("{:.3}", ns as f64 / 1000.);
                let tail = if d.n >= 1000 {
                    precise(d.p999)
                } else {
                    "—".into()
                };
                let stats = vec![Span::raw(format!(
                    "n {}  p50 {}  p99 {}  p99.9 {tail}  max {} µs",
                    d.n,
                    precise(d.p50),
                    precise(d.p99),
                    precise(d.max)
                ))];
                frame.render_widget(Line::from(stats), line(y + 1));
            }
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use pipewireao_gui::profiling::{
        AlgorithmNode, AlgorithmSpan, FrameSummary, Replay, Timing, elapsed_counts,
    };
    use ratatui::{Terminal, backend::TestBackend};

    fn sample(role: Role, name: &str, start: u64, end: u64) -> Timing {
        Timing {
            name: name.into(),
            role,
            group: "Bench".into(),
            node_id: Some(2),
            display_name: None,
            nodes: Default::default(),
            cycle: 9,
            signal: if role == Role::Follower { 1000 } else { start },
            start,
            end,
            period: 10000,
            status: String::new(),
            xruns: 0,
            wait: Distribution::default(),
            elapsed: Distribution {
                n: 1,
                p50: end - start,
                p99: end - start,
                max: end - start,
                ..Default::default()
            },
            elapsed_bins: elapsed_counts(std::iter::once(end - start)),
            gpu: None,
            frame: None,
        }
    }

    pub(crate) fn graph() -> Profile {
        let mut stage = sample(Role::Stage, "Captured", 3000, 7000);
        stage.nodes = vec![AlgorithmNode {
            name: "Slopes".into(),
            algorithm: "Centroids".into(),
        }]
        .into();
        stage.gpu = Some(Replay {
            ns: 800,
            algorithms: vec![AlgorithmSpan {
                first: 0,
                limit: 1,
                start: 400,
                end: 800,
                ..Default::default()
            }],
            ..Default::default()
        });
        let mut unmatched = sample(Role::Stage, "Out of cycle", 12000, 14500);
        unmatched.group = "Controller".into();
        let mut previous = sample(Role::Async, "Diagnostics", 500, 700);
        previous.xruns = 2;
        Profile {
            rows: vec![
                sample(Role::Driver, "Camera", 1000, 9000),
                sample(Role::Follower, "Control", 2000, 8000),
                stage,
                previous,
                unmatched,
            ],
            ..Default::default()
        }
    }

    fn render(
        view: &mut Waterfall,
        p: &Profile,
        w: u16,
        h: u16,
        histogram: bool,
    ) -> (String, MouseTargets) {
        let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
        let mut mouse = MouseTargets::default();
        let frame = term
            .draw(|frame| {
                view.draw(
                    frame,
                    frame.area(),
                    p,
                    histogram,
                    &Default::default(),
                    &mut mouse,
                )
            })
            .unwrap();
        let text = frame
            .buffer
            .content
            .chunks(w as usize)
            .map(|row| row.iter().map(|cell| cell.symbol()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n");
        (text, mouse)
    }

    #[test]
    fn paired_timeline_uses_the_waterfall_tree_and_navigation() {
        let mut p = graph();
        p.rows[2].gpu.as_mut().unwrap().algorithms[0].end = 750;
        p.rows[2].gpu.as_mut().unwrap().phases = Some(pipewireao_gui::profiling::ReplayPhases {
            launch: [450, 500],
            synchronize: [500, 1800],
            setup: [5, 50],
            readback: [750, 800],
        });
        let mut view = Waterfall {
            replays_only: true,
            ..Default::default()
        };
        let (text, _) = render(&mut view, &p, 145, 22, false);
        for label in [
            "CUDA graph launch",
            "Launch return to sync",
            "Slopes",
            "Readback",
        ] {
            assert!(
                text.lines().any(|l| l.contains(label) && l.contains('█')),
                "{text}"
            );
        }
        assert!(!text.contains("Out of cycle"));
        assert!(view.key(KeyCode::Left, &p, false));
        assert!(!render(&mut view, &p, 145, 22, false).0.contains("Readback"));
        assert!(view.key(KeyCode::Right, &p, false));
        view.key(KeyCode::End, &p, false);
        assert!(render(&mut view, &p, 100, 10, false).0.contains("Readback"));
    }

    #[test]
    fn tree_keeps_clocks_separate_and_search_reveals_folded_nodes() {
        let mut p = graph();
        let mut view = Waterfall::default();
        {
            let sections = sections(&p);
            let rows = rows(&sections, &view.folded, "", false);
            assert_eq!(rows[3].parent, Some(1));
            assert_eq!(rows[5].parent, Some(4));
            assert_eq!(rows[5].bars(8, None, None), "    ████");
            assert_eq!(rows[2].bars(8, None, None), "░");
            assert_eq!(rows[3].bars(8, None, None), "  ████");
            assert_ne!(rows[3].color(false), rows[4].color(false));
            assert_eq!(rows[7].parent, Some(6));
            assert_eq!(rows[9].bounds, (500, 200));
        }
        let mut capture = p.clone();
        capture.rows.retain(|r| r.group == "Controller");
        let text = render(&mut view, &capture, 140, 25, false).0;
        assert!(text.contains("▼ Host stages") && text.contains("Out of cycle"));
        let (text, mouse) = render(&mut view, &p, 140, 25, false);
        assert!(
            text.contains("▼ Camera")
                && text.contains("GPU plan · 1 step")
                && text.contains("Slopes")
                && text.contains("└─")
        );
        let (_, key, toggle) = &mouse.profile_rows[1];
        assert!(*toggle > 0);
        view.click(key, true);
        assert!(!render(&mut view, &p, 140, 25, false).0.contains("Slopes"));
        for row in &mut p.rows {
            row.cycle += 1;
        }
        for c in "/CENTROIDS".chars() {
            assert!(view.key(KeyCode::Char(c), &p, false));
        }
        assert!(
            render(&mut view, &p, 140, 25, false)
                .0
                .contains("Find spans")
        );
        view.key(KeyCode::Enter, &p, false);
        let filtered = render(&mut view, &p, 140, 25, false).0;
        assert!(
            filtered.contains("Slopes")
                && filtered.contains("Control")
                && !filtered.contains("Diagnostics")
        );
        view.key(KeyCode::Esc, &p, false);
        assert!(!render(&mut view, &p, 140, 25, false).0.contains("Slopes"));
        view.key(KeyCode::Right, &p, false);
        assert!(render(&mut view, &p, 140, 25, false).0.contains("Slopes"));
        view.key(KeyCode::Left, &p, false);
        view.key(KeyCode::Left, &p, false);
        view.key(KeyCode::Enter, &p, false);
        let sections = sections(&p);
        let folded = rows(&sections, &view.folded, "", false);
        assert!(!folded.iter().any(|row| row.label == "Control"));
        assert!(folded.iter().any(|row| row.label == "Controller"));
    }

    #[test]
    fn producer_histograms_are_only_visible_in_distributions() {
        let mut p = graph();
        let mut row = p.rows.remove(0);
        row.role = Role::Stage;
        row.name = "Reconstruction".into();
        p.rows.clear();
        p.histograms.push(row);
        let view = Waterfall::default();
        assert!(view.visible_sections(&p, false).is_empty());
        let hist = view.visible_sections(&p, true);
        assert_eq!(rows(&hist, &view.folded, "", true).len(), 1);
    }

    #[test]
    fn resizing_paging_and_histograms_share_selection() {
        let p = graph();
        let mut view = Waterfall::default();
        let (narrow, _) = render(&mut view, &p, 44, 8, false);
        let (wide, _) = render(&mut view, &p, 170, 8, false);
        assert!(wide.matches('█').count() > narrow.matches('█').count());
        assert!(wide.contains("Samples") && !narrow.contains("Samples"));
        view.key(KeyCode::PageDown, &p, false);
        let (page, _) = render(&mut view, &p, 170, 8, true);
        assert!(
            page.contains("Log histogram") && page.contains("/5 "),
            "{page}"
        );
        let sections = sections(&p);
        let hist = p.distribution_sections();
        let ordered = rows(&hist, &view.folded, "", true);
        assert!(
            ordered.iter().position(|r| r.label == "Slopes").unwrap()
                < ordered
                    .iter()
                    .position(|r| r.label == "Cycle · Camera")
                    .unwrap()
        );
        view.hide_async = true;
        let filtered = view.visible_sections(&p, true);
        assert_eq!(rows(&filtered, &view.folded, "", true).len(), 4);
        assert_eq!(view.visible_sections(&p, false).len(), sections.len());
        view.key(KeyCode::End, &p, false);
        let (last, _) = render(&mut view, &p, 140, 8, false);
        assert!(last.contains("10/10") && last.contains("2 xruns"));
        view.key(KeyCode::PageUp, &p, false);
        view.key(KeyCode::Home, &p, false);
        for (w, h) in [
            (1, 1),
            (3, 2),
            (8, 4),
            (16, 7),
            (33, 11),
            (54, 14),
            (75, 18),
            (120, 22),
        ] {
            render(&mut view, &p, w, h, true);
            render(&mut view, &p, w, h, false);
        }
        for c in "/unknown".chars() {
            view.key(KeyCode::Char(c), &p, false);
        }
        assert!(render(&mut view, &p, 80, 8, true).0.contains("No matching"));
        view.key(KeyCode::Esc, &p, false);
        assert!(view.key(KeyCode::Down, &p, false));
    }

    #[test]
    fn incomplete_spans_keep_their_status_visible() {
        let mut p = Profile::default();
        let mut r = sample(Role::Driver, "WFS", 0, 0);
        r.status = "Early finish".into();
        p.rows.push(r);
        let (text, _) = render(&mut Waterfall::default(), &p, 72, 12, false);
        let row = text.lines().find(|s| s.contains("WFS")).unwrap();
        assert!(row.contains("Early finish"), "{row}");
    }

    #[test]
    fn ruler_and_legend_follow_the_selected_host_interval() {
        for width in 16..240 {
            let ticks = ruler(width, 100_000, 5_000);
            assert!(ticks.len() <= width);
        }
        let mut view = Waterfall::default();
        let mut p = graph();
        p.rows.truncate(3);
        let mut term = Terminal::new(TestBackend::new(160, 20)).unwrap();
        let mut mouse = MouseTargets::default();
        view.key(KeyCode::Down, &p, false);
        view.key(KeyCode::Char('Z'), &p, false);
        let screen = term
            .draw(|f| view.draw(f, f.area(), &p, false, &Default::default(), &mut mouse))
            .unwrap();
        let text: String = screen.buffer.content.iter().map(|c| c.symbol()).collect();
        assert!(text.contains("Signal to start") && text.contains("GPU replay"));
        assert!(
            text.contains("Selected span") && text.contains("7.000"),
            "{text}"
        );
        view.key(KeyCode::Char('Z'), &p, false);
        assert!(view.zoom == Zoom::Fit);
        use crossterm::event::MouseEventKind;
        let host = mouse.profile_rows[1].0.y;
        assert!(view.pointer(0.25, host, MouseEventKind::Moved));
        let (text, targets) = render(&mut view, &p, 160, 20, false);
        assert!(text.contains("2.000 µs") && text.contains("R mark"));
        for row in targets.independent_rows {
            let plot = targets.timeline.unwrap();
            let gpu = text
                .lines()
                .nth(row as usize)
                .unwrap()
                .chars()
                .skip(plot.x as usize)
                .take(plot.width as usize);
            assert!(!gpu.into_iter().any(|ch| ch == '│'));
        }
        assert!(view.leave_plot());
        assert!(!view.leave_plot());
        view.key(KeyCode::Char('.'), &p, false);
        view.key(KeyCode::Char('R'), &p, false);
        assert!(render(&mut view, &p, 160, 20, false).0.contains("Move end"));
        view.key(KeyCode::Char(','), &p, false);
        assert!(render(&mut view, &p, 160, 20, false).0.contains('Δ'));
    }

    #[test]
    fn range_breakdown_scrolls_and_preserves_the_selection() {
        let mut view = Waterfall::default();
        let mut p = graph();
        p.rows.truncate(3);
        p.rows
            .push(sample(Role::Stage, "Reconstruction", 5000, 8000));
        render(&mut view, &p, 130, 20, false);
        view.begin(7500);
        view.timeline.cursor = Some(1000);
        view.timeline.finish();
        let text = render(&mut view, &p, 130, 20, false).0;
        assert!(
            text.contains("Solo · µs")
                && text.contains("Overlap · µs")
                && text.contains("Unaccounted · µs")
                && text.contains("1.500"),
            "{text}"
        );
        view.breakdown_top = Some(0);
        let (text, mouse) = render(&mut view, &p, 130, 20, false);
        assert!(text.contains("Overlap · Slopes / Reconstruction"), "{text}");
        assert!(mouse.timeline.unwrap().bottom() <= mouse.breakdown.unwrap().y);
        assert!(text.contains("In range") && text.contains("Shared"));
        for key in [
            KeyCode::Down,
            KeyCode::Up,
            KeyCode::PageDown,
            KeyCode::PageUp,
            KeyCode::Home,
            KeyCode::End,
        ] {
            assert!(view.key(key, &p, false));
            render(&mut view, &p, 48, 9, false);
        }
        assert!(
            render(&mut view, &p, 48, 9, false)
                .0
                .contains("7.000–7.500 µs")
        );
        view.breakdown_top = None;
        assert!(render(&mut view, &p, 130, 20, false).1.timeline.is_some());
        assert_eq!(view.timeline.range(), Some((1000, 7500)));
        view.breakdown_top = Some(0);
        view.key(KeyCode::Enter, &p, false);
        assert_eq!(view.timeline.view().label(8000), "1.000–7.500 µs");
    }

    #[test]
    fn waterfall_colors_bars_and_keeps_text_neutral() {
        let mut term = Terminal::new(TestBackend::new(140, 25)).unwrap();
        let mut view = Waterfall::default();
        let p = graph();
        let mut mouse = MouseTargets::default();
        let screen = term
            .draw(|f| view.draw(f, f.area(), &p, false, &Default::default(), &mut mouse))
            .unwrap();
        let tree = sections(&p);
        for (i, name) in [(1, "Control"), (3, "Slopes")] {
            let y = mouse.profile_rows[i].0.y as usize;
            let line = &screen.buffer.content[y * 140..(y + 1) * 140];
            let label = line.iter().find(|c| name.starts_with(c.symbol())).unwrap();
            assert!(
                matches!(label.fg, Color::Reset | Color::Gray),
                "{name}: {:?}",
                label.fg
            );
            let [r, g, b, _] = tree[0].spans[i].color().to_array();
            assert!(
                line.iter()
                    .any(|c| c.symbol() == "█" && c.fg == Color::Rgb(r, g, b))
            );
        }
    }

    #[test]
    fn cumulative_counts_are_preserved() {
        let mut p = Profile::default();
        let mut r = sample(Role::Frame, "WFS to command", 200, 9000);
        r.frame = Some(FrameSummary {
            intervals: Vec::new(),
            received: 1000,
            late: 1,
            missing: 2,
            generation: 4,
            cumulative: true,
            peaks: vec![1000, 12000],
            windows: None,
            last_late: None,
        });
        r.elapsed.n = 1000;
        p.rows.push(r);
        let (text, _) = render(&mut Waterfall::default(), &p, 140, 16, false);
        for expected in [
            "Received",
            "Late",
            "Missing",
            "generation 4",
            "WFS to command",
            "Elapsed · µs",
            "Period · µs",
        ] {
            assert!(text.contains(expected), "{text}");
        }
        let lines: Vec<_> = text.lines().collect();
        let column = |row: usize, name| lines[row].split_once(name).unwrap().0.chars().count();
        assert_eq!(column(0, "Elapsed"), column(2, "Received"));
        assert_eq!(column(0, "Period"), column(2, "Missing"));
        assert_eq!(column(2, "Received"), column(3, "1000"));
        assert_eq!(column(2, "Late"), column(3, "1 "));
        assert_eq!(column(2, "Missing"), column(3, "2 "));
        assert_eq!(histogram_bars(&[99999, 1], 100000, (0, 2), 2), "█▁");
    }
}
