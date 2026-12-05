use pipewireao_gui::{
    operator_view::NativeShackHartmannLayout,
    view_panel::{SubapertureMeasurement, WfsReadout},
};
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Position, Rect},
    style::Color,
    symbols::Marker,
    widgets::{
        Paragraph, Wrap,
        canvas::{Canvas, Circle, Context, Line, Rectangle},
    },
};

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
        Layout::vertical([Constraint::Fill(1), Constraint::Length(5)]).areas(area)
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
        frame.render_widget(
            Paragraph::new(format!(
                "Subaperture {} / {}\nOrigin ({column}, {row})\nSlope X, Y  {slope} ({})\nFlux  {flux} {}\nValid  {valid}",
                selected + 1,
                layout.subaperture_origins.len(),
                readout.slope_units().unwrap_or_default(),
                readout.flux_units(),
            )).wrap(Wrap { trim: true }),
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
                    if show_flux && let Some(flux) = readout.flux_display(sample) {
                        context.draw(&Circle {
                            x,
                            y,
                            radius: size * (0.14 + 0.18 * f64::from(flux).sqrt()).min(0.45),
                            color: Color::LightYellow,
                        });
                    }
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
) -> Option<usize> {
    if !area.contains(position) {
        return None;
    }
    let [rows, columns] = layout.detector_shape.map(f64::from);
    let row = (f64::from(position.y - area.y) + 0.5) * rows / f64::from(area.height);
    let column = (f64::from(position.x - area.x) + 0.5) * columns / f64::from(area.width);
    let [height, width] = layout.subaperture_shape;
    layout.subaperture_origins.iter().position(|&[y, x]| {
        (f64::from(y)..f64::from(y + height)).contains(&row)
            && (f64::from(x)..f64::from(x + width)).contains(&column)
    })
}
