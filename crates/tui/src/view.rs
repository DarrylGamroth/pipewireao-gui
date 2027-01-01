mod transaction;

use std::borrow::Cow;

use pipewireao_gui::{
    profiling::ProfileView,
    rtc::{LoopIntent, RtcResult, SessionControl},
    workspace::{PanelTab, arrange::Template},
};
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Color, Style, Stylize},
    text::{Line, Span},
    widgets::{Block, Clear, List, ListItem, ListState, Paragraph},
};

use crate::{
    app::{App, ArtifactImportView, Edit, Page, value_text},
    mouse::{Button, List as MouseList, MouseTargets},
    settings::InputMode,
    workspace::{Panel, focused_panel, layout_panels, page_slice},
};

const MIN_PANEL_COLUMNS: u16 = 42;
const MIN_PANEL_ROWS: u16 = 12;

fn areas(area: Rect, app: &App) -> [Rect; 4] {
    Layout::vertical([
        Constraint::Length(header_rows(app)),
        Constraint::Length(1),
        Constraint::Fill(1),
        Constraint::Length(footer_rows(app)),
    ])
    .areas(area)
}

pub fn displayed_panels(area: Rect, app: &App) -> Vec<Panel> {
    let browser = app.workspace.regions(areas(area, app)[2])[1];
    let [content, _] = data_regions(browser, app);
    let panels = layout_panels(app);
    let (slots, _, _) = panel_grid(content, app);
    page_slice(&panels, focused_panel(app), slots).to_vec()
}

fn panel_grid(area: Rect, app: &App) -> (usize, usize, usize) {
    if app.workspace.maximized && !area.is_empty() && focused_panel(app).is_some() {
        return (1, 1, 1);
    }
    let columns = usize::from((area.width / MIN_PANEL_COLUMNS).max(1));
    let rows = usize::from((area.height / MIN_PANEL_ROWS).max(1));
    let slots = if area.is_empty() { 0 } else { columns * rows };
    let columns = app
        .workspace
        .arrangement
        .current
        .as_ref()
        .filter(|layout| layout.template != Template::Auto)
        .map_or(columns, |layout| {
            layout
                .template
                .columns(layout.panels.len())
                .min(columns)
                .max(1)
        });
    let capacity = if app
        .workspace
        .arrangement
        .current
        .as_ref()
        .is_some_and(|layout| layout.template == Template::MainAndSidebar)
        && columns >= 2
    {
        rows + 1
    } else {
        columns * rows
    };
    let slots = slots
        .min(capacity)
        .min(app.workspace.page_limit.unwrap_or(usize::MAX));
    (slots, columns, rows)
}

fn panel_rows(area: Rect, panels: usize, max_columns: usize, max_rows: usize) -> usize {
    let min_rows = panels.div_ceil(max_columns);
    // A terminal cell is roughly twice as tall as it is wide.
    let cell_aspect = 2.0;
    let distortion = |rows: usize| {
        let width = f64::from(area.width) * rows as f64 / panels as f64;
        let height = cell_aspect * f64::from(area.height) / rows as f64;
        width.max(height) / width.min(height)
    };
    (min_rows..=max_rows.min(panels))
        .min_by(|&left, &right| distortion(left).total_cmp(&distortion(right)))
        .expect("visible panels fit within grid limits")
}

fn data_regions(area: Rect, app: &App) -> [Rect; 2] {
    if !app.settings_open() || (app.workspace.maximized && !app.settings_focused()) {
        return [area, Rect::default()];
    }
    if app.page == Page::Mirrors {
        if area.width >= 76 {
            Layout::horizontal([Constraint::Fill(1), Constraint::Length(36)]).areas(area)
        } else {
            Layout::vertical([Constraint::Fill(1), Constraint::Fill(1)]).areas(area)
        }
    } else {
        settings_sidebar(area)
    }
}

fn header_rows(app: &App) -> u16 {
    4 + u16::from(!app.status.is_empty())
}

fn footer_rows(app: &App) -> u16 {
    let detail = match app.edit {
        Some(
            Edit::Checking { .. } | Edit::Artifact(_) | Edit::Property(_) | Edit::ExportLog(_),
        ) => false,
        Some(_) => true,
        None => app.target.is_some(),
    };
    1 + u16::from(detail)
}

pub fn draw(frame: &mut Frame<'_>, app: &mut App) -> MouseTargets {
    let mut mouse = MouseTargets::default();
    app.workspace.resize(frame.area().width);
    if app.connection_open {
        draw_connection(frame, app, &mut mouse);
        return mouse;
    }
    if let Some(picker) = &mut app.measurements.picker {
        let [choices, footer] =
            Layout::vertical([Constraint::Fill(1), Constraint::Length(1)]).areas(frame.area());
        if app.shortcut_help.is_some() {
            draw_shortcut_help(frame, choices, app);
        } else {
            picker.list.draw(frame, choices);
        }
        draw_footer(frame, footer, app);
        return mouse;
    }
    if app.workspace.arrangement.editing() {
        if app.shortcut_help.is_some() {
            let [help, footer] =
                Layout::vertical([Constraint::Fill(1), Constraint::Length(1)]).areas(frame.area());
            draw_shortcut_help(frame, help, app);
            draw_footer(frame, footer, app);
        } else {
            crate::arrange::draw(frame, app);
        }
        return mouse;
    }
    let [header, toolbar, body, footer] = areas(frame.area(), app);
    let [workspace, browser] = app.workspace.regions(body);

    let rtc = app.rtc.snapshot_ref();
    let session = app
        .selected
        .as_ref()
        .map_or("No session", |s| s.record.label.as_str());
    let state = rtc.session_status();
    let graph = app.graph.snapshot();
    let counts = match rtc.status {
        Some(RtcResult::Status {
            owned_nodes,
            owned_links,
            discarded_buffers,
            ..
        }) if rtc.connected && rtc.fresh_status => {
            format!(
                " · {owned_nodes} owned nodes · {owned_links} owned links · {discarded_buffers} discarded"
            )
        }
        _ => String::new(),
    };
    let mut status = vec![
        Line::raw(match app.standalone_remote() {
            Some(remote) => format!("Observing {remote} · read only"),
            None => format!("RTC {session} · {state}{counts}"),
        }),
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

    if app.shortcut_help.is_none() {
        draw_tiles(frame, browser, app, &mut mouse);
    }
    draw_toolbar(frame, toolbar, app, &mut mouse);
    if app.shortcut_help.is_none() && !workspace.is_empty() {
        let groups = crate::workspace::groups(app, app.workspace.checked());
        let active = focused_panel(app);
        mouse.workspace = workspace;
        mouse.workspace_search = app.workspace.draw(frame, workspace, &groups, active);
        let bar = Rect {
            y: mouse.workspace_search.y.saturating_add(1),
            ..mouse.workspace_search
        }
        .intersection(workspace);
        let mut left = bar.x;
        for (rect, label) in [
            (&mut mouse.workspace_add, "[+] Add"),
            (&mut mouse.workspace_arrange, "[A] Arrange"),
            (&mut mouse.workspace_save, "[S] Save"),
        ] {
            let width = label.len() as u16;
            if left + width > bar.right() || bar.is_empty() {
                break;
            }
            *rect = Rect::new(left, bar.y, width, 1);
            frame.render_widget(label.light_blue(), *rect);
            left += width + 1;
        }
    }

    if app.shortcut_help.is_some() {
        draw_shortcut_help(frame, body, app);
    }
    draw_footer(frame, footer, app);
    mouse
}

#[derive(Clone, Copy, Default)]
pub struct PanelStyle {
    focused: bool,
}

impl PanelStyle {
    pub fn block<'a>(self, title: impl Into<Cow<'a, str>>) -> Block<'a> {
        let mut title = Span::raw(title.into());
        if self.focused {
            title = title.reversed();
        }
        Block::bordered().title(Line::from(title))
    }

    pub fn data_block<'a>(self, title: impl Into<Cow<'a, str>>, stale: bool) -> Block<'a> {
        let block = self.block(title);
        if stale {
            block.title_top(
                Line::from(pipewireao_gui::view_panel::DATA_STALE)
                    .yellow()
                    .right_aligned(),
            )
        } else {
            block
        }
    }
}

#[test]
fn stale_panel_warning_is_yellow_and_keeps_the_title() {
    use ratatui::{buffer::Buffer, widgets::Widget};
    let area = Rect::new(0, 0, 40, 4);
    for stale in [true, false] {
        let mut buffer = Buffer::empty(area);
        PanelStyle::default()
            .data_block("Detector", stale)
            .render(area, &mut buffer);
        let cells = &buffer.content[..40];
        let row = cells.iter().map(|c| c.symbol()).collect::<String>();
        assert!(row.contains("Detector"));
        let warning = cells
            .iter()
            .filter(|c| c.fg == Color::Yellow)
            .map(|c| c.symbol())
            .collect::<String>();
        assert_eq!(warning, if stale { "Data stale" } else { "" });
    }
}

fn draw_tiles(frame: &mut Frame<'_>, area: Rect, app: &mut App, mouse: &mut MouseTargets) {
    let [content, sidebar] = data_regions(area, app);
    let (slots, max_columns, max_rows) = panel_grid(content, app);
    let layout = layout_panels(app);
    let panels = page_slice(&layout, focused_panel(app), slots).to_vec();
    app.workspace.record_layout(layout, slots);
    if !sidebar.is_empty() {
        let focused = app.settings_focused();
        mouse.settings = match app.page {
            Page::Sessions => app.draw_session_settings(frame, sidebar),
            Page::Mirrors => {
                let matches = app.graph_matches();
                let rtc = app.rtc.snapshot_ref();
                if let Some((settings, view, display)) = app.mirrors.settings_parts() {
                    settings.draw(frame, sidebar, view, rtc, matches, display)
                } else {
                    Rect::default()
                }
            }
            Page::Measurements => app.measurements.draw_settings(frame, sidebar),
            Page::Profiling(_) => app.draw_profile_settings(frame, sidebar),
            Page::Wfs => app.wfs.draw_settings(frame, sidebar),
            _ => unreachable!("data panel Settings"),
        };
        if focused && !sidebar.is_empty() {
            frame.buffer_mut().set_style(
                Rect {
                    height: 1,
                    ..sidebar
                },
                Style::new().fg(Color::Cyan),
            );
        }
    }
    if panels.is_empty() {
        let message = match app.page {
            Page::Mirrors if app.mirrors.has_panels() => "Open Workspace to show a mirror panel.",
            Page::Mirrors => "Open a view configuration with live DM panels using --view-config.",
            Page::Measurements if app.measurements.has_plots() => {
                "Open Workspace to show a measurement plot."
            }
            Page::Measurements => "No measurement plots configured.",
            Page::Empty => "Open Workspace to show a panel.",
            _ => "No WFS measurements configured.",
        };
        frame.render_widget(Line::raw(message), content);
        return;
    }
    let focused = focused_panel(app);
    let cells = if let Some(layout) = app
        .workspace
        .arrangement
        .current
        .as_ref()
        .filter(|layout| layout.template != Template::Auto)
    {
        crate::arrange::cells(content, panels.len(), layout.template)
    } else {
        let row_count = panel_rows(content, panels.len(), max_columns, max_rows);
        let rows = Layout::vertical(vec![Constraint::Fill(1); row_count]).split(content);
        let columns_per_row = panels.len() / row_count;
        let extra_panels = panels.len() % row_count;
        rows.iter()
            .enumerate()
            .flat_map(|(index, &row)| {
                Layout::horizontal(vec![
                    Constraint::Fill(1);
                    columns_per_row + usize::from(index < extra_panels)
                ])
                .split(row)
                .to_vec()
            })
            .collect()
    };
    for (&panel, cell) in panels.iter().zip(cells) {
        mouse.tiles.push((panel, cell));
        let style = PanelStyle {
            focused: Some(panel) == focused && !app.workspace.focused && !app.settings_focused(),
        };
        match panel {
            Panel::SatelliteSpots => {
                let block = style.block("Satellite spots");
                let inner = block.inner(cell);
                frame.render_widget(block, cell);
                app.satellite_spots
                    .get_or_insert_with(Default::default)
                    .draw(frame, inner);
            }
            Panel::Simulator(index) => draw_simulator(frame, cell, app, index, mouse, style),
            Panel::Session => draw_sessions(
                frame,
                cell,
                app,
                mouse,
                style.block(PanelTab::RtcSession.title(&[])),
            ),
            Panel::Transaction => transaction::draw(
                frame,
                cell,
                app,
                mouse,
                style.block(PanelTab::RtcTransaction.title(&[])),
            ),
            Panel::Profiling(view) => {
                let block = style.block(view.title());
                let area = block.inner(cell);
                frame.render_widget(block, cell);
                let graph = app.graph.snapshot();
                if graph
                    .profile
                    .as_ref()
                    .is_some_and(|p| view.available(p.mode))
                {
                    let (inspection, waterfall, graph) = app.profile_for(view);
                    waterfall.show(frame, area, graph, inspection, mouse);
                } else {
                    frame.render_widget(
                        Paragraph::new(vec![
                            Line::raw(format!("[P] {}", view.start_label())).cyan(),
                            Line::raw(view.description()),
                        ])
                        .wrap(ratatui::widgets::Wrap { trim: true }),
                        area,
                    );
                }
            }
            Panel::Graph => draw_graph(
                frame,
                cell,
                app,
                mouse,
                style.block(PanelTab::Graph.title(&[])),
            ),
            Panel::EventLog => crate::diagnostics::draw_event_log(
                frame,
                cell,
                &app.log,
                &mut app.log_scroll,
                match app.edit.as_ref() {
                    Some(Edit::ExportLog(path)) => Some(path),
                    _ => None,
                },
                mouse,
                style.block(PanelTab::EventLog.title(&[])),
            ),
            Panel::RequestHistory => app.history.draw(
                frame,
                cell,
                app.rtc.snapshot_ref(),
                mouse,
                style.block(PanelTab::RequestHistory.title(&[])),
            ),
            Panel::Mirror(index) => {
                let grid = crate::mirror_view::draw_panel(frame, cell, &app.mirrors, index, style);
                mouse.panels.push((index, cell, grid));
            }
            Panel::Chart(index) => app.measurements.draw_panel(frame, cell, index, style),
            Panel::Wfs(index) => {
                app.wfs
                    .draw_panel(frame, cell, index, app.graph.snapshot(), mouse, style)
            }
        }
    }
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

fn shortcuts(app: &App) -> Vec<(&'static str, &'static str)> {
    if let Some(picker) = &app.measurements.picker {
        let mut shortcuts = crate::settings::PICKER_SHORTCUTS.to_vec();
        if picker.parent.is_some()
            && let Some(esc) = shortcuts.iter_mut().find(|s| s.0 == "Esc")
        {
            esc.1 = "Back";
        }
        return shortcuts;
    }
    if app.workspace.arrangement.editing() {
        return app.workspace.arrangement.shortcuts();
    }
    let mut loop_hints;
    let hints: &[(&str, &str)] = match (app.edit.as_ref(), app.page) {
        (Some(Edit::Input(_)), _) => &[("Enter", "Stage"), ("Esc", "Cancel")],
        (Some(Edit::Property(_)), _) => &[("Enter", "Apply"), ("Esc", "Cancel")],
        (Some(Edit::TransactionTarget(_)), _) => {
            &[("↑↓", "Target"), ("Enter", "Select"), ("Esc", "Cancel")]
        }
        (Some(Edit::Artifact(picker)), _) => match picker.import_view() {
            Some(ArtifactImportView::Files(_)) => &[
                ("↑↓", "File or folder"),
                ("Enter", "Open"),
                ("←", "Parent directory"),
                ("p", "Enter path"),
                ("Esc", "Catalog"),
            ],
            Some(ArtifactImportView::Path(_)) => &[("Enter", "Open"), ("Esc", "Back")],
            Some(ArtifactImportView::Inspecting) => &[("Esc", "Back")],
            Some(ArtifactImportView::Hdu(..)) => {
                &[("↑↓", "HDU"), ("Enter", "Import"), ("Esc", "Back")]
            }
            None if picker.choosing_catalog() => &[
                ("↑↓", "Artifact"),
                ("Enter", "Prepare"),
                ("i", "Import FITS"),
                ("PgDn", "Next page"),
                ("Home", "First page"),
                ("Esc", "Cancel"),
            ],
            None => &[("Esc", "Cancel")],
        },
        (Some(Edit::ExportLog(_)), _) => &[("Enter", "Save"), ("Esc", "Cancel")],
        (Some(Edit::Confirm(_)), _) => &[("y", "Submit"), ("n", "Cancel")],
        (Some(Edit::Checking { .. }), _) => &[("Esc", "Cancel")],
        _ if app.confirming_release() => &[("Enter", "Release hold"), ("Esc", "Cancel")],
        _ if app.workspace.searching() => &[("Enter", "Use search"), ("Esc", "Cancel")],
        _ if app.workspace.focused => &[
            ("A", "Arrange"),
            ("Enter", "Open"),
            ("Esc", "Return"),
            ("Space", "Show/Hide"),
            ("F3", "Rename chart"),
            ("S", "Save workspace"),
            ("+", "Add"),
            ("- / Del", "Remove view"),
            ("/", "Search"),
            ("↑↓", "Panel"),
            ("←→", "Expand/Collapse"),
            ("h", "Hide"),
        ],
        _ if app.settings_input() == Some(InputMode::Choices)
            || matches!(app.edit, Some(Edit::TransactionGraph(_))) =>
        {
            crate::settings::PICKER_SHORTCUTS
        }
        _ if app.settings_input() == Some(InputMode::Search) => {
            &[("Enter", "Filter"), ("Esc", "Cancel")]
        }
        _ if app.settings_input() == Some(InputMode::Text) => {
            &[("Enter", "Apply"), ("Esc", "Cancel")]
        }
        _ if app.settings_focused() && app.page != Page::Mirrors => &[
            ("↑↓", "Setting"),
            ("←→", "Collapse/Expand"),
            ("Enter", "Edit"),
            ("/", "Search"),
            ("Esc", "Close"),
        ],
        (_, Page::Simulator(_)) => {
            loop_hints = vec![
                ("↑↓", "Scroll"),
                ("Home/End", "Summary/Details"),
                ("c", "Session"),
            ];
            loop_hints.extend(session_shortcuts(app));
            loop_hints.push(("q", "Quit"));
            &loop_hints
        }
        (_, Page::Sessions) => {
            loop_hints = vec![
                ("F4", "Connection"),
                ("i", "Request history"),
                ("s", "Settings"),
            ];
            if app.can_reconnect() {
                loop_hints.push(("C", "Reconnect"));
            }
            if app.loop_controls_available() && !app.correction_loops().is_empty() {
                loop_hints.push(("←→", "Loop"));
                loop_hints.extend(app.loop_actions(app.loop_row).filter_map(|action| {
                    let intent = action.intent.ok()?;
                    let label = if matches!(intent, LoopIntent::Release { .. }) {
                        "Select Release hold"
                    } else {
                        action.label
                    };
                    Some((App::loop_shortcut(&intent), label))
                }));
            }
            loop_hints.extend(session_shortcuts(app));
            if app.selected.is_some() {
                loop_hints.push(("d", "Disconnect"));
            }
            loop_hints.extend([("r", "Discover"), ("q", "Quit")]);
            &loop_hints
        }
        (_, Page::Transaction) => &[
            ("↑↓", "Row"),
            ("←→", "Graph"),
            ("t", "Select target"),
            ("Enter", "Edit/Toggle"),
            ("a", "Add proposal"),
            ("x", "Remove"),
            ("u", "Submit"),
            ("k", "Keep proposed"),
            ("Del", "Discard transaction"),
            ("s", "Reload values"),
            ("q", "Quit"),
        ],
        (_, Page::Mirrors) if app.settings_focused() => &[
            ("↑↓", "Setting"),
            ("←→", "Collapse/Expand"),
            ("Enter", "Edit"),
            ("/", "Search"),
            ("[ / ]", "Mirror panel"),
            ("Esc", "Close"),
        ],
        (_, Page::Mirrors) => &[
            ("←→", "Panel"),
            ("↑↓", "Actuator"),
            ("s", "Settings"),
            ("v", "Correction roles"),
            ("c", "Session"),
            ("q", "Quit"),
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
            ("←→", "Panel"),
            ("↑↓", "Subaperture"),
            ("s", "Settings"),
            ("q", "Quit"),
        ],
        (_, Page::Wfs) if app.wfs.has_map() => &[
            ("v", "Map"),
            ("←→", "Panel"),
            ("↑↓", "Row"),
            ("s", "Settings"),
            ("q", "Quit"),
        ],
        (_, Page::Wfs) => &[
            ("←→", "Panel"),
            ("↑↓", "Row"),
            ("s", "Settings"),
            ("t", "Measurements"),
            ("q", "Quit"),
        ],
        (_, Page::Profiling(view))
            if !app
                .graph
                .snapshot()
                .profile
                .as_ref()
                .is_some_and(|p| view.available(p.mode)) =>
        {
            &[("P", "Start profiling"), ("q", "Quit")]
        }
        (_, Page::Profiling(view)) => match view {
            ProfileView::Overview
                if app
                    .profile_panels
                    .get(&view)
                    .is_some_and(|(i, _)| i.selection.is_some()) =>
            {
                &[
                    ("[]", "Browse frames"),
                    ("Esc", "Clear frame"),
                    ("F", "Resume"),
                    ("↑↓", "Span"),
                    ("←→", "Fold"),
                    ("R", "Range"),
                    ("D", "Breakdown"),
                ]
            }
            ProfileView::Overview => &[
                ("F", "Freeze"),
                ("B", "Bin width"),
                ("R", "Range"),
                ("W", "Window"),
                ("N", "Source"),
                ("L", "Latency only"),
                ("P", "Stop profiling"),
            ],
            ProfileView::Percentiles => &[
                ("F", "Freeze"),
                ("N", "Source"),
                ("L", "Latency only"),
                ("P", "Stop profiling"),
            ],
            ProfileView::Histogram => &[
                ("F", "Freeze"),
                ("A", "Async"),
                ("W", "Window"),
                ("/", "Find"),
                ("L", "Latency only"),
                ("P", "Stop profiling"),
            ],
            ProfileView::Scheduling => &[
                ("F", "Freeze"),
                ("A", "Async"),
                ("L", "Latency only"),
                ("P", "Stop profiling"),
            ],
            ProfileView::Trace => &[
                ("F", "Freeze"),
                ("[]", "Trace type"),
                ("J", "Later stages"),
                ("Z", "Zoom selection"),
                ("N", "Source"),
                ("/", "Find"),
                ("L", "Latency only"),
                ("P", "Stop profiling"),
            ],
            ProfileView::Controller => &[
                ("F", "Freeze"),
                ("N", "Source"),
                ("/", "Find"),
                ("Z", "Zoom selection"),
                ("L", "Latency only"),
                ("P", "Stop profiling"),
            ],
        },
        (_, Page::Graph) => &[
            ("Enter", "Expand/collapse"),
            ("p", "Properties/wiring"),
            ("D", "Diagnostics"),
            ("PgUp/PgDn", "Scroll graph"),
            ("↑↓", "Node"),
            ("c", "Session"),
            ("m", "Mirrors"),
            ("s", "Status"),
            ("d", "Disconnect"),
            ("q", "Quit"),
        ],
        (_, Page::SatelliteSpots) => &[
            ("←/→", "History"),
            ("Space", "Pause"),
            ("o", "Open"),
            ("v", "Cutouts"),
            ("Esc", "Close"),
        ],
        (_, Page::EventLog) => &[
            ("↑↓", "Scroll"),
            ("PgUp/PgDn", "Page"),
            ("End", "Latest"),
            ("e", "Export log"),
            ("q", "Quit"),
        ],
        (_, Page::Empty) => &[("F2", "Workspace"), ("q", "Quit")],
        (_, Page::RequestHistory) => &[
            ("↑↓", "Request"),
            ("PgUp/PgDn", "Scroll details"),
            ("Esc", "Session"),
            ("q", "Quit"),
        ],
    };
    let panel_controls = focused_panel(app).filter(|_| {
        app.edit.is_none()
            && !app.workspace.focused
            && !app.editing_settings()
            && !app.confirming_release()
    });
    let add = panel_controls.map(|_| ("+", "Add"));
    let zoom = panel_controls
        .filter(|_| app.page == Page::Wfs && app.wfs.showing_detector() && !app.settings_focused());
    let maximize = panel_controls.map(|_| {
        (
            "z",
            if app.workspace.maximized {
                "Restore"
            } else {
                "Maximize"
            },
        )
    });
    let pages = app
        .workspace
        .pages(focused_panel(app))
        .filter(|_| !app.workspace.searching() && !app.editing_settings() && app.edit.is_none())
        .map(|_| ("< / >", "Previous/next page"));
    add.into_iter()
        .chain(zoom.map(|_| ("=/-", "Zoom")))
        .chain(zoom.map(|_| ("0", "Fit")))
        .chain(
            panel_controls
                .filter(|_| matches!(app.page, Page::Profiling(_)) && app.has_panel_settings())
                .map(|_| ("s", "Settings")),
        )
        .chain(
            panel_controls
                .filter(|_| matches!(app.page, Page::Profiling(view) if view != ProfileView::Trace))
                .map(|_| ("T", "Waterfall")),
        )
        .chain(hints.iter().copied())
        .chain(maximize)
        .chain(pages)
        .collect()
}

fn draw_shortcut_help(frame: &mut Frame<'_>, area: Rect, app: &mut App) {
    frame.render_widget(Clear, area);
    let mut commands = vec![("Ctrl+C", "Quit")];
    let arranging = &app.workspace.arrangement;
    let settings_input = app.settings_input();
    let typing = arranging.naming()
        || !arranging.editing()
            && (app.workspace.searching()
                || matches!(settings_input, Some(InputMode::Search | InputMode::Text))
                || matches!(
                    app.edit,
                    Some(Edit::Input(_) | Edit::Property(_) | Edit::ExportLog(_))
                )
                || matches!(&app.edit, Some(Edit::Artifact(picker)) if matches!(picker.import_view(), Some(ArtifactImportView::Path(_)))));
    if typing {
        commands.extend([
            ("←→ / Home / End", "Move the cursor"),
            ("Backspace / Delete", "Erase text"),
        ]);
    } else if app.measurements.picker.is_some()
        || arranging.picker.is_some()
        || settings_input == Some(InputMode::Choices)
        || matches!(app.edit, Some(Edit::TransactionGraph(_)))
    {
        commands.extend([
            ("←→", "Move the filter cursor"),
            ("Backspace / Delete", "Erase text"),
        ]);
    } else if app.edit.is_none() && settings_input.is_none() && !arranging.editing() {
        commands.extend([
            ("Tab / Shift+Tab", "Move focus forward or backward"),
            ("F2", "Focus Workspace or return to the panel"),
            ("F4", "Connection"),
            ("F5", "Cycle panels per page"),
            ("F8", "Satellite spots"),
            ("h", "Show or hide Workspace"),
        ]);
    }
    if !typing && settings_input.is_none() && !arranging.editing() {
        match app.page {
            Page::Profiling(view) => {
                commands.push(("", view.description()));
                match view {
                    ProfileView::Overview => commands.extend([
                        ("Arrows", "Select a latency cell"),
                        ("R / Esc", "Start or end a range / clear"),
                        ("V", "Switch between compared measurements"),
                        ("Enter", "Show a traced frame below the heatmaps"),
                        ("[ / ]", "Browse frames in the selected cell"),
                        ("Esc / F", "Clear the frame / resume live timing"),
                    ]),
                    ProfileView::Percentiles => {
                        commands.push(("s", "Set each trace, window and color"))
                    }
                    ProfileView::Trace | ProfileView::Controller => commands.extend([
                        ("← / →", "Fold or expand a branch"),
                        (", / .", "Move crosshair earlier or later"),
                        ("R", "Start or end a range. Drag also works"),
                        ("D", "Toggle the table below the waterfall"),
                        ("PgUp / PgDn", "Scroll the range breakdown"),
                        ("Enter / Esc", "Zoom to range or clear it"),
                        ("Backspace / 0", "Parent zoom or full trace"),
                        if view == ProfileView::Trace {
                            ("[ / ]", "Browse pinned frames")
                        } else {
                            ("", "GPU offsets are relative to each replay start.")
                        },
                        ("F", "Freeze or resume live frames"),
                    ]),
                    ProfileView::Scheduling => commands.push((
                        "",
                        "Wait spans signal to start. Work spans start to finish.",
                    )),
                    ProfileView::Histogram => commands.push((
                        "",
                        "Height shows sample share. The time scale is logarithmic.",
                    )),
                }
            }
            Page::Graph => commands.push((
                "",
                "Expand a controller to inspect its stages. Use p for node properties.",
            )),
            _ => {}
        }
    }
    commands.push(("", "Current controls"));
    let items = commands
        .into_iter()
        .chain(shortcuts(app))
        .map(|(key, label)| {
            ListItem::new(if key.is_empty() {
                Line::from(label.bold())
            } else {
                Line::from(vec![
                    Span::raw(format!("[{key}]")).cyan(),
                    Span::raw(format!("  {label}")),
                ])
            })
        })
        .collect::<Vec<_>>();
    let row = app
        .shortcut_help
        .unwrap_or_default()
        .min(items.len().saturating_sub(1));
    app.shortcut_help = Some(row);
    let mut state = ListState::default().with_selected(Some(row));
    frame.render_stateful_widget(
        List::new(items)
            .block(Block::bordered().title("Keyboard shortcuts"))
            .highlight_style(Style::new().reversed()),
        area,
        &mut state,
    );
}

pub(crate) fn draw_footer(frame: &mut Frame<'_>, footer: Rect, app: &App) {
    if app.shortcut_help.is_some() {
        frame.render_widget(
            shortcut_line(
                &[
                    ("Esc/F1", "Close"),
                    ("↑↓", "Scroll"),
                    ("Home/End", "First/Last"),
                ],
                footer.width,
            ),
            footer,
        );
        return;
    }
    let mut hints = vec![("F1", "Shortcuts")];
    hints.extend(shortcuts(app));
    let detail = match &app.edit {
        Some(Edit::Input(_)) => None,
        Some(Edit::Confirm(submission)) => {
            submission.drafts.changes().next().map(|(_, base, value)| {
                Line::raw(format!("{} → {}", base.value_text(), value_text(value)))
            })
        }
        Some(
            Edit::Checking { .. }
            | Edit::Artifact(_)
            | Edit::TransactionGraph(_)
            | Edit::TransactionTarget(_)
            | Edit::Property(_)
            | Edit::ExportLog(_),
        ) => None,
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
    let lines: Vec<_> = std::iter::once(shortcut_line(&hints, footer.width))
        .chain(detail)
        .collect();
    frame.render_widget(Paragraph::new(lines), footer);
    if let Some(Edit::Input(text)) = &app.edit {
        text.draw(
            frame,
            Rect::new(
                footer.x,
                footer.y.saturating_add(1),
                footer.width,
                footer.height.saturating_sub(1),
            ),
            "Value  ",
            Style::new(),
        );
    }
}

fn draw_toolbar(frame: &mut Frame<'_>, mut area: Rect, app: &App, mouse: &mut MouseTargets) {
    if area.is_empty() {
        return;
    }
    let detector = app.page == Page::Wfs && app.wfs.showing_detector();
    let available = app.edit.is_none() && !app.editing_settings() && !app.workspace.searching();
    let page_size = app.workspace.page_limit.map_or_else(
        || "[Per page: Auto]".to_owned(),
        |n| format!("[Per page: {n}]"),
    );
    let pages = app
        .workspace
        .pages(focused_panel(app))
        .filter(|_| app.edit.is_none() && !app.editing_settings() && !app.workspace.searching());
    for (label, button, active, visible) in [
        (
            "[Workspace]",
            Button::Workspace,
            app.workspace.visible(),
            true,
        ),
        ("[Connection…]", Button::Connection, false, available),
        (
            if app.workspace.maximized {
                "[Restore]"
            } else {
                "[Maximize]"
            },
            Button::Maximize,
            app.workspace.maximized,
            (app.workspace.maximized || focused_panel(app).is_some())
                && app.edit.is_none()
                && !app.editing_settings(),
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
            "[Zoom +]",
            Button::Zoom(crossterm::event::KeyCode::Char('=')),
            false,
            detector,
        ),
        (
            "[Zoom -]",
            Button::Zoom(crossterm::event::KeyCode::Char('-')),
            false,
            detector,
        ),
        (
            "[Fit]",
            Button::Zoom(crossterm::event::KeyCode::Char('0')),
            false,
            detector,
        ),
        (
            "[Request history]",
            Button::RequestHistory,
            false,
            app.page == Page::Sessions,
        ),
        (
            "[Session]",
            Button::Sessions,
            false,
            app.page == Page::RequestHistory,
        ),
        (
            "[Export log…]",
            Button::ExportLog,
            false,
            app.page == Page::EventLog && app.log.entries().len() != 0 && app.edit.is_none(),
        ),
        (
            "[Correction roles]",
            Button::CorrectionRoles,
            app.mirrors.show_correction_roles(),
            app.page == Page::Mirrors && app.mirrors.has_panels(),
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
            page_size.as_str(),
            Button::PageSize,
            false,
            available && !app.workspace.maximized,
        ),
    ] {
        if !visible {
            continue;
        }
        let width = label.chars().count() as u16;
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
        let workspace = matches!(button, Button::Workspace);
        mouse.buttons.push((bounds, button));
        let used = width.saturating_add(1).min(area.width);
        area.x += used;
        area.width -= used;
        if workspace && let Some((index, total)) = pages {
            let mut text = format!("[<] Page {}/{total} [>]", index + 1);
            if text.len() > usize::from(area.width) {
                text = format!("[<]{}/{total}[>]", index + 1);
            }
            let width = text.len() as u16;
            if width <= area.width {
                frame.render_widget(Line::raw(text), Rect::new(area.x, area.y, width, 1));
                mouse
                    .buttons
                    .push((Rect::new(area.x, area.y, 3, 1), Button::Page(false)));
                mouse.buttons.push((
                    Rect::new(area.x + width - 3, area.y, 3, 1),
                    Button::Page(true),
                ));
                let used = (width + 1).min(area.width);
                area.x += used;
                area.width -= used;
            }
        }
    }
}

fn session_shortcuts(app: &App) -> impl Iterator<Item = (&'static str, &'static str)> {
    SessionControl::ALL
        .into_iter()
        .filter(|&control| app.session_control_available(control))
        .map(|control| (App::session_shortcut(control), control.label()))
}

fn draw_session_controls(
    frame: &mut Frame<'_>,
    controls: Rect,
    mouse: &mut MouseTargets,
    app: &App,
    page: Page,
) {
    draw_actions(
        frame,
        controls,
        mouse,
        SessionControl::ALL.map(|control| {
            (
                control.label(),
                Button::Session(control),
                app.session_control_available_on(page, control),
            )
        }),
    );
}

fn draw_simulator(
    frame: &mut Frame<'_>,
    area: Rect,
    app: &mut App,
    index: usize,
    mouse: &mut MouseTargets,
    style: PanelStyle,
) {
    use pipewireao_gui::view_panel::SimulatorSummary;
    let view = &app.simulators[index];
    let Some(summary) = view.simulator_summary(app.graph.snapshot()) else {
        return;
    };
    let block = style.block(view.title());
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let [title, controls, body] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Fill(1),
    ])
    .areas(inner);
    frame.render_widget("RTC session".bold(), title);
    draw_session_controls(frame, controls, mouse, app, Page::Simulator(index));
    let width = usize::from(body.width);
    let mut lines = vec![Line::from(summary.status.bold())];
    lines.extend(crate::settings::wrapped_lines(
        SimulatorSummary::NOTE.into(),
        width,
    ));
    for (label, value) in summary.rows {
        lines.extend(crate::settings::setting_text(label.into(), value, width, true).lines);
    }
    for (heading, fields) in [
        ("Source diagnostics", summary.details),
        ("Configuration", summary.configuration),
    ] {
        if !fields.is_empty() {
            lines.push(Line::from(heading.bold()));
            for (label, value) in fields {
                lines.extend(crate::settings::setting_text(label, value, width, false).lines);
            }
        }
    }
    let scroll = if app.page == Page::Simulator(index) {
        let max = lines.len().saturating_sub(body.height as usize);
        app.simulator_scroll = app.simulator_scroll.min(max as u16);
        app.simulator_scroll
    } else {
        0
    };
    let paragraph = Paragraph::new(lines);
    frame.render_widget(paragraph.scroll((scroll, 0)), body);
}

fn draw_sessions(
    frame: &mut Frame<'_>,
    area: Rect,
    app: &App,
    mouse: &mut MouseTargets,
    block: Block<'_>,
) {
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let area = inner;
    let loop_count = app.correction_loops().len();
    let loop_row_height = if area.width < 64 { 2 } else { 1 };
    let loop_height = if loop_count == 0 {
        0
    } else {
        let desired =
            (loop_count * usize::from(loop_row_height) + 2).min(usize::from(area.height) / 2);
        (desired as u16)
            .max(loop_row_height)
            .min(area.height.saturating_sub(2))
    };
    // Keep the session identity and loop actions visible in short tiles.
    let summary_height = u16::from(area.height > loop_height + 2);
    let [summary, controls, loops, status] = Layout::vertical([
        Constraint::Length(summary_height),
        Constraint::Length(1),
        Constraint::Length(loop_height),
        Constraint::Fill(1),
    ])
    .areas(area);
    let rtc = app.rtc.snapshot_ref();
    frame.render_widget(Line::from(rtc.session_status()).bold(), summary);
    draw_session_controls(frame, controls, mouse, app, Page::Sessions);
    if !loops.is_empty() {
        draw_loops(frame, loops, loop_row_height, app, mouse);
    }
    let mut lines = Vec::new();
    for (key, value) in rtc.session_rows() {
        lines.extend(
            crate::settings::setting_text(key.into(), value, usize::from(status.width), false)
                .lines,
        );
    }
    frame.render_widget(Paragraph::new(lines), status);
}

fn draw_connection(frame: &mut Frame<'_>, app: &App, mouse: &mut MouseTargets) {
    let [toolbar, sessions, status, hints] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Fill(1),
        Constraint::Length(1),
        Constraint::Length(1),
    ])
    .areas(frame.area());
    draw_actions(
        frame,
        toolbar,
        mouse,
        [
            ("Close", Button::Connection, true),
            (
                "Attach",
                Button::Attach,
                app.entries
                    .get(app.session_row)
                    .is_some_and(|entry| entry.record.is_some()),
            ),
            ("Discover", Button::Discover, true),
            ("Reconnect", Button::Reconnect, app.can_reconnect()),
            ("Disconnect", Button::Disconnect, app.selected.is_some()),
        ],
    );
    frame.render_widget(Line::from(app.status.as_str()), status);
    frame.render_widget(Line::from("[Esc] Close  [↑↓] Session  [Enter] Attach  [r] Discover  [C] Reconnect  [d] Disconnect"), hints);
    let rows = app
        .entries
        .iter()
        .map(|entry| {
            let verification = if entry.record.is_some()
                && entry.record.as_ref() == app.verifying_session.as_ref()
            {
                "Checking…"
            } else {
                entry.verification.label()
            };
            let detail = entry.detail.replace(['\r', '\n'], " ");
            ListItem::new(match (&entry.record, detail.is_empty()) {
                (Some(record), true) => {
                    format!("{verification} · {} · {}", record.label, record.session_id)
                }
                (Some(record), false) => format!("{verification} · {} · {detail}", record.label),
                (None, _) => format!("{verification} · {detail}"),
            })
        })
        .collect();
    draw_list(
        frame,
        sessions,
        "Connection · RTC sessions",
        rows,
        app.session_row,
        MouseList::Sessions,
        mouse,
    );
}

fn draw_actions(
    frame: &mut Frame<'_>,
    area: Rect,
    mouse: &mut MouseTargets,
    actions: impl IntoIterator<Item = (&'static str, Button, bool)>,
) {
    draw_buttons(
        frame,
        area,
        mouse,
        actions
            .into_iter()
            .map(|(label, button, enabled)| (label, enabled.then_some(button))),
    );
}

fn draw_buttons(
    frame: &mut Frame<'_>,
    mut area: Rect,
    mouse: &mut MouseTargets,
    actions: impl IntoIterator<Item = (&'static str, Option<Button>)>,
) {
    if area.is_empty() {
        return;
    }
    for (label, action) in actions {
        let width = label.len() as u16 + 2;
        if width > area.width {
            break;
        }
        let bounds = Rect::new(area.x, area.y, width, 1);
        let text = Span::raw(format!("[{label}]"));
        frame.render_widget(
            Line::from(if action.is_some() {
                text.cyan()
            } else {
                text.dim()
            }),
            bounds,
        );
        if let Some(action) = action {
            mouse.buttons.push((bounds, action));
        }
        let used = (width + 1).min(area.width);
        area.x += used;
        area.width -= used;
    }
}

fn draw_loops(
    frame: &mut Frame<'_>,
    area: Rect,
    row_height: u16,
    app: &App,
    mouse: &mut MouseTargets,
) {
    let inner = if area.height >= row_height + 2 {
        let block = Block::bordered().title("Loop controls");
        let inner = block.inner(area);
        frame.render_widget(block, area);
        inner
    } else {
        area
    };
    let visible = usize::from((inner.height / row_height).max(1));
    let first = (app.loop_row + 1).saturating_sub(visible);
    let pending = app.pending_loop_change();
    for (index, binding) in app
        .correction_loops()
        .iter()
        .enumerate()
        .skip(first)
        .take(visible)
    {
        let y = inner.y + (index - first) as u16 * row_height;
        let row = Rect::new(inner.x, y, inner.width, 1);
        let requested = pending
            .filter(|(graph, property, _)| *graph == binding.graph && *property == binding.property)
            .map(|(_, _, closed)| closed);
        let mut actions: Vec<_> = app.loop_actions(index).collect();
        if let (Some(closed), Some(primary)) = (requested, actions.first_mut()) {
            primary.label = if closed { "Close" } else { "Open" };
        }
        let action_width = actions
            .iter()
            .map(|action| action.label.len() as u16 + 3)
            .sum::<u16>()
            .saturating_sub(1)
            .min(row.width);
        let stack = row_height == 2;
        let title_width = if stack {
            row.width
        } else {
            row.width - action_width
        };
        let state_label = match requested {
            Some(true) => "Closing…",
            Some(false) => "Opening…",
            None => match app.loop_closed(index) {
                Some(true) => "Closed",
                Some(false) => "Open",
                None => "Unknown",
            },
        };
        let state = Span::raw(format!(" · {state_label} "));
        let state_width = (state.width() as u16).min(title_width);
        let title = Span::raw(binding.title.as_str());
        let label_capacity = title_width - state_width;
        let label_width = (title.width() as u16).min(if stack {
            label_capacity
        } else {
            label_capacity.min(22)
        });
        let title = if app.loop_row == index {
            title.reversed()
        } else {
            title
        };
        frame.render_widget(Line::from(title), Rect::new(row.x, row.y, label_width, 1));
        frame.render_widget(
            Line::from(state),
            Rect::new(row.x + label_width, row.y, state_width, 1),
        );

        let detail_start = row.x + label_width + state_width;
        let (buttons, detail) = if stack {
            let y = row.y + 1;
            let height = u16::from(y < inner.bottom());
            let used = (action_width + 1).min(row.width);
            (
                Rect::new(row.right() - action_width, y, action_width, height),
                Rect::new(row.x, y, row.width - used, height),
            )
        } else {
            (
                Rect::new(row.x + title_width, row.y, action_width, 1),
                Rect::new(detail_start, row.y, row.x + title_width - detail_start, 1),
            )
        };
        if let Some(message) = app.loop_detail(index).map(|(label, _)| label).or_else(|| {
            actions
                .iter()
                .find_map(|action| action.intent.as_ref().err())
                .map(String::as_str)
                .filter(|_| pending.is_none())
        }) {
            frame.render_widget(Line::from(Span::raw(message).dim()), detail);
        }
        let enabled = app.session_loop_buttons_enabled();
        draw_buttons(
            frame,
            buttons,
            mouse,
            actions.into_iter().map(|action| {
                let button = action
                    .intent
                    .ok()
                    .filter(|_| enabled)
                    .map(|intent| Button::Loop(index, intent));
                (action.label, button)
            }),
        );
    }
}

fn draw_graph(
    frame: &mut Frame<'_>,
    area: Rect,
    app: &mut App,
    mouse: &mut MouseTargets,
    block: Block<'_>,
) {
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let graph = app.graph.snapshot();
    let area = inner;
    let area = if let Some((title, rows)) = app.expanded_graph() {
        let [top, detail] =
            Layout::vertical([Constraint::Percentage(35), Constraint::Percentage(65)]).areas(area);
        let offset = app.graph_scroll.min(
            rows.len()
                .saturating_sub(detail.height.saturating_sub(2) as usize),
        );
        frame.render_widget(
            List::new(rows.iter().skip(offset).map(|s| ListItem::new(s.as_str())))
                .block(Block::bordered().title(title)),
            detail,
        );
        top
    } else {
        area
    };
    let [nodes, ports] =
        Layout::horizontal([Constraint::Percentage(65), Constraint::Percentage(35)]).areas(area);
    let rows = graph
        .nodes
        .iter()
        .map(|node| match app.filter_graphs.view(node) {
            Some(info) => ListItem::new(format!(
                "[{}] {}",
                if info.expanded { "−" } else { "+" },
                node.name
            )),
            None => ListItem::new(node.name.as_str()),
        })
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
    let block = if matches!(target, MouseList::Sessions) && area.height < 3 {
        Block::default()
    } else {
        Block::bordered()
            .title(title)
            .border_style(Style::new().fg(Color::Cyan))
    };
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

pub(crate) fn pad_sign(mut number: String) -> String {
    if !number.starts_with(['-', '+']) {
        number.insert(0, ' ');
    }
    number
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

#[derive(Clone, Copy, Default, PartialEq)]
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

    pub fn choices(self) -> impl Iterator<Item = (Self, String, bool)> {
        [Self::Fit, Self::Compact]
            .into_iter()
            .map(move |scale| (scale, scale.label().into(), scale == self))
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
