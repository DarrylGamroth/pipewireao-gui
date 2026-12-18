use super::*;

use crate::{
    measurements::tests::measurements,
    mirrors::tests::shape_fixture,
    mouse::{Button, MouseTargets},
    wfs::tests::views,
};
use crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::{Terminal, backend::TestBackend, style::Modifier};

fn app() -> App {
    let mut app = App::new(None, None);
    app.mirrors = shape_fixture().0;
    app.measurements = measurements();
    app.wfs.configure(Some(&views()));
    app
}

fn draw(app: &mut App, terminal: &mut Terminal<TestBackend>) -> (Vec<String>, MouseTargets) {
    let mut mouse = MouseTargets::default();
    let frame = terminal
        .draw(|frame| mouse = crate::view::draw(frame, app))
        .unwrap();
    let rows = frame
        .buffer
        .content
        .chunks(frame.area.width.into())
        .map(|row| row.iter().map(|cell| cell.symbol()).collect())
        .collect();
    (rows, mouse)
}

#[test]
fn maximize_keeps_the_grid_and_uses_the_same_panels_for_polling() {
    let mut app = app();
    let mut terminal = Terminal::new(TestBackend::new(175, 57)).unwrap();
    apply(&mut app, Action::Reveal(Panel::Session));
    app.key(KeyCode::Char('w'));
    app.key(KeyCode::Char('s'));
    let (_, before) = draw(&mut app, &mut terminal);
    assert!(before.tiles.len() > 1 && !before.settings.is_empty());
    app.key(KeyCode::Char('z'));
    let (rows, zoom) = draw(&mut app, &mut terminal);
    assert!(rows[4].contains("[Restore]") || rows[5].contains("[Restore]"));
    assert!(zoom.workspace.is_empty() && zoom.settings.is_empty());
    assert_eq!(zoom.tiles.len(), 1);
    assert_eq!(zoom.tiles[0].0, Panel::Wfs(0));
    assert_eq!(zoom.tiles[0].1.width, 175);
    assert_eq!(
        crate::view::displayed_panels(Rect::new(0, 0, 175, 57), &app),
        [Panel::Wfs(0)]
    );
    let (zoom_button, _) = zoom
        .buttons
        .iter()
        .find(|(_, button)| matches!(button, Button::Zoom(KeyCode::Char('='))))
        .unwrap();
    assert!(zoom.handle(
        &mut app,
        MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: zoom_button.x,
            row: zoom_button.y,
            modifiers: KeyModifiers::empty(),
        }
    ));
    app.key(KeyCode::Char('0'));
    let (button, _) = zoom
        .buttons
        .iter()
        .find(|(_, b)| matches!(b, Button::Maximize))
        .unwrap();
    assert!(zoom.handle(
        &mut app,
        MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: button.x,
            row: button.y,
            modifiers: KeyModifiers::empty(),
        }
    ));
    assert_eq!(draw(&mut app, &mut terminal).1.tiles, before.tiles);
    assert!(app.workspace.checked().contains(&Panel::Session));
    assert_eq!(focused_panel(&app), Some(Panel::Wfs(0)));
    app.key(KeyCode::Char('z'));
    app.key(KeyCode::Esc);
    assert!(!app.workspace.maximized);
    assert!(app.settings_open());
    app.key(KeyCode::Char('s'));
    app.key(KeyCode::Char('/'));
    app.key(KeyCode::Char('z'));
    assert!(!app.workspace.maximized);
}

#[test]
fn hiding_an_arranged_chart_keeps_only_the_other_tiles_even_without_a_sidebar() {
    use pipewireao_gui::workspace::arrange::{Layout, Template};
    for width in [50, 170] {
        let mut app = app();
        let mut terminal = Terminal::new(TestBackend::new(width, 45)).unwrap();
        app.key(KeyCode::F(2));
        draw(&mut app, &mut terminal);
        assert!(app.workspace.visible());
        app.workspace.arrangement.current = Some(Layout {
            template: Template::Auto,
            panels: vec![
                LayoutPanel::Tab(PanelTab::View("closed".into())),
                LayoutPanel::Tab(PanelTab::Graph),
            ],
        });
        app.key(KeyCode::Char('A'));
        assert!(app.workspace.arrangement.editing());
        app.key(KeyCode::Enter);
        let (_, mouse) = draw(&mut app, &mut terminal);
        assert_eq!(app.workspace.visible(), width == 170);
        assert_eq!(focused_panel(&app), Some(Panel::Chart(2)));
        assert!(mouse.tiles.iter().any(|tile| tile.0 == Panel::Chart(2)));
        app.key(KeyCode::Enter);
        let (_, mouse) = draw(&mut app, &mut terminal);
        assert_eq!(focused_panel(&app), Some(Panel::Graph));
        assert_eq!(
            mouse.tiles.iter().map(|tile| tile.0).collect::<Vec<_>>(),
            [Panel::Graph]
        );
        assert!(!app.measurements.panel_open(2));
        assert_eq!(
            app.workspace.arrangement.current.as_ref().unwrap().panels,
            [LayoutPanel::Tab(PanelTab::Graph)]
        );
    }
}

#[test]
fn short_arrange_previews_keep_each_selected_panel_and_source_identifiable() {
    use pipewireao_gui::workspace::arrange::{Layout, Template};
    for (width, height, count) in [(80, 24, 6), (80, 24, 11), (54, 17, 11), (120, 24, 11)] {
        let mut app = app();
        let catalog = layout_catalog(&app);
        let slots = &catalog[..count];
        app.workspace.arrangement.current = Some(Layout {
            template: Template::TwoColumns,
            panels: slots.iter().map(|(id, _, _)| id.clone()).collect(),
        });
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        crate::arrange::begin(&mut app);
        draw(&mut app, &mut terminal);
        app.key(KeyCode::Char(' '));
        for (index, (_, _, title)) in slots.iter().enumerate() {
            let (rows, _) = draw(&mut app, &mut terminal);
            let preview = &rows[3..rows.len() - 8];
            let selected = preview
                .iter()
                .find(|row| row.contains('▶'))
                .expect("selected slot");
            assert!(
                selected.contains(title),
                "{index} {title} missing from {selected}"
            );
            assert!(
                rows.iter()
                    .any(|row| row.contains(&format!("1 [source] {}", slots[0].2))),
                "picked panel disappeared at slot {index}"
            );
            if height == 24 {
                assert!(
                    slots
                        .iter()
                        .all(|(_, _, title)| preview.iter().any(|row| row.contains(title)))
                );
            }
            if index + 1 < count {
                app.key(KeyCode::Down);
            }
        }
        app.key(KeyCode::Char(' '));
        app.key(KeyCode::Enter);
        let arranged = &app.workspace.arrangement.current.as_ref().unwrap().panels;
        assert_eq!(arranged[0], slots[count - 1].0);
        assert_eq!(arranged[count - 1], slots[0].0);
    }
}

fn search(app: &mut App, query: &str) {
    app.key(KeyCode::Char('/'));
    for _ in 0..30 {
        app.key(KeyCode::Backspace);
    }
    for character in query.chars() {
        app.key(KeyCode::Char(character));
    }
    app.key(KeyCode::Enter);
}

#[test]
fn choosing_one_chart_does_not_reveal_other_startup_charts() {
    for action in [
        Action::Reveal(Panel::Chart(0)),
        Action::SetVisibility(Panel::Chart(0), true),
    ] {
        let mut app = app();
        assert!(app.measurements.panel_open(0) && app.measurements.panel_open(1));
        assert_eq!(layout_panels(&app), [Panel::Session]);
        apply(&mut app, action);
        assert_eq!(layout_panels(&app), [Panel::Session, Panel::Chart(0)]);
        apply(&mut app, Action::Reveal(Panel::Chart(1)));
        assert_eq!(
            layout_panels(&app),
            [Panel::Session, Panel::Chart(0), Panel::Chart(1)]
        );
        apply(&mut app, Action::SetVisibility(Panel::Chart(1), false));
        assert_eq!(layout_panels(&app), [Panel::Session, Panel::Chart(0)]);
    }
}

#[test]
fn keyboard_finds_bindings_and_toggles_the_selected_chart() {
    let mut app = app();
    let mut terminal = Terminal::new(TestBackend::new(130, 42)).unwrap();
    let (rows, _) = draw(&mut app, &mut terminal);
    for label in [
        "Workspace",
        "Charts",
        "Wavefront RMS",
        "SHWFS",
        "Deformable mirrors",
        "Shape control",
        "Event log",
    ] {
        assert!(rows.iter().any(|row| row.contains(label)), "{label}");
    }
    app.key(KeyCode::F(2));
    search(&mut app, "hidden measurements");
    let (rows, _) = draw(&mut app, &mut terminal);
    assert!(
        rows.iter()
            .any(|row| row.contains("Hidden on start") && row.contains("[ ]"))
    );
    assert!(!rows.iter().any(|row| row.contains("Wavefront RMS")));
    app.key(KeyCode::Enter);
    assert!(app.page == Page::Measurements && app.measurements.panel_open(2));
    assert!(!app.workspace.focused);
    app.key(KeyCode::F(2));
    draw(&mut app, &mut terminal);
    app.key(KeyCode::Char(' '));
    assert!(!app.measurements.panel_open(2));
    assert!(app.measurements.panel_open(0));
    draw(&mut app, &mut terminal);
    app.key(KeyCode::Char(' '));
    assert!(app.measurements.panel_open(2));
    assert!(app.workspace.focused);

    search(&mut app, "no-panel");
    assert!(
        draw(&mut app, &mut terminal)
            .0
            .iter()
            .any(|row| row.contains("No matching panels"))
    );
    search(&mut app, "event log");
    draw(&mut app, &mut terminal);
    app.key(KeyCode::Enter);
    assert!(app.page == Page::EventLog);
}

#[test]
fn compact_workspace_can_open_wfs_without_moving_the_content() {
    let mut app = app();
    let mut terminal = Terminal::new(TestBackend::new(76, 27)).unwrap();
    for visible in [false, true] {
        let (rows, mouse) = draw(&mut app, &mut terminal);
        let (button, _) = mouse
            .buttons
            .iter()
            .find(|(_, button)| matches!(button, Button::Workspace))
            .unwrap();
        assert!(rows[usize::from(button.y)].starts_with("[Workspace]"));
        assert_eq!(!mouse.workspace.is_empty(), visible);
        let style = terminal.backend().buffer()[(button.x, button.y)].modifier;
        assert_eq!(style.contains(Modifier::REVERSED), visible);
        if !visible {
            app.key(KeyCode::Char('h'));
        }
    }
    let (rows, mouse) = draw(&mut app, &mut terminal);
    assert_eq!(mouse.workspace.width, 76);
    assert!(rows.last().unwrap().contains("[Enter] Open  [Esc] Return"));
    let click = |position: Position| MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: position.x,
        row: position.y,
        modifiers: KeyModifiers::empty(),
    };
    assert!(mouse.handle(&mut app, click(mouse.workspace_search.as_position())));
    assert!(app.workspace.searching());
    for character in "SHWFS".chars() {
        app.key(KeyCode::Char(character));
    }
    app.key(KeyCode::Enter);
    let (rows, mouse) = draw(&mut app, &mut terminal);
    let (row, column) = rows
        .iter()
        .enumerate()
        .find_map(|(row, line)| {
            let column = line.find("   SHWFS")? + 3;
            line.starts_with('│')
                .then(|| (row as u16, line[..column].chars().count() as u16))
        })
        .unwrap();
    assert!(mouse.handle(&mut app, click(Position::new(column, row))));
    assert!(app.page == Page::Wfs);
    let (rows, mouse) = draw(&mut app, &mut terminal);
    assert!(mouse.workspace.is_empty());
    assert!(rows.last().unwrap().contains("[v] Table"));
    app.key(KeyCode::Enter);
    assert!(app.wfs.showing_map());
    app.key(KeyCode::Char('v'));
    assert!(!app.wfs.showing_map());
    let (rows, mouse) = draw(&mut app, &mut terminal);
    assert!(rows.last().unwrap().contains("[v] Map"));
    let (button, _) = mouse
        .buttons
        .iter()
        .find(|(_, button)| matches!(button, Button::ToggleWfsView))
        .unwrap();
    assert!(mouse.handle(&mut app, click(button.as_position())));
    assert!(app.wfs.showing_map());

    app.key(KeyCode::F(2));
    draw(&mut app, &mut terminal);
    app.key(KeyCode::Char('/'));
    app.key(KeyCode::Char('!'));
    app.key(KeyCode::Esc);
    assert_eq!(app.workspace.query, "SHWFS");
    app.key(KeyCode::Esc);
    assert!(!app.workspace.visible());
}

#[test]
fn closing_workspace_preserves_checked_panels_and_hiding_a_mirror_reopens_through_its_row() {
    let mut app = app();
    app.show_page(Page::Mirrors);
    apply(&mut app, Action::Reveal(Panel::Mirror(0)));
    let demanded = focused_panel(&app).unwrap();
    app.mirrors.switch_panel(true);
    let selected = focused_panel(&app).unwrap();
    assert_ne!(selected, demanded);
    app.key(KeyCode::Char('h'));
    assert!(!app.workspace.visible());
    assert_ne!(app.mirrors.selected(), 0);
    assert!(layout_panels(&app).contains(&Panel::Mirror(0)));

    apply(&mut app, Action::SetVisibility(selected, false));
    assert_eq!(focused_panel(&app), Some(demanded));
    apply(&mut app, Action::SetVisibility(demanded, false));
    assert!(visible_panels(&app, 4).is_empty());
    apply(&mut app, Action::Reveal(selected));
    assert!(!visible_panels(&app, 4).is_empty());
}

#[test]
fn checked_wfs_mirror_and_chart_share_the_workspace_and_keep_their_focus() {
    let mut app = app();
    let mut terminal = Terminal::new(TestBackend::new(146, 44)).unwrap();
    let click = |area: Rect| MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: area.x,
        row: area.y,
        modifiers: KeyModifiers::empty(),
    };
    app.key(KeyCode::Char('m'));
    apply(&mut app, Action::Reveal(Panel::Mirror(0)));
    app.key(KeyCode::Char('w'));
    apply(&mut app, Action::Reveal(Panel::Wfs(0)));

    app.key(KeyCode::Char('t'));
    let (_, mouse) = draw(&mut app, &mut terminal);
    let panel_area = |panel| {
        mouse
            .tiles
            .iter()
            .find(|(item, _)| *item == panel)
            .unwrap()
            .1
    };
    let mirror = panel_area(Panel::Mirror(0));
    let wfs = panel_area(Panel::Wfs(0));
    let chart = panel_area(Panel::Chart(0));
    assert_eq!(mirror.right(), wfs.x);
    assert!(wfs.bottom() <= chart.y);
    apply(&mut app, Action::Reveal(Panel::Chart(0)));

    assert!(mouse.handle(&mut app, click(wfs)));
    assert_eq!(focused_panel(&app), Some(Panel::Wfs(0)));
    app.key(KeyCode::Char('s'));
    let (rows, _) = draw(&mut app, &mut terminal);
    assert!(rows.iter().any(|row| row.contains("Settings · SHWFS")));
    app.key(KeyCode::Esc);

    let mut narrow = Terminal::new(TestBackend::new(78, 23)).unwrap();
    assert_eq!(
        draw(&mut app, &mut narrow)
            .1
            .tiles
            .iter()
            .map(|(panel, _)| *panel)
            .collect::<Vec<_>>(),
        [Panel::Wfs(0)]
    );
    apply(&mut app, Action::SetVisibility(Panel::Wfs(0), false));
    app.key(KeyCode::Char('c'));
    assert_eq!(
        draw(&mut app, &mut terminal)
            .1
            .tiles
            .iter()
            .map(|(panel, _)| *panel)
            .collect::<Vec<_>>(),
        [Panel::Session, Panel::Mirror(0), Panel::Chart(0)]
    );
    app.key(KeyCode::Char('m'));
    let (_, mouse) = draw(&mut app, &mut terminal);
    assert_eq!(
        mouse
            .tiles
            .iter()
            .map(|(panel, _)| *panel)
            .collect::<Vec<_>>(),
        [Panel::Mirror(0), Panel::Chart(0)]
    );
    assert!(mouse.handle(&mut app, click(mouse.tiles[1].1)));
    assert_eq!(focused_panel(&app), Some(Panel::Chart(0)));
    app.key(KeyCode::Enter);
    assert!(!layout_panels(&app).contains(&Panel::Chart(0)));
}

#[test]
fn page_controls_wrap_and_resize_keeps_focus_and_order() {
    let mut app = app();
    let panels = [
        Panel::Session,
        Panel::Transaction,
        Panel::RequestHistory,
        Panel::Graph,
        Panel::EventLog,
    ];
    for panel in panels {
        apply(&mut app, Action::Reveal(panel));
    }
    let mut terminal = Terminal::new(TestBackend::new(120, 22)).unwrap();
    let (rows, mouse) = draw(&mut app, &mut terminal);
    assert!(rows.iter().any(|row| row.contains("[<] Page 3/3 [>]")));
    assert!(!rows.iter().any(|row| row.contains("[Pin]")));
    assert_eq!(mouse.tiles.len(), 1);
    assert_eq!(mouse.tiles[0].0, Panel::EventLog);
    assert_eq!(app.workspace.checked(), panels);
    let (button, _) = mouse
        .buttons
        .iter()
        .find(|(_, b)| matches!(b, Button::Page(true)))
        .unwrap();
    assert!(mouse.handle(
        &mut app,
        MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: button.x,
            row: button.y,
            modifiers: KeyModifiers::empty()
        }
    ));
    assert_eq!(focused_panel(&app), Some(Panel::Session));
    for (key, page, expected) in [
        ('>', 2, &panels[2..4]),
        ('>', 3, &panels[4..]),
        ('>', 1, &panels[..2]),
        ('<', 3, &panels[4..]),
    ] {
        app.key(KeyCode::Char(key));
        let (rows, mouse) = draw(&mut app, &mut terminal);
        assert!(
            rows.iter()
                .any(|row| row.contains(&format!("Page {page}/3")))
        );
        assert_eq!(
            mouse.tiles.iter().map(|(p, _)| *p).collect::<Vec<_>>(),
            expected
        );
        assert_eq!(
            crate::view::displayed_panels(Rect::new(0, 0, 120, 22), &app),
            expected
        );
        assert_eq!(app.workspace.checked(), panels);
    }
    terminal.backend_mut().resize(120, 52);
    let (rows, mouse) = draw(&mut app, &mut terminal);
    assert!(!rows.iter().any(|row| row.contains("[<] Page")));
    assert_eq!(mouse.tiles.len(), 5);
    assert_eq!(focused_panel(&app), Some(Panel::EventLog));
    app.key(KeyCode::Char('<'));
    assert_eq!(focused_panel(&app), Some(Panel::EventLog));
}

#[test]
fn paging_past_shape_control_does_not_open_settings_or_change_capacity() {
    let mut app = app();
    let shape = layout_catalog(&app)
        .into_iter()
        .find(|(_, panel, label)| {
            matches!(panel, Panel::Mirror(_)) && label.contains("Shape control")
        })
        .unwrap()
        .1;
    let mut terminal = Terminal::new(TestBackend::new(120, 32)).unwrap();
    let panels = [
        Panel::Session,
        Panel::Transaction,
        Panel::RequestHistory,
        Panel::Mirror(0),
        shape,
    ];
    for panel in panels {
        apply(&mut app, Action::Reveal(panel));
    }
    assert!(
        app.settings_open(),
        "explicitly opening Shape control shows its settings"
    );
    apply(&mut app, Action::Reveal(Panel::Mirror(0)));
    apply(&mut app, Action::Reveal(Panel::Session));
    draw(&mut app, &mut terminal);
    assert_eq!(app.workspace.pages(focused_panel(&app)), Some((0, 2)));
    app.key(KeyCode::Char('>'));
    let (_, mouse) = draw(&mut app, &mut terminal);
    assert_eq!(focused_panel(&app), Some(shape));
    assert!(mouse.settings.is_empty());
    assert_eq!(app.workspace.pages(focused_panel(&app)), Some((1, 2)));
    app.key(KeyCode::Char('<'));
    assert_eq!(focused_panel(&app), Some(Panel::Session));
}

#[test]
fn explicit_page_limits_keep_focus_and_wrap_on_large_terminals() {
    let mut app = app();
    for panel in [Panel::Graph, Panel::EventLog, Panel::Session] {
        apply(&mut app, Action::Reveal(panel));
    }
    let mut terminal = Terminal::new(TestBackend::new(240, 80)).unwrap();
    let (rows, mouse) = draw(&mut app, &mut terminal);
    assert!(rows.iter().any(|r| r.contains("[Per page: Auto]")));
    let total = mouse.tiles.len();
    assert!(total >= 3);
    for limit in [1, 2, 4, 6] {
        app.key(KeyCode::F(5));
        let (_, mouse) = draw(&mut app, &mut terminal);
        assert_eq!(app.workspace.page_limit, Some(limit));
        assert!(mouse.tiles.len() <= limit);
        if limit == 1 {
            assert_eq!(mouse.tiles[0].0, Panel::Session);
            app.key(KeyCode::Char('<'));
            draw(&mut app, &mut terminal);
            assert_eq!(
                app.workspace.pages(focused_panel(&app)),
                Some((total - 1, total))
            );
            app.key(KeyCode::Char('>'));
        }
    }
    app.key(KeyCode::F(5));
    assert_eq!(draw(&mut app, &mut terminal).1.tiles.len(), total);
    assert_eq!(app.workspace.page_limit, None);
}

#[test]
fn workspace_grows_in_both_directions_and_restores_tiles_after_resize() {
    let mut app = app();
    let panels = [
        Panel::Session,
        Panel::Transaction,
        Panel::Graph,
        Panel::EventLog,
        Panel::Mirror(0),
        Panel::Wfs(0),
    ];
    for panel in panels {
        apply(&mut app, Action::Reveal(panel));
    }
    Panel::Chart(0).focus(&mut app);
    let mut terminal = Terminal::new(TestBackend::new(156, 30)).unwrap();
    let row_sizes = |mouse: &MouseTargets| {
        mouse
            .tiles
            .chunk_by(|(_, left), (_, right)| left.y == right.y)
            .map(<[_]>::len)
            .collect::<Vec<_>>()
    };

    for (width, height, rows) in [
        (156, 30, &[2][..]),
        (155, 30, &[2, 2]),
        (155, 42, &[2]),
        (78, 23, &[1]),
        (198, 42, &[4, 4]),
        (424, 125, &[4, 4]),
        (198, 120, &[3, 3, 2]),
        (424, 24, &[8]),
    ] {
        terminal.backend_mut().resize(width, height);
        let (_, mouse) = draw(&mut app, &mut terminal);
        let shown: Vec<_> = mouse.tiles.iter().map(|(panel, _)| *panel).collect();
        assert_eq!(row_sizes(&mouse), rows, "terminal {width} × {height}");
        assert!(shown.contains(&Panel::Chart(0)));
        assert_eq!(
            shown,
            crate::view::displayed_panels(Rect::new(0, 0, width, height), &app)
        );
        assert!(
            panels
                .iter()
                .all(|panel| app.workspace.checked().contains(panel))
        );
    }

    apply(&mut app, Action::SetVisibility(Panel::Graph, false));
    terminal.backend_mut().resize(198, 120);
    let (_, mouse) = draw(&mut app, &mut terminal);
    assert_eq!(row_sizes(&mouse), [3, 2, 2]);
}

#[test]
fn tab_and_shift_tab_follow_the_visible_workspace_and_settings() {
    let mut app = app();
    for panel in [Panel::Session, Panel::Graph] {
        apply(&mut app, Action::Reveal(panel));
    }
    Panel::Wfs(0).focus(&mut app);
    let mut terminal = Terminal::new(TestBackend::new(160, 36)).unwrap();
    let mut press = |app: &mut App, key: KeyCode, modifiers: KeyModifiers| {
        let (_, mouse) = draw(app, &mut terminal);
        let panels: Vec<_> = mouse.tiles.iter().map(|&(panel, _)| panel).collect();
        app.key_with_panels(crossterm::event::KeyEvent::new(key, modifiers), &panels)
    };
    press(&mut app, KeyCode::BackTab, KeyModifiers::SHIFT);
    assert_eq!(focused_panel(&app), Some(Panel::Graph));
    press(&mut app, KeyCode::Tab, KeyModifiers::NONE);
    assert_eq!(focused_panel(&app), Some(Panel::Wfs(0)));
    app.key(KeyCode::Char('s'));
    assert!(app.settings_focused());
    press(&mut app, KeyCode::BackTab, KeyModifiers::SHIFT);
    assert!(app.settings_open());
    assert!(!app.settings_focused());
    assert_eq!(focused_panel(&app), Some(Panel::Wfs(0)));
    press(&mut app, KeyCode::Tab, KeyModifiers::NONE);
    assert!(app.settings_focused());
    press(&mut app, KeyCode::Tab, KeyModifiers::NONE);
    assert!(app.workspace.focused);
    press(&mut app, KeyCode::Tab, KeyModifiers::SHIFT);
    assert!(app.settings_focused());
    app.key(KeyCode::Esc);
    assert!(!app.settings_open());
    press(&mut app, KeyCode::Tab, KeyModifiers::NONE);
    assert!(app.workspace.focused);
    press(&mut app, KeyCode::Tab, KeyModifiers::NONE);
    assert_eq!(focused_panel(&app), Some(Panel::Session));
    assert!(!app.workspace.focused);
}

#[test]
fn workspace_search_can_be_corrected_in_place_with_only_keys() {
    let mut app = app();
    let mut terminal = Terminal::new(TestBackend::new(78, 23)).unwrap();
    app.key(KeyCode::F(2));
    app.key(KeyCode::Char('/'));
    for key in "Event lxog".chars().map(KeyCode::Char) {
        app.key(key);
    }
    for key in [
        KeyCode::Left,
        KeyCode::Left,
        KeyCode::Backspace,
        KeyCode::Enter,
    ] {
        app.key(key);
    }
    let (rows, _) = draw(&mut app, &mut terminal);
    assert!(rows.iter().any(|row| row.contains("/ Event log")));
    app.key(KeyCode::Enter);
    assert_eq!(focused_panel(&app), Some(Panel::EventLog));
    assert!(!app.workspace.focused);
}

#[test]
fn workspace_checkboxes_show_and_hide_every_panel() {
    let mut app = app();
    let mut terminal = Terminal::new(TestBackend::new(170, 50)).unwrap();
    let panels = [
        (Panel::Session, "Session"),
        (Panel::Transaction, "Transaction"),
        (Panel::RequestHistory, "Request history"),
        (Panel::Graph, "Graph"),
        (Panel::EventLog, "Event log"),
        (Panel::Wfs(0), "SHWFS"),
        (Panel::Mirror(0), "Demanded"),
        (Panel::Chart(0), "Wavefront RMS"),
    ];
    let checkbox = |rows: &[String], marker: &str, label: &str| {
        rows.iter().enumerate().find_map(|(y, row)| {
            let line = row.chars().take(29).collect::<String>();
            (line.contains(label) && line.ends_with(marker)).then_some(Position::new(27, y as u16))
        })
    };
    app.key(KeyCode::F(2));
    search(&mut app, "Session");
    draw(&mut app, &mut terminal);
    app.key(KeyCode::Char(' '));
    assert!(draw(&mut app, &mut terminal).1.tiles.is_empty());
    for (panel, label) in panels {
        search(&mut app, label);
        let (rows, mouse) = draw(&mut app, &mut terminal);
        let position = checkbox(&rows, "[ ]", label).expect("hidden panel checkbox");
        let click = |position: Position| MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: position.x,
            row: position.y,
            modifiers: KeyModifiers::empty(),
        };
        assert!(mouse.handle(&mut app, click(position)));
        assert!(app.workspace.focused);
        let (rows, mouse) = draw(&mut app, &mut terminal);
        assert!(mouse.tiles.iter().any(|&(tile, _)| tile == panel));
        assert!(checkbox(&rows, "[x]", label).is_some());

        app.key(KeyCode::Char(' '));
        let (rows, mouse) = draw(&mut app, &mut terminal);
        assert!(!mouse.tiles.iter().any(|&(tile, _)| tile == panel));
        assert!(checkbox(&rows, "[ ]", label).is_some());
    }
}

#[test]
fn off_page_checkboxes_hide_without_stealing_focus_and_enter_jumps_to_page() {
    let mut app = app();
    for panel in [Panel::Session, Panel::Graph, Panel::EventLog] {
        apply(&mut app, Action::Reveal(panel));
    }
    let mut terminal = Terminal::new(TestBackend::new(100, 22)).unwrap();
    app.key(KeyCode::F(2));
    search(&mut app, "Session");
    let (rows, mouse) = draw(&mut app, &mut terminal);
    assert_eq!(mouse.tiles[0].0, Panel::EventLog);
    assert!(
        rows.iter()
            .any(|row| row.contains("Session") && row.contains("[x]"))
    );
    app.key(KeyCode::Char(' '));
    let (rows, _) = draw(&mut app, &mut terminal);
    assert!(
        rows.iter()
            .any(|row| row.contains("Session") && row.contains("[ ]"))
    );
    assert_eq!(focused_panel(&app), Some(Panel::EventLog));
    assert_eq!(app.workspace.checked(), [Panel::Graph, Panel::EventLog]);
    app.key(KeyCode::Enter);
    let (_, mouse) = draw(&mut app, &mut terminal);
    assert_eq!(mouse.tiles[0].0, Panel::Session);
    app.key(KeyCode::Char('>'));
    draw(&mut app, &mut terminal);
    app.key(KeyCode::F(2));
    draw(&mut app, &mut terminal);
    app.key(KeyCode::Enter);
    assert_eq!(focused_panel(&app), Some(Panel::Session));
}

#[test]
fn layout_catalog_uses_shared_builtin_and_mirror_titles() {
    let app = app();
    let shared = pipewireao_gui::workspace::panel_choices(&app.mirrors.views);
    let terminal = layout_catalog(&app);

    for (tab, title) in shared {
        let key = if tab == PanelTab::RequestHistory {
            LayoutPanel::RequestHistory
        } else {
            LayoutPanel::Tab(tab.clone())
        };
        let terminal_panel = terminal.iter().find(|(id, _, _)| *id == key);
        if tab == PanelTab::FitsInspection {
            assert!(terminal_panel.is_none());
        } else {
            let (_, panel, terminal_title) = terminal_panel.expect("shared panel in terminal");
            assert_eq!(terminal_title, &title);
            if let Panel::Mirror(index) = panel {
                assert_eq!(app.mirrors.title(*index), title);
            }
        }
    }
    assert!(terminal.iter().any(
        |(id, panel, _)| *id == LayoutPanel::RequestHistory && *panel == Panel::RequestHistory
    ));
}

#[test]
fn arranged_templates_keep_live_tiles_nonempty_when_terminal_shrinks() {
    use pipewireao_gui::workspace::arrange::{Layout, Template};
    let mut app = app();
    let panels = layout_catalog(&app)
        .into_iter()
        .map(|(id, _, _)| id)
        .collect();
    app.workspace.arrangement.current = Some(Layout {
        template: Template::MainAndSidebar,
        panels,
    });
    for (width, height) in [(180, 42), (96, 30), (42, 20), (20, 12), (10, 8)] {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        let (_, mouse) = draw(&mut app, &mut terminal);
        assert!(
            mouse
                .tiles
                .iter()
                .all(|(_, rect)| rect.width > 0 && rect.height > 0)
        );
    }
}

#[test]
fn arrange_is_discoverable_and_modal_mouse_targets_are_empty() {
    let mut app = app();
    let mut terminal = Terminal::new(TestBackend::new(130, 42)).unwrap();
    app.key(KeyCode::F(2));
    let (rows, _) = draw(&mut app, &mut terminal);
    assert_eq!(
        rows.iter()
            .filter(|row| row.contains("[+] Add [A] Arrange [S] Save"))
            .count(),
        1
    );
    assert!(rows.iter().any(|row| row.contains("[A] Arrange")));
    app.key(KeyCode::Char('A'));
    let (rows, mouse) = draw(&mut app, &mut terminal);
    assert!(rows.iter().any(|row| row.contains("Arrange layout")));
    assert!(mouse.buttons.is_empty());
    assert!(mouse.tiles.is_empty());
    app.key(KeyCode::Esc);
    assert!(!app.workspace.arrangement.editing());
    assert!(app.workspace.focused);
}

#[test]
fn arranged_navigation_reveals_focus_and_pages_in_layout_order() {
    use pipewireao_gui::workspace::arrange::{Layout, LayoutPanel, Template};
    let mut app = app();
    app.workspace.arrangement.current = Some(Layout {
        template: Template::TwoColumns,
        panels: vec![
            LayoutPanel::Tab(PanelTab::Graph),
            LayoutPanel::Tab(PanelTab::EventLog),
            LayoutPanel::RequestHistory,
        ],
    });
    app.show_page(Page::Graph);
    app.key(KeyCode::Char('c'));
    assert!(visible_panels(&app, 1).contains(&Panel::Session));

    assert_eq!(
        visible_panels(&app, 2),
        vec![Panel::RequestHistory, Panel::Session]
    );
    app.show_page(Page::Graph);
    assert_eq!(visible_panels(&app, 2), vec![Panel::Graph, Panel::EventLog]);
    assert_eq!(
        visible_panels(&app, 10),
        vec![Panel::Graph, Panel::EventLog, Panel::RequestHistory]
    );
}

#[test]
fn add_view_keeps_the_original_open_and_restores_both_tile_ids() {
    use pipewireao_gui::workspace::arrange::Layout;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("layout.json");
    let mut original = app();
    crate::arrange::restore(&mut original, Some(path.clone()));
    original.workspace.arrangement.current = Some(Layout {
        panels: vec![LayoutPanel::Tab(PanelTab::View("rms".into()))],
        ..Default::default()
    });
    original.show_page(Page::Measurements);
    original.measurements.select(0);
    original.key(KeyCode::Char('+'));
    original.key(KeyCode::Enter);
    let added = PanelTab::Instance("rms".into(), 1);
    let copy = original.measurements.panel_index(&added).unwrap();
    assert_eq!(focused_panel(&original), Some(Panel::Chart(copy)));
    let mut restored = app();
    crate::arrange::restore(&mut restored, Some(path));
    assert_eq!(restored.measurements.panel_index(&added), Some(copy));
    assert_eq!(
        arranged_panels(&restored).unwrap(),
        [Panel::Chart(0), Panel::Chart(copy)]
    );
    let mut terminal = Terminal::new(TestBackend::new(180, 46)).unwrap();
    restored.show_page(Page::Measurements);
    let (rows, targets) = draw(&mut restored, &mut terminal);
    assert!(rows.iter().any(|line| line.contains("Wavefront RMS 2")));
    assert!(!targets.workspace_add.is_empty());
    restored.show_page(Page::Sessions);
    assert!(!restored.can_add_view());
}

#[test]
fn new_chart_header_and_keyboard_open_the_same_searchable_picker() {
    let mut app = app();
    app.graph =
        crate::mirrors::tests::model_with_sources([("first", "signal"), ("second", "signal")]).0;
    let mut terminal = Terminal::new(TestBackend::new(160, 52)).unwrap();
    let before = app.measurements.panel_count();
    app.key(KeyCode::F(2));
    let (_, mouse) = draw(&mut app, &mut terminal);
    let rect = mouse.workspace_add;
    assert!(mouse.handle(
        &mut app,
        MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: rect.x,
            row: rect.y,
            modifiers: KeyModifiers::empty()
        }
    ));
    let (rows, _) = draw(&mut app, &mut terminal);
    assert!(rows.iter().any(|line| line.contains("Time series…")));
    assert!(!rows.iter().any(|line| line.contains("signal")));
    app.key(KeyCode::Down);
    app.key(KeyCode::Enter);
    let (rows, _) = draw(&mut app, &mut terminal);
    assert!(rows.iter().any(|line| line.contains("signal · first")));
    assert!(rows.iter().any(|line| line.contains("signal · second")));
    app.key(KeyCode::Esc);
    assert!(
        draw(&mut app, &mut terminal)
            .0
            .iter()
            .any(|line| line.contains("X–Y…"))
    );
    app.key(KeyCode::Esc);
    assert_eq!(app.measurements.panel_count(), before);
    app.key(KeyCode::Char('N'));
    app.key(KeyCode::Down);
    app.key(KeyCode::Enter);
    for key in "second".chars() {
        app.key(KeyCode::Char(key));
    }
    let (rows, _) = draw(&mut app, &mut terminal);
    assert!(rows.iter().any(|line| line.contains("signal · second")));
    assert!(!rows.iter().any(|line| line.contains("signal · first")));
    app.key(KeyCode::Enter);
    assert_eq!(app.measurements.panel_count(), before + 1);
    let (rows, _) = draw(&mut app, &mut terminal);
    assert!(
        rows.iter()
            .any(|line| line.contains("Settings · X–Y 1 · signal"))
    );
    assert!(rows.iter().any(|line| line.contains("Persistence (%)")));
    assert!(rows.iter().any(|line| {
        line.chars()
            .take(30)
            .collect::<String>()
            .contains("X–Y 1 · signal")
    }));
    app.key(KeyCode::Esc);
    app.key(KeyCode::F(2));
    app.key(KeyCode::F(3));
    for ch in "Slope trail".chars() {
        app.key(KeyCode::Char(ch));
    }
    app.key(KeyCode::Enter);
    assert_eq!(
        app.measurements.views().last().unwrap().title(),
        "Slope trail"
    );
    let (rows, _) = draw(&mut app, &mut terminal);
    assert!(
        rows.iter()
            .any(|line| line.contains("Settings · Slope trail"))
    );
    app.key(KeyCode::Esc);
    app.key(KeyCode::F(2));
    app.key(KeyCode::Delete);
    assert_eq!(app.measurements.panel_count(), before);
}

#[test]
fn workspace_buttons_and_keys_manage_highlighted_copies_even_when_hidden() {
    let mut app = app();
    let mut terminal = Terminal::new(TestBackend::new(160, 52)).unwrap();
    let click = |app: &mut App, mouse: &MouseTargets, column, row| {
        assert!(mouse.workspace.contains(Position::new(column, row)));
        assert!(mouse.handle(
            app,
            MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column,
                row,
                modifiers: KeyModifiers::empty(),
            }
        ));
    };
    app.key(KeyCode::F(2));
    search(&mut app, "Wavefront RMS");
    let (rows, mouse) = draw(&mut app, &mut terminal);
    let count = app.measurements.panel_count();
    assert!(
        !rows
            .iter()
            .any(|row| row.chars().take(30).collect::<String>().contains("[-]"))
    );
    app.key(KeyCode::Delete);
    assert_eq!(app.measurements.panel_count(), count);
    let add = mouse.workspace_add;
    assert!(rows[add.y as usize].contains("[+] Add [A] Arrange [S] Save"));
    click(&mut app, &mouse, add.x, add.y);
    let (choices, _) = draw(&mut app, &mut terminal);
    assert!(
        choices
            .iter()
            .any(|line| line.contains("Another view · Wavefront RMS"))
    );
    app.key(KeyCode::Enter);

    assert_eq!(focused_panel(&app), Some(Panel::Chart(count)));
    app.show_page(Page::Sessions);
    let (rows, mouse) = draw(&mut app, &mut terminal);
    let y = rows
        .iter()
        .position(|row| row.contains("Wavefront RMS 2") && row.contains("[-]"))
        .unwrap() as u16;
    click(&mut app, &mouse, 23, y + 1);
    assert_eq!(
        app.measurements.panel_count(),
        count + 1,
        "blank space is inert"
    );
    click(&mut app, &mouse, 23, y);
    assert_eq!(app.measurements.panel_count(), count);
    assert_eq!(focused_panel(&app), Some(Panel::Session));
    search(&mut app, "Wavefront RMS");
    draw(&mut app, &mut terminal);
    app.key_event(crossterm::event::KeyEvent::new(
        KeyCode::Char('+'),
        KeyModifiers::SHIFT,
    ));
    app.key(KeyCode::Enter);
    assert_eq!(focused_panel(&app), Some(Panel::Chart(count)));
    app.key(KeyCode::F(2));
    search(&mut app, "Wavefront RMS 2");
    draw(&mut app, &mut terminal);
    app.key(KeyCode::Char(' '));
    draw(&mut app, &mut terminal);
    assert!(!app.measurements.panel_open(count));
    app.key(KeyCode::Delete);
    assert_eq!(app.measurements.panel_count(), count);
}

#[test]
fn remove_middle_chart_reindexes_checked_panels_and_persisted_layouts() {
    use pipewireao_gui::workspace::arrange::{Layout, SavedLayouts};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("layout.json");
    let mut client = app();
    crate::arrange::restore(&mut client, Some(path.clone()));
    client.show_page(Page::Measurements);
    let tab = |instance| LayoutPanel::Tab(pipewireao_gui::workspace::instance_tab("rms", instance));
    client.workspace.arrangement.current = Some(Layout {
        panels: vec![tab(0)],
        ..Default::default()
    });
    let first = client.measurements.panel_count();
    client.add_view();
    client.add_view();
    let mut saved = SavedLayouts::decode(&std::fs::read_to_string(&path).unwrap()).unwrap();
    saved
        .save("Charts", &saved.current.clone().unwrap())
        .unwrap();
    std::fs::write(&path, serde_json::to_vec(&saved).unwrap()).unwrap();
    client
        .workspace
        .record_layout(vec![Panel::Chart(first + 1), Panel::Chart(first)], 2);

    Panel::Chart(first).focus(&mut client);
    client.remove_view();
    assert_eq!(client.workspace.checked(), [Panel::Chart(first)]);

    assert_eq!(focused_panel(&client), Some(Panel::Chart(first)));
    let saved = SavedLayouts::decode(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(saved.named["Charts"].panels, [tab(0), tab(1)]);
    let mut restored = app();
    crate::arrange::restore(&mut restored, Some(path));
    assert_eq!(restored.measurements.panel_count(), first + 1);
    assert_eq!(
        arranged_panels(&restored).unwrap(),
        [Panel::Chart(0), Panel::Chart(first)]
    );
}

#[test]
fn legacy_priorities_do_not_reorder_pages_or_survive_a_save() {
    use pipewireao_gui::workspace::arrange::{Layout, SavedLayouts, Template};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("old.json");
    let mut saved = SavedLayouts::default();
    let graph = LayoutPanel::Tab(PanelTab::Graph);
    let layout = Layout {
        template: Template::Auto,
        panels: vec![
            LayoutPanel::Tab(PanelTab::RtcSession),
            LayoutPanel::RequestHistory,
            graph.clone(),
        ],
    };
    saved.save("Old", &layout).unwrap();
    saved.current = Some(layout.clone());
    let mut legacy = serde_json::to_value(&saved).unwrap();
    legacy["pinned"] = serde_json::json!([graph]);
    std::fs::write(&path, legacy.to_string()).unwrap();
    let mut app = app();
    crate::arrange::restore(&mut app, Some(path.clone()));
    let mut terminal = Terminal::new(TestBackend::new(120, 22)).unwrap();
    let (_, mouse) = draw(&mut app, &mut terminal);
    assert_eq!(
        mouse.tiles.iter().map(|x| x.0).collect::<Vec<_>>(),
        [Panel::Session, Panel::RequestHistory]
    );
    app.key(KeyCode::Char('>'));
    assert_eq!(focused_panel(&app), Some(Panel::Graph));
    crate::arrange::save_workspace(&mut app);
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(!text.contains("\"pinned\""));
    let next = SavedLayouts::decode(&text).unwrap();
    assert_eq!(next.named["Old"], layout);
    assert_eq!(next.current, Some(layout));
}

#[test]
fn workspace_save_restores_automatic_grid_and_displays_without_replacing_named_layouts() {
    use pipewireao_gui_native::layout_store;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("layout.json");
    let mut client = app();
    crate::arrange::restore(&mut client, Some(path.clone()));
    let mut terminal = Terminal::new(TestBackend::new(164, 45)).unwrap();
    client.mirrors.toggle_correction_roles();
    apply(&mut client, Action::Reveal(Panel::Session));
    apply(&mut client, Action::Reveal(Panel::Mirror(0)));
    apply(&mut client, Action::Reveal(Panel::Wfs(0)));
    client.wfs.zoom(KeyCode::Char('='));
    let panels = visible_panels(&client, usize::MAX);
    let wfs = client.wfs.saved_views();
    let initial = focused_panel(&client);
    let (rows, mouse) = draw(&mut client, &mut terminal);
    let area = mouse.workspace_save;
    assert!(rows[area.y as usize].contains("[S] Save"));
    assert!(mouse.handle(
        &mut client,
        MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: area.x,
            row: area.y,
            modifiers: KeyModifiers::empty(),
        }
    ));
    assert_eq!(client.status, "Workspace saved locally");
    assert_eq!(focused_panel(&client), initial);
    let saved = layout_store::load(&path, None).unwrap();
    assert!(
        saved.linked_views.contains_key("rms"),
        "include the original chart"
    );
    layout_store::update(&path, None, |saved| {
        saved.save("Other", &Default::default())
    })
    .unwrap();
    client.key(KeyCode::F(2));
    client.key(KeyCode::Char('S'));
    assert!(
        layout_store::load(&path, None)
            .unwrap()
            .named
            .contains_key("Other")
    );
    let mut restored = app();
    crate::arrange::restore(&mut restored, Some(path.clone()));
    assert_eq!(arranged_panels(&restored).unwrap(), panels);
    assert!(layout_panels(&restored).contains(&Panel::Session));
    assert!(restored.mirrors.show_correction_roles());
    assert_eq!(restored.wfs.saved_views(), wfs);
    std::fs::write(&path, "broken").unwrap();
    client.key_event(crossterm::event::KeyEvent::new(
        KeyCode::Char('S'),
        KeyModifiers::SHIFT,
    ));
    assert!(client.status.contains("save failed"));
    assert_eq!(std::fs::read_to_string(path).unwrap(), "broken");
    let mut unavailable = app();
    crate::arrange::save_workspace(&mut unavailable);
    assert_eq!(unavailable.status, "Workspace storage is unavailable");
}
