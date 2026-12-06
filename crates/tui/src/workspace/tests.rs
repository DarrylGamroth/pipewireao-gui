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
    assert!(rows.iter().any(|row| row.contains("[ ] Hidden on start")));
    assert!(!rows.iter().any(|row| row.contains("Wavefront RMS")));
    app.key(KeyCode::Enter);
    assert!(app.page == Page::Measurements && app.measurements.panel_open(2));
    assert!(!app.workspace.focused);
    app.key(KeyCode::F(2));
    draw(&mut app, &mut terminal);
    app.key(KeyCode::Char(' '));
    assert!(!app.measurements.panel_open(2));
    assert!(app.measurements.panel_open(0));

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
    let row = rows.iter().position(|row| row.contains("  SHWFS")).unwrap() as u16;
    assert!(mouse.handle(&mut app, click(Position::new(7, row))));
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
fn closing_workspace_preserves_pins_and_hiding_a_mirror_reopens_through_its_row() {
    let mut app = app();
    app.show_page(Page::Mirrors);
    app.mirrors.toggle_pin();
    let demanded = active(&app);
    app.mirrors.switch_panel(true);
    let selected = active(&app);
    assert_ne!(selected, demanded);
    app.key(KeyCode::Char('h'));
    assert!(!app.workspace.visible());
    assert_ne!(app.mirrors.selected(), 0);
    assert!(app.mirrors.is_pinned(0));

    apply(&mut app, Action::SetVisibility(selected.clone(), false));
    assert_eq!(active(&app), demanded);
    apply(&mut app, Action::SetVisibility(demanded.clone(), false));
    assert!(app.mirrors.visible_panels().is_empty());
    apply(&mut app, Action::Reveal(selected));
    assert!(!app.mirrors.visible_panels().is_empty());
}
