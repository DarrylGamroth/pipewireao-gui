use egui;

use super::{QueryRegion, ScalarFrame, Viewport, scale::Normalization};
use crate::operator_view::ScalarColormap;

pub const DEFAULT_SCALE_PERCENTILE: f64 = 99.99;
pub const SCALE_PERCENTILE_RANGE: std::ops::RangeInclusive<f64> = 50.01..=100.0;

pub(super) fn display_canvas_size(ui: &egui::Ui, readout_height: Option<f32>) -> egui::Vec2 {
    let available = ui.available_size_before_wrap();
    let footer = readout_height.map_or(0.0, |height| height + ui.spacing().item_spacing.y);
    egui::vec2(available.x.max(1.0), (available.y - footer).max(1.0))
}

pub(super) fn centered_query_region(width: u32, height: u32) -> QueryRegion {
    let min_x = width.saturating_mul(2) / 5;
    let min_y = height.saturating_mul(2) / 5;
    QueryRegion {
        min_x,
        min_y,
        max_x: (width.saturating_mul(3) / 5)
            .max(min_x.saturating_add(1))
            .min(width),
        max_y: (height.saturating_mul(3) / 5)
            .max(min_y.saturating_add(1))
            .min(height),
    }
}

pub(super) fn scale_range(frame: &dyn ScalarFrame, percentile: f64) -> (f64, f64) {
    let count = frame
        .validate()
        .expect("scalar frame was validated before selecting a scale");
    let mut values: Vec<_> = (0..count)
        .map(|index| frame.value(index))
        .filter(|value| value.is_finite())
        .collect();
    if values.is_empty() {
        return (0.0, 1.0);
    }
    let (mut black, mut white) = percentile_bounds(&mut values, percentile);
    if frame.integer_values() {
        black = black.round();
        white = white.round();
    }
    if black < white {
        (black, white)
    } else {
        (black, black + minimum_level_span(black))
    }
}

pub(crate) fn percentile_bounds(values: &mut [f64], percentile: f64) -> (f64, f64) {
    let percentile = if percentile.is_finite() {
        percentile.clamp(
            *SCALE_PERCENTILE_RANGE.start(),
            *SCALE_PERCENTILE_RANGE.end(),
        )
    } else {
        DEFAULT_SCALE_PERCENTILE
    };
    // Preserve the previous presets' symmetric lower/upper percentiles.
    // This is not the percentage of pixels retained between the cutoffs.
    let lower = (100.0 - percentile) / 100.0;
    let upper = percentile / 100.0;
    let black = select_quantile(values, lower);
    let white = select_quantile(values, upper);
    (black, white)
}

pub(crate) fn select_quantile(values: &mut [f64], probability: f64) -> f64 {
    let position = probability * (values.len() - 1) as f64;
    let lower = position.floor() as usize;
    let upper = position.ceil() as usize;
    // Select the rank on the inner side of the quantile. When interpolation
    // needs its neighbor, scan the smaller partition toward the tail.
    let (below, selected, above) = values.select_nth_unstable_by(
        if probability < 0.5 { upper } else { lower },
        f64::total_cmp,
    );
    if lower == upper {
        return *selected;
    }
    let (low, high) = if probability < 0.5 {
        (
            *below.iter().max_by(|a, b| a.total_cmp(b)).unwrap(),
            *selected,
        )
    } else {
        (
            *selected,
            *above.iter().min_by(|a, b| a.total_cmp(b)).unwrap(),
        )
    };
    let fraction = position - lower as f64;
    low * (1.0 - fraction) + high * fraction
}

pub(super) fn dragged_levels(
    black: f64,
    white: f64,
    total_delta: egui::Vec2,
    window_height: f32,
) -> (f64, f64) {
    let original_span = (white - black).abs().max(minimum_level_span(black));
    let step = original_span * (2.0 / f64::from(window_height.max(1.0)));

    // Vertical motion translates both levels; horizontal motion changes their
    // span. Both use the total displacement from the start of the drag.
    let start = black + f64::from(total_delta.y) * step;
    let end = white + f64::from(total_delta.y) * step;
    let midpoint = start.midpoint(end);
    let span = (end - start - f64::from(total_delta.x) * step).max(minimum_level_span(midpoint));
    (midpoint - span / 2.0, midpoint + span / 2.0)
}

pub(super) fn minimum_level_span(value: f64) -> f64 {
    f64::EPSILON.sqrt() * value.abs().max(1.0)
}

pub(crate) fn format_level(value: f64) -> String {
    if value.abs() >= 10_000.0 || (value != 0.0 && value.abs() < 0.01) {
        format!("{value:.3e}")
    } else {
        format!("{value:.3}")
            .trim_end_matches('0')
            .trim_end_matches('.')
            .to_owned()
    }
}

#[cfg(test)]
pub(super) use crate::scalar_viewport::fitted_size;

pub(super) fn viewport_for_region(region: QueryRegion, width: u32, height: u32) -> Viewport {
    Viewport {
        min_x: region.min_x as f32 / width as f32,
        min_y: region.min_y as f32 / height as f32,
        max_x: region.max_x as f32 / width as f32,
        max_y: region.max_y as f32 / height as f32,
    }
    .clamped()
}

pub(super) fn viewport_point(
    rect: egui::Rect,
    position: egui::Pos2,
    viewport: Viewport,
) -> egui::Pos2 {
    let x = ((position.x - rect.left()) / rect.width().max(f32::MIN_POSITIVE))
        .clamp(0.0, 1.0 - f32::EPSILON);
    let y = ((position.y - rect.top()) / rect.height().max(f32::MIN_POSITIVE))
        .clamp(0.0, 1.0 - f32::EPSILON);
    egui::pos2(
        viewport.min_x + x * viewport.width(),
        viewport.min_y + y * viewport.height(),
    )
}

pub(super) fn image_point(
    rect: egui::Rect,
    position: egui::Pos2,
    viewport: Viewport,
    width: u32,
    height: u32,
) -> [u32; 2] {
    let point = viewport_point(rect, position, viewport);
    [
        ((point.x * width as f32).floor() as u32).min(width.saturating_sub(1)),
        ((point.y * height as f32).floor() as u32).min(height.saturating_sub(1)),
    ]
}

pub(super) fn paint_query_region(
    ui: &egui::Ui,
    image_rect: egui::Rect,
    viewport: Viewport,
    region: QueryRegion,
    width: u32,
    height: u32,
) {
    let region_min_x = region.min_x as f32 / width as f32;
    let region_min_y = region.min_y as f32 / height as f32;
    let region_max_x = region.max_x as f32 / width as f32;
    let region_max_y = region.max_y as f32 / height as f32;
    if region_min_x >= viewport.max_x
        || region_min_y >= viewport.max_y
        || region_max_x <= viewport.min_x
        || region_max_y <= viewport.min_y
    {
        return;
    }
    let map_x =
        |x: f32| image_rect.left() + image_rect.width() * (x - viewport.min_x) / viewport.width();
    let map_y =
        |y: f32| image_rect.top() + image_rect.height() * (y - viewport.min_y) / viewport.height();
    let rect = egui::Rect::from_min_max(
        egui::pos2(map_x(region_min_x), map_y(region_min_y)),
        egui::pos2(map_x(region_max_x), map_y(region_max_y)),
    );
    ui.painter().with_clip_rect(image_rect).rect_stroke(
        rect,
        0.0,
        egui::Stroke::new(1.5_f32, egui::Color32::WHITE),
        egui::StrokeKind::Inside,
    );
}

pub(super) fn scalar_image(
    frame: &dyn ScalarFrame,
    colormap: &ScalarColormap,
    normalization: Option<Normalization>,
) -> Result<egui::ColorImage, String> {
    let count = frame.validate()?;
    let palette: [_; 256] = std::array::from_fn(|i| crate::colormap::sample(i as u8, colormap));
    let pixels = (0..count)
        .map(|index| {
            let value = frame.value(index);
            let level = normalization.map_or(0, |scale| scale.level(value));
            palette[usize::from(level)]
        })
        .collect();
    Ok(egui::ColorImage::new(
        [frame.columns() as usize, frame.rows() as usize],
        pixels,
    ))
}
