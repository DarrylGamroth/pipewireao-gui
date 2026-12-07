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
            .draw(|frame| {
                render_event_log(
                    frame,
                    frame.area(),
                    entries.iter(),
                    0,
                    Block::bordered().title("Event log"),
                )
            })
            .unwrap();
        let row = |y| {
            (0..width)
                .map(|x| frame.buffer[(x, y)].symbol())
                .collect::<String>()
        };
        assert!(row(1).contains("Time (UTC)"));
        assert_eq!(
            row(3).find("PipeWire").unwrap(),
            row(2).find("RTC").unwrap()
        );
        let error_row = row(3);
        let message = error_row.find("Source ready").unwrap();
        assert_eq!(message, row(2).find("Graph live").unwrap());
        let column = error_row[..message].chars().count() as u16;
        assert_eq!(frame.buffer[(column, 3)].fg, Color::Red);
    }
}

#[test]
fn scrolling_keeps_older_entries_visible_and_exports_the_complete_history() {
    use crate::app::{App, Edit, Page};
    use crossterm::event::{KeyModifiers, MouseEvent, MouseEventKind};

    let mut app = App::new(None, None);
    app.show_page(Page::EventLog);
    for number in 0..30 {
        app.log.error("RTC", &format!("Event {number:02}"));
    }
    let mut terminal = Terminal::new(TestBackend::new(100, 16)).unwrap();
    let mut mouse = MouseTargets::default();
    let output = |terminal: &mut Terminal<TestBackend>, app: &mut App, mouse: &mut MouseTargets| {
        let frame = terminal
            .draw(|frame| *mouse = crate::view::draw(frame, app))
            .unwrap();
        frame
            .buffer
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>()
    };
    let latest = output(&mut terminal, &mut app, &mut mouse);
    assert!(latest.contains("Event 29"));
    assert!(!latest.contains("Event 00"));
    let wheel = MouseEvent {
        kind: MouseEventKind::ScrollUp,
        column: mouse.event_log.x + 1,
        row: mouse.event_log.y + 2,
        modifiers: KeyModifiers::NONE,
    };
    assert!(mouse.handle(&mut app, wheel));
    assert!(!output(&mut terminal, &mut app, &mut mouse).contains("Event 29"));
    app.key(KeyCode::PageUp);
    let older = output(&mut terminal, &mut app, &mut mouse);
    app.log.error("RTC", "Event 30");
    assert_eq!(output(&mut terminal, &mut app, &mut mouse), older);
    app.key(KeyCode::Home);
    assert!(output(&mut terminal, &mut app, &mut mouse).contains("Event 00"));
    app.key(KeyCode::End);
    assert!(output(&mut terminal, &mut app, &mut mouse).contains("Event 30"));

    let directory = tempfile::tempdir().unwrap();
    let file = directory.path().join("events.txt");
    app.key(KeyCode::Char('e'));
    for character in file.to_str().unwrap().chars() {
        app.key(KeyCode::Char(character));
    }
    assert!(output(&mut terminal, &mut app, &mut mouse).contains("Save log to"));
    app.disconnect();
    assert!(matches!(app.edit, Some(Edit::ExportLog(_))));
    app.key(KeyCode::Enter);
    let exported = std::fs::read_to_string(&file).unwrap();
    assert_eq!(exported, app.log.text());
    assert!(exported.contains("[RTC] Event 00"));
    assert!(exported.contains("[RTC] Event 30"));

    app.edit = Some(Edit::ExportLog(file.to_str().unwrap().into()));
    app.key(KeyCode::Enter);
    assert!(app.status.contains("Event log export failed"));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), exported);
    app.key(KeyCode::Esc);
    assert!(app.edit.is_none());
}
