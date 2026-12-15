use crate::test_ui::HeadlessContext as _;
use std::cell::Cell;

use super::measurements::{RegionStatistics, region_statistics as selected_statistics};
use super::*;

#[test]
fn all_wrapped_readouts_fit_without_a_hover_scrollbar() {
    for width in [240.0, 320.0, 650.0] {
        for font_scale in [1.0, 1.4] {
            let context = egui::Context::default();
            context.global_style_mut(|style| {
                for font in style.text_styles.values_mut() {
                    font.size *= font_scale;
                }
            });
            let mut display = ArrayDisplay::new(ScalarColormap::Grayscale);
            display.measurements.selected = RegionStatistic::ALL.to_vec();
            let mut input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(width, 900.0),
                )),
                ..Default::default()
            };
            let output = context.run_test_ui(input.clone(), |ui| {
                display.show_waiting(ui, crate::view_panel::DATA_UNAVAILABLE)
            });
            let mut hovered = None;
            let mut values = 0;
            for shape in &output.shapes {
                if let egui::Shape::Text(text) = &shape.shape {
                    assert!(!text.galley.text().contains("Add measurement"));
                    assert!(!text.galley.text().contains(" · "));
                    if text.galley.text() == "—" {
                        values += 1;
                        let rect = text.galley.rect.translate(text.pos.to_vec2());
                        assert!(
                            shape.clip_rect.contains_rect(rect),
                            "readout clipped at width {width}, font scale {font_scale}"
                        );
                        hovered = Some(rect.center());
                    }
                }
            }
            assert_eq!(values, RegionStatistic::ALL.len());
            input
                .events
                .push(egui::Event::PointerMoved(hovered.unwrap()));
            let output = context.run_test_ui(input, |ui| {
                display.show_waiting(ui, crate::view_panel::DATA_UNAVAILABLE)
            });
            assert!(
                !output.shapes.iter().any(|shape| {
                    matches!(&shape.shape, egui::Shape::Rect(rect)
                    if rect.rect.width() <= 12.0 && rect.rect.height() >= 30.0)
                }),
                "hover introduced a vertical scrollbar at width {width}"
            );
        }
    }
}

#[test]
fn empty_selection_reserves_no_footer_for_waiting_or_image() {
    let context = egui::Context::default();
    let mut display = ArrayDisplay::new(ScalarColormap::Grayscale);
    let frame = Frame::new(vec![1.0; 4], 2);
    for waiting in [true, false] {
        let mut available = egui::Vec2::ZERO;
        let mut canvas = egui::Vec2::ZERO;
        let output = context.run_test_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(320.0, 400.0),
                )),
                ..Default::default()
            },
            |ui| {
                available = ui.available_size_before_wrap();
                assert_eq!(
                    display.measurement_footer_height(ui, ui.available_width()),
                    0.0
                );
                assert_eq!(display_canvas_size(ui, None), available);
                if waiting {
                    display.show_waiting(ui, crate::view_panel::DATA_UNAVAILABLE);
                } else {
                    display.show(ui, &frame, false).unwrap();
                }
                canvas = ui.min_rect().size();
            },
        );
        assert_eq!(canvas.y, available.y);
        assert!(!output.shapes.iter().any(|shape| matches!(&shape.shape,
            egui::Shape::Text(text) if RegionStatistic::ALL.iter().any(|statistic|
                text.galley.text() == statistic.label()) || text.galley.text().contains("Add measurement"))));
    }
}

struct Frame {
    values: Vec<f64>,
    columns: u32,
    revision: u64,
    format: String,
    reads: Cell<usize>,
    shared: Option<(std::sync::Arc<crate::client::SampleBytes>, Option<usize>)>,
}

impl Frame {
    fn new(values: Vec<f64>, columns: u32) -> Self {
        Self {
            values,
            columns,
            revision: 1,
            format: "F64".into(),
            reads: Cell::new(0),
            shared: None,
        }
    }
    fn region(&self) -> QueryRegion {
        QueryRegion {
            min_x: 0,
            min_y: 0,
            max_x: self.columns(),
            max_y: self.rows(),
        }
    }
}

impl ScalarFrame for Frame {
    fn shared_sample(
        &self,
    ) -> Option<(&std::sync::Arc<crate::client::SampleBytes>, Option<usize>)> {
        self.shared.as_ref().map(|(bytes, plane)| (bytes, *plane))
    }

    fn node_identity(&self) -> Option<crate::client::NodeIdentity> {
        None
    }
    fn columns(&self) -> u32 {
        self.columns
    }
    fn rows(&self) -> u32 {
        self.values.len() as u32 / self.columns
    }
    fn sample_revision(&self) -> u64 {
        self.revision
    }
    fn format_label(&self) -> String {
        self.format.clone()
    }
    fn validate(&self) -> Result<usize, String> {
        Ok(self.values.len())
    }
    fn value(&self, index: usize) -> f64 {
        self.reads.set(self.reads.get() + 1);
        self.values[index]
    }
    fn integer_values(&self) -> bool {
        false
    }
}

fn close(actual: f64, expected: f64) {
    assert!(
        (actual - expected).abs() <= 1e-12 * expected.abs().max(1.0),
        "{actual} != {expected}"
    );
}

fn region_statistics(
    frame: &dyn ScalarFrame,
    region: QueryRegion,
) -> Result<Option<RegionStatistics>, String> {
    selected_statistics(frame, region, &RegionStatistic::ALL)
}

#[test]
fn selected_statistics_preserve_values_and_skip_unneeded_passes() {
    use RegionStatistic::*;

    for values in [
        vec![-3.0, 1.0, 5.0, f64::NAN],
        vec![1e12 - 1.0, 1e12, 1e12 + 1.0, f64::INFINITY],
        vec![f64::MAX, 1.0, -f64::MAX, 0.0],
        vec![f64::MAX, f64::MAX, -f64::MAX, f64::from_bits(1)],
        vec![0.0, -0.0, f64::NAN, 0.0],
        vec![f64::NAN, f64::INFINITY, f64::NEG_INFINITY, f64::NAN],
    ] {
        let frame = Frame::new(values, 2);
        let all = region_statistics(&frame, frame.region()).unwrap().unwrap();
        for mask in 1..(1 << RegionStatistic::ALL.len()) {
            let selected: Vec<_> = RegionStatistic::ALL
                .into_iter()
                .enumerate()
                .filter_map(|(index, statistic)| (mask & (1 << index) != 0).then_some(statistic))
                .collect();
            frame.reads.set(0);
            let stats = selected_statistics(&frame, frame.region(), &selected)
                .unwrap()
                .unwrap();
            for statistic in RegionStatistic::ALL {
                let value = |result: RegionStatistics| match statistic {
                    FiniteSampleCount => result.count,
                    Minimum => result.minimum.to_bits(),
                    Maximum => result.maximum.to_bits(),
                    Mean => result.mean.to_bits(),
                    StandardDeviation => result.standard_deviation.to_bits(),
                    Sum => result.sum.to_bits(),
                    RootMeanSquare => result.root_mean_square.to_bits(),
                };
                if selected.contains(&statistic) {
                    assert_eq!(value(stats), value(all), "{selected:?}");
                }
            }
            let passes = if all.count == 0 || all.root_mean_square == 0.0 {
                1
            } else if selected.contains(&StandardDeviation) {
                3
            } else if [Mean, Sum, RootMeanSquare]
                .iter()
                .any(|s| selected.contains(s))
            {
                2
            } else {
                1
            };
            assert_eq!(frame.reads.get(), 4 * passes, "{selected:?}");
        }
        frame.reads.set(0);
        assert!(
            selected_statistics(&frame, frame.region(), &[])
                .unwrap()
                .is_none()
        );
        assert_eq!(frame.reads.get(), 0);
    }
}

#[test]
fn signed_finite_values_use_population_deviation_and_raw_rms() {
    let frame = Frame::new(vec![-3.0, -1.0, 1.0, 3.0, f64::NAN, f64::INFINITY], 3);
    let stats = region_statistics(&frame, frame.region()).unwrap().unwrap();
    assert_eq!(stats.count, 4);
    assert_eq!(
        (stats.minimum, stats.maximum, stats.mean, stats.sum),
        (-3.0, 3.0, 0.0, 0.0)
    );
    close(stats.standard_deviation, 5.0_f64.sqrt());
    close(stats.root_mean_square, 5.0_f64.sqrt());
}

#[test]
fn constant_and_nonfinite_regions_have_unambiguous_readouts() {
    let constant = Frame::new(vec![-7.0; 9], 3);
    let stats = region_statistics(&constant, constant.region())
        .unwrap()
        .unwrap();
    assert_eq!(stats.mean, -7.0);
    assert_eq!(stats.standard_deviation, 0.0);
    assert_eq!(stats.sum, -63.0);
    assert_eq!(stats.root_mean_square, 7.0);
    let invalid = Frame::new(vec![f64::NAN, f64::INFINITY, f64::NEG_INFINITY], 3);
    let stats = region_statistics(&invalid, invalid.region())
        .unwrap()
        .unwrap();
    assert_eq!(stats.readout(RegionStatistic::FiniteSampleCount), "0");
    for statistic in RegionStatistic::ALL.into_iter().skip(1) {
        assert_eq!(stats.readout(statistic), "—");
    }
}

#[test]
fn cropped_regions_only_include_inside_samples() {
    let frame = Frame::new(vec![1.0, 2.0, 900.0, 4.0, 8.0, 800.0], 3);
    let stats = region_statistics(
        &frame,
        QueryRegion {
            min_x: 0,
            min_y: 0,
            max_x: 2,
            max_y: 2,
        },
    )
    .unwrap()
    .unwrap();
    assert_eq!(stats.count, 4);
    close(stats.mean, 3.75);
    assert_eq!(stats.sum, 15.0);
}

#[test]
fn large_offset_variance_and_extreme_magnitude_rms_remain_finite() {
    let frame = Frame::new(vec![1e12 - 1.0, 1e12, 1e12 + 1.0], 3);
    let stats = region_statistics(&frame, frame.region()).unwrap().unwrap();
    close(stats.standard_deviation, (2.0_f64 / 3.0).sqrt());
    assert_eq!(stats.mean, 1e12);
    let frame = Frame::new(vec![-f64::MAX, f64::MAX], 2);
    let stats = region_statistics(&frame, frame.region()).unwrap().unwrap();
    assert_eq!(stats.mean, 0.0);
    assert_eq!(stats.sum, 0.0);
    assert_eq!(stats.root_mean_square, f64::MAX);
    assert_eq!(stats.standard_deviation, f64::MAX);
    let frame = Frame::new(vec![f64::MAX, f64::MAX], 2);
    let stats = region_statistics(&frame, frame.region()).unwrap().unwrap();
    assert_eq!(stats.mean, f64::MAX);
    assert_eq!(stats.root_mean_square, f64::MAX);
    assert_eq!(stats.standard_deviation, 0.0);
    assert_eq!(stats.readout(RegionStatistic::Sum), "—");
}

#[test]
fn cancelled_extreme_sum_preserves_small_remainder() {
    let frame = Frame::new(vec![f64::MAX, 1.0, -f64::MAX], 3);
    let stats = region_statistics(&frame, frame.region()).unwrap().unwrap();
    close(stats.sum, 1.0);
    close(stats.mean, 1.0 / 3.0);
}

#[test]
fn tiles_share_whole_image_statistics_for_the_same_sample_and_plane() {
    use RegionStatistic::{Minimum, RootMeanSquare};
    let context = egui::Context::default();
    let mut frame = Frame::new(vec![1., 2., 3., 4.], 2);
    let sample = std::sync::Arc::new(crate::client::SampleBytes::new(vec![]));
    frame.shared = Some((sample.clone(), Some(0)));
    let measure = |frame: &Frame, selected: Vec<_>, context: &egui::Context| {
        let mut display = ArrayDisplay::new(ScalarColormap::Grayscale);
        display.measurements.selected = selected;
        display
            .measurement_statistics(frame, Some(context))
            .unwrap()
            .unwrap()
    };
    let first = measure(&frame, vec![Minimum, RootMeanSquare], &context);
    assert_eq!(frame.reads.get(), 8);
    let shared = measure(&frame, vec![RootMeanSquare, Minimum], &context);
    assert_eq!(shared.minimum, first.minimum);
    assert_eq!(
        shared.root_mean_square.to_bits(),
        first.root_mean_square.to_bits()
    );
    assert_eq!(frame.reads.get(), 8);
    assert_eq!(std::sync::Arc::strong_count(&sample), 2);

    assert_eq!(measure(&frame, vec![Minimum], &context).minimum, 1.);
    assert_eq!(frame.reads.get(), 12);
    frame.shared.as_mut().unwrap().1 = Some(1);
    assert_eq!(measure(&frame, vec![Minimum], &context).minimum, 1.);
    assert_eq!(frame.reads.get(), 16);
    frame.shared = Some((
        std::sync::Arc::new(crate::client::SampleBytes::new(vec![])),
        Some(1),
    ));
    frame.values[0] = -5.;
    assert_eq!(measure(&frame, vec![Minimum], &context).minimum, -5.);
    assert_eq!(frame.reads.get(), 20);
    assert_eq!(
        measure(&frame, vec![Minimum], &egui::Context::default()).minimum,
        -5.
    );
    assert_eq!(frame.reads.get(), 24);
}

#[test]
fn selection_changes_invalidate_cached_statistics_but_display_transforms_do_not() {
    let mut frame = Frame::new(vec![1.0, 2.0, 3.0, 4.0], 2);
    let mut display = ArrayDisplay::new(ScalarColormap::Grayscale);
    display.measurements.selected = vec![RegionStatistic::Minimum];
    let stats = display
        .measurement_statistics(&frame, None)
        .unwrap()
        .unwrap();
    assert_eq!(stats.minimum, 1.0);
    assert!(stats.mean.is_nan());
    assert_eq!(frame.reads.get(), 4);
    display.measurements.selected = RegionStatistic::ALL.to_vec();
    let stats = display.measurement_statistics(&frame, None).unwrap();
    assert_eq!(frame.reads.get(), 16);
    display.measurements.selected.reverse();
    display.scale = Scale::Log;
    display.black = 2.0;
    display.white = 3.0;
    display.viewport = Viewport {
        min_x: 0.25,
        min_y: 0.25,
        max_x: 0.75,
        max_y: 0.75,
    };
    assert_eq!(display.measurement_statistics(&frame, None).unwrap(), stats);
    assert_eq!(frame.reads.get(), 16);
    frame.revision += 1;
    display.measurement_statistics(&frame, None).unwrap();
    assert_eq!(frame.reads.get(), 28);
    frame.format = "F32".into();
    display.measurement_statistics(&frame, None).unwrap();
    assert_eq!(frame.reads.get(), 40);
    frame.columns = 4;
    display.measurement_statistics(&frame, None).unwrap();
    assert_eq!(frame.reads.get(), 52);
    display.measurements.scope = MeasurementScope::QueryRegion;
    display.query_region = Some(QueryRegion {
        min_x: 0,
        min_y: 0,
        max_x: 1,
        max_y: 1,
    });
    assert_eq!(
        display
            .measurement_statistics(&frame, None)
            .unwrap()
            .unwrap()
            .mean,
        1.0
    );
    let reads = frame.reads.get();
    display.measurement_statistics(&frame, None).unwrap();
    assert_eq!(frame.reads.get(), reads);
    display.query_region = Some(QueryRegion {
        min_x: 1,
        min_y: 0,
        max_x: 2,
        max_y: 1,
    });
    assert_eq!(
        display
            .measurement_statistics(&frame, None)
            .unwrap()
            .unwrap()
            .mean,
        2.0
    );
    assert_eq!(frame.reads.get(), reads + 3);
    display.invalidate_source_frame();
    display.measurement_statistics(&frame, None).unwrap();
    assert_eq!(frame.reads.get(), reads + 6);
}

#[test]
fn saved_measurement_selection_is_ordered_deduplicated_and_legacy_compatible() {
    let display = ArrayDisplay::new(ScalarColormap::Grayscale);
    let mut saved = serde_json::to_value(display.presentation()).unwrap();
    saved["measurements"] = serde_json::json!({"scope": "whole_image", "selected": ["maximum", "mean", "maximum", "sum"]});
    let presentation: ArrayPresentation = serde_json::from_value(saved.clone()).unwrap();
    assert_eq!(
        presentation.measurements.selected,
        vec![
            RegionStatistic::Maximum,
            RegionStatistic::Mean,
            RegionStatistic::Sum
        ]
    );
    saved["measurements"]["selected"] = serde_json::json!(["strehl"]);
    assert!(serde_json::from_value::<ArrayPresentation>(saved.clone()).is_err());
    saved.as_object_mut().unwrap().remove("measurements");
    saved["show_query_statistics"] = true.into();
    let presentation: ArrayPresentation = serde_json::from_value(saved.clone()).unwrap();
    assert_eq!(
        presentation.measurements,
        Measurements::legacy_query_statistics()
    );
    saved["measurements"] = serde_json::json!({"scope":"whole_image", "selected":[]});
    let presentation: ArrayPresentation = serde_json::from_value(saved).unwrap();
    assert!(presentation.measurements.selected.is_empty());
    assert!(!presentation.show_query_statistics);
}

#[test]
fn restored_selections_cannot_exceed_the_closed_statistic_set() {
    let mut display = ArrayDisplay::new(ScalarColormap::Grayscale);
    let mut presentation = display.presentation();
    presentation.measurements.selected = vec![RegionStatistic::Sum; 1000];
    display.restore_presentation(&presentation);
    assert_eq!(display.measurements.selected, vec![RegionStatistic::Sum]);
}

#[test]
fn measurement_labels_keep_their_positions_as_values_change() {
    for width in [240.0, 320.0, 600.0] {
        for font_scale in [1.0, 1.4] {
            let context = egui::Context::default();
            context.global_style_mut(|style| {
                for font in style.text_styles.values_mut() {
                    font.size *= font_scale;
                }
            });
            let mut display = ArrayDisplay::new(ScalarColormap::Grayscale);
            display.measurements.selected = RegionStatistic::ALL.to_vec();
            let mut positions = Vec::new();
            for magnitude in [1.0, -1.2345e30, -1.2345e-308] {
                let frame = Frame::new(vec![magnitude; 4], 2);
                let statistics = region_statistics(&frame, frame.region()).unwrap();
                let mut right = 0.0;
                let mut expected_height = 0.0;
                let mut actual_height = 0.0;
                let output = context.run_test_ui(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(width, 600.0),
                        )),
                        ..Default::default()
                    },
                    |ui| {
                        expected_height =
                            display.measurement_footer_height(ui, ui.available_width());
                        display.show_measurement_readouts(ui, Some(&frame), statistics, None);
                        right = ui.min_rect().right();
                        actual_height = ui.min_rect().height();
                    },
                );
                assert!(
                    right <= width,
                    "measurement cards overflow at {width}: {right}"
                );
                assert!(
                    (expected_height - actual_height).abs() <= 0.0625,
                    "value changed card height at width {width}, font scale {font_scale}, magnitude {magnitude}: predicted {expected_height}, actual {actual_height}"
                );
                for shape in &output.shapes {
                    if let egui::Shape::Text(text) = &shape.shape {
                        assert!(
                            shape
                                .clip_rect
                                .contains_rect(text.galley.rect.translate(text.pos.to_vec2()))
                        );
                    }
                }
                positions.push(RegionStatistic::ALL.map(|statistic| {
                    output
                        .shapes
                        .iter()
                        .find_map(|shape| match &shape.shape {
                            egui::Shape::Text(text) if text.galley.text() == statistic.label() => {
                                Some(text.pos)
                            }
                            _ => None,
                        })
                        .expect("selected readout label")
                }));
            }
            assert_eq!(
                positions[0], positions[1],
                "readout labels shifted with values at {width}"
            );
            assert_eq!(
                positions[0], positions[2],
                "readout labels shifted with tiny signed values at {width}"
            );
        }
    }
}

#[test]
fn broad_range_cancellation_preserves_unscaled_residuals() {
    let actual = [1e-20, 1e-15].map(|residual| {
        let frame = Frame::new(vec![1e308, residual, -1e308], 3);
        let stats = region_statistics(&frame, frame.region()).unwrap().unwrap();
        (stats.sum, stats.mean)
    });
    assert_eq!(actual, [(1e-20, 1e-20 / 3.0), (1e-15, 1e-15 / 3.0)]);
}

#[test]
fn overflowing_cancellation_with_normalization_loss_is_unavailable() {
    let frame = Frame::new(vec![f64::MAX, f64::MAX, -f64::MAX, -f64::MAX, 1e-20], 5);
    let stats = region_statistics(&frame, frame.region()).unwrap().unwrap();
    // The exact residual is 1e-20. An unsupported overflow must never report zero.
    assert!(stats.sum == 1e-20 || !stats.sum.is_finite());
    assert!(stats.mean == 1e-20 / 5.0 || !stats.mean.is_finite());
    assert_eq!(stats.count, 5);
    assert!(stats.standard_deviation.is_finite());
    assert!(stats.root_mean_square.is_finite());
}
