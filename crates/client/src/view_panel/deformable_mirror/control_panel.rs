//! Owner and preview engineering-offset controls.

use super::{DeformableMirrorPanel, PanelContent, show_unavailable_content};
use crate::{dm_control::FourierControlBinding, units::DisplayUnit};

impl DeformableMirrorPanel {
    pub(in crate::view_panel) fn control_state(&self) -> Option<&crate::dm_control::ShapeControl> {
        self.native_control.as_ref()
    }

    pub(in crate::view_panel) fn edit_control(
        &mut self,
        rtc: &crate::rtc::RtcSnapshot,
        session_matches: bool,
        edit: impl FnOnce(crate::dm_control::ShapeEdit<'_>) -> bool,
    ) {
        if let Some(control) = &mut self.native_control
            && control.can_edit(rtc, session_matches)
        {
            control.edit(rtc, session_matches, edit);
        }
    }

    pub(in crate::view_panel) fn control_actuator_range(
        &self,
        actuator: usize,
    ) -> Option<std::ops::RangeInclusive<f32>> {
        actuator_range(
            self.native_offset.as_ref()?.binding.limiter.as_ref(),
            actuator,
            true,
        )
    }

    pub(in crate::view_panel) fn control_awaiting_observation(&self) -> bool {
        self.native_control
            .as_ref()
            .is_some_and(crate::dm_control::ShapeControl::awaiting_observation)
    }

    pub(in crate::view_panel) fn update_control_at(
        &mut self,
        rtc: &crate::rtc::RtcSnapshot,
        now: f64,
    ) {
        self.update_control(rtc);
        if let Some(control) = &mut self.native_control {
            control.expire_observation(now);
        }
    }

    pub(in crate::view_panel) fn cancel_queued_control_edit(&mut self) {
        if let Some(control) = &mut self.native_control {
            control.cancel_queued_edit();
        }
    }

    pub(in crate::view_panel) fn set_control_error(&mut self, error: String) {
        if let Some(control) = &mut self.native_control {
            control.set_error(error);
        }
    }

    pub(in crate::view_panel) fn set_control_request(&mut self, request: crate::rtc::RtcRequest) {
        if let Some(control) = &mut self.native_control {
            control.set_request(request);
        }
    }

    pub(in crate::view_panel) fn control_source(&self) -> Option<crate::client::NodeIdentity> {
        self.native_offset
            .as_ref()
            .filter(|data| data.has_sample())
            .and_then(|data| data.source())
    }

    /// Reconcile outcomes and identity while the shape editor is hidden.
    pub(in crate::view_panel) fn update_control(&mut self, rtc: &crate::rtc::RtcSnapshot) {
        if let Some(control) = &mut self.native_control {
            let data = self.native_offset.as_ref().filter(|data| data.has_sample());
            control.reconcile_source(data.and_then(|data| data.source()));
            control.reconcile(rtc, data.map(|data| data.values.as_slice()));
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(in crate::view_panel) fn show_live_control_content(
        &mut self,
        ui: &mut egui::Ui,
        view_id: &str,
        details: &crate::view_panel::header::PanelDetails,
        content: PanelContent,
        rtc: &crate::rtc::RtcSnapshot,
        session_matches: bool,
    ) {
        let Some(control) = self.native_control.as_mut() else {
            self.show_control_content(ui, details, content);
            return;
        };
        let data = self.native_offset.as_ref();
        crate::view_panel::layout::show_panel_content(
            ui,
            egui::vec2(900.0, 620.0),
            content,
            self.control.panel_id,
            |area, ui| {
                let part = match area {
                    crate::view_panel::layout::PanelArea::Display => PanelContent::Display,
                    crate::view_panel::layout::PanelArea::Settings => {
                        let matching_basis =
                            control.binding().bases.iter().any(|basis| {
                                basis_matches(ui, basis, control.basis_presentation())
                            });
                        self.control
                            .show_shape_contributions(ui, matching_basis, |ui| {
                                show_live_editor(
                                    ui,
                                    view_id,
                                    control,
                                    &mut self.coarse_adjustment,
                                    &mut self.selected_actuator,
                                    rtc,
                                    session_matches,
                                    data.and_then(|data| data.binding.limiter.as_ref()),
                                );
                            });
                        PanelContent::Settings
                    }
                };
                if let Some(data) = data.filter(|data| data.has_sample()) {
                    self.control.show_native_draft_content(
                        ui,
                        data,
                        control.draft(),
                        &mut self.selected_actuator,
                        &mut self.coarse_adjustment,
                        details,
                        part,
                    );
                } else if let Some(data) = data {
                    // The declared layout and shared surface renderer also own
                    // the empty state; no separate shape-control placeholder.
                    self.control.show_native_content(
                        ui,
                        data,
                        &mut self.selected_actuator,
                        &mut self.coarse_adjustment,
                        details,
                        part,
                    );
                } else if part == PanelContent::Display {
                    let available = ui.available_size_before_wrap();
                    let size = egui::vec2(
                        crate::view_panel::finite_panel_extent(available.x, 900.0),
                        crate::view_panel::finite_panel_extent(available.y, 620.0),
                    );
                    let (canvas, _) = ui.allocate_exact_size(size, egui::Sense::hover());
                    crate::view_panel::layout::paint_data_status(
                        ui,
                        canvas,
                        4.0,
                        crate::view_panel::DATA_UNAVAILABLE,
                    );
                } else {
                    details.show(ui);
                }
            },
        );
    }

    pub(in crate::view_panel) fn take_control_action(
        &mut self,
        view_id: &str,
        rtc: &crate::rtc::RtcSnapshot,
        session_matches: bool,
        now: f64,
    ) -> Option<crate::view_panel::RtcPanelAction> {
        prepare_live_edit(
            view_id,
            self.native_control.as_mut()?,
            rtc,
            session_matches,
            now,
        )
    }

    pub(in crate::view_panel) fn control_needs_update(&self) -> bool {
        self.native_control
            .as_ref()
            .is_some_and(|control| control.has_queued_edit() || control.awaiting_observation())
    }

    pub(in crate::view_panel) fn show_control_content(
        &mut self,
        ui: &mut egui::Ui,
        details: &crate::view_panel::header::PanelDetails,
        content: PanelContent,
    ) {
        let Some(fixture) = self.fixture.as_mut() else {
            show_unavailable_content(ui, None, details, content, self.control.panel_id);
            return;
        };

        self.control.show_content(
            ui,
            fixture,
            &mut self.selected_actuator,
            &mut self.coarse_adjustment,
            details,
            content,
        );
    }
}

fn basis_matches(
    ui: &egui::Ui,
    basis: &crate::dm_control::Basis,
    presentation: &[crate::operator_view::instrument::ModalBasisPresentation],
) -> bool {
    use crate::dm_control::BasisDefinition;
    crate::settings_search::query(ui).is_some_and(|query| {
        if query.is_empty() {
            return false;
        }
        let matches = |name: &str| crate::settings_search::matches(query, name);
        matches(&basis.name)
            || matches(&basis.settings_title(presentation))
            || match &basis.definition {
                BasisDefinition::Zernike(binding) => binding
                    .modes
                    .iter()
                    .any(|mode| matches(&basis.coefficient_label(&mode.name))),
                BasisDefinition::Sampled { modes, .. } => modes
                    .iter()
                    .any(|mode| matches(&basis.coefficient_label(&mode.name))),
                BasisDefinition::Fourier(_) => {
                    matches(super::editor::FOURIER_SETTINGS)
                        || matches(FourierControlBinding::PHASE_LABEL)
                        || matches(&basis.coefficient_label(FourierControlBinding::AMPLITUDE_LABEL))
                }
            }
    })
}

#[allow(clippy::too_many_arguments)]
fn show_live_editor(
    ui: &mut egui::Ui,
    view_id: &str,
    control: &mut crate::dm_control::ShapeControl,
    coarse: &mut bool,
    selected: &mut Option<usize>,
    rtc: &crate::rtc::RtcSnapshot,
    session_matches: bool,
    limiter: Option<&crate::operator_view::NativeDeformableMirrorLimiter>,
) {
    use crate::settings_search::Section;
    use crate::view_panel::layout::show_settings_grid;
    let can_edit = control.can_edit(rtc, session_matches);
    let presentation = control.basis_presentation().to_vec();
    control.edit(rtc, session_matches, |mut edit| {
        let mut edited = false;
        ui.add_enabled_ui(can_edit, |ui| {
            show_settings_grid(ui, ("shape-adjustment-grid", view_id), |ui| {
                crate::view_panel::layout::settings_checkbox(ui, coarse, "Coarse adjustment")
                    .on_hover_text(super::editor::ADJUSTMENT_HELP);
            });
            for contribution in edit.bases_mut() {
                use crate::dm_control::BasisEdit;
                let basis = match &contribution {
                    BasisEdit::Modes { basis, .. } | BasisEdit::Fourier { basis, .. } => *basis,
                };
                let (_, collapsed) = basis.display(&presentation);
                let limit = super::editor::coefficient_limit(basis.coefficient_limit, *coarse);
                let unit = basis.coefficient_unit();
                let category = if crate::settings_search::searching(ui) {
                    "modal-basis-search"
                } else {
                    "modal-basis"
                };
                Section::new(&basis.settings_title(&presentation))
                    .matching_child(basis_matches(ui, basis, &presentation))
                    .id_salt((category, view_id, &basis.id))
                    .default_open(!collapsed)
                    .show(ui, |ui| {
                        show_settings_grid(ui, (view_id, "shape-modes", &basis.id), |ui| {
                            match contribution {
                                BasisEdit::Modes {
                                    modes,
                                    coefficients,
                                    ..
                                } => {
                                    for (mode, coefficient) in modes.iter().zip(coefficients) {
                                        edited |= super::editor::slider_row_in_display_units(
                                            ui,
                                            &mode.name,
                                            coefficient,
                                            -limit..=limit,
                                            unit,
                                        );
                                    }
                                }
                                BasisEdit::Fourier { contribution, .. } => {
                                    edited |=
                                        show_fourier_selector(ui, basis, contribution, limit, unit);
                                }
                            }
                        });
                    });
            }
            edited |= Section::new("Manual actuator offsets")
                .keywords(super::editor::MANUAL_OFFSET_SETTINGS)
                .id_salt((
                    "deformable-mirror-control-category",
                    view_id,
                    "Manual actuator offsets",
                ))
                .show(ui, |ui| {
                    let mut edited = false;
                    show_settings_grid(ui, (view_id, "live-manual-offsets"), |ui| {
                        ui.label("Actuator");
                        egui::ComboBox::from_id_salt((view_id, "live-offset-actuator"))
                            .selected_text(
                                selected
                                    .map_or_else(|| "Select actuator".into(), |id| id.to_string()),
                            )
                            .show_ui(ui, |ui| {
                                for index in 0..edit.manual.len() {
                                    if !edit.binding().controls_actuator(index) {
                                        continue;
                                    }
                                    ui.selectable_value(selected, Some(index), index.to_string());
                                }
                            });
                        ui.end_row();
                        let editable =
                            selected.filter(|&index| edit.binding().controls_actuator(index));
                        let range = editable.and_then(|index| actuator_range(limiter, index, true));
                        let units = edit
                            .binding()
                            .parameter
                            .units
                            .as_deref()
                            .expect("validated command units");
                        if let (Some(value), Some(range)) =
                            (editable.and_then(|index| edit.manual.get_mut(index)), range)
                        {
                            let (lower, upper) = (*range.start(), *range.end());
                            let unit =
                                DisplayUnit::for_range(units, lower.abs().max(upper.abs()).into());
                            edited |= super::editor::slider_row_in_display_units(
                                ui,
                                &format!("Offset ({})", unit.label()),
                                value,
                                super::editor::adjustment_range(lower, upper, *coarse),
                                unit,
                            );
                        } else if editable.is_some() {
                            ui.label("Offset");
                            ui.weak("Actuator limits unavailable");
                            ui.end_row();
                        }
                    });
                    edited
                })
                .and_then(|section| section.body_returned)
                .unwrap_or(false);
        });
        edited
    });
    if !session_matches {
        ui.weak("Not connected");
    } else if control.awaiting_observation() {
        if control.issued_accepted() {
            ui.weak("Offset accepted; awaiting observation").on_hover_text(
                "The owner accepted the exact request; its matching offset parameter has not yet been observed. This does not establish hardware output.",
            );
        } else if control.issued_observed() {
            ui.weak("Offset observed; awaiting completion").on_hover_text(
                "The owner-published offset matches the issued vector; the exact request outcome is still pending. This does not establish hardware output.",
            );
        } else {
            ui.weak("Sending offset").on_hover_text(
                "The issued offset is awaiting the exact request outcome and matching owner observation.",
            );
        }
    } else if !control.has_queued_edit() {
        if !can_edit {
            ui.weak("Offset unavailable");
        } else if control.observed_acknowledged() {
            ui.weak("Offset acknowledged").on_hover_text(
                "The owner accepted the exact request and its matching offset parameter was observed. This does not establish hardware output.",
            );
        } else if control.matches_observed() {
            ui.weak("Current offset").on_hover_text(
                "The displayed offset matches the owner-observed offset parameter; this does not establish hardware output.",
            );
        }
    }
    if session_matches && control.has_queued_edit() {
        ui.weak("Offset queued").on_hover_text(
            "The latest edited offset is queued; it has not been submitted to the owner.",
        );
    }
    if let Some(error) = control.error() {
        ui.colored_label(ui.visuals().error_fg_color, error);
    }
}

fn actuator_range(
    limiter: Option<&crate::operator_view::NativeDeformableMirrorLimiter>,
    index: usize,
    coarse: bool,
) -> Option<std::ops::RangeInclusive<f32>> {
    let crate::operator_view::NativeDeformableMirrorLimiter::Amplitude { lower, upper } = limiter?;
    Some(super::editor::adjustment_range(
        *lower.get(index)?,
        *upper.get(index)?,
        coarse,
    ))
}

fn show_fourier_selector(
    ui: &mut egui::Ui,
    basis: &crate::dm_control::Basis,
    contribution: &mut crate::dm_control::FourierContribution,
    limit: f32,
    unit: DisplayUnit<'_>,
) -> bool {
    let crate::dm_control::BasisDefinition::Fourier(definition) = &basis.definition else {
        unreachable!("Fourier editor requires its validated owner definition");
    };
    let before = contribution.frequency;
    let mut x = before[0];
    let choices = definition
        .frequencies
        .iter()
        .map(|pair| pair[0])
        .collect::<std::collections::BTreeSet<_>>();
    cycle_slider(
        ui,
        FourierControlBinding::X_LABEL,
        &definition.axis_units,
        &mut x,
        &choices,
    );
    if x != before[0] {
        // Commit an allowed pair together, retaining Y when the new X supports it.
        contribution.frequency = definition
            .frequency_with_x(x, before[1])
            .expect("X choices come from declared frequencies");
    }
    let selected_x = contribution.frequency[0];
    let choices = definition
        .frequencies
        .iter()
        .filter(|pair| pair[0] == selected_x)
        .map(|pair| pair[1])
        .collect::<std::collections::BTreeSet<_>>();
    cycle_slider(
        ui,
        FourierControlBinding::Y_LABEL,
        &definition.axis_units,
        &mut contribution.frequency[1],
        &choices,
    );
    let mut edited = contribution.frequency != before;
    edited |= super::editor::slider_row(
        ui,
        FourierControlBinding::PHASE_LABEL,
        &mut contribution.phase_degrees,
        -180.0..=180.0,
    );
    edited |= super::editor::slider_row_in_display_units(
        ui,
        &basis.coefficient_label(FourierControlBinding::AMPLITUDE_LABEL),
        &mut contribution.amplitude,
        -limit..=limit,
        unit,
    );
    edited
}

fn cycle_slider(
    ui: &mut egui::Ui,
    label: &str,
    units: &str,
    value: &mut i32,
    choices: &std::collections::BTreeSet<i32>,
) -> bool {
    let before = *value;
    ui.label(label).on_hover_text(units);
    let (_, reset) =
        super::editor::controls_with_zero(ui, label, choices.contains(&0) && before != 0, |ui| {
            let range = f64::from(*choices.first().expect("declared axis choices"))
                ..=f64::from(*choices.last().expect("declared axis choices"));
            let slider = egui::Slider::from_get_set(range, |next| {
                if let Some(next) = next {
                    *value = *choices
                        .iter()
                        .min_by(|&&a, &&b| {
                            (f64::from(a) - next)
                                .abs()
                                .total_cmp(&(f64::from(b) - next).abs())
                        })
                        .expect("declared axis choices");
                }
                f64::from(*value)
            })
            .integer()
            .smart_aim(false);
            super::editor::numeric_slider(ui, slider, choices.len() > 1).changed()
        });
    if reset {
        *value = 0;
    }
    ui.end_row();
    *value != before
}

fn prepare_live_edit(
    view_id: &str,
    control: &mut crate::dm_control::ShapeControl,
    rtc: &crate::rtc::RtcSnapshot,
    session_matches: bool,
    now: f64,
) -> Option<crate::view_panel::RtcPanelAction> {
    let values = control.take_live_edit(rtc, session_matches, now)?;
    Some(crate::view_panel::RtcPanelAction::ApplyDmOffset {
        view_id: view_id.into(),
        binding: control.binding().parameter.clone(),
        values,
        generation: rtc.generation,
        session_id: rtc.session_id.clone().expect("fresh identity checked"),
        source: control.source().expect("current offset source checked"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_ui::HeadlessContext as _;
    #[test]
    fn metre_coefficient_widget_accepts_nanometres_and_submits_native_metres() {
        let (control, snapshot) = live_control();
        let mut binding = control.binding().clone();
        binding.parameter.schema = crate::dm_control::REQUESTED_PDM_COMMAND_OPD_M_V1.into();
        binding.parameter.units = Some("m OPD".into());
        binding.bases[0].units = "m OPD".into();
        binding.bases[0].coefficient_limit = 5e-8;
        let mut control = crate::dm_control::ShapeControl::new(binding, 2, "m OPD").unwrap();
        control.reconcile_source(Some(crate::client::NodeIdentity::new(
            crate::client::ConnectionGeneration(1),
            7,
        )));
        control.reconcile(&snapshot, Some(&[0.0; 2]));
        let context = egui::Context::default();
        context.global_style_mut(|style| style.animation_time = 0.0);
        let mut actions = Vec::new();
        let before = 3.014735e-8;
        control.edit(&snapshot, true, |mut edit| {
            *edit.coefficients_mut().next().unwrap().1 = before;
            false
        });
        let label = "Owner Zernike";
        let output = frame(&context, &mut control, &snapshot, &mut actions, vec![]);
        let position = numeric_position(&output, label);
        click_at(&context, &mut control, &snapshot, &mut actions, position);
        let original_text = DisplayUnit::for_range("m OPD", 5e-8).format_f32(before);
        let output = frame(
            &context,
            &mut control,
            &snapshot,
            &mut actions,
            enter(&original_text),
        );
        assert_eq!(control.coefficients()[0].to_bits(), before.to_bits());
        assert!(
            actions.is_empty(),
            "accepting the value outside the fine range is a no-op"
        );

        let position = numeric_position(&output, label);
        click_at(&context, &mut control, &snapshot, &mut actions, position);
        frame(&context, &mut control, &snapshot, &mut actions, enter("5"));
        assert_eq!(control.coefficients(), &[5e-9]);
        assert_eq!(control.draft(), &[5e-9, -5e-9]);
        assert!(
            matches!(actions.as_slice(),[crate::view_panel::RtcPanelAction::ApplyDmOffset {binding,values,..}]
            if binding.schema == crate::dm_control::REQUESTED_PDM_COMMAND_OPD_M_V1
            && binding.units.as_deref() == Some("m OPD") && values == &[5e-9,-5e-9])
        );
        let output = frame(&context, &mut control, &snapshot, &mut actions, vec![]);
        assert!(output.shapes.iter().any(
            |shape| matches!(&shape.shape,egui::Shape::Text(text) if text.galley.text() == "5")
        ));
        assert_eq!(actions.len(), 1, "painting cannot resubmit an edit");
    }

    #[test]
    fn collapsing_shape_controls_keeps_queued_edit_delivery_independent() {
        let (mut control, snapshot) = live_control();
        control.edit(&snapshot, true, |edit| {
            edit.manual[0] = 0.005;
            true
        });
        let before = control.draft().to_vec();
        let context = egui::Context::default();
        context.global_style_mut(|style| style.animation_time = 0.0);
        let mut panel = super::super::surface_panel::SurfacePanel::new(
            "dm",
            super::super::DeformableMirrorValues::EngineeringOffset,
            true,
        );
        panel.presentation.show_shape_editor = false;
        let mut actions = Vec::new();
        let output = context.run_test_ui(egui::RawInput::default(), |ui| {
            panel.show_shape_contributions(ui, false, |ui| {
                show_live_editor(
                    ui,
                    "dm",
                    &mut control,
                    &mut false,
                    &mut Some(0),
                    &snapshot,
                    true,
                    None,
                );
            });
        });
        actions.extend(prepare_live_edit("dm", &mut control, &snapshot, true, 0.0));
        let texts = output
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Text(text) => Some(text.galley.text()),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert!(texts.contains(&"Shape contributions"));
        assert!(!texts.contains(&"Owner Zernike"));
        assert!(!panel.presentation.show_shape_editor);
        assert_eq!(control.draft(), before);
        assert!(
            matches!(actions.as_slice(), [crate::view_panel::RtcPanelAction::ApplyDmOffset { values, .. }] if values == &before)
        );
    }

    #[test]
    fn coarse_range_never_exceeds_owner_limit_or_submits_on_toggle() {
        let (mut control, snapshot) = live_control();
        let maximum = control.binding().bases[0].coefficient_limit;
        assert_eq!(
            super::super::editor::coefficient_limit(maximum, true),
            maximum
        );
        assert_eq!(
            super::super::editor::coefficient_limit(maximum, false),
            maximum / 4.0
        );
        control.edit(&snapshot, true, |mut edit| {
            *edit.coefficients_mut().next().unwrap().1 = maximum;
            false
        });
        let before = control.draft().to_vec();
        let context = egui::Context::default();
        let mut actions = Vec::new();
        click(
            &context,
            &mut control,
            &snapshot,
            &mut actions,
            "Coarse adjustment",
        );
        assert_eq!(control.coefficients()[0], maximum);
        assert_eq!(control.draft(), before);
        assert!(actions.is_empty());
    }

    fn live_control() -> (crate::dm_control::ShapeControl, crate::rtc::RtcSnapshot) {
        let binding = crate::dm_control::ShapeControlBinding {
            controlled_actuators: None,
            parameter: crate::artifact::ParameterBinding {
                title: "Offset".into(),
                graph: "rtc".into(),
                parameter: "engineering-offset".into(),
                shape: vec![2],
                layout: crate::artifact::ArrayLayout::RowMajor,
                schema: crate::schemas::PDM_ENGINEERING_OFFSET_V1.into(),
                units: Some("µm OPD".into()),
            },
            bases: vec![crate::dm_control::Basis {
                id: "sampled".into(),
                name: "Owner basis".into(),
                units: "µm OPD".into(),
                coefficient_limit: 0.05,
                normalization: "supplied".into(),
                definition: crate::dm_control::BasisDefinition::Sampled {
                    artifact_sha256: "a".repeat(64),
                    modes: vec![crate::dm_control::ShapeMode {
                        name: "Owner Zernike".into(),
                        values: vec![1.0, -1.0],
                    }],
                },
            }],
        };
        control_with_binding(binding)
    }

    fn control_with_binding(
        binding: crate::dm_control::ShapeControlBinding,
    ) -> (crate::dm_control::ShapeControl, crate::rtc::RtcSnapshot) {
        let mut control = crate::dm_control::ShapeControl::new(binding, 2, "µm OPD").unwrap();
        let snapshot = crate::rtc::RtcSnapshot {
            connected: true,
            fresh_status: true,
            generation: 1,
            session_id: Some("owner".into()),
            ..Default::default()
        };
        control.reconcile_source(Some(crate::client::NodeIdentity::new(
            crate::client::ConnectionGeneration(1),
            7,
        )));
        control.reconcile(&snapshot, Some(&[0.01, 0.02]));
        (control, snapshot)
    }

    fn frame(
        context: &egui::Context,
        control: &mut crate::dm_control::ShapeControl,
        snapshot: &crate::rtc::RtcSnapshot,
        actions: &mut Vec<crate::view_panel::RtcPanelAction>,
        events: Vec<egui::Event>,
    ) -> egui::FullOutput {
        let output = context.run_test_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(600.0, 800.0),
                )),
                events,
                ..Default::default()
            },
            |ui| {
                show_live_editor(
                    ui,
                    "dm",
                    control,
                    &mut false,
                    &mut Some(0),
                    snapshot,
                    true,
                    Some(
                        &crate::operator_view::NativeDeformableMirrorLimiter::Amplitude {
                            lower: vec![-1.0; 2],
                            upper: vec![1.0; 2],
                        },
                    ),
                );
            },
        );
        actions.extend(prepare_live_edit(
            "dm",
            control,
            snapshot,
            true,
            context.input(|input| input.time),
        ));
        output
    }

    fn numeric_position(output: &egui::FullOutput, label: &str) -> egui::Pos2 {
        let y = output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.text() == label => {
                    Some(text.pos.y + text.galley.size().y / 2.0)
                }
                _ => None,
            })
            .expect("slider row rendered");
        let mut positions = output
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Text(text)
                    if (text.pos.y + text.galley.size().y / 2.0 - y).abs() < 2.0 =>
                {
                    Some(text.galley.rect.translate(text.pos.to_vec2()).center())
                }
                _ => None,
            })
            .collect::<Vec<_>>();
        positions.sort_by(|a, b| a.x.total_cmp(&b.x));
        positions[positions.len() - 2]
    }

    fn enter(value: &str) -> Vec<egui::Event> {
        vec![
            egui::Event::Text(value.into()),
            egui::Event::Key {
                key: egui::Key::Enter,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            },
        ]
    }

    fn click(
        context: &egui::Context,
        control: &mut crate::dm_control::ShapeControl,
        snapshot: &crate::rtc::RtcSnapshot,
        actions: &mut Vec<crate::view_panel::RtcPanelAction>,
        label: &str,
    ) {
        let output = frame(context, control, snapshot, actions, vec![]);
        let position = output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.text() == label => {
                    Some(text.galley.rect.translate(text.pos.to_vec2()).center())
                }
                _ => None,
            })
            .expect("requested editor control is rendered");
        click_at(context, control, snapshot, actions, position);
    }

    fn click_at(
        context: &egui::Context,
        control: &mut crate::dm_control::ShapeControl,
        snapshot: &crate::rtc::RtcSnapshot,
        actions: &mut Vec<crate::view_panel::RtcPanelAction>,
        position: egui::Pos2,
    ) {
        frame(
            context,
            control,
            snapshot,
            actions,
            vec![
                egui::Event::PointerMoved(position),
                egui::Event::PointerButton {
                    pos: position,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
        frame(
            context,
            control,
            snapshot,
            actions,
            vec![egui::Event::PointerButton {
                pos: position,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
        );
    }

    #[test]
    fn rendering_adopted_offset_never_submits_and_zero_selected_edits_live() {
        let (mut control, snapshot) = live_control();
        let context = egui::Context::default();
        context.global_style_mut(|style| style.animation_time = 0.0);
        let mut actions = Vec::new();
        let output = frame(&context, &mut control, &snapshot, &mut actions, vec![]);
        let texts = output
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Text(text) => Some(text.galley.text()),
                _ => None,
            })
            .collect::<Vec<_>>();
        for removed in ["Use current offset", "Zero draft", "Apply offset"] {
            assert!(!texts.contains(&removed));
        }
        assert!(actions.is_empty());
        click(
            &context,
            &mut control,
            &snapshot,
            &mut actions,
            "Manual actuator offsets",
        );
        assert!(actions.is_empty());
        let output = frame(&context, &mut control, &snapshot, &mut actions, vec![]);
        let numeric = numeric_position(&output, "Offset (µm OPD)");
        let position = output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(text)
                    if text.galley.text() == "0"
                        && text.pos.x > numeric.x
                        && (text.pos.y + text.galley.size().y / 2.0 - numeric.y).abs() < 2.0 =>
                {
                    Some(text.galley.rect.translate(text.pos.to_vec2()).center())
                }
                _ => None,
            })
            .unwrap();
        click_at(&context, &mut control, &snapshot, &mut actions, position);
        assert!(
            matches!(actions.as_slice(), [crate::view_panel::RtcPanelAction::ApplyDmOffset { values, .. }] if values == &[0.0, 0.02])
        );
    }

    #[test]
    fn offset_status_tracks_request_and_observation_without_submitting_on_render() {
        let (mut control, snapshot) = live_control();
        let context = egui::Context::default();
        let render = |control: &mut crate::dm_control::ShapeControl,
                      snapshot: &crate::rtc::RtcSnapshot| {
            context
                .run_test_ui(egui::RawInput::default(), |ui| {
                    show_live_editor(
                        ui, "dm", control, &mut false, &mut None, snapshot, true, None,
                    );
                })
                .shapes
                .iter()
                .filter_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) => Some(text.galley.text().to_owned()),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        assert!(
            render(&mut control, &snapshot)
                .iter()
                .any(|text| text == "Current offset")
        );
        assert!(!control.has_queued_edit());
        control.edit(&snapshot, true, |edit| {
            edit.manual[0] = 0.005;
            true
        });
        assert!(
            render(&mut control, &snapshot)
                .iter()
                .any(|text| text == "Offset queued")
        );
        assert!(control.has_queued_edit());
        assert!(control.take_live_edit(&snapshot, true, 1.0).is_some());
        assert!(
            render(&mut control, &snapshot)
                .iter()
                .any(|text| text == "Sending offset")
        );
        let mut unavailable = snapshot.clone();
        unavailable.fresh_status = false;
        // An admitted request remains pending even when editing becomes unavailable.
        assert!(
            render(&mut control, &unavailable)
                .iter()
                .any(|text| text == "Sending offset")
        );
        for observation_first in [false, true] {
            let (mut control, mut snapshot) = live_control();
            control.edit(&snapshot, true, |edit| {
                edit.manual[0] = 0.005;
                true
            });
            let values = control.take_live_edit(&snapshot, true, 1.0).unwrap();
            let request = crate::rtc::RtcRequest {
                id: "offset-feedback".into(),
                generation: snapshot.generation,
                session_id: snapshot.session_id.clone(),
                command: crate::rtc::RtcCommand::Parameter {
                    graph: "rtc".into(),
                    parameter: "engineering-offset".into(),
                    element_type: "F32_LE".into(),
                    dimensions: vec![2],
                    schema: crate::schemas::PDM_ENGINEERING_OFFSET_V1.into(),
                    path: "/fixture".into(),
                },
            };
            control.set_request(request.clone());
            snapshot.pending = Some(request.clone());
            let accepted = crate::rtc::RtcLastOutcome::Accepted {
                request,
                outcome: crate::rtc::RtcOutcome::Submitted,
                result: crate::rtc::RtcResult::Parameter {
                    graph: "rtc".into(),
                    parameter: "engineering-offset".into(),
                    generation: None,
                    active_adoption_observed: false,
                },
            };
            if observation_first {
                control.reconcile(&snapshot, Some(&values));
            } else {
                snapshot.pending = None;
                snapshot.last = Some(accepted.clone());
                control.reconcile(&snapshot, Some(&[0.01, 0.02]));
            }
            let expected = if observation_first {
                "Offset observed; awaiting completion"
            } else {
                "Offset accepted; awaiting observation"
            };
            assert!(
                render(&mut control, &snapshot)
                    .iter()
                    .any(|text| text == expected)
            );
            assert!(control.take_live_edit(&snapshot, true, 2.0).is_none());
            // Newer queued edits must not hide progress for the immutable issued vector.
            control.edit(&snapshot, true, |edit| {
                edit.manual[0] = 0.006;
                true
            });
            let texts = render(&mut control, &snapshot);
            assert!(texts.iter().any(|text| text == expected));
            assert!(texts.iter().any(|text| text == "Offset queued"));
            control.cancel_queued_edit();
            snapshot.pending = None;
            snapshot.last = Some(accepted);
            control.reconcile(&snapshot, Some(&values));
            assert!(
                render(&mut control, &snapshot)
                    .iter()
                    .any(|text| text == "Offset acknowledged")
            );
            assert!(!control.has_queued_edit());
            assert!(control.take_live_edit(&snapshot, true, 3.0).is_none());
        }
        let (mut fresh_control, _) = live_control();
        assert!(
            render(&mut fresh_control, &unavailable)
                .iter()
                .any(|text| text == "Offset unavailable")
        );
    }
    #[test]
    fn native_fourier_uses_one_selector_and_collapsing_preserves_contributions() {
        let (control, snapshot) = live_control();
        let mut binding = control.binding().clone();
        let mut fourier = binding.bases[0].clone();
        fourier.id = "spatial".into();
        fourier.name = "Spatial modes".into();
        fourier.normalization = "sampled_rms".into();
        fourier.definition =
            crate::dm_control::BasisDefinition::Fourier(crate::dm_control::FourierControlBinding {
                positions: vec![[0.07, 0.03], [0.21, 0.11]],
                frequencies: vec![[1, 0], [1, 1], [2, 1]],
                axis_units: "cycles/source-grid".into(),
            });
        binding.bases.push(fourier);
        let (mut control, _) = control_with_binding(binding);
        control.edit(&snapshot, true, |mut edit| {
            for contribution in edit.bases_mut() {
                match contribution {
                    crate::dm_control::BasisEdit::Modes { coefficients, .. } => {
                        coefficients.fill(0.02)
                    }
                    crate::dm_control::BasisEdit::Fourier { contribution, .. } => {
                        contribution.amplitude = 0.01
                    }
                }
            }
            false
        });
        let before = control.draft().to_vec();
        let context = egui::Context::default();
        context.global_style_mut(|style| style.animation_time = 0.0);
        for (query, expected) in [
            ("Owner basis (nm OPD)", 0),
            ("Owner Zernike (nm OPD)", 0),
            ("Phase (°)", 1),
            ("Amplitude (nm OPD)", 1),
        ] {
            let _ = context.run_test_ui(egui::RawInput::default(), |ui| {
                let id = ui.make_persistent_id(("settings-search", "shape-filter"));
                ui.data_mut(|data| data.insert_temp(id, query.to_owned()));
                crate::settings_search::show(ui, "shape-filter", |ui| {
                    let matching: Vec<_> = control
                        .binding()
                        .bases
                        .iter()
                        .enumerate()
                        .filter(|(_, basis)| basis_matches(ui, basis, control.basis_presentation()))
                        .map(|(index, _)| index)
                        .collect();
                    assert_eq!(matching, [expected], "{query}");
                });
            });
        }
        let mut actions = Vec::new();
        let output = frame(&context, &mut control, &snapshot, &mut actions, vec![]);
        let texts = output
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Text(text) => Some(text.galley.text()),
                _ => None,
            })
            .collect::<Vec<_>>();
        for label in [
            "Owner basis (nm OPD)",
            "Spatial modes",
            "Owner Zernike",
            "X cycles",
            "Y cycles",
            "Phase (°)",
            "Amplitude (nm OPD)",
            "Manual actuator offsets",
        ] {
            assert!(texts.contains(&label), "missing shape control {label}");
        }
        for obsolete in [
            "Owner Zernike (nm OPD)",
            "sin (1, 0)",
            "cos (1, 0)",
            "Shape family",
        ] {
            assert!(!texts.contains(&obsolete));
        }
        click(
            &context,
            &mut control,
            &snapshot,
            &mut actions,
            "Spatial modes",
        );
        let output = frame(&context, &mut control, &snapshot, &mut actions, vec![]);
        assert!(!output.shapes.iter().any(|shape| matches!(&shape.shape, egui::Shape::Text(text) if text.galley.text() == "X cycles")));
        assert_eq!(control.coefficients(), [0.02]);
        assert_eq!(control.draft(), before);
        assert!(actions.is_empty());

        click(
            &context,
            &mut control,
            &snapshot,
            &mut actions,
            "Spatial modes",
        );
        // Integer sliders snap to owner-declared pairs. X=2 has only Y=1;
        // requesting X=2 while Y=0 must select [2,1] atomically.
        let output = frame(&context, &mut control, &snapshot, &mut actions, vec![]);
        let position = numeric_position(&output, "X cycles");
        click_at(&context, &mut control, &snapshot, &mut actions, position);
        frame(&context, &mut control, &snapshot, &mut actions, enter("2"));
        let mut selected = None;
        control.edit(&snapshot, true, |mut edit| {
            for basis in edit.bases_mut() {
                if let crate::dm_control::BasisEdit::Fourier { contribution, .. } = basis {
                    selected = Some(contribution.frequency);
                }
            }
            false
        });
        assert_eq!(selected, Some([2, 1]));
        assert_ne!(control.draft(), before);
        assert_eq!(control.coefficients(), [0.02]);
        assert_eq!(
            actions.len(),
            1,
            "one deliberate frequency change issues one edit"
        );

        let output = frame(&context, &mut control, &snapshot, &mut actions, vec![]);
        let position = numeric_position(&output, "Amplitude (nm OPD)");
        click_at(&context, &mut control, &snapshot, &mut actions, position);
        frame(
            &context,
            &mut control,
            &snapshot,
            &mut actions,
            vec![
                egui::Event::Text("5".into()),
                egui::Event::Key {
                    key: egui::Key::Enter,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
        let mut amplitude = None;
        control.edit(&snapshot, true, |mut edit| {
            for basis in edit.bases_mut() {
                if let crate::dm_control::BasisEdit::Fourier { contribution, .. } = basis {
                    amplitude = Some(contribution.amplitude);
                }
            }
            false
        });
        assert_eq!(amplitude, Some(0.005));
        let before_collapse = control.draft().to_vec();
        let issued = actions.len();
        click(
            &context,
            &mut control,
            &snapshot,
            &mut actions,
            "Spatial modes",
        );
        frame(&context, &mut control, &snapshot, &mut actions, vec![]);
        assert_eq!(control.draft(), before_collapse);
        assert_eq!(
            actions.len(),
            issued,
            "collapse and paint cannot issue another edit"
        );
    }

    #[test]
    fn manual_offsets_use_each_actuators_bounds_instead_of_modal_limits() {
        let (control, snapshot) = live_control();
        let mut binding = control.binding().clone();
        binding.parameter.schema = crate::dm_control::REQUESTED_PDM_COMMAND_OPD_M_V1.into();
        binding.parameter.units = Some("m OPD".into());
        binding.bases[0].units = "m OPD".into();
        binding.bases[0].coefficient_limit = 5e-8;
        let mut control = crate::dm_control::ShapeControl::new(binding, 2, "m OPD").unwrap();
        control.reconcile_source(Some(crate::client::NodeIdentity::new(
            crate::client::ConnectionGeneration(1),
            7,
        )));
        control.reconcile(&snapshot, Some(&[8e-7, 2e-8]));
        let limiter = crate::operator_view::NativeDeformableMirrorLimiter::Amplitude {
            lower: vec![-3.4e-6, -0.8e-6],
            upper: vec![3.4e-6, 1e-6],
        };
        assert!(actuator_range(None, 0, true).is_none());
        assert!(actuator_range(Some(&limiter), 2, true).is_none());
        assert_eq!(
            actuator_range(Some(&limiter), 1, false),
            Some(-0.2e-6..=0.25e-6)
        );
        let context = egui::Context::default();
        context.global_style_mut(|style| style.animation_time = 0.0);
        let mut selected = Some(0);
        let mut render = |events| {
            context.run_test_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(600.0, 800.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| {
                    show_live_editor(
                        ui,
                        "manual",
                        &mut control,
                        &mut true,
                        &mut selected,
                        &snapshot,
                        true,
                        Some(&limiter),
                    )
                },
            )
        };
        let output = render(vec![]);
        let position = output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.text() == "Manual actuator offsets" => {
                    Some(text.galley.rect.translate(text.pos.to_vec2()).center())
                }
                _ => None,
            })
            .unwrap();
        render(vec![
            egui::Event::PointerMoved(position),
            egui::Event::PointerButton {
                pos: position,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
        ]);
        let output = render(vec![egui::Event::PointerButton {
            pos: position,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        }]);
        let position = numeric_position(&output, "Offset (µm OPD)");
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
        render(enter("4"));
        control.edit(&snapshot, true, |edit| {
            assert_eq!(
                edit.manual[0], 3.4e-6,
                "manual entry clamps to the owner limit beyond the modal limit"
            );
            assert_eq!(edit.manual[1], 2e-8, "another actuator is unchanged");
            false
        });
        assert!(matches!(
            prepare_live_edit("manual", &mut control, &snapshot, true, 1.0),
            Some(crate::view_panel::RtcPanelAction::ApplyDmOffset { binding, values, .. })
                if binding.units.as_deref() == Some("m OPD")
                    && binding.schema == crate::dm_control::REQUESTED_PDM_COMMAND_OPD_M_V1
                    && values == [3.4e-6, 2e-8]
        ));
    }

    #[test]
    fn configured_basis_label_and_initial_collapse_are_presentation_only() {
        let (mut control, snapshot) = live_control();
        control.presentation = vec![crate::operator_view::instrument::ModalBasisPresentation {
            id: "sampled".into(),
            label: Some("Custom modes".into()),
            collapsed: true,
        }];
        let context = egui::Context::default();
        let mut actions = Vec::new();
        let output = frame(&context, &mut control, &snapshot, &mut actions, vec![]);
        let texts = output
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Text(text) => Some(text.galley.text()),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert!(texts.contains(&"Custom modes (nm OPD)"));
        assert!(!texts.contains(&"Owner basis (nm OPD)"));
        assert!(!texts.contains(&"Owner Zernike"));
        assert_eq!(control.binding().bases[0].name, "Owner basis");
        assert_eq!(control.draft(), [0.01, 0.02]);
        assert!(actions.is_empty());
    }
}
