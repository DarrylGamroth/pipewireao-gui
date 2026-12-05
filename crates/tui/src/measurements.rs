use pipewireao_gui::{
    client::{ClientIntent, ClientSnapshot},
    operator_view::{OperatorViewDocument, OperatorViewSpec},
    view_panel::{MeasurementAxes, MeasurementPlot, ViewPanel},
};
use ratatui::{
    Frame,
    layout::{Alignment, Constraint, Layout, Rect},
    style::{Color, Style},
    symbols::Marker,
    text::{Line, Span},
    widgets::{Axis, Block, Borders, Chart, Dataset, GraphType, List, ListState, Paragraph},
};

use crate::mouse::{List as MouseList, MouseTargets};

#[derive(Default)]
pub struct Measurements {
    views: Vec<ViewPanel>,
    open: Vec<bool>,
    observing: Vec<usize>,
    selector_hidden: bool,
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
        }
    }

    pub fn move_selection(&mut self, forward: bool) {
        self.selected = if forward {
            (self.selected + 1).min(self.views.len().saturating_sub(1))
        } else {
            self.selected.saturating_sub(1)
        };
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

    pub fn observe(&mut self, snapshot: &ClientSnapshot, visible: Vec<usize>) -> Vec<ClientIntent> {
        let mut intents = Vec::new();
        for &index in &self.observing {
            if !visible.contains(&index) {
                self.views[index].hide(&mut intents);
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
        self.observe(&ClientSnapshot::default(), Vec::new());
    }

    pub fn is_streaming(&self) -> bool {
        !self.observing.is_empty()
    }
}

fn regions(area: Rect, selector_visible: bool) -> [Rect; 2] {
    let width = if selector_visible {
        (area.width / 3).min(29)
    } else {
        0
    };
    Layout::horizontal([Constraint::Fill(1), Constraint::Length(width)]).areas(area)
}

pub fn slots(area: Rect, selector_visible: bool) -> usize {
    crate::mirror_view::slots(regions(area, selector_visible)[0])
}

pub fn draw(
    frame: &mut Frame<'_>,
    area: Rect,
    measurements: &Measurements,
    mouse: &mut MouseTargets,
) {
    let [plots, selector] = regions(area, measurements.selector_visible());
    if !selector.is_empty() {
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
        let message = match (measurements.has_plots(), measurements.selector_visible()) {
            (true, true) => "Select a measurement and press Enter to show it.",
            (true, false) => "Press s to show the measurement selector.",
            (false, _) => "No measurement plots configured.",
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
            let view = &measurements.views[index];
            let block = Block::bordered().title(view.title());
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
    let x_count = if canvas.width >= 2 * TICK_LABEL_WIDTH + 1 {
        (1 + (canvas.width - 1) / (3 * TICK_LABEL_WIDTH / 2 + 1)).clamp(2, 6)
    } else {
        1
    };
    for (offset, value) in ticks(ranges[0], canvas.width, x_count) {
        let label = format!("{value:.2e}");
        let width = (label.len() as u16).min(canvas.width);
        let x = offset.saturating_sub(width / 2).min(canvas.width - width);
        frame.buffer_mut()[(canvas.x + offset, canvas.bottom())].set_symbol("┬");
        frame.render_widget(
            Line::raw(label),
            Rect::new(canvas.x + x, x_labels.y, width, 1),
        );
    }
    let y_count = (1 + canvas.height / 4).clamp(2, 7).min(canvas.height);
    for (offset, value) in ticks(ranges[1], canvas.height, y_count) {
        let y = canvas.bottom() - 1 - offset;
        frame.buffer_mut()[(canvas.x - 1, y)].set_symbol("├");
        frame.render_widget(
            Line::raw(format!("{value:.2e}")).alignment(Alignment::Right),
            Rect::new(y_labels.x, y, y_labels.width, 1),
        );
    }
}

fn ticks([low, high]: [f64; 2], extent: u16, count: u16) -> impl Iterator<Item = (u16, f64)> {
    (0..count).map(move |index| {
        let fraction = if count == 1 {
            0.5
        } else {
            f64::from(index) / f64::from(count - 1)
        };
        let offset = (fraction * f64::from(extent - 1)).round() as u16;
        (offset, (1.0 - fraction) * low + fraction * high)
    })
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
