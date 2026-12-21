//! Native read-only detector monitor, separate from session controls.
use egui::{Color32, Pos2, Rect, TextureHandle, Ui, Vec2};
use pipewireao_gui_native::satellite_spots::{Family, Frame, Monitor, REFRESH, number};
use std::path::PathBuf;

const COLORS: [Color32; 2] = [
    Color32::from_rgb(56, 221, 201),
    Color32::from_rgb(255, 183, 92),
];

pub(super) struct View {
    monitor: Monitor,
    path: String,
    texture: Option<TextureHandle>,
}

impl Default for View {
    fn default() -> Self {
        let file = pipewireao_gui_native::satellite_spots::default_file();
        Self {
            path: file.to_string_lossy().into_owned(),
            monitor: Monitor::new(file),
            texture: None,
        }
    }
}

impl View {
    pub(super) fn window(&mut self, ctx: &egui::Context) -> bool {
        let mut open = true;
        egui::Window::new("Satellite spots")
            .open(&mut open)
            .default_size([1110., 620.])
            .show(ctx, |ui| self.show(ui));
        open
    }

    fn show(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.label("Snapshot");
            let field = ui.add(
                egui::TextEdit::singleline(&mut self.path)
                    .desired_width((ui.available_width() - 94.).max(80.)),
            );
            if ui.button("Open").clicked()
                || (field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)))
            {
                self.monitor = Monitor::new(PathBuf::from(&self.path));
                self.texture = None;
            }
        });
        ui.ctx().request_repaint_after(REFRESH);
        if self.monitor.poll()
            && let Some(frame) = &self.monitor.frame
        {
            let [h, w] = frame.shape;
            let pixels = egui::ColorImage::from_gray([w, h], &frame.pixels);
            self.texture = Some(ui.ctx().load_texture(
                "detector",
                pixels,
                egui::TextureOptions::NEAREST,
            ));
        }
        ui.horizontal_wrapped(|ui| {
            ui.strong("Read only");
            ui.label(self.monitor.status());
            if ui
                .button(if self.monitor.paused {
                    "Resume"
                } else {
                    "Pause"
                })
                .clicked()
            {
                self.monitor.paused = !self.monitor.paused;
            }
        });
        let (Some(frame), Some(texture)) = (&self.monitor.frame, &self.texture) else {
            return;
        };
        ui.label(frame.caption());
        if let Some(alarms) = frame.alarms() {
            ui.colored_label(ui.visuals().warn_fg_color, alarms);
        }
        if let Some(comparison) = frame.comparison() {
            ui.monospace(comparison);
        }
        let mut age = self.monitor.lookback;
        if frame.previous_count() > 0 {
            ui.add(egui::Slider::new(&mut age, 0..=frame.previous_count()).text("samples ago"));
            if let Some(text) = frame.previous(age) {
                ui.monospace(text);
            }
        }
        ui.separator();
        egui::ScrollArea::both().show(ui, |ui| {
            let width = ui.available_width();
            let layout = if width > 950. {
                egui::Layout::left_to_right(egui::Align::Min)
            } else {
                egui::Layout::top_down(egui::Align::Min)
            };
            ui.with_layout(layout, |ui| {
                let w = if width > 950. { width - 540. } else { width };
                ui.vertical(|ui| {
                    detector(ui, frame, texture, w.clamp(260., 820.));
                    ui.label("○ fit    × predicted order or center    · earlier center");
                    trajectory(ui, frame, age);
                });
                ui.vertical(|ui| {
                    for (i, (name, family)) in frame.families().enumerate() {
                        ui.group(|ui| {
                            ui.colored_label(COLORS[i], egui::RichText::new(name).heading());
                            ui.monospace(family.geometry());
                            ui.monospace(family.scale());
                            cutouts(ui, frame, texture, family, COLORS[i]);
                            egui::Grid::new(name).striped(true).show(ui, |ui| {
                                for title in [
                                    "#",
                                    "Signal",
                                    "RMS axes (px)",
                                    "Fringe",
                                    "φ (rad)",
                                    "Quality",
                                ] {
                                    ui.strong(title);
                                }
                                ui.end_row();
                                for (j, spot) in family.spots.iter().enumerate() {
                                    ui.colored_label(COLORS[i], (j + 1).to_string());
                                    for cell in spot.cells(frame.difference()) {
                                        ui.monospace(cell);
                                    }
                                    ui.end_row();
                                }
                            });
                            ui.label(format!(
                                "Mean signal   {}    ·    recent samples",
                                number(family.mean_flux)
                            ));
                            self.plot(ui, i);
                        });
                    }
                });
            });
        });
        if age != self.monitor.lookback {
            self.monitor.inspect(age);
        }
    }

    fn plot(&self, ui: &mut Ui, i: usize) {
        let (rect, _) = ui.allocate_exact_size(Vec2::new(410., 42.), egui::Sense::hover());
        let painter = ui.painter_at(rect);
        let history = &self.monitor.history;
        let mut low = f64::INFINITY;
        let mut high = f64::NEG_INFINITY;
        for v in history.iter().filter_map(|v| v[i]) {
            low = low.min(v);
            high = high.max(v);
        }
        let mut previous = None;
        for (n, v) in history.iter().rev().enumerate() {
            let Some(y) = v[i] else {
                previous = None;
                continue;
            };
            let y = if low == high {
                0.5
            } else {
                ((y - low) / (high - low)) as f32
            };
            let point = Pos2::new(
                rect.right() - 3. - n as f32 * 3.4,
                rect.bottom() - 3. - 36. * y,
            );
            if let Some(p) = previous {
                painter.line_segment([p, point], (1.5, COLORS[i]));
            }
            painter.circle_filled(point, 2., COLORS[i]);
            previous = Some(point);
        }
    }
}

const MODEL: Color32 = Color32::from_rgb(195, 156, 255);

fn predicted(painter: &egui::Painter, point: Pos2) {
    for v in [Vec2::new(4., 4.), Vec2::new(4., -4.)] {
        painter.line_segment([point - v, point + v], (1.6, MODEL));
    }
}

fn trajectory(ui: &mut Ui, frame: &Frame, age: usize) {
    let track = frame.trajectory();
    if track.current.is_none() && track.trail.iter().all(Option::is_none) {
        return;
    }
    ui.label(track.label());
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(190.), egui::Sense::hover());
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 2., Color32::from_gray(15));
        let xy = |p| {
            let [x, y] = track.position(p);
            rect.min + Vec2::new(x as f32, y as f32) * rect.width()
        };
        let mut last = None;
        for (i, point) in track.trail.iter().rev().enumerate() {
            let Some(p) = point else {
                last = None;
                continue;
            };
            let pos = xy(*p);
            if let Some(prev) = last {
                painter.line_segment([prev, pos], (1., COLORS[0].gamma_multiply(0.55)));
            }
            if age == i && age > 0 {
                painter.circle_stroke(pos, 5., (1.5, Color32::WHITE));
            }
            painter.circle_filled(pos, 2., COLORS[0]);
            last = Some(pos);
        }
        for p in track.ellipse.windows(2) {
            painter.line_segment([xy(p[0]), xy(p[1])], (1.4, COLORS[1]));
        }
        if let Some(p) = track.current {
            painter.circle_filled(xy(p), 3., COLORS[0]);
        }
        if let Some(p) = track.predicted {
            predicted(&painter, xy(p));
        }
        if !track.ellipse.is_empty() {
            let (inset, _) = ui.allocate_exact_size(Vec2::splat(190.), egui::Sense::hover());
            let pen = ui.painter_at(inset);
            pen.rect_filled(inset, 2., Color32::from_gray(15));
            let zoom = |p| {
                let [x, y] = track.zoom(p);
                inset.min + Vec2::new(x as f32, y as f32) * inset.width()
            };
            for p in track.ellipse.windows(2) {
                pen.line_segment([zoom(p[0]), zoom(p[1])], (1.6, COLORS[1]));
            }
            pen.circle_filled(inset.center(), 3., COLORS[0]);
        }
    });
}

fn cutouts(ui: &mut Ui, frame: &Frame, tex: &TextureHandle, family: &Family, color: Color32) {
    let [h, w] = frame.shape;
    ui.horizontal(|ui| {
        for (i, order) in family.spots.iter().enumerate() {
            let (rect, _) = ui.allocate_exact_size(Vec2::splat(94.), egui::Sense::hover());
            let Some([left, top, size]) = frame.cutout(family, i) else {
                continue;
            };
            let painter = ui.painter_at(rect);
            let uv = |x: usize, y: usize| Pos2::new(x as f32 / w as f32, y as f32 / h as f32);
            painter.image(
                tex.id(),
                rect,
                Rect::from_min_max(uv(left, top), uv(left + size, top + size)),
                Color32::WHITE,
            );
            let xy = |x: f64, y: f64| {
                rect.min
                    + Vec2::new(x as f32 - 0.5 - left as f32, y as f32 - 0.5 - top as f32)
                        * (rect.width() / size as f32)
            };
            if let Some(p) = family.predicted_xy {
                predicted(&painter, xy(p[i][0], p[i][1]));
            }
            if order.status == "ok"
                && let (Some(x), Some(y)) = (order.x, order.y)
            {
                painter.circle_stroke(xy(x, y), 7., (1.4, color));
            }
            painter.text(
                rect.min + Vec2::splat(3.),
                egui::Align2::LEFT_TOP,
                (i + 1).to_string(),
                egui::FontId::monospace(14.),
                color,
            );
        }
    });
}

fn detector(ui: &mut Ui, frame: &Frame, texture: &TextureHandle, width: f32) {
    let [h, w] = frame.shape;
    let scale = width / w as f32;
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(width, h as f32 * scale), egui::Sense::hover());
    let painter = ui.painter_at(rect);
    painter.image(
        texture.id(),
        rect,
        Rect::from_min_max(Pos2::ZERO, Pos2::new(1., 1.)),
        Color32::WHITE,
    );
    let xy = |x: f64, y: f64| rect.min + Vec2::new(x as f32 - 0.5, y as f32 - 0.5) * scale;
    for (i, (_, family)) in frame.families().enumerate() {
        let color = COLORS[i];
        for (j, order) in family.spots.iter().enumerate() {
            if let Some(p) = family.predicted_xy {
                predicted(&painter, xy(p[j][0], p[j][1]));
            }
            if order.status == "ok"
                && let (Some(x), Some(y)) = (order.x, order.y)
            {
                let p = xy(x, y);
                painter.circle_stroke(p, 10., (1.8, color));
                painter.text(
                    p + Vec2::new(13., 0.),
                    egui::Align2::LEFT_CENTER,
                    (j + 1).to_string(),
                    egui::FontId::monospace(15.),
                    color,
                );
            }
        }
        if family.status == "ok"
            && let [Some(x), Some(y)] = family.center_xy
        {
            let center = xy(x, y);
            for offset in [Vec2::X, Vec2::Y] {
                painter.line_segment([center - offset * 9., center + offset * 9.], (1.5, color));
            }
        }
    }
    if let Some(p) = response.hover_pos() {
        let pos = (p - rect.min) / scale;
        response.on_hover_text(format!(
            "Column {}  Row {}",
            1 + pos.x.floor() as u32,
            1 + pos.y.floor() as u32
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_ui::HeadlessContext;
    #[test]
    fn satellite_spots_display_in_workspace() {
        let file = tempfile::NamedTempFile::new().unwrap();
        let mut packet = pipewireao_gui_native::satellite_spots::fixture();
        packet["row"]["history"] = serde_json::json!([{"sequence":43,"stage":"tilt","status":"ok","alarms":[],"center_xy":[4,2]},
                {"sequence":45,"center_xy":[4,3],"status":"ok","alarms":["pointing"]}]);
        std::fs::write(file.path(), packet.to_string()).unwrap();
        let mut view = View {
            monitor: Monitor::new(file.path().into()),
            ..View::default()
        };
        let ctx = egui::Context::default();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while view.texture.is_none() {
            let _ = ctx.run_test_ui(Default::default(), |ui| assert!(view.window(ui.ctx())));
            assert!(std::time::Instant::now() < deadline);
        }
        assert_eq!(view.texture.as_ref().unwrap().resolution(), [8, 6]);
        view.monitor.inspect(1);
        view.monitor
            .history
            .extend([[None, None], [Some(2.), Some(4.)], [Some(1.), Some(2.)]]);
        let _ = ctx.run_test_ui(Default::default(), |ui| view.show(ui));
    }
}
