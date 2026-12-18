//! Plot navigation and a shared cursor over real, frame-associated samples.

use super::*;

/// Resolve an observed series by its stable slot or published pupil index.
pub fn series_color(schema: &str, series_index: usize, channel_index: usize) -> egui::Color32 {
    let index = if schema == crate::schemas::PYRAMID_PUPIL_FLUX_ADU_F64_V1 {
        channel_index
    } else {
        series_index
    };
    channel_color(index)
}

// One item keeps the original sample indices for hovering and autoscale,
// even where the path changes opacity or crosses an earlier sample.
struct Trajectory {
    base: egui_plot::PlotItemBase,
    points: Vec<egui_plot::PlotPoint>,
    bands: Vec<TrailBand>,
}

impl egui_plot::PlotItem for Trajectory {
    fn shapes(
        &self,
        ui: &egui::Ui,
        transform: &egui_plot::PlotTransform,
        shapes: &mut Vec<egui::Shape>,
    ) {
        for band in &self.bands {
            if band.samples.start() == band.samples.end() {
                shapes.push(egui::Shape::circle_filled(
                    transform.position_from_point(&self.points[*band.samples.start()]),
                    1.5,
                    self.color().gamma_multiply(band.strength),
                ));
                continue;
            }
            let path = self.points[band.samples.clone()]
                .iter()
                .map(|p| transform.position_from_point(p))
                .collect();
            // Cap the contrast of old strokes even where many crossings stack.
            let colour = ui
                .visuals()
                .extreme_bg_color
                .lerp_to_gamma(self.color(), band.strength);
            shapes.push(egui::Shape::line(
                path,
                egui::Stroke::new(1.5, colour.gamma_multiply(band.strength)),
            ));
        }
    }

    fn color(&self) -> egui::Color32 {
        channel_color(1)
    }
    fn geometry(&self) -> egui_plot::PlotGeometry<'_> {
        egui_plot::PlotGeometry::Points(&self.points)
    }
    fn bounds(&self) -> egui_plot::PlotBounds {
        let mut bounds = egui_plot::PlotBounds::NOTHING;
        for point in &self.points {
            bounds.extend_with(point);
        }
        bounds
    }
    fn base(&self) -> &egui_plot::PlotItemBase {
        &self.base
    }
    fn base_mut(&mut self) -> &mut egui_plot::PlotItemBase {
        &mut self.base
    }
    fn initialize(&mut self, _: std::ops::RangeInclusive<f64>) {}
}

fn tick_label(mut mark: GridMark, unit: DisplayUnit<'_>) -> String {
    mark.value = unit.to_display(mark.value);
    mark.step_size = unit.to_display(mark.step_size);
    measurement_tick_label(mark)
}

fn hover_value(value: f64) -> String {
    if value != 0.0 && value.abs() < 0.000_000_5 {
        format!("{value:.6e}")
    } else {
        format!("{value:.6}")
    }
}

impl TimeSeriesPanel {
    fn nearest_measurement(&self, time: f64, start: f64) -> Option<&Measurement> {
        self.visible_history(start).min_by(|a, b| {
            (a.elapsed_seconds - time)
                .abs()
                .total_cmp(&(b.elapsed_seconds - time).abs())
        })
    }

    pub(super) fn plot(&mut self, ui: &mut egui::Ui, spec: &TimeSeriesView, panel_id: egui::Id) {
        if let Some(axes) = self.axes(spec).cloned() {
            self.plot_xy(ui, spec, &axes, panel_id);
            return;
        }
        let time_bounds = self.time_bounds();
        let [start, end] = time_bounds;
        let plot_id = panel_id.with("measurement-series");
        let hidden = (!self.reset_plot)
            .then(|| egui_plot::PlotMemory::load(ui.ctx(), plot_id))
            .flatten()
            .map(|memory| memory.hidden_items)
            .unwrap_or_default();
        let plot = egui_plot::Plot::new(("measurement-series", &spec.id)).id(plot_id);
        let plot = if std::mem::take(&mut self.reset_plot) {
            plot.reset()
        } else {
            plot
        };
        let channels = self.channels(spec);
        let schema = self
            .input_contract
            .as_ref()
            .map_or(spec.expected_schema.as_str(), |contract| {
                contract.schema.as_str()
            });
        let (time_axis, x_unit) = self.time_display_axis(spec, time_bounds);
        let (_, y_axis) = self.time_labels(spec);
        let selected_channels = &self.presentation.selected_channels;
        let visible_channels = if hidden.is_empty() {
            Cow::Borrowed(selected_channels.as_slice())
        } else {
            Cow::Owned(
                selected_channels
                    .iter()
                    .enumerate()
                    .map(|(index, selected)| {
                        *selected && !hidden.contains(&egui_plot::ItemId::new(index))
                    })
                    .collect(),
            )
        };
        let y_unit = self.time_value_unit(spec, start, &visible_channels);
        plot.legend(egui_plot::Legend::default().grouping(egui_plot::LegendGrouping::ById))
            .allow_scroll(false)
            .show_crosshair(false)
            .x_axis_formatter(|mark, _| tick_label(mark, x_unit))
            .y_axis_formatter(|mark, _| tick_label(mark, y_unit))
            .x_axis_label(time_axis.as_ref())
            .y_axis_label(format!("{y_axis} ({})", y_unit.label()))
            .include_x(start)
            .include_x(end)
            .label_formatter(|position| {
                let time = match position {
                    egui_plot::HoverPosition::NearDataPoint { position, .. }
                    | egui_plot::HoverPosition::Elsewhere { position } => position.x,
                };
                let point = self.nearest_measurement(time, start)?;
                let elapsed = hover_value(x_unit.to_display(point.elapsed_seconds));
                let mut lines = vec![format!("{time_axis}: {elapsed}")];
                for (index, channel) in channels.iter().enumerate() {
                    if visible_channels[index] {
                        let (value, units) = if y_unit.label() == "mixed units" {
                            (
                                point.values[index],
                                crate::units::compact_units(
                                    self.channel_units(channel.index, spec),
                                ),
                            )
                        } else {
                            (y_unit.to_display(point.values[index]), y_unit.label())
                        };
                        lines.push(format!("{}: {} {units}", channel.title, hover_value(value)));
                    }
                }
                (lines.len() > 1).then(|| lines.join("\n"))
            })
            .show(ui, |plot| {
                if plot.response().contains_pointer() {
                    // egui already routes Ctrl-wheel and pinch to its zoom delta.
                    // Ordinary wheel input uses the same built-in plot-bound transform.
                    let scroll = plot.ctx().input(|input| input.smooth_scroll_delta().y);
                    if scroll != 0. {
                        plot.zoom_bounds_around_hovered(egui::Vec2::splat(
                            (scroll * 0.01).exp().clamp(0.1, 10.),
                        ));
                        plot.ctx()
                            .input_mut(|input| input.smooth_scroll_delta.y = 0.);
                    }
                }
                let cursor = plot
                    .response()
                    .hovered()
                    .then(|| plot.pointer_coordinate())
                    .flatten()
                    .and_then(|position| self.nearest_measurement(position.x, start));
                if self.presentation.link_cursor
                    && let Some(p) = cursor
                {
                    plot.ctx().data_mut(|d| {
                        d.insert_temp(analysis::cursor_id(self.source), Some(p.timestamp_ns))
                    });
                }
                let cursor = cursor.or_else(|| self.cursor());
                for (index, channel) in channels.iter().enumerate() {
                    if selected_channels[index] {
                        let color = series_color(schema, index, channel.index);
                        let mut line = Vec::new();
                        let mut isolated = Vec::new();
                        let mut first = true;
                        let mut emit = |line: &mut Vec<[f64; 2]>| {
                            if line.len() == 1 {
                                isolated.push(line.pop().unwrap());
                            } else if !line.is_empty() {
                                plot.line(
                                    egui_plot::Line::new(
                                        if first { channel.title.as_str() } else { "" },
                                        std::mem::take(line),
                                    )
                                    .id(index)
                                    .color(color)
                                    .allow_hover(false),
                                );
                                first = false;
                            }
                        };
                        for point in self.visible_history(start) {
                            if point.gap {
                                emit(&mut line);
                            }
                            line.push([point.elapsed_seconds, point.values[index]]);
                        }
                        emit(&mut line);
                        if !isolated.is_empty() {
                            plot.points(
                                egui_plot::Points::new(
                                    if first { channel.title.as_str() } else { "" },
                                    isolated,
                                )
                                .id(index)
                                .radius(1.5)
                                .color(color)
                                .allow_hover(false),
                            );
                        }
                        if let Some(point) = cursor.filter(|_| visible_channels[index]) {
                            plot.points(
                                egui_plot::Points::new(
                                    "",
                                    vec![[point.elapsed_seconds, point.values[index]]],
                                )
                                .id(index)
                                .radius(4.)
                                .color(color)
                                .allow_hover(false),
                            );
                        }
                    }
                }
                if visible_channels.contains(&true)
                    && let Some(point) = cursor
                {
                    plot.vline(egui_plot::VLine::new("", point.elapsed_seconds).allow_hover(false));
                }
            });
    }
}

impl TimeSeriesPanel {
    fn plot_xy(
        &mut self,
        ui: &mut egui::Ui,
        spec: &TimeSeriesView,
        axes: &crate::operator_view::XyAxes,
        panel_id: egui::Id,
    ) {
        let Some([x, y]) = self.xy_indices(spec, axes) else {
            ui.label("Declare both X/Y channel indices to display the trajectory");
            return;
        };
        let time_bounds = self.time_bounds();
        let [start, _] = time_bounds;
        let fixed_range = self.xy_range(spec);
        let reset_plot = std::mem::take(&mut self.reset_plot);
        let [x_unit, y_unit] = self.xy_display_units(spec, axes, fixed_range);
        let equal_axes_aspect = self.equal_axes_aspect(axes);
        // For equal axes with different input prefixes, draw X in Y's input unit.
        // egui_plot uses an absolute tolerance when comparing data aspect ratios.
        let x_aspect = equal_axes_aspect.unwrap_or(1.0);
        let x_tick_unit = if x_aspect == 1.0 { x_unit } else { y_unit };
        let points: Vec<_> = self
            .visible_history(start)
            .map(|point| egui_plot::PlotPoint::new(point.values[x] / x_aspect, point.values[y]))
            .collect();
        let mut chart =
            egui_plot::Plot::new(("measurement-xy", &spec.id)).id(panel_id.with("measurement-xy"));
        if reset_plot {
            chart = chart.reset();
        }
        let (time_axis, time_unit) = self.time_display_axis(spec, time_bounds);
        if equal_axes_aspect.is_some() {
            chart = chart.data_aspect(1.0);
        }
        if fixed_range.is_some() {
            chart = chart
                .allow_zoom(false)
                .allow_drag(false)
                .allow_axis_zoom_drag(false)
                .allow_boxed_zoom(false);
        }
        chart
            .allow_scroll(false)
            .show_crosshair(true)
            .x_axis_formatter(|mark, _| tick_label(mark, x_tick_unit))
            .y_axis_formatter(|mark, _| tick_label(mark, y_unit))
            .x_axis_label(format!("{} ({})", axes.x_axis_title, x_unit.label()))
            .y_axis_label(format!("{} ({})", axes.y_axis_title, y_unit.label()))
            .label_formatter(|position| {
                let egui_plot::HoverPosition::NearDataPoint { index, .. } = position else {
                    return None;
                };
                let point = self.visible_history(start).nth(*index)?;
                Some(format!(
                    "{}: {} {}\n{}: {} {}\n{time_axis}: {}",
                    axes.x_axis_title,
                    hover_value(x_unit.to_display(point.values[x])),
                    x_unit.label(),
                    axes.y_axis_title,
                    hover_value(y_unit.to_display(point.values[y])),
                    y_unit.label(),
                    hover_value(time_unit.to_display(point.elapsed_seconds)),
                ))
            })
            .show(ui, |plot| {
                if let Some([x_range, y_range]) = fixed_range {
                    // Reapply accepted bounds, including after new samples or a
                    // double click. Aspect padding remains centered on these bounds.
                    plot.set_plot_bounds(egui_plot::PlotBounds::from_min_max(
                        [x_range[0] / x_aspect, y_range[0]],
                        [x_range[1] / x_aspect, y_range[1]],
                    ));
                }
                if fixed_range.is_none() && plot.response().contains_pointer() {
                    let scroll = plot.ctx().input(|input| input.smooth_scroll_delta().y);
                    if scroll != 0. {
                        plot.zoom_bounds_around_hovered(egui::Vec2::splat(
                            (scroll * 0.01).exp().clamp(0.1, 10.),
                        ));
                        plot.ctx()
                            .input_mut(|input| input.smooth_scroll_delta.y = 0.);
                    }
                }
                if let Some(p) = self.cursor() {
                    plot.points(
                        egui_plot::Points::new(
                            "Cursor",
                            vec![[p.values[x] / x_aspect, p.values[y]]],
                        )
                        .radius(5.)
                        .color(egui::Color32::WHITE)
                        .allow_hover(false),
                    );
                }
                if let Some(latest) = points.last() {
                    // Paint the marker over the trajectory while keeping hover
                    // indexed to the trajectory's history samples.
                    plot.points(
                        egui_plot::Points::new("Latest", vec![[latest.x, latest.y]])
                            .color(channel_color(0))
                            .radius(5.)
                            .highlight(true)
                            .allow_hover(false),
                    );
                }
                plot.add(Trajectory {
                    base: egui_plot::PlotItemBase::new("Trajectory".into()),
                    points,
                    bands: trail_bands(&self.history, start, self.presentation.persistence),
                });
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pupil_trace_colors_follow_published_indices_after_reordering_or_removal() {
        for (series_index, channel_index) in [3, 1, 0, 2].into_iter().enumerate() {
            assert_eq!(
                series_color(
                    crate::schemas::PYRAMID_PUPIL_FLUX_ADU_F64_V1,
                    series_index,
                    channel_index
                ),
                channel_color(channel_index)
            );
            assert_eq!(
                series_color("other-schema", series_index, channel_index),
                channel_color(series_index)
            );
        }
        assert_eq!(
            series_color(crate::schemas::PYRAMID_PUPIL_FLUX_ADU_F64_V1, 0, 2),
            channel_color(2)
        );
    }
}
