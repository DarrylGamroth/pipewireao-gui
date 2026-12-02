use egui_plot::{Bar, BarChart, GridInput, GridMark, HPlacement, Plot};

use super::measurements::finite_region_values;
use super::{ArrayDisplay, MeasurementScope, QueryRegion, ScalarFrame, Scale, format_level};
use crate::client::NodeIdentity;
use crate::settings_search::Section;
use crate::view_panel::hover;
use crate::view_panel::layout::{settings_combo, show_settings_grid};

pub(super) const DEFAULT_BINS: usize = 64;
pub(super) const BIN_PRESETS: [usize; 4] = [32, DEFAULT_BINS, 128, 256];

struct Histogram {
    minimum: f64,
    maximum: f64,
    counts: Vec<u64>,
}

impl Histogram {
    fn from_frame(frame: &dyn ScalarFrame, region: QueryRegion, bins: usize) -> Option<Self> {
        let (minimum, maximum, count) = finite_region_values(frame, region).fold(
            (f64::INFINITY, f64::NEG_INFINITY, 0),
            |(min, max, count), value| (min.min(value), max.max(value), count + 1),
        );
        if count == 0 {
            return None;
        }

        let mut counts = vec![0; if minimum == maximum { 1 } else { bins }];
        if minimum == maximum {
            counts[0] = count;
        } else {
            let span = maximum - minimum;
            for value in finite_region_values(frame, region) {
                let fraction = if span.is_finite() {
                    (value - minimum) / span
                } else {
                    // Avoid overflow for finite samples spanning nearly all of f64.
                    (value * 0.5 - minimum * 0.5) / (maximum * 0.5 - minimum * 0.5)
                };
                let bin = ((fraction * bins as f64) as usize).min(bins - 1);
                counts[bin] += 1;
            }
        }
        Some(Self {
            minimum,
            maximum,
            counts,
        })
    }

    fn show(&self, ui: &mut egui::Ui, count_axis_width: f32, log_scale: bool) {
        let (minimum, maximum) = (self.minimum, self.maximum);
        let constant = minimum == maximum;
        let bins = self.counts.len() as f64;
        // Use bin coordinates for the plot, even when the raw range spans all of f64.
        let value_at = move |edge: f64| {
            let fraction = (edge / bins).clamp(0.0, 1.0);
            let span = maximum - minimum;
            if span.is_finite() {
                (minimum + span * fraction).min(maximum)
            } else {
                (1.0 - fraction) * minimum + fraction * maximum
            }
        };
        let counts = &self.counts;
        let bars = counts
            .iter()
            .enumerate()
            .map(|(index, &count)| {
                Bar::new(index as f64 + 0.5, count_height(count, log_scale)).width(1.0)
            })
            .collect();
        let plot = Plot::new("array-histogram-plot")
            .show_axes([true, count_axis_width > 0.0])
            .allow_drag(false)
            .allow_zoom(false)
            .allow_scroll(false)
            .allow_boxed_zoom(false)
            .allow_axis_zoom_drag(false)
            .show_x(false)
            .show_y(false)
            .x_axis_label(if constant {
                format_level(minimum)
            } else {
                "Value".into()
            })
            .x_axis_formatter(move |mark, _| {
                if !constant && (0.0..=bins).contains(&mark.value) {
                    format_level(value_at(mark.value))
                } else {
                    String::new()
                }
            })
            .y_axis_label("Samples")
            .y_axis_position(HPlacement::Right)
            .y_axis_min_width(count_axis_width)
            .y_axis_formatter(move |mark, _| {
                let samples = if log_scale {
                    10.0_f64.powi(mark.value as i32 - 1)
                } else {
                    mark.value
                };
                if samples >= 0.0 && samples.fract() == 0.0 {
                    if samples < 1_000_000.0 {
                        format!("{samples:.0}")
                    } else {
                        format!("{samples:.1e}")
                    }
                } else {
                    String::new()
                }
            });
        let plot = if log_scale {
            plot.y_grid_spacer(log_count_grid)
        } else {
            plot
        };
        let plot = plot.show(ui, |plot| {
            plot.bar_chart(BarChart::new("Histogram", bars));
        });

        let Some(pointer) = plot.response.hover_pos() else {
            return;
        };
        let x = plot.transform.value_from_position(pointer).x;
        if !(0.0..=counts.len() as f64).contains(&x) {
            return;
        }
        let index = (x as usize).min(counts.len() - 1);
        let count = counts[index];
        let top = plot
            .transform
            .position_from_point_y(count_height(count, log_scale));
        let bottom = plot.transform.position_from_point_y(0.0);
        let hit = egui::Rangef::new(top, bottom).expand(ui.style().interaction.interact_radius);
        if count > 0 && hit.contains(pointer.y) {
            let lower = format_level(value_at(index as f64));
            let value = if constant {
                lower
            } else {
                let upper = format_level(value_at(index as f64 + 1.0));
                format!("{lower} to {upper}")
            };
            plot.response.on_hover_ui_at_pointer(|ui| {
                hover::show_title(ui, "Histogram");
                hover::show_row(ui, "Value", egui::RichText::new(value).monospace());
                hover::show_row(
                    ui,
                    "Samples",
                    egui::RichText::new(count.to_string()).monospace(),
                );
            });
        }
    }
}

fn count_height(count: u64, log_scale: bool) -> f64 {
    let count = count as f64;
    if log_scale && count > 0.0 {
        // Reserve the baseline for empty bins so counts of one still draw a bar.
        count.log10() + 1.0
    } else {
        count
    }
}

fn log_count_grid(input: GridInput) -> Vec<GridMark> {
    let step = (input.base_step_size * 2.0).ceil().max(1.0) as usize;
    // Positions 1 through 20 represent powers of ten that fit in u64.
    (1..=20)
        .step_by(step)
        .map(|position| GridMark {
            value: position as f64,
            step_size: step as f64,
        })
        .filter(|mark| (input.bounds.0..=input.bounds.1).contains(&mark.value))
        .collect()
}

#[derive(PartialEq, Eq)]
struct HistogramKey {
    source: Option<NodeIdentity>,
    revision: u64,
    dimensions: [u32; 2],
    region: QueryRegion,
    bins: usize,
}

#[derive(Default)]
pub(super) struct HistogramCache {
    entry: Option<(HistogramKey, Option<Histogram>)>,
}

impl HistogramCache {
    pub(super) fn clear(&mut self) {
        self.entry = None;
    }

    fn get(
        &mut self,
        frame: &dyn ScalarFrame,
        region: QueryRegion,
        bins: usize,
    ) -> Option<&Histogram> {
        let key = HistogramKey {
            source: frame.node_identity(),
            revision: frame.sample_revision(),
            dimensions: [frame.columns(), frame.rows()],
            region,
            bins,
        };
        if !self
            .entry
            .as_ref()
            .is_some_and(|(cached, _)| *cached == key)
        {
            self.entry = Some((key, Histogram::from_frame(frame, region, bins)));
        }
        self.entry.as_ref().and_then(|(_, data)| data.as_ref())
    }
}

impl ArrayDisplay {
    pub(crate) fn show_histogram_settings(
        &mut self,
        ui: &mut egui::Ui,
        frame: Option<&dyn ScalarFrame>,
    ) {
        let previous = self.histogram_scope;
        Section::new("Histogram")
            .keywords("Scope Off Samples Count scale Linear Log Bins 32 64 128 256")
            .matching_child(crate::settings_search::matches_any(
                ui,
                MeasurementScope::ALL.map(MeasurementScope::label),
            ))
            .show(ui, |ui| {
                show_settings_grid(ui, "array-histogram-settings", |ui| {
                    ui.label("Scope");
                    settings_combo(
                        ui,
                        egui::ComboBox::from_id_salt("array-histogram-scope").selected_text(
                            self.histogram_scope.map_or("Off", MeasurementScope::label),
                        ),
                        |ui| {
                            ui.selectable_value(&mut self.histogram_scope, None, "Off");
                            for scope in MeasurementScope::ALL {
                                ui.selectable_value(
                                    &mut self.histogram_scope,
                                    Some(scope),
                                    scope.label(),
                                );
                            }
                        },
                    );
                    ui.end_row();
                    ui.label("Count scale");
                    let linear = Scale::Linear.label();
                    let log = Scale::Log.label();
                    settings_combo(
                        ui,
                        egui::ComboBox::from_id_salt("histogram-count-scale").selected_text(
                            if self.histogram_log_scale {
                                log
                            } else {
                                linear
                            },
                        ),
                        |ui| {
                            ui.selectable_value(&mut self.histogram_log_scale, false, linear);
                            ui.selectable_value(&mut self.histogram_log_scale, true, log);
                        },
                    );
                    ui.end_row();
                    ui.label("Bins");
                    settings_combo(
                        ui,
                        egui::ComboBox::from_id_salt("histogram-bins")
                            .selected_text(self.histogram_bins.to_string()),
                        |ui| {
                            for bins in BIN_PRESETS {
                                ui.selectable_value(
                                    &mut self.histogram_bins,
                                    bins,
                                    bins.to_string(),
                                );
                            }
                        },
                    );
                    ui.end_row();
                });
            });
        if previous != self.histogram_scope {
            self.histogram.clear();
            if self.histogram_scope == Some(MeasurementScope::QueryRegion)
                && self.query_region.is_none()
                && let Some(frame) = frame.filter(|frame| frame.validate().is_ok())
            {
                self.set_query_enabled(true, frame.columns(), frame.rows());
            }
        }
    }

    pub(super) fn histogram_height(&self, available: egui::Vec2) -> f32 {
        if self.histogram_scope.is_none() || available.y < 130.0 || available.x < 100.0 {
            0.0
        } else {
            (available.y * 0.38).clamp(66.0, 172.0)
        }
    }

    pub(super) fn show_histogram(
        &mut self,
        ui: &mut egui::Ui,
        frame: &dyn ScalarFrame,
        image: egui::Rect,
        footer_bottom: Option<f32>,
        height: f32,
    ) {
        let Some(scope) = self.histogram_scope else {
            return;
        };
        let region = match scope {
            MeasurementScope::WholeImage => Some(QueryRegion {
                min_x: 0,
                min_y: 0,
                max_x: frame.columns(),
                max_y: frame.rows(),
            }),
            MeasurementScope::QueryRegion => self.query_region,
        }
        .filter(|region| region.is_valid());

        // Give the count axis its own space, so the grid aligns with the image.
        let count_axis_width = ui.text_style_height(&egui::TextStyle::Body) * 5.0;
        let count_axis_width = if ui.max_rect().right() - image.right() >= count_axis_width {
            count_axis_width
        } else {
            0.0
        };
        let top = footer_bottom.unwrap_or(image.bottom()).max(image.bottom()) + 10.0;
        let plot = egui::Rect::from_min_size(
            egui::pos2(image.left(), top),
            egui::vec2(image.width() + count_axis_width, height - 16.0),
        );
        let log_scale = self.histogram_log_scale;
        let bins = self.histogram_bins;
        ui.scope_builder(
            egui::UiBuilder::new()
                .id_salt("array-histogram")
                .max_rect(plot)
                .layout(egui::Layout::top_down(egui::Align::Min)),
            |ui| {
                let message = if let Some(region) = region {
                    if let Some(histogram) = self.histogram.get(frame, region, bins) {
                        histogram.show(ui, count_axis_width, log_scale);
                        return;
                    }
                    "No finite samples"
                } else {
                    self.histogram.clear();
                    "Select a query region"
                };
                ui.centered_and_justified(|ui| ui.weak(message));
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::array_display::tests::ndarray_f32;
    use crate::client::NdArrayLayout;
    use crate::operator_view::ScalarColormap;
    use crate::test_ui::HeadlessContext as _;

    #[test]
    fn bin_presets_recount_finite_logical_samples_in_the_same_frame_and_region() {
        let frame = ndarray_f32(
            2,
            3,
            NdArrayLayout::ColumnMajor,
            vec![100.0, -120.0, -32.0, f32::NAN, 0.0, 32.0],
        );
        let region = QueryRegion {
            min_x: 1,
            min_y: 0,
            max_x: 3,
            max_y: 2,
        };
        let mut cache = HistogramCache::default();
        for bins in BIN_PRESETS {
            let histogram = cache.get(&frame, region, bins).unwrap();
            assert_eq!((histogram.minimum, histogram.maximum), (-32.0, 32.0));
            assert_eq!(histogram.counts.len(), bins);
            assert_eq!(histogram.counts.iter().sum::<u64>(), 3);
            for bin in [0, bins / 2, bins - 1] {
                assert_eq!(histogram.counts[bin], 1);
            }
        }
    }

    #[test]
    fn log_scale_shows_the_last_bar_and_uses_an_unclipped_raw_count_tooltip() {
        let mut values = vec![0.0; 32 * 32];
        *values.last_mut().unwrap() = 64.0;
        let frame = ndarray_f32(32, 32, NdArrayLayout::RowMajor, values);
        let context = egui::Context::default();
        context.global_style_mut(|style| style.interaction.tooltip_delay = 0.0);
        let mut display = ArrayDisplay::new(ScalarColormap::Grayscale);
        display.histogram_scope = Some(MeasurementScope::WholeImage);
        display.histogram_log_scale = true;

        let mut paint = |events| {
            let mut image = egui::Rect::NOTHING;
            let output = context.run_test_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(600.0, 400.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| {
                    image = display
                        .show(ui, &frame, true)
                        .unwrap()
                        .unwrap()
                        .response
                        .rect;
                },
            );
            (image, output)
        };
        paint(vec![]);
        let (image, output) = paint(vec![]);
        assert!(output.shapes.iter().any(|shape| {
            matches!(&shape.shape, egui::Shape::Text(text) if text.galley.text() == "100")
        }));
        let bar = output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Rect(rect)
                    if rect.rect.top() > image.bottom()
                        && rect.rect.left() > image.center().x
                        && rect.rect.width() < 10.0
                        && rect.rect.height() > 10.0 =>
                {
                    Some(rect.rect)
                }
                _ => None,
            })
            .expect("the count of one in the last bin draws a visible bar");

        paint(vec![egui::Event::PointerMoved(bar.center())]);
        let (_, output) = paint(vec![]);
        for label in ["Histogram", "63 to 64", "1"] {
            assert!(output.shapes.iter().any(|shape| matches!(
                &shape.shape,
                egui::Shape::Text(text) if text.galley.text() == label
                    && shape.clip_rect.top() < image.bottom()
                    && shape.clip_rect.contains_rect(text.galley.rect.translate(text.pos.to_vec2()))
            )), "missing unclipped tooltip text {label}");
        }
    }

    #[test]
    fn plot_reserves_space_only_when_enabled_and_follows_selection_and_frame() {
        let mut frame = ndarray_f32(
            2,
            2,
            NdArrayLayout::RowMajor,
            vec![5.0, f32::NAN, 5.0, f32::INFINITY],
        );
        let context = egui::Context::default();
        let mut display = ArrayDisplay::new(ScalarColormap::Grayscale);
        let paint = |display: &mut ArrayDisplay, frame: &dyn ScalarFrame| {
            let mut image = egui::Rect::NOTHING;
            let output = context.run_test_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(320.0, 300.0),
                    )),
                    ..Default::default()
                },
                |ui| {
                    image = display
                        .show(ui, frame, true)
                        .unwrap()
                        .unwrap()
                        .response
                        .rect;
                },
            );
            (image, output)
        };

        let (full_image, _) = paint(&mut display, &frame);
        assert!(display.histogram.entry.is_none());

        display.histogram_scope = Some(MeasurementScope::WholeImage);
        let (image, output) = paint(&mut display, &frame);
        assert!(image.height() < full_image.height());
        let plot = output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Rect(rect)
                    if rect.fill == context.global_style().visuals.extreme_bg_color
                        && rect.rect.top() > image.bottom() =>
                {
                    Some(rect.rect)
                }
                _ => None,
            })
            .expect("histogram plotted below the image");
        assert!((image.left() - plot.left()).abs() <= 1.0);
        assert!((image.right() - plot.right()).abs() <= 1.0);
        assert!(plot.top() - image.bottom() >= 9.0);
        let (_, histogram) = display.histogram.entry.as_ref().unwrap();
        let histogram = histogram.as_ref().unwrap();
        assert_eq!(
            (histogram.minimum, histogram.maximum, histogram.counts[0]),
            (5.0, 5.0, 2)
        );

        display.histogram_scope = Some(MeasurementScope::QueryRegion);
        display.query_region = Some(QueryRegion {
            min_x: 1,
            min_y: 0,
            max_x: 2,
            max_y: 2,
        });
        paint(&mut display, &frame);
        assert!(display.histogram.entry.as_ref().unwrap().1.is_none());

        frame.sample_revision += 1;
        frame.bytes = ndarray_f32(2, 2, NdArrayLayout::RowMajor, vec![5.0, 7.0, 5.0, 7.0]).bytes;
        paint(&mut display, &frame);
        let histogram = display
            .histogram
            .entry
            .as_ref()
            .unwrap()
            .1
            .as_ref()
            .unwrap();
        assert_eq!((histogram.minimum, histogram.counts[0]), (7.0, 2));

        display.invalidate_source_frame();
        assert!(display.histogram.entry.is_none());
        assert_eq!(display.histogram_scope, Some(MeasurementScope::QueryRegion));
    }
}
