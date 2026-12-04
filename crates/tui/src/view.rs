use pipewireao_gui::rtc::RtcResult;
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Color, Style, Stylize},
    text::Line,
    widgets::{Block, List, ListItem, ListState, Paragraph, Wrap},
};

use crate::{
    app::{App, Edit, Focus},
    mouse::{Button, List as MouseList, MouseTargets},
};

pub fn draw(frame: &mut Frame<'_>, app: &App) -> MouseTargets {
    let mut mouse = MouseTargets::default();
    let [header, toolbar, browser, log, footer] = Layout::vertical([
        Constraint::Length(4),
        Constraint::Length(1),
        Constraint::Fill(2),
        if app.mirrors.open {
            Constraint::Length(0)
        } else {
            Constraint::Fill(1)
        },
        Constraint::Length(4),
    ])
    .areas(frame.area());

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
    if app.mirrors.open {
        crate::mirror_view::draw(frame, browser, &app.mirrors, &mut mouse);
    } else {
        draw_graph(frame, browser, app, &mut mouse);
    }

    if !log.is_empty() {
        let events = app
            .log
            .entries()
            .rev()
            .take(log.height.saturating_sub(2) as usize)
            .map(|entry| {
                let line = Line::from(format!(
                    "{}  {}  {}",
                    entry.timestamp,
                    entry.source,
                    entry.message.replace('\n', " ")
                ));
                if entry.error { line.red() } else { line }
            });
        frame.render_widget(
            List::new(events).block(Block::bordered().title("Event log")),
            log,
        );
    }

    let keys = if app.mirrors.open {
        "←→ Panel  ↑↓ Actuator  m Graph  s Status  d Disconnect  q Quit"
    } else {
        "Tab Focus  ↑↓ Select  Enter Attach  m Mirrors  r Discover  s Status  d Disconnect  q Quit"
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
            || "Read-only".into(),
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

fn draw_toolbar(frame: &mut Frame<'_>, mut area: Rect, app: &App, mouse: &mut MouseTargets) {
    if area.is_empty() {
        return;
    }
    for (label, button, active, visible) in [
        ("[Graph]", Button::Graph, !app.mirrors.open, true),
        ("[Mirrors]", Button::Mirrors, app.mirrors.open, true),
        ("[Attach]", Button::Attach, false, !app.mirrors.open),
        (
            "[Disconnect]",
            Button::Disconnect,
            false,
            app.selected.is_some(),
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

fn draw_graph(frame: &mut Frame<'_>, browser: Rect, app: &App, mouse: &mut MouseTargets) {
    let [sessions, nodes, ports] = Layout::horizontal([
        Constraint::Percentage(30),
        Constraint::Percentage(40),
        Constraint::Percentage(30),
    ])
    .areas(browser);

    let graph = app.graph.snapshot();
    let session_rows = app.entries.iter().map(|entry| {
        ListItem::new(entry.record.as_ref().map_or_else(
            || entry.detail.clone(),
            |record| format!("{} · {}", record.label, record.session_id),
        ))
    });
    let node_rows = graph
        .nodes
        .iter()
        .map(|node| ListItem::new(node.name.as_str()));
    let active = |focus| {
        if app.focus == focus {
            Color::Cyan
        } else {
            Color::White
        }
    };
    for (area, rows, index, focus, name, target) in [
        (
            sessions,
            session_rows.collect::<Vec<_>>(),
            app.session_row,
            Focus::Sessions,
            "RTC sessions",
            MouseList::Sessions,
        ),
        (
            nodes,
            node_rows.collect::<Vec<_>>(),
            app.node_row,
            Focus::Graph,
            "Nodes",
            MouseList::Nodes,
        ),
    ] {
        let count = rows.len();
        let mut state = ListState::default().with_selected((count != 0).then_some(index));
        let block = Block::bordered()
            .title(name)
            .border_style(Style::new().fg(active(focus)));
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
