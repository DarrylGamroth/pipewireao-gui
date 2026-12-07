use crossterm::event::KeyCode;

pub fn list_row(row: usize, count: usize, key: KeyCode) -> Option<usize> {
    let last = count.saturating_sub(1);
    match key {
        KeyCode::Up => Some(row.saturating_sub(1).min(last)),
        KeyCode::Down => Some(row.saturating_add(1).min(last)),
        KeyCode::Home => Some(0),
        KeyCode::End => Some(last),
        _ => None,
    }
}
