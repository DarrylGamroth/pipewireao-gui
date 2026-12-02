use std::time::Duration;

use super::InspectionArray;
use crate::{
    settings_search::{Section, matches_any},
    view_panel::layout::show_settings_grid,
};

const ORDERS: [[usize; 3]; 6] = [
    [0, 1, 2],
    [0, 2, 1],
    [1, 0, 2],
    [1, 2, 0],
    [2, 0, 1],
    [2, 1, 0],
];
const INTERVALS: [f64; 8] = [0.125, 0.25, 0.5, 1.0, 2.0, 4.0, 8.0, 16.0];

pub(super) struct CubeControls {
    interval: f64,
    next_slice_at: Option<f64>,
}

impl Default for CubeControls {
    fn default() -> Self {
        Self {
            interval: 1.0,
            next_slice_at: None,
        }
    }
}

impl CubeControls {
    pub(super) fn stop(&mut self) {
        self.next_slice_at = None;
    }

    pub(super) fn show(&mut self, ui: &mut egui::Ui, array: &mut InspectionArray) {
        let max = array.dataset().shape[array.physical_axis(2)];
        let now = ui.input(|input| input.time);
        let mut slice = array.coordinates()[0] + 1;
        if let Some(deadline) = self.next_slice_at
            && now >= deadline
        {
            slice = slice % max + 1;
            self.next_slice_at = Some(now + self.interval);
        }

        ui.horizontal_wrapped(|ui| {
            ui.label("Slice");
            ui.add_enabled_ui(max > 1, |ui| {
                if PlaybackIcon::First.button(ui).clicked() {
                    slice = 1;
                }
                if PlaybackIcon::Previous.button(ui).clicked() {
                    slice = slice.saturating_sub(1).max(1);
                }
                let toggle = if self.next_slice_at.is_some() {
                    PlaybackIcon::Pause
                } else {
                    PlaybackIcon::Play
                };
                if toggle.button(ui).clicked() {
                    self.next_slice_at =
                        matches!(toggle, PlaybackIcon::Play).then_some(now + self.interval);
                }
                if PlaybackIcon::Next.button(ui).clicked() {
                    slice = (slice + 1).min(max);
                }
                if PlaybackIcon::Last.button(ui).clicked() {
                    slice = max;
                }
            });
            ui.add_enabled(max > 1, egui::Slider::new(&mut slice, 1..=max));
            ui.weak(format!("/ {max}"));
        });
        array.set_coordinate(2, slice - 1).expect("bounded slice");
        if let Some(deadline) = self.next_slice_at {
            ui.ctx()
                .request_repaint_after(Duration::from_secs_f64((deadline - now).max(0.0)));
        }
    }

    /// Return true when the displayed physical axes change.
    pub(super) fn show_settings(&mut self, ui: &mut egui::Ui, array: &mut InspectionArray) -> bool {
        let mut changed = false;
        let rank = array.dataset().shape.len();
        Section::new("Cube")
            .keywords("Plane Slice Axis order Playback interval")
            .matching_child(matches_any(
                ui,
                (2..rank).map(|axis| axis_label(array, axis)),
            ))
            .default_open(true)
            .show(ui, |ui| {
                show_settings_grid(ui, "fits-cube", |ui| {
                    if rank == 3 {
                        ui.label("Axis order");
                        let mut axes = array.axes();
                        egui::ComboBox::from_id_salt("fits-axis-order")
                            .selected_text(order_label(axes))
                            .show_ui(ui, |ui| {
                                for order in ORDERS {
                                    ui.selectable_value(&mut axes, order, order_label(order));
                                }
                            });
                        ui.end_row();
                        if axes != array.axes() {
                            array.set_axes(axes).expect("axis permutation");
                            self.stop();
                            changed = true;
                        }
                    }
                    for axis in 2..rank {
                        ui.label(axis_label(array, axis));
                        let max = array.dataset().shape[array.physical_axis(axis)];
                        let mut coordinate = array.coordinates()[axis - 2] + 1;
                        if ui
                            .add(egui::DragValue::new(&mut coordinate).range(1..=max))
                            .changed()
                        {
                            array
                                .set_coordinate(axis, coordinate - 1)
                                .expect("bounded coordinate");
                        }
                        ui.end_row();
                    }
                    ui.label("Playback interval");
                    let previous_interval = self.interval;
                    egui::ComboBox::from_id_salt("fits-playback-interval")
                        .selected_text(format!("{} s", self.interval))
                        .show_ui(ui, |ui| {
                            for interval in INTERVALS {
                                ui.selectable_value(
                                    &mut self.interval,
                                    interval,
                                    format!("{interval} s"),
                                );
                            }
                        });
                    ui.end_row();
                    if self.next_slice_at.is_some() && self.interval != previous_interval {
                        self.next_slice_at = Some(ui.input(|input| input.time) + self.interval);
                        ui.ctx()
                            .request_repaint_after(Duration::from_secs_f64(self.interval));
                    }
                });
            });
        changed
    }
}

#[derive(Clone, Copy)]
enum PlaybackIcon {
    First,
    Previous,
    Play,
    Pause,
    Next,
    Last,
}

impl PlaybackIcon {
    fn button(self, ui: &mut egui::Ui) -> egui::Response {
        let label = match self {
            Self::First => "First slice",
            Self::Previous => "Previous slice",
            Self::Play => "Play",
            Self::Pause => "Pause",
            Self::Next => "Next slice",
            Self::Last => "Last slice",
        };
        let response = ui.add_sized([24.0, ui.spacing().interact_size.y], egui::Button::new(""));
        let color = ui.style().interact(&response).fg_stroke.color;
        let center = response.rect.center();
        let painter = ui.painter();
        if matches!(self, Self::Pause) {
            for x in [-3.0, 3.0] {
                painter.rect_filled(
                    egui::Rect::from_center_size(
                        center + egui::vec2(x, 0.0),
                        egui::vec2(3.0, 11.0),
                    ),
                    0.5,
                    color,
                );
            }
        } else {
            let direction = if matches!(self, Self::First | Self::Previous) {
                -1.0
            } else {
                1.0
            };
            let point = |x: f32, y| center + egui::vec2(x * direction, y);
            let triangle = |left: f32, right: f32, half_height: f32| {
                painter.add(egui::Shape::convex_polygon(
                    vec![
                        point(left, -half_height),
                        point(right, 0.0),
                        point(left, half_height),
                    ],
                    color,
                    egui::Stroke::NONE,
                ));
            };
            match self {
                Self::Previous | Self::Next => {
                    triangle(-7.0, -0.5, 4.5);
                    triangle(0.0, 6.5, 4.5);
                }
                Self::First | Self::Last => {
                    triangle(-5.5, 3.5, 5.5);
                    painter.line_segment(
                        [point(5.5, -5.5), point(5.5, 5.5)],
                        egui::Stroke::new(1.5, color),
                    );
                }
                _ => triangle(-4.0, 5.0, 5.5),
            }
        }
        response.widget_info(|| {
            egui::WidgetInfo::labeled(egui::Role::Button, response.enabled(), label)
        });
        response.on_hover_text(label)
    }
}

fn order_label([x, y, slice]: [usize; 3]) -> String {
    format!("{} {} {}", x + 1, y + 1, slice + 1)
}

fn axis_label(array: &InspectionArray, position: usize) -> String {
    let axis = array.physical_axis(position) + 1;
    array
        .dataset()
        .attributes
        .get(&format!("CTYPE{axis}"))
        .map_or_else(
            || format!("Axis {axis} slice"),
            |kind| format!("Axis {axis} · {kind}"),
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::array_display::ScalarFrame;
    use crate::fits_inspection::InspectionDataset;
    use egui_kittest::{Harness, kittest::Queryable as _};

    #[test]
    fn cube_playback_wraps_and_keeps_the_paused_slice() {
        let dataset = InspectionDataset {
            index: 0,
            name: "Primary HDU".into(),
            shape: vec![2, 2, 3],
            units: None,
            source_type: "F64".into(),
            attributes: Default::default(),
            header: Vec::new(),
        };
        let array = InspectionArray::new(dataset, (0..12).map(f64::from).collect()).unwrap();
        let mut harness = Harness::builder()
            .with_size(egui::vec2(640., 120.))
            .with_step_dt(0.125)
            .with_accessibility_check(false)
            .build_ui_state(
                |ui, (controls, array): &mut (CubeControls, InspectionArray)| {
                    controls.show(ui, array);
                },
                (CubeControls::default(), array),
            );

        for (button, coordinate) in [
            ("Last slice", 2),
            ("Next slice", 2),
            ("Previous slice", 1),
            ("First slice", 0),
            ("Previous slice", 0),
            ("Last slice", 2),
        ] {
            harness.get_by_label(button).click();
            harness.run_steps(2);
            assert_eq!(harness.state().1.coordinates(), [coordinate], "{button}");
        }

        harness.get_by_label("Play").click();
        harness.run_steps(2);
        assert_eq!(harness.state().1.coordinates(), [2]);
        harness.run_steps(8);
        assert_eq!(harness.state().1.coordinates(), [0]);
        harness.get_by_label("Pause").click();
        harness.run_steps(10);
        assert_eq!(harness.state().1.coordinates(), [0]);
        assert_eq!(harness.state().1.value(0), 0.);
        assert!(harness.state().0.next_slice_at.is_none());
    }
}
