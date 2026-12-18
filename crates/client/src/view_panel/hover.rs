//! Shared fixed-width tooltip layout for changing readouts.

use egui::{self, WidgetText};

const TOOLTIP_WIDTH: f32 = 288.0;
const LABEL_WIDTH: f32 = 112.0;

/// Establish the same compact content width for every engineering tooltip.
pub(crate) fn show_title(ui: &mut egui::Ui, title: &str) {
    let font = egui::FontId::monospace(12.0);
    let height = ui.fonts_mut(|fonts| fonts.row_height(&font)).ceil();
    ui.style_mut().override_font_id = Some(font);
    ui.spacing_mut().interact_size.y = height;
    ui.spacing_mut().item_spacing.y = 1.0;
    ui.set_width(TOOLTIP_WIDTH);
    ui.add(
        egui::Label::new(egui::RichText::new(title).strong()).wrap_mode(egui::TextWrapMode::Extend),
    );
}

/// Show a readout label and a fixed-column, single-line value.
pub(crate) fn show_row(ui: &mut egui::Ui, label: &str, value: impl Into<WidgetText>) {
    ui.set_width(TOOLTIP_WIDTH);
    let spacing = ui.spacing().item_spacing.x;
    let value_width = TOOLTIP_WIDTH - LABEL_WIDTH - spacing;
    ui.horizontal(|ui| {
        let height = ui.spacing().interact_size.y;
        ui.allocate_ui_with_layout(
            egui::vec2(LABEL_WIDTH, height),
            egui::Layout::left_to_right(egui::Align::Center),
            |cell_ui| {
                cell_ui.set_width(LABEL_WIDTH);
                cell_ui.add(egui::Label::new(label).wrap_mode(egui::TextWrapMode::Extend));
            },
        );
        ui.allocate_ui_with_layout(
            egui::vec2(value_width, height),
            egui::Layout::left_to_right(egui::Align::Center),
            |cell_ui| {
                cell_ui.set_width(value_width);
                cell_ui.add(egui::Label::new(value).wrap_mode(egui::TextWrapMode::Extend));
            },
        );
    });
}

/// Numeric rows reserve one monospace character for the sign.
pub(crate) fn show_number(ui: &mut egui::Ui, label: &str, value: f64, units: &str) {
    let number = number(value, false);
    let units = crate::units::compact_units(units);
    let text = if units.is_empty() {
        number
    } else {
        format!("{number} {units}")
    };
    show_row(ui, label, text);
}

pub(crate) fn show_pixel(ui: &mut egui::Ui, column: usize, row: usize, value: f64, integer: bool) {
    show_row(ui, "Grid", format!("({column}, {row})"));
    show_row(ui, "Value", number(value, integer));
}

fn number(value: f64, integer: bool) -> String {
    let magnitude = value.abs();
    let digits = if !value.is_finite() {
        magnitude.to_string()
    } else if integer {
        format!("{magnitude:.0}")
    } else if magnitude >= 1_000_000.0 || (magnitude != 0.0 && magnitude < 0.00001) {
        format!("{magnitude:.5e}")
    } else {
        format!("{magnitude:.5}")
    };
    format!(
        "{}{digits}",
        if value.is_sign_negative() { "-" } else { " " }
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_ui::HeadlessContext as _;

    #[test]
    fn numbers_reserve_the_sign_and_preserve_small_values() {
        for (value, expected) in [
            (0.596875, " 0.59688"),
            (-0.596875, "-0.59688"),
            (0.0, " 0.00000"),
            (-0.0, "-0.00000"),
            (1.0e-100, " 1.00000e-100"),
            (-1.0e8, "-1.00000e8"),
            (f64::INFINITY, " inf"),
        ] {
            assert_eq!(number(value, false), expected);
        }
        assert_eq!(number(42.0, true), " 42");
        assert_eq!(number(-42.0, true), "-42");
        assert_eq!(number(f64::NAN, false), " NaN");
    }

    #[test]
    fn numeric_tooltips_keep_the_sign_digit_and_following_rows_fixed() {
        let mut baseline = None;
        for value in [0.596875, -0.596875, 0.0, 1.0e-100, 1.0e8] {
            let context = egui::Context::default();
            let mut size = egui::Vec2::ZERO;
            let output = context.run_test_ui(egui::RawInput::default(), |ui| {
                ui.allocate_ui(egui::vec2(320.0, 160.0), |ui| {
                    show_title(ui, "Actuator 97");
                    show_number(ui, "Demanded", value, "µm OPD");
                    show_row(ui, "Device health", "Not published");
                    size = ui.min_rect().size();
                });
            });
            assert!(size.y < 80.0, "{size:?}");
            for shape in &output.shapes {
                if let egui::Shape::Text(text) = &shape.shape {
                    for section in &text.galley.job.sections {
                        assert_eq!(section.format.font_id, egui::FontId::monospace(12.0));
                    }
                }
            }
            let expected = format!("{} µm OPD", number(value, false));
            let text = output
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) if text.galley.text() == expected => Some(text),
                    _ => None,
                })
                .expect("numeric row");
            assert_eq!(text.galley.rows.len(), 1);
            let row = &text.galley.rows[0];
            assert_eq!(
                row.glyphs[0].chr,
                if value.is_sign_negative() { '-' } else { ' ' }
            );
            let digit = text.pos + row.pos.to_vec2() + row.glyphs[1].pos.to_vec2();
            assert_eq!(size.x, TOOLTIP_WIDTH);
            if let Some((previous_size, previous_digit)) = baseline {
                assert_eq!(size, previous_size);
                assert_eq!(digit, previous_digit);
            } else {
                baseline = Some((size, digit));
            }
        }
    }
}
