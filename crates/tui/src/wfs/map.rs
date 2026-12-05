use pipewireao_gui::{
    operator_view::NativeShackHartmannLayout,
    view_panel::{SubapertureMeasurement, WfsReadout},
};
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Position, Rect},
    style::{Color, Stylize},
    symbols::Marker,
    text::{Line as TextLine, Span, Text},
    widgets::{
        Paragraph, Wrap,
        canvas::{Canvas, Circle, Context, Line, Rectangle},
    },
};

const SELECTED: Color = Color::Rgb(255, 255, 0);
const INVALID: Color = Color::LightRed;
const UNAVAILABLE: Color = Color::DarkGray;

pub(super) fn draw(
    frame: &mut Frame<'_>,
    area: Rect,
    readout: &WfsReadout,
    layout: &NativeShackHartmannLayout,
    samples: Option<&[SubapertureMeasurement]>,
    selected: usize,
    show_flux: bool,
) -> Rect {
    let [map, details] = if area.width >= 68 {
        Layout::horizontal([Constraint::Fill(1), Constraint::Length(30)]).areas(area)
    } else {
        Layout::vertical([
            Constraint::Fill(1),
            Constraint::Length(if show_flux { 9 } else { 5 }),
        ])
        .areas(area)
    };
    let flux_range = if show_flux {
        samples.and_then(flux_range)
    } else {
        None
    };
    if let Some(&[row, column]) = layout.subaperture_origins.get(selected) {
        let values = samples.and_then(|rows| rows.get(selected));
        let slope = values
            .and_then(|sample| sample.slope)
            .map_or_else(|| "—".into(), |[x, y]| format!("{x:.5}, {y:.5}"));
        let flux = values
            .and_then(|sample| sample.flux)
            .map_or_else(|| "—".into(), |value| format!("{value:.3}"));
        let valid = values.map_or("—", |sample| if sample.valid { "Yes" } else { "No" });
        let mut details_text = Text::raw(format!(
            "Subaperture {} / {}\nOrigin ({column}, {row})\nSlope X, Y  {slope} ({})\nFlux  {flux} {}\nValid  {valid}",
            selected + 1,
            layout.subaperture_origins.len(),
            readout.slope_units().unwrap_or_default(),
            readout.flux_units(),
        ));
        if show_flux {
            if let Some([low, high]) = flux_range {
                details_text.lines.push(flux_legend(low, high));
            }
            details_text.lines.push(TextLine::from(vec![
                Span::raw("■ Selected").fg(SELECTED),
                Span::raw("  ■ Invalid").fg(INVALID),
            ]));
        }
        frame.render_widget(
            Paragraph::new(details_text).wrap(Wrap { trim: true }),
            details,
        );
    }

    let [rows, columns] = layout.detector_shape.map(f64::from);
    // The two Braille columns and four Braille rows per cell have comparable
    // pitch on a terminal with character cells twice as tall as they are wide.
    let aspect = 2.0 * columns / rows;
    let width = map
        .width
        .min((f64::from(map.height) * aspect).round() as u16);
    let height = map
        .height
        .min((f64::from(map.width) / aspect).round() as u16);
    let map = Rect::new(
        map.x + (map.width - width) / 2,
        map.y + (map.height - height) / 2,
        width,
        height,
    );
    if map.is_empty() {
        return map;
    }

    if show_flux {
        draw_flux(frame, map, layout, samples, selected, flux_range);
        return map;
    }

    frame.render_widget(
        Canvas::default()
            .marker(Marker::Braille)
            .x_bounds([0.0, columns])
            .y_bounds([0.0, rows])
            .paint(|context| {
                let [height, width] = layout.subaperture_shape.map(f64::from);
                let size = width.min(height);
                for (index, &[row, column]) in layout.subaperture_origins.iter().enumerate() {
                    let x = f64::from(column);
                    let y = rows - f64::from(row) - height;
                    let color = if index == selected {
                        Color::Yellow
                    } else {
                        Color::Cyan
                    };
                    context.draw(&Rectangle {
                        x,
                        y,
                        width,
                        height,
                        color,
                    });
                    let Some(sample) = samples.and_then(|samples| samples.get(index)) else {
                        continue;
                    };
                    let x = x + width / 2.0;
                    let y = y + height / 2.0;
                    if sample.valid {
                        context.draw(&Circle {
                            x,
                            y,
                            radius: 0.09 * size,
                            color: Color::LightGreen,
                        });
                        if let Some([dx, dy]) = readout.slope_display(sample) {
                            let dx = f64::from(dx) * columns * 2.8;
                            let dy = -f64::from(dy) * rows * 2.8;
                            let scale = (dx.abs() / width).max(dy.abs() / height).max(0.36) / 0.36;
                            draw_arrow(context, [x, y], [dx / scale, dy / scale], size);
                        }
                    } else {
                        let radius = size * 0.21;
                        for dy in [-radius, radius] {
                            context.draw(&Line {
                                x1: x - radius,
                                y1: y - dy,
                                x2: x + radius,
                                y2: y + dy,
                                color: Color::LightRed,
                            });
                        }
                    }
                }
            }),
        map,
    );
    map
}

fn flux_range(samples: &[SubapertureMeasurement]) -> Option<[f64; 2]> {
    samples
        .iter()
        .filter(|sample| sample.valid)
        .filter_map(|sample| sample.flux.filter(|value| value.is_finite()))
        .map(f64::from)
        .map(|flux| [flux, flux])
        .reduce(|[low, high], [flux, _]| [low.min(flux), high.max(flux)])
}

fn flux_color(fraction: f64) -> Color {
    let channel =
        |low: u8, high: u8| (f64::from(low) + fraction * f64::from(high - low)).round() as u8;
    Color::Rgb(channel(42, 145), channel(63, 245), channel(153, 235))
}

fn subaperture_color(
    sample: Option<&SubapertureMeasurement>,
    selected: bool,
    range: Option<[f64; 2]>,
) -> Color {
    if selected {
        return SELECTED;
    }
    if sample.is_some_and(|sample| !sample.valid) {
        return INVALID;
    }
    match (sample.and_then(|sample| sample.flux), range) {
        (Some(flux), Some([low, high])) if flux.is_finite() => {
            let fraction = if low == high {
                0.5
            } else {
                ((f64::from(flux) - low) / (high - low)).clamp(0.0, 1.0)
            };
            flux_color(fraction)
        }
        _ => UNAVAILABLE,
    }
}

fn flux_legend(low: f64, high: f64) -> TextLine<'static> {
    if low == high {
        return TextLine::from(vec![
            Span::raw("█ ").fg(flux_color(0.5)),
            Span::raw(format!("{low:.1}")),
        ]);
    }
    let mut spans = vec![Span::raw(format!("{low:.1} "))];
    spans.extend((0..8).map(|index| Span::raw("█").fg(flux_color(f64::from(index) / 7.0))));
    spans.push(Span::raw(format!(" {high:.1}")));
    TextLine::from(spans)
}

fn draw_flux(
    frame: &mut Frame<'_>,
    map: Rect,
    layout: &NativeShackHartmannLayout,
    samples: Option<&[SubapertureMeasurement]>,
    selected: usize,
    range: Option<[f64; 2]>,
) {
    let [rows, columns] = layout.detector_shape;
    let [height, width] = layout.subaperture_shape;
    let pixels = frame.buffer_mut();
    // Rasterize in half cells so a subaperture has the same proportions as in
    // the slope map. Leave a gutter where there are enough pixels to do so.
    let span = |start, length, extent, cells| {
        let boundary = |edge| {
            (f64::from(edge) * f64::from(cells) / f64::from(extent) - 0.5)
                .ceil()
                .max(0.0) as u32
        };
        let first = boundary(start);
        let end = boundary(start + length);
        first..end - u32::from(end - first >= 3)
    };
    for (index, &[row, column]) in layout.subaperture_origins.iter().enumerate() {
        let color = subaperture_color(
            samples.and_then(|samples| samples.get(index)),
            index == selected,
            range,
        );
        let horizontal = span(column, width, columns, u32::from(map.width));
        for y in span(row, height, rows, u32::from(map.height) * 2) {
            for x in horizontal.clone() {
                let position = Position::new(map.x + x as u16, map.y + (y / 2) as u16);
                crate::view::paint_half(&mut pixels[position], y % 2 == 0, color);
            }
        }
    }
}

fn draw_arrow(context: &mut Context<'_>, [x, y]: [f64; 2], [dx, dy]: [f64; 2], size: f64) {
    let end = [x + dx, y + dy];
    let color = Color::LightGreen;
    context.draw(&Line {
        x1: x,
        y1: y,
        x2: end[0],
        y2: end[1],
        color,
    });
    let length = dx.hypot(dy);
    if length > size * 0.12 {
        let factor = (length * 0.4).min(size * 0.10) / length;
        for side in [-0.5, 0.5] {
            context.draw(&Line {
                x1: end[0],
                y1: end[1],
                x2: end[0] - (dx - dy * side) * factor,
                y2: end[1] - (dy + dx * side) * factor,
                color,
            });
        }
    }
}

pub(super) fn hit(
    layout: &NativeShackHartmannLayout,
    area: Rect,
    position: Position,
    show_flux: bool,
    selected: Option<usize>,
) -> Option<usize> {
    if !area.contains(position) {
        return None;
    }
    let [rows, columns] = layout.detector_shape.map(f64::from);
    let column = (f64::from(position.x - area.x) + 0.5) * columns / f64::from(area.width);
    let [height, width] = layout.subaperture_shape;
    let at = |offset| {
        let row = (f64::from(position.y - area.y) + offset) * rows / f64::from(area.height);
        layout.subaperture_origins.iter().position(|&[y, x]| {
            (f64::from(y)..f64::from(y + height)).contains(&row)
                && (f64::from(x)..f64::from(x + width)).contains(&column)
        })
    };
    if show_flux {
        match (at(0.25), at(0.75)) {
            (Some(upper), Some(lower)) if Some(upper) == selected => Some(lower),
            (upper, lower) => upper.or(lower),
        }
    } else {
        at(0.5)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{Terminal, backend::TestBackend};

    #[test]
    fn flux_map_colors_valid_subapertures_and_keeps_selection_clickable() {
        let layout = NativeShackHartmannLayout {
            expected_schema: "test".into(),
            detector_shape: [2, 3],
            subaperture_shape: [1, 1],
            subaperture_origins: vec![[0, 0], [1, 0], [0, 1], [0, 2], [1, 2]],
        };
        let samples = [
            (Some(2600.0), true),
            (Some(2700.0), true),
            (Some(9000.0), false),
            (Some(2650.0), true),
            (None, true),
        ]
        .map(|(flux, valid)| SubapertureMeasurement {
            flux,
            valid,
            slope: None,
        });
        let range = flux_range(&samples);
        assert_eq!(range, Some([2600.0, 2700.0]));

        let mut terminal = Terminal::new(TestBackend::new(3, 1)).unwrap();
        let area = Rect::new(0, 0, 3, 1);
        terminal
            .draw(|frame| draw_flux(frame, area, &layout, Some(&samples), 3, range))
            .unwrap();
        let cells = terminal.backend().buffer();
        assert_eq!(cells[(0, 0)].fg, flux_color(0.0));
        assert_eq!(cells[(0, 0)].bg, flux_color(1.0));
        assert_eq!(cells[(1, 0)].fg, INVALID);
        assert_eq!(cells[(2, 0)].fg, SELECTED);
        assert_eq!(cells[(2, 0)].bg, UNAVAILABLE);
        let position = Position::new(0, 0);
        assert_eq!(hit(&layout, area, position, true, None), Some(0));
        assert_eq!(hit(&layout, area, position, true, Some(0)), Some(1));
    }
}
