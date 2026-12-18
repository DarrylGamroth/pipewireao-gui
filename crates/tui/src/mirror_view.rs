use pipewireao_gui::view_panel::{ActuatorCorrectionRole, ClipSide, DeformableMirrorSample};
use ratatui::{
    Frame,
    layout::{Position, Rect},
    style::{Color, Stylize},
    text::{Line, Span},
    widgets::{Paragraph, Wrap},
};

use crate::{
    mirrors::Mirrors,
    view::{MapScale, PanelStyle, pad_sign},
};

const CLIPPED: [u8; 3] = [255, 0, 255];
const SELECTED: [u8; 3] = [255, 255, 0];

// Preserve case-sensitive symbols and instrument-specific axis names.
fn axis_title(label: &str) -> &str {
    match label {
        "source column" => "Source column",
        "source row" => "Source row",
        "column" => "Column",
        "row" => "Row",
        _ => label,
    }
}

pub fn draw_panel(
    frame: &mut Frame<'_>,
    panel: Rect,
    mirrors: &Mirrors,
    index: usize,
    style: PanelStyle,
) -> Option<Grid> {
    let block = style.data_block(
        mirrors.title(index),
        mirrors.status(index) == pipewireao_gui::view_panel::DATA_STALE,
    );
    let inner = block.inner(panel);
    frame.render_widget(block, panel);

    let display = mirrors.display(index);
    let Some(mut sample) = mirrors.sample(index) else {
        *display.meter.borrow_mut() = Default::default();
        frame.render_widget(
            Paragraph::new(mirrors.status(index)).wrap(Wrap { trim: true }),
            inner,
        );
        return None;
    };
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
    let unit = sample.display_unit(presentation);
    let opd = matches!(unit.label(), "µm OPD" | "nm OPD");
    let readout = |value: f64| {
        let value = unit.to_display(value);
        let magnitude = value.abs();
        pad_sign(
            if opd && (value == 0.0 || (1e-5..1e6).contains(&magnitude)) {
                format!("{value:.5}")
            } else {
                format!("{value:.4e}")
            },
        )
    };
    let value = sample
        .values
        .get(actuator)
        .map_or_else(|| "—".into(), |&value| readout(f64::from(value)));
    let count = sample.values.len();
    let feedback = sample.feedback(actuator);
    let feedback_available = sample.feedback(0).is_some();
    let show_roles = presentation.show_correction_roles && feedback_available;
    let selection = [
        (
            "Actuator",
            if position.is_some() {
                format!("{} / {count}", actuator + 1)
            } else {
                format!("{} unavailable", actuator + 1)
            },
        ),
        (axis_title(horizontal), column),
        (axis_title(vertical), row),
        ("Value", value),
        ("Units", unit.label().to_owned()),
    ];
    let mut measurements = Vec::new();
    let mut levels = None;
    if let Some([minimum, maximum, rms]) = sample.measurements() {
        if !mirrors.is_draft(index) && !show_roles {
            levels = sample.meter_levels(
                &mut display.meter.borrow_mut(),
                crate::meters::time(),
                presentation,
                [minimum, maximum, rms],
                limit,
            );
        }
        measurements.extend([
            ("RMS", readout(rms)),
            ("Minimum", readout(minimum)),
            ("Maximum", readout(maximum)),
        ]);
    }
    if levels.is_none() {
        *display.meter.borrow_mut() = Default::default();
    }
    if sample.feedback_declared() {
        measurements.insert(
            1.min(measurements.len()),
            (
                "Clipped",
                sample
                    .clipped_count()
                    .map_or_else(|| "—".into(), |count| count.to_string()),
            ),
        );
    }
    let (mut lines, first, meter_x) = readout_columns(
        crate::view::readout_rows(selection, if inner.width < 64 { 13 } else { 15 }),
        crate::view::readout_rows(measurements, 7),
        inner.width,
    );
    if let Some(feedback) = &feedback {
        let side = feedback.clipping.map_or("None", ClipSide::label);
        let role = feedback
            .correction_role
            .map_or("Unavailable", ActuatorCorrectionRole::label);
        lines.extend(crate::view::readout_rows(
            [("Correction role", role.into()), ("Clipping", side.into())],
            15,
        ));
    } else if sample.feedback_declared() {
        lines.extend(crate::view::readout_rows(
            [
                ("Correction role", "Unavailable".into()),
                ("Clipping", "Unavailable".into()),
            ],
            15,
        ));
    }
    if fit_unavailable {
        lines.push(Line::from(
            "Tip/tilt fit unavailable for these actuator samples.",
        ));
    }
    // Match the readout height for neighbouring products with and without feedback.
    let readout_rows = if inner.width >= 54 { 11 } else { 14 };
    let [details, map] = crate::view::map_regions(inner, readout_rows.max(lines.len() as u16 + 2));
    let display_limit = unit.to_display(limit.into());
    let label = if opd && (1e-3..1e6).contains(&display_limit) {
        format!("{display_limit:.3}")
    } else {
        format!("{display_limit:.3e}")
    };
    let lower = format!("-{label}");
    let upper = format!("+{label}");
    let colorbar = if show_roles {
        0
    } else {
        crate::view::side_colorbar_width(lower.len().max(upper.len()) as u16)
    };
    let mut grid = Grid::new(map, &sample, actuator, display.scale, colorbar);
    // A small map is easier to read with the bars next to their numbers.
    // Leave enough cells for both sides of the signed min/max track.
    let compact = map.height < 16 && details.width >= meter_x + 7;
    let vertical =
        levels
            .filter(|_| !compact)
            .zip(grid.as_mut())
            .is_some_and(|([range, rms], grid)| {
                crate::meters::beside(
                    frame,
                    map,
                    &mut grid.area,
                    colorbar,
                    &[("RMS", Some(rms)), ("Range", Some(range))],
                )
            });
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
        lines.push(horizontal_colorbar(limit, details.width, &lower, &upper));
    }
    let mut legend = vec![Span::raw("■ Selected").fg(rgb(SELECTED))];
    if feedback_available || (sample.feedback_declared() && mirrors.clipping_animating()) {
        legend.push(Span::raw("  ■ Clipped").fg(rgb(CLIPPED)));
    }
    lines.push(Line::from(legend));
    frame.render_widget(Paragraph::new(lines), details);
    if !vertical && let Some([range, rms]) = levels {
        let minimum = first + 1 + u16::from(sample.feedback_declared());
        for (row, level) in [(first, rms), (minimum, range)] {
            if row < details.height && meter_x < details.width {
                crate::meters::horizontal(
                    frame,
                    Rect::new(
                        details.x + meter_x,
                        details.y + row,
                        details.width - meter_x,
                        1,
                    ),
                    level,
                );
            }
        }
    }
    if let Some(grid) = &grid {
        draw_grid(frame, grid, &sample, actuator, limit, show_roles);
    }
    grid
}

fn readout_columns(
    mut left: Vec<Line<'static>>,
    right: Vec<Line<'static>>,
    available: u16,
) -> (Vec<Line<'static>>, u16, u16) {
    let compact = available < 64;
    let left_width = left
        .iter()
        .map(Line::width)
        .max()
        .unwrap_or_default()
        .max(if compact { 25 } else { 30 });
    let right_width = right.iter().map(Line::width).max().unwrap_or_default();
    let gap = if compact { 2 } else { 4 };
    // Report the first measurement row and the column beyond the longest value.
    let stacked = left_width + gap + right_width > usize::from(available);
    let (first, end) = if stacked {
        let first = left.len();
        left.extend(right);
        (first, right_width)
    } else {
        left.resize_with(left.len().max(right.len()), Line::default);
        for (line, right) in left.iter_mut().zip(right) {
            line.spans
                .push(Span::raw(" ".repeat(left_width + gap - line.width())));
            line.spans.extend(right.spans);
        }
        (0, left_width + gap + right_width)
    };
    (left, first as u16, (end + 1) as u16)
}

fn horizontal_colorbar(limit: f32, width: u16, lower: &str, upper: &str) -> Line<'static> {
    let label_width = lower.len() + upper.len() + 2;
    let steps = usize::from(width).saturating_sub(label_width).min(25);
    let mut spans = vec![Span::raw(format!("{lower} "))];
    spans.extend((0..steps).map(|step| {
        let value = if steps == 1 {
            0.0
        } else {
            (2.0 * step as f32 / (steps - 1) as f32 - 1.0) * limit
        };
        Span::raw("█").fg(rgb(value_color(value, limit)))
    }));
    spans.push(Span::raw(format!(" {upper}")));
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
    fn axis_titles_preserve_instrument_symbols() {
        for (key, expected) in [
            ("source column", "Source column"),
            ("source row", "Source row"),
            ("column", "Column"),
            ("row", "Row"),
            ("x", "x"),
            ("DM Y", "DM Y"),
        ] {
            assert_eq!(axis_title(key), expected);
        }
    }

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
