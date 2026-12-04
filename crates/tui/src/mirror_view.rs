use pipewireao_gui::view_panel::{
    ActuatorCorrectionRole, ActuatorFeedback, ClipSide, DeformableMirrorSample,
};
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Position, Rect},
    style::{Color, Stylize},
    text::{Line, Span},
    widgets::{Block, List, ListState, Paragraph, Wrap},
};

use crate::{
    mirrors::Mirrors,
    mouse::{List as MouseList, MouseTargets},
};

const CLIPPED_COLOR: Color = Color::Magenta;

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
    let [details, map] =
        Layout::vertical([Constraint::Length(5), Constraint::Fill(1)]).areas(inner);
    let [minimum, maximum, rms] = sample.measurements().expect("validated mirror sample");
    let limit = sample.symmetric_limit();
    let [column, row] = sample.layout.command_positions()[mirrors.actuator];
    let [horizontal, vertical] = sample.layout.axis_labels();
    let value = sample.values[mirrors.actuator];
    let count = sample.values.len();
    let units = sample.units;
    let feedback = sample.feedback(mirrors.actuator);
    let show_roles = mirrors.show_correction_roles() && feedback.is_some();
    let mut grid = Grid::new(map, &sample, mirrors.actuator);
    let side_colorbar = !show_roles
        && grid
            .as_mut()
            .is_some_and(|grid| draw_side_colorbar(frame, map, grid, limit));
    let mut lines = vec![
        Line::from(format!(
            "Actuator {} / {count} · {horizontal} {column}, {vertical} {row} · {value:.4e} {units}",
            mirrors.actuator + 1
        )),
        Line::from(format!(
            "RMS {rms:.4e} · Min {minimum:.4e} · Max {maximum:.4e} {units}"
        )),
    ];
    if let Some(feedback) = &feedback {
        let clipped = (0..count)
            .filter(|&index| {
                sample
                    .feedback(index)
                    .is_some_and(|feedback| feedback.clipping.is_some())
            })
            .count();
        let side = feedback.clipping.map_or("None", ClipSide::label);
        let role = feedback
            .correction_role
            .map_or("Correction role unavailable", ActuatorCorrectionRole::label);
        lines.push(Line::from(format!(
            "{role} · Clipping {side} · {clipped} clipped",
        )));
    } else if sample.feedback_declared() {
        lines.push(Line::from("Correction roles and clipping unavailable"));
    }
    if show_roles {
        lines.push(Line::from(
            [
                ActuatorCorrectionRole::DirectlyControlled,
                ActuatorCorrectionRole::Extrapolated,
                ActuatorCorrectionRole::NoCorrection,
            ]
            .into_iter()
            .map(|role| Span::raw(format!("  {}", role.label())).fg(role_color(role)))
            .collect::<Vec<_>>(),
        ));
    } else if !side_colorbar {
        lines.push(horizontal_colorbar(limit, details.width));
    }
    let mut legend = vec![Span::raw("■ Selected").yellow()];
    if feedback.is_some() {
        legend.push(Span::raw("  ■ Clipped").fg(CLIPPED_COLOR));
    }
    lines.push(Line::from(legend));
    frame.render_widget(Paragraph::new(lines), details);
    if let Some(grid) = grid {
        draw_grid(frame, &grid, &sample, mirrors.actuator, limit, show_roles);
        mouse.grid = Some(grid);
    }
}

fn draw_side_colorbar(frame: &mut Frame<'_>, available: Rect, grid: &mut Grid, limit: f32) -> bool {
    let upper = format!("{limit:+.3e}");
    let lower = format!("{:+.3e}", -limit);
    let label_width = upper.len().max(lower.len()) as u16;
    let bar_width = 2;
    let extra_width = bar_width + 2 + label_width;
    if grid.area.height < 2 || available.width - grid.area.width < extra_width {
        return false;
    }

    // Center the pair without changing the visible actuator window.
    grid.area.x -= extra_width / 2;
    let x = grid.area.right() + 1;
    let y = grid.area.y;
    let last = 2.0 * f32::from(grid.area.height) - 1.0;
    let color = |step: f32| value_color((1.0 - 2.0 * step / last) * limit, limit);
    let buffer = frame.buffer_mut();
    for row in 0..grid.area.height {
        let step = 2.0 * f32::from(row);
        for column in 0..bar_width {
            buffer[(x + column, y + row)]
                .set_char('▀')
                .set_fg(color(step))
                .set_bg(color(step + 1.0));
        }
    }
    let label_x = x + bar_width + 1;
    frame.render_widget(Line::from(upper), Rect::new(label_x, y, label_width, 1));
    frame.render_widget(
        Line::from(lower),
        Rect::new(label_x, grid.area.bottom() - 1, label_width, 1),
    );
    true
}

fn horizontal_colorbar(limit: f32, width: u16) -> Line<'static> {
    let lower = format!("{:+.3e} ", -limit);
    let upper = format!(" {limit:+.3e}");
    let label_width = lower.len() + upper.len();
    let steps = usize::from(width).saturating_sub(label_width).min(25);
    let mut spans = vec![Span::raw(lower)];
    spans.extend((0..steps).map(|step| {
        let value = if steps == 1 {
            0.0
        } else {
            (2.0 * step as f32 / (steps - 1) as f32 - 1.0) * limit
        };
        Span::raw("█").fg(value_color(value, limit))
    }));
    spans.push(Span::raw(upper));
    Line::from(spans)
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
    limit: f32,
    show_roles: bool,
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
        let color = actuator_color(
            value,
            limit,
            index == selected,
            show_roles,
            sample.feedback(index),
        );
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

fn actuator_color(
    value: f32,
    limit: f32,
    selected: bool,
    show_roles: bool,
    feedback: Option<ActuatorFeedback>,
) -> Color {
    if feedback
        .as_ref()
        .is_some_and(|feedback| feedback.clipping.is_some())
    {
        CLIPPED_COLOR
    } else if selected {
        Color::Yellow
    } else if show_roles {
        feedback
            .and_then(|feedback| feedback.correction_role)
            .map_or(Color::Gray, role_color)
    } else {
        value_color(value, limit)
    }
}

fn value_color(value: f32, limit: f32) -> Color {
    let fraction = (value.abs() / limit).min(1.0);
    let end: [u8; 3] = if value < 0.0 {
        [55, 112, 211]
    } else {
        [221, 69, 51]
    };
    let [r, g, b] =
        end.map(|channel| (232.0 + fraction * (f32::from(channel) - 232.0)).round() as u8);
    Color::Rgb(r, g, b)
}

fn role_color(role: ActuatorCorrectionRole) -> Color {
    match role {
        ActuatorCorrectionRole::DirectlyControlled => Color::Green,
        ActuatorCorrectionRole::Extrapolated => Color::Cyan,
        ActuatorCorrectionRole::NoCorrection => Color::DarkGray,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clipping_stays_visible_in_both_maps_and_on_the_selected_actuator() {
        for show_roles in [false, true] {
            for selected in [false, true] {
                assert_eq!(
                    actuator_color(
                        0.25,
                        0.8,
                        selected,
                        show_roles,
                        Some(ActuatorFeedback {
                            correction_role: None,
                            clipping: Some(ClipSide::Upper),
                        })
                    ),
                    CLIPPED_COLOR
                );
            }
        }
        assert_eq!(
            actuator_color(
                0.0,
                0.8,
                false,
                true,
                Some(ActuatorFeedback {
                    correction_role: Some(ActuatorCorrectionRole::Extrapolated),
                    clipping: None,
                })
            ),
            Color::Cyan
        );
        assert_ne!(actuator_color(0.8, 0.8, false, false, None), CLIPPED_COLOR);
    }
}
