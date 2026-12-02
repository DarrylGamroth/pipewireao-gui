//! Display-only tensor-product cubic B-spline filtering of source-grid values.
//!
//! The nonnegative four-tap basis follows GPU Gems 2, chapter 20, equation 6:
//! https://developer.nvidia.com/gpugems/gpugems2/part-iii-high-quality-rendering/chapter-20-fast-third-order-texture-filtering
//! No interpolating prefilter is applied. Missing/nonfinite samples and known dead actuators are omitted
//! and remaining weights normalized; the raw source values are never changed.

use std::collections::HashMap;

use super::super::input::{ActuatorHealth, ActuatorMapInput, ActuatorMapLayout};
use crate::operator_view::ScalarColormap;

// At most 65,536 texels, 16 taps/texel, ~8 MiB of cached tap data/panel.
// Rasterization and upload occur only when values, geometry, range or palette change.
const MAX_TEXTURE_SIDE: usize = 256;
const MAX_ACTUATORS: usize = 16_384;
const MAX_GRID_SPAN: usize = MAX_TEXTURE_SIDE;
const ABSENT: u32 = u32::MAX;

#[derive(Debug)]
struct Stencil {
    indices: [u32; 16],
    weights: [f32; 16],
}

impl Default for Stencil {
    fn default() -> Self {
        Self {
            indices: [ABSENT; 16],
            weights: [0.0; 16],
        }
    }
}

impl Stencil {
    fn value(&self, input: ActuatorMapInput<'_>) -> Option<f32> {
        // Accumulate in f64 so admitted finite f32 values cannot overflow.
        let mut weighted = 0.0_f64;
        let mut total = 0.0_f64;
        let mut minimum = f32::INFINITY;
        let mut maximum = f32::NEG_INFINITY;
        for (&index, &weight) in self.indices.iter().zip(&self.weights) {
            if weight <= 0.0
                || index == ABSENT
                || input.health(index as usize) == Some(ActuatorHealth::Dead)
            {
                continue;
            }
            if let Some(value) = input
                .value(index as usize)
                .filter(|value| value.is_finite())
            {
                weighted += f64::from(value) * f64::from(weight);
                total += f64::from(weight);
                minimum = minimum.min(value);
                maximum = maximum.max(value);
            }
        }
        (total > 0.0).then(|| ((weighted / total) as f32).clamp(minimum, maximum))
    }
}

#[derive(Debug)]
struct Geometry {
    size: [usize; 2],
    // Normalized display coordinates, in texture UV order.
    corners: [[f32; 2]; 4],
    stencils: Vec<Stencil>,
}

/// Per-panel bounded geometry, weights and display texture cache.
#[derive(Default)]
pub(in crate::view_panel) struct SmoothedMap {
    layout: Option<ActuatorMapLayout>,
    geometry: Option<Geometry>,
    unavailable: Option<&'static str>,
    texture: Option<egui::TextureHandle>,
    values: Vec<u32>,
    palette: Option<ScalarColormap>,
    limit: u32,
}

impl SmoothedMap {
    /// Prepare once per changed geometry and explain unsupported coordinate maps.
    pub(in crate::view_panel) fn unavailable_reason(
        &mut self,
        layout: &ActuatorMapLayout,
    ) -> Option<&'static str> {
        if self.layout.as_ref() != Some(layout) {
            let result = build_geometry(layout);
            self.unavailable = result.as_ref().err().copied();
            self.geometry = result.ok();
            self.layout = (layout.actuators.len() <= MAX_ACTUATORS).then(|| layout.clone());
            self.texture = None;
            self.values.clear();
        }
        self.unavailable
    }

    pub(super) fn paint(
        &mut self,
        painter: &egui::Painter,
        viewport: egui::Rect,
        input: ActuatorMapInput<'_>,
        limit: f32,
        palette: &ScalarColormap,
    ) -> bool {
        if self.unavailable_reason(input.layout()).is_some() {
            return false;
        }
        let geometry = self.geometry.as_ref().expect("supported grid");
        let unchanged = self.texture.is_some()
            && self.limit == limit.to_bits()
            && self.palette.as_ref() == Some(palette)
            && self.values.len() == input.layout().actuators.len()
            && self
                .values
                .iter()
                .enumerate()
                .all(|(index, &bits)| input.value(index).map(f32::to_bits) == Some(bits));
        if !unchanged {
            let pixels = geometry
                .stencils
                .iter()
                .map(|stencil| {
                    stencil
                        .value(input)
                        .map_or(egui::Color32::TRANSPARENT, |value| {
                            super::value_color(value, limit, palette)
                        })
                })
                .collect();
            let image = egui::ColorImage::new(geometry.size, pixels);
            // First filter scalar values with the B-spline, then map colors.
            // Linear enlargement of this bounded display raster is a visual
            // approximation; it does not change the scalar filter or raw data.
            if let Some(texture) = self.texture.as_mut() {
                texture.set(image, egui::TextureOptions::LINEAR);
            } else {
                self.texture = Some(painter.ctx().load_texture(
                    "DM smoothed values",
                    image,
                    egui::TextureOptions::LINEAR,
                ));
            }
            self.values.clear();
            self.values.extend(
                (0..input.layout().actuators.len())
                    .map(|index| input.value(index).expect("validated map input").to_bits()),
            );
            self.palette = Some(palette.clone());
            self.limit = limit.to_bits();
        }
        let mut mesh =
            egui::Mesh::with_texture(self.texture.as_ref().expect("prepared texture").id());
        for (position, uv) in
            geometry
                .corners
                .iter()
                .zip([[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]])
        {
            mesh.vertices.push(egui::epaint::Vertex {
                pos: super::map_position(viewport, *position, 1.0),
                uv: egui::pos2(uv[0], uv[1]),
                color: egui::Color32::WHITE,
            });
        }
        mesh.indices.extend_from_slice(&[0, 1, 2, 0, 2, 3]);
        painter.add(egui::Shape::mesh(mesh));
        true
    }
}

/// Weights for the four integer positions floor(x)-1 through floor(x)+2.
fn cubic_weights(t: f64) -> [f32; 4] {
    [
        ((1.0 - t).powi(3) / 6.0) as f32,
        ((3.0 * t.powi(3) - 6.0 * t * t + 4.0) / 6.0) as f32,
        ((-3.0 * t.powi(3) + 3.0 * t * t + 3.0 * t + 1.0) / 6.0) as f32,
        (t.powi(3) / 6.0) as f32,
    ]
}

fn stencil_at(grid: &HashMap<(i32, i32), u32>, column: f64, row: f64) -> Stencil {
    let mut stencil = Stencil::default();
    // Reject absent local support before converting coordinates to integer taps.
    let support = -2.0..=MAX_GRID_SPAN as f64 + 1.0;
    if !support.contains(&column) || !support.contains(&row) {
        return stencil;
    }
    // Smooth only the supplied actuator footprint, including its edge cells.
    if !grid.contains_key(&(column.round() as i32, row.round() as i32)) {
        return stencil;
    }
    let left = column.floor() as i32;
    let top = row.floor() as i32;
    let wx = cubic_weights(column - column.floor());
    let wy = cubic_weights(row - row.floor());
    for (dy, &y) in wy.iter().enumerate() {
        for (dx, &x) in wx.iter().enumerate() {
            let tap = dy * 4 + dx;
            if let Some(&index) = grid.get(&(left + dx as i32 - 1, top + dy as i32 - 1)) {
                stencil.indices[tap] = index;
                stencil.weights[tap] = x * y;
            }
        }
    }
    stencil
}

fn build_geometry(layout: &ActuatorMapLayout) -> Result<Geometry, &'static str> {
    let n = layout.actuators.len();
    if !(3..=MAX_ACTUATORS).contains(&n)
        || !layout.display_radius.is_finite()
        || layout.display_radius <= 0.0
    {
        return Err("Smooth requires a bounded two-dimensional source grid");
    }
    let min_column = layout.actuators.iter().map(|a| a.column).min().unwrap();
    let min_row = layout.actuators.iter().map(|a| a.row).min().unwrap();
    let max_column = layout.actuators.iter().map(|a| a.column).max().unwrap();
    let max_row = layout.actuators.iter().map(|a| a.row).max().unwrap();
    let span = [
        (max_column - min_column).saturating_add(1),
        (max_row - min_row).saturating_add(1),
    ];
    if span
        .iter()
        .any(|&side| !(2..=MAX_GRID_SPAN).contains(&side))
    {
        return Err("Smooth requires two grid dimensions of at most 256 cells");
    }
    let mut grid = HashMap::with_capacity(n);
    let samples: Vec<_> = layout
        .actuators
        .iter()
        .enumerate()
        .map(|(ordinal, a)| {
            let c = (a.column - min_column) as f64;
            let r = (a.row - min_row) as f64;
            let p = a
                .position
                .map(|v| f64::from(v) / f64::from(layout.display_radius));
            if a.index != ordinal
                || p.iter().any(|v| !v.is_finite())
                || grid.insert((c as i32, r as i32), ordinal as u32).is_some()
            {
                return Err("Smooth requires unique finite source-grid positions");
            }
            Ok(([c, r], p))
        })
        .collect::<Result<_, _>>()?;
    let mut mean = [0.0; 4];
    for (g, p) in &samples {
        for (sum, value) in mean.iter_mut().zip([g[0], g[1], p[0], p[1]]) {
            *sum += value / n as f64;
        }
    }
    let (mut cc, mut rr, mut cr) = (0.0, 0.0, 0.0);
    let mut cp = [0.0; 2];
    let mut rp = [0.0; 2];
    for (g, p) in &samples {
        let c = g[0] - mean[0];
        let r = g[1] - mean[1];
        cc += c * c;
        rr += r * r;
        cr += c * r;
        for axis in 0..2 {
            cp[axis] += c * (p[axis] - mean[axis + 2]);
            rp[axis] += r * (p[axis] - mean[axis + 2]);
        }
    }
    let det = cc * rr - cr * cr;
    if det <= cc * rr * 1e-12 {
        return Err("Smooth requires a two-dimensional affine source grid");
    }
    let c = std::array::from_fn::<_, 2, _>(|axis| (cp[axis] * rr - rp[axis] * cr) / det);
    let r = std::array::from_fn::<_, 2, _>(|axis| (rp[axis] * cc - cp[axis] * cr) / det);
    let pitch = c[0].hypot(c[1]).min(r[0].hypot(r[1]));
    if !pitch.is_finite()
        || pitch <= 0.0
        || (c[0] * r[1] - c[1] * r[0]).abs() <= c[0].hypot(c[1]) * r[0].hypot(r[1]) * 1e-6
    {
        return Err("Smooth requires nonsingular affine coordinates");
    }
    let position = |column: f64, row: f64| {
        std::array::from_fn::<_, 2, _>(|axis| {
            mean[axis + 2] + (column - mean[0]) * c[axis] + (row - mean[1]) * r[axis]
        })
    };
    for (g, p) in &samples {
        let predicted = position(g[0], g[1]);
        if (p[0] - predicted[0]).hypot(p[1] - predicted[1]) > pitch * 1e-4 {
            return Err("Smooth is unavailable: positions do not match the affine source grid");
        }
    }
    // Rasterize the occupied source-grid extent. Pupil and aperture metadata
    // affect framing, never the support of the smoothed values.
    let minimum = [-0.5, -0.5];
    let maximum = [span[0] as f64 - 0.5, span[1] as f64 - 0.5];
    let texture_span: [f64; 2] = std::array::from_fn(|axis| maximum[axis] - minimum[axis]);
    let longest = texture_span[0].max(texture_span[1]);
    let size = texture_span.map(|side| {
        (MAX_TEXTURE_SIDE as f64 * side / longest)
            .round()
            .clamp(2.0, MAX_TEXTURE_SIDE as f64) as usize
    });
    let mut stencils = Vec::with_capacity(size[0] * size[1]);
    for y in 0..size[1] {
        for x in 0..size[0] {
            let column = minimum[0] + (x as f64 + 0.5) * texture_span[0] / size[0] as f64;
            let row = minimum[1] + (y as f64 + 0.5) * texture_span[1] / size[1] as f64;
            stencils.push(stencil_at(&grid, column, row));
        }
    }
    let corners = [
        minimum,
        [maximum[0], minimum[1]],
        maximum,
        [minimum[0], maximum[1]],
    ]
    .map(|g| position(g[0], g[1]).map(|v| v as f32));
    Ok(Geometry {
        size,
        corners,
        stencils,
    })
}

#[cfg(test)]
mod tests;
