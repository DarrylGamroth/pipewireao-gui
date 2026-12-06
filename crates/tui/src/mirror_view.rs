use pipewireao_gui::view_panel::{ActuatorCorrectionRole, ClipSide, DeformableMirrorSample};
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
    view::MapScale,
};

const CLIPPED: [u8; 3] = [255, 0, 255];
const SELECTED: [u8; 3] = [255, 255, 0];

pub fn regions(area: Rect, settings: bool) -> [Rect; 3] {
    let [navigation, content] =
        Layout::horizontal([Constraint::Percentage(30), Constraint::Fill(1)]).areas(area);
    if !settings {
        return [navigation, content, Rect::default()];
    }
    let [maps, settings] = if content.width >= 76 {
        Layout::horizontal([Constraint::Fill(1), Constraint::Length(36)]).areas(content)
    } else {
        Layout::vertical([Constraint::Fill(1), Constraint::Fill(1)]).areas(content)
    };
    [navigation, maps, settings]
}

pub fn slots(maps: Rect) -> usize {
    let columns = if maps.width >= 84 { 2 } else { 1 };
    let rows = if maps.height >= 24 { 2 } else { 1 };
    columns * rows
}

pub fn draw(frame: &mut Frame<'_>, area: Rect, mirrors: &Mirrors, mouse: &mut MouseTargets) {
    let [navigation, maps, _] = regions(area, mirrors.settings.is_some());
    let count = mirrors.panel_count();
    let titles = (0..count).map(|index| {
        let title = mirrors.title(index);
        if mirrors.is_pinned(index) {
            format!("* {title}")
        } else {
            title
        }
    });
    let mut selected =
        ListState::default().with_selected((count > 0).then_some(mirrors.selected()));
    let navigation_block = Block::bordered().title("Panels");
    let navigation_inner = navigation_block.inner(navigation);
    let list = List::new(titles)
        .block(navigation_block)
        .highlight_style(ratatui::style::Style::new().reversed());
    frame.render_stateful_widget(list, navigation, &mut selected);
    mouse.list(
        navigation_inner,
        MouseList::Mirrors,
        selected.offset(),
        count,
    );
    let visible = mirrors.visible_panels();
    if visible.is_empty() {
        frame.render_widget(
            Paragraph::new("Open a view configuration with live DM panels using --view-config.")
                .block(Block::bordered().title("Deformable mirrors"))
                .wrap(Wrap { trim: true }),
            maps,
        );
        return;
    }

    let columns = if maps.width >= 84 && visible.len() > 1 {
        2
    } else {
        1
    };
    let row_count = visible.len().div_ceil(columns);
    let rows = Layout::vertical(vec![Constraint::Fill(1); row_count]).split(maps);
    for (panels, area) in visible.chunks(columns).zip(rows.iter().copied()) {
        let cells = Layout::horizontal(vec![Constraint::Fill(1); panels.len()]).split(area);
        for (&index, cell) in panels.iter().zip(cells.iter().copied()) {
            let grid = draw_panel(frame, cell, mirrors, index);
            mouse.panels.push((index, cell, grid));
        }
    }
}

fn draw_panel(frame: &mut Frame<'_>, panel: Rect, mirrors: &Mirrors, index: usize) -> Option<Grid> {
    let title = Span::raw(mirrors.title(index));
    let title = if index == mirrors.selected() {
        title.reversed()
    } else {
        title
    };
    let block = Block::bordered().title(title);
    let inner = block.inner(panel);
    frame.render_widget(block, panel);

    let Some(mut sample) = mirrors.sample(index) else {
        frame.render_widget(
            Paragraph::new(mirrors.status(index)).wrap(Wrap { trim: true }),
            inner,
        );
        return None;
    };
    let display = mirrors.display(index);
    let presentation = &display.presentation;
    let (values, fitted) = sample.displayed_values(presentation);
    sample.values = &values;
    let fit_unavailable = presentation.remove_tip_tilt && !fitted;
    let actuator = mirrors.actuator(index);
    let limit = sample.display_limit(presentation);
    let position = sample.layout.command_positions().get(actuator);
    let [column, row] = position.map_or_else(
        || ["—".into(), "—".into()],
        |position| position.map(|coordinate| coordinate.to_string()),
    );
    let [horizontal, vertical] = sample.layout.axis_labels();
    let value = sample
        .values
        .get(actuator)
        .map_or_else(|| "—".into(), |value| format!("{value:.4e}"));
    let count = sample.values.len();
    let units = sample.units;
    let feedback = sample.feedback(actuator);
    let feedback_available = sample.feedback(0).is_some();
    let show_roles = presentation.show_correction_roles && feedback_available;
    let mut selection = vec![
        (
            "Actuator",
            if position.is_some() {
                format!("{} / {count}", actuator + 1)
            } else {
                format!("{} unavailable", actuator + 1)
            },
        ),
        (horizontal, column),
        (vertical, row),
        ("Value", value),
        ("Units", units.to_owned()),
    ];
    let mut measurements = Vec::new();
    if let Some([minimum, maximum, rms]) = sample.measurements() {
        measurements.extend([
            ("RMS", format!("{rms:.4e}")),
            ("Minimum", format!("{minimum:.4e}")),
            ("Maximum", format!("{maximum:.4e}")),
        ]);
    }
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
            .map_or("Unavailable", ActuatorCorrectionRole::label);
        selection.extend([
            ("Correction role", role.into()),
            ("Clipping", side.into()),
            ("Clipped", clipped.to_string()),
        ]);
    } else if sample.feedback_declared() {
        selection.extend([
            ("Correction role", "Unavailable".into()),
            ("Clipping", "Unavailable".into()),
        ]);
    }
    let mut lines = readout_columns(
        crate::view::readout_rows(selection),
        crate::view::readout_rows(measurements),
        inner.width,
    );
    if fit_unavailable {
        lines.push(Line::from(
            "Tip/tilt fit unavailable for these actuator samples.",
        ));
    }
    let map_height = (inner.height / 2).clamp(2, 6);
    let details_height = (lines.len() as u16 + 2).min(inner.height.saturating_sub(map_height));
    let [details, map] =
        Layout::vertical([Constraint::Length(details_height), Constraint::Fill(1)]).areas(inner);
    let lower = format!("{:+.3e}", -limit);
    let upper = format!("{limit:+.3e}");
    let colorbar = if show_roles {
        0
    } else {
        crate::view::side_colorbar_width(lower.len().max(upper.len()) as u16)
    };
    let mut grid = Grid::new(map, &sample, actuator, display.scale, colorbar);
    let side_colorbar = !show_roles
        && grid.as_mut().is_some_and(|grid| {
            crate::view::side_colorbar(frame, map, &mut grid.area, &lower, &upper, |from_top| {
                rgb(value_color((1.0 - 2.0 * from_top) * limit, limit))
            })
        });
    if show_roles {
        lines.push(Line::from(
            [
                ActuatorCorrectionRole::DirectlyControlled,
                ActuatorCorrectionRole::Extrapolated,
                ActuatorCorrectionRole::NoCorrection,
            ]
            .into_iter()
            .map(|role| Span::raw(format!("  {}", role.label())).fg(rgb(role_color(role))))
            .collect::<Vec<_>>(),
        ));
    } else if !side_colorbar {
        lines.push(horizontal_colorbar(limit, details.width));
    }
    let mut legend = vec![Span::raw("■ Selected").fg(rgb(SELECTED))];
    if feedback_available || mirrors.clipping_animating() {
        legend.push(Span::raw("  ■ Clipped").fg(rgb(CLIPPED)));
    }
    lines.push(Line::from(legend));
    frame.render_widget(Paragraph::new(lines), details);
    if let Some(grid) = &grid {
        draw_grid(frame, grid, &sample, actuator, limit, show_roles);
    }
    grid
}

fn readout_columns(
    mut left: Vec<Line<'static>>,
    right: Vec<Line<'static>>,
    available: u16,
) -> Vec<Line<'static>> {
    let left_width = left.iter().map(Line::width).max().unwrap_or_default();
    let right_width = right.iter().map(Line::width).max().unwrap_or_default();
    let gap = 4;
    if left_width + gap + right_width > usize::from(available) {
        left.extend(right);
    } else {
        left.resize_with(left.len().max(right.len()), Line::default);
        for (line, right) in left.iter_mut().zip(right) {
            line.spans
                .push(Span::raw(" ".repeat(left_width + gap - line.width())));
            line.spans.extend(right.spans);
        }
    }
    left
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
        Span::raw("█").fg(rgb(value_color(value, limit)))
    }));
    spans.push(Span::raw(upper));
    Line::from(spans)
}

pub struct Grid {
    pub area: Rect,
    first_column: usize,
    first_row: usize,
    columns: usize,
    rows: usize,
    scale: usize,
}

impl Grid {
    fn new(
        available: Rect,
        sample: &DeformableMirrorSample<'_>,
        selected: usize,
        map_scale: MapScale,
        colorbar: u16,
    ) -> Option<Self> {
        if available.is_empty() {
            return None;
        }
        let [columns, rows] = sample.layout.grid_shape();
        let positions = sample.layout.command_positions();
        let &[column, row] = positions.get(selected).unwrap_or(&positions[0]);
        let scale = map_scale.factor(available, [columns, rows], colorbar);
        let visible_columns = columns.min(usize::from(available.width) / scale);
        let visible_rows = rows.min(usize::from(available.height) * 2 / scale);
        let width = (visible_columns * scale) as u16;
        let rows_on_screen = (visible_rows * scale).div_ceil(2) as u16;
        Some(Self {
            area: Rect::new(
                available.x + (available.width - width) / 2,
                available.y + (available.height - rows_on_screen) / 2,
                width,
                rows_on_screen,
            ),
            first_column: (column - 1)
                .saturating_sub(visible_columns / 2)
                .min(columns - visible_columns),
            first_row: (row - 1)
                .saturating_sub(visible_rows / 2)
                .min(rows - visible_rows),
            columns: visible_columns,
            rows: visible_rows,
            scale,
        })
    }

    fn cell(&self, [column, row]: [usize; 2]) -> Option<[usize; 2]> {
        let column = (column - 1).checked_sub(self.first_column)?;
        let row = (row - 1).checked_sub(self.first_row)?;
        if column >= self.columns || row >= self.rows {
            return None;
        }
        Some([column * self.scale, row * self.scale])
    }

    pub fn actuator_at(
        &self,
        position: Position,
        positions: &[[usize; 2]],
        selected: usize,
    ) -> Option<usize> {
        if !self.area.contains(position) {
            return None;
        }
        let column = usize::from(position.x - self.area.x);
        let row = 2 * usize::from(position.y - self.area.y);
        let mut hits = [None; 2];
        for (index, &source) in positions.iter().enumerate() {
            if let Some([x, y]) = self.cell(source)
                && (x..x + self.scale).contains(&column)
            {
                for (half, hit) in hits.iter_mut().enumerate() {
                    if (y..y + self.scale).contains(&(row + half)) {
                        *hit = Some(index);
                    }
                }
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
        let Some([x, y]) = grid.cell(source) else {
            continue;
        };
        let role = if show_roles {
            sample
                .feedback(index)
                .and_then(|feedback| feedback.correction_role)
        } else {
            None
        };
        let color = actuator_color(
            value,
            limit,
            index == selected,
            show_roles,
            role,
            sample.clipping_level(index),
        );
        for y in y..y + grid.scale {
            for x in x..x + grid.scale {
                let position = Position::new(grid.area.x + x as u16, grid.area.y + (y / 2) as u16);
                crate::view::paint_half(&mut buffer[position], y % 2 == 0, color);
            }
        }
    }
}

fn actuator_color(
    value: f32,
    limit: f32,
    selected: bool,
    show_roles: bool,
    role: Option<ActuatorCorrectionRole>,
    clipping: f32,
) -> Color {
    let color = if selected {
        SELECTED
    } else if show_roles {
        role.map_or([192; 3], role_color)
    } else {
        value_color(value, limit)
    };
    rgb(std::array::from_fn(|channel| {
        let base = f32::from(color[channel]);
        (base + clipping * (f32::from(CLIPPED[channel]) - base)).round() as u8
    }))
}

fn rgb([red, green, blue]: [u8; 3]) -> Color {
    Color::Rgb(red, green, blue)
}

fn value_color(value: f32, limit: f32) -> [u8; 3] {
    let fraction = (value.abs() / limit).min(1.0);
    let end: [u8; 3] = if value < 0.0 {
        [55, 112, 211]
    } else {
        [221, 69, 51]
    };
    end.map(|channel| (232.0 + fraction * (f32::from(channel) - 232.0)).round() as u8)
}

fn role_color(role: ActuatorCorrectionRole) -> [u8; 3] {
    match role {
        ActuatorCorrectionRole::DirectlyControlled => [0, 255, 0],
        ActuatorCorrectionRole::Extrapolated => [0, 255, 255],
        ActuatorCorrectionRole::NoCorrection => [128; 3],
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
                    actuator_color(0.25, 0.8, selected, show_roles, None, 1.0),
                    rgb(CLIPPED)
                );
            }
        }
        assert_eq!(
            actuator_color(
                0.0,
                0.8,
                false,
                true,
                Some(ActuatorCorrectionRole::Extrapolated),
                0.0,
            ),
            Color::Rgb(0, 255, 255)
        );
        assert_eq!(
            actuator_color(0.25, 0.8, true, false, None, 0.5),
            Color::Rgb(255, 128, 128)
        );
    }
}
