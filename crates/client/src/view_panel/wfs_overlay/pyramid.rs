//! PWFS-specific layers on the shared pixel canvas.

pub(super) mod fixture;
use fixture::FourFacePyramidFixture;
pub(super) mod native;

use crate::settings_search::Section;
use crate::view_panel::{
    hover,
    image_region::{ImageRegion, image_coordinate_at, region_at},
    layout::{
        measurement_checkboxes, settings_checkbox, show_readouts_with_lines, show_settings_grid,
    },
    shack_hartmann::render::image_canvas,
};
use crate::{
    array_display::{ScalarFrame, Viewport},
    operator_view::PyramidOverlayEguiPresentation,
};
use egui::Stroke;
use serde::{Deserialize, Serialize};

/// Existing pupil flux summaries available in each pyramid pixel panel.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
#[expect(
    clippy::enum_variant_names,
    reason = "Each persisted choice names a pupil flux measurement, preserving the scientific label."
)]
pub enum PyramidMeasurement {
    /// Summed flux over pupil region 1.
    Pupil1Flux,
    /// Summed flux over pupil region 2.
    Pupil2Flux,
    /// Summed flux over pupil region 3.
    Pupil3Flux,
    /// Summed flux over pupil region 4.
    Pupil4Flux,
}

impl PyramidMeasurement {
    pub(super) const OPTIONS: [(Self, &'static str, &'static str); 4] = [
        (
            Self::Pupil1Flux,
            "Pupil 1 flux",
            "Flux summed over pupil region 1.",
        ),
        (
            Self::Pupil2Flux,
            "Pupil 2 flux",
            "Flux summed over pupil region 2.",
        ),
        (
            Self::Pupil3Flux,
            "Pupil 3 flux",
            "Flux summed over pupil region 3.",
        ),
        (
            Self::Pupil4Flux,
            "Pupil 4 flux",
            "Flux summed over pupil region 4.",
        ),
    ];

    fn all() -> Vec<Self> {
        Self::OPTIONS
            .map(|(measurement, _, _)| measurement)
            .to_vec()
    }
}

/// Display-only rectangular pupil region layers, independent in each pixel panel.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PyramidPresentation {
    pub show_regions: bool,
    pub show_region_centers: bool,
    pub overlay_opacity: f32,
    /// Pupil flux summaries selected independently for this pixel panel.
    #[serde(default = "PyramidMeasurement::all")]
    pub measurements: Vec<PyramidMeasurement>,
}

impl PyramidPresentation {
    pub(super) fn new(defaults: Option<&PyramidOverlayEguiPresentation>) -> Self {
        Self {
            show_regions: defaults.is_none_or(|defaults| defaults.show_regions),
            show_region_centers: defaults.is_none_or(|defaults| defaults.show_region_centers),
            overlay_opacity: 0.85,
            measurements: PyramidMeasurement::all(),
        }
    }

    pub(super) fn normalized(mut self) -> Self {
        self.overlay_opacity = if self.overlay_opacity.is_finite() {
            self.overlay_opacity.clamp(0.05, 1.0)
        } else {
            0.85
        };
        self
    }

    pub(super) fn measurement_labels(&self) -> impl Iterator<Item = &'static str> + '_ {
        PyramidMeasurement::OPTIONS
            .iter()
            .filter(|(measurement, _, _)| self.measurements.contains(measurement))
            .map(|(_, label, _)| *label)
    }

    pub(super) fn show_measurement_settings(&mut self, ui: &mut egui::Ui) {
        measurement_checkboxes(ui, &mut self.measurements, PyramidMeasurement::OPTIONS);
    }

    pub(super) fn show_settings(&mut self, ui: &mut egui::Ui, id: &str) {
        Section::new("Layers")
            .keywords("Pupil regions Region centers Pupil outline flux Pupil boxes Overlay opacity")
            .id_salt(("wfs-overlay-layers", id))
            .default_open(true)
            .show(ui, |ui| {
                show_settings_grid(ui, "wfs-overlay-layers-grid", |ui| {
                    settings_checkbox(ui, &mut self.show_regions, "Pupil regions");
                    settings_checkbox(ui, &mut self.show_region_centers, "Region centers");
                    super::opacity_control(ui, &mut self.overlay_opacity);
                });
            });
    }
}

pub(super) fn paint(
    ui: &egui::Ui,
    response: &egui::Response,
    viewport: Viewport,
    fixture: &FourFacePyramidFixture,
    layers: &PyramidPresentation,
    frame: &dyn ScalarFrame,
) {
    let Some(canvas) = paint_regions(ui, response, viewport, regions(fixture), layers) else {
        return;
    };
    let Some(position) = response.hover_pos() else {
        return;
    };
    let Some(index) = pupil_at(fixture, response.rect, viewport, position) else {
        return;
    };
    let Some([column, row]) = image_coordinate_at(canvas, position, fixture.detector.dimensions)
    else {
        return;
    };
    let region = &fixture.detector_regions[index];
    let pixel = frame.value(row * frame.columns() as usize + column);
    response.clone().on_hover_ui_at_pointer(|ui| {
        hover::show_title(ui, &format!("Pupil {}", index + 1));
        hover::show_pixel(ui, column, row, pixel, frame.integer_values());
        hover::show_row(
            ui,
            "Region",
            egui::RichText::new(format!(
                "({}, {}) · {}×{}",
                region.origin[0], region.origin[1], region.dimensions[0], region.dimensions[1],
            ))
            .monospace(),
        );
        hover::show_number(
            ui,
            "Flux",
            fixture.pupil_images[index].flux.into(),
            "fixture units",
        );
        let percentages =
            super::readout::pupil_flux_percentages(Some(std::array::from_fn(|index| {
                f64::from(fixture.pupil_images[index].flux)
            })));
        hover::show_row(
            ui,
            "Share of total",
            percentages.map_or_else(|| "—".into(), |values| format!("{:.1}%", values[index])),
        );
    });
}

fn paint_regions(
    ui: &egui::Ui,
    response: &egui::Response,
    viewport: Viewport,
    regions: impl Iterator<Item = (usize, ImageRegion)>,
    layers: &PyramidPresentation,
) -> Option<egui::Rect> {
    let canvas = image_canvas(response.rect, viewport)?;
    let painter = ui
        .painter()
        .with_clip_rect(ui.clip_rect().intersect(response.rect));
    let alpha = (layers.overlay_opacity * 255.0).round() as u8;
    for (index, region) in regions {
        let rect = region.canvas_rect(canvas);
        let [r, g, b] = crate::view_panel::pupil_color(index);
        let color = egui::Color32::from_rgba_unmultiplied(r, g, b, alpha);
        if layers.show_regions {
            painter.rect_stroke(
                rect,
                0.0,
                Stroke::new(1.5_f32, color),
                egui::StrokeKind::Inside,
            );
        }
        if layers.show_region_centers {
            let center = rect.center();
            for arm in [egui::vec2(5.0, 0.0), egui::vec2(0.0, 5.0)] {
                painter.line_segment([center - arm, center + arm], Stroke::new(1.5_f32, color));
            }
        }
    }
    Some(canvas)
}

/// Register only the exact owner-declared native detector, without measuring flux.
pub(super) fn paint_native(
    ui: &egui::Ui,
    response: &egui::Response,
    viewport: Viewport,
    layout: &crate::operator_view::NativePyramidLayout,
    layers: &PyramidPresentation,
    frame: &dyn ScalarFrame,
    flux: Option<([f64; 4], &str)>,
) -> bool {
    if !native_compatible(layout, frame) {
        return false;
    }
    let dimensions = [
        layout.detector_shape[1] as usize,
        layout.detector_shape[0] as usize,
    ];
    let regions = || {
        layout
            .pupil_origins
            .into_iter()
            .enumerate()
            .filter_map(|(index, [row, column])| {
                ImageRegion::from_pixels(
                    [column as usize, row as usize],
                    [
                        layout.pupil_shape[1] as usize,
                        layout.pupil_shape[0] as usize,
                    ],
                    dimensions,
                )
                .map(|region| (index, region))
            })
    };
    let Some(canvas) = paint_regions(ui, response, viewport, regions(), layers) else {
        return false;
    };
    let Some(position) = response
        .hover_pos()
        .filter(|position| response.rect.contains(*position))
    else {
        return false;
    };
    let Some(index) = region_at(canvas, position, regions()) else {
        return false;
    };
    let Some([column, row]) = image_coordinate_at(canvas, position, dimensions) else {
        return false;
    };
    response.clone().on_hover_ui_at_pointer(|ui| {
        hover::show_title(ui, &format!("Pupil {}", index + 1));
        hover::show_pixel(
            ui,
            column,
            row,
            frame.value(row * frame.columns() as usize + column),
            frame.integer_values(),
        );
        if let Some((values, units)) = flux {
            hover::show_row(
                ui,
                "Flux",
                egui::RichText::new(native_flux_text(values, index, units)).monospace(),
            );
        } else {
            hover::show_row(ui, "Flux", "—");
        }
    });
    true
}

fn native_compatible(
    layout: &crate::operator_view::NativePyramidLayout,
    frame: &dyn ScalarFrame,
) -> bool {
    frame.node_identity().is_some()
        && frame.validate().is_ok()
        && frame.ndarray_schema() == Some(layout.expected_schema.as_str())
        && frame.ndarray_rank() == Some(2)
        && [frame.rows(), frame.columns()] == layout.detector_shape
}

fn regions(fixture: &FourFacePyramidFixture) -> impl Iterator<Item = (usize, ImageRegion)> + '_ {
    fixture
        .detector_regions
        .iter()
        .enumerate()
        .filter_map(|(index, region)| {
            ImageRegion::from_pixels(
                region.origin,
                region.dimensions,
                fixture.detector.dimensions,
            )
            .map(|region| (index, region))
        })
}

fn pupil_at(
    fixture: &FourFacePyramidFixture,
    rect: egui::Rect,
    viewport: Viewport,
    position: egui::Pos2,
) -> Option<usize> {
    if !rect.contains(position) {
        return None;
    }
    region_at(image_canvas(rect, viewport)?, position, regions(fixture))
}

pub(super) fn show_summary(
    ui: &mut egui::Ui,
    id: &str,
    fixture: &FourFacePyramidFixture,
    layers: &PyramidPresentation,
) {
    let percentages = super::readout::pupil_flux_percentages(Some(std::array::from_fn(|index| {
        f64::from(fixture.pupil_images[index].flux)
    })));
    let readouts = PyramidMeasurement::OPTIONS
        .into_iter()
        .enumerate()
        .filter(|(_, (measurement, _, _))| layers.measurements.contains(measurement))
        .map(|(index, (_, label, _))| {
            let share =
                percentages.map_or_else(|| "—%".into(), |values| format!("{:.1}%", values[index]));
            (
                label,
                format!("{:.3}\n{share} total", fixture.pupil_images[index].flux),
            )
        });
    show_readouts_with_lines(ui, ("wfs-overlay-summary", id), readouts, 2)
        .on_hover_text_at_pointer("Flux summed over each pupil region.");
}

pub(super) fn show_native_summary(
    ui: &mut egui::Ui,
    id: &str,
    layers: &PyramidPresentation,
    values: Option<[f64; 4]>,
    units: &str,
) {
    let readouts = PyramidMeasurement::OPTIONS
        .into_iter()
        .enumerate()
        .filter(|(_, (measurement, _, _))| layers.measurements.contains(measurement))
        .map(|(index, (_, label, _))| {
            (
                label,
                values.map_or_else(
                    || "—\n—% total".into(),
                    |values| {
                        let share = super::readout::pupil_flux_percentages(Some(values))
                            .map_or_else(
                                || "—%".into(),
                                |percentages| format!("{:.1}%", percentages[index]),
                            );
                        format!("{:.0}\n{share} total", values[index])
                    },
                ),
            )
        });
    show_readouts_with_lines(ui, ("wfs-overlay-summary", id), readouts, 2).on_hover_text(format!(
        "Latest owner-published pupil flux in {units}, with percentage of the complete observed total (unavailable for a missing or zero total). Pupil outline colors match the raw pupil flux history by published pupil number. Hover over a pupil for flux matched to the displayed exposure."
    ));
}

fn native_flux_text(values: [f64; 4], index: usize, units: &str) -> String {
    let share = super::readout::pupil_flux_percentages(Some(values)).map_or_else(
        || "—%".into(),
        |percentages| format!("{:.1}%", percentages[index]),
    );
    format!("{:.0} {units} ({share})", values[index])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_ui::HeadlessContext as _;

    #[test]
    fn native_pupil_readout_preserves_adu_and_marks_unavailable_percentages() {
        assert_eq!(
            native_flux_text([10., 20., 30., 40.], 1, "ADU per exposure"),
            "20 ADU per exposure (20.0%)"
        );
        assert_eq!(
            native_flux_text([0.; 4], 0, "ADU per exposure"),
            "0 ADU per exposure (—%)"
        );
    }

    #[test]
    fn native_pyramid_registration_rejects_other_sources_and_shapes() {
        use crate::{
            client::{
                ConnectionGeneration, NdArrayElementType, NdArrayFrameSnapshot, NdArrayLayout,
                NodeIdentity, SampleBytes,
            },
            operator_view::{NativePyramidLayout, PyramidLayoutKind},
        };
        use std::sync::Arc;
        let layout = NativePyramidLayout {
            kind: PyramidLayoutKind::Pyramid,
            expected_schema: "owner/pyramid/1".into(),
            detector_shape: [8, 12],
            pupil_shape: [2, 3],
            pupil_origins: [[1, 1], [1, 7], [5, 1], [5, 7]],
        };
        let frame = NdArrayFrameSnapshot {
            metadata_records: Vec::new(),
            trigger_classification: None,
            optical_classification: None,
            acquisition: None,
            source: NodeIdentity::new(ConnectionGeneration(1), 2),
            sample_revision: 1,
            header: None,
            native_shape: vec![8, 12],
            native_rank: 2,
            rows: 8,
            columns: 12,
            element_type: NdArrayElementType::F32Le,
            layout: NdArrayLayout::ColumnMajor,
            schema: layout.expected_schema.clone(),
            bytes: Arc::new(SampleBytes::new(vec![0; 8 * 12 * 4])),
        };
        assert!(native_compatible(&layout, &frame));
        let mut wrong = frame.clone();
        wrong.schema = "other/pixels".into();
        assert!(!native_compatible(&layout, &wrong));
        let mut wrong = frame.clone();
        wrong.native_rank = 1;
        assert!(!native_compatible(&layout, &wrong));
        let mut wrong = frame.clone();
        wrong.rows = 12;
        wrong.columns = 8;
        assert!(!native_compatible(&layout, &wrong));
        let mut wrong = frame.clone();
        wrong.bytes = Arc::new(SampleBytes::new(vec![]));
        assert!(!native_compatible(&layout, &wrong));
        let fixture = FourFacePyramidFixture::new();
        assert!(!native_compatible(&layout, fixture.frame(false)));
        let context = egui::Context::default();
        let mut canvas = egui::Rect::NOTHING;
        let output = context.run_test_ui(egui::RawInput::default(), |ui| {
            let response = ui.allocate_response(egui::vec2(360., 240.), egui::Sense::hover());
            canvas = response.rect;
            paint_native(
                ui,
                &response,
                Viewport::FULL,
                &layout,
                &PyramidPresentation::new(None),
                &frame,
                None,
            );
        });
        let rectangles = output
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Rect(rect) if rect.stroke.width == 1.5 => Some(rect.rect),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(rectangles.len(), 4);
        let colors: Vec<_> = output
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Rect(rect) if rect.stroke.width == 1.5 => {
                    Some(rect.stroke.color.to_srgba_unmultiplied())
                }
                _ => None,
            })
            .collect();
        for (index, color) in colors.iter().enumerate() {
            let [r, g, b] = crate::view_panel::pupil_color(index);
            // Alpha is independent of the trace hue and follows the overlay setting.
            assert!(
                color[..3]
                    .iter()
                    .zip([r, g, b])
                    .all(|(&actual, expected)| actual.abs_diff(expected) <= 1)
            );
        }

        assert_eq!(rectangles[0].min, canvas.min + egui::vec2(30., 30.));
        assert_eq!(rectangles[0].size(), egui::vec2(90., 60.));
        assert_eq!(rectangles[1].min, canvas.min + egui::vec2(210., 30.));
        assert!(!output.shapes.iter().any(|shape| matches!(&shape.shape, egui::Shape::Text(text) if text.galley.text().contains("flux"))));
    }

    #[test]
    fn pyramid_measurements_filter_existing_pupil_fluxes() {
        let fixture = FourFacePyramidFixture::new();
        let mut layers = PyramidPresentation::new(None);
        let context = egui::Context::default();
        for measurements in [
            PyramidMeasurement::all(),
            vec![PyramidMeasurement::Pupil2Flux],
            vec![],
        ] {
            layers.measurements = measurements.clone();
            assert_eq!(layers.measurement_labels().count(), measurements.len());
            let output = context.run_test_ui(egui::RawInput::default(), |ui| {
                show_summary(ui, "pyramid", &fixture, &layers)
            });
            let texts: Vec<_> = output
                .shapes
                .iter()
                .filter_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) => Some(text.galley.text()),
                    _ => None,
                })
                .collect();
            for (measurement, label, _) in PyramidMeasurement::OPTIONS {
                assert_eq!(
                    texts.contains(&label),
                    measurements.contains(&measurement),
                    "{label}"
                );
            }
            let encoded = serde_yaml_ng::to_string(&layers).unwrap();
            assert_eq!(
                serde_yaml_ng::from_str::<PyramidPresentation>(&encoded).unwrap(),
                layers
            );
        }
        let encoded = serde_yaml_ng::to_string(&layers).unwrap();
        let mut without_measurements: serde_yaml_ng::Value =
            serde_yaml_ng::from_str(&encoded).unwrap();
        without_measurements
            .as_mapping_mut()
            .unwrap()
            .remove(serde_yaml_ng::Value::String("measurements".into()));
        assert_eq!(
            serde_yaml_ng::from_value::<PyramidPresentation>(without_measurements)
                .unwrap()
                .measurements,
            PyramidMeasurement::all()
        );
    }

    #[test]
    fn pupil_hit_test_tracks_zoom_pan_non_square_canvas_and_clip() {
        let fixture = FourFacePyramidFixture::new();
        let rect = egui::Rect::from_min_size(egui::pos2(10.0, 20.0), egui::vec2(448.0, 224.0));
        assert_eq!(
            pupil_at(&fixture, rect, Viewport::FULL, egui::pos2(81.0, 55.5)),
            Some(0)
        );
        let viewport = Viewport {
            min_x: 0.5,
            min_y: 0.0,
            max_x: 1.0,
            max_y: 0.5,
        };
        let canvas = image_canvas(rect, viewport).unwrap();
        let second = ImageRegion::from_pixels([125, 35], [64, 64], [224, 224])
            .unwrap()
            .canvas_rect(canvas);
        assert_eq!(pupil_at(&fixture, rect, viewport, second.center()), Some(1));
        let first = ImageRegion::from_pixels([35, 35], [64, 64], [224, 224])
            .unwrap()
            .canvas_rect(canvas);
        assert_eq!(pupil_at(&fixture, rect, viewport, first.center()), None);
    }

    #[test]
    fn opacity_restoration_is_finite_and_bounded() {
        let mut layers = PyramidPresentation::new(None);
        layers.overlay_opacity = f32::NAN;
        assert_eq!(layers.clone().normalized().overlay_opacity, 0.85);
        layers.overlay_opacity = 10.0;
        assert_eq!(layers.normalized().overlay_opacity, 1.0);
    }

    #[test]
    fn pupil_hover_reports_the_displayed_raw_or_calibrated_pixel() {
        fn text(shape: &egui::Shape, output: &mut String) {
            match shape {
                egui::Shape::Text(shape) => output.push_str(shape.galley.text()),
                egui::Shape::Vec(shapes) => {
                    for shape in shapes {
                        text(shape, output);
                    }
                }
                _ => {}
            }
        }

        let fixture = FourFacePyramidFixture::new();
        let layers = PyramidPresentation::new(None);
        let column = 67;
        let row = 67;
        assert_ne!(
            fixture.frame(false).value(row * 224 + column),
            fixture.frame(true).value(row * 224 + column),
        );
        for calibrated in [false, true] {
            let context = egui::Context::default();
            context.global_style_mut(|style| style.interaction.tooltip_delay = 0.0);
            let frame = fixture.frame(calibrated);
            let mut pointer = None;
            let mut output = String::new();
            for step in 0..3 {
                let result = context.run_test_ui(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(900.0, 600.0),
                        )),
                        time: Some(f64::from(step)),
                        events: pointer.map(egui::Event::PointerMoved).into_iter().collect(),
                        ..Default::default()
                    },
                    |ui| {
                        let response =
                            ui.allocate_response(egui::vec2(224.0, 224.0), egui::Sense::hover());
                        pointer = Some(
                            response.rect.min + egui::vec2(column as f32 + 0.5, row as f32 + 0.5),
                        );
                        paint(ui, &response, Viewport::FULL, &fixture, &layers, frame);
                    },
                );
                output.clear();
                for shape in result.shapes {
                    text(&shape.shape, &mut output);
                }
            }
            assert!(output.contains("Pupil 1"), "{output}");
            let value = frame.value(row * 224 + column);
            let expected = if frame.integer_values() {
                format!("{value:.0}")
            } else {
                format!("{value:.5}")
            };
            assert!(output.contains(&format!("({column}, {row})")), "{output}");
            assert!(output.contains(&expected), "{output}");
        }
    }
}
