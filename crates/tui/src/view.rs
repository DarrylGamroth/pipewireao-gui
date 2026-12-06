use pipewireao_gui::{event_log::EventLogEntry, rtc::RtcResult};
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Color, Style, Stylize},
    text::{Line, Span, Text},
    widgets::{Block, List, ListItem, ListState, Paragraph, Row, Table, Wrap},
};

use crate::{
    app::{App, Edit, Page},
    mouse::{Button, List as MouseList, MouseTargets},
};

fn areas(area: Rect, page: Page) -> [Rect; 5] {
    Layout::vertical([
        Constraint::Length(4),
        Constraint::Length(1),
        Constraint::Fill(2),
        if matches!(page, Page::Mirrors | Page::Measurements | Page::Wfs) {
            Constraint::Length(0)
        } else {
            Constraint::Fill(1)
        },
        Constraint::Length(4),
    ])
    .areas(area)
}

pub fn mirror_slots(area: Rect, settings: bool) -> usize {
    let [_, _, contents, _, _] = areas(area, Page::Mirrors);
    let [_, maps, _] = crate::mirror_view::regions(contents, settings);
    crate::mirror_view::slots(maps)
}

pub fn measurement_slots(area: Rect, selector_visible: bool, settings: bool) -> usize {
    crate::measurements::slots(
        areas(area, Page::Measurements)[2],
        selector_visible,
        settings,
    )
}

pub fn draw(frame: &mut Frame<'_>, app: &mut App) -> MouseTargets {
    let mut mouse = MouseTargets::default();
    let [header, toolbar, browser, log, footer] = areas(frame.area(), app.page);

    let rtc = app.rtc.snapshot_ref();
    let session = app
        .selected
        .as_ref()
        .map_or("No session", |s| s.record.label.as_str());
    let state = if rtc.fresh_status {
        rtc.state
            .map_or("Status unavailable".into(), |state| format!("{state:?}"))
    } else if rtc.connected {
        "Status unavailable".into()
    } else {
        "Disconnected".into()
    };
    let graph = app.graph.snapshot();
    let counts = match rtc.status {
        Some(RtcResult::Status {
            owned_nodes,
            owned_links,
            discarded_buffers,
            ..
        }) => {
            format!(
                " · {owned_nodes} owned nodes · {owned_links} owned links · {discarded_buffers} discarded"
            )
        }
        _ => String::new(),
    };
    frame.render_widget(
        Paragraph::new(format!(
            "RTC {session} · {state}{counts}\nPipeWire {:?} · {} nodes · {} ports",
            graph.connection_status,
            graph.nodes.len(),
            graph.ports.len()
        ))
        .block(Block::bordered().title("PipeWireAO")),
        header,
    );

    draw_toolbar(frame, toolbar, app, &mut mouse);
    match app.page {
        Page::Sessions => draw_sessions(frame, browser, app, &mut mouse),
        Page::Mirrors => {
            crate::mirror_view::draw(frame, browser, &app.mirrors, &mut mouse);
            let session_matches = app.graph_matches();
            if let Some((settings, view, display)) = app.mirrors.settings_parts() {
                let [_, _, area] = crate::mirror_view::regions(browser, true);
                mouse.settings = settings.draw(frame, area, view, rtc, session_matches, display);
            }
        }
        Page::Measurements => {
            crate::measurements::draw(frame, browser, &mut app.measurements, &mut mouse)
        }
        Page::Wfs => app
            .wfs
            .draw(frame, browser, app.graph.snapshot(), &mut mouse),
        Page::Graph => draw_graph(frame, browser, app, &mut mouse),
    }

    if !log.is_empty() {
        draw_event_log(frame, log, app.log.entries());
    }

    let keys = match app.page {
        Page::Sessions if !app.correction_loops().is_empty() => {
            "↑↓ Session  Enter Attach  ←→ Loop  o Open  l Close  s Status  q Quit"
        }
        Page::Sessions => "↑↓ Select  Enter Attach  r Discover  Tab Page  s Status  q Quit",
        Page::Mirrors
            if app
                .mirrors
                .settings
                .as_ref()
                .is_some_and(|settings| settings.entering_text()) =>
        {
            "Enter Apply  Esc Cancel"
        }
        Page::Mirrors if app.mirrors.settings.is_some() => {
            "↑↓ Setting  ←→ Collapse/Expand  Enter Edit  / Search  [ ] Panel  p Pin  Esc Close"
        }
        Page::Mirrors => {
            "←→ Panel  ↑↓ Actuator  p Pin  s Settings  v Correction roles  c Sessions  q Quit"
        }
        Page::Measurements
            if app
                .measurements
                .settings
                .as_ref()
                .is_some_and(|settings| settings.entering_text()) =>
        {
            "Enter Apply  Esc Cancel"
        }
        Page::Measurements if app.measurements.settings.is_some() => {
            "↑↓ Setting  ←→ Change choice  Enter Edit  / Search  Esc Close"
        }
        Page::Measurements if app.measurements.selector_visible() => {
            "↑↓ Select  Enter Show/Hide plot  s Settings  h Hide selector  q Quit"
        }
        Page::Measurements => "←→ Plot  s Settings  h Show selector  q Quit",
        Page::Wfs if app.wfs.showing_map() => "←→ Sensor  ↑↓ Subaperture  Enter Table  q Quit",
        Page::Wfs if app.wfs.has_map() => "←→ Sensor  ↑↓ Row  Enter Map  q Quit",
        Page::Wfs => "←→ Sensor  ↑↓ Row  m Mirrors  t Measurements  q Quit",
        Page::Graph => "↑↓ Node  c Sessions  m Mirrors  s Status  d Disconnect  q Quit",
    };
    let instruction = match &app.edit {
        Some(Edit::Input(text)) => format!("Value: {text}  ·  Enter Stage  Esc Cancel"),
        Some(Edit::Confirm(drafts)) => drafts
            .changes()
            .next()
            .map_or_else(String::new, |(_, base, value)| {
                format!("{} → {value:?}  ·  y Submit  n Cancel", base.value_text())
            }),
        Some(Edit::Checking { .. }) => "Esc Cancel".into(),
        None => app.target.as_ref().map_or_else(
            || {
                if app.correction_loops().is_empty() && app.mirrors.settings.is_none() {
                    "Read-only".into()
                } else {
                    String::new()
                }
            },
            |target| {
                let value = rtc
                    .properties
                    .get(&target.graph)
                    .and_then(|values| values.get(&target.property));
                format!(
                    "{} / {} = {}  ·  e Edit",
                    target.graph,
                    target.property,
                    value.map_or("Unavailable".into(), |value| value.value_text())
                )
            },
        ),
    };
    frame.render_widget(
        Paragraph::new(format!("{keys}\n{instruction}\n{}", app.status)).wrap(Wrap { trim: true }),
        footer,
    );
    mouse
}

fn draw_event_log<'a>(
    frame: &mut Frame<'_>,
    area: Rect,
    entries: impl DoubleEndedIterator<Item = &'a EventLogEntry>,
) {
    let block = Block::bordered().title("Event log");
    let inner = block.inner(area);
    let header = inner.height > 1;
    let compact = inner.width < 54;
    let rows = entries
        .rev()
        .take(usize::from(inner.height.saturating_sub(u16::from(header))))
        .map(|entry| {
            let timestamp = if compact {
                entry
                    .timestamp
                    .split_once('T')
                    .map_or(entry.timestamp.as_str(), |(_, time)| time)
            } else {
                entry.timestamp.as_str()
            };
            let row = Row::new([
                timestamp.into(),
                entry.source.into(),
                entry.message.replace('\n', " "),
            ]);
            if entry.error {
                row.style(Style::new().fg(Color::Red))
            } else {
                row
            }
        });
    let mut table = Table::new(
        rows,
        [
            Constraint::Length(if compact { 13 } else { 24 }),
            Constraint::Length(9),
            Constraint::Fill(1),
        ],
    )
    .column_spacing(2)
    .block(block);
    if header {
        table =
            table.header(Row::new(["Time (UTC)", "Source", "Message"]).style(Style::new().bold()));
    }
    frame.render_widget(table, area);
}

fn draw_toolbar(frame: &mut Frame<'_>, mut area: Rect, app: &App, mouse: &mut MouseTargets) {
    if area.is_empty() {
        return;
    }
    for (label, button, active, visible) in [
        (
            "[Sessions]",
            Button::Page(Page::Sessions),
            app.page == Page::Sessions,
            true,
        ),
        (
            "[Mirrors]",
            Button::Page(Page::Mirrors),
            app.page == Page::Mirrors,
            true,
        ),
        (
            "[Measurements]",
            Button::Page(Page::Measurements),
            app.page == Page::Measurements,
            app.measurements.has_plots(),
        ),
        (
            "[WFS]",
            Button::Page(Page::Wfs),
            app.page == Page::Wfs,
            app.wfs.has_sensors(),
        ),
        (
            "[Graph]",
            Button::Page(Page::Graph),
            app.page == Page::Graph,
            true,
        ),
        (
            if app.wfs.showing_map() {
                "[Table]"
            } else {
                "[Map]"
            },
            Button::ToggleWfsView,
            false,
            app.page == Page::Wfs && app.wfs.has_map(),
        ),
        (
            if app.measurements.selector_visible() {
                "[Hide selector]"
            } else {
                "[Show selector]"
            },
            Button::ToggleMeasurementSelector,
            false,
            app.page == Page::Measurements
                && app.measurements.has_plots()
                && app.measurements.settings.is_none(),
        ),
        (
            "[Attach]",
            Button::Attach,
            false,
            app.page == Page::Sessions,
        ),
        (
            "[Disconnect]",
            Button::Disconnect,
            false,
            app.selected.is_some(),
        ),
        (
            "[Correction roles]",
            Button::CorrectionRoles,
            app.mirrors.show_correction_roles(),
            app.page == Page::Mirrors,
        ),
        (
            "[Settings]",
            Button::MirrorSettings,
            app.mirrors.settings.is_some(),
            app.page == Page::Mirrors && app.mirrors.has_panels(),
        ),
        (
            "[Settings]",
            Button::ChartSettings,
            app.measurements.settings.is_some(),
            app.page == Page::Measurements && app.measurements.has_plots(),
        ),
        (
            if app.measurements.selected_is_open() {
                "[Hide plot]"
            } else {
                "[Show plot]"
            },
            Button::ToggleMeasurement,
            false,
            app.page == Page::Measurements
                && app.measurements.has_plots()
                && app.measurements.selector_visible()
                && app.measurements.settings.is_none(),
        ),
        (
            if app.mirrors.is_pinned(app.mirrors.selected()) {
                "[Unpin]"
            } else {
                "[Pin]"
            },
            Button::PinMirror,
            false,
            app.page == Page::Mirrors && app.mirrors.has_panels(),
        ),
    ] {
        if !visible {
            continue;
        }
        let width = label.len() as u16;
        if width > area.width {
            break;
        }
        let bounds = Rect::new(area.x, area.y, width, 1);
        let line = if active {
            Line::from(label).reversed()
        } else {
            Line::from(label)
        };
        frame.render_widget(Paragraph::new(line), bounds);
        mouse.buttons.push((bounds, button));
        let used = width.saturating_add(1).min(area.width);
        area.x += used;
        area.width -= used;
    }
}

fn draw_sessions(frame: &mut Frame<'_>, area: Rect, app: &App, mouse: &mut MouseTargets) {
    let loop_rows = app.correction_loops().len();
    let [sessions, loops] = Layout::vertical([
        Constraint::Fill(1),
        Constraint::Length(if loop_rows == 0 {
            0
        } else {
            (loop_rows + 2).min(usize::from(area.height) / 2) as u16
        }),
    ])
    .areas(area);
    let rows = app
        .entries
        .iter()
        .map(|entry| {
            ListItem::new(entry.record.as_ref().map_or_else(
                || entry.detail.clone(),
                |record| format!("{} · {}", record.label, record.session_id),
            ))
        })
        .collect();
    draw_list(
        frame,
        sessions,
        "RTC sessions",
        rows,
        app.session_row,
        MouseList::Sessions,
        mouse,
    );
    if !loops.is_empty() {
        draw_loops(frame, loops, app, mouse);
    }
}

fn draw_loops(frame: &mut Frame<'_>, area: Rect, app: &App, mouse: &mut MouseTargets) {
    let block = Block::bordered().title("Loop controls");
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let visible = usize::from(inner.height);
    let first = (app.loop_row + 1).saturating_sub(visible);
    for (index, binding) in app
        .correction_loops()
        .iter()
        .enumerate()
        .skip(first)
        .take(visible)
    {
        let row = Rect::new(inner.x, inner.y + (index - first) as u16, inner.width, 1);
        let [label, state, action] = Layout::horizontal([
            Constraint::Fill(1),
            Constraint::Length(10),
            Constraint::Length(8),
        ])
        .areas(row);
        let title = Span::raw(binding.title.as_str());
        let title = if app.loop_row == index {
            title.reversed()
        } else {
            title
        };
        frame.render_widget(Line::from(title), label);
        let closed = app.loop_closed(index);
        frame.render_widget(
            Line::from(match closed {
                Some(true) => "Closed",
                Some(false) => "Open",
                None => "Unknown",
            }),
            state,
        );
        if let Some(closed) = closed {
            let text = Span::raw(if closed { "[Open]" } else { "[Close]" });
            let enabled = app.loop_controls_available();
            frame.render_widget(
                Line::from(if enabled { text.cyan() } else { text.dim() }),
                action,
            );
            if enabled {
                mouse
                    .buttons
                    .push((action, Button::SetLoop(index, !closed)));
            }
        }
    }
}

fn draw_graph(frame: &mut Frame<'_>, area: Rect, app: &App, mouse: &mut MouseTargets) {
    let [nodes, ports] =
        Layout::horizontal([Constraint::Percentage(65), Constraint::Percentage(35)]).areas(area);

    let graph = app.graph.snapshot();
    let rows = graph
        .nodes
        .iter()
        .map(|node| ListItem::new(node.name.as_str()))
        .collect();
    draw_list(
        frame,
        nodes,
        "Nodes",
        rows,
        app.node_row,
        MouseList::Nodes,
        mouse,
    );
    let node_id = graph
        .nodes
        .get(app.node_row)
        .and_then(|node| node.identity)
        .map(|id| id.object_id);
    let port_rows = graph
        .ports
        .iter()
        .filter(|port| node_id == Some(port.node_id))
        .map(|port| ListItem::new(format!("{:?}  {}", port.direction, port.name)));
    frame.render_widget(
        List::new(port_rows).block(Block::bordered().title("Ports")),
        ports,
    );
}

fn draw_list(
    frame: &mut Frame<'_>,
    area: Rect,
    title: &str,
    rows: Vec<ListItem<'_>>,
    index: usize,
    target: MouseList,
    mouse: &mut MouseTargets,
) {
    let count = rows.len();
    let mut state = ListState::default().with_selected((count != 0).then_some(index));
    let block = Block::bordered()
        .title(title)
        .border_style(Style::new().fg(Color::Cyan));
    let inner = block.inner(area);
    frame.render_stateful_widget(
        List::new(rows)
            .block(block)
            .highlight_style(Style::new().reversed()),
        area,
        &mut state,
    );
    mouse.list(inner, target, state.offset(), count);
}

pub(crate) fn setting_text(
    label: String,
    value: String,
    width: usize,
    wrap: bool,
    editable: bool,
) -> Text<'static> {
    if value.is_empty() {
        let text = Text::raw(label);
        return if editable { text } else { text.dim() };
    }
    let text = if wrap
        && Line::raw(label.as_str()).width() + Line::raw(value.as_str()).width() + 2 > width
    {
        let mut lines = Vec::new();
        for text in [&label, &value] {
            let mut start = 0;
            let mut used = 0;
            for (index, character) in text.char_indices() {
                let columns = Span::raw(&*character.encode_utf8(&mut [0; 4])).width();
                if index > start && used + columns > width.max(1) {
                    lines.push(Line::raw(text[start..index].to_owned()));
                    start = index;
                    used = 0;
                }
                used += columns;
            }
            lines.push(Line::raw(text[start..].to_owned()));
        }
        Text::from(lines)
    } else {
        let label_width = width.saturating_sub(value.chars().count() + 2);
        let label: String = label.chars().take(label_width).collect();
        Text::raw(format!("{label:<label_width$}  {value}"))
    };
    if editable { text } else { text.dim() }
}

pub(crate) fn readout_rows<'a>(
    rows: impl IntoIterator<Item = (&'a str, String)>,
) -> Vec<Line<'static>> {
    let rows: Vec<_> = rows.into_iter().collect();
    let label_width = rows
        .iter()
        .map(|(label, _)| Line::raw(*label).width())
        .max()
        .unwrap_or_default();
    rows.into_iter()
        .map(|(label, value)| {
            let gap = label_width - Line::raw(label).width() + 2;
            Line::from(vec![
                Span::raw(label.to_owned()).bold(),
                Span::raw(" ".repeat(gap)),
                Span::raw(value),
            ])
        })
        .collect()
}

pub(crate) fn side_colorbar(
    frame: &mut Frame<'_>,
    available: Rect,
    map: &mut Rect,
    lower: &str,
    upper: &str,
    color_from_top: impl Fn(f32) -> Color,
) -> bool {
    let label_width = upper.len().max(lower.len()) as u16;
    let bar_width = 2;
    let extra_width = bar_width + 2 + label_width;
    if map.width == 0 || map.height < 2 || available.width - map.width < extra_width {
        return false;
    }

    // Center the map and scale together at the existing map size.
    map.x -= extra_width / 2;
    let x = map.right() + 1;
    let last = 2.0 * f32::from(map.height) - 1.0;
    let buffer = frame.buffer_mut();
    for row in 0..map.height {
        let step = 2.0 * f32::from(row);
        let upper = color_from_top(step / last);
        let lower = color_from_top((step + 1.0) / last);
        for column in 0..bar_width {
            buffer[(x + column, map.y + row)]
                .set_char('▀')
                .set_fg(upper)
                .set_bg(lower);
        }
    }
    let label_x = x + bar_width + 1;
    frame.render_widget(Line::from(upper), Rect::new(label_x, map.y, label_width, 1));
    frame.render_widget(
        Line::from(lower),
        Rect::new(label_x, map.bottom() - 1, label_width, 1),
    );
    true
}

pub(crate) fn paint_half(cell: &mut ratatui::buffer::Cell, upper: bool, color: Color) {
    if upper {
        if cell.symbol() == "▄" {
            cell.set_bg(cell.fg);
        }
        cell.set_char('▀').set_fg(color);
    } else if cell.symbol() == "▀" {
        cell.set_bg(color);
    } else {
        cell.set_char('▄').set_fg(color);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{Terminal, backend::TestBackend};

    #[test]
    fn event_log_aligns_variable_timestamps_and_source_names() {
        let entries = [
            EventLogEntry {
                timestamp: "2026-12-04T20:11:13.71Z".into(),
                source: "RTC",
                message: "Graph live".into(),
                error: false,
            },
            EventLogEntry {
                timestamp: "2026-12-04T20:11:13.765Z".into(),
                source: "PipeWire",
                message: "Source\nready".into(),
                error: true,
            },
        ];
        for width in [100, 42] {
            let mut terminal = Terminal::new(TestBackend::new(width, 6)).unwrap();
            let frame = terminal
                .draw(|frame| draw_event_log(frame, frame.area(), entries.iter()))
                .unwrap();
            let row = |y| {
                (0..width)
                    .map(|x| frame.buffer[(x, y)].symbol())
                    .collect::<String>()
            };
            assert!(row(1).contains("Time (UTC)"));
            assert_eq!(
                row(2).find("PipeWire").unwrap(),
                row(3).find("RTC").unwrap()
            );
            let error_row = row(2);
            let message = error_row.find("Source ready").unwrap();
            assert_eq!(message, row(3).find("Graph live").unwrap());
            let column = error_row[..message].chars().count() as u16;
            assert_eq!(frame.buffer[(column, 2)].fg, Color::Red);
        }
    }
}
