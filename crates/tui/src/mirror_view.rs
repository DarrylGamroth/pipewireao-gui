use pipewireao_gui::view_panel::DeformableMirrorSample;
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::Color,
    widgets::{Block, List, ListState, Paragraph, Wrap},
};

use crate::mirrors::Mirrors;

pub fn draw(frame: &mut Frame<'_>, area: Rect, mirrors: &Mirrors) {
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
    let list = List::new(titles.iter().map(String::as_str))
        .block(Block::bordered().title("Panels"))
        .highlight_style(ratatui::style::Style::new().reversed());
    frame.render_stateful_widget(list, navigation, &mut selected);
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
    draw_grid(frame, grid, &sample, mirrors.actuator, limit);
}

fn draw_grid(
    frame: &mut Frame<'_>,
    area: Rect,
    sample: &DeformableMirrorSample<'_>,
    selected: usize,
    limit: f64,
) {
    if area.is_empty() {
        return;
    }
    let [columns, rows] = sample.layout.grid_shape();
    let [column, row] = sample.layout.command_positions()[selected];
    let width = columns.min(usize::from(area.width));
    let height = rows.min(usize::from(area.height) * 2);
    let first_column = (column - 1).saturating_sub(width / 2).min(columns - width);
    let first_row = (row - 1).saturating_sub(height / 2).min(rows - height);
    let x = area.x + (area.width - width as u16) / 2;
    let y = area.y + (area.height - height.div_ceil(2) as u16) / 2;
    let buffer = frame.buffer_mut();
    for (index, (&[column, row], &value)) in sample
        .layout
        .command_positions()
        .iter()
        .zip(sample.values)
        .enumerate()
    {
        let (column, row) = (column - 1, row - 1);
        if !(first_column..first_column + width).contains(&column)
            || !(first_row..first_row + height).contains(&row)
        {
            continue;
        }
        let left = x + (column - first_column) as u16;
        let top = y + ((row - first_row) / 2) as u16;
        let cell = &mut buffer[(left, top)];
        let color = if index == selected {
            Color::Yellow
        } else {
            actuator_color(value, limit)
        };
        if (row - first_row).is_multiple_of(2) {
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
