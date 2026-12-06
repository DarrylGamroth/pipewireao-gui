use crossterm::event::KeyCode;
use pipewireao_gui::{
    client::{ClientIntent, ClientSnapshot},
    operator_view::{OperatorViewDocument, OperatorViewSpec},
    view_panel::{
        MeasurementAxes, MeasurementPlot, ViewPanel, measurement_grid, measurement_tick_label,
    },
};
use ratatui::{
    Frame,
    layout::{Alignment, Constraint, Layout, Rect},
    style::{Color, Style, Stylize},
    symbols::Marker,
    text::{Line, Span},
    widgets::{Axis, Block, Borders, Chart, Dataset, GraphType, List, ListState, Paragraph},
};

use crate::mouse::{List as MouseList, MouseTargets};
mod settings;

#[derive(Default)]
pub struct Measurements {
    views: Vec<ViewPanel>,
    open: Vec<bool>,
    observing: Vec<usize>,
    selector_hidden: bool,
    pub settings: Option<settings::Settings>,
    pub selected: usize,
    pub slots: usize,
}

impl Measurements {
    pub fn new(document: Option<&OperatorViewDocument>) -> Self {
        let views: Vec<_> = document
            .into_iter()
            .flat_map(OperatorViewDocument::views)
            .filter(|view| {
                matches!(view, OperatorViewSpec::TimeSeries(spec)
                if spec.egui.as_ref().is_none_or(|presentation| presentation.indicator.is_none()))
            })
            .cloned()
            .map(ViewPanel::new)
            .collect();
        let open: Vec<_> = views.iter().map(ViewPanel::open_on_start).collect();
        let selected = open.iter().position(|&open| open).unwrap_or(0);
        Self {
            views,
            open,
            selected,
            ..Self::default()
        }
    }

    pub fn has_plots(&self) -> bool {
        !self.views.is_empty()
    }

    pub fn selector_visible(&self) -> bool {
        !self.selector_hidden
    }

    pub fn toggle_selector(&mut self) {
        self.selector_hidden = !self.selector_hidden;
    }

    pub fn selected_is_open(&self) -> bool {
        self.open.get(self.selected).copied().unwrap_or_default()
    }

    pub fn toggle_selected(&mut self) {
        if let Some(open) = self.open.get_mut(self.selected) {
            *open = !*open;
            if !*open && !self.observing.contains(&self.selected) {
                self.views[self.selected].hide(&mut Vec::new());
            }
        }
    }

    pub fn select(&mut self, index: usize) {
        if index < self.views.len() && index != self.selected {
            self.selected = index;
            if self.settings.is_some() {
                self.settings = Some(settings::Settings::default());
            }
        }
    }

    pub fn move_selection(&mut self, forward: bool) {
        self.select(if forward {
            (self.selected + 1).min(self.views.len().saturating_sub(1))
        } else {
            self.selected.saturating_sub(1)
        });
    }

    pub fn toggle_settings(&mut self) {
        self.settings = if self.settings.is_none() && self.has_plots() {
            Some(settings::Settings::default())
        } else {
            None
        };
    }

    pub fn settings_key(&mut self, key: KeyCode, snapshot: &ClientSnapshot) -> bool {
        let Some(settings) = self.settings.as_mut() else {
            return false;
        };
        if !settings.entering_text() {
            match key {
                KeyCode::Esc | KeyCode::Char('s') => {
                    self.settings = None;
                    return true;
                }
                KeyCode::Up
                | KeyCode::Down
                | KeyCode::Left
                | KeyCode::Right
                | KeyCode::Enter
                | KeyCode::Char('/') => {}
                _ => return false,
            }
        }
        let view = &mut self.views[self.selected];
        let id = view.id().to_owned();
        if let Some(mut chart) = view.chart_settings() {
            settings.key(key, &mut chart, snapshot, &id);
        }
        true
    }

    pub fn visible(&self) -> Vec<usize> {
        let selected = (self.selected_is_open() && self.slots > 0).then_some(self.selected);
        let mut visible: Vec<_> = self
            .open
            .iter()
            .enumerate()
            .filter(|&(index, open)| *open && Some(index) != selected)
            .map(|(index, _)| index)
            .take(self.slots.saturating_sub(usize::from(selected.is_some())))
            .chain(selected)
            .collect();
        visible.sort_unstable();
        visible
    }

    pub fn ingest(&mut self, snapshot: &ClientSnapshot, visible: &[usize]) {
        for &index in visible {
            self.views[index].update_time_series(snapshot);
        }
    }

    pub fn observed_plots(&self, displayed: bool) -> Vec<usize> {
        let mut active = if displayed {
            self.visible()
        } else {
            Vec::new()
        };
        for (index, (view, &open)) in self.views.iter().zip(&self.open).enumerate() {
            if open && view.background_history_enabled() && !active.contains(&index) {
                active.push(index);
            }
        }
        active
    }

    pub fn observe(&mut self, snapshot: &ClientSnapshot, visible: Vec<usize>) -> Vec<ClientIntent> {
        let mut intents = Vec::new();
        for &index in &self.observing {
            if !visible.contains(&index) {
                if self.open[index] {
                    self.views[index].pause_observations(&mut intents);
                } else {
                    self.views[index].hide(&mut intents);
                }
            }
        }
        self.ingest(snapshot, &visible);
        for &index in &visible {
            self.views[index].request_primary_observations(&mut intents);
        }
        self.observing = visible;
        intents
    }

    pub fn disconnect(&mut self) {
        let mut intents = Vec::new();
        for view in &mut self.views {
            view.hide(&mut intents);
        }
        self.observing.clear();
    }

    pub fn is_streaming(&self) -> bool {
        !self.observing.is_empty()
    }
}

fn regions(area: Rect, selector_visible: bool, settings: bool) -> [Rect; 2] {
    let width = if settings {
        (area.width / 2).min(44)
    } else if selector_visible {
        (area.width / 3).min(29)
    } else {
        0
    };
    Layout::horizontal([Constraint::Fill(1), Constraint::Length(width)]).areas(area)
}

pub fn slots(area: Rect, selector_visible: bool, settings: bool) -> usize {
    crate::mirror_view::slots(regions(area, selector_visible, settings)[0])
}

pub fn draw(
    frame: &mut Frame<'_>,
    area: Rect,
    measurements: &mut Measurements,
    mouse: &mut MouseTargets,
) {
    let [plots, selector] = regions(
        area,
        measurements.selector_visible(),
        measurements.settings.is_some(),
    );
    if let Some(settings) = measurements.settings.as_mut() {
        let view = &mut measurements.views[measurements.selected];
        let (title, id) = (view.title().to_owned(), view.id().to_owned());
        if let Some(chart) = view.chart_settings() {
            mouse.settings = settings.draw(frame, selector, &title, &id, &chart);
        }
    } else if !selector.is_empty() {
        let items = measurements
            .views
            .iter()
            .zip(&measurements.open)
            .map(|(view, open)| format!("[{}] {}", if *open { "x" } else { " " }, view.title()));
        let block = Block::bordered().title("Measurements");
        let inner = block.inner(selector);
        let mut selection = ListState::default()
            .with_selected(measurements.has_plots().then_some(measurements.selected));
        frame.render_stateful_widget(
            List::new(items)
                .block(block)
                .highlight_style(Style::new().reversed()),
            selector,
            &mut selection,
        );
        mouse.list(
            inner,
            MouseList::Measurements,
            selection.offset(),
            measurements.views.len(),
        );
    }
    let visible = measurements.visible();
    if visible.is_empty() {
        let message = match (
            measurements.has_plots(),
            measurements.selector_visible(),
            measurements.settings.is_some(),
        ) {
            (true, _, true) => "Close Settings to choose a plot.",
            (true, true, false) => "Select a measurement and press Enter to show it.",
            (true, false, false) => "Press h to show the measurement selector.",
            (false, _, _) => "No measurement plots configured.",
        };
        frame.render_widget(Paragraph::new(message), plots);
        return;
    }
    let columns = if plots.width >= 84 { 2 } else { 1 };
    let rows =
        Layout::vertical(vec![Constraint::Fill(1); visible.len().div_ceil(columns)]).split(plots);
    for (indices, row) in visible.chunks(columns).zip(rows.iter().copied()) {
        let cells = Layout::horizontal(vec![Constraint::Fill(1); indices.len()]).split(row);
        for (&index, area) in indices.iter().zip(cells.iter().copied()) {
            mouse.charts.push((index, area));
            let view = &measurements.views[index];
            let title = Span::raw(view.title());
            let title = if index == measurements.selected {
                title.reversed()
            } else {
                title
            };
            let block = Block::bordered().title(title);
            let inner = block.inner(area);
            frame.render_widget(block, area);
            if let Some(plot) = view.measurement_plot() {
                draw_plot(frame, inner, &plot);
            } else {
                frame.render_widget(Line::raw("Data unavailable"), inner);
            }
        }
    }
}

fn draw_plot(frame: &mut Frame<'_>, area: Rect, plot: &MeasurementPlot<'_>) {
    let [summary, content] =
        Layout::vertical([Constraint::Length(1), Constraint::Fill(1)]).areas(area);
    let count = plot.points().len();
    let samples = if count == 1 {
        Line::raw("1 sample")
    } else {
        Line::raw(format!("{count} samples"))
    };
    frame.render_widget(samples, summary);
    if content.height < 5 || content.width < 16 {
        return;
    }
    const COLOURS: [Color; 6] = [
        Color::Cyan,
        Color::Yellow,
        Color::Green,
        Color::Magenta,
        Color::LightBlue,
        Color::LightRed,
    ];
    let (x_title, y_title, series, fixed, equal_axes) = match &plot.axes {
        MeasurementAxes::Time {
            x_title,
            y_title,
            units,
            channels,
            selected,
        } => {
            let series = channels
                .iter()
                .zip(*selected)
                .enumerate()
                .filter(|(_, (_, visible))| **visible)
                .map(|(index, (channel, _))| {
                    (
                        &*channel.title,
                        COLOURS[index % COLOURS.len()],
                        plot.points()
                            .map(|(time, values)| (time, values[index]))
                            .collect::<Vec<_>>(),
                    )
                })
                .collect::<Vec<_>>();
            (
                x_title.to_string(),
                axis_title(y_title, units),
                series,
                None,
                false,
            )
        }
        MeasurementAxes::Xy {
            x_title,
            y_title,
            x_units,
            y_units,
            indices: [x, y],
            equal_axes,
            range,
        } => {
            let points = plot
                .points()
                .map(|(_, values)| (values[*x], values[*y]))
                .collect::<Vec<_>>();
            (
                axis_title(x_title, x_units),
                axis_title(y_title, y_units),
                vec![("Trajectory", COLOURS[0], points)],
                *range,
                *equal_axes,
            )
        }
    };
    let points = || {
        series
            .iter()
            .flat_map(|(_, _, points)| points.iter().copied())
    };
    let mut range = fixed.unwrap_or_else(|| {
        [
            if matches!(plot.axes, MeasurementAxes::Time { .. }) {
                plot.time_bounds
            } else {
                bounds(points().map(|(x, _)| x))
            },
            bounds(points().map(|(_, y)| y)),
        ]
    });
    let legend = if matches!(plot.axes, MeasurementAxes::Time { .. }) {
        legend_lines(
            series.iter().map(|&(name, colour, _)| (name, colour)),
            content.width,
        )
    } else {
        Vec::new()
    };
    let legend_height = (legend.len() as u16).min(content.height.saturating_sub(8));
    let [legend_area, y_caption, axes, x_labels, x_caption] = Layout::vertical([
        Constraint::Length(legend_height),
        Constraint::Length(1),
        Constraint::Fill(1),
        Constraint::Length(1),
        Constraint::Length(1),
    ])
    .areas(content);
    frame.render_widget(Paragraph::new(legend), legend_area);

    let [y_labels, graph] = Layout::horizontal([
        Constraint::Length(TICK_LABEL_WIDTH.min(axes.width / 3)),
        Constraint::Fill(1),
    ])
    .areas(axes);
    let border = Block::new().borders(Borders::LEFT | Borders::BOTTOM);
    let canvas = border.inner(graph);
    frame.render_widget(border, graph);
    if equal_axes {
        equalize_ranges(&mut range, canvas);
    }
    let mut datasets: Vec<_> = series
        .iter()
        .map(|(_, colour, points)| {
            Dataset::default()
                .marker(Marker::Braille)
                .graph_type(GraphType::Line)
                .style(Style::new().fg(*colour))
                .data(points)
        })
        .collect();
    let latest = if matches!(plot.axes, MeasurementAxes::Xy { .. }) {
        series[0].2.last().copied()
    } else {
        None
    };
    if let Some(latest) = &latest {
        datasets.push(
            Dataset::default()
                .marker(Marker::Dot)
                .style(Style::new().fg(Color::LightRed))
                .data(std::slice::from_ref(latest)),
        );
    }
    frame.render_widget(
        Chart::new(datasets)
            .legend_position(None)
            .x_axis(Axis::default().bounds(range[0]))
            .y_axis(Axis::default().bounds(range[1])),
        canvas,
    );
    draw_ticks(frame, canvas, y_labels, x_labels, range);
    let caption = |area: Rect| Rect::new(canvas.x, area.y, canvas.width, area.height);
    frame.render_widget(Line::raw(y_title), caption(y_caption));
    frame.render_widget(Line::raw(x_title).centered(), caption(x_caption));
}

fn legend_lines<'a>(series: impl Iterator<Item = (&'a str, Color)>, width: u16) -> Vec<Line<'a>> {
    let mut lines: Vec<Line<'_>> = Vec::new();
    for (name, colour) in series {
        let entry = Span::styled(format!("● {name}"), Style::new().fg(colour));
        match lines.last_mut() {
            Some(line) if line.width() + 2 + entry.width() <= usize::from(width) => {
                line.spans.extend([Span::raw("  "), entry]);
            }
            _ => lines.push(Line::from(entry)),
        }
    }
    lines
}

const TICK_LABEL_WIDTH: u16 = 10;

fn draw_ticks(
    frame: &mut Frame<'_>,
    canvas: Rect,
    y_labels: Rect,
    x_labels: Rect,
    ranges: [[f64; 2]; 2],
) {
    for tick in ticks(ranges[0], canvas.width, canvas.width, true) {
        frame.buffer_mut()[(canvas.x + tick.position, canvas.bottom())].set_symbol("┬");
        frame.render_widget(
            Line::raw(tick.label),
            Rect::new(canvas.x + tick.start, x_labels.y, tick.end - tick.start, 1),
        );
    }
    for tick in ticks(ranges[1], canvas.height, y_labels.width, false) {
        let y = canvas.bottom() - 1 - tick.position;
        frame.buffer_mut()[(canvas.x - 1, y)].set_symbol("├");
        frame.render_widget(
            Line::raw(tick.label).alignment(Alignment::Right),
            Rect::new(y_labels.x, y, y_labels.width, 1),
        );
    }
}

struct Tick {
    position: u16,
    start: u16,
    end: u16,
    label: String,
}

fn ticks(bounds: [f64; 2], extent: u16, width: u16, horizontal: bool) -> Vec<Tick> {
    let mut marks = measurement_grid(bounds, extent);
    // Keep egui's major ticks first, then use the space left for minor ticks.
    marks.sort_by(|a, b| b.step_size.total_cmp(&a.step_size));
    let gap = if horizontal { 1 } else { 2 };
    let mut ticks: Vec<Tick> = Vec::new();
    let [low, high] = bounds;
    for mark in marks {
        let label = measurement_tick_label(mark);
        let size = label.len() as u16;
        if size > width {
            continue;
        }
        let fraction = ((mark.value - low) / (high - low)).clamp(0.0, 1.0);
        let position = (fraction * f64::from(extent - 1)).round() as u16;
        let (start, end) = if horizontal {
            let start = position.saturating_sub(size / 2).min(extent - size);
            (start, start + size)
        } else {
            (position, position + 1)
        };
        if ticks.iter().all(|tick| {
            end.saturating_add(gap) <= tick.start || tick.end.saturating_add(gap) <= start
        }) {
            ticks.push(Tick {
                position,
                start,
                end,
                label,
            });
        }
    }
    ticks
}

fn axis_title(title: &str, units: &str) -> String {
    if units.is_empty() {
        title.to_owned()
    } else {
        format!("{title} ({units})")
    }
}

fn bounds(mut values: impl Iterator<Item = f64>) -> [f64; 2] {
    let Some(first) = values.next() else {
        return [0., 1.];
    };
    let [low, high] = values.fold([first, first], |[low, high], value| {
        [low.min(value), high.max(value)]
    });
    if low == high {
        let margin = low.abs().max(1e-9) * 0.05;
        [(low - margin).max(-f64::MAX), (high + margin).min(f64::MAX)]
    } else {
        [low, high]
    }
}

fn equalize_ranges(range: &mut [[f64; 2]; 2], canvas: Rect) {
    // Terminal cells are typically twice as tall as they are wide.
    let width = canvas.width.saturating_sub(1).max(1);
    let height = canvas.height.saturating_sub(1).max(1);
    let aspect = f64::from(width) / (2. * f64::from(height));
    let [x_span, y_span] = range.map(|[low, high]| high - low);
    let (axis, target, span) = if x_span < y_span * aspect {
        (0, y_span * aspect, x_span)
    } else {
        (1, x_span / aspect, y_span)
    };
    let margin = (target - span) / 2.;
    if margin.is_finite()
        && (range[axis][0] - margin).is_finite()
        && (range[axis][1] + margin).is_finite()
    {
        range[axis][0] -= margin;
        range[axis][1] += margin;
    }
}

#[cfg(test)]
mod tests;
