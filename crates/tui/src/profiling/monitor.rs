use super::*;
use pipewireao_gui::{
    client::ClientSnapshot,
    profiling::{CountAxis, HeatChart, HeatRange, HeatScale, Inspection, Monitor, ProfileView},
};

fn line(area: Rect, y: u16) -> Rect {
    Rect::new(area.x, area.y + y, area.width, 1)
}
impl Waterfall {
    pub fn show(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        graph: &ClientSnapshot,
        inspection: &Inspection,
        mouse: &mut MouseTargets,
    ) {
        if area.is_empty() {
            return;
        }
        let Some((profile, windows, monitor)) = inspection.data(graph) else {
            return;
        };
        let state = if inspection.paused() {
            "Frozen · F resume".yellow()
        } else {
            "Live timing".gray()
        };
        let mut status = Line::from(vec![state, "   ".into(), profile.mode.label().gray()]);
        if inspection.view == ProfileView::Overview && area.width >= 54 {
            status.push_span("   WFS to command".gray());
            if let Some(label) = inspection.capture_status(profile.mode) {
                status.push_span(format!("   {label}").gray());
            }
        }
        frame.render_widget(status, line(area, 0));
        if area.height < 2 {
            return;
        }
        let mut body = Rect::new(area.x, area.y + 1, area.width, area.height - 1);
        if !profile.notice.is_empty() {
            frame.render_widget(profile.notice.as_str(), line(body, 0));
            return;
        }
        match inspection.view {
            ProfileView::Overview => {
                let w = if windows.available() {
                    self.window
                } else {
                    Default::default()
                };
                let p = windows.select(profile, w);
                let source = inspection
                    .source
                    .min(monitor.sources.len().saturating_sub(1));
                let charts = inspection.heat_charts(monitor, profile, source);
                self.heat.resize_with(charts.len(), HeatCursor::default);
                self.heat_focus = self.heat_focus.min(charts.len().saturating_sub(1));
                if charts.is_empty() {
                    if inspection.heat.trace_count() == 0 {
                        frame.render_widget(
                            "Add a trace in Settings → Heatmap traces.",
                            line(body, 0),
                        );
                    } else {
                        frame.render_widget(p.summary(), line(body, 0));
                    }
                    return;
                }
                if inspection.heat_range.is_none() {
                    self.heat_anchor = None;
                }
                let mut lower = body;
                if inspection.selection.is_some() {
                    let height = body.height;
                    let desired = (charts.len().min(4) as u16 * 7).max(height / 2);
                    body.height = desired
                        .min(height.saturating_sub(14).max(7))
                        .min(height.saturating_sub(2));
                    lower.y += body.height;
                    lower.height -= body.height;
                }
                // Keep the focused trace on screen even in a short terminal.
                let minimum = if inspection.selection.is_some() {
                    7
                } else {
                    10
                };
                let capacity = usize::from((body.height / minimum).max(1));
                let first = self.heat_focus / capacity * capacity;
                let visible = (charts.len() - first).min(capacity);
                let edge = |row| (row * usize::from(body.height) / visible) as u16;
                let plots = mouse.heat_plots.len();
                for (row, chart) in charts[first..first + visible].iter().enumerate() {
                    let i = first + row;
                    let area = Rect::new(
                        body.x,
                        body.y + edge(row),
                        body.width,
                        edge(row + 1) - edge(row),
                    );
                    overview(
                        frame,
                        area,
                        p,
                        chart,
                        i,
                        inspection,
                        w.label(),
                        &mut self.heat[i],
                        mouse,
                        i == self.heat_focus,
                        chart.frame_marker(monitor, profile, inspection, inspection.heat_bin(i)),
                    );
                }
                if inspection.selection.is_some() {
                    if !lower.is_empty() {
                        self.draw_trace(frame, lower, monitor, windows, inspection, mouse);
                    }
                    return;
                }
                let plots = &mouse.heat_plots[plots..];
                if let Some(&(area, _)) = plots.iter().find(|(_, i)| *i == self.heat_focus)
                    && let Some((j, _)) = self.heat[self.heat_focus].current()
                    && j < usize::from(area.width)
                    && let Some(range) = column_range(
                        &charts[self.heat_focus],
                        inspection.heat.seconds(),
                        area.width,
                        j,
                    )
                {
                    for &(area, i) in plots {
                        for y in area.y..area.bottom() {
                            let cell = &mut frame.buffer_mut()[(area.x + j as u16, y)];
                            if cell.symbol() != "◆" {
                                cell.set_symbol("┊").set_fg(Color::White);
                            }
                        }
                        if inspection.heat_range.is_none() {
                            let active = i == self.heat_focus && self.heat[i].selected().is_some();
                            if !active || split_readout(body.width, inspection) {
                                let offset = if active { CELL_DETAIL_WIDTH } else { 0 };
                                frame.render_widget(
                                    charts[i].cursor_summary(range).gray(),
                                    Rect::new(body.x + offset, area.y - 2, body.width - offset, 1),
                                );
                            }
                        }
                    }
                }
            }
            ProfileView::Scheduling => schedule(frame, body, monitor, inspection),
            ProfileView::Histogram => {
                self.hide_async = !inspection.show_async;
                self.draw(frame, body, profile, true, windows, mouse);
            }
            ProfileView::Percentiles => percentiles(frame, body, monitor, profile, inspection),
            ProfileView::Trace | ProfileView::Controller => {
                self.draw_trace(frame, body, monitor, windows, inspection, mouse);
            }
        }
    }

    fn draw_trace(
        &mut self,
        frame: &mut Frame<'_>,
        mut body: Rect,
        monitor: &Monitor,
        windows: &pipewireao_gui::profiling::LatencyWindows,
        inspection: &Inspection,
        mouse: &mut MouseTargets,
    ) {
        self.comparison = inspection
            .selection
            .as_ref()
            .filter(|_| inspection.compare)
            .and_then(|pick| pick.comparison());
        let kind = inspection.trace;
        let capture = inspection.trace_profile(monitor);
        let Some(capture) = capture else {
            frame.render_widget(kind.waiting(), line(body, 0));
            return;
        };
        self.replays_only = inspection.view == ProfileView::Controller;
        if self.replays_only && capture.replays().next().is_none() {
            frame.render_widget(
                "No CUDA events for this call · See Waterfall for host stages",
                line(body, 0),
            );
            return;
        }
        if !body.is_empty() {
            frame.render_widget(
                if let Some(selection) = &inspection.selection {
                    let status = selection.status();
                    let text = if status.chars().count() + 6 > body.width as usize {
                        selection.position()
                    } else {
                        status
                    };
                    Line::from(vec![
                        if inspection.compare {
                            self.comparison
                                .as_ref()
                                .map_or_else(
                                    || "No reference   ".into(),
                                    |c| format!("Δ vs median frame #{}   ", c.frame),
                                )
                                .gray()
                        } else {
                            "Waterfall   [ ] browse   Esc clear   ".gray()
                        },
                        text.bold(),
                    ])
                } else {
                    Line::raw(if self.replays_only {
                        "Host time from dispatch · CUDA time from each replay start"
                    } else {
                        kind.label()
                    })
                    .bold()
                },
                line(body, 0),
            );
            body.height -= 1;
            body.y += 1;
            if !capture.parents.is_empty() && body.width >= 48 {
                let fields = capture.correlated_fields();
                let cols = if body.width >= 136 { 8 } else { 4 };
                for row in fields.chunks(cols) {
                    if body.height < 6 || (inspection.selection.is_some() && body.height < 12) {
                        break;
                    }
                    draw_fields(frame, body, row);
                    body.height -= 2;
                    body.y += 2;
                }
            }
            if inspection.show_breakdown && !self.measuring() && self.timeline.range().is_some() {
                self.breakdown_top.get_or_insert(0);
            } else {
                self.breakdown_top = None;
            }
            self.draw(frame, body, capture, false, windows, mouse);
        }
    }
}

fn percentiles(
    frame: &mut Frame<'_>,
    area: Rect,
    monitor: &Monitor,
    profile: &Profile,
    inspection: &Inspection,
) {
    use ratatui::{
        symbols::Marker,
        widgets::{Axis, Chart, Dataset, GraphType},
    };
    let h = monitor
        .sources
        .get(inspection.source)
        .or_else(|| monitor.sources.first());
    let lines = monitor.percentile_lines(profile, h, inspection);
    if lines.is_empty() {
        frame.render_widget("Add a trace or enable a window in Settings", area);
        return;
    }
    let wfs = lines.iter().all(|l| l.name == "WFS to command");
    if wfs && lines.iter().all(|l| l.curve.is_none()) {
        frame.render_widget(
            if h.is_some() {
                "HDR intervals required from WFS producer"
            } else {
                "Waiting for WFS latency intervals"
            },
            area,
        );
        return;
    }
    let rgb = |l: &pipewireao_gui::profiling::PercentileLine<'_>| {
        let [r, g, b, _] = l.color.to_array();
        Color::Rgb(r, g, b)
    };
    let cell = if wfs { 23 } else { 52 };
    let columns = (area.width as usize / cell).clamp(1, lines.len());
    let rows = lines.len().div_ceil(columns);
    let legend_height = rows.min(area.height.saturating_sub(6).max(1) as usize) as u16;
    let width = area.width / columns as u16;
    let capacity = columns * legend_height as usize;
    for (i, l) in lines.iter().take(capacity).enumerate() {
        let at = Rect::new(
            area.x + (i % columns) as u16 * width,
            area.y + (i / columns) as u16,
            width,
            1,
        );
        let label = l
            .curve
            .map_or_else(|| "Waiting for trace".to_string(), |c| c.label());
        if i + 1 == capacity && lines.len() > capacity {
            frame.render_widget(format!("+{} more in Settings", lines.len() - i).gray(), at);
        } else if wfs {
            frame.render_widget(label.fg(rgb(l)), at);
        } else {
            frame.render_widget(format!("{label:<20} {}", l.name).fg(rgb(l)), at);
        }
    }
    if wfs
        && let Some(h) = h
        && width >= 42
    {
        let mut at = line(area, 0);
        at.x += area.width - width + 23;
        at.width = width - 23;
        frame.render_widget(Line::raw(h.current.source_name()).right_aligned(), at);
    }
    let samples = lines
        .iter()
        .filter_map(|l| l.curve)
        .map(|c| c.samples)
        .max()
        .unwrap_or_default();
    if area.height < 6 + legend_height || area.width < 36 {
        return;
    }
    if samples < 2 {
        frame.render_widget(
            if wfs {
                "Waiting for timed frames"
            } else {
                "Waiting for samples · enable detailed tracing"
            },
            line(area, legend_height),
        );
        return;
    }
    let period = h.map_or(0., |h| h.current.period as f64 / 1000.);
    let show_period = !inspection.hide_period && period > 0.;
    let max_x = (samples as f64).log10().ceil().clamp(2., 4.) as usize;
    let max_y = lines
        .iter()
        .filter_map(|l| l.curve)
        .flat_map(|c| &c.points)
        .fold(if show_period { period } else { 1.0 }, |max, p| {
            max.max(p.1)
        })
        * 1.05;
    let limit = [(0., period), (max_x as f64, period)];
    let series = |data, color, marker| {
        Dataset::default()
            .marker(marker)
            .graph_type(GraphType::Line)
            .style(Style::new().fg(color))
            .data(data)
    };
    let mut datasets = vec![series(
        if show_period { &limit } else { &[] },
        Color::LightRed,
        Marker::Braille,
    )];
    for l in lines.iter().rev() {
        if let Some(curve) = l.curve {
            let marker = if l.width < 2. {
                Marker::Braille
            } else if l.width < 3. {
                Marker::Dot
            } else {
                Marker::Block
            };
            datasets.push(series(&curve.points, rgb(l), marker));
        }
    }
    let chart = Chart::new(datasets)
        .legend_position(None)
        .x_axis(
            Axis::default()
                .bounds([0., max_x as f64])
                .labels(["p0", "p90", "p99", "p99.9", "p99.99"][..=max_x].to_vec()),
        )
        .y_axis(Axis::default().title("µs").bounds([0., max_y]).labels([
            "       0".to_owned(),
            format!("{:>8.0}", max_y / 2.),
            format!("{max_y:>8.0}"),
        ]));
    frame.render_widget(
        chart,
        Rect::new(
            area.x,
            area.y + legend_height,
            area.width,
            area.height - legend_height,
        ),
    );
}

fn schedule(frame: &mut Frame<'_>, a: Rect, m: &Monitor, view: &Inspection) {
    let rows: Vec<_> = m
        .schedule
        .iter()
        .filter(|s| view.show_async || s.role != Role::Async)
        .collect();
    let hidden = m.schedule.len() - rows.len();
    let hint = if view.show_async {
        "A hide previous async activations".into()
    } else {
        format!("A show {hidden:>3} async nodes")
    };
    frame.render_widget(
        Line::raw(format!(
            "{hint}   ·   ░ Signal to start   █ Processing   ·   Driver = cycle"
        ))
        .gray(),
        line(a, 0),
    );
    if a.height < 2 {
        return;
    }
    if rows.is_empty() {
        frame.render_widget("Waiting for PipeWire cycles", line(a, 1));
        return;
    }
    let width = a.width as usize;
    let name = if width < 86 { 18 } else { 28 };
    let plot = width.saturating_sub(name + 73);
    frame.render_widget(
        Line::raw(format!(
            "{:<name$}{:>9}{:>9}{:>10}{:>10}{:>6}  {:<plot$} {}",
            "Node · µs",
            "Wait",
            "Work",
            "Wait p99",
            "Work p99",
            "Xrun",
            if plot >= 7 { "Period" } else { "" },
            "State"
        ))
        .gray(),
        line(a, 1),
    );
    let limit = (a.height - 2) as usize;
    let start = view.offset.min(rows.len().saturating_sub(limit));
    for (i, row) in rows.into_iter().skip(start).take(limit).enumerate() {
        let driver = row.role == Role::Driver;
        let label = if driver {
            row.name.clone()
        } else {
            format!("  {}", row.name)
        };
        let style = if driver {
            Color::LightBlue
        } else if row.role == Role::Async {
            Color::Cyan
        } else {
            Color::White
        };
        let fmt = |value: Option<u64>| {
            value
                .map(|ns| format!("{:.2}", ns as f64 / 1000.))
                .unwrap_or_else(|| "—".into())
        };
        let valid = row.status.is_empty();
        let mut parts = vec![
            format!("{label:<name$.name$}").fg(style),
            format!(
                "{:>9}{:>9}",
                fmt(row.last.filter(|_| !driver).map(|v| v.1)),
                fmt(row.last.map(|v| v.2))
            )
            .fg(if valid { Color::White } else { Color::DarkGray }),
            format!(
                "{:>10}{:>10}{:>6}  ",
                fmt(row.wait_p99),
                fmt(row.elapsed_p99),
                row.xruns
            )
            .into(),
        ];
        let length =
            |n: u64| ((n as f64 / row.period.max(1) as f64).min(1.) * plot as f64).round() as usize;
        let (wait, end) = row
            .last
            .filter(|_| valid)
            .map(|(_, w, d)| (length(w), length(w.saturating_add(d))))
            .unwrap_or_default();
        parts.push("░".repeat(wait).gray());
        parts.push("█".repeat(end - wait).light_blue());
        parts.push("·".repeat(plot - end).dark_gray());
        let state = if driver && valid {
            format!(" #{} · {} µs", row.cycle, row.period / 1000)
        } else {
            format!(" {}", row.status_text())
        };
        parts.push(state.fg(if valid { Color::Gray } else { Color::Yellow }));
        frame.render_widget(Line::from(parts), line(a, i as u16 + 2));
    }
}

fn rgb([r, g, b]: [u8; 3]) -> Color {
    Color::Rgb(r, g, b)
}

const CELL_DETAIL_WIDTH: u16 = 60;
fn split_readout(width: u16, inspection: &Inspection) -> bool {
    width >= 122 && inspection.heat.trace_count() > 1
}

// One terminal column may contain several complete receipt intervals.
// Use the same rounding for inspecting them as for painting their counts.
fn column_range(chart: &HeatChart, seconds: usize, width: u16, j: usize) -> Option<HeatRange> {
    let mut intervals =
        chart.map.columns.iter().filter(|c| {
            time_columns(chart, seconds, usize::from(width), c.start, c.end).contains(&j)
        });
    let first = intervals.next()?;
    Some(HeatRange {
        start: first.start,
        end: intervals.next_back().unwrap_or(first).end,
    })
}

fn time_columns(
    chart: &HeatChart,
    seconds: usize,
    width: usize,
    start: u64,
    end: u64,
) -> std::ops::Range<usize> {
    let x = |t| {
        ((1. - chart.map.seconds_ago(t) / seconds as f64).clamp(0., 1.) * width as f64).round()
            as usize
    };
    let left = x(start).min(width - 1);
    left..x(end).max(left + 1)
}

#[allow(clippy::too_many_arguments)]
fn overview(
    frame: &mut Frame<'_>,
    a: Rect,
    p: &Profile,
    chart: &HeatChart,
    chart_index: usize,
    inspection: &Inspection,
    window: &str,
    cursor: &mut HeatCursor,
    mouse: &mut MouseTargets,
    active: bool,
    pin: Option<pipewireao_gui::profiling::FrameMarker>,
) {
    cursor.cells.clear();
    let h = &chart.map;
    let bin = inspection.heat_bin(chart_index);
    let opts = &inspection.heat;
    let seconds = opts.seconds();
    let Some(r) = p
        .rows
        .iter()
        .find(|r| r.group == h.current.group && r.node_id == h.current.node_id)
    else {
        return;
    };
    let f = r.frame.as_ref().unwrap();
    let bins = if h.has_intervals() {
        format!("{} µs bins", bin.micros())
    } else {
        "Legacy log bins".into()
    };
    let columns = if a.width >= 96 {
        8
    } else if a.width >= 48 {
        4
    } else {
        2
    };
    let mut header_rows = 0;
    let fields = r.heatmap_fields(window);
    let stats = r.frame_fields(f);
    let reserve = 8;
    for row in fields
        .chunks(if a.width >= 76 { 6 } else { columns.min(3) })
        .chain(stats.chunks(columns))
    {
        if pin.is_some() || chart_index > 0 || header_rows + 2 + reserve > a.height {
            break;
        }
        draw_fields(frame, line(a, header_rows), row);
        header_rows += 2;
    }
    if header_rows >= a.height {
        return;
    }
    let mut legend = Line::default();
    if opts.trace_count() > 1 {
        legend.push_span(if active { "> ".white() } else { "  ".into() });
    }
    let title = if a.width < 120 {
        chart.name.split(" · ").next().unwrap_or(&chart.name)
    } else {
        &chart.name
    };
    legend.push_span(title.to_owned().bold());
    legend.push_span(format!("  {seconds} s  {bins}").gray());
    for l in &chart.lines {
        let [r, g, b, _] = l.color.to_array();
        legend.push_span(format!("  {}", l.name).fg(Color::Rgb(r, g, b)));
    }
    if opts.trace_count() > 1 {
        legend.push_span(format!("  V switch {}/{}", chart_index + 1, opts.trace_count()).gray());
    }
    if opts.events && a.width >= 90 {
        legend.push_span("   ! late/lost  ? gap".light_red());
    }
    frame.render_widget(legend, line(a, header_rows));
    header_rows += 2;
    if a.height < header_rows + 4 || a.width < 32 {
        return;
    }
    if chart.traced && !h.columns.iter().any(|c| c.timed() > 0) {
        frame.render_widget(
            "No matched calls · use Detailed tracing",
            line(a, header_rows),
        );
        return;
    }
    if h.columns.is_empty() {
        frame.render_widget("Waiting for next interval", line(a, header_rows + 1));
        return;
    }
    let axis = chart.axis(bin, opts, inspection.hide_period);
    let side = if opts.side && a.width >= 96 {
        (a.width as usize / 6).clamp(19, 32)
    } else {
        0
    };
    let bar = if a.width >= 46 { 9 } else { 0 };
    let width = a.width as usize - 10 - side - bar;
    let rate = opts.rate && a.height >= header_rows + 6;
    let height = (a.height - header_rows - 2 - u16::from(rate)) as usize;
    let mut timed = vec![0u64; width];
    let mut selected_columns = vec![false; width];
    let mut rates = vec![None; width];
    let mut overlays = vec![None; width * height];
    let mut cells = vec![0u64; width * height];
    let mut totals = vec![0u64; height];
    let mut events = vec![' '; width];
    let y = |pos: f64| (pos * height as f64).round() as usize;
    mouse.heat_plots.push((
        Rect::new(a.x + 10, a.y + header_rows + 1, width as u16, height as u16),
        chart_index,
    ));
    for (k, c) in h.columns.iter().enumerate() {
        let span = time_columns(chart, seconds, width, c.start, c.end);
        let (left, right) = (span.start, span.end);
        let in_range = inspection
            .heat_range
            .is_none_or(|span| span.includes(c.start, c.end));
        if in_range {
            selected_columns[left..right].fill(true);
        }
        if c.is_gap() {
            if opts.events {
                events[left..right].fill('?');
            }
        } else {
            rates[left..right].fill(chart.rates[k]);
            for v in &mut timed[left..right] {
                *v = v.saturating_add(c.timed());
            }
            for l in &chart.lines {
                if let Some(us) = l.values[k] {
                    let row = y(axis.position(us)).min(height - 1);
                    let [r, g, b, _] = l.color.to_array();
                    let symbol = if l.maximum {
                        "●"
                    } else if l.width > 3. {
                        "━"
                    } else if l.width > 2. {
                        "─"
                    } else {
                        "⠤"
                    };
                    overlays[row * width + left..row * width + right]
                        .fill(Some((symbol, Color::Rgb(r, g, b))));
                }
            }
            // A wide cell paints the whole interval. Only the original count
            // contributes to the side distribution, regardless of its width.
            for (index, n) in c.counts(bin) {
                let top = y(axis.edge(index + 1)).min(height - 1);
                let bottom = y(axis.edge(index)).max(top + 1).min(height);
                for i in top..bottom {
                    if side > 0 && in_range {
                        totals[i] = totals[i].saturating_add(n);
                    }
                    for j in left..right {
                        let cell = &mut cells[i * width + j];
                        *cell = cell.saturating_add(n);
                        if n > 0 {
                            let mut include = |x| {
                                let hit = cursor.cells.entry((x, i)).or_insert(HeatCell {
                                    chart: chart_index,
                                    from: c.start,
                                    to: c.end,
                                    low: index,
                                    high: index,
                                });
                                hit.from = hit.from.min(c.start);
                                hit.to = hit.to.max(c.end);
                                hit.low = hit.low.min(index);
                                hit.high = hit.high.max(index);
                            };
                            include(j);
                            if side > 0 && in_range && j == left {
                                include(HeatCursor::HISTOGRAM);
                            }
                        }
                    }
                }
            }
        }
        if opts.events && (c.late > 0 || c.missing > 0 || c.overflow > 0) {
            events[right - 1] = '!';
        }
    }
    let mut bottom = vec![' '; a.width as usize];
    let mut guides = vec![false; width];
    let step = opts.tick_step((width - 1) / 9);
    for age in (0..=seconds).step_by(step) {
        let at = ((width - 1) * (seconds - age) + seconds / 2) / seconds;
        guides[at] = true;
        let label = if age == 0 {
            "Latest".into()
        } else {
            format!("-{age} s")
        };
        put_label(&mut bottom[10..10 + width], at, &label);
    }
    let period_us = h.current.period as f64 / 1000.;
    let period = if !inspection.hide_period && !chart.traced {
        y(axis.position(period_us)).min(height - 1)
    } else {
        usize::MAX
    };
    let mut ticks = vec![String::new(); height];
    for (pos, label) in axis.ticks(height.div_ceil(3).clamp(2, 12)) {
        let i = y(pos).min(height - 1);
        if i.abs_diff(period) > 1 {
            ticks[i] = label;
        }
    }
    if period < height {
        ticks[period] = format!("{period_us:.0}");
    }
    let scale = CountAxis::new(totals.iter().copied().max().unwrap_or_default());
    let caption = if side > 0 {
        let mut last = 0;
        for n in scale.ticks() {
            let at = (scale.fraction(n) * (side - 3) as f64).round() as usize;
            let label = n.to_string();
            let start = at
                .saturating_sub(label.len() / 2)
                .min((side - 2).saturating_sub(label.len()));
            if start >= last && label.len() <= side - 2 {
                put_label(&mut bottom[10 + width + 2..10 + width + side], at, &label);
                last = start + label.len() + 1;
            }
        }
        if chart.traced {
            "  Calls · log"
        } else {
            "  Frames · log"
        }
    } else {
        ""
    };
    let units = if axis.logarithmic { "log µs" } else { "µs" };
    frame.render_widget(
        Line::from(vec![
            format!("{units:>9} ").gray(),
            events.iter().collect::<String>().light_red(),
            format!("{caption:<side$}").gray(),
            if bar == 0 {
                "".into()
            } else if opts.share {
                "  %".gray()
            } else if chart.traced {
                "  Calls".gray()
            } else {
                "  Frames".gray()
            },
        ]),
        line(a, header_rows),
    );
    let selected = if active && pin.is_none() {
        cursor.current()
    } else {
        None
    };
    if let Some(mark) = &pin {
        frame.render_widget(mark.label.as_str().yellow(), line(a, header_rows - 1));
    } else if let Some(span) = inspection.heat_range {
        let mut summary = chart.summary(span);
        if a.width >= 94 {
            summary.push_str(&format!(
                "   {:.1}–{:.1} s ago",
                h.seconds_ago(span.end),
                h.seconds_ago(span.start)
            ));
        }
        frame.render_widget(summary.gray(), line(a, header_rows - 1));
    } else if let Some((j, i)) = selected
        && let Some(hit) = cursor.selected()
    {
        let (count, when) = if j == HeatCursor::HISTOGRAM {
            (totals[i], "All intervals".to_owned())
        } else {
            (
                cells[i * width + j],
                format!(
                    "{:.1}–{:.1} s ago",
                    h.seconds_ago(hit.to),
                    h.seconds_ago(hit.from)
                ),
            )
        };
        let unit = if chart.traced {
            if count == 1 { "call" } else { "calls" }
        } else if count == 1 {
            "frame"
        } else {
            "frames"
        };
        let band = axis.band(hit.low, hit.high);
        let mut detail = if a.width >= 60 {
            format!("{band:<20}  {count:>7} {unit:<6}   {when:<17}")
        } else {
            format!("{band} · {count} {unit} · {when}")
        };
        let limit = if j != HeatCursor::HISTOGRAM && split_readout(a.width, inspection) {
            CELL_DETAIL_WIDTH
        } else {
            a.width
        };
        for hint in [
            if p.mode.frames() {
                " · Enter inspects"
            } else {
                ""
            },
            " · R range",
            " · Arrows select",
        ] {
            if detail.chars().count() + hint.chars().count() <= limit as usize {
                detail.push_str(hint);
            }
        }
        frame.render_widget(detail.gray(), line(a, header_rows - 1));
    }
    for (&(j, i), &hit) in &cursor.cells {
        if !p.mode.frames() {
            break;
        }
        if j == HeatCursor::HISTOGRAM {
            let length = (scale.fraction(totals[i]) * (side - 2) as f64).ceil() as u16;
            mouse.heat_cells.push((
                Rect::new(
                    a.x + 12 + width as u16,
                    a.y + header_rows + 1 + i as u16,
                    length,
                    1,
                ),
                hit,
            ));
            continue;
        }
        mouse.heat_cells.push((
            Rect::new(a.x + 10 + j as u16, a.y + header_rows + 1 + i as u16, 1, 1),
            hit,
        ));
    }
    let colors = HeatScale::new(opts, cells.iter().copied().max().unwrap_or_default());
    let mut labels = vec![String::new(); height];
    for (frac, label) in colors.ticks(height.div_ceil(2)) {
        labels[((1. - frac) * (height - 1) as f64).round() as usize] = label;
    }
    for (i, row) in cells.chunks(width).enumerate() {
        let marker = period == i;
        let mut spans = vec![format!("{:>9} ", ticks[i]).fg(if marker {
            Color::LightRed
        } else {
            Color::Gray
        })];
        for (j, &n) in row.iter().enumerate() {
            let span = match n {
                0 if marker => "╌".light_red(),
                0 if guides[j] && !ticks[i].is_empty() => "┼".dark_gray(),
                0 if guides[j] => "│".dark_gray(),
                0 if !ticks[i].is_empty() => "─".dark_gray(),
                0 => " ".into(),
                _ => " ".bg(rgb(colors.rgb(n, timed[j]))),
            };
            let span = if let Some((symbol, color)) = overlays[i * width + j] {
                Span::styled(symbol, span.style).fg(color)
            } else {
                span
            };
            spans.push(if n > 0 && selected == Some((j, i)) {
                "◆".black().on_white()
            } else if !selected_columns[j] {
                span.dim()
            } else {
                span
            });
        }
        if side > 0 {
            let length = (scale.fraction(totals[i]) * (side - 2) as f64).ceil() as usize;
            spans.push("  ".into());
            let bar = "█".repeat(length).light_blue();
            spans.push(if selected == Some((HeatCursor::HISTOGRAM, i)) {
                bar.yellow()
            } else {
                bar
            });
            if marker {
                spans.push("╌".repeat(side - 2 - length).light_red());
            }
        }
        if bar > 0 {
            let level = ((height - 1 - i) as f64 * 255. / (height - 1) as f64).round() as u8;
            spans.push(" ".into());
            spans.push("██".fg(rgb(colors.palette.rgb(level))));
            spans.push(format!(" {}", labels[i]).gray());
        }
        frame.render_widget(Line::from(spans), line(a, i as u16 + header_rows + 1));
    }
    if let Some(mark) = pin
        && h.seconds_ago(mark.received) <= seconds as f64
        && let Some(column) = h
            .columns
            .get(h.columns.partition_point(|c| c.end <= mark.received))
    {
        // Keep the receipt on its painted interval when several intervals share a column.
        let span = time_columns(chart, seconds, width, column.start, column.end);
        let j = time_columns(chart, seconds, width, mark.received, mark.received)
            .start
            .clamp(span.start, span.end - 1);
        let x = a.x + 10 + j as u16;
        let top = a.y + header_rows + 1;
        for i in 0..height {
            frame.buffer_mut()[(x, top + i as u16)]
                .set_symbol("│")
                .set_fg(Color::Yellow);
        }
        for b in mark.bins {
            let first = y(axis.edge(b + 1)).min(height - 1);
            let last = y(axis.edge(b)).max(first + 1).min(height);
            frame.buffer_mut()[(x, top + first.midpoint(last - 1) as u16)]
                .set_symbol("◆")
                .set_fg(Color::Black)
                .set_bg(Color::Yellow);
        }
    }
    if rate {
        let limit = chart.rate_limit();
        let bars: String = rates
            .into_iter()
            .map(|v| {
                v.map_or(' ', |hz| {
                    ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'][(hz / limit * 7.).round() as usize]
                })
            })
            .collect();
        frame.render_widget(
            format!("{:>6.0} Hz {bars}", limit).gray(),
            line(a, a.height - 2),
        );
    }
    frame.render_widget(
        Line::raw(bottom.iter().collect::<String>()).gray(),
        line(a, a.height - 1),
    );
}

fn put_label(row: &mut [char], center: usize, label: &str) {
    let start = center
        .saturating_sub(label.len() / 2)
        .min(row.len() - label.len());
    for (cell, c) in row[start..].iter_mut().zip(label.chars()) {
        *cell = c;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pipewireao_gui::profiling::{FrameSummary, elapsed_counts};
    use ratatui::{Terminal, backend::TestBackend};

    fn render(width: u16, height: u16, side: bool) -> Vec<String> {
        let mut p = super::super::tests::graph();
        p.rows.truncate(1);
        use pipewireao_gui::client::{
            AdapterEvent, ClientIntent, ClientModel, ConnectionGeneration,
        };
        let mut model = ClientModel::default();
        let generation = ConnectionGeneration(1);
        model.reduce_event(AdapterEvent::Graph {
            generation,
            revision: 1,
            snapshot: Default::default(),
        });
        model.reduce_intent(ClientIntent::Profile(Some(p.mode)));
        for i in 1..=121 {
            let row = &mut p.rows[0];
            row.period = 2_000_000;
            row.role = Role::Frame;
            row.cycle = i;
            row.signal = i * 500_000_000;
            row.elapsed.n = i;
            row.elapsed_bins = elapsed_counts((0..i).map(|_| 980_000));
            row.frame = Some(FrameSummary {
                cumulative: true,
                generation: 1,
                received: i,
                ..Default::default()
            });
            model.reduce_event(AdapterEvent::Profile {
                generation,
                data: p.clone().into(),
            });
        }
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        let screen = terminal
            .draw(|f| {
                let mut display = Inspection::default();
                display.heat.side = side;
                let charts = display.heat_charts(&model.snapshot().monitor, &p, 0);
                // A narrow terminal pools several half-second intervals.
                let range = column_range(&charts[0], 60, 30, 1).unwrap();
                assert!(range.end - range.start >= 1_500_000_000);
                overview(
                    f,
                    f.area(),
                    &p,
                    &charts[0],
                    0,
                    &display,
                    "60 s",
                    &mut HeatCursor::default(),
                    &mut MouseTargets::default(),
                    true,
                    None,
                )
            })
            .unwrap();
        screen
            .buffer
            .content
            .chunks(width as usize)
            .map(|line| line.iter().map(|c| c.symbol()).collect())
            .collect()
    }

    #[test]
    fn scale_bar_replaces_the_side_histogram_by_default() {
        let rows = render(160, 45, false);
        assert!(!rows.iter().any(|r| r.contains("Frames · log")));
        assert!(rows.iter().any(|r| r.contains("██ 1")));
        assert!(rows.iter().any(|r| r.contains("██ 16")));
    }

    #[test]
    fn wide_history_has_five_second_ticks_and_a_count_axis() {
        let lines = render(203, 58, true);
        let bottom = lines.last().unwrap();
        for n in (5..=60).step_by(5) {
            assert!(bottom.contains(&format!("-{n} s")), "{bottom}");
        }
        assert!(
            bottom.contains("Latest") && bottom.contains("100"),
            "{bottom}"
        );
        assert!(lines.iter().any(|l| l.contains("Frames · log")));
    }

    #[test]
    fn history_ticks_fit_in_narrow_terminals() {
        for width in 32..=125 {
            let lines = render(width, 16, false);
            let bottom = lines.last().unwrap();
            assert!(
                bottom.contains("-60 s") && bottom.contains("-30 s") && bottom.contains("Latest"),
                "{width} {bottom}"
            );
        }
    }

    #[test]
    fn percentile_legend_leaves_room_for_the_chart() {
        use pipewireao_gui::profiling::{LatencyWindow, ProfileSetting};
        let p = super::super::tests::graph();
        let m = Monitor::default();
        let mut view = Inspection::for_panel(ProfileView::Percentiles);
        let mut window = LatencyWindow::default();
        let add = ProfileSetting::AddTrace;
        let (_, choices) = add.choices(&view, window, &m, Some(&p));
        for (i, name) in choices.iter().enumerate().skip(2) {
            add.apply(i, name, &mut view, &mut window);
        }
        for (width, height, expected) in
            [(70, 8, "more in Settings"), (155, 24, "Scheduling delay")]
        {
            let mut term = Terminal::new(TestBackend::new(width, height)).unwrap();
            let screen = term
                .draw(|f| percentiles(f, f.area(), &m, &p, &view))
                .unwrap();
            let text: String = screen.buffer.content.iter().map(|c| c.symbol()).collect();
            assert!(text.contains(expected), "{text}");
        }
    }
}
