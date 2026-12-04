use pipewireao_gui::view_panel::DeformableMirrorSample;
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Position, Rect},
    style::Color,
    widgets::{Block, List, ListState, Paragraph, Wrap},
};

use crate::{
    mirrors::Mirrors,
    mouse::{List as MouseList, MouseTargets},
};

pub fn draw(frame: &mut Frame<'_>, area: Rect, mirrors: &Mirrors, mouse: &mut MouseTargets) {
    let [navigation, panel] =
        Layout::horizontal([Constraint::Percentage(30), Constraint::Fill(1)]).areas(area);
    let titles = mirrors.titles().collect::<Vec<_>>();
    let block = Block::bordered().title(
        titles
            .get(mirrors.selected())
            .map_or("Deformable mirrors", String::as_str),
    );
    let mut selected =
        ListState::default().with_selected((!titles.is_empty()).then_some(mirrors.selected()));
    let navigation_block = Block::bordered().title("Panels");
    let navigation_inner = navigation_block.inner(navigation);
    let list = List::new(titles.iter().map(String::as_str))
        .block(navigation_block)
        .highlight_style(ratatui::style::Style::new().reversed());
    frame.render_stateful_widget(list, navigation, &mut selected);
    mouse.list(
        navigation_inner,
        MouseList::Mirrors,
        selected.offset(),
        titles.len(),
    );
    let inner = block.inner(panel);
    frame.render_widget(block, panel);

    let Some(sample) = mirrors.sample() else {
        frame.render_widget(
            Paragraph::new(mirrors.status()).wrap(Wrap { trim: true }),
            inner,
        );
        return;
    };
    let [details, grid] =
        Layout::vertical([Constraint::Length(3), Constraint::Fill(1)]).areas(inner);
    let [minimum, maximum, rms] = sample.measurements().expect("validated mirror sample");
    let limit = maximum.abs().max(minimum.abs());
    let [column, row] = sample.layout.command_positions()[mirrors.actuator];
    let [horizontal, vertical] = sample.layout.axis_labels();
    let value = sample.values[mirrors.actuator];
    let count = sample.values.len();
    let units = sample.units;
    frame.render_widget(Paragraph::new(format!(
        "Actuator {} / {count} · {horizontal} {column}, {vertical} {row} · {value:.4e} {units}\nRMS {rms:.4e} · Min {minimum:.4e} · Max {maximum:.4e} {units}\nBlue −{limit:.3e} · White 0 · Red +{limit:.3e} · Yellow selected",
        mirrors.actuator + 1
    )), details);
    if let Some(grid) = Grid::new(grid, &sample, mirrors.actuator) {
        draw_grid(frame, &grid, &sample, mirrors.actuator, limit);
        mouse.grid = Some(grid);
    }
}

pub struct Grid {
    pub area: Rect,
    first_column: usize,
    first_row: usize,
    rows: usize,
}

impl Grid {
    fn new(available: Rect, sample: &DeformableMirrorSample<'_>, selected: usize) -> Option<Self> {
        if available.is_empty() {
            return None;
        }
        let [columns, rows] = sample.layout.grid_shape();
        let [column, row] = sample.layout.command_positions()[selected];
        let width = columns.min(usize::from(available.width));
        let height = rows.min(usize::from(available.height) * 2);
        let rows_on_screen = height.div_ceil(2) as u16;
        Some(Self {
            area: Rect::new(
                available.x + (available.width - width as u16) / 2,
                available.y + (available.height - rows_on_screen) / 2,
                width as u16,
                rows_on_screen,
            ),
            first_column: (column - 1).saturating_sub(width / 2).min(columns - width),
            first_row: (row - 1).saturating_sub(height / 2).min(rows - height),
            rows: height,
        })
    }

    fn cell(&self, [column, row]: [usize; 2]) -> Option<(Position, usize)> {
        let column = (column - 1).checked_sub(self.first_column)?;
        let row = (row - 1).checked_sub(self.first_row)?;
        if column >= usize::from(self.area.width) || row >= self.rows {
            return None;
        }
        Some((
            Position::new(self.area.x + column as u16, self.area.y + (row / 2) as u16),
            row % 2,
        ))
    }

    pub fn actuator_at(
        &self,
        position: Position,
        positions: &[[usize; 2]],
        selected: usize,
    ) -> Option<usize> {
        let mut hits = [None; 2];
        for (index, &source) in positions.iter().enumerate() {
            if let Some((cell, half)) = self.cell(source)
                && cell == position
            {
                hits[half] = Some(index);
            }
        }
        match hits {
            [Some(upper), Some(lower)] if selected == upper => Some(lower),
            [upper, lower] => upper.or(lower),
        }
    }
}

fn draw_grid(
    frame: &mut Frame<'_>,
    grid: &Grid,
    sample: &DeformableMirrorSample<'_>,
    selected: usize,
    limit: f64,
) {
    let buffer = frame.buffer_mut();
    for (index, (&source, &value)) in sample
        .layout
        .command_positions()
        .iter()
        .zip(sample.values)
        .enumerate()
    {
        let Some((position, half)) = grid.cell(source) else {
            continue;
        };
        let cell = &mut buffer[position];
        let color = if index == selected {
            Color::Yellow
        } else {
            actuator_color(value, limit)
        };
        if half == 0 {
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
}

fn actuator_color(value: f32, limit: f64) -> Color {
    let fraction = if limit > 0.0 {
        f64::from(value).abs() / limit
    } else {
        0.0
    };
    let end = if value < 0.0 {
        [55, 112, 211]
    } else {
        [221, 69, 51]
    };
    let [r, g, b] =
        end.map(|channel| (232.0 + fraction * (f64::from(channel) - 232.0)).round() as u8);
    Color::Rgb(r, g, b)
}
