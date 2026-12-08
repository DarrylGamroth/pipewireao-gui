//! Shared shape-control presentation; scientific composition stays with each model.

use super::fixture::{DeformableMirrorFixture, Submission};
use crate::settings_search;
use crate::units::DisplayUnit;
use crate::view_panel::layout::{settings_checkbox, show_settings_grid};

pub(super) const FOURIER_SETTINGS: &str =
    "Fourier shape X cycles Y cycles amplitude frequency phase";
pub(super) const MANUAL_OFFSET_SETTINGS: &str = "Actuator Select actuator Offset";

pub(super) fn preview_mode_matches(ui: &egui::Ui, fixture: &DeformableMirrorFixture) -> bool {
    settings_search::matches_any(
        ui,
        fixture
            .basis
            .modes
            .iter()
            .enumerate()
            .map(|(index, mode)| mode_label(index, mode.label)),
    )
}

fn mode_label(index: usize, label: &str) -> String {
    format!("M{}  {label}", index + 1)
}

pub(super) fn coefficient_limit(maximum: f32, coarse: bool) -> f32 {
    if coarse { maximum } else { maximum * 0.25 }
}

pub(super) const ADJUSTMENT_HELP: &str = "Coarse uses the full declared range; fine uses one quarter. Modal amplitudes use basis limits; manual offsets use each actuator's mirror limits. Changing the range retains existing values.";

pub(super) fn adjustment_range(
    lower: f32,
    upper: f32,
    coarse: bool,
) -> std::ops::RangeInclusive<f32> {
    if coarse {
        return lower..=upper;
    }
    let origin = 0.0_f32.clamp(lower, upper);
    let scale = 0.25;
    (origin + (lower - origin) * scale)..=(origin + (upper - origin) * scale)
}

/// Keep the reset button inside the existing control column, including narrow settings.
pub(super) fn controls_with_zero(
    ui: &mut egui::Ui,
    label: &str,
    zero_enabled: bool,
    show: impl FnOnce(&mut egui::Ui) -> bool,
) -> (bool, bool) {
    ui.horizontal(|ui| {
        let width =
            ui.text_style_height(&egui::TextStyle::Button) + 2.0 * ui.spacing().button_padding.x;
        ui.spacing_mut().slider_width =
            (ui.spacing().slider_width - width - ui.spacing().item_spacing.x).max(1.0);
        let edited = show(ui);
        let button = ui.add_enabled(
            zero_enabled,
            egui::Button::new("0")
                .small()
                .min_size(egui::vec2(width, 0.0)),
        );
        let name = format!("Zero {label}");
        button
            .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, button.enabled(), &name));
        let reset = button.on_hover_text(name).clicked();
        (edited, reset)
    })
    .inner
}

/// Keep the standard egui numeric editor equally wide for coefficients, phase and cycles.
/// The width is a minimum so owner values with more digits remain readable.
pub(super) fn numeric_slider(
    ui: &mut egui::Ui,
    slider: egui::Slider<'_>,
    enabled: bool,
) -> egui::Response {
    let font = ui.style().drag_value_text_style.resolve(ui.style());
    let width = ui
        .painter()
        .layout_no_wrap("-0.0000".into(), font, ui.visuals().text_color())
        .size()
        .x
        + 2.0 * ui.spacing().button_padding.x;
    ui.scope(|ui| {
        ui.spacing_mut().interact_size.x = width.max(ui.spacing().interact_size.x);
        ui.add_enabled(enabled, slider)
    })
    .inner
}

pub(super) fn slider_row(
    ui: &mut egui::Ui,
    label: &str,
    value: &mut f32,
    range: std::ops::RangeInclusive<f32>,
) -> bool {
    slider_row_with_suffix(ui, label, value, range, "")
}

pub(super) fn slider_row_with_suffix(
    ui: &mut egui::Ui,
    label: &str,
    value: &mut f32,
    range: std::ops::RangeInclusive<f32>,
    suffix: &str,
) -> bool {
    let small_range = range.start().abs().max(range.end().abs()) < 1e-4;
    let can_zero = range.contains(&0.0) && *value != 0.0;
    let slider = egui::Slider::new(&mut *value, range)
        .clamping(egui::SliderClamping::Edits)
        .suffix(suffix);
    let slider = if small_range {
        slider.custom_formatter(|value, _| crate::array_display::format_level(value))
    } else {
        slider.fixed_decimals(4)
    };
    let (edited, reset) = show_slider_row(ui, label, can_zero, slider);
    if reset {
        *value = 0.0;
    }
    edited || reset
}

pub(super) fn slider_row_in_display_units(
    ui: &mut egui::Ui,
    label: &str,
    value: &mut f32,
    native_range: std::ops::RangeInclusive<f32>,
    unit: DisplayUnit<'_>,
) -> bool {
    let before = *value;
    let can_zero = native_range.contains(&0.0) && before != 0.0;
    let (lower, upper) = (*native_range.start(), *native_range.end());
    let display_range = unit.to_display(lower.into())..=unit.to_display(upper.into());
    let slider = egui::Slider::from_get_set(display_range, |input| {
        if let Some(input) = input {
            let native = unit.to_native(input) as f32;
            // Fine adjustment can show a value set in the wider coarse range.
            // Accepting its displayed text should preserve that value.
            if !native.is_nan() && native != *value {
                *value = native.clamp(lower, upper);
            }
        }
        unit.to_display((*value).into())
    })
    .clamping(egui::SliderClamping::Never)
    .custom_formatter(move |displayed, _| unit.format_f32(unit.to_native(displayed) as f32));
    let (_, reset) = show_slider_row(ui, label, can_zero, slider);
    if reset {
        *value = 0.0;
    }
    *value != before
}

fn show_slider_row(
    ui: &mut egui::Ui,
    label: &str,
    can_zero: bool,
    slider: egui::Slider<'_>,
) -> (bool, bool) {
    ui.add(egui::Label::new(label).truncate())
        .on_hover_text(label);
    let result = controls_with_zero(ui, label, can_zero, |ui| {
        numeric_slider(ui, slider, true).changed()
    });
    ui.end_row();
    result
}

pub(super) fn show_shape_editor(
    ui: &mut egui::Ui,
    view_id: &str,
    fixture: &mut DeformableMirrorFixture,
    selected_actuator: &mut Option<usize>,
    coarse_adjustment: &mut bool,
) {
    use settings_search::Section;
    show_settings_grid(ui, ("shape-adjustment-grid", view_id), |ui| {
        settings_checkbox(ui, coarse_adjustment, "Coarse adjustment")
            .on_hover_text(ADJUSTMENT_HELP);
    });
    let limit = coefficient_limit(0.20, *coarse_adjustment);
    let category = if settings_search::searching(ui) {
        "deformable-mirror-control-search"
    } else {
        "deformable-mirror-control-category"
    };
    let mut edited = false;
    Section::new("Modal shape")
        .matching_child(preview_mode_matches(ui, fixture))
        .id_salt((category, view_id, "Modal shape"))
        .default_open(true)
        .show(ui, |ui| edited |= show_modal_shape(ui, fixture, limit));
    Section::new("Fourier shape")
        .keywords(FOURIER_SETTINGS)
        .id_salt((category, view_id, "Fourier shape"))
        .show(ui, |ui| {
            edited |= show_fourier_shape(ui, view_id, fixture, limit)
        });
    Section::new("Manual actuator offsets")
        .keywords(MANUAL_OFFSET_SETTINGS)
        .id_salt((category, view_id, "Manual actuator offsets"))
        .show(ui, |ui| {
            edited |=
                show_manual_offsets(ui, view_id, fixture, selected_actuator, *coarse_adjustment);
        });
    apply_preview_edit(fixture, edited);
    if let Submission::Rejected { reason } = &fixture.submission {
        ui.colored_label(ui.visuals().error_fg_color, reason);
    }
}

fn apply_preview_edit(fixture: &mut DeformableMirrorFixture, edited: bool) {
    if edited {
        fixture.submit_draft();
    }
}

fn show_modal_shape(ui: &mut egui::Ui, fixture: &mut DeformableMirrorFixture, limit: f32) -> bool {
    ui.colored_label(ui.visuals().warn_fg_color, "Preview basis · uncalibrated")
        .on_hover_text(
            "Illustrative basis, not a calibrated Zernike convention or actuator projection.",
        );
    let mut edited = false;
    show_settings_grid(ui, "modal-coefficients", |ui| {
        for (index, (coefficient, mode)) in fixture
            .draft
            .mode_coefficients
            .iter_mut()
            .zip(&fixture.basis.modes)
            .enumerate()
        {
            edited |= slider_row(
                ui,
                &mode_label(index, mode.label),
                coefficient,
                -limit..=limit,
            );
        }
    });
    edited
}

fn show_fourier_shape(
    ui: &mut egui::Ui,
    view_id: &str,
    fixture: &mut DeformableMirrorFixture,
    limit: f32,
) -> bool {
    let mut edited = false;
    show_settings_grid(ui, ("deformable-mirror-fourier-draft", view_id), |ui| {
        edited |= slider_row(
            ui,
            "X cycles",
            &mut fixture.draft.fourier.x_cycles,
            -8.0..=8.0,
        );
        edited |= slider_row(
            ui,
            "Y cycles",
            &mut fixture.draft.fourier.y_cycles,
            -8.0..=8.0,
        );
        edited |= slider_row_with_suffix(
            ui,
            "Phase",
            &mut fixture.draft.fourier.phase_degrees,
            -180.0..=180.0,
            "°",
        );
        edited |= slider_row(
            ui,
            "Amplitude",
            &mut fixture.draft.fourier.amplitude,
            -limit..=limit,
        );
    });
    edited
}

fn show_manual_offsets(
    ui: &mut egui::Ui,
    view_id: &str,
    fixture: &mut DeformableMirrorFixture,
    selected: &mut Option<usize>,
    coarse: bool,
) -> bool {
    let mut edited = false;
    show_settings_grid(ui, ("manual-offsets", view_id), |ui| {
        ui.label("Actuator");
        egui::ComboBox::from_id_salt(("deformable-mirror-manual-actuator", view_id))
            .selected_text(
                selected.map_or_else(|| "Select actuator".into(), |index| index.to_string()),
            )
            .show_ui(ui, |ui| {
                for actuator in &fixture.layout.actuators {
                    ui.selectable_value(selected, Some(actuator.index), actuator.index.to_string());
                }
            });
        ui.end_row();
        if let Some(value) = selected.and_then(|index| fixture.draft.manual_offsets.get_mut(index))
        {
            let range = fixture.actuator_ranges[selected.expect("selected offset")];
            edited |= slider_row(
                ui,
                "Offset",
                value,
                adjustment_range(range.lower(), range.upper(), coarse),
            );
        }
    });
    edited
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_ui::HeadlessContext as _;

    fn text_rects(shape: &egui::Shape, text: &str, result: &mut Vec<egui::Rect>) {
        match shape {
            egui::Shape::Text(shape) if shape.galley.text() == text => {
                result.push(shape.galley.rect.translate(shape.pos.to_vec2()));
            }
            egui::Shape::Vec(shapes) => {
                for shape in shapes {
                    text_rects(shape, text, result);
                }
            }
            _ => {}
        }
    }

    #[test]
    fn zero_button_resets_only_its_contribution_and_does_not_repeat() {
        let context = egui::Context::default();
        let mut first = 0.02;
        let mut second = -0.01;
        let mut edited = false;
        let mut render = |events| {
            edited = false;
            context.run_test_ui(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    show_settings_grid(ui, "reset-test", |ui| {
                        edited |= slider_row(ui, "First", &mut first, -0.05..=0.05);
                        edited |= slider_row(ui, "Second", &mut second, -0.05..=0.05);
                    });
                },
            )
        };
        let output = render(vec![]);
        let mut buttons = Vec::new();
        for shape in output.shapes {
            text_rects(&shape.shape, "0", &mut buttons);
        }
        let position = buttons[0].center();
        render(vec![
            egui::Event::PointerMoved(position),
            egui::Event::PointerButton {
                pos: position,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
        ]);
        render(vec![egui::Event::PointerButton {
            pos: position,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        }]);
        assert!(edited);
        assert_eq!(first, 0.0);
        assert_eq!(second, -0.01);
        context.run_test_ui(egui::RawInput::default(), |ui| {
            show_settings_grid(ui, "reset-test", |ui| {
                assert!(!slider_row(ui, "First", &mut first, -0.05..=0.05));
            });
        });
    }

    #[test]
    fn nanometre_opd_coefficient_is_nonzero_and_unchanged_by_painting() {
        let context = egui::Context::default();
        let mut value = 5e-9_f32;
        let output = context.run_test_ui(egui::RawInput::default(), |ui| {
            show_settings_grid(ui, "small-coefficient", |ui| {
                assert!(!slider_row(ui, "Coefficient", &mut value, -5e-8..=5e-8));
            });
        });
        assert_eq!(value, 5e-9);
        let mut text = Vec::new();
        for shape in &output.shapes {
            text_rects(&shape.shape, "5.000e-9", &mut text);
        }
        assert_eq!(text.len(), 1);
    }

    #[test]
    fn coefficient_phase_and_frequency_editors_share_numeric_box_width() {
        for width in [200.0, 336.0, 480.0] {
            for dark in [false, true] {
                let context = egui::Context::default();
                context.set_visuals(if dark {
                    egui::Visuals::dark()
                } else {
                    egui::Visuals::light()
                });
                let mut coefficient = -0.05;
                let mut phase = 360.0;
                let mut frequency = 64;
                let output = context.run_test_ui(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(width, 300.0),
                        )),
                        ..Default::default()
                    },
                    |ui| {
                        show_settings_grid(ui, "numeric-widths", |ui| {
                            slider_row(ui, "Coefficient", &mut coefficient, -0.05..=0.05);
                            ui.label("Phase");
                            numeric_slider(
                                ui,
                                egui::Slider::new(&mut phase, 0.0..=360.0).suffix("°"),
                                true,
                            );
                            ui.end_row();
                            ui.label("Frequency");
                            numeric_slider(ui, egui::Slider::new(&mut frequency, -64..=64), true);
                            ui.end_row();
                        })
                    },
                );
                let numeric_boxes = ["-0.0500", "°", "64"].map(|label| {
                    let mut texts = Vec::new();
                    for shape in &output.shapes {
                        text_rects(&shape.shape, label, &mut texts);
                    }
                    assert_eq!(texts.len(), 1, "numeric label {label}");
                    output
                        .shapes
                        .iter()
                        .filter_map(|shape| match &shape.shape {
                            egui::Shape::Rect(rect) if rect.rect.contains(texts[0].center()) => {
                                Some(rect.rect)
                            }
                            _ => None,
                        })
                        .min_by(|a, b| a.area().total_cmp(&b.area()))
                        .expect("numeric editor background")
                });
                for rect in &numeric_boxes {
                    assert!(
                        (rect.width() - numeric_boxes[0].width()).abs() < 0.1,
                        "numeric widths: {numeric_boxes:?}"
                    );
                    assert!(
                        rect.right() <= width,
                        "numeric editor exceeds settings width: {rect:?}"
                    );
                }
                assert_eq!(coefficient, -0.05);
                assert_eq!(phase, 360.0);
                assert_eq!(frequency, 64);
            }
        }
    }

    #[test]
    fn modal_numeric_entries_fit_narrow_and_wide_settings() {
        for width in [200.0, 300.0, 316.0, 336.0, 480.0] {
            let context = egui::Context::default();
            let mut fixture = DeformableMirrorFixture::new();
            let mut bounds = egui::Rect::NOTHING;
            let output = context.run_test_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(width, 900.0),
                    )),
                    ..Default::default()
                },
                |ui| {
                    bounds = ui.available_rect_before_wrap();
                    show_modal_shape(ui, &mut fixture, 0.05);
                },
            );
            let mut values = Vec::new();
            for shape in output.shapes {
                text_rects(&shape.shape, "0.0000", &mut values);
            }
            assert_eq!(values.len(), fixture.basis.modes.len());
            for rect in values {
                assert!(
                    rect.left() >= bounds.left() && rect.right() <= bounds.right(),
                    "numeric entry {rect:?} exceeds settings {bounds:?} at width {width}"
                );
            }
        }
    }

    #[test]
    fn modal_rows_are_compact_aligned_and_striped() {
        let context = egui::Context::default();
        let mut fixture = DeformableMirrorFixture::new();
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(480.0, 900.0),
            )),
            ..Default::default()
        };
        let _ = context.run_test_ui(input.clone(), |ui| {
            show_modal_shape(ui, &mut fixture, 0.05);
        });
        let output = context.run_test_ui(input, |ui| {
            show_modal_shape(ui, &mut fixture, 0.05);
        });
        let mut entries = Vec::new();
        let mut stripes = 0;
        for shape in &output.shapes {
            text_rects(&shape.shape, "0.0000", &mut entries);
            if let egui::Shape::Rect(rect) = &shape.shape
                && rect.fill == context.global_style().visuals.faint_bg_color
            {
                stripes += 1;
            }
        }
        assert_eq!(entries.len(), 9);
        assert_eq!(stripes, 4, "alternating modal row backgrounds are missing");
        let spacing = &context.global_style().spacing;
        for pair in entries.windows(2) {
            assert_eq!(pair[0].left(), pair[1].left());
            assert!(
                pair[1].center().y - pair[0].center().y
                    <= spacing.interact_size.y + spacing.item_spacing.y + 1.0,
                "modal rows are taller than normal widget rows"
            );
        }
        assert!(
            fixture
                .basis
                .modes
                .iter()
                .all(|mode| !mode.label.contains("-like"))
        );
    }

    #[test]
    fn preview_rendering_does_not_apply_a_draft() {
        let context = egui::Context::default();
        let mut fixture = DeformableMirrorFixture::new();
        fixture.draft.mode_coefficients[0] = 0.01;
        let output = context.run_test_ui(egui::RawInput::default(), |ui| {
            show_shape_editor(ui, "dm", &mut fixture, &mut None, &mut false);
        });
        assert!(matches!(fixture.submission, Submission::None));
        assert!(fixture.engineering_offset.iter().all(|value| *value == 0.0));
        for label in [
            "Review and submit",
            "Submit preview",
            "Reset draft",
            "Clear offset",
        ] {
            let mut rects = Vec::new();
            for shape in &output.shapes {
                text_rects(&shape.shape, label, &mut rects);
            }
            assert!(rects.is_empty(), "obsolete action {label} is rendered");
        }
    }

    #[test]
    fn automatic_preview_edits_preserve_acceptance_and_other_contributions() {
        let mut fixture = DeformableMirrorFixture::new();
        let control = fixture.control_loop_contribution.clone();
        let calibration = fixture.calibration_contribution.clone();
        fixture.draft.mode_coefficients[0] = 0.01;
        apply_preview_edit(&mut fixture, true);
        assert_eq!(fixture.engineering_offset, fixture.composed_draft());
        assert!(matches!(fixture.submission, Submission::Accepted { .. }));
        let accepted = fixture.engineering_offset.clone();
        fixture.draft.manual_offsets.fill(1.0);
        apply_preview_edit(&mut fixture, true);
        assert!(matches!(fixture.submission, Submission::Rejected { .. }));
        assert_eq!(fixture.engineering_offset, accepted);
        assert_eq!(fixture.control_loop_contribution, control);
        assert_eq!(fixture.calibration_contribution, calibration);
    }
}
