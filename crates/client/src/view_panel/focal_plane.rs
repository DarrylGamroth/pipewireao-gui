//! Display owner-measured spots in the detector viewport. No image fitting here.
use super::{
    layout::{settings_checkbox, show_settings_grid},
    request_observation_intent, stop_observation_intent,
};
use crate::{
    array_display::{DisplayedImage, ScalarFrame},
    client::{
        ClientIntent, ClientSnapshot, ConnectionStatus, NdArrayElementType,
        NdArrayFrameSnapshot as Frame, NodeIdentity, ObservationKind, ViewBinding,
    },
    operator_view::{FocalPlane, SpotKind},
    settings_search::Section,
};
use egui::{Color32, Pos2, Stroke, pos2, vec2};
use serde::{Deserialize, Serialize};

// FilterGraphAlgorithms catalog, version 1. The configured product selects the
// schema. A vector length alone never identifies a measurement.
const ORDERS: &str = "pipewireao/satellite-orders-f64/1";
const GRID: &str = "pipewireao/satellite-grid-f64/1";
const APERTURES: &str = "pipewireao/aperture-photometry-f64/1";
const REGISTRATION: &str = "pipewireao/focal-plane-registration-f64/1";

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
// Ignore numeric label preferences from layouts saved before the analysis panel.
#[serde(default)]
pub struct SpotLayers {
    predictions: bool,
    centroids: bool,
    apertures: bool,
    center: bool,
    validity: bool,
}

impl Default for SpotLayers {
    fn default() -> Self {
        Self {
            predictions: true,
            centroids: true,
            apertures: false,
            center: true,
            validity: true,
        }
    }
}

impl SpotLayers {
    pub(crate) fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

#[derive(Clone)]
pub struct Overlay {
    pub analysis: bool,
    spec: FocalPlane,
    sources: [Option<NodeIdentity>; 2],
}

struct Matched<'a> {
    spots: &'a Frame,
    registration: Option<&'a Frame>,
    stride: usize,
    count: usize,
}

fn packet(image: &Frame, product: &Frame, schema: &str) -> bool {
    product.source != image.source
        && product.source.connection_generation == image.source.connection_generation
        && product.header.is_some_and(|h| !h.corrupted)
        && product.acquisition == image.acquisition
        && product.schema == schema
        && product.element_type == NdArrayElementType::F64Le
        && product.native_rank == 1
        && product.native_shape == [product.columns]
        && product.rows == 1
        && product.validate().is_ok()
}

impl Overlay {
    pub fn new(spec: FocalPlane) -> Self {
        Self {
            spec,
            analysis: false,
            sources: [None; 2],
        }
    }

    pub fn update(&mut self, snapshot: &ClientSnapshot, detector: Option<NodeIdentity>) {
        self.sources = [Some(&self.spec.spots), self.spec.registration.as_ref()].map(|binding| {
            let id = snapshot.resolve_ndarray_source(binding?)?.identity?;
            (id != detector?).then_some(id)
        });
    }

    pub fn request(&self, id: &str, intents: &mut Vec<ClientIntent>, visible: bool) {
        for (role, source) in [ViewBinding::Spots, ViewBinding::Registration]
            .into_iter()
            .zip(self.sources)
        {
            if role == ViewBinding::Registration && self.spec.registration.is_none() {
                continue;
            }
            let kind = ObservationKind::NdArray;
            intents.push(match source.filter(|_| visible) {
                Some(source) => request_observation_intent(id, role, kind, source),
                None => stop_observation_intent(id, role, kind),
            });
        }
    }

    fn detector(&self, snapshot: &ClientSnapshot, image: &Frame) -> bool {
        snapshot.connection_status == ConnectionStatus::Connected
            && snapshot.connection_generation == Some(image.source.connection_generation)
            && image.schema == self.spec.detector_schema
            && image.native_rank == 2
            && image.native_shape == self.spec.detector_shape
            && [image.rows, image.columns] == self.spec.detector_shape
            && image.header.is_some_and(|h| !h.corrupted)
    }

    fn matched<'a>(&self, snapshot: &'a ClientSnapshot, image: &Frame) -> Option<Matched<'a>> {
        image.acquisition?;
        let spots = snapshot.ndarray_frame(self.sources[0]?)?;
        let (schema, fit_schema, stride) = match self.spec.kind {
            SpotKind::SatelliteOrders => (ORDERS, GRID, 10),
            SpotKind::AperturePhotometry => (APERTURES, REGISTRATION, 7),
        };
        let count = spots.columns as usize / stride;
        if !packet(image, spots, schema)
            || !(1..=FocalPlane::MAX_SPOTS).contains(&count)
            || spots.columns as usize != count * stride
            || (self.spec.kind == SpotKind::SatelliteOrders && !count.is_multiple_of(4))
            || (!self.spec.predicted_xy.is_empty() && count != self.spec.predicted_xy.len())
        {
            return None;
        }
        let fits = if self.spec.kind == SpotKind::SatelliteOrders {
            count / 4
        } else {
            1
        };
        let registration = self.sources[1]
            .and_then(|id| snapshot.ndarray_frame(id))
            .filter(|fit| packet(image, fit, fit_schema) && fit.columns as usize == 9 * fits);
        Some(Matched {
            spots,
            registration,
            stride,
            count,
        })
    }

    pub(super) fn settings(
        &self,
        ui: &mut egui::Ui,
        layers: &mut SpotLayers,
        snapshot: &ClientSnapshot,
        frame: Option<&Frame>,
    ) {
        Section::new("Layers")
            .keywords("Predicted spots Centroids Apertures Stellar center Validity")
            .default_open(true)
            .show(ui, |ui| {
                show_settings_grid(ui, "spot-layers", |ui| {
                    for layer in self.layers() {
                        settings_checkbox(ui, layers.value(layer), layer.label());
                    }
                });
                let Some(frame) = frame.filter(|f| self.detector(snapshot, f)) else {
                    ui.weak("Waiting for the configured detector");
                    return;
                };
                let Some(data) = self.matched(snapshot, frame) else {
                    ui.weak("No spot measurements for this exposure");
                    return;
                };
                let valid = (0..data.count)
                    .filter(|i| data.position(&self.spec, *i).is_some())
                    .count();
                ui.weak(format!("{valid} of {} spots valid", data.count));
                if self.spec.registration.is_some() && data.registration.is_none() {
                    ui.weak("No registration for this exposure");
                }
            });
    }

    pub(super) fn paint(
        &self,
        ui: &egui::Ui,
        image: &DisplayedImage,
        layers: SpotLayers,
        snapshot: &ClientSnapshot,
        frame: Option<&Frame>,
    ) {
        let Some(frame) = frame.filter(|f| self.detector(snapshot, f)) else {
            return;
        };
        let rect = image.response.rect;
        let transform = egui::emath::RectTransform::from_to(image.viewport.uv_rect(), rect);
        let [w, h] = image.dimensions.map(|v| v as f32);
        let point = |[x, y]: [f64; 2]| {
            transform.transform_pos(pos2((x as f32 - 0.5) / w, (y as f32 - 0.5) / h))
        };
        let painter = ui.painter().with_clip_rect(rect);
        let cross = |p: Pos2, color, size, diagonal| {
            let delta = if diagonal {
                vec2(size, size)
            } else {
                vec2(size, 0.)
            };
            for d in [delta, delta.rot90()] {
                painter.line_segment([p - d, p + d], Stroke::new(3., Color32::BLACK));
                painter.line_segment([p - d, p + d], Stroke::new(1.5, color));
            }
        };
        self.markers(snapshot, frame, layers, |marker| {
            let p = point(marker.xy);
            let ink = marker.color();
            match marker.kind {
                Mark::Prediction => cross(p, ink, 4., true),
                Mark::Invalid => cross(p, ink, 7., true),
                Mark::Center => cross(p, ink, 9., false),
                Mark::Aperture(radius) => {
                    let edge = point(marker.xy.map(|v| v + radius));
                    painter.add(egui::epaint::EllipseShape::stroke(
                        p,
                        edge - p,
                        Stroke::new(1., ink),
                    ));
                }
                Mark::Centroid(id) if rect.contains(p) => {
                    painter.circle_stroke(p, 5., Stroke::new(3., Color32::BLACK));
                    painter.circle_stroke(p, 5., Stroke::new(1.5, ink));
                    let pos = p + vec2(7., -6.);
                    for (offset, tint) in [(vec2(1., 1.), Color32::BLACK), (egui::Vec2::ZERO, ink)]
                    {
                        painter.text(
                            pos + offset,
                            egui::Align2::LEFT_BOTTOM,
                            id,
                            egui::FontId::monospace(12.),
                            tint,
                        );
                    }
                }
                Mark::Centroid(_) => {}
            }
        });
    }
}

impl Matched<'_> {
    fn position(&self, spec: &FocalPlane, i: usize) -> Option<[f64; 2]> {
        let k = i * self.stride;
        let xy = [self.spots.value(k + 1), self.spots.value(k + 2)];
        (self.spots.value(k) == 0. && spec.contains(xy)).then_some(xy)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum Layer {
    Predictions,
    Centroids,
    Apertures,
    Center,
    Validity,
}

impl Layer {
    pub fn label(self) -> &'static str {
        match self {
            Self::Predictions => "Predicted spots",
            Self::Centroids => "Measured centroids",
            Self::Apertures => "Photometric apertures",
            Self::Center => "Stellar center",
            Self::Validity => "Validity",
        }
    }
}

impl SpotLayers {
    pub fn value(&mut self, layer: Layer) -> &mut bool {
        match layer {
            Layer::Predictions => &mut self.predictions,
            Layer::Centroids => &mut self.centroids,
            Layer::Apertures => &mut self.apertures,
            Layer::Center => &mut self.center,
            Layer::Validity => &mut self.validity,
        }
    }
}

pub enum Mark {
    Prediction,
    Invalid,
    Center,
    Aperture(f64),
    Centroid(usize),
}
pub struct Marker {
    pub xy: [f64; 2],
    pub kind: Mark,
    family: usize,
}
impl Marker {
    pub fn color(&self) -> Color32 {
        match self.kind {
            Mark::Prediction => Color32::from_rgb(207, 151, 255),
            Mark::Invalid => Color32::LIGHT_RED,
            _ if self.family == 0 => Color32::from_rgb(76, 228, 255),
            _ => Color32::from_rgb(255, 194, 70),
        }
    }
}

impl Overlay {
    pub fn layers(&self) -> impl Iterator<Item = Layer> {
        use Layer::*;
        [Predictions, Centroids, Apertures, Center, Validity]
            .into_iter()
            .filter(|layer| match layer {
                Predictions => !self.spec.predicted_xy.is_empty(),
                Apertures => self.spec.aperture_px.is_some(),
                Center => self.spec.registration.is_some(),
                _ => true,
            })
    }

    pub fn markers(
        &self,
        snapshot: &ClientSnapshot,
        frame: &Frame,
        layers: SpotLayers,
        mut emit: impl FnMut(Marker),
    ) {
        if !self.detector(snapshot, frame) {
            return;
        }
        if layers.predictions {
            for &xy in &self.spec.predicted_xy {
                emit(Marker {
                    xy,
                    kind: Mark::Prediction,
                    family: 0,
                });
            }
        }
        let Some(data) = self.matched(snapshot, frame) else {
            return;
        };
        for i in 0..data.count {
            let family = if data.stride == 10 { i / 4 } else { 0 };
            if let Some(xy) = data.position(&self.spec, i) {
                if layers.apertures
                    && let Some(radius) = self.spec.aperture_px
                {
                    emit(Marker {
                        xy,
                        kind: Mark::Aperture(radius),
                        family,
                    });
                }
                if layers.centroids {
                    emit(Marker {
                        xy,
                        kind: Mark::Centroid(i + 1),
                        family,
                    });
                }
            } else if layers.validity
                && let Some(&xy) = self.spec.predicted_xy.get(i)
            {
                emit(Marker {
                    xy,
                    kind: Mark::Invalid,
                    family,
                });
            }
        }
        if layers.center {
            for (family, xy) in data.centers(&self.spec) {
                emit(Marker {
                    xy,
                    kind: Mark::Center,
                    family,
                });
            }
        }
    }

    pub fn table(
        &self,
        snapshot: &ClientSnapshot,
        frame: Option<&Frame>,
    ) -> Result<SpotTable, &'static str> {
        let frame = frame
            .filter(|f| self.detector(snapshot, f))
            .ok_or("Waiting for the configured detector")?;
        let data = self
            .matched(snapshot, frame)
            .ok_or("No spot measurements for this exposure")?;
        let mut headers = vec![
            "Spot",
            "X (px)",
            "Y (px)",
            "Flux",
            "Major (px)",
            "Minor (px)",
        ];
        if data.stride == 10 {
            headers.extend(["Amplitude", "Phase (rad)"]);
        }
        headers.push("Quality");
        let rows = (0..data.count).map(|i| data.row(&self.spec, i)).collect();
        let centers = data
            .centers(&self.spec)
            .map(|(i, [x, y])| format!("Center {}   {x:.2}, {y:.2} px", i + 1))
            .collect::<Vec<_>>();
        let summary = if centers.is_empty() && self.spec.registration.is_some() {
            "No registration for this exposure".into()
        } else {
            centers.join("    ")
        };
        Ok(SpotTable {
            headers,
            rows,
            summary,
        })
    }

    pub(super) fn show_table(
        &self,
        ui: &mut egui::Ui,
        snapshot: &ClientSnapshot,
        frame: Option<&Frame>,
    ) {
        match self.table(snapshot, frame) {
            Err(status) => {
                ui.weak(status);
            }
            Ok(mut table) => {
                if !table.summary.is_empty() {
                    ui.weak(&table.summary);
                }
                let columns = table
                    .headers
                    .iter()
                    .map(|h| {
                        egui_table::Column::new(if *h == "Spot" { 52. } else { 96. })
                            .range(45.0..=400.0)
                    })
                    .collect::<Vec<_>>();
                egui_table::Table::new()
                    .id_salt("spot-analysis")
                    .columns(columns)
                    .num_rows(table.rows.len() as u64)
                    .headers([egui_table::HeaderRow::new(28.)])
                    .auto_size_mode(egui_table::AutoSizeMode::Always)
                    .show(ui, &mut table);
            }
        }
    }
}

pub struct SpotTable {
    pub headers: Vec<&'static str>,
    pub rows: Vec<Vec<String>>,
    pub summary: String,
}

impl Matched<'_> {
    fn centers(&self, spec: &FocalPlane) -> impl Iterator<Item = (usize, [f64; 2])> {
        self.registration.into_iter().flat_map(move |fit| {
            (0..fit.columns as usize / 9).filter_map(move |i| {
                let xy = [fit.value(9 * i + 1), fit.value(9 * i + 2)];
                (fit.value(9 * i) == 0. && spec.contains(xy)).then_some((i, xy))
            })
        })
    }

    fn row(&self, spec: &FocalPlane, i: usize) -> Vec<String> {
        let value = |j: usize| self.spots.value(i * self.stride + j);
        let mut cells = vec![(i + 1).to_string()];
        let scc = self.stride == 10;
        let Some([x, y]) = self.position(spec, i) else {
            cells.resize(if scc { 8 } else { 6 }, "—".into());
            let status = match value(0) {
                1. => "Nonfinite",
                2. => "Saturated",
                3. => "Weak",
                4. => "Outside search",
                5. => "Unresolved",
                6. => "Undersized",
                7. => "Unavailable",
                _ => "Invalid",
            };
            cells.push(status.into());
            return cells;
        };
        cells.extend([
            format!("{x:.2}"),
            format!("{y:.2}"),
            if value(3).is_finite() {
                format!("{:.3e}", value(3))
            } else {
                "—".into()
            },
        ]);
        if value(5).is_finite() && value(5) >= value(6) && value(6) >= 0. {
            cells.extend([format!("{:.2}", value(5)), format!("{:.2}", value(6))]);
        } else {
            cells.extend(["—".into(), "—".into()]);
        }
        let mut quality = "OK";
        if scc {
            let (re, im) = (value(8), value(9));
            let amp = re.hypot(im);
            if value(7) == 0. && amp.is_finite() {
                cells.push(format!("{amp:.3}"));
                cells.push(if amp > 0. {
                    format!("{:.3}", im.atan2(re))
                } else {
                    "—".into()
                });
            } else {
                cells.extend(["—".into(), "—".into()]);
                quality = if value(7) == 8. {
                    "Unpaired"
                } else {
                    "No fringe"
                };
            }
        }
        cells.push(quality.into());
        cells
    }
}

impl egui_table::TableDelegate for SpotTable {
    fn header_cell_ui(&mut self, ui: &mut egui::Ui, cell: &egui_table::HeaderCellInfo) {
        egui::Frame::new().inner_margin(4).show(ui, |ui| {
            ui.strong(self.headers[cell.group_index]);
        });
    }
    fn default_row_height(&self) -> f32 {
        28.
    }
    fn row_ui(&mut self, ui: &mut egui::Ui, row: u64) {
        if !row.is_multiple_of(2) {
            ui.painter()
                .rect_filled(ui.max_rect(), 0., ui.visuals().faint_bg_color);
        }
    }
    fn cell_ui(&mut self, ui: &mut egui::Ui, cell: &egui_table::CellInfo) {
        let text = &self.rows[cell.row_nr as usize][cell.col_nr];
        egui::Frame::new().inner_margin(4).show(ui, |ui| {
            ui.add(egui::Label::new(text).truncate())
                .on_hover_text(text);
        });
    }
}
#[cfg(test)]
mod tests;
