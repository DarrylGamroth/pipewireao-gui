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
#[serde(default, deny_unknown_fields)]
pub struct SpotLayers {
    predictions: bool,
    centroids: bool,
    apertures: bool,
    center: bool,
    flux: bool,
    widths: bool,
    validity: bool,
    amplitude: bool,
    phase: bool,
}

impl Default for SpotLayers {
    fn default() -> Self {
        Self {
            predictions: true,
            centroids: true,
            apertures: false,
            center: true,
            flux: false,
            widths: false,
            validity: true,
            amplitude: false,
            phase: false,
        }
    }
}

impl SpotLayers {
    pub(crate) fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

pub(super) struct Overlay {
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
    pub(super) fn new(spec: FocalPlane) -> Self {
        Self {
            spec,
            sources: [None; 2],
        }
    }

    pub(super) fn update(&mut self, snapshot: &ClientSnapshot, detector: Option<NodeIdentity>) {
        self.sources = [Some(&self.spec.spots), self.spec.registration.as_ref()].map(|binding| {
            let id = snapshot.resolve_ndarray_source(binding?)?.identity?;
            (id != detector?).then_some(id)
        });
    }

    pub(super) fn request(&self, id: &str, intents: &mut Vec<ClientIntent>, visible: bool) {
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
            .keywords("Predicted spots Centroids Apertures Stellar center Spot flux RMS widths Validity Fringe amplitude phase")
            .default_open(true)
            .show(ui, |ui| {
                show_settings_grid(ui, "spot-layers", |ui| {
                    if !self.spec.predicted_xy.is_empty() {
                        settings_checkbox(ui, &mut layers.predictions, "Predicted spots");
                    }
                    settings_checkbox(ui, &mut layers.centroids, "Measured centroids");
                    if self.spec.aperture_px.is_some() {
                        settings_checkbox(ui, &mut layers.apertures, "Photometric apertures");
                    }
                    if self.spec.registration.is_some() {
                        settings_checkbox(ui, &mut layers.center, "Stellar center");
                    }
                    settings_checkbox(ui, &mut layers.flux, "Spot flux");
                    settings_checkbox(ui, &mut layers.widths, "RMS widths");
                    settings_checkbox(ui, &mut layers.validity, "Validity");
                    if self.spec.kind == SpotKind::SatelliteOrders {
                        settings_checkbox(ui, &mut layers.amplitude, "Fringe amplitude");
                        settings_checkbox(ui, &mut layers.phase, "Fringe phase");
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
                let valid = (0..data.count).filter(|i| data.position(&self.spec,*i).is_some()).count();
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
        if layers.predictions {
            for &xy in &self.spec.predicted_xy {
                cross(point(xy), Color32::from_rgb(207, 151, 255), 4., true);
            }
        }
        let Some(data) = self.matched(snapshot, frame) else {
            return;
        };
        let color = |family: usize| {
            if family == 0 {
                Color32::from_rgb(76, 228, 255)
            } else {
                Color32::from_rgb(255, 194, 70)
            }
        };
        for i in 0..data.count {
            let Some(xy) = data.position(&self.spec, i) else {
                if layers.validity
                    && let Some(&prediction) = self.spec.predicted_xy.get(i)
                {
                    cross(point(prediction), Color32::LIGHT_RED, 7., true);
                }
                continue;
            };
            let p = point(xy);
            let ink = color(if self.spec.kind == SpotKind::SatelliteOrders {
                i / 4
            } else {
                0
            });
            if layers.apertures
                && let Some(radius) = self.spec.aperture_px
            {
                let edge = point([xy[0] + radius, xy[1] + radius]);
                painter.add(egui::epaint::EllipseShape::stroke(
                    p,
                    edge - p,
                    Stroke::new(1., ink),
                ));
            }
            if !rect.contains(p) {
                continue;
            }
            if layers.centroids {
                painter.circle_stroke(p, 5., Stroke::new(3., Color32::BLACK));
                painter.circle_stroke(p, 5., Stroke::new(1.5, ink));
            }
            let label = data.label(i, layers);
            if !label.is_empty() {
                let pos = p + vec2(7., -6.);
                for (offset, tint) in [(vec2(1., 1.), Color32::BLACK), (egui::Vec2::ZERO, ink)] {
                    painter.text(
                        pos + offset,
                        egui::Align2::LEFT_BOTTOM,
                        &label,
                        egui::FontId::monospace(12.),
                        tint,
                    );
                }
            }
        }
        if layers.center
            && let Some(fit) = data.registration
        {
            for i in 0..fit.columns as usize / 9 {
                let xy = [fit.value(9 * i + 1), fit.value(9 * i + 2)];
                if fit.value(9 * i) == 0. && self.spec.contains(xy) {
                    cross(point(xy), color(i), 9., false);
                }
            }
        }
    }
}

impl Matched<'_> {
    fn position(&self, spec: &FocalPlane, i: usize) -> Option<[f64; 2]> {
        let k = i * self.stride;
        let xy = [self.spots.value(k + 1), self.spots.value(k + 2)];
        (self.spots.value(k) == 0. && spec.contains(xy)).then_some(xy)
    }

    fn label(&self, i: usize, layers: SpotLayers) -> String {
        let value = |j: usize| self.spots.value(i * self.stride + j);
        let mut fields = vec![];
        if layers.centroids {
            fields.push((i + 1).to_string());
        }
        if layers.flux && value(3).is_finite() {
            fields.push(format!("F {:.3e}", value(3)));
        }
        if layers.widths && value(5).is_finite() && value(5) >= value(6) && value(6) >= 0. {
            fields.push(format!("{:.2} × {:.2} px", value(5), value(6)));
        }
        if self.stride == 10 && (layers.amplitude || layers.phase) {
            let (re, im) = (value(8), value(9));
            let amplitude = re.hypot(im);
            if value(7) == 0. && amplitude.is_finite() {
                if layers.amplitude {
                    fields.push(format!("A {amplitude:.3}"));
                }
                if layers.phase && amplitude > 0. {
                    fields.push(format!("{:.3} rad", im.atan2(re)));
                }
            } else if layers.validity {
                fields.push("No fringe".into());
            }
        }
        fields.join(" · ")
    }
}

#[cfg(test)]
mod tests;
