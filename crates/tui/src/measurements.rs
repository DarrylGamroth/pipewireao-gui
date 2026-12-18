use crossterm::event::KeyCode;
use pipewireao_gui::{
    client::{ClientIntent, ClientSnapshot},
    operator_view::{OperatorViewDocument, OperatorViewSpec},
    view_panel::{
        ChartKind, ChartSource, MeasurementAxes, MeasurementPlot, ViewPanel, channel_color,
        measurement_grid, measurement_tick_label, series_color,
    },
    workspace::{
        PanelTab,
        panel_routing::{PanelRoute, ViewRole},
    },
};
use ratatui::{
    Frame,
    layout::{Alignment, Constraint, Layout, Rect},
    style::{Color, Style},
    symbols::Marker,
    text::{Line, Span},
    widgets::{Axis, Block, Borders, Chart, Dataset, GraphType, Paragraph},
};

use crate::view::pad_sign;

mod settings;

use crate::settings::Picker;
use pipewireao_gui::workspace_navigation::{AddChoice, AddEntry, chart_sources};

pub struct AddPicker {
    pub list: Picker<AddEntry>,
    pub parent: Option<Picker<AddEntry>>,
}

impl AddPicker {
    pub fn sources(kind: ChartKind, snapshot: &ClientSnapshot, parent: Picker<AddEntry>) -> Self {
        let rows = chart_sources(snapshot);
        let list = Picker::with_details(
            format!("{} · Choose source", kind.label()),
            rows.into_iter().map(|row| {
                (
                    AddEntry::Direct(AddChoice::Chart(kind, Box::new(row.source))),
                    row.label,
                    false,
                    Some(row.binding),
                )
            }),
        );
        Self {
            list,
            parent: Some(parent),
        }
    }
}

#[derive(Default)]
pub struct Measurements {
    // The TUI splits configured views across panel types, but saved layouts
    // and linked display settings use one ID namespace.
    configured_ids: std::collections::HashSet<String>,
    views: Vec<ViewPanel>,
    panels: Vec<(usize, u16)>,
    open: Vec<bool>,
    observing: Vec<usize>,
    retired: Vec<ClientIntent>,
    pub picker: Option<AddPicker>,
    pub settings: Option<settings::Settings>,
    pub selected: usize,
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
            configured_ids: document
                .into_iter()
                .flat_map(OperatorViewDocument::views)
                .map(|spec| spec.id().to_owned())
                .collect(),
            panels: (0..views.len()).map(|i| (i, 0)).collect(),
            views,
            open,
            selected,
            ..Self::default()
        }
    }

    pub fn has_plots(&self) -> bool {
        !self.views.is_empty()
    }

    pub fn views(&self) -> &[ViewPanel] {
        &self.views
    }

    pub fn panel_count(&self) -> usize {
        self.panels.len()
    }

    pub(crate) fn chart(&self, index: usize) -> &ViewPanel {
        let (view, copy) = self.panels[index];
        self.views[view].chart(copy).expect("registered chart")
    }

    fn chart_mut(&mut self, index: usize) -> &mut ViewPanel {
        let (view, copy) = self.panels[index];
        self.views[view].chart_mut(copy).expect("registered chart")
    }

    pub fn panel_index(&self, tab: &PanelTab) -> Option<usize> {
        let PanelRoute::View(id, role @ (ViewRole::Primary | ViewRole::Instance(_))) = tab.route()
        else {
            return None;
        };
        self.panels
            .iter()
            .position(|&(view, copy)| self.views[view].id() == id && role.instance() == copy)
    }

    fn role(&self, index: usize) -> ViewRole {
        match self.panels[index].1 {
            0 => ViewRole::Primary,
            i => ViewRole::Instance(i),
        }
    }
    pub fn can_add_view(&self, index: usize) -> bool {
        self.panels
            .get(index)
            .is_some_and(|&(v, _)| self.views[v].can_add_view(self.role(index)))
    }

    pub fn add_view(&mut self, index: usize) -> Option<usize> {
        let (v, _) = *self.panels.get(index)?;
        let role = self.role(index);
        self.views[v].add_view(role)?;
        self.panels.push((v, self.views[v].copy_count()));
        self.open.push(true);
        Some(self.panels.len() - 1)
    }

    fn id_in_use(&self, id: &str) -> bool {
        self.configured_ids.contains(id) || self.views.iter().any(|view| view.id() == id)
    }

    pub fn create_chart(
        &mut self,
        kind: ChartKind,
        source: ChartSource,
        snapshot: &ClientSnapshot,
    ) -> Result<usize, &'static str> {
        let views = source.create_group(kind, snapshot, |id| self.id_in_use(id))?;
        let index = self.panels.len();
        for view in views {
            self.insert_chart(view, true);
        }
        Ok(index)
    }

    fn insert_chart(&mut self, view: ViewPanel, open: bool) -> usize {
        self.panels.push((self.views.len(), 0));
        self.views.push(view);
        self.open.push(open);
        self.panels.len() - 1
    }

    pub fn removable(&self, index: usize) -> bool {
        self.panels
            .get(index)
            .is_some_and(|&(v, i)| i != 0 || self.views[v].is_runtime_chart())
    }

    pub fn remove_view(
        &mut self,
        index: usize,
    ) -> Option<pipewireao_gui::workspace::arrange::RemovedView> {
        let &(v, instance) = self.panels.get(index)?;
        if instance == 0 && self.views[v].is_runtime_chart() {
            let mut view = self.views.remove(v);
            view.hide(&mut self.retired);
            self.panels.remove(index);
            self.open.remove(index);
            for (source, _) in &mut self.panels {
                if *source > v {
                    *source -= 1;
                }
            }
            crate::workspace::remove_index(&mut self.observing, index);
            if self.selected == index {
                self.settings = None;
                self.selected = index.min(self.panels.len().saturating_sub(1));
            } else if self.selected > index {
                self.selected -= 1;
            }
            return Some(pipewireao_gui::workspace::arrange::RemovedView {
                id: view.id().into(),
                instance: 0,
            });
        }
        let removed = self.views[v].remove_view(instance)?;
        self.panels.remove(index);
        self.open.remove(index);
        for (source, i) in &mut self.panels {
            if *source == v && *i > instance {
                *i -= 1;
            }
        }
        // Let the next observation pass release the source if this was its
        // last visible chart. Original charts occupy the first slots.
        let observed = self.observing.contains(&index);
        crate::workspace::remove_index(&mut self.observing, index);
        if observed && !self.observing.iter().any(|&i| self.panels[i].0 == v) {
            self.observing.push(v);
        }
        if self.selected == index {
            self.settings = None;
            self.selected = v;
        } else if self.selected > index {
            self.selected -= 1;
        }
        Some(removed)
    }

    pub fn restore_views(&mut self, saved: &pipewireao_gui::workspace::arrange::LinkedViews) {
        for (index, view) in self.views.iter_mut().enumerate() {
            if let Some(displays) = saved.get(view.id()) {
                view.restore_charts(displays);
                for i in 1..=view.copy_count() {
                    self.panels.push((index, i));
                    self.open.push(false);
                }
            }
        }
        for (id, displays) in saved {
            if let [pipewireao_gui::view_panel::SavedDisplay::Chart(display)] = displays.as_slice()
                && !self.id_in_use(id)
                && let Some(view) = ViewPanel::restore_runtime_chart(id, display)
            {
                self.insert_chart(view, false);
            }
        }
    }

    pub fn panel_open(&self, index: usize) -> bool {
        self.open.get(index).copied().unwrap_or_default()
    }

    pub fn selected_is_open(&self) -> bool {
        self.panel_open(self.selected)
    }

    pub fn set_open(&mut self, index: usize, visible: bool) {
        if let Some(open) = self.open.get_mut(index) {
            *open = visible;
            if !visible && !self.observing.contains(&index) && !self.chart(index).record_hidden() {
                self.chart_mut(index).hide(&mut Vec::new());
            }
        }
    }

    pub fn toggle_selected(&mut self) {
        self.set_open(self.selected, !self.selected_is_open());
    }

    pub fn select(&mut self, index: usize) {
        if index < self.panels.len() && index != self.selected {
            self.selected = index;
            if self.settings.is_some() {
                self.settings = Some(settings::Settings::default());
            }
        }
    }

    pub fn move_selection(&mut self, forward: bool) {
        self.select(if forward {
            (self.selected + 1).min(self.panels.len().saturating_sub(1))
        } else {
            self.selected.saturating_sub(1)
        });
    }

    pub fn rename(&mut self, index: usize) {
        self.select(index);
        let name = self.chart(index).title().to_owned();
        self.settings = Some(settings::Settings::rename(name));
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
        if !settings.entering_text() && matches!(key, KeyCode::Esc | KeyCode::Char('s')) {
            self.settings = None;
            return true;
        }
        if !settings.handles(key) {
            return false;
        }
        let (v, copy) = self.panels[self.selected];
        let view = self.views[v].chart_mut(copy).unwrap();
        let id = view.id().to_owned();
        if let Some(mut chart) = view.chart_settings() {
            settings.key(key, &mut chart, snapshot, &id);
            let link = chart.presentation().link_cursor;
            let timestamp = chart.cursor_timestamp();
            self.views[v].sync_chart_source(copy, snapshot);
            if link {
                for i in 0..self.panels.len() {
                    if let Some(mut c) = self.chart_mut(i).chart_settings() {
                        c.follow_cursor(timestamp);
                    }
                }
            }
        }
        true
    }

    pub fn ingest(&mut self, snapshot: &ClientSnapshot, visible: &[usize]) {
        for &index in visible {
            self.chart_mut(index).update_time_series(snapshot);
        }
    }

    pub fn observed_plots(&self, mut active: Vec<usize>) -> Vec<usize> {
        for (index, &open) in self.open.iter().enumerate() {
            if (self.chart(index).record_hidden()
                || (open && self.chart(index).background_history_enabled()))
                && !active.contains(&index)
            {
                active.push(index);
            }
        }
        active
    }

    pub fn observe(&mut self, snapshot: &ClientSnapshot, visible: Vec<usize>) -> Vec<ClientIntent> {
        let mut intents = std::mem::take(&mut self.retired);
        let previous = std::mem::take(&mut self.observing);
        let mut requested = std::collections::HashSet::new();
        self.ingest(snapshot, &visible);
        for &index in &visible {
            if requested.insert(self.panels[index].0) {
                self.chart(index).request_primary_observations(&mut intents);
            }
        }
        for index in previous {
            if !visible.contains(&index) {
                let mut local = Vec::new();
                let out = if requested.insert(self.panels[index].0) {
                    &mut intents
                } else {
                    &mut local
                };
                if self.open[index] {
                    self.chart_mut(index).pause_observations(out);
                } else {
                    self.chart_mut(index).hide(out);
                }
            }
        }
        self.observing = visible;
        intents
    }

    pub fn disconnect(&mut self) {
        let mut intents = Vec::new();
        for i in 0..self.panels.len() {
            self.chart_mut(i).hide(&mut intents);
        }
        self.observing.clear();
    }

    pub fn expire_spectra(&mut self, now: std::time::Instant) -> bool {
        let mut changed = false;
        for &index in &self.observing {
            let (v, i) = self.panels[index];
            changed |= self.views[v].chart_mut(i).unwrap().expire_spectrum(now);
        }
        changed
    }

    pub fn is_streaming(&self) -> bool {
        !self.observing.is_empty()
    }
}

impl Measurements {
    pub fn draw_settings(&mut self, frame: &mut Frame<'_>, area: Rect) -> Rect {
        if let Some(settings) = self.settings.as_mut() {
            let (v, copy) = self.panels[self.selected];
            let view = self.views[v].chart_mut(copy).unwrap();
            let (title, id) = (view.title().to_owned(), view.id().to_owned());
            if let Some(chart) = view.chart_settings() {
                return settings.draw(frame, area, &title, &id, &chart);
            }
        }
        Rect::default()
    }

    pub fn draw_panel(
        &self,
        frame: &mut Frame<'_>,
        area: Rect,
        index: usize,
        style: crate::view::PanelStyle,
    ) {
        let view = self.chart(index);
        let title = self.role(index).title(&self.views[self.panels[index].0]);
        let block = style.block(&title);
        let inner = block.inner(area);
        frame.render_widget(block, area);
        if let Some(rows) = view.analysis_rows() {
            use pipewireao_gui::view_panel::Statistics;
            use ratatui::widgets::{Row, Table};
            let [summary, body] =
                Layout::vertical([Constraint::Length(1), Constraint::Fill(1)]).areas(inner);
            let status = view.measurement_status();
            frame.render_widget(
                status_line(
                    status,
                    format!("{status} · {}", view.history_coverage().unwrap_or_default()),
                ),
                summary,
            );
            if inner.width < 100 {
                let lines = rows.iter().flat_map(|r| {
                    std::iter::once(Row::new([r.channel.clone(), String::new()])).chain(
                        (1..8)
                            .map(move |i| Row::new([Statistics::HEADERS[i].to_owned(), r.cell(i)])),
                    )
                });
                frame.render_widget(
                    Table::new(lines, [Constraint::Fill(1), Constraint::Length(14)]),
                    body,
                );
            } else {
                let lines = rows.iter().map(|r| Row::new((0..8).map(|i| r.cell(i))));
                let mut widths = [Constraint::Length(12); 8];
                widths[0] = Constraint::Fill(1);
                widths[1] = Constraint::Length(6);
                frame.render_widget(
                    Table::new(lines, widths).header(Row::new(Statistics::HEADERS)),
                    body,
                );
            }
        } else if let Some(spectrum) = view.spectrum_plot() {
            draw_spectrum(frame, inner, spectrum, view.measurement_status());
        } else if let Some(plot) = view.measurement_plot() {
            draw_plot(frame, inner, &plot);
        } else {
            let status = view.measurement_status();
            frame.render_widget(status_line(status, status.to_owned()), inner);
        }
    }
}

fn status_line(status: &str, text: String) -> Line<'static> {
    let line = Line::raw(text);
    if status == pipewireao_gui::view_panel::DATA_STALE {
        line.style(Style::default().fg(Color::Yellow))
    } else {
        line
    }
}

fn rgb([r, g, b, _]: [u8; 4]) -> Color {
    Color::Rgb(r, g, b)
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
    let gaps = plot.gaps();
    let samples = if plot.status != "Observed measurements" {
        status_line(plot.status, format!("{} · {count} samples", plot.status))
    } else if let Some((t, _)) = plot.cursor {
        Line::raw(format!("{count} samples · cursor {t:.6} s"))
    } else if !gaps.is_empty() {
        let noun = if gaps.len() == 1 { "gap" } else { "gaps" };
        Line::raw(format!("{count} samples · {} {noun}", gaps.len()))
    } else {
        samples
    };
    frame.render_widget(samples, summary);
    if content.height < 5 || content.width < 16 {
        return;
    }
    let (x_title, y_title, display_units, series, fixed, equal_axes_aspect) = match &plot.axes {
        MeasurementAxes::Time {
            x_title,
            y_title,
            x_unit,
            y_unit,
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
                        rgb(series_color(plot.schema, index, channel.index).to_array()),
                        plot.points()
                            .map(|(time, values)| (time, values[index]))
                            .collect::<Vec<_>>(),
                    )
                })
                .collect::<Vec<_>>();
            (
                x_title.to_string(),
                axis_title(y_title, y_unit.label()),
                [*x_unit, *y_unit],
                series,
                None,
                None,
            )
        }
        MeasurementAxes::Xy {
            x_title,
            y_title,
            x_unit,
            y_unit,
            indices: [x, y],
            equal_axes_aspect,
            range,
        } => {
            let points = plot
                .points()
                .map(|(_, values)| (values[*x], values[*y]))
                .collect::<Vec<_>>();
            let mut trail = plot
                .trail_bands()
                .into_iter()
                .map(|band| {
                    // Terminals have no alpha. Keep old samples dim but visible.
                    let colour = channel_color(1).gamma_multiply(band.strength);
                    (
                        "Trajectory",
                        rgb(colour.to_array()),
                        points[band.samples].to_vec(),
                    )
                })
                .collect::<Vec<_>>();
            if trail.is_empty() {
                trail.push(("Trajectory", rgb(channel_color(1).to_array()), points));
            }
            (
                axis_title(x_title, x_unit.label()),
                axis_title(y_title, y_unit.label()),
                [*x_unit, *y_unit],
                trail,
                *range,
                *equal_axes_aspect,
            )
        }
    };
    let points = || {
        series
            .iter()
            .flat_map(|(_, _, points)| points.iter().copied())
    };
    let range = fixed.unwrap_or_else(|| {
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
    let latest = matches!(plot.axes, MeasurementAxes::Xy { .. })
        .then(|| series.last()?.2.last().copied())
        .flatten();
    let mut markers: Vec<_> = latest
        .into_iter()
        .map(|p| (p, rgb(channel_color(0).to_array())))
        .collect();
    if let Some((t, v)) = plot.cursor {
        match &plot.axes {
            MeasurementAxes::Time { selected, .. } => markers.extend(
                v.iter()
                    .zip(*selected)
                    .filter(|(_, show)| **show)
                    .map(|(y, _)| ((t, *y), Color::White)),
            ),
            MeasurementAxes::Xy {
                indices: [x, y], ..
            } => markers.push(((v[*x], v[*y]), Color::White)),
        }
    }
    let series = if !gaps.is_empty() && matches!(plot.axes, MeasurementAxes::Time { .. }) {
        let mut parts = Vec::new();
        for (name, color, points) in series {
            let mut start = 0;
            for end in gaps.iter().copied().chain([points.len()]) {
                parts.push((name, color, points[start..end].to_vec()));
                start = end;
            }
        }
        parts
    } else {
        series
    };
    let factors = display_units.map(|unit| unit.factor());
    draw_chart(
        frame,
        content,
        ChartData {
            titles: [x_title, y_title],
            series,
            range,
            factors,
            equal_axes_aspect,
            legend,
            markers,
            log: [false; 2],
            scatter: false,
        },
    );
}

type Trace<'a> = (&'a str, Color, Vec<(f64, f64)>);
struct ChartData<'a> {
    titles: [String; 2],
    series: Vec<Trace<'a>>,
    range: [[f64; 2]; 2],
    factors: [f64; 2],
    equal_axes_aspect: Option<f64>,
    legend: Vec<Line<'a>>,
    markers: Vec<((f64, f64), Color)>,
    log: [bool; 2],
    scatter: bool,
}

fn draw_spectrum(
    frame: &mut Frame<'_>,
    area: Rect,
    mut data: pipewireao_gui::view_panel::SpectrumPlot,
    status: &str,
) {
    let [summary, content] =
        Layout::vertical([Constraint::Length(1), Constraint::Fill(1)]).areas(area);
    frame.render_widget(status_line(status, data.caption), summary);
    if content.height < 5 || content.width < 16 || data.traces.is_empty() {
        return;
    }
    let mut markers = Vec::new();
    let series = data
        .traces
        .iter_mut()
        .map(|trace| {
            let colour = rgb(channel_color(trace.index).to_array());
            if let Some(peak) = trace.peak {
                markers.push((peak, colour));
            }
            (&*trace.summary, colour, std::mem::take(&mut trace.points))
        })
        .collect::<Vec<_>>();
    let points = || series.iter().flat_map(|(_, _, points)| points.iter());
    let range = [
        bounds(data.frequency_bounds.into_iter()),
        bounds(points().map(|p| p.1)),
    ];
    let legend = legend_lines(
        series.iter().map(|&(name, colour, _)| (name, colour)),
        content.width,
    );
    if series.iter().all(|(_, _, points)| points.is_empty()) {
        frame.render_widget(Paragraph::new(legend), content);
        return;
    }
    draw_chart(
        frame,
        content,
        ChartData {
            titles: ["Frequency (Hz)".into(), data.y_title],
            series,
            range,
            factors: [1.; 2],
            equal_axes_aspect: None,
            legend,
            markers,
            log: data.logarithmic,
            scatter: data.scatter,
        },
    );
}

fn draw_chart(frame: &mut Frame<'_>, content: Rect, data: ChartData<'_>) {
    let ChartData {
        titles: [x_title, y_title],
        series,
        mut range,
        factors,
        equal_axes_aspect,
        legend,
        markers,
        log,
        scatter,
    } = data;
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
    if let Some(aspect) = equal_axes_aspect {
        equalize_ranges(&mut range, canvas, aspect);
    }
    let mut datasets: Vec<_> = series
        .iter()
        .map(|(_, colour, points)| {
            Dataset::default()
                .marker(Marker::Braille)
                .graph_type(if scatter || points.len() == 1 {
                    GraphType::Scatter
                } else {
                    GraphType::Line
                })
                .style(Style::new().fg(*colour))
                .data(points)
        })
        .collect();
    for (point, colour) in &markers {
        datasets.push(
            Dataset::default()
                .marker(Marker::Dot)
                .style(Style::new().fg(*colour))
                .data(std::slice::from_ref(point)),
        );
    }
    frame.render_widget(
        Chart::new(datasets)
            .legend_position(None)
            .x_axis(Axis::default().bounds(range[0]))
            .y_axis(Axis::default().bounds(range[1])),
        canvas,
    );
    draw_ticks(
        frame,
        canvas,
        y_labels,
        x_labels,
        std::array::from_fn(|axis| range[axis].map(|v| v * factors[axis])),
        log,
    );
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
    log: [bool; 2],
) {
    for tick in axis_ticks(ranges[0], canvas.width, canvas.width, true, log[0]) {
        frame.buffer_mut()[(canvas.x + tick.position, canvas.bottom())].set_symbol("┬");
        frame.render_widget(
            Line::raw(tick.label),
            Rect::new(canvas.x + tick.start, x_labels.y, tick.end - tick.start, 1),
        );
    }
    for tick in axis_ticks(ranges[1], canvas.height, y_labels.width, false, log[1]) {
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

fn axis_ticks(bounds: [f64; 2], extent: u16, width: u16, horizontal: bool, log: bool) -> Vec<Tick> {
    let mut marks = measurement_grid(bounds, extent);
    // Keep egui's major ticks first, then use the space left for minor ticks.
    marks.sort_by(|a, b| b.step_size.total_cmp(&a.step_size));
    let gap = if horizontal { 1 } else { 2 };
    let mut ticks: Vec<Tick> = Vec::new();
    let [low, high] = bounds;
    for mark in marks {
        let label = pad_sign(if log {
            pipewireao_gui::view_panel::spectrum_tick(mark.value, true)
        } else {
            measurement_tick_label(mark)
        });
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

fn equalize_ranges(range: &mut [[f64; 2]; 2], canvas: Rect, data_aspect: f64) {
    // Terminal cells are typically twice as tall as they are wide.
    let width = canvas.width.saturating_sub(1).max(1);
    let height = canvas.height.saturating_sub(1).max(1);
    let aspect = data_aspect * f64::from(width) / (2. * f64::from(height));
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
pub(crate) mod tests;
