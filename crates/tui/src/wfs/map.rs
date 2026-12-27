use super::detector::{ColourScale, Raster};
use crate::view::MapScale;
use pipewireao_gui::{
    operator_view::NativeShackHartmannLayout,
    view_panel::{ShackHartmannFluxScale, SubapertureMeasurement, WfsReadout},
    workspace::WfsDisplay,
};
use ratatui::{
    Frame,
    layout::{Position, Rect},
    style::{Color, Stylize},
    text::{Line, Span},
    widgets::{Paragraph, Wrap},
};

const SELECTED: Color = Color::Rgb(255, 255, 0);
const INVALID: Color = {
    let [r, g, b] = ShackHartmannFluxScale::INVALID;
    Color::Rgb(r, g, b)
};
const UNAVAILABLE: Color = Color::DarkGray;
const FLUX_LABEL_WIDTH: usize = 10;

pub(super) struct Display<'a> {
    pub readout: &'a WfsReadout,
    pub layout: &'a NativeShackHartmannLayout,
    pub samples: Option<&'a [SubapertureMeasurement]>,
    pub detector: Option<Raster<'a>>,
    pub flux: &'a mut ColourScale,
    pub product: WfsDisplay,
    pub scale: MapScale,
}

pub(super) fn draw(frame: &mut Frame<'_>, area: Rect, display: Display<'_>) -> Rect {
    let Display {
        readout,
        layout,
        samples,
        detector,
        flux,
        product,
        scale,
    } = display;
    let selected = readout.selected();
    // An arrow needs a whole character row. Retain the six common fields
    // before spending additional rows on units and the legend.
    let slope_rows = map_rows(layout) / layout.subaperture_shape[0];
    let ideal_rows = u16::try_from(slope_rows).unwrap_or(u16::MAX);
    let slopes = product == WfsDisplay::Slopes;
    let details_height = if slopes {
        area.height.saturating_sub(ideal_rows).clamp(6, 11)
    } else {
        11
    };
    let [details, map_area] = crate::view::map_regions(area, details_height);
    let flux_range = if product == WfsDisplay::Flux {
        let automatic =
            samples.and_then(|rows| ShackHartmannFluxScale::from_samples(&flux.settings, rows));
        flux.automatic = automatic.map(ShackHartmannFluxScale::levels);
        ShackHartmannFluxScale::effective(&flux.settings, automatic)
    } else {
        None
    };
    let suffix = flux.settings.flux_normalization.suffix();
    let levels = detector.as_ref().and_then(|r| r.normalization);
    let labels = levels.map(|n| n.labels()).or_else(|| {
        flux_range
            .filter(|range| range.low < range.high)
            .map(|range| {
                (
                    flux_label(range.low, suffix),
                    flux_label(range.high, suffix),
                )
            })
    });
    let gradient = |fraction: f64| match &detector {
        Some(r) => rgb(r.palette.rgb((fraction * 255.0).round() as u8)),
        None => rgb(flux
            .settings
            .rgb(fraction, ShackHartmannFluxScale::gradient)),
    };
    // Reserve a fixed width so changing flux values cannot change map scale.
    let colorbar = if product == WfsDisplay::Flux || detector.is_some() {
        crate::view::side_colorbar_width(FLUX_LABEL_WIDTH as u16)
    } else {
        0
    };
    let mut map = if detector.is_some() && scale == MapScale::Fit {
        fit_detector(map_area, layout, colorbar)
    } else {
        fit_map(map_area, layout, scale, colorbar)
    };
    if slopes && !map.is_empty() && map.height < ideal_rows {
        map.height = ideal_rows.min(map_area.height);
        map.y = map_area.y + (map_area.height - map.height) / 2;
    }
    let readings = detector.as_ref().and_then(|d| d.readings.as_ref());
    let names = ["⟨F⟩", "xᵣₘₛ", "yᵣₘₛ", "‖s‖ᵣₘₛ"];
    let vertical = readings.is_some_and(|values| {
        let bars: [_; 4] = std::array::from_fn(|i| (names[i], values[i].1));
        crate::meters::beside(
            frame,
            map_area,
            &mut map,
            if labels.is_some() { colorbar } else { 0 },
            &bars,
        )
    });
    let side_colorbar = labels.as_ref().is_some_and(|(low, high)| {
        crate::view::side_colorbar(frame, map_area, &mut map, low, high, |from_top| {
            gradient(1.0 - f64::from(from_top))
        })
    });
    if !layout.subaperture_origins.is_empty() {
        let values = samples.and_then(|rows| rows.get(selected));
        let mut details_text = crate::view::readout_rows(readout.compact(values), 0);
        let left_width = details_text
            .iter()
            .take(4)
            .map(Line::width)
            .max()
            .unwrap_or(0) as u16;
        let start = details.x + left_width + 2;
        if !side_colorbar && let Some((low, high)) = &labels {
            let mut spans = vec![Span::raw(format!("{} ", low.trim()))];
            spans.extend((0..8).map(|i| Span::raw("█").fg(gradient(f64::from(i) / 7.0))));
            spans.push(Span::raw(format!(" {}", high.trim())));
            details_text.push(Line::from(spans));
        } else if let Some(ShackHartmannFluxScale { low, high, .. }) = flux_range
            && low == high
        {
            details_text.push(Line::from(vec![
                Span::raw("█ ").fg(gradient(0.5)),
                Span::raw(format!("{low:.1}{suffix}")),
            ]));
        } else if product == WfsDisplay::Flux
            && samples.is_some()
            && flux_range.is_none()
            && !suffix.is_empty()
        {
            details_text.push(Line::raw("Waiting for a positive median flux"));
        } else if (detector.is_some() && levels.is_none())
            || (product == WfsDisplay::Flux
                && samples.is_some()
                && flux_range.is_none()
                && flux.settings.scale == pipewireao_gui::array_display::Scale::Log)
        {
            details_text.push(Line::raw("No positive display range"));
        } else {
            details_text.push(Line::default());
        }
        if let Some(units) = readout.slope_units() {
            let (units, reference) = units.split_once(';').unwrap_or((units, ""));
            details_text.push(Line::from(format!("Slopes ({})", units.trim())));
            if !reference.trim().is_empty() {
                details_text.push(Line::from(reference.trim()));
            }
        }
        details_text.push(Line::from(format!("Flux ({})", readout.flux_units())));
        let mut key = vec![Span::raw("■ Selected").fg(SELECTED)];
        if let Some(image) = &detector
            && image.zoom > 1
        {
            key.push(Span::raw(format!("  Zoom {}×", image.zoom)));
        }
        if samples.is_some() && product != WfsDisplay::Detector {
            key.push(Span::raw("  ■ Invalid").fg(INVALID));
        }
        details_text.push(Line::from(key));
        frame.render_widget(
            Paragraph::new(details_text).wrap(Wrap { trim: true }),
            details,
        );
        if let Some(values) = readings {
            for (i, (number, level)) in values.iter().take(details.height as usize).enumerate() {
                let text = Line::raw(format!("{:<6} {number:>8}", names[i]));
                let y = details.y + i as u16;
                let width = text.width() as u16;
                if details.right().saturating_sub(start) >= width {
                    frame.render_widget(text, Rect::new(start, y, width, 1));
                    if !vertical && let Some(level) = level {
                        let x = start + width + 1;
                        crate::meters::horizontal(
                            frame,
                            Rect::new(x, y, details.right().saturating_sub(x), 1),
                            *level,
                        );
                    }
                }
            }
        }
    }

    if !map.is_empty() {
        match product {
            WfsDisplay::Flux => {
                let colors = flux_range.map(|range| range.colors(&flux.settings));
                draw_flux(
                    frame,
                    map,
                    layout,
                    samples,
                    selected,
                    colors.as_ref().map(|c| c as &dyn Fn(f32) -> [u8; 3]),
                );
            }
            WfsDisplay::Slopes => draw_slopes(frame, map, readout, layout, samples),
            WfsDisplay::Detector => match detector {
                Some(image) => draw_detector(frame, map, layout, image, selected),
                None => draw_flux(frame, map, layout, None, selected, None),
            },
        }
    }
    map
}

fn direction([x, y]: [f32; 2]) -> char {
    if x == 0.0 && y == 0.0 {
        return '·';
    }
    let octant = (y.atan2(x) / std::f32::consts::FRAC_PI_4).round() as i32;
    ['→', '↘', '↓', '↙', '←', '↖', '↑', '↗'][octant.rem_euclid(8) as usize]
}

fn draw_slopes(
    frame: &mut Frame<'_>,
    area: Rect,
    readout: &WfsReadout,
    layout: &NativeShackHartmannLayout,
    samples: Option<&[SubapertureMeasurement]>,
) {
    let [height, width] = layout.subaperture_shape;
    let rows = map_rows(layout);
    let columns = layout.detector_shape[1];
    let cells = frame.buffer_mut();
    let selected = readout.selected();
    // Paint the selected glyph last if two lenslets share a terminal cell.
    for index in (0..layout.subaperture_origins.len())
        .filter(|&i| i != selected)
        .chain([selected])
    {
        let Some(&[y, x]) = layout.subaperture_origins.get(index) else {
            continue;
        };
        let center = |start: u32, size: u32, extent: u32, length: u16| {
            ((f64::from(start) + f64::from(size) * 0.5) * f64::from(length) / f64::from(extent))
                as u16
        };
        let pos = Position::new(
            area.x + center(x, width, columns, area.width),
            area.y + center(y, height, rows, area.height),
        );
        let (glyph, color) = match samples.and_then(|s| s.get(index)) {
            Some(sample) if !sample.valid => ('×', INVALID),
            Some(sample) if let Some(vector) = readout.slope_display(sample) => {
                (direction(vector), Color::LightGreen)
            }
            _ => ('·', UNAVAILABLE),
        };
        cells[pos]
            .set_char(glyph)
            .set_fg(if selected == index { SELECTED } else { color });
    }
}

fn rgb([r, g, b]: [u8; 3]) -> Color {
    Color::Rgb(r, g, b)
}

/// Detector pixels are sampled directly, so Fit need not round down to
/// whole lenslet multiples as the subaperture maps do.
fn fit_detector(area: Rect, layout: &NativeShackHartmannLayout, bar: u16) -> Rect {
    if area.is_empty() {
        return Rect::default();
    }
    let aspect = 2.0 * f64::from(layout.detector_shape[1]) / f64::from(layout.detector_shape[0]);
    // Keep at least two samples across each lenslet when possible.
    // A narrow tile can use the horizontal legend instead.
    let lenslets = layout.detector_shape[1].div_ceil(layout.subaperture_shape[1]);
    let available =
        if u32::from(area.width.saturating_sub(bar)) >= lenslets.saturating_mul(2).max(16) {
            area.width - bar
        } else {
            area.width
        };
    let width = available
        .min((f64::from(area.height) * aspect).round() as u16)
        .max(1);
    let height = area
        .height
        .min((f64::from(width) / aspect).round() as u16)
        .max(1);
    Rect::new(
        area.x + (area.width - width) / 2,
        area.y + (area.height - height) / 2,
        width,
        height,
    )
}

// Rendering and mouse hit testing share the same bounded detector rectangle.
fn viewport(
    layout: &NativeShackHartmannLayout,
    selected: Option<usize>,
    zoom: u32,
) -> [[u32; 2]; 2] {
    let mut extent = layout.detector_shape;
    let mut start = [0; 2];
    if zoom > 1
        && let Some(origin) = selected.and_then(|i| layout.subaperture_origins.get(i))
    {
        for axis in 0..2 {
            let aperture = layout.subaperture_shape[axis];
            extent[axis] = extent[axis].div_ceil(zoom).max(aperture);
            start[axis] = origin[axis]
                .saturating_sub((extent[axis] - aperture) / 2)
                .min(layout.detector_shape[axis] - extent[axis]);
        }
    }
    [start, extent]
}

fn draw_detector(
    frame: &mut Frame<'_>,
    area: Rect,
    layout: &NativeShackHartmannLayout,
    raster: Raster<'_>,
    selected: usize,
) {
    let [[top, left], [rows, columns]] = viewport(layout, Some(selected), raster.zoom);
    let [height, width] = layout.subaperture_shape;
    // Project a one-sample outline, even when a detector pixel occupies
    // many terminal cells. Never flood a zoomed lenslet with marker colour.
    let span = |offset: u32, size: u32, count: u32, extent: u32| {
        let edge = |n: u32| (u64::from(n) * u64::from(count)).div_ceil(u64::from(extent)) as usize;
        let end = edge(offset + size);
        edge(offset).min(end.saturating_sub(1))..end
    };
    let region = layout.subaperture_origins.get(selected).map(|&[y, x]| {
        (
            span(x - left, width, u32::from(area.width), columns),
            span(y - top, height, 2 * u32::from(area.height), rows),
        )
    });
    paint_image(
        frame,
        area,
        raster,
        [[top, left], [rows, columns]],
        region,
        true,
    );
}

pub(super) fn scalar(
    frame: &mut Frame<'_>,
    area: Rect,
    raster: Raster<'_>,
    center: [f64; 2],
    markers: impl FnOnce(&mut dyn FnMut(pipewireao_gui::view_panel::focal_plane::Marker)),
) -> Rect {
    if area.is_empty() {
        return Rect::default();
    }
    let shape = raster.image.shape();
    let size = shape.map(|n| n.div_ceil(raster.zoom));
    let origin = std::array::from_fn(|i| {
        ((center[i] * f64::from(shape[i])) as u32)
            .saturating_sub(size[i] / 2)
            .min(shape[i] - size[i])
    });
    let aspect = 2. * f64::from(size[1]) / f64::from(size[0]);
    let width = area
        .width
        .saturating_sub(if area.width >= 28 { 12 } else { 0 })
        .min((aspect * f64::from(area.height)).round() as u16)
        .max(1);
    let height = area
        .height
        .min((f64::from(width) / aspect).round() as u16)
        .max(1);
    let mut map = Rect::new(
        area.x + (area.width - width) / 2,
        area.y + (area.height - height) / 2,
        width,
        height,
    );
    if let Some(n) = raster.normalization {
        let (low, high) = n.labels();
        crate::view::side_colorbar(frame, area, &mut map, &low, &high, |f| {
            rgb(raster.palette.rgb(((1. - f) * 255.).round() as u8))
        });
    }
    paint_image(frame, map, raster, [origin, size], None, false);
    markers(&mut |marker| {
        use pipewireao_gui::view_panel::focal_plane::Mark;
        let [r, g, b, _] = marker.color().to_array();
        let mut plot = |[x, y]: [f64; 2], symbol: char| {
            let col = (x - 0.5 - f64::from(origin[1])) / f64::from(size[1]);
            let row = (y - 0.5 - f64::from(origin[0])) / f64::from(size[0]);
            if (0.0..1.0).contains(&col) && (0.0..1.0).contains(&row) {
                let pos = (
                    map.x + (col * f64::from(map.width)) as u16,
                    map.y + (row * f64::from(map.height)) as u16,
                );
                frame.buffer_mut()[pos]
                    .set_char(symbol)
                    .set_fg(Color::Rgb(r, g, b))
                    .set_bg(Color::Black);
            }
        };
        match marker.kind {
            Mark::Prediction => plot(marker.xy, '×'),
            Mark::Invalid => plot(marker.xy, 'X'),
            Mark::Center => plot(marker.xy, '+'),
            Mark::Centroid(id) => plot(marker.xy, char::from_digit(id as u32, 10).unwrap_or('●')),
            Mark::Aperture(radius) => {
                for i in 0..48 {
                    let (dy, dx) = (std::f64::consts::TAU * f64::from(i) / 48.).sin_cos();
                    plot(
                        [marker.xy[0] + dx * radius, marker.xy[1] + dy * radius],
                        '·',
                    );
                }
            }
        }
    });
    map
}
fn paint_image(
    frame: &mut Frame<'_>,
    area: Rect,
    raster: Raster<'_>,
    [[top, left], [rows, columns]]: [[u32; 2]; 2],
    region: Option<(std::ops::Range<usize>, std::ops::Range<usize>)>,
    peak: bool,
) {
    // Peak binning preserves small lenslet spots at terminal resolution.
    let bins = |start: u32, extent: u32, count: u32| {
        (0..count).map(move |i| {
            let edge =
                |n: u32| start + (u64::from(n) * u64::from(extent) / u64::from(count)) as u32;
            edge(i)..edge(i + 1).max(edge(i) + 1)
        })
    };
    let cells = frame.buffer_mut();
    let palette: [_; 256] = std::array::from_fn(|i| rgb(raster.palette.rgb(i as u8)));
    for (j, ys) in bins(top, rows, u32::from(area.height) * 2).enumerate() {
        for (i, xs) in bins(left, columns, u32::from(area.width)).enumerate() {
            let selected_edge = region.as_ref().is_some_and(|(across, down)| {
                across.contains(&i)
                    && down.contains(&j)
                    && (i == across.start
                        || i + 1 == across.end
                        || j == down.start
                        || j + 1 == down.end)
            });
            let color = if selected_edge {
                SELECTED
            } else if !peak {
                let value = raster
                    .image
                    .value((ys.start + ys.end - 1) / 2, (xs.start + xs.end - 1) / 2);
                value
                    .zip(raster.normalization)
                    .map_or(UNAVAILABLE, |(v, n)| palette[usize::from(n.level(v))])
            } else {
                let value = ys
                    .clone()
                    .flat_map(|row| {
                        xs.clone()
                            .filter_map(move |col| raster.image.value(row, col))
                    })
                    .fold(0.0, f64::max);
                palette[raster
                    .normalization
                    .map_or(0, |n| usize::from(n.level(value)))]
            };
            let pos = Position::new(area.x + i as u16, area.y + (j / 2) as u16);
            crate::view::paint_half(&mut cells[pos], j % 2 == 0, color);
        }
    }
}

fn flux_label(value: f64, suffix: &str) -> String {
    let decimal = format!("{value:.1}{suffix}");
    if decimal.len() <= FLUX_LABEL_WIDTH {
        format!("{decimal:<FLUX_LABEL_WIDTH$}")
    } else {
        format!("{:<FLUX_LABEL_WIDTH$}", format!("{value:.3e}{suffix}"))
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

fn subaperture_color(
    sample: Option<&SubapertureMeasurement>,
    selected: bool,
    colors: Option<&dyn Fn(f32) -> [u8; 3]>,
) -> Color {
    if selected {
        return SELECTED;
    }
    if sample.is_some_and(|sample| !sample.valid) {
        return INVALID;
    }
    match (sample.and_then(|sample| sample.flux), colors) {
        (Some(flux), Some(color)) if flux.is_finite() => rgb(color(flux)),
        _ => UNAVAILABLE,
    }
}

fn draw_flux(
    frame: &mut Frame<'_>,
    map: Rect,
    layout: &NativeShackHartmannLayout,
    samples: Option<&[SubapertureMeasurement]>,
    selected: usize,
    colors: Option<&dyn Fn(f32) -> [u8; 3]>,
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
            colors,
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
    zoom: Option<u32>,
) -> Option<usize> {
    if !area.contains(position) {
        return None;
    }
    let [[top, left], [rows, columns]] = zoom.map_or(
        [[0, 0], [map_rows(layout), layout.detector_shape[1]]],
        |zoom| viewport(layout, selected, zoom),
    );
    let column = f64::from(left)
        + (f64::from(position.x - area.x) + 0.5) * f64::from(columns) / f64::from(area.width);
    let [height, width] = layout.subaperture_shape;
    let at = |offset| {
        let row = f64::from(top)
            + (f64::from(position.y - area.y) + offset) * f64::from(rows) / f64::from(area.height);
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
    fn compact_slopes_use_a_character_per_lenslet_row_and_keep_the_readout() {
        let mut views = super::super::tests::views().overlays()[0].clone();
        let pipewireao_gui::operator_view::OverlaySpec::ShackHartmannWavefrontSensor(sh) =
            &mut views
        else {
            unreachable!()
        };
        let layout = sh.native_layout.as_mut().unwrap();
        layout.detector_shape = [352, 352];
        layout.subaperture_shape = [22, 22];
        layout.subaperture_origins = (0..16).map(|i| [22 * i, 0]).collect();
        let readout = WfsReadout::new(&views).unwrap();
        let samples = (0..16)
            .map(|_| SubapertureMeasurement {
                valid: true,
                slope: Some([0.25, -0.5]),
                flux: Some(2001.0),
            })
            .collect::<Vec<_>>();
        let mut terminal = Terminal::new(TestBackend::new(40, 22)).unwrap();
        terminal
            .draw(|frame| {
                let map = draw(
                    frame,
                    frame.area(),
                    Display {
                        readout: &readout,
                        flux: &mut ColourScale::flux(),
                        layout: readout.shack_hartmann_layout().unwrap(),
                        samples: Some(&samples),
                        product: WfsDisplay::Slopes,
                        scale: MapScale::Compact,
                        detector: None,
                    },
                );
                assert_eq!(map.height, 16);
            })
            .unwrap();
        let text: String = terminal
            .backend()
            .buffer()
            .content
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert_eq!(text.matches('↗').count(), 16);
        for label in WfsReadout::LABELS {
            assert!(text.contains(label), "{label}");
        }
    }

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
        let settings = pipewireao_gui::array_display::ScaleSettings::flux();
        let range = ShackHartmannFluxScale::from_samples(&settings, &samples).unwrap();
        assert_eq!([range.low, range.high], [2600.0, 2700.0]);

        let mut terminal = Terminal::new(TestBackend::new(3, 1)).unwrap();
        let area = Rect::new(0, 0, 3, 1);
        terminal
            .draw(|frame| {
                draw_flux(
                    frame,
                    area,
                    &layout,
                    Some(&samples),
                    3,
                    Some(&range.colors(&settings)),
                )
            })
            .unwrap();
        let cells = terminal.backend().buffer();
        assert_eq!(cells[(0, 0)].fg, rgb([42, 63, 153]));
        assert_eq!(cells[(0, 0)].bg, rgb([145, 245, 235]));
        assert_eq!(cells[(1, 0)].fg, INVALID);
        assert_eq!(cells[(2, 0)].fg, SELECTED);
        assert_eq!(cells[(2, 0)].bg, UNAVAILABLE);
        let position = Position::new(0, 0);
        assert_eq!(hit(&layout, area, position, None, None), Some(0));
        assert_eq!(hit(&layout, area, position, Some(0), None), Some(1));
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
        assert_eq!(hit(&layout, fitted, fitted_bottom_row, None, None), Some(1));
        let samples = [Some(2600.0), Some(2700.0)].map(|flux| SubapertureMeasurement {
            flux,
            slope: None,
            valid: true,
        });
        let views = super::super::tests::views();
        let readout = WfsReadout::new(&views.overlays()[0]).unwrap();
        let mut map = Rect::default();
        let mut flux = ColourScale::flux();
        flux.settings.colormap = Some(pipewireao_gui::operator_view::ScalarColormap::Viridis);
        flux.settings.scale = pipewireao_gui::array_display::Scale::Power;
        // The second cell lies a quarter of the way from black to white.
        flux.settings
            .set_levels(pipewireao_gui::array_display::DisplayLevels {
                black: 2600.,
                white: 3000.,
            })
            .unwrap();
        let mut terminal = Terminal::new(TestBackend::new(96, 20)).unwrap();
        terminal
            .draw(|frame| {
                map = draw(
                    frame,
                    frame.area(),
                    Display {
                        readout: &readout,
                        flux: &mut flux,
                        layout: &layout,
                        samples: Some(&samples),
                        detector: None,
                        product: WfsDisplay::Flux,
                        scale: MapScale::Compact,
                    },
                );
            })
            .unwrap();
        assert_eq!((map.width, map.height), (16, 8));
        let cells = terminal.backend().buffer();
        let x = map.right() + 1;
        assert_eq!(cells[(x, map.y)].fg, rgb([253, 231, 37]));
        assert_eq!(cells[(x, map.bottom() - 1)].bg, rgb([68, 1, 84]));
        assert_eq!(
            // The 15th subaperture row occupies the upper half of the last cell.
            cells[(map.x, map.bottom() - 1)].fg,
            rgb(pipewireao_gui::operator_view::ScalarColormap::Viridis.rgb(128))
        );
        assert_eq!(hit(&layout, map, Position::new(x, map.y), None, None), None);
        let last_row = Position::new(map.x, map.bottom() - 1);
        assert_eq!(hit(&layout, map, last_row, None, None), Some(1));
        assert_eq!(hit(&layout, map, last_row, Some(1), None), Some(1));
    }
}
