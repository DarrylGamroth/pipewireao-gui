use pipewireao_gui::{
    event_log::EventLogEntry,
    rtc::{RtcResult, SessionControl},
};
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Color, Style, Stylize},
    text::{Line, Span},
    widgets::{Block, List, ListItem, ListState, Paragraph, Row, Table},
};

use crate::{
    app::{App, ArtifactPicker, Edit, Page, TransactionRow, value_text},
    mouse::{Button, List as MouseList, MouseTargets},
};

fn areas(area: Rect, app: &App) -> [Rect; 4] {
    Layout::vertical([
        Constraint::Length(header_rows(app)),
        Constraint::Length(1),
        Constraint::Fill(1),
        Constraint::Length(footer_rows(app)),
    ])
    .areas(area)
}

pub fn content_area(area: Rect, app: &App) -> Rect {
    app.workspace.regions(areas(area, app)[2])[1]
}

fn header_rows(app: &App) -> u16 {
    4 + u16::from(!app.status.is_empty())
}

fn footer_rows(app: &App) -> u16 {
    let detail = match app.edit {
        Some(Edit::Checking { .. } | Edit::Artifact(_)) => false,
        Some(_) => true,
        None => app.target.is_some(),
    };
    1 + u16::from(detail)
}

pub fn draw(frame: &mut Frame<'_>, app: &mut App) -> MouseTargets {
    let mut mouse = MouseTargets::default();
    app.workspace.resize(frame.area().width);
    let [header, toolbar, body, footer] = areas(frame.area(), app);
    let [workspace, browser] = app.workspace.regions(body);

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
    let mut status = vec![
        Line::raw(format!("RTC {session} · {state}{counts}")),
        Line::raw(format!(
            "PipeWire {:?} · {} nodes · {} ports",
            graph.connection_status,
            graph.nodes.len(),
            graph.ports.len()
        )),
    ];
    if !app.status.is_empty() {
        status.push(Line::raw(app.status.replace(['\r', '\n'], " ")));
    }
    frame.render_widget(
        Paragraph::new(status).block(Block::bordered().title("PipeWireAO")),
        header,
    );

    draw_toolbar(frame, toolbar, app, &mut mouse);
    match app.page {
        Page::Sessions => draw_sessions(frame, browser, app, &mut mouse),
        Page::Transaction => draw_transaction(frame, browser, app, &mut mouse),
        Page::Mirrors => {
            crate::mirror_view::draw(frame, browser, &app.mirrors, &mut mouse);
            let session_matches = app.graph_matches();
            if let Some((settings, view, display)) = app.mirrors.settings_parts() {
                let [_, area] = crate::mirror_view::regions(browser, true);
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
        Page::EventLog => draw_event_log(frame, browser, app.log.entries()),
    }
    if !workspace.is_empty() {
        let groups = crate::workspace::groups(app);
        let active = crate::workspace::active(app);
        let mirrors = &app.mirrors;
        let charts = app.measurements.views();
        mouse.workspace = workspace;
        mouse.workspace_search = app.workspace.draw(frame, workspace, &groups, &active, &|id| {
            mirrors.panel_index(id).is_some()
                || matches!(id, pipewireao_gui::workspace::PanelTab::View(id) if charts.iter().any(|view| view.id() == id))
        });
    }

    draw_footer(frame, footer, app);
    mouse
}

fn shortcut_line(hints: &[(&str, &str)], width: u16) -> Line<'static> {
    let mut line = Line::default();
    let mut used = 0;
    for &(key, action) in hints {
        let key = Span::raw(format!("[{key}]")).cyan().bold();
        let action = Span::raw(format!(" {action}"));
        let gap = if line.spans.is_empty() { 0 } else { 2 };
        used += key.width() + action.width() + gap;
        if used > usize::from(width) {
            break;
        }
        if gap > 0 {
            line.spans.push(Span::raw("  "));
        }
        line.spans.extend([key, action]);
    }
    line
}

fn draw_footer(frame: &mut Frame<'_>, footer: Rect, app: &App) {
    let hints: &[(&str, &str)] = match (app.edit.as_ref(), app.page) {
        (Some(Edit::Input(_) | Edit::Property(_)), _) => &[("Enter", "Stage"), ("Esc", "Cancel")],
        (Some(Edit::Artifact(picker)), _) if picker.import_fields().is_some() => &[
            ("Tab", "Field"),
            ("Enter", "Next / Import"),
            ("Esc", "Cancel"),
        ],
        (Some(Edit::Artifact(_)), _) => &[
            ("↑↓", "Artifact"),
            ("Enter", "Stage"),
            ("i", "Import FITS"),
            ("PgDn", "Next page"),
            ("Home", "First page"),
            ("Esc", "Cancel"),
        ],
        (Some(Edit::Confirm(_)), _) => &[("y", "Submit"), ("n", "Cancel")],
        (Some(Edit::Checking { .. }), _) => &[("Esc", "Cancel")],
        _ if app.workspace.searching() => &[("Enter", "Use search"), ("Esc", "Cancel")],
        _ if app.workspace.focused => &[
            ("Enter", "Open"),
            ("Esc", "Return"),
            ("Space", "Show/Hide"),
            ("/", "Search"),
            ("↑↓", "Panel"),
            ("←→", "Expand/Collapse"),
            ("h", "Hide"),
        ],
        _ if app.editing_settings() => &[("Enter", "Apply"), ("Esc", "Cancel")],
        (_, Page::Sessions) if !app.correction_loops().is_empty() => &[
            ("↑↓", "Session"),
            ("Enter", "Attach"),
            ("←→", "Loop"),
            ("o", "Open"),
            ("l", "Close"),
            ("s", "Refresh"),
            ("q", "Quit"),
        ],
        (_, Page::Sessions) => &[
            ("↑↓", "Select"),
            ("Enter", "Attach"),
            ("r", "Discover"),
            ("Tab", "Page"),
            ("s", "Refresh"),
            ("q", "Quit"),
        ],
        (_, Page::Transaction) => &[
            ("↑↓", "Property"),
            ("←→", "Graph"),
            ("Enter", "Edit"),
            ("u", "Submit"),
            ("Del", "Discard"),
            ("s", "Reload"),
            ("q", "Quit"),
        ],
        (_, Page::Mirrors) if app.mirrors.settings.is_some() => &[
            ("↑↓", "Setting"),
            ("←→", "Collapse/Expand"),
            ("Enter", "Edit"),
            ("/", "Search"),
            ("Brackets", "Panel"),
            ("p", "Pin"),
            ("Esc", "Close"),
        ],
        (_, Page::Mirrors) => &[
            ("←→", "Panel"),
            ("↑↓", "Actuator"),
            ("p", "Pin"),
            ("s", "Settings"),
            ("v", "Correction roles"),
            ("c", "Sessions"),
            ("q", "Quit"),
        ],
        _ if app.settings_open() => &[
            ("↑↓", "Setting"),
            ("←→", "Change choice"),
            ("Enter", "Edit"),
            ("/", "Search"),
            ("Esc", "Close"),
        ],
        (_, Page::Measurements) => &[
            ("←→", "Plot"),
            ("Enter", "Show/Hide"),
            ("s", "Settings"),
            ("h", "Workspace"),
            ("q", "Quit"),
        ],
        (_, Page::Wfs) if app.wfs.showing_map() => &[
            ("v", "Table"),
            ("←→", "Sensor"),
            ("↑↓", "Subaperture"),
            ("s", "Settings"),
            ("q", "Quit"),
        ],
        (_, Page::Wfs) if app.wfs.has_map() => &[
            ("v", "Map"),
            ("←→", "Sensor"),
            ("↑↓", "Row"),
            ("s", "Settings"),
            ("q", "Quit"),
        ],
        (_, Page::Wfs) => &[
            ("←→", "Sensor"),
            ("↑↓", "Row"),
            ("s", "Settings"),
            ("t", "Measurements"),
            ("q", "Quit"),
        ],
        (_, Page::Graph) => &[
            ("↑↓", "Node"),
            ("c", "Sessions"),
            ("m", "Mirrors"),
            ("s", "Status"),
            ("d", "Disconnect"),
            ("q", "Quit"),
        ],
        (_, Page::EventLog) => &[("h", "Workspace"), ("c", "Sessions"), ("q", "Quit")],
    };
    let detail = match &app.edit {
        Some(Edit::Input(text)) => Some(Line::raw(format!("Value: {text}"))),
        Some(Edit::Property(input)) => Some(Line::raw(format!("Proposed value  {}", input.text))),
        Some(Edit::Confirm(submission)) if app.page == Page::Transaction => {
            let scalars = submission.drafts.changes().count();
            let artifacts = submission.artifacts.len();
            let sequence = if artifacts + usize::from(scalars > 0) > 1 {
                " Updates run in sequence."
            } else {
                ""
            };
            Some(Line::raw(format!(
                "Submit {scalars} scalar values and {artifacts} artifacts?{sequence}"
            )))
        }
        Some(Edit::Confirm(submission)) => {
            submission.drafts.changes().next().map(|(_, base, value)| {
                Line::raw(format!("{} → {}", base.value_text(), value_text(value)))
            })
        }
        Some(Edit::Checking { .. } | Edit::Artifact(_)) => None,
        None => app.target.as_ref().map(|target| {
            let rtc = app.rtc.snapshot_ref();
            let value = rtc
                .properties
                .get(&target.graph)
                .and_then(|values| values.get(&target.property));
            let mut row = shortcut_line(&[("e", "Edit")], footer.width);
            row.spans.push(Span::raw(format!(
                "  {} / {} = {}",
                target.graph,
                target.property,
                value.map_or("Unavailable".into(), |value| value.value_text())
            )));
            row
        }),
    };
    let lines: Vec<_> = std::iter::once(shortcut_line(hints, footer.width))
        .chain(detail)
        .collect();
    frame.render_widget(Paragraph::new(lines), footer);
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
            "[Workspace]",
            Button::Workspace,
            app.workspace.visible(),
            true,
        ),
        (
            "[Settings]",
            Button::Settings,
            app.settings_open(),
            app.has_panel_settings(),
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
            "[Attach]",
            Button::Attach,
            false,
            app.page == Page::Sessions,
        ),
        (
            "[Disconnect]",
            Button::Disconnect,
            false,
            app.page == Page::Sessions && app.selected.is_some(),
        ),
        (
            "[Correction roles]",
            Button::CorrectionRoles,
            app.mirrors.show_correction_roles(),
            app.page == Page::Mirrors && app.mirrors.panel_open(app.mirrors.selected()),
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
            app.page == Page::Mirrors && app.mirrors.panel_open(app.mirrors.selected()),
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
    let [controls, sessions, loops] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Fill(1),
        Constraint::Length(if loop_rows == 0 {
            0
        } else {
            (loop_rows + 2).min(usize::from(area.height) / 2) as u16
        }),
    ])
    .areas(area);
    draw_actions(
        frame,
        controls,
        mouse,
        SessionControl::ALL.map(|control| {
            (
                control.label(),
                Button::Session(control),
                app.session_control_available(control),
            )
        }),
    );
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

fn draw_actions(
    frame: &mut Frame<'_>,
    mut area: Rect,
    mouse: &mut MouseTargets,
    actions: impl IntoIterator<Item = (&'static str, Button, bool)>,
) {
    if area.is_empty() {
        return;
    }
    for (label, action, enabled) in actions {
        let width = label.len() as u16 + 2;
        if width > area.width {
            break;
        }
        let bounds = Rect::new(area.x, area.y, width, 1);
        let text = Span::raw(format!("[{label}]"));
        frame.render_widget(
            Line::from(if enabled { text.cyan() } else { text.dim() }),
            bounds,
        );
        if enabled {
            mouse.buttons.push((bounds, action));
        }
        let used = (width + 1).min(area.width);
        area.x += used;
        area.width -= used;
    }
}

fn draw_transaction(frame: &mut Frame<'_>, area: Rect, app: &App, mouse: &mut MouseTargets) {
    let block = Block::bordered().title("RTC transaction");
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.is_empty() {
        return;
    }
    if let Some(Edit::Artifact(picker)) = &app.edit {
        draw_artifact_picker(frame, inner, picker);
        return;
    }
    let Some(graph) = app.transaction_graph() else {
        frame.render_widget(Line::raw("No graph controls configured."), inner);
        return;
    };
    let [graph_row, table, actions] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Fill(1),
        Constraint::Length(1),
    ])
    .areas(inner);
    let [choices, name] =
        Layout::horizontal([Constraint::Length(9), Constraint::Fill(1)]).areas(graph_row);
    draw_actions(
        frame,
        choices,
        mouse,
        [
            (
                "<",
                Button::TransactionGraph(false),
                app.can_switch_transaction_graph(false),
            ),
            (
                ">",
                Button::TransactionGraph(true),
                app.can_switch_transaction_graph(true),
            ),
        ],
    );
    frame.render_widget(Line::raw(format!("Graph  {graph}")), name);
    let rows = app.transaction_rows();
    let editable = app.transaction_is_editable();
    if rows.is_empty() {
        let message = if !app.graph_matches() {
            "Attach to the configured RTC to view graph controls."
        } else if app.rtc.snapshot_ref().properties.contains_key(graph) {
            "No writable controls reported for this graph."
        } else {
            "Waiting for RTC values…"
        };
        frame.render_widget(Line::raw(message).dim(), table);
    } else {
        let visible = usize::from(table.height.saturating_sub(1));
        let selected = app.transaction.row.min(rows.len() - 1);
        let first = (selected + 1).saturating_sub(visible);
        let entries = rows
            .iter()
            .enumerate()
            .skip(first)
            .take(visible)
            .map(|(index, row)| {
                let cells = match row {
                    TransactionRow::Scalar(row) => [
                        match row.key {
                            pipewireao_gui::client::PropertyKey::Name(name) => name.clone(),
                            pipewireao_gui::client::PropertyKey::Id(id) => id.to_string(),
                        },
                        row.observed.value_text(),
                        row.proposed.map_or_else(|| "—".into(), value_text),
                    ],
                    TransactionRow::Artifact { binding, proposed } => [
                        binding.title.clone(),
                        "—".into(),
                        proposed.map_or_else(
                            || "Select artifact…".into(),
                            |artifact| artifact.prepared.preview.file.clone(),
                        ),
                    ],
                };
                let rendered = Row::new(cells);
                if selected == index {
                    rendered.style(Style::new().reversed())
                } else {
                    rendered
                }
            });
        frame.render_widget(
            Table::new(
                entries,
                [
                    Constraint::Fill(2),
                    Constraint::Fill(1),
                    Constraint::Fill(1),
                ],
            )
            .header(Row::new(["Target", "Observed", "Proposed"]).bold()),
            table,
        );
        if visible > 0 {
            mouse.list(
                Rect::new(table.x, table.y + 1, table.width, table.height - 1),
                MouseList::Transaction,
                first,
                rows.len(),
            );
        }
    }
    let has_drafts = app.transaction_has_drafts();
    draw_actions(
        frame,
        actions,
        mouse,
        [
            ("Edit", Button::EditProperty, editable && !rows.is_empty()),
            (
                "Submit transaction",
                Button::SubmitTransaction,
                editable && has_drafts,
            ),
            (
                "Discard transaction",
                Button::DiscardTransaction,
                has_drafts,
            ),
            (
                "Reload values",
                Button::ReloadTransaction,
                app.can_reload_transaction(),
            ),
        ],
    );
}

fn draw_artifact_picker(frame: &mut Frame<'_>, area: Rect, picker: &ArtifactPicker) {
    let [target, choices] =
        Layout::vertical([Constraint::Length(1), Constraint::Fill(1)]).areas(area);
    frame.render_widget(Line::raw(picker.binding.title.as_str()).bold(), target);
    if let Some((path, hdu, entering_path)) = picker.import_fields() {
        let fields = [
            ("FITS path", path, entering_path),
            ("HDU (1-based)", hdu, !entering_path),
        ];
        let lines: Vec<_> = fields
            .into_iter()
            .map(|(name, value, selected)| {
                let label = Span::raw(format!("{name:<14}"));
                let label = if selected { label.reversed() } else { label };
                Line::from(vec![label, Span::raw(value)])
            })
            .collect();
        frame.render_widget(Paragraph::new(lines), choices);
        return;
    }
    let items = picker.items();
    if items.is_empty() {
        frame.render_widget(Line::raw(picker.message()).dim(), choices);
        return;
    }
    let visible = usize::from(choices.height.saturating_sub(1));
    let first = (picker.row + 1).saturating_sub(visible);
    let rows = items
        .iter()
        .enumerate()
        .skip(first)
        .take(visible)
        .map(|(index, item)| {
            let row = Row::new([item.label(), item.id.as_str()]);
            if index == picker.row {
                row.style(Style::new().reversed())
            } else {
                row
            }
        });
    frame.render_widget(
        Table::new(rows, [Constraint::Fill(1), Constraint::Fill(1)])
            .header(Row::new(["Artifact", "ID"]).bold()),
        choices,
    );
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

pub(crate) fn settings_sidebar(area: Rect) -> [Rect; 2] {
    Layout::horizontal([
        Constraint::Fill(1),
        Constraint::Length((area.width / 2).min(44)),
    ])
    .areas(area)
}

pub(crate) fn map_regions(area: Rect, readout_rows: u16) -> [Rect; 2] {
    let map_height = (area.height / 2).clamp(2, 6);
    let details = readout_rows.min(area.height.saturating_sub(map_height));
    Layout::vertical([Constraint::Length(details), Constraint::Fill(1)]).areas(area)
}

pub(crate) fn readout_rows<'a>(
    rows: impl IntoIterator<Item = (&'a str, String)>,
    minimum_label_width: usize,
) -> Vec<Line<'static>> {
    let rows: Vec<_> = rows.into_iter().collect();
    let label_width = rows
        .iter()
        .map(|(label, _)| Line::raw(*label).width())
        .max()
        .unwrap_or_default()
        .max(minimum_label_width);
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
    let extra_width = side_colorbar_width(label_width);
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

pub(crate) fn side_colorbar_width(label_width: u16) -> u16 {
    4 + label_width
}

#[derive(Clone, Copy, Default)]
pub(crate) enum MapScale {
    #[default]
    Fit,
    Compact,
}

impl MapScale {
    pub fn label(self) -> &'static str {
        match self {
            Self::Fit => "Fit",
            Self::Compact => "1×",
        }
    }

    pub fn toggle(&mut self) {
        *self = match self {
            Self::Fit => Self::Compact,
            Self::Compact => Self::Fit,
        };
    }

    /// A cell is two vertically stacked half blocks. Scale both axes equally.
    pub fn factor(self, area: Rect, [columns, rows]: [usize; 2], colorbar: u16) -> usize {
        if matches!(self, Self::Compact) {
            return 1;
        }
        let width = usize::from(area.width);
        let colorbar = usize::from(colorbar);
        let width = if columns + colorbar <= width {
            width - colorbar
        } else {
            width
        };
        (width / columns)
            .min(2 * usize::from(area.height) / rows)
            .max(1)
    }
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
