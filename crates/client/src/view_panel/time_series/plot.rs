//! Plot navigation and a shared cursor over real, frame-associated samples.

use super::*;

impl TimeSeriesPanel {
    fn nearest_measurement(&self, time: f64, start: f64) -> Option<&Measurement> {
        self.history
            .iter()
            .filter(|point| point.elapsed_seconds >= start)
            .min_by(|a, b| {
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
        let latest = self
            .history
            .back()
            .map_or(0., |point| point.elapsed_seconds);
        let start = (latest - self.presentation.time_window_seconds).max(0.);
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
        let units = self.units(spec);
        let time_axis = if self.presentation.selected_source.is_some() {
            "Elapsed time (s)"
        } else {
            &spec.time_axis_title
        };
        let y_axis = if self.presentation.selected_source.is_some() {
            "Value"
        } else if spec.expected_schema == crate::schemas::PYRAMID_PUPIL_FLUX_ADU_F64_V1
            && matches!(
                crate::units::display_units(&spec.y_axis_title),
                "ADU" | crate::units::ADU_PER_EXPOSURE
            )
        {
            &spec.title
        } else {
            &spec.y_axis_title
        };
        plot.legend(egui_plot::Legend::default().grouping(egui_plot::LegendGrouping::ById))
            .allow_scroll(false)
            .show_crosshair(false)
            .x_axis_label(time_axis)
            .y_axis_label(format!("{y_axis} ({units})"))
            .include_x(start)
            .include_x(latest.max(start + 0.001))
            .label_formatter(|position| {
                let time = match position {
                    egui_plot::HoverPosition::NearDataPoint { position, .. }
                    | egui_plot::HoverPosition::Elsewhere { position } => position.x,
                };
                let point = self.nearest_measurement(time, start)?;
                let mut lines = vec![format!("{time_axis}: {:.6}", point.elapsed_seconds)];
                for (index, channel) in channels.iter().enumerate() {
                    if self.presentation.selected_channels[index]
                        && !hidden.contains(&egui_plot::ItemId::new(index))
                    {
                        let units = self.channel_units(channel.index, spec);
                        lines.push(format!(
                            "{}: {:.6} {units}",
                            channel.title, point.values[index]
                        ));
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
                for (index, channel) in channels.iter().enumerate() {
                    if self.presentation.selected_channels[index] {
                        let color = egui::Color32::from(egui::ecolor::Hsva::new(
                            (index as f32 * 0.618_034).fract(),
                            0.7,
                            0.85,
                            1.,
                        ));
                        let points = self
                            .history
                            .iter()
                            .filter(|point| point.elapsed_seconds >= start)
                            .map(|point| [point.elapsed_seconds, point.values[index]])
                            .collect::<Vec<_>>();
                        plot.line(
                            egui_plot::Line::new(&channel.title, points)
                                .id(index)
                                .color(color)
                                .allow_hover(false),
                        );
                        if let Some(point) =
                            cursor.filter(|_| !hidden.contains(&egui_plot::ItemId::new(index)))
                        {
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
                if self.presentation.selected_channels.iter().enumerate().any(
                    |(index, selected)| {
                        *selected && !hidden.contains(&egui_plot::ItemId::new(index))
                    },
                ) && let Some(point) = cursor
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
        let channels = self.channels(spec);
        let (Some(x), Some(y)) = (
            channels.iter().position(|c| c.index == axes.x_index),
            channels.iter().position(|c| c.index == axes.y_index),
        ) else {
            ui.label("Declare both X/Y channel indices to display the trajectory");
            return;
        };
        let latest = self
            .history
            .back()
            .map_or(0., |point| point.elapsed_seconds);
        let start = (latest - self.presentation.time_window_seconds).max(0.);
        let points: Vec<[f64; 2]> = self
            .history
            .iter()
            .filter(|point| point.elapsed_seconds >= start)
            .map(|point| [point.values[x], point.values[y]])
            .collect();
        let mut chart =
            egui_plot::Plot::new(("measurement-xy", &spec.id)).id(panel_id.with("measurement-xy"));
        let fixed_range = self.xy_range(spec);
        if std::mem::take(&mut self.reset_plot) {
            chart = chart.reset();
        }
        if self.presentation.xy_equal_axes.unwrap_or(axes.equal_axes) {
            chart = chart.data_aspect(1.);
        }
        if fixed_range.is_some() {
            chart = chart
                .allow_zoom(false)
                .allow_drag(false)
                .allow_axis_zoom_drag(false)
                .allow_boxed_zoom(false);
        }
        let x_units = crate::units::display_units(&axes.x_units);
        let y_units = crate::units::display_units(&axes.y_units);
        chart
            .allow_scroll(false)
            .show_crosshair(true)
            .x_axis_label(format!("{} ({})", axes.x_axis_title, x_units))
            .y_axis_label(format!("{} ({})", axes.y_axis_title, y_units))
            .label_formatter(|position| {
                let egui_plot::HoverPosition::NearDataPoint { index, .. } = position else {
                    return None;
                };
                let point = self
                    .history
                    .iter()
                    .filter(|point| point.elapsed_seconds >= start)
                    .nth(*index)?;
                let time_axis = if self.presentation.selected_source.is_some() {
                    "Elapsed time (s)"
                } else {
                    &spec.time_axis_title
                };
                Some(format!(
                    "{}: {:.6} {}\n{}: {:.6} {}\n{time_axis}: {:.6}",
                    axes.x_axis_title,
                    point.values[x],
                    x_units,
                    axes.y_axis_title,
                    point.values[y],
                    y_units,
                    point.elapsed_seconds,
                ))
            })
            .show(ui, |plot| {
                if let Some([x_range, y_range]) = fixed_range {
                    // Reapply accepted bounds, including after new samples or a
                    // double click. Aspect padding remains centered on these bounds.
                    plot.set_plot_bounds(egui_plot::PlotBounds::from_min_max(
                        [x_range[0], y_range[0]],
                        [x_range[1], y_range[1]],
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
                if let Some(latest) = points.last() {
                    // Paint the marker over the trajectory while keeping hover
                    // indexed to the trajectory's history samples.
                    plot.points(
                        egui_plot::Points::new("Latest", vec![*latest])
                            .radius(5.)
                            .highlight(true)
                            .allow_hover(false),
                    );
                }
                plot.line(egui_plot::Line::new("Trajectory", points));
            });
    }
}
