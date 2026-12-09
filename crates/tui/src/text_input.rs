use crossterm::event::KeyCode;
use ratatui::{Frame, layout::Rect, style::Style, text::Line, widgets::Paragraph};

#[derive(Clone, Debug, Default)]
pub struct TextInput {
    text: String,
    cursor: usize,
    selected: bool,
}

impl From<String> for TextInput {
    fn from(text: String) -> Self {
        Self {
            cursor: text.len(),
            text,
            selected: false,
        }
    }
}

impl From<&str> for TextInput {
    fn from(text: &str) -> Self {
        text.to_owned().into()
    }
}

impl TextInput {
    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn select_all(&mut self) {
        self.cursor = self.text.len();
        self.selected = true;
    }

    /// Returns true when the input changed.
    pub fn key(&mut self, key: KeyCode, limit: usize) -> bool {
        let previous = self.text[..self.cursor]
            .char_indices()
            .next_back()
            .map_or(0, |(index, _)| index);
        let next = self.cursor
            + self.text[self.cursor..]
                .chars()
                .next()
                .map_or(0, char::len_utf8);
        match key {
            KeyCode::Left | KeyCode::Right | KeyCode::Home | KeyCode::End => {
                self.cursor = match key {
                    KeyCode::Home => 0,
                    KeyCode::End => self.text.len(),
                    KeyCode::Left if self.selected => 0,
                    KeyCode::Right if self.selected => self.text.len(),
                    KeyCode::Left => previous,
                    _ => next,
                };
                self.selected = false;
                false
            }
            KeyCode::Backspace | KeyCode::Delete => {
                let (start, end) = if self.selected {
                    (0, self.text.len())
                } else if key == KeyCode::Backspace {
                    (previous, self.cursor)
                } else {
                    (self.cursor, next)
                };
                self.text.replace_range(start..end, "");
                self.cursor = start;
                self.selected = false;
                start != end
            }
            KeyCode::Char(character)
                if !character.is_control()
                    && (if self.selected { 0 } else { self.text.len() }) + character.len_utf8()
                        <= limit =>
            {
                if self.selected {
                    self.text.clear();
                    self.cursor = 0;
                    self.selected = false;
                }
                self.text.insert(self.cursor, character);
                self.cursor += character.len_utf8();
                true
            }
            _ => false,
        }
    }

    pub fn draw(&self, frame: &mut Frame<'_>, area: Rect, label: &str, style: Style) {
        if area.is_empty() {
            return;
        }
        let prefix = Line::raw(label);
        let text = Line::raw(self.text()).style(if self.selected {
            style.reversed()
        } else {
            style
        });
        // Reserve room for the current value and cursor, up to half of a narrow row.
        let value_width = text.width().saturating_add(1).max(8);
        let min_field_width = value_width.min(usize::from(area.width.div_ceil(2))) as u16;
        let label_width = prefix
            .width()
            .min(usize::from(area.width - min_field_width)) as u16;
        let mut prompt = Rect::new(area.x, area.y, label_width, 1);
        let field = Rect::new(prompt.right(), area.y, area.width - label_width, 1);
        if prefix.width() > usize::from(label_width) {
            prompt.width = label_width.saturating_sub(2);
            if label_width >= 2 {
                frame.render_widget("… ", Rect::new(prompt.right(), area.y, 2, 1));
            }
        }
        frame.render_widget(prefix, prompt);
        let cursor = Line::raw(&self.text[..self.cursor]).width() as u16;
        let scroll = cursor.saturating_sub(field.width - 1);
        frame.render_widget(Paragraph::new(text).scroll((0, scroll)), field);
        frame.set_cursor_position((field.x + (cursor - scroll), field.y));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn narrow_amplitude_prompt_leaves_room_for_the_signed_value() {
        use ratatui::{Terminal, backend::TestBackend, layout::Position};

        let mut input = TextInput::from("0");
        input.select_all();
        let mut terminal = Terminal::new(TestBackend::new(36, 1)).unwrap();
        let draw = |terminal: &mut Terminal<TestBackend>, input: &TextInput, width| {
            terminal
                .draw(|frame| {
                    input.draw(
                        frame,
                        Rect::new(1, 0, width, 1),
                        "Amplitude (nm OPD)  ",
                        Style::new(),
                    );
                })
                .unwrap();
            terminal
                .backend()
                .buffer()
                .content
                .iter()
                .map(|cell| cell.symbol())
                .collect::<String>()
        };

        assert!(draw(&mut terminal, &input, 34).starts_with(" Amplitude (nm OPD)  0"));
        assert_eq!(
            terminal.get_cursor_position().unwrap(),
            Position::new(22, 0)
        );
        assert!(input.key(KeyCode::Char('5'), 20));
        assert!(draw(&mut terminal, &input, 34).starts_with(" Amplitude (nm OPD)  5"));
        assert!(draw(&mut terminal, &input, 12).starts_with(" Ampl… 5"));
        assert_eq!(terminal.get_cursor_position().unwrap(), Position::new(8, 0));
        let mut input = TextInput::from("-12.345679");
        input.select_all();
        assert!(draw(&mut terminal, &input, 28).contains(" -12.345679"));
        draw(&mut terminal, &input, 1);
        assert_eq!(terminal.get_cursor_position().unwrap(), Position::new(1, 0));
    }

    #[test]
    fn edits_in_place_and_replaces_prefilled_text_on_utf8_boundaries() {
        let mut input = TextInput::from("aé中");
        input.select_all();
        assert!(!input.key(KeyCode::Right, 20));
        input.key(KeyCode::Left, 20);
        assert!(input.key(KeyCode::Backspace, 20));
        assert_eq!(input.text(), "a中");
        input.key(KeyCode::Home, 20);
        assert!(input.key(KeyCode::Delete, 20));
        assert_eq!(input.text(), "中");
        input.key(KeyCode::End, 20);
        assert!(input.key(KeyCode::Char('é'), 20));
        assert_eq!(input.text(), "中é");
        input.select_all();
        assert!(!input.key(KeyCode::Char('中'), 2));
        assert!(input.key(KeyCode::Char('x'), 2));
        assert_eq!(input.text(), "x");
    }
}
