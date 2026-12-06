use crate::view::MapScale;
use pipewireao_gui::{
    operator_view::NativeShackHartmannLayout,
    view_panel::{SubapertureMeasurement, WfsReadout},
};
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Position, Rect},
    style::{Color, Stylize},
    text::{Line, Span},
    widgets::{Paragraph, Wrap},
};

const SELECTED: Color = Color::Rgb(255, 255, 0);
const INVALID: Color = Color::LightRed;
const UNAVAILABLE: Color = Color::DarkGray;
const FLUX_LABEL_WIDTH: usize = 10;

pub(super) fn draw(
    frame: &mut Frame<'_>,
    area: Rect,
    readout: &WfsReadout,
    layout: &NativeShackHartmannLayout,
    samples: Option<&[SubapertureMeasurement]>,
    selected: usize,
    scale: MapScale,
) -> Rect {
    let [map_area, details] = if area.width >= 72 {
        Layout::horizontal([Constraint::Fill(1), Constraint::Length(36)]).areas(area)
    } else {
        Layout::vertical([
            Constraint::Fill(1),
            Constraint::Length(12.min(area.height.saturating_sub(3))),
        ])
        .areas(area)
    };
    let flux_range = samples.and_then(flux_range);
    let labels = flux_range
        .filter(|[low, high]| low < high)
        .map(|[low, high]| (flux_label(low), flux_label(high)));
    // Reserve a fixed width so changing flux values cannot change map scale.
    let colorbar = crate::view::side_colorbar_width(FLUX_LABEL_WIDTH as u16);
    let mut map = fit_map(map_area, layout, scale, colorbar);
    let side_colorbar = labels.as_ref().is_some_and(|(low, high)| {
        crate::view::side_colorbar(frame, map_area, &mut map, low, high, |from_top| {
            flux_color(1.0 - f64::from(from_top))
        })
    });
    if let Some(&[row, column]) = layout.subaperture_origins.get(selected) {
        let values = samples.and_then(|rows| rows.get(selected));
        let [slope_x, slope_y] = values.and_then(|sample| sample.slope).map_or_else(
            || ["—".into(), "—".into()],
            |slopes| slopes.map(|slope| format!("{slope:.5}")),
        );
        let flux = values
            .and_then(|sample| sample.flux)
            .map_or_else(|| "—".into(), |value| format!("{value:.3}"));
        let valid = values.map_or("—", |sample| if sample.valid { "Yes" } else { "No" });
        let mut details_text = crate::view::readout_rows([
            (
                "Subaperture",
                format!("{} / {}", selected + 1, layout.subaperture_origins.len()),
            ),
            ("Origin", format!("({column}, {row})")),
            ("Slope X", slope_x),
            ("Slope Y", slope_y),
            ("Flux", flux),
            ("Valid", valid.into()),
        ]);
        if !side_colorbar && let Some([low, high]) = flux_range {
            details_text.push(flux_legend(low, high));
        }
        details_text.push(Line::default());
        if let Some(units) = readout.slope_units() {
            let (units, reference) = units.split_once(';').unwrap_or((units, ""));
            details_text.push(Line::from(format!("Slopes ({})", units.trim())));
            if !reference.trim().is_empty() {
                details_text.push(Line::from(reference.trim()));
            }
        }
        details_text.push(Line::from(format!("Flux ({})", readout.flux_units())));
        details_text.push(Line::from(vec![
            Span::raw("■ Selected").fg(SELECTED),
            Span::raw("  ■ Invalid").fg(INVALID),
        ]));
        frame.render_widget(
            Paragraph::new(details_text).wrap(Wrap { trim: true }),
            details,
        );
    }

    if !map.is_empty() {
        draw_flux(frame, map, layout, samples, selected, flux_range);
    }
    map
}

fn flux_label(value: f64) -> String {
    let decimal = format!("{value:.1}");
    if decimal.len() <= FLUX_LABEL_WIDTH {
        format!("{decimal:<FLUX_LABEL_WIDTH$}")
    } else {
        format!("{value:<FLUX_LABEL_WIDTH$.3e}")
    }
}

fn fit_map(area: Rect, layout: &NativeShackHartmannLayout, scale: MapScale, colorbar: u16) -> Rect {
    let columns = layout.detector_shape[1];
    let rows = map_rows(layout);
    // At full size, one square half-cell per subaperture fits regular grids.
    let [aperture_height, aperture_width] = layout.subaperture_shape;
    let width = u32::from(area.width).min(columns.div_ceil(aperture_width));
    let height = u32::from(area.height).min(rows / (2 * aperture_height));
    // A terminal cell is about twice as tall as it is wide.
    let aspect = 2.0 * f64::from(columns) / f64::from(rows);
    let fitted_width = width.min((f64::from(height) * aspect).round() as u32) as u16;
    let fitted_height = height.min((f64::from(width) / aspect).round() as u32) as u16;
    if fitted_width == 0 || fitted_height == 0 {
        return Rect::default();
    }
    let factor = scale.factor(
        area,
        [usize::from(fitted_width), 2 * usize::from(fitted_height)],
        colorbar,
    ) as u16;
    let fitted_width = fitted_width * factor;
    let fitted_height = fitted_height * factor;
    Rect::new(
        area.x + (area.width - fitted_width) / 2,
        area.y + (area.height - fitted_height) / 2,
        fitted_width,
        fitted_height,
    )
}

fn map_rows(layout: &NativeShackHartmannLayout) -> u32 {
    // Pad the last half-cell for a grid with an odd number of subaperture rows.
    let detector_rows_per_cell = 2 * layout.subaperture_shape[0];
    layout.detector_shape[0].next_multiple_of(detector_rows_per_cell)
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

fn flux_legend(low: f64, high: f64) -> Line<'static> {
    if low == high {
        return Line::from(vec![
            Span::raw("█ ").fg(flux_color(0.5)),
            Span::raw(format!("{low:.1}")),
        ]);
    }
    let mut spans = vec![Span::raw(format!("{low:.1} "))];
    spans.extend((0..8).map(|index| Span::raw("█").fg(flux_color(f64::from(index) / 7.0))));
    spans.push(Span::raw(format!(" {high:.1}")));
    Line::from(spans)
}

fn draw_flux(
    frame: &mut Frame<'_>,
    map: Rect,
    layout: &NativeShackHartmannLayout,
    samples: Option<&[SubapertureMeasurement]>,
    selected: usize,
    range: Option<[f64; 2]>,
) {
    let rows = map_rows(layout);
    let columns = layout.detector_shape[1];
    let [height, width] = layout.subaperture_shape;
    let pixels = frame.buffer_mut();
    // Rasterize adjacent subapertures without gaps between their detector bounds.
    let span = |start, length, extent, cells| {
        let boundary = |edge| {
            (f64::from(edge) * f64::from(cells) / f64::from(extent) - 0.5)
                .ceil()
                .max(0.0) as u32
        };
        boundary(start)..boundary(start + length)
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

pub(super) fn hit(
    layout: &NativeShackHartmannLayout,
    area: Rect,
    position: Position,
    selected: Option<usize>,
) -> Option<usize> {
    if !area.contains(position) {
        return None;
    }
    let rows = f64::from(map_rows(layout));
    let columns = f64::from(layout.detector_shape[1]);
    let column = (f64::from(position.x - area.x) + 0.5) * columns / f64::from(area.width);
    let [height, width] = layout.subaperture_shape;
    let at = |offset| {
        let row = (f64::from(position.y - area.y) + offset) * rows / f64::from(area.height);
        layout.subaperture_origins.iter().position(|&[y, x]| {
            (f64::from(y)..f64::from(y + height)).contains(&row)
                && (f64::from(x)..f64::from(x + width)).contains(&column)
        })
    };
    match (at(0.25), at(0.75)) {
        (Some(upper), Some(lower)) if Some(upper) == selected => Some(lower),
        (upper, lower) => upper.or(lower),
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
        assert_eq!(hit(&layout, area, position, None), Some(0));
        assert_eq!(hit(&layout, area, position, Some(0)), Some(1));
    }

    #[test]
    fn full_size_flux_map_can_show_a_colorbar_without_growing_the_grid() {
        let layout = NativeShackHartmannLayout {
            expected_schema: "test".into(),
            detector_shape: [330, 352],
            subaperture_shape: [22, 22],
            subaperture_origins: vec![[0, 0], [308, 0]],
        };
        let available = Rect::new(0, 0, 60, 20);
        let fitted = fit_map(available, &layout, MapScale::Fit, 10);
        assert_eq!((fitted.width, fitted.height), (32, 16));
        let fitted_bottom_row = Position::new(fitted.x + 1, fitted.y + 14);
        assert_eq!(hit(&layout, fitted, fitted_bottom_row, None), Some(1));
        let samples = [Some(2600.0), Some(2700.0)].map(|flux| SubapertureMeasurement {
            flux,
            slope: None,
            valid: true,
        });
        let views = super::super::tests::views();
        let readout = WfsReadout::new(&views.overlays()[0]).unwrap();
        let mut map = Rect::default();
        let mut terminal = Terminal::new(TestBackend::new(96, 20)).unwrap();
        terminal
            .draw(|frame| {
                map = draw(
                    frame,
                    frame.area(),
                    &readout,
                    &layout,
                    Some(&samples),
                    0,
                    MapScale::Compact,
                );
            })
            .unwrap();
        assert_eq!((map.width, map.height), (16, 8));
        let cells = terminal.backend().buffer();
        let x = map.right() + 1;
        assert_eq!(cells[(x, map.y)].fg, flux_color(1.0));
        assert_eq!(cells[(x, map.bottom() - 1)].bg, flux_color(0.0));
        assert_eq!(hit(&layout, map, Position::new(x, map.y), None), None);
        let last_row = Position::new(map.x, map.bottom() - 1);
        assert_eq!(hit(&layout, map, last_row, None), Some(1));
        assert_eq!(hit(&layout, map, last_row, Some(1)), Some(1));
    }
}
