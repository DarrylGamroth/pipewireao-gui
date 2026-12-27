//! Terminal view of the same calibrated snapshot as the desktop monitor.
use crate::text_input::TextInput;
use crossterm::event::KeyCode;
use pipewireao_gui_native::satellite_spots::{
    Frame as Snapshot, Monitor, default_file, number, trend,
};
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Color, Stylize},
    text::Line,
    widgets::{Paragraph, Row, Table},
};

pub struct View {
    monitor: Monitor,
    path: TextInput,
    editing: bool,
    zoom: bool,
}

impl Default for View {
    fn default() -> Self {
        let file = default_file();
        Self {
            path: file.to_string_lossy().into_owned().into(),
            monitor: Monitor::new(file),
            editing: false,
            zoom: false,
        }
    }
}

impl View {
    pub fn handles(&self, key: KeyCode) -> bool {
        self.editing
            || matches!(
                key,
                KeyCode::Char('o' | 'v' | ' ')
                    | KeyCode::Left
                    | KeyCode::Right
                    | KeyCode::Esc
                    | KeyCode::F(8)
            )
    }

    pub fn key(&mut self, key: KeyCode) -> bool {
        if self.editing {
            match key {
                KeyCode::Esc => self.editing = false,
                KeyCode::Enter => {
                    self.monitor = Monitor::new(self.path.text().into());
                    self.editing = false;
                }
                _ => {
                    self.path.key(key, 4096);
                }
            }
        } else {
            match key {
                KeyCode::F(8) | KeyCode::Esc => return true,
                KeyCode::Char('o') => {
                    self.editing = true;
                    self.path.select_all();
                }
                KeyCode::Char('v') => self.zoom = !self.zoom,
                KeyCode::Left => self.monitor.inspect(self.monitor.lookback + 1),
                KeyCode::Right => self
                    .monitor
                    .inspect(self.monitor.lookback.saturating_sub(1)),
                KeyCode::Char(' ') => self.monitor.paused = !self.monitor.paused,
                _ => {}
            }
        }
        false
    }
    pub fn draw(&mut self, frame: &mut Frame<'_>, area: Rect) {
        self.monitor.poll();
        draw(frame, area, &self.monitor, self.zoom);
        if self.editing {
            let field = Rect::new(area.x, area.y, area.width, area.height.min(1));
            frame.render_widget(ratatui::widgets::Clear, field);
            self.path.draw(
                frame,
                field,
                "Snapshot · Enter to open  ",
                ratatui::style::Style::new(),
            );
        }
    }
}

fn draw(frame: &mut Frame<'_>, area: Rect, monitor: &Monitor, zoom: bool) {
    let data = monitor.frame.as_ref();
    let comparison = data.and_then(Snapshot::comparison);
    let alarms = data.and_then(Snapshot::alarms);
    let earlier = data.and_then(|d| d.previous(monitor.lookback));
    let [header, caption, alert, summary, prior, body] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(u16::from(alarms.is_some())),
        Constraint::Length(u16::from(comparison.is_some())),
        Constraint::Length(if earlier.is_some() { 2 } else { 0 }),
        Constraint::Fill(1),
    ])
    .areas(area);
    frame.render_widget(Line::raw(monitor.status()).bold(), header);
    let Some(data) = data else { return };
    if let Some(text) = earlier {
        frame.render_widget(
            Paragraph::new(text)
                .wrap(ratatui::widgets::Wrap { trim: true })
                .fg(Color::Cyan),
            prior,
        );
    }
    if let Some(text) = alarms {
        frame.render_widget(Line::raw(text).fg(Color::Yellow).bold(), alert);
    }
    if let Some(text) = comparison {
        frame.render_widget(Line::raw(text), summary);
    }
    frame.render_widget(Line::raw(data.caption()).dim(), caption);
    if zoom {
        details(frame, body, data, monitor.lookback);
        return;
    }
    let [image, table] = if body.width >= 92 {
        Layout::horizontal([Constraint::Fill(1), Constraint::Length(67)]).areas(body)
    } else {
        Layout::vertical([Constraint::Fill(1), Constraint::Length(18)]).areas(body)
    };
    detector(frame, image, data, None);
    let areas = Layout::vertical(vec![Constraint::Fill(1); data.families().count()]).split(table);
    for (n, (name, family)) in data.families().enumerate() {
        let color = [Color::Cyan, Color::Yellow][n];
        let [header, scale, values, mean] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Fill(1),
            Constraint::Length(1),
        ])
        .areas(areas[n]);
        frame.render_widget(
            Line::raw(format!("{name} · {}", family.geometry()))
                .fg(color)
                .bold(),
            header,
        );
        frame.render_widget(Line::raw(family.scale()), scale);
        let rows = family.spots.iter().enumerate().map(|(i, spot)| {
            Row::new(std::iter::once((i + 1).to_string()).chain(spot.cells(data.difference())))
        });
        frame.render_widget(
            Table::new(rows, [2, 10, 17, 9, 8, 14].map(Constraint::Length))
                .header(Row::new(pipewireao_gui_native::satellite_spots::ORDER_HEADERS).bold()),
            values,
        );
        frame.render_widget(
            Line::raw(format!(
                "Mean {}  {}",
                number(family.mean_flux),
                trend(&monitor.history, n, 44)
            ))
            .fg(color),
            mean,
        );
    }
}

fn details(frame: &mut Frame<'_>, body: Rect, data: &Snapshot, age: usize) {
    let [legend, orders, caption, plot] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Fill(1),
        Constraint::Length(1),
        Constraint::Fill(1),
    ])
    .areas(body);
    frame.render_widget(
        Line::raw("1–4 fit · × predicted · + current · ◇ history · v full frame"),
        legend,
    );
    let rows = Layout::vertical(vec![Constraint::Fill(1); data.families().count()]).split(orders);
    for (n, (_, family)) in data.families().enumerate() {
        let cells = Layout::horizontal([Constraint::Fill(1); 4]).split(rows[n]);
        for i in 0..4 {
            if let Some(crop) = data.cutout(family, i) {
                detector(frame, cells[i], data, Some((n, i, crop)));
            }
        }
    }
    let track = data.trajectory();
    frame.render_widget(Line::raw(track.label()), caption);
    let plot = if track.ellipse.is_empty() {
        plot
    } else {
        let [trail, inset] = Layout::horizontal([Constraint::Fill(1); 2]).areas(plot);
        let w = inset.height.saturating_mul(2).min(inset.width);
        let h = w / 2;
        if h > 0 {
            for &p in &track.ellipse {
                let [x, y] = track.zoom(p);
                let col = inset.x + (inset.width - w) / 2 + (x * f64::from(w - 1)).round() as u16;
                let row = inset.y + (y * f64::from(h - 1)).round() as u16;
                frame.buffer_mut()[(col, row)]
                    .set_char('•')
                    .set_fg(Color::Yellow);
            }
        }
        trail
    };
    let width = plot.height.saturating_mul(2).min(plot.width);
    let height = width / 2;
    if height == 0 {
        return;
    }
    let mut mark = |point, ch, color| {
        let [x, y] = track.position(point);
        let col = plot.x + (plot.width - width) / 2 + (x * f64::from(width - 1)).round() as u16;
        let row = plot.y + (y * f64::from(height - 1)).round() as u16;
        frame.buffer_mut()[(col, row)].set_char(ch).set_fg(color);
    };
    for (i, p) in track.trail.iter().rev().enumerate() {
        if let Some(p) = p {
            mark(*p, if age == i { '◇' } else { '·' }, Color::Cyan);
        }
    }
    for &p in &track.ellipse {
        mark(p, '•', Color::Yellow);
    }
    if let Some(p) = track.predicted {
        mark(p, '×', Color::Magenta);
    }
    if let Some(p) = track.current {
        mark(p, '+', Color::Cyan);
    }
}

fn detector(
    frame: &mut Frame<'_>,
    area: Rect,
    data: &Snapshot,
    crop: Option<(usize, usize, [usize; 3])>,
) {
    let [height, width] = data.shape;
    let (x0, y0, w, h) = match crop {
        Some((_, _, [x, y, size])) => (x, y, size, size),
        None => (0, 0, width, height),
    };
    let scale = (f64::from(area.width) / w as f64).min(2. * f64::from(area.height) / h as f64);
    let cols = (w as f64 * scale) as u16;
    let rows = (h as f64 * scale / 2.) as u16;
    if cols == 0 || rows == 0 {
        return;
    }
    let left = area.x + (area.width - cols) / 2;
    let top = area.y + (area.height - rows) / 2;
    let buf = frame.buffer_mut();
    for y in 0..rows {
        for x in 0..cols {
            let j = (usize::from(x) * w + w / 2) / usize::from(cols);
            let i = (usize::from(y) * h + h / 2) / usize::from(rows);
            let v = data.pixels[(i + y0) * width + j + x0];
            buf[(left + x, top + y)]
                .set_char(' ')
                .set_bg(Color::Rgb(v, v, v));
        }
    }
    let mut mark = |x: f64, y: f64, ch: char, color| {
        let x = x - x0 as f64;
        let y = y - y0 as f64;
        if !(0.5..w as f64 + 0.5).contains(&x) || !(0.5..h as f64 + 0.5).contains(&y) {
            return;
        }
        let col = ((x - 0.5) * f64::from(cols) / w as f64) as u16;
        let row = ((y - 0.5) * f64::from(rows) / h as f64) as u16;
        buf[(left + col, top + row)]
            .set_char(ch)
            .set_fg(color)
            .set_bg(Color::Black);
    };
    for (n, (_, family)) in data.families().enumerate() {
        let color = [Color::Cyan, Color::Yellow][n];
        for (i, o) in family.spots.iter().enumerate() {
            if crop.is_some_and(|(family, index, _)| (n, i) != (family, index)) {
                continue;
            }
            if let Some(p) = family.predicted_xy {
                mark(p[i][0], p[i][1], '×', Color::Magenta);
            }
            if o.status == "ok"
                && let (Some(x), Some(y)) = (o.x, o.y)
            {
                mark(x, y, ['1', '2', '3', '4'][i], color);
            }
        }
        if crop.is_none()
            && family.status == "ok"
            && let [Some(x), Some(y)] = family.center_xy
        {
            mark(x, y, '+', color);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{Terminal, backend::TestBackend};
    #[test]
    fn satellite_spots_wide_and_narrow() {
        let file = tempfile::NamedTempFile::new().unwrap();
        let mut packet = pipewireao_gui_native::satellite_spots::fixture();
        packet["row"]["history"] = serde_json::json!([{"sequence":43,"stage":"tilt","status":"ok","alarms":[],"center_xy":[4,2]},
                {"sequence":45,"status":"ok","alarms":["pointing"]}]);
        std::fs::write(file.path(), packet.to_string()).unwrap();
        let mut view = View::default();
        view.key(KeyCode::Char('o'));
        for ch in file.path().to_str().unwrap().chars() {
            view.key(KeyCode::Char(ch));
        }
        view.key(KeyCode::Enter);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !view.monitor.poll() {
            assert!(std::time::Instant::now() < deadline);
            std::thread::yield_now();
        }
        view.key(KeyCode::Left);
        assert!(view.monitor.paused);
        for (w, h) in [(122, 36), (74, 24), (8, 3)] {
            let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
            terminal
                .draw(|frame| view.draw(frame, frame.area()))
                .unwrap();
            if w > 70 {
                let rows = terminal
                    .backend()
                    .buffer()
                    .content()
                    .iter()
                    .map(|c| c.symbol())
                    .collect::<String>();
                assert!(rows.contains("pointing"));
                assert!(rows.contains("1/2 flagged"));
                assert!(rows.contains("Earlier #43 tilt"));
                assert!(rows.contains("Apodizer"));
                assert!(rows.contains("DM · ok"));
                assert!(rows.contains("0.400"));
            }
            view.key(KeyCode::Char('v'));
            terminal
                .draw(|frame| view.draw(frame, frame.area()))
                .unwrap();
            if w > 70 {
                let rows = terminal
                    .backend()
                    .buffer()
                    .content()
                    .iter()
                    .map(|c| c.symbol())
                    .collect::<String>();
                assert!(rows.contains("Center trail"));
                assert!(rows.contains("detector 1σ"));
                assert!(rows.contains("predicted"));
            }
            view.key(KeyCode::Char('v'));
        }
        view.key(KeyCode::Right);
        assert_eq!(view.monitor.lookback, 0);
        assert!(view.key(KeyCode::F(8)));
    }
}
