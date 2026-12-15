//! Shared DM presentation over preview or validated live values.

use std::{borrow::Cow, convert::Infallible};

use super::input::ActuatorHealth;
use super::{
    DeformableMirrorColourRange as ColourRange, DeformableMirrorMeasurement,
    DeformableMirrorPresentation, DeformableMirrorValues, editor,
    fixture::{ClipSide, DeformableMirrorFixture, remove_piston},
    input::{ActuatorMapInput, ActuatorMapLayout},
    live_data::NativeDmData,
    render::{
        ActuatorHighlights, MapRenderOptions, SmoothedMap, automatic_symmetric_limit,
        nearest_map_actuator, paint_actuator_map, show_actuator_legends, values_as_csv,
    },
};
use crate::panel::{Panel, PanelPresentation, show_read_only};
use crate::settings_search::Section;
use crate::units::DisplayUnit;
use crate::view_panel::{
    PanelContent, finite_panel_extent, hover,
    layout::{
        PanelArea, measurement_checkboxes, paint_data_status, settings_checkbox,
        settings_checkbox_enabled, show_panel_content, show_settings_grid,
    },
    meters,
};

enum SurfaceData<'a> {
    Preview(&'a mut DeformableMirrorFixture),
    Native {
        data: &'a NativeDmData,
        draft: Option<&'a [f32]>,
    },
}

struct DisplayedValues {
    values: Vec<f32>,
    piston_removed: bool,
    tip_tilt_removed: bool,
}

impl DisplayedValues {
    fn transform_label(&self) -> Option<&'static str> {
        match (self.piston_removed, self.tip_tilt_removed) {
            (true, true) => Some("Piston and tip/tilt removed"),
            (true, false) => Some("Piston removed"),
            (false, true) => Some("Tip/tilt removed"),
            (false, false) => None,
        }
    }
}

pub(super) struct SurfaceInput<'a> {
    data: SurfaceData<'a>,
    selected_actuator: &'a mut Option<usize>,
    coarse_adjustment: &'a mut bool,
    details: &'a crate::view_panel::header::PanelDetails,
}

impl SurfaceData<'_> {
    fn feedback_declared(&self, panel: &SurfacePanel) -> bool {
        match self {
            Self::Preview(_) => !panel.draft && panel.values == DeformableMirrorValues::Demanded,
            Self::Native { data, draft: None } => data.feedback_declared,
            Self::Native { draft: Some(_), .. } => false,
        }
    }

    fn clipped_count(&self) -> Option<usize> {
        match self {
            Self::Preview(fixture) => Some(
                fixture
                    .clipping
                    .iter()
                    .filter(|clip| clip.side.is_some())
                    .count(),
            ),
            Self::Native { data, draft: None } => data.clipped_count(),
            Self::Native { draft: Some(_), .. } => None,
        }
    }

    fn layout(&self) -> &ActuatorMapLayout {
        match self {
            Self::Preview(fixture) => &fixture.layout,
            Self::Native { data, .. } => &data.surface_layout,
        }
    }

    fn map_input<'a>(&'a self, values: &'a [f32]) -> Result<ActuatorMapInput<'a>, String> {
        match self {
            Self::Preview(fixture) => ActuatorMapInput::new(&fixture.layout, values),
            Self::Native { data, .. } => ActuatorMapInput::new(&data.surface_layout, values),
        }
    }

    fn native_values(&self) -> Option<&[f32]> {
        match self {
            Self::Native {
                draft: Some(draft), ..
            } => Some(draft),
            Self::Native { data, draft: None } if data.has_sample() => Some(&data.values),
            _ => None,
        }
    }

    fn mirror_limit(&self) -> Option<f32> {
        let extent = match self {
            Self::Preview(fixture) => fixture
                .actuator_ranges
                .iter()
                .flat_map(|range| [range.lower(), range.upper()])
                .map(f32::abs)
                .fold(0.0_f32, f32::max),
            Self::Native { data, .. } => return data.mirror_limit(),
        };
        (extent.is_finite() && extent > 0.0).then_some(extent)
    }

    fn is_native_draft(&self) -> bool {
        matches!(self, Self::Native { draft: Some(_), .. })
    }

    fn value_label(&self, panel: &SurfacePanel) -> &'static str {
        if self.is_native_draft() {
            "Offset"
        } else {
            panel.value_label()
        }
    }

    fn units(&self) -> &str {
        match self {
            Self::Preview(_) => "fixture units",
            Self::Native { data, .. } => &data.binding.units,
        }
    }
}

pub(super) struct SurfacePanel {
    view_id: String,
    pub(super) panel_id: egui::Id,
    pub(super) presentation: DeformableMirrorPresentation,
    pub(super) catalog: std::sync::Arc<crate::operator_view::ColormapCatalog>,
    values: DeformableMirrorValues,
    draft: bool,
    pub(super) clipping: super::clipping::ClippingEnvelope,
    readouts: meters::MirrorMeters,
    displayed_readouts: Option<[f64; 3]>,
    smoothed_map: SmoothedMap,
    colour_range: Option<ColourRange>,
    custom_limit: Option<f32>,
}

impl SurfacePanel {
    pub(super) fn show_shape_contributions(
        &mut self,
        ui: &mut egui::Ui,
        matching_basis: bool,
        show: impl FnOnce(&mut egui::Ui),
    ) {
        let category = if crate::settings_search::searching(ui) {
            "deformable-mirror-shape-search"
        } else {
            "deformable-mirror-shape-contributions"
        };
        let tree = Section::new("Shape contributions")
            .matching_child(matching_basis).keywords("Coarse adjustment Zernike Fourier Piston Tip Tilt Defocus Astigmatism Coma Spherical Manual actuator offsets Select actuator Modal shape")
            .id_salt((category, &self.view_id))
            .default_open(self.presentation.show_shape_editor)
            .show(ui, show);
        if !crate::settings_search::searching(ui)
            && let Some(tree) = tree
        {
            self.presentation.show_shape_editor = tree.openness >= 0.5;
        }
    }

    pub(super) fn new(view_id: &str, values: DeformableMirrorValues, draft: bool) -> Self {
        Self {
            panel_id: egui::Id::unique(("dm-surface-content", view_id, values, draft)),
            view_id: format!(
                "{view_id}-{}",
                if draft { "control" } else { values.label() }
            ),
            presentation: DeformableMirrorPresentation {
                values,
                ..Default::default()
            },
            catalog: Default::default(),
            values,
            draft,
            clipping: super::clipping::ClippingEnvelope::default(),
            readouts: meters::MirrorMeters::default(),
            displayed_readouts: None,
            smoothed_map: SmoothedMap::default(),
            colour_range: None,
            custom_limit: None,
        }
    }

    pub(super) fn set_colormaps(
        &mut self,
        catalog: std::sync::Arc<crate::operator_view::ColormapCatalog>,
    ) {
        self.presentation.colormap = catalog
            .resolve(self.presentation.colormap.id())
            .unwrap_or_else(crate::operator_view::ScalarColormap::blue_white_red);
        self.catalog = catalog;
    }

    fn value_label(&self) -> &'static str {
        if self.draft {
            "Offset"
        } else {
            self.values.label()
        }
    }

    pub(super) fn show_content(
        &mut self,
        ui: &mut egui::Ui,
        fixture: &mut DeformableMirrorFixture,
        selected_actuator: &mut Option<usize>,
        coarse_adjustment: &mut bool,
        details: &crate::view_panel::header::PanelDetails,
        content: PanelContent,
    ) {
        show_read_only(
            self,
            ui,
            SurfaceInput {
                data: SurfaceData::Preview(fixture),
                selected_actuator,
                coarse_adjustment,
                details,
            },
            content,
        );
    }

    pub(super) fn show_native_content(
        &mut self,
        ui: &mut egui::Ui,
        data: &NativeDmData,
        selected_actuator: &mut Option<usize>,
        coarse_adjustment: &mut bool,
        details: &crate::view_panel::header::PanelDetails,
        content: PanelContent,
    ) {
        show_read_only(
            self,
            ui,
            SurfaceInput {
                data: SurfaceData::Native { data, draft: None },
                selected_actuator,
                coarse_adjustment,
                details,
            },
            content,
        );
    }

    /// Render a borrowed local draft on the declared native source-grid layout.
    /// This does not replace or mutate the observed active offset sample.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn show_native_draft_content(
        &mut self,
        ui: &mut egui::Ui,
        data: &NativeDmData,
        draft: &[f32],
        selected_actuator: &mut Option<usize>,
        coarse_adjustment: &mut bool,
        details: &crate::view_panel::header::PanelDetails,
        content: PanelContent,
    ) {
        show_read_only(
            self,
            ui,
            SurfaceInput {
                data: SurfaceData::Native {
                    data,
                    draft: Some(draft),
                },
                selected_actuator,
                coarse_adjustment,
                details,
            },
            content,
        );
    }

    fn show_data_content(
        &mut self,
        ui: &mut egui::Ui,
        mut data: SurfaceData<'_>,
        selected_actuator: &mut Option<usize>,
        coarse_adjustment: &mut bool,
        details: &crate::view_panel::header::PanelDetails,
        content: PanelContent,
    ) {
        match &data {
            SurfaceData::Preview(fixture) => self.update_clipping(ui, fixture),
            SurfaceData::Native {
                data: native,
                draft: None,
            } if native.feedback_declared => {
                let time_seconds = ui.ctx().input(|input| input.time);
                if self.clipping.update(time_seconds, &native.clipping) {
                    ui.ctx().request_repaint();
                }
            }
            _ => {}
        }
        let raw_values: std::borrow::Cow<'_, [f32]> = match &data {
            SurfaceData::Preview(fixture) if self.draft => fixture.composed_draft().into(),
            SurfaceData::Preview(fixture) => fixture.displayed_values(self.values).into(),
            SurfaceData::Native { .. } => data.native_values().unwrap_or_default().into(),
        };
        let displayed = self.display_values(raw_values, data.layout());
        self.update_readouts(ui, &data, &displayed.values);
        let presentation = self.presentation.clone();
        let clipping = match &data {
            SurfaceData::Preview(_) => self.clipping.actuator_levels().to_vec(),
            SurfaceData::Native {
                data: native,
                draft: None,
            } if native.feedback_declared => self.clipping.actuator_levels().to_vec(),
            SurfaceData::Native { .. } => Vec::new(),
        };
        let display_scroll = egui::Id::unique(("deformable-mirror-display", &self.view_id));
        let settings_scroll = egui::Id::unique(("deformable-mirror-settings", &self.view_id));
        show_panel_content(
            ui,
            egui::vec2(900.0, 620.0),
            content,
            self.panel_id,
            |area, ui| match area {
                PanelArea::Display => {
                    let height = finite_panel_extent(ui.available_height(), 620.0);
                    let unit = self.display_unit(&data, &displayed.values);
                    let summary_title = self.summary_title(&data, unit.label());
                    egui::ScrollArea::vertical()
                        .id_salt(display_scroll)
                        .show(ui, |ui| {
                            let map_layout = match &data {
                                SurfaceData::Preview(fixture) => &fixture.layout,
                                SurfaceData::Native { data, .. } => &data.surface_layout,
                            };
                            let layout = crate::scalar_viewport::ReadoutLayout::allocate(
                                ui,
                                egui::vec2(ui.available_width(), height),
                                super::render::map_bounds(map_layout).size(),
                                true,
                                None,
                                false,
                                |ui, width| {
                                    let channels = self
                                        .presentation
                                        .measurements
                                        .iter()
                                        .filter(|m| self.meter(**m).is_some())
                                        .count();
                                    (
                                        self.summary_height(
                                            ui,
                                            width,
                                            &summary_title,
                                            unit.label(),
                                        ),
                                        channels,
                                    )
                                },
                            );
                            let limit = layout.show_canvas(ui, |ui, size| {
                                self.show_surface_canvas(
                                    ui,
                                    size,
                                    &data,
                                    selected_actuator,
                                    &displayed,
                                    &clipping,
                                )
                            });
                            layout.show_readouts(ui, |ui| {
                                self.show_surface_summary(
                                    ui,
                                    &displayed.values,
                                    unit,
                                    &data,
                                    limit,
                                    layout.meters,
                                );
                            });
                        });
                }
                PanelArea::Settings => {
                    egui::ScrollArea::vertical()
                        .id_salt(settings_scroll)
                        .show(ui, |ui| {
                            self.show_settings(
                                ui,
                                &mut data,
                                selected_actuator,
                                coarse_adjustment,
                                &displayed,
                            );
                            details.show(ui);
                        });
                }
            },
        );
        let preview_values_changed = match &data {
            SurfaceData::Preview(fixture) => self
                .displayed_fixture_values(fixture)
                .iter()
                .zip(&displayed.values)
                .any(|(current, before)| current.to_bits() != before.to_bits()),
            SurfaceData::Native { .. } => false,
        };
        if self.presentation != presentation || preview_values_changed {
            ui.ctx().request_repaint();
        }
    }

    fn update_clipping(&mut self, ui: &egui::Ui, fixture: &DeformableMirrorFixture) {
        let time_seconds = ui.input(|input| input.time);
        if self.clipping.update(time_seconds, &fixture.clipping) {
            ui.ctx().request_repaint();
        }
    }

    pub(super) fn reset_readouts(&mut self) {
        self.readouts = Default::default();
        self.displayed_readouts = None;
    }

    fn update_readouts(&mut self, ui: &egui::Ui, data: &SurfaceData<'_>, values: &[f32]) {
        let Some(targets) = readout_targets(values) else {
            self.reset_readouts();
            return;
        };
        if data.is_native_draft() || self.draft {
            // Editable drafts are immediate parameter readouts, with no held history.
            self.reset_readouts();
            self.displayed_readouts = Some(targets);
            return;
        }
        let (scope, snapshot) = match data {
            SurfaceData::Preview(_) => {
                let bits = values
                    .iter()
                    .map(|value| value.to_bits())
                    .collect::<Vec<_>>();
                (
                    egui::Id::unique((
                        "dm-preview",
                        &self.view_id,
                        self.values,
                        self.presentation.remove_piston,
                        self.presentation.remove_tip_tilt,
                    )),
                    egui::Id::unique(&bits),
                )
            }
            SurfaceData::Native { data, .. } => (
                egui::Id::unique((
                    "dm-native",
                    &self.view_id,
                    self.values,
                    data.source(),
                    self.presentation.remove_piston,
                    self.presentation.remove_tip_tilt,
                )),
                egui::Id::unique(data.sample_revision()),
            ),
        };
        let time = ui.ctx().input(|input| input.time);
        self.displayed_readouts = self.readouts.update(time, scope, snapshot, targets);
        if self.readouts.is_settling() {
            ui.ctx().request_repaint();
        }
    }

    pub(super) fn displayed_fixture_values(&self, fixture: &DeformableMirrorFixture) -> Vec<f32> {
        let draft;
        let raw_values = if self.draft {
            draft = fixture.composed_draft();
            &draft
        } else {
            fixture.displayed_values(self.values)
        };
        self.display_values(raw_values.into(), &fixture.layout)
            .values
    }

    fn display_values(
        &self,
        raw: std::borrow::Cow<'_, [f32]>,
        layout: &ActuatorMapLayout,
    ) -> DisplayedValues {
        let (values, tip_tilt_removed) = transform_values(raw, layout, &self.presentation);
        DisplayedValues {
            values: values.into_owned(),
            piston_removed: self.presentation.remove_piston,
            tip_tilt_removed,
        }
    }

    fn show_surface_canvas(
        &mut self,
        ui: &mut egui::Ui,
        canvas_size: egui::Vec2,
        data: &SurfaceData<'_>,
        selected_actuator: &mut Option<usize>,
        displayed: &DisplayedValues,
        clipping: &[f32],
    ) -> Option<f64> {
        let displayed_values = &displayed.values;
        let mirror_limit = if self.presentation.use_mirror_limits
            || self.colour_range == Some(ColourRange::MirrorLimits)
        {
            let limit = data.mirror_limit();
            self.presentation.symmetric_limit = limit;
            limit
        } else {
            None
        };
        let symmetric_limit = self
            .presentation
            .display_limit(mirror_limit, displayed_values);

        let map_layout = match data {
            SurfaceData::Preview(fixture) => &fixture.layout,
            SurfaceData::Native { data, .. } => &data.surface_layout,
        };
        let layout = crate::scalar_viewport::allocate(
            ui,
            canvas_size,
            super::render::map_bounds(map_layout).size(),
            true,
            false,
        );
        let canvas = layout.canvas;
        let response = ui.interact(
            canvas,
            ui.scope_id().with("actuator-map"),
            egui::Sense::click(),
        );
        if let SurfaceData::Native {
            data: native,
            draft: None,
        } = data
            && !native.has_sample()
        {
            paint_data_status(ui, canvas, 4.0, native.status());
            return None;
        }

        let input = match data.map_input(displayed_values) {
            Ok(input) => input,
            Err(error) => {
                ui.colored_label(ui.visuals().error_fg_color, error);
                return None;
            }
        };
        let unit = self.display_unit(data, displayed_values);
        let display_limit = unit.to_display(symmetric_limit.into());
        let levels = Some((-display_limit, display_limit));
        let mut colorbar = layout.colorbar;
        if matches!(data, SurfaceData::Native { .. }) && !unit.label().is_empty() {
            let painter = ui
                .painter()
                .with_clip_rect(ui.clip_rect().intersect(colorbar));
            painter.text(
                colorbar.min,
                egui::Align2::LEFT_TOP,
                unit.label(),
                egui::FontId::monospace(11.0),
                ui.visuals().text_color(),
            );
            colorbar.min.y += 16.0_f32.min(colorbar.height() * 0.25);
        }
        crate::scalar_viewport::paint_colorbar(ui, colorbar, &self.presentation.colormap, levels);
        let pointer = ui
            .input(|input| input.pointer.hover_pos())
            .filter(|pointer| canvas.contains(*pointer));
        let hovered = pointer.and_then(|pointer| nearest_map_actuator(canvas, input, pointer));
        let highlights = ActuatorHighlights {
            selected: *selected_actuator,
            hovered,
            clipping,
        };
        paint_actuator_map(
            ui.painter(),
            canvas,
            input,
            symmetric_limit,
            &self.presentation.colormap,
            highlights,
            MapRenderOptions {
                show_correction_roles: self.presentation.show_correction_roles,
                smoothing: self.presentation.smooth.then_some(&mut self.smoothed_map),
            },
        );
        if response.clicked()
            && let Some(index) = hovered
        {
            *selected_actuator = Some(index);
        }
        if let Some(index) = hovered {
            response.on_hover_ui_at_pointer(|ui| match data {
                SurfaceData::Preview(fixture) => show_actuator_tooltip(
                    ui,
                    fixture,
                    index,
                    data.value_label(self),
                    displayed_values[index],
                    clipping.get(index).copied().unwrap_or(0.0),
                    displayed.transform_label(),
                ),
                SurfaceData::Native { data: native, .. } => {
                    let [column, row] = native.binding.layout.command_positions()[index];
                    hover::show_title(ui, &format!("Actuator {}", index + 1));
                    hover::show_row(
                        ui,
                        "Grid",
                        egui::RichText::new(format!("({column}, {row})")).monospace(),
                    );
                    hover::show_number(
                        ui,
                        data.value_label(self),
                        unit.to_display(displayed_values[index].into()),
                        unit.label(),
                    );
                    if self.values != DeformableMirrorValues::Residual {
                        hover::show_row(
                            ui,
                            "Correction role",
                            native.surface_layout.actuators[index]
                                .correction_role
                                .map_or("Unavailable", |role| role.label()),
                        );
                        hover::show_row(ui, "Device health", "Not published");
                        if native.constraint_feedback_matched && !data.is_native_draft() {
                            hover::show_row(
                                ui,
                                "Clipping",
                                match native.clipping.get(index).and_then(|clip| clip.side) {
                                    Some(ClipSide::Upper) => "Upper limit",
                                    Some(ClipSide::Lower) => "Lower limit",
                                    None => "None",
                                },
                            );
                        } else {
                            hover::show_row(ui, "Clipping", "Unavailable");
                        }
                    }
                    if let Some(label) = displayed.transform_label() {
                        hover::show_row(ui, "Display", label);
                    }
                }
            });
        } else {
            response.on_hover_text_at_pointer("Click an actuator to select.");
        }
        Some(display_limit)
    }

    fn display_unit<'a>(&self, data: &'a SurfaceData<'_>, values: &[f32]) -> DisplayUnit<'a> {
        self.presentation
            .display_unit(data.units(), data.mirror_limit(), values)
    }

    fn summary_title(&self, data: &SurfaceData<'_>, units: &str) -> String {
        match data {
            SurfaceData::Preview(_) => format!("{} values", self.value_label()),
            SurfaceData::Native { .. } => {
                format!("{} values ({units})", data.value_label(self))
            }
        }
    }

    fn summary_measurements<'a>(
        &'a self,
        units: &'a str,
        feedback_declared: bool,
    ) -> impl Iterator<Item = (DeformableMirrorMeasurement, Cow<'static, str>)> + 'a {
        DeformableMirrorMeasurement::OPTIONS
            .into_iter()
            .filter(move |(measurement, _, _)| {
                self.presentation.measurements.contains(measurement)
                    && (*measurement != DeformableMirrorMeasurement::Clipped || feedback_declared)
            })
            .map(move |(measurement, label, _)| {
                let label = if measurement == DeformableMirrorMeasurement::RmsSquared
                    && !units.is_empty()
                {
                    if units.contains(char::is_whitespace) {
                        Cow::Owned(format!("{label} ({units})²"))
                    } else {
                        Cow::Owned(format!("{label} {units}²"))
                    }
                } else {
                    Cow::Borrowed(label)
                };
                (measurement, label)
            })
    }

    fn summary_height(&self, ui: &egui::Ui, width: f32, title: &str, units: &str) -> f32 {
        if self.presentation.measurements.is_empty() {
            return 0.0;
        }
        let title = egui::WidgetText::from(egui::RichText::new(title).strong()).into_galley(
            ui,
            Some(egui::TextWrapMode::Wrap),
            width,
            egui::TextStyle::Body,
        );
        // Reserve selected rows even while their owner capability is unavailable.
        // The scientific map must not move as feedback appears, disappears or recovers.
        title.size().y
            + ui.spacing().item_spacing.y
            + meters::height(ui, width, self.summary_measurements(units, true).count())
    }

    fn meter(&self, measurement: DeformableMirrorMeasurement) -> Option<meters::Channel> {
        if self.draft {
            return None;
        }
        use DeformableMirrorMeasurement::{Maximum, Minimum};
        match measurement {
            Minimum if self.presentation.measurements.contains(&Maximum) => {
                Some(meters::Channel::Range)
            }
            Maximum if self.presentation.measurements.contains(&Minimum) => None,
            Minimum => Some(meters::Channel::Minimum),
            DeformableMirrorMeasurement::Maximum => Some(meters::Channel::Maximum),
            DeformableMirrorMeasurement::Rms => Some(meters::Channel::Rms),
            DeformableMirrorMeasurement::RmsSquared => Some(meters::Channel::RmsSquared),
            _ => None,
        }
    }

    fn show_surface_summary(
        &self,
        ui: &mut egui::Ui,
        displayed_values: &[f32],
        unit: DisplayUnit<'_>,
        data: &SurfaceData<'_>,
        limit: Option<f64>,
        strip: Option<meters::Strip>,
    ) {
        if self.presentation.measurements.is_empty() {
            return;
        }
        let title = self.summary_title(data, unit.label());
        ui.add(egui::Label::new(egui::RichText::new(title).strong()).wrap());
        // Keep independent of map contrast. Older bindings may only have the map scale.
        let limit = data
            .mirror_limit()
            .map(|n| unit.to_display(n.into()))
            .or(limit);
        let [minimum, maximum, rms] = self.displayed_readouts.unwrap_or([0.0; 3]);
        let rms = unit.to_display(rms);
        let measurements: Vec<_> = self
            .summary_measurements(unit.label(), data.feedback_declared(self))
            .collect();
        use DeformableMirrorMeasurement::*;
        meters::show(
            ui,
            strip,
            measurements.iter().map(|(measurement, label)| {
                let value = match measurement {
                    Actuators if !displayed_values.is_empty() => displayed_values.len().to_string(),
                    Actuators => "—".to_owned(),
                    Clipped => data
                        .clipped_count()
                        .map_or_else(|| "—".to_owned(), |count| count.to_string()),
                    _ if self.displayed_readouts.is_none() => "—".to_owned(),
                    Rms => format_readout(rms),
                    Minimum => format_readout(unit.to_display(minimum)),
                    Maximum => format_readout(unit.to_display(maximum)),
                    RmsSquared => format_readout(rms * rms),
                };
                // Editable drafts have no attack or fade and are deliberately numeric only.
                let level = limit.and_then(|limit| match measurement {
                    _ if self.draft
                        || data.is_native_draft()
                        || self.displayed_readouts.is_none() =>
                    {
                        None
                    }
                    Minimum if self.presentation.measurements.contains(&Maximum) => {
                        meters::Level::range(
                            unit.to_display(minimum),
                            unit.to_display(maximum),
                            limit,
                        )
                    }
                    Minimum => meters::Level::signed(unit.to_display(minimum), limit),
                    Maximum => meters::Level::signed(unit.to_display(maximum), limit),
                    Rms => meters::Level::new(rms, limit),
                    RmsSquared => meters::Level::new(rms * rms, limit * limit),
                    _ => None,
                });
                (label.as_ref(), value, self.meter(*measurement), level)
            }),
        );
    }

    fn show_settings(
        &mut self,
        ui: &mut egui::Ui,
        data: &mut SurfaceData<'_>,
        selected_actuator: &mut Option<usize>,
        coarse_adjustment: &mut bool,
        displayed: &DisplayedValues,
    ) {
        if self.draft
            && let SurfaceData::Preview(fixture) = data
        {
            let view_id = self.view_id.clone();
            let matching_child =
                crate::settings_search::matches_any(ui, [editor::FOURIER_SETTINGS])
                    || editor::preview_mode_matches(ui, fixture);
            self.show_shape_contributions(ui, matching_child, |ui| {
                editor::show_shape_editor(
                    ui,
                    &view_id,
                    fixture,
                    selected_actuator,
                    coarse_adjustment,
                )
            });
        }
        Section::new("Display")
            .keywords("Smooth Smoothing Pupil Remove piston Remove tip/tilt Correction roles")
            .id_salt(("deformable-mirror-display-settings", &self.view_id))
            .default_open(true)
            .show(ui, |ui| {
                self.show_display_controls(ui, data.layout());
                if self.presentation.remove_tip_tilt
                    && !displayed.values.is_empty()
                    && !displayed.tip_tilt_removed
                {
                    ui.weak("Tip/tilt fit unavailable for these actuator samples.");
                }
            });
        Section::new("Colour scale")
            .keywords("Colormap Range Display limit Auto Mirror limits Custom scale Automatic Fixed mirror min max")
            .matching_child(crate::colormap::matches_settings(ui, &self.catalog))
            .id_salt(("deformable-mirror-colour-scale", &self.view_id))
            .show(ui, |ui| {
                show_settings_grid(ui, ("dm-colormap", &self.view_id), |ui| {
                    ui.label("Colormap");
                    crate::colormap::show_selector(
                        ui,
                        "dm-colormap-choice",
                        &mut self.presentation.colormap,
                        &self.catalog,
                    );
                    ui.end_row();
                });
                self.show_colour_limit_controls(ui, data, &displayed.values);
            });
        let feedback_declared = data.feedback_declared(self);
        Section::new("Measurements")
            .keywords("Actuators RMS Clipped Minimum Maximum RMS²")
            .id_salt(("deformable-mirror-measurements", &self.view_id))
            .show(ui, |ui| {
                show_settings_grid(
                    ui,
                    ("deformable-mirror-measurements-grid", &self.view_id),
                    |ui| {
                        measurement_checkboxes(
                            ui,
                            &mut self.presentation.measurements,
                            DeformableMirrorMeasurement::OPTIONS.into_iter().filter(
                                |(measurement, _, _)| {
                                    *measurement != DeformableMirrorMeasurement::Clipped
                                        || feedback_declared
                                },
                            ),
                        );
                    },
                );
            });
        Section::new("Export")
            .keywords("Copy displayed values Save FITS Download")
            .id_salt(("deformable-mirror-export", &self.view_id))
            .show(ui, |ui| self.show_copy_controls(ui, data, displayed));
        self.show_metadata(ui, data);
    }

    fn show_metadata(&self, ui: &mut egui::Ui, data: &SurfaceData<'_>) {
        Section::new("Metadata").keywords("Dimensions Type Array schema Node ID Sequence Timestamp Clock Exposure duration Details")
            .id_salt(("deformable-mirror-metadata", &self.view_id))
            .show(ui, |ui| {
                match data {
                    SurfaceData::Native { data, draft } if data.has_sample() => {
                        if draft.is_some() {
                            ui.weak(super::OBSERVED_OFFSET_LABEL)
                                .on_hover_text("Frame metadata from the RTC offset readback.");
                        }
                        data.metadata(&data.values.len().to_string()).show(ui, None);
                    }
                    SurfaceData::Preview(_) => {
                        ui.weak("Preview data");
                    }
                    SurfaceData::Native { .. } => {
                        ui.weak("—");
                    }
                }
            });
    }

    fn show_display_controls(&mut self, ui: &mut egui::Ui, layout: &ActuatorMapLayout) {
        let grid_id = egui::Id::unique(("deformable-mirror-display-grid", &self.view_id));
        let unavailable = self.smoothed_map.unavailable_reason(layout);
        show_settings_grid(ui, grid_id, |ui| {
            settings_checkbox_enabled(ui, unavailable.is_none(), &mut self.presentation.smooth, "Smooth")
                .on_hover_text("Cubic B-spline filtering blends nearby command values for display. Peaks are softened; actuator tooltips, statistics, exports and RTC commands are unchanged. This is not a calibrated mirror surface.");
            if let Some(reason) = unavailable {
                ui.label("Smoothing");
                ui.weak(reason);
                ui.end_row();
            }
            ui.label("Pupil");
            let (source, explanation) = match layout.boundary {
                super::input::MapBoundary::Pupil { .. } => (
                    "RTC definition",
                    "Optical pupil and central obstruction supplied by the verified RTC instrument definition, in the actuator coordinates. This outline is not a mechanical mirror boundary.",
                ),
                super::input::MapBoundary::DefaultPupil => (
                    "Display default",
                    "No pupil definition was supplied. Shows a centred, unobstructed circle of radius 1 in normalized pupil coordinates, or illustrative source-grid coordinates if registration is absent. This is an assumed display guide, not measured optical or mirror geometry.",
                ),
                super::input::MapBoundary::IllustrativeFaceSheet => (
                    "Preview",
                    "Illustrative preview geometry; not an RTC pupil or a measured mirror boundary.",
                ),
            };
            ui.weak(source).on_hover_text(explanation);
            ui.end_row();
            settings_checkbox(ui, &mut self.presentation.remove_piston, "Remove piston")
                .on_hover_text(
                    "Subtract the mean finite actuator value from the display and its statistics.",
                );
            settings_checkbox(
                ui,
                &mut self.presentation.remove_tip_tilt,
                "Remove tip/tilt",
            )
            .on_hover_text(
                "Subtract the fitted slopes across valid actuators from the displayed values.",
            );
            settings_checkbox(ui, &mut self.presentation.show_correction_roles, "Correction roles")
                .on_hover_text("Show published correction-role markers. Hover details and clipping markers remain available when hidden.");
        });
    }

    fn show_colour_limit_controls(
        &mut self,
        ui: &mut egui::Ui,
        data: &SurfaceData<'_>,
        displayed_values: &[f32],
    ) {
        let mirror_limit = data.mirror_limit();
        let mut choice = self
            .colour_range
            .unwrap_or_else(|| self.presentation.colour_range());
        if choice == ColourRange::Custom {
            self.custom_limit = self.presentation.symmetric_limit;
        }
        show_settings_grid(
            ui,
            ("deformable-mirror-colour-limit-grid", &self.view_id),
            |ui| {
                ui.label("Range");
                egui::ComboBox::from_id_salt((
                    "deformable-mirror-colour-limit-choice",
                    &self.view_id,
                ))
                .selected_text(choice.label())
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut choice, ColourRange::Auto, ColourRange::Auto.label());
                    if mirror_limit.is_some() {
                        ui.selectable_value(&mut choice, ColourRange::MirrorLimits, ColourRange::MirrorLimits.label());
                    }
                    ui.selectable_value(&mut choice, ColourRange::Custom, ColourRange::Custom.label());
                })
                .response
                .on_hover_text("Colour display range only; does not change commands or safety limits. Auto follows the greatest absolute displayed actuator value. Mirror limits uses the symmetric extent of configured command bounds in these units.");
                ui.end_row();
                self.presentation.use_mirror_limits = choice == ColourRange::MirrorLimits;
                self.presentation.symmetric_limit = match choice {
                    ColourRange::Auto => None,
                    ColourRange::MirrorLimits => mirror_limit,
                    ColourRange::Custom => Some(self.custom_limit.unwrap_or_else(|| {
                        automatic_symmetric_limit(displayed_values)
                            .min(*DeformableMirrorPresentation::CUSTOM_LIMIT_RANGE.end())
                    })),
                };
                let unit_reference = self
                    .presentation
                    .unit_reference(mirror_limit, displayed_values);
                if let Some(limit) = &mut self.presentation.symmetric_limit {
                    ui.label("Display limit");
                    if choice == ColourRange::Custom {
                        let id = ui.next_auto_id().with("display-unit-reference");
                        let unit_reference = ui
                            .data(|state| state.get_temp(id))
                            .unwrap_or(unit_reference);
                        let unit = DisplayUnit::for_range(data.units(), unit_reference.into());
                        let mut display_limit = unit.to_display((*limit).into());
                        let speed = display_limit * 0.01;
                        let bounds = DeformableMirrorPresentation::CUSTOM_LIMIT_RANGE;
                        let response = ui.add(
                            egui::DragValue::new(&mut display_limit)
                                .range(
                                    unit.to_display((*bounds.start()).into())
                                        ..=unit.to_display((*bounds.end()).into()),
                                )
                                .speed(speed)
                                .update_while_editing(false)
                                .custom_formatter(move |value, _| {
                                    unit.format_f32(unit.to_native(value) as f32)
                                })
                                .prefix("±")
                                .suffix(format!(" {}", unit.label())),
                        );
                        if response.changed() {
                            *limit = unit.to_native(display_limit) as f32;
                        }
                        let editing = response.has_focus() || response.is_pointer_button_down_on();
                        ui.data_mut(|state| {
                            if editing {
                                state.insert_temp(id, unit_reference);
                            } else {
                                state.remove::<f32>(id);
                            }
                        });
                        self.custom_limit = Some(*limit);
                    } else {
                        let unit = DisplayUnit::for_range(data.units(), unit_reference.into());
                        ui.label(format!(
                            "±{} {}",
                            crate::array_display::format_level(unit.to_display((*limit).into())),
                            unit.label()
                        ));
                    }
                    ui.end_row();
                }
                self.colour_range = Some(choice);
            },
        );
    }

    fn fits_export(
        &self,
        data: &SurfaceData<'_>,
        displayed: &DisplayedValues,
    ) -> Result<crate::fits_export::FitsExportRequest, String> {
        use crate::fits_export::{ActuatorGeometry, DmExport, FitsArray, FitsExportRequest};
        let mut request = match data {
            SurfaceData::Native { data, draft: None } => {
                let frame = data
                    .current_sample
                    .as_ref()
                    .ok_or("No current owned DM sample")?;
                FitsExportRequest::from_sample(&crate::client::SampleSnapshot::NdArray(
                    frame.clone(),
                ))
            }
            _ => {
                let (values, origin) = match data {
                    SurfaceData::Native {
                        draft: Some(draft), ..
                    } => (draft.to_vec(), "engineering_offset_draft"),
                    SurfaceData::Preview(fixture) if self.draft => {
                        (fixture.composed_draft(), "preview_offset_draft")
                    }
                    SurfaceData::Preview(fixture) => {
                        (fixture.displayed_values(self.values).to_vec(), "preview")
                    }
                    _ => unreachable!("native sample handled above"),
                };
                FitsExportRequest {
                    array: FitsArray {
                        shape: vec![values.len()],
                        element_type: crate::client::NdArrayElementType::F32Le,
                        layout: crate::client::NdArrayLayout::RowMajor,
                        bytes: std::sync::Arc::new(crate::client::SampleBytes::new(
                            values
                                .iter()
                                .flat_map(|value| value.to_le_bytes())
                                .collect(),
                        )),
                    },
                    properties: serde_json::json!({"origin":origin}),
                    dm: None,
                }
            }
        };
        request.properties["units"] = serde_json::json!(data.units());
        request.properties["product"] = serde_json::json!(data.value_label(self));
        request.properties["view"] = serde_json::json!(self.view_id);
        request.properties["presentation"] = serde_json::json!({"smooth":self.presentation.smooth,"colormap":self.presentation.colormap.id(),"remove_piston":displayed.piston_removed,"remove_tip_tilt":displayed.tip_tilt_removed});
        let geometry = match data {
            SurfaceData::Native { data, draft } => {
                request.properties["layout"] = serde_json::json!({"name":data.binding.layout.name(),"command_order":data.binding.layout.command_order(),"axis_labels":data.binding.layout.axis_labels(),"grid_shape":data.binding.layout.grid_shape(),"grid_index_base":1});
                request.properties["pupil"] = serde_json::json!(data.binding.pupil);
                request.properties["clear_aperture"] =
                    serde_json::json!(data.binding.clear_aperture);
                request.properties["pupil_registration"] = data.binding.pupil_registration.map(|registration|serde_json::json!({"actuator_pitch_pupil_radius":registration.actuator_pitch_pupil_radius,"rotation_deg":registration.rotation_deg,"flip_y":registration.flip_y,"offset_actuators":registration.offset_actuators})).unwrap_or(serde_json::Value::Null);
                if draft.is_some() {
                    request.properties["observed_reference"] = data
                        .current_sample
                        .as_ref()
                        .map(|frame| {
                            FitsExportRequest::from_sample(&crate::client::SampleSnapshot::NdArray(
                                frame.clone(),
                            ))
                            .properties
                        })
                        .unwrap_or(serde_json::Value::Null);
                }
                data.binding
                    .layout
                    .command_positions()
                    .iter()
                    .enumerate()
                    .map(|(index, &[column, row])| ActuatorGeometry {
                        index: index as u32,
                        native_position: None,
                        pupil_position: data
                            .binding
                            .pupil_coordinates
                            .as_ref()
                            .map(|positions| positions[index]),
                        row_column: Some([row as u32, column as u32]),
                        inside_pupil: None,
                    })
                    .collect()
            }
            SurfaceData::Preview(fixture) => fixture
                .layout
                .actuators
                .iter()
                .map(|actuator| ActuatorGeometry {
                    index: actuator.index as u32,
                    native_position: None,
                    pupil_position: None,
                    row_column: Some([actuator.row as u32, actuator.column as u32]),
                    inside_pupil: None,
                })
                .collect(),
        };
        request.dm = Some(DmExport {
            geometry,
            displayed_values: (displayed.piston_removed || displayed.tip_tilt_removed)
                .then(|| displayed.values.clone()),
            piston_removed: displayed.piston_removed,
            tip_tilt_removed: displayed.tip_tilt_removed,
        });
        Ok(request)
    }

    fn show_copy_controls(
        &self,
        ui: &mut egui::Ui,
        data: &SurfaceData<'_>,
        displayed: &DisplayedValues,
    ) {
        if crate::export::button(ui, !displayed.values.is_empty()).clicked() {
            crate::export::queue(ui.ctx(), &self.view_id, self.fits_export(data, displayed));
        }
        crate::export::show_status(ui);
        ui.horizontal_wrapped(|ui| {
            if crate::clipboard::button(ui, "Copy displayed values", !displayed.values.is_empty())
                .clicked()
            {
                ui.ctx().copy_text(values_as_csv(&displayed.values));
            }
            if let SurfaceData::Native {
                draft: Some(draft), ..
            } = data
                && crate::clipboard::button(ui, "Copy offset values", true).clicked()
            {
                ui.ctx().copy_text(values_as_csv(draft));
            }
            if self.draft
                && let SurfaceData::Preview(fixture) = data
                && crate::clipboard::button(ui, "Copy offset values", true).clicked()
            {
                ui.ctx().copy_text(values_as_csv(&fixture.composed_draft()));
            }
        });
    }
}

fn show_actuator_tooltip(
    ui: &mut egui::Ui,
    fixture: &DeformableMirrorFixture,
    index: usize,
    value_label: &str,
    value: f32,
    clip_level: f32,
    transform_label: Option<&str>,
) {
    let actuator = &fixture.layout.actuators[index];
    let range = fixture.actuator_ranges[index];
    let demanded = fixture.demanded[index];
    let clipping = fixture.clipping[index].side;
    hover::show_title(ui, &format!("Actuator {}", actuator.index));
    hover::show_row(
        ui,
        "Grid",
        egui::RichText::new(format!("({}, {})", actuator.column, actuator.row)).monospace(),
    );
    hover::show_number(ui, value_label, value.into(), "fixture units");
    hover::show_row(
        ui,
        "Correction role",
        actuator
            .correction_role
            .expect("preview correction role")
            .label(),
    );
    hover::show_row(
        ui,
        "Device health",
        actuator.health.expect("preview health").label(),
    );
    match clipping {
        Some(direction) => {
            let limit = match direction {
                ClipSide::Lower => range.lower(),
                ClipSide::Upper => range.upper(),
            };
            hover::show_row(
                ui,
                "Clipping",
                egui::RichText::new(format!("{} limit", direction.label()))
                    .color(egui::Color32::from_rgb(255, 75, 65)),
            );
            hover::show_number(ui, "Requested", demanded.into(), "");
            hover::show_number(ui, "Limit", limit.into(), "");
        }
        None if clip_level > 1.0e-3 => {
            hover::show_row(
                ui,
                "Clipping",
                egui::RichText::new("Recent · fading").color(egui::Color32::from_rgb(235, 150, 70)),
            );
        }
        None => {
            hover::show_row(ui, "Clipping", "None");
            hover::show_row(
                ui,
                "Range",
                egui::RichText::new(format!("[{:.5}, {:.5}]", range.lower(), range.upper()))
                    .monospace(),
            );
        }
    }
    if let Some(label) = transform_label {
        hover::show_row(ui, "Display", label);
    }
}

pub(super) fn transform_values<'a>(
    mut values: Cow<'a, [f32]>,
    layout: &ActuatorMapLayout,
    presentation: &DeformableMirrorPresentation,
) -> (Cow<'a, [f32]>, bool) {
    if presentation.remove_piston {
        values = Cow::Owned(remove_piston(&values));
    }
    let fitted = presentation.remove_tip_tilt && subtract_tip_tilt(values.to_mut(), layout);
    (values, fitted)
}

// Fit both slopes together because valid actuators need not form a symmetric
// grid. Centring the fit preserves their mean when piston removal is off.
fn subtract_tip_tilt(values: &mut [f32], layout: &ActuatorMapLayout) -> bool {
    if values.len() != layout.actuators.len() {
        return false;
    }
    let valid = |value: f32, actuator: &super::input::Actuator| {
        value.is_finite()
            && actuator
                .position
                .iter()
                .all(|coordinate| coordinate.is_finite())
            && !matches!(
                actuator.health,
                Some(ActuatorHealth::Dead | ActuatorHealth::Unknown)
            )
    };
    let samples = || {
        values
            .iter()
            .zip(&layout.actuators)
            .filter(|(value, actuator)| valid(**value, actuator))
    };
    let mut count = 0;
    let mut mean = [0.0; 3];
    for (&value, actuator) in samples() {
        let [x, y] = actuator.position.map(f64::from);
        mean[0] += x;
        mean[1] += y;
        mean[2] += f64::from(value);
        count += 1;
    }
    if count < 3 {
        return false;
    }
    let [mean_x, mean_y, mean_value] = mean.map(|sum| sum / f64::from(count));
    let (mut xx, mut yy, mut xy, mut xv, mut yv) = (0.0, 0.0, 0.0, 0.0, 0.0);
    for (&value, actuator) in samples() {
        let x = f64::from(actuator.position[0]) - mean_x;
        let y = f64::from(actuator.position[1]) - mean_y;
        let value = f64::from(value) - mean_value;
        xx += x * x;
        yy += y * y;
        xy += x * y;
        xv += x * value;
        yv += y * value;
    }
    let determinant = xx * yy - xy * xy;
    if determinant <= f64::EPSILON * (xx + yy).powi(2) {
        return false;
    }
    let tip = (yy * xv - xy * yv) / determinant;
    let tilt = (xx * yv - xy * xv) / determinant;
    let residual = |value: f32, actuator: &super::input::Actuator| {
        (f64::from(value)
            - tip * (f64::from(actuator.position[0]) - mean_x)
            - tilt * (f64::from(actuator.position[1]) - mean_y)) as f32
    };
    if samples().any(|(&value, actuator)| !residual(value, actuator).is_finite()) {
        return false;
    }
    for (value, actuator) in values.iter_mut().zip(&layout.actuators) {
        if valid(*value, actuator) {
            *value = residual(*value, actuator);
        }
    }
    true
}

pub(super) fn readout_targets(values: &[f32]) -> Option<[f64; 3]> {
    let mut finite = values
        .iter()
        .copied()
        .filter(|value| value.is_finite())
        .map(f64::from);
    let first = finite.next()?;
    let mut minimum = first;
    let mut maximum = first;
    let mut squared_sum = first * first;
    let mut count = 1;
    for value in finite {
        minimum = minimum.min(value);
        maximum = maximum.max(value);
        squared_sum += value * value;
        count += 1;
    }
    Some([minimum, maximum, (squared_sum / count as f64).sqrt()])
}

fn format_readout(value: f64) -> String {
    if value != 0.0 && value.abs() < 0.00001 {
        return crate::array_display::format_level(value);
    }
    let fixed = format!("{value:.5}");
    if fixed.len() <= 12 {
        fixed
    } else {
        format!("{value:.4e}")
    }
}

impl Panel for SurfacePanel {
    type Input<'a> = SurfaceInput<'a>;
    type Action = Infallible;

    fn show(
        &mut self,
        ui: &mut egui::Ui,
        input: Self::Input<'_>,
        content: PanelContent,
    ) -> Vec<Self::Action> {
        if let SurfaceData::Native {
            data,
            draft: Some(draft),
        } = &input.data
        {
            let error = if draft.len() != data.binding.layout.command_positions().len() {
                Some("Offset length does not match the declared native command layout")
            } else if draft.iter().any(|value| !value.is_finite()) {
                Some("Offset contains nonfinite values")
            } else {
                None
            };
            if let Some(error) = error {
                self.reset_readouts();
                *input.selected_actuator = None;
                super::show_unavailable_content(
                    ui,
                    Some(error),
                    input.details,
                    content,
                    self.panel_id,
                );
                return Vec::new();
            }
        }
        self.show_data_content(
            ui,
            input.data,
            input.selected_actuator,
            input.coarse_adjustment,
            input.details,
            content,
        );
        Vec::new()
    }

    fn show_help(&self, ui: &mut egui::Ui) {
        let mut rows = vec![("Actuator values", "Hover"), ("Select actuator", "Click")];
        if self.draft {
            rows.push(("Offset vector", "Edit shape sliders"));
        }
        crate::view_panel::help::show_controls(ui, &rows);
        ui.separator();
        show_actuator_legends(ui);
        ui.separator();
        let mut details = vec![(
            "Readouts",
            if self.draft { "Immediate" } else { "Smoothed" },
        )];
        if self.presentation.smooth {
            details.push(("Smooth", "Cubic B-spline filtered commands"));
        }
        ui.push_id("dm-display-info", |ui| {
            crate::view_panel::help::show_controls(ui, &details)
        });
    }
}

impl PanelPresentation for SurfacePanel {
    type Presentation = DeformableMirrorPresentation;

    fn presentation(&self) -> Self::Presentation {
        self.presentation.clone()
    }

    fn restore_presentation(&mut self, presentation: &Self::Presentation) -> bool {
        let colormap = self
            .catalog
            .resolve(presentation.colormap.id())
            .unwrap_or_else(|| self.presentation.colormap.clone());
        self.presentation = presentation.clone().normalized();
        self.colour_range = self
            .presentation
            .use_mirror_limits
            .then_some(ColourRange::MirrorLimits);
        self.custom_limit = self.presentation.symmetric_limit;
        self.presentation.colormap = colormap;
        self.presentation.values = self.values;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_ui::HeadlessContext as _;
    use crate::view_panel::layout::DATA_UNAVAILABLE;

    #[test]
    fn dm_palette_selector_and_saved_id_follow_current_catalog() {
        let yaml = "schema_version: 1\ncolormap:\n- id: owner-colors\n  name: Owner colors\n  colors: [[0,0,0],[255,0,0]]\n";
        let mut catalog = crate::operator_view::ColormapCatalog::default();
        catalog.append_yaml(yaml).unwrap();
        let context = egui::Context::default();
        context.global_style_mut(|style| style.animation_time = 0.0);
        let data = live_data();
        let mut panel = SurfacePanel::new("dm", DeformableMirrorValues::Demanded, false);
        panel.set_colormaps(std::sync::Arc::new(catalog));
        let output = frame(&context, &mut panel, &data, PanelContent::Settings, vec![]);
        let output = click(&context, &mut panel, &data, &output, "Colour scale");
        let output = click(&context, &mut panel, &data, &output, "Blue–white–red");
        click(&context, &mut panel, &data, &output, "Owner colors");
        assert_eq!(panel.presentation.colormap.id(), "owner-colors");
        let encoded = serde_json::to_string(&panel.presentation()).unwrap();
        assert!(!encoded.contains("\"colors\":"));
        let saved = serde_json::from_str::<DeformableMirrorPresentation>(&encoded).unwrap();
        let mut current = crate::operator_view::ColormapCatalog::default();
        current
            .append_yaml(&yaml.replace("[255,0,0]", "[0,255,0]"))
            .unwrap();
        for (product, draft) in [
            (DeformableMirrorValues::Demanded, false),
            (DeformableMirrorValues::Applied, false),
            (DeformableMirrorValues::EngineeringOffset, false),
            (DeformableMirrorValues::Residual, false),
            (DeformableMirrorValues::EngineeringOffset, true),
        ] {
            let mut restored = SurfacePanel::new("restored", product, draft);
            restored.set_colormaps(std::sync::Arc::new(current.clone()));
            restored.restore_presentation(&saved);
            assert_eq!(restored.presentation.colormap.id(), "owner-colors");
            assert_eq!(
                crate::colormap::sample(255, &restored.presentation.colormap),
                egui::Color32::GREEN
            );
            restored.set_colormaps(Default::default());
            restored.restore_presentation(&saved);
            assert_eq!(
                restored.presentation.colormap,
                crate::operator_view::ScalarColormap::blue_white_red()
            );
        }
        panel.set_colormaps(std::sync::Arc::new(current));
        assert_eq!(
            crate::colormap::sample(255, &panel.presentation.colormap),
            egui::Color32::GREEN
        );
    }

    #[test]
    fn smooth_mode_preserves_raw_readouts_exports_and_actuator_hit_identity() {
        let context = egui::Context::default();
        let data = live_data();
        let before = data.values.clone();
        let exported = values_as_csv(&before);
        let mut panel = SurfacePanel::new("dm", DeformableMirrorValues::Demanded, false);
        let mut hit = None;
        for smooth in [false, true, false] {
            panel.presentation.smooth = smooth;
            let output = frame(&context, &mut panel, &data, PanelContent::Display, vec![]);
            let canvas = canvas_rect(&output);
            let input = ActuatorMapInput::new(&data.surface_layout, &data.values).unwrap();
            let pointer = *hit.get_or_insert_with(|| {
                (0..80)
                    .flat_map(|row| {
                        (0..80).map(move |column| {
                            egui::pos2(
                                canvas.left() + canvas.width() * column as f32 / 80.0,
                                canvas.top() + canvas.height() * row as f32 / 80.0,
                            )
                        })
                    })
                    .find(|&pointer| nearest_map_actuator(canvas, input, pointer) == Some(0))
                    .expect("first actuator has a hit area")
            });
            assert_eq!(nearest_map_actuator(canvas, input, pointer), Some(0));
            let has_texture = output.shapes.iter().any(|shape| matches!(
                &shape.shape, egui::Shape::Mesh(mesh) if mesh.texture_id != egui::TextureId::default()
            ));
            assert_eq!(has_texture, smooth);
            assert_eq!(data.values, before);
            assert_eq!(values_as_csv(&data.values), exported);
            let readouts = panel.displayed_readouts.expect("raw readouts");
            assert!((readouts[2] - (14.0_f64 / 3.0).sqrt()).abs() < 1e-9);
            assert_eq!(&readouts[..2], &[1.0, 3.0]);
        }
    }

    #[test]
    fn pupil_settings_distinguish_default_guides_from_rtc_definitions() {
        let context = egui::Context::default();
        let mut data = live_data();
        let values = data.values.clone();
        let mut panel = SurfacePanel::new("dm", DeformableMirrorValues::Demanded, false);
        let output = frame(&context, &mut panel, &data, PanelContent::Settings, vec![]);
        assert!(
            output
                .shapes
                .iter()
                .any(|shape| text_position(&shape.shape, "Display default").is_some())
        );
        assert!(data.binding.pupil.is_none());
        data.binding.pupil_coordinates = Some(vec![[0.5, 0.7], [-0.2, -0.3], [1.25, 0.1]]);
        data.binding.pupil = Some(crate::operator_view::NativeDeformableMirrorPupil {
            outer_radius: 1.0,
            inner_radius: 0.2,
        });
        data = NativeDmData::new(data.binding);
        data.update(&super::super::live_data::tests::snapshot(), "dm");
        let output = frame(&context, &mut panel, &data, PanelContent::Settings, vec![]);
        assert!(
            output
                .shapes
                .iter()
                .any(|shape| text_position(&shape.shape, "RTC definition").is_some())
        );
        assert!(
            !output
                .shapes
                .iter()
                .any(|shape| text_position(&shape.shape, "Display default").is_some())
        );
        assert_eq!(data.values, values);
    }

    #[test]
    fn metre_opd_summary_and_colorbar_use_micrometres() {
        let mut data = live_data();
        data.binding.units = "m OPD".into();
        data.binding.limiter = Some(
            crate::operator_view::NativeDeformableMirrorLimiter::Amplitude {
                lower: vec![-2e-6; 3],
                upper: vec![2e-6; 3],
            },
        );
        data.values.fill(8e-7);
        let mut panel = SurfacePanel::new("dm", DeformableMirrorValues::Demanded, false);
        let context = egui::Context::default();
        let contains = |output: &egui::FullOutput, label| {
            output
                .shapes
                .iter()
                .any(|shape| text_position(&shape.shape, label).is_some())
        };
        let output = frame(&context, &mut panel, &data, PanelContent::Display, vec![]);
        assert!(!contains(&output, "RMS² (µm OPD)²"));
        panel
            .presentation
            .measurements
            .push(DeformableMirrorMeasurement::RmsSquared);
        let output = frame(&context, &mut panel, &data, PanelContent::Display, vec![]);
        for label in [
            "Demanded values (µm OPD)",
            "0.80000",
            "RMS² (µm OPD)²",
            "0.64000",
            "µm OPD",
            "0.8",
            "-0.8",
        ] {
            assert!(contains(&output, label), "missing {label}");
        }
        assert_eq!(data.values, [8e-7; 3]);
        data.values.fill(3e-9);
        let output = frame(&context, &mut panel, &data, PanelContent::Display, vec![]);
        assert!(contains(&output, "Demanded values (µm OPD)"));
    }

    #[test]
    fn custom_display_limit_editor_stores_native_metres() {
        let context = egui::Context::default();
        context.global_style_mut(|style| style.animation_time = 0.0);
        let mut data = live_data();
        data.binding.units = "m OPD".into();
        data.values.fill(8e-7);
        let mut panel = SurfacePanel::new("dm", DeformableMirrorValues::Demanded, false);
        panel.presentation.symmetric_limit = Some(8e-7);
        let output = frame(&context, &mut panel, &data, PanelContent::Settings, vec![]);
        let output = click(&context, &mut panel, &data, &output, "Colour scale");
        let _ = click(&context, &mut panel, &data, &output, "0.8");
        let _ = frame(
            &context,
            &mut panel,
            &data,
            PanelContent::Settings,
            vec![
                egui::Event::Text("1.2".into()),
                egui::Event::Key {
                    key: egui::Key::Enter,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
        let _ = frame(&context, &mut panel, &data, PanelContent::Settings, vec![]);
        assert_eq!(panel.presentation.symmetric_limit, Some(1.2e-6));
        assert_eq!(data.values, [8e-7; 3]);
    }

    #[test]
    fn accepting_custom_display_limit_preserves_native_value() {
        let context = egui::Context::default();
        context.global_style_mut(|style| style.animation_time = 0.0);
        let mut data = live_data();
        data.binding.units = "m OPD".into();
        data.binding.limiter = Some(
            crate::operator_view::NativeDeformableMirrorLimiter::Amplitude {
                lower: vec![-2e-6; 3],
                upper: vec![2e-6; 3],
            },
        );
        let mut panel = SurfacePanel::new("dm", DeformableMirrorValues::Demanded, false);
        let native_limit = 1.049e-8_f32;
        panel.presentation.symmetric_limit = Some(native_limit);
        let output = frame(&context, &mut panel, &data, PanelContent::Settings, vec![]);
        let output = click(&context, &mut panel, &data, &output, "Colour scale");
        let text = ["0.01049", "0.01"]
            .into_iter()
            .find(|text| {
                output
                    .shapes
                    .iter()
                    .any(|shape| text_position(&shape.shape, text).is_some())
            })
            .expect("display limit is visible");
        let _ = click(&context, &mut panel, &data, &output, text);
        let _ = frame(
            &context,
            &mut panel,
            &data,
            PanelContent::Settings,
            vec![egui::Event::Key {
                key: egui::Key::Enter,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
        );
        let _ = frame(&context, &mut panel, &data, PanelContent::Settings, vec![]);
        assert_eq!(panel.presentation.symmetric_limit, Some(native_limit));
    }

    #[test]
    fn dm_measurements_filter_summaries_and_release_empty_space() {
        let mut fixture = DeformableMirrorFixture::new();
        let values = fixture.demanded.clone();
        let data = SurfaceData::Preview(&mut fixture);
        let mut panel = SurfacePanel::new("dm", DeformableMirrorValues::Demanded, false);
        let context = egui::Context::default();
        let mut heights = Vec::new();
        for measurements in [
            DeformableMirrorMeasurement::all(),
            vec![DeformableMirrorMeasurement::Rms],
            vec![],
        ] {
            panel.presentation.measurements = measurements.clone();
            let mut height = 0.0;
            let output = context.run_test_ui(egui::RawInput::default(), |ui| {
                let unit = panel.display_unit(&data, &values);
                panel.show_surface_summary(ui, &values, unit, &data, Some(1.0), None);
                height = ui.min_rect().height();
            });
            for (measurement, label, _) in DeformableMirrorMeasurement::OPTIONS {
                let label = if measurement == DeformableMirrorMeasurement::RmsSquared {
                    "RMS² (fixture units)²"
                } else {
                    label
                };
                let visible = output
                    .shapes
                    .iter()
                    .any(|shape| text_position(&shape.shape, label).is_some());
                assert_eq!(visible, measurements.contains(&measurement), "{label}");
            }
            heights.push(height);
        }
        assert!(heights[0] >= heights[1]);
        assert_eq!(heights[2], 0.0);
    }

    #[test]
    fn dm_missing_measurements_select_defaults_and_empty_selection_round_trips() {
        let mut presentation = DeformableMirrorPresentation::default();
        presentation.measurements.clear();
        let encoded = serde_yaml_ng::to_string(&presentation).unwrap();
        assert_eq!(
            serde_yaml_ng::from_str::<DeformableMirrorPresentation>(&encoded).unwrap(),
            presentation
        );
        let mut without_measurements: serde_yaml_ng::Value =
            serde_yaml_ng::from_str(&encoded).unwrap();
        without_measurements
            .as_mapping_mut()
            .unwrap()
            .remove(serde_yaml_ng::Value::String("measurements".into()));
        assert_eq!(
            serde_yaml_ng::from_value::<DeformableMirrorPresentation>(without_measurements)
                .unwrap(),
            DeformableMirrorPresentation::default()
        );
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn dm_measurement_selection_round_trips_in_workspace_ron() {
        #[derive(Default)]
        struct Storage(String);
        impl eframe::Storage for Storage {
            fn get_string(&self, _: &str) -> Option<String> {
                Some(self.0.clone())
            }
            fn set_string(&mut self, _: &str, value: String) {
                self.0 = value;
            }
            fn remove_string(&mut self, _: &str) {
                self.0.clear();
            }
            fn flush(&mut self) {}
        }
        let mut storage = Storage::default();
        for measurements in [vec![DeformableMirrorMeasurement::RmsSquared], vec![]] {
            let presentation = DeformableMirrorPresentation {
                measurements,
                ..Default::default()
            };
            eframe::set_value(&mut storage, "dm", &presentation);
            assert_eq!(
                eframe::get_value::<DeformableMirrorPresentation>(&storage, "dm").unwrap(),
                presentation
            );
        }
        eframe::set_value(&mut storage, "dm", &DeformableMirrorPresentation::default());
        let legacy = storage
            .0
            .replace(",measurements:[actuators,rms,clipped,minimum,maximum]", "");
        assert_ne!(legacy, storage.0);
        storage.0 = legacy;
        assert_eq!(
            eframe::get_value::<DeformableMirrorPresentation>(&storage, "dm").unwrap(),
            DeformableMirrorPresentation::default()
        );
    }

    #[test]
    fn generic_preview_rendering_supports_all_content_modes() {
        let context = egui::Context::default();
        let details = crate::view_panel::tests::deformable_mirror_panel("dm").details();
        let mut fixture = DeformableMirrorFixture::new();
        let before = fixture.clone();
        let mut panel = SurfacePanel::new("dm", DeformableMirrorValues::Demanded, false);
        let mut selected = Some(1);
        let mut coarse = false;
        for content in [
            PanelContent::Display,
            PanelContent::Settings,
            PanelContent::Combined,
        ] {
            let output = context.run_test_ui(egui::RawInput::default(), |ui| {
                show_read_only(
                    &mut panel,
                    ui,
                    SurfaceInput {
                        data: SurfaceData::Preview(&mut fixture),
                        selected_actuator: &mut selected,
                        coarse_adjustment: &mut coarse,
                        details: &details,
                    },
                    content,
                );
            });
            for (label, visible) in [
                ("Demanded values", content != PanelContent::Settings),
                ("Colour scale", content != PanelContent::Display),
            ] {
                assert_eq!(
                    output
                        .shapes
                        .iter()
                        .any(|shape| text_position(&shape.shape, label).is_some()),
                    visible,
                    "{content:?}: {label}",
                );
            }
            assert_eq!(fixture.draft, before.draft);
            assert_eq!(fixture.submission, before.submission);
            assert_eq!(fixture.demanded, before.demanded);
            assert_eq!(fixture.engineering_offset, before.engineering_offset);
            assert_eq!(selected, Some(1));
            assert!(!coarse);
        }
    }

    #[test]
    fn presentation_round_trip_preserves_smoothing_role_and_instance_independence() {
        let mut source = SurfacePanel::new("source", DeformableMirrorValues::Demanded, false);
        source.presentation.smooth = true;
        source.presentation.remove_piston = true;
        source.presentation.symmetric_limit = Some(0.2);
        source.presentation.measurements = vec![DeformableMirrorMeasurement::Rms];
        let saved = source.presentation();
        let encoded = serde_yaml_ng::to_string(&saved).unwrap();
        let decoded: DeformableMirrorPresentation = serde_yaml_ng::from_str(&encoded).unwrap();
        for (values, draft) in [
            (DeformableMirrorValues::Demanded, false),
            (DeformableMirrorValues::Applied, false),
            (DeformableMirrorValues::EngineeringOffset, false),
            (DeformableMirrorValues::Residual, false),
            (DeformableMirrorValues::EngineeringOffset, true),
        ] {
            let mut restored = SurfacePanel::new("restored", values, draft);
            let sibling = SurfacePanel::new("sibling", values, draft);
            let sibling_before = sibling.presentation();
            assert!(restored.restore_presentation(&decoded));
            let expected = DeformableMirrorPresentation {
                values,
                ..saved.clone()
            };
            assert_eq!(restored.presentation(), expected);
            assert_eq!(sibling.presentation(), sibling_before);
            assert_eq!(
                restored.value_label(),
                if draft { "Offset" } else { values.label() }
            );
            restored.presentation.smooth = false;
            assert_eq!(source.presentation(), saved);
            assert_eq!(decoded, saved);
            assert_eq!(sibling.presentation(), sibling_before);
        }
    }

    #[test]
    fn generic_draft_rendering_rejects_invalid_data_before_display_state_updates() {
        let context = egui::Context::default();
        let data = live_data();
        let details = crate::view_panel::tests::deformable_mirror_panel("dm").details();
        for (draft, error) in [
            (
                vec![1.0, 2.0],
                "Offset length does not match the declared native command layout",
            ),
            (vec![1.0, f32::NAN, 3.0], "Offset contains nonfinite values"),
        ] {
            for content in [
                PanelContent::Display,
                PanelContent::Settings,
                PanelContent::Combined,
            ] {
                let mut panel =
                    SurfacePanel::new("dm", DeformableMirrorValues::EngineeringOffset, true);
                let before = panel.presentation();
                panel.displayed_readouts = Some([1.0, 2.0, 3.0]);
                let mut selected = Some(1);
                let mut coarse = true;
                let output = context.run_test_ui(egui::RawInput::default(), |ui| {
                    show_read_only(
                        &mut panel,
                        ui,
                        SurfaceInput {
                            data: SurfaceData::Native {
                                data: &data,
                                draft: Some(&draft),
                            },
                            selected_actuator: &mut selected,
                            coarse_adjustment: &mut coarse,
                            details: &details,
                        },
                        content,
                    );
                });
                assert_eq!(
                    output
                        .shapes
                        .iter()
                        .any(|shape| text_position(&shape.shape, error).is_some()),
                    matches!(content, PanelContent::Settings | PanelContent::Combined),
                );
                assert_eq!(selected, None);
                assert!(coarse);
                assert_eq!(panel.displayed_readouts, None);
                assert_eq!(panel.presentation(), before);
                assert_eq!(data.values, [1.0, 2.0, 3.0]);
            }
        }
    }

    #[test]
    fn clipped_measurement_requires_feedback_capability_without_changing_saved_selection() {
        let mut data = live_data();
        let panel = SurfacePanel::new("dm", DeformableMirrorValues::Applied, false);
        let saved = panel.presentation.measurements.clone();
        let capable = |data: &NativeDmData| {
            SurfaceData::Native { data, draft: None }.feedback_declared(&panel)
        };
        assert!(!capable(&data));
        assert!(
            !panel
                .summary_measurements("µm OPD", capable(&data))
                .any(|(measurement, _)| measurement == DeformableMirrorMeasurement::Clipped)
        );
        data.feedback_declared = true;
        assert!(capable(&data));
        assert!(
            panel
                .summary_measurements("µm OPD", capable(&data))
                .any(|(measurement, _)| measurement == DeformableMirrorMeasurement::Clipped)
        );
        assert!(
            !SurfaceData::Native {
                data: &data,
                draft: Some(&[0.0; 3])
            }
            .feedback_declared(&panel)
        );
        assert_eq!(panel.presentation.measurements, saved);
    }

    #[test]
    fn clipped_count_uses_snapshot_feedback_not_marker_hold_or_readout_envelope() {
        let context = egui::Context::default();
        let mut data = live_data();
        let mut panel = SurfacePanel::new("dm", DeformableMirrorValues::Demanded, false);
        panel.presentation.measurements = vec![DeformableMirrorMeasurement::Clipped];
        data.feedback_declared = true;
        data.constraint_feedback_matched = true;
        data.correction_roles_matched = true;
        data.clipping = vec![super::super::fixture::ActuatorClipping::default(); data.values.len()];
        data.clipping[0].side = Some(ClipSide::Upper);
        data.clipping[0].last_sequence = 1;
        panel.clipping.update(0.0, &data.clipping);
        panel.clipping.update(0.1, &data.clipping);
        assert_eq!(data.sample().unwrap().clipped_count(), Some(1));
        let output = frame(&context, &mut panel, &data, PanelContent::Display, vec![]);
        assert!(
            output
                .shapes
                .iter()
                .any(|shape| text_position(&shape.shape, "Clipped").is_some())
        );
        assert!(
            output
                .shapes
                .iter()
                .any(|shape| text_position(&shape.shape, "1").is_some())
        );

        data.clipping[0].side = None;
        panel.clipping.update(0.11, &data.clipping);
        assert!(
            panel.clipping.clip_level() > 0.0,
            "marker still holds the previous clip"
        );
        assert_eq!(data.sample().unwrap().clipped_count(), Some(0));
        let output = frame(&context, &mut panel, &data, PanelContent::Display, vec![]);
        assert!(
            output
                .shapes
                .iter()
                .any(|shape| text_position(&shape.shape, "0").is_some())
        );

        data.clear_feedback();
        assert_eq!(data.sample().unwrap().clipped_count(), None);
        let output = frame(&context, &mut panel, &data, PanelContent::Display, vec![]);
        assert!(
            output
                .shapes
                .iter()
                .any(|shape| text_position(&shape.shape, "—").is_some())
        );
        data.clear();
        assert_eq!(data.clipped_count(), None);
    }

    fn live_data() -> NativeDmData {
        let mut data = NativeDmData::new(super::super::live_data::tests::binding());
        data.update(&super::super::live_data::tests::snapshot(), "dm");
        data
    }

    fn metadata_frame(
        panel: &SurfacePanel,
        data: &SurfaceData<'_>,
        width: f32,
    ) -> egui::FullOutput {
        let context = egui::Context::default();
        context.global_style_mut(|style| style.animation_time = 0.0);
        context.memory_mut(|memory| memory.set_everything_is_visible(true));
        let render = || {
            context.run_test_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(width, 900.0),
                    )),
                    ..Default::default()
                },
                |ui| panel.show_metadata(ui, data),
            )
        };
        let _ = render();
        render()
    }

    #[test]
    fn dm_metadata_preserves_each_native_product_in_label_value_rows() {
        for product in [
            DeformableMirrorValues::Demanded,
            DeformableMirrorValues::Applied,
            DeformableMirrorValues::EngineeringOffset,
            DeformableMirrorValues::Residual,
        ] {
            let mut data = NativeDmData::for_product(
                super::super::live_data::tests::product_binding(product),
                product,
            );
            data.update(
                &super::super::live_data::tests::product_snapshot(product),
                "dm",
            );
            data.header = Some(crate::client::SampleHeader {
                sequence: 1234,
                timestamp_nanoseconds: Some(9876),
                flags: 0,
                offset: 0,
                discontinuity: false,
                corrupted: false,
            });
            let panel = SurfacePanel::new("dm", product, false);
            let surface = SurfaceData::Native {
                data: &data,
                draft: None,
            };
            for width in [320.0, 700.0] {
                let output = metadata_frame(&panel, &surface, width);
                let position = |label| {
                    output
                        .shapes
                        .iter()
                        .find_map(|shape| text_position(&shape.shape, label))
                        .unwrap_or_else(|| panic!("missing metadata: {label}"))
                };
                for (label, value) in [
                    ("Dimensions", "3"),
                    ("Type", "F32Le"),
                    ("Array schema", data.binding.expected_schema.as_str()),
                    ("Sequence", "1234"),
                    ("Timestamp (ns)", "9876"),
                ] {
                    let left = position(label);
                    let right = position(value);
                    assert!(
                        (left.y - right.y).abs() < 1.0 && right.x > left.x,
                        "row {label}: {left:?} {right:?}"
                    );
                }
                for forbidden in [
                    "Preview data",
                    "Device health",
                    "Acquisition sequence",
                    "Product",
                    "Units",
                    "Provenance",
                    "Node name",
                    "Media name",
                    "Readouts",
                    "Squared source units",
                    "Surface model",
                    "Snapshot revision",
                ] {
                    assert!(
                        !output
                            .shapes
                            .iter()
                            .any(|shape| text_position(&shape.shape, forbidden).is_some())
                    );
                }
            }
        }
    }

    #[test]
    fn dm_metadata_does_not_assign_observed_identity_to_drafts_or_missing_samples() {
        let product = DeformableMirrorValues::EngineeringOffset;
        let mut data = NativeDmData::for_product(
            super::super::live_data::tests::product_binding(product),
            product,
        );
        data.update(
            &super::super::live_data::tests::product_snapshot(product),
            "dm",
        );
        data.header = Some(crate::client::SampleHeader {
            sequence: 1234,
            timestamp_nanoseconds: None,
            flags: 0,
            offset: 0,
            discontinuity: false,
            corrupted: false,
        });
        let panel = SurfacePanel::new("dm", DeformableMirrorValues::EngineeringOffset, true);
        let output = metadata_frame(
            &panel,
            &SurfaceData::Native {
                data: &data,
                draft: Some(&[9.0, 8.0, 7.0]),
            },
            700.0,
        );
        for label in ["Observed offset", "Sequence"] {
            assert!(
                output
                    .shapes
                    .iter()
                    .any(|shape| text_position(&shape.shape, label).is_some())
            );
        }
        data.clear();
        let output = metadata_frame(
            &panel,
            &SurfaceData::Native {
                data: &data,
                draft: None,
            },
            700.0,
        );
        assert!(
            output
                .shapes
                .iter()
                .any(|shape| text_position(&shape.shape, "—").is_some())
        );
        for label in [
            "Array schema",
            "Snapshot revision",
            "Sequence",
            "1234",
            "Native rank",
        ] {
            assert!(
                !output
                    .shapes
                    .iter()
                    .any(|shape| text_position(&shape.shape, label).is_some())
            );
        }
    }

    fn frame(
        context: &egui::Context,
        panel: &mut SurfacePanel,
        data: &NativeDmData,
        content: PanelContent,
        events: Vec<egui::Event>,
    ) -> egui::FullOutput {
        frame_at_size(
            context,
            panel,
            data,
            content,
            events,
            egui::vec2(900.0, 1200.0),
        )
    }

    fn frame_at_size(
        context: &egui::Context,
        panel: &mut SurfacePanel,
        data: &NativeDmData,
        content: PanelContent,
        events: Vec<egui::Event>,
        size: egui::Vec2,
    ) -> egui::FullOutput {
        let details = crate::view_panel::tests::deformable_mirror_panel("dm").details();
        context.run_test_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                events,
                ..Default::default()
            },
            |ui| panel.show_native_content(ui, data, &mut None, &mut false, &details, content),
        )
    }

    fn text_position(shape: &egui::Shape, label: &str) -> Option<egui::Pos2> {
        match shape {
            egui::Shape::Text(text) if text.galley.text() == label => {
                Some(text.pos + text.galley.rect.center().to_vec2())
            }
            egui::Shape::Vec(shapes) => shapes.iter().find_map(|shape| text_position(shape, label)),
            _ => None,
        }
    }

    fn click(
        context: &egui::Context,
        panel: &mut SurfacePanel,
        data: &NativeDmData,
        output: &egui::FullOutput,
        label: &str,
    ) -> egui::FullOutput {
        let pos = output
            .shapes
            .iter()
            .find_map(|shape| text_position(&shape.shape, label))
            .unwrap_or_else(|| panic!("Missing existing-panel control: {label}"));
        let _ = frame(
            context,
            panel,
            data,
            PanelContent::Settings,
            vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
        let mut output = frame(
            context,
            panel,
            data,
            PanelContent::Settings,
            vec![egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
        );
        // Popups and collapsing sections paint their settled contents on the
        // following pass, as they do in the normal repaint-driven application.
        output.append(frame(context, panel, data, PanelContent::Settings, vec![]));
        output
    }

    fn canvas_rect(output: &egui::FullOutput) -> egui::Rect {
        fn background(shape: &egui::Shape) -> Option<egui::Rect> {
            match shape {
                egui::Shape::Rect(rect) if rect.corner_radius == egui::CornerRadius::same(4) => {
                    Some(rect.rect)
                }
                egui::Shape::Vec(shapes) => shapes.iter().find_map(background),
                _ => None,
            }
        }
        output
            .shapes
            .iter()
            .find_map(|shape| background(&shape.shape))
            .expect("DM canvas background")
    }

    #[test]
    fn tip_tilt_fit_preserves_piston_and_excludes_invalid_actuators() {
        let mut layout = live_data().surface_layout;
        let template = layout.actuators[0];
        layout.actuators = [
            ([0.0, 0.0], None),
            ([1.0, 0.0], None),
            ([1.0, 1.0], None),
            ([0.0, 1.0], Some(ActuatorHealth::Dead)),
            ([2.0, 1.0], None),
        ]
        .into_iter()
        .enumerate()
        .map(
            |(index, (position, health))| super::super::input::Actuator {
                index,
                position,
                health,
                ..template
            },
        )
        .collect();
        let mut values = [3.0, 6.0, 9.0, -1000.0, f32::NAN];
        assert!(subtract_tip_tilt(&mut values, &layout));
        assert_eq!(values[..4], [6.0, 6.0, 6.0, -1000.0]);
        assert!(values[4].is_nan());
        layout.actuators[2].position = [2.0, 0.0];
        let mut degenerate = [3.0, 6.0, 9.0, -1000.0, f32::NAN];
        assert!(!subtract_tip_tilt(&mut degenerate, &layout));
        assert_eq!(degenerate[..4], [3.0, 6.0, 9.0, -1000.0]);
    }

    #[test]
    fn rms_squared_is_mean_square_of_the_displayed_finite_vector() {
        let [minimum, maximum, rms] = readout_targets(&[1.0, 2.0, 3.0]).unwrap();
        assert_eq!((minimum, maximum), (1.0, 3.0));
        assert!((rms * rms - 14.0 / 3.0).abs() < 1.0e-12);
        let displayed = remove_piston(&[1.0, 2.0, 3.0]);
        let rms = readout_targets(&displayed).unwrap()[2];
        assert!((rms * rms - 2.0 / 3.0).abs() < 1.0e-12);
        assert_eq!(readout_targets(&[f32::NAN]), None);
        assert_eq!(readout_targets(&[2.0, f32::NAN]), Some([2.0, 2.0, 2.0]));
        let rms = readout_targets(&[f32::MAX, -f32::MAX]).unwrap()[2];
        assert!(rms.is_finite() && (rms * rms).is_finite());
    }

    #[test]
    fn dm_canvas_stays_fixed_across_owner_feedback_states() {
        for width in [250.0, 368.0, 480.0, 735.0, 1100.0] {
            let context = egui::Context::default();
            let mut data = live_data();
            let mut panel = SurfacePanel::new("dm", DeformableMirrorValues::Demanded, false);
            let size = egui::vec2(width, 900.0);
            let unmatched = frame_at_size(
                &context,
                &mut panel,
                &data,
                PanelContent::Display,
                vec![],
                size,
            );
            let expected = canvas_rect(&unmatched);
            data.correction_roles_matched = true;
            data.constraint_feedback_matched = true;
            data.feedback_declared = true;
            data.clipping = vec![
                super::super::fixture::ActuatorClipping {
                    side: None,
                    last_sequence: 0
                };
                data.values.len()
            ];
            for clipped in [false, true] {
                data.clipping[0].side = clipped.then_some(ClipSide::Upper);
                let matched = frame_at_size(
                    &context,
                    &mut panel,
                    &data,
                    PanelContent::Display,
                    vec![],
                    size,
                );
                assert_eq!(
                    canvas_rect(&matched),
                    expected,
                    "feedback changed canvas at width {width}"
                );
            }
            data.constraint_feedback_matched = false;
            data.correction_roles_matched = false;
            let missing_again = frame_at_size(
                &context,
                &mut panel,
                &data,
                PanelContent::Display,
                vec![],
                size,
            );
            assert_eq!(canvas_rect(&missing_again), expected);
            data.clear();
            let absent = frame_at_size(
                &context,
                &mut panel,
                &data,
                PanelContent::Display,
                vec![],
                size,
            );
            assert_eq!(canvas_rect(&absent), expected, "sample loss changed canvas");
            assert!(absent.shapes.iter().any(|shape| {
                text_position(&shape.shape, crate::view_panel::AWAITING_DATA).is_some()
            }));
            let recovered = frame_at_size(
                &context,
                &mut panel,
                &live_data(),
                PanelContent::Display,
                vec![],
                size,
            );
            assert_eq!(
                canvas_rect(&recovered),
                expected,
                "sample recovery changed canvas"
            );
        }
    }

    #[test]
    fn each_native_dm_product_uses_one_shared_awaiting_data_label() {
        fn count_text(shape: &egui::Shape, label: &str) -> usize {
            match shape {
                egui::Shape::Text(text) => usize::from(text.galley.text() == label),
                egui::Shape::Vec(shapes) => {
                    shapes.iter().map(|shape| count_text(shape, label)).sum()
                }
                _ => 0,
            }
        }

        for product in [
            DeformableMirrorValues::Demanded,
            DeformableMirrorValues::Applied,
            DeformableMirrorValues::EngineeringOffset,
            DeformableMirrorValues::Residual,
        ] {
            let data = NativeDmData::for_product(
                super::super::live_data::tests::product_binding(product),
                product,
            );
            let mut panel = SurfacePanel::new("dm", product, false);
            let output = frame(
                &egui::Context::default(),
                &mut panel,
                &data,
                PanelContent::Display,
                vec![],
            );
            let count: usize = output
                .shapes
                .iter()
                .map(|shape| count_text(&shape.shape, DATA_UNAVAILABLE))
                .sum();
            assert_eq!(count, 1, "{product:?}");
            assert!(
                !output
                    .shapes
                    .iter()
                    .any(|shape| { text_position(&shape.shape, "Waiting for sample").is_some() })
            );
        }
    }

    #[test]
    fn dm_canvas_follows_width_and_height_and_keeps_readouts_visible() {
        let context = egui::Context::default();
        let data = live_data();
        let mut panel = SurfacePanel::new("dm", DeformableMirrorValues::Demanded, false);
        let render = |panel: &mut SurfacePanel, size| {
            frame_at_size(&context, panel, &data, PanelContent::Display, vec![], size)
        };
        let small = render(&mut panel, egui::vec2(900.0, 900.0));
        let wide = render(&mut panel, egui::vec2(1500.0, 900.0));
        let tall = render(&mut panel, egui::vec2(1500.0, 1300.0));
        let extra_wide = render(&mut panel, egui::vec2(1800.0, 900.0));
        // A wider workspace can become height-limited; retain the map's aspect
        // instead of stretching its dark background to the whole tile.
        assert!(canvas_rect(&wide).width() >= canvas_rect(&small).width());
        let aspect = super::super::render::map_bounds(&data.surface_layout).aspect_ratio();
        for output in [&small, &wide, &tall] {
            assert!((canvas_rect(output).aspect_ratio() - aspect).abs() < 1e-5);
        }
        assert!(canvas_rect(&tall).height() > canvas_rect(&wide).height());
        assert!(canvas_rect(&tall).width() > 980.0);
        assert!(canvas_rect(&tall).height() > 610.0);
        for (output, size, beside) in [
            (&small, egui::vec2(900.0, 900.0), false),
            (&extra_wide, egui::vec2(1800.0, 900.0), true),
            (&wide, egui::vec2(1500.0, 900.0), true),
            (&tall, egui::vec2(1500.0, 1300.0), false),
        ] {
            let label = |name| {
                output
                    .shapes
                    .iter()
                    .find_map(|shape| text_position(&shape.shape, name))
            };
            let readout = label("Minimum").expect("DM statistics");
            let canvas = canvas_rect(output);
            assert!(readout.y > canvas.bottom() || readout.x > canvas.right());
            assert!(readout.x < size.x && readout.y < size.y - 20.0);
            if beside {
                assert!(
                    readout.x > canvas.right() && readout.y < canvas.bottom(),
                    "{size:?} {readout:?} {canvas:?}"
                );
                let range = label("Range").expect("one shared minimum and maximum bar");
                assert!(range.x > canvas.right() && range.x < readout.x);
                assert!(label("Min").is_none() && label("Max").is_none());
            }
        }
    }

    #[test]
    fn narrow_dm_summary_stays_visible_for_both_displays() {
        let data = live_data();
        for smooth in [false, true] {
            for width in [250.0, 368.0, 480.0, 735.0] {
                let context = egui::Context::default();
                let mut panel = SurfacePanel::new("dm", DeformableMirrorValues::Demanded, false);
                panel.presentation.smooth = smooth;
                let output = frame_at_size(
                    &context,
                    &mut panel,
                    &data,
                    PanelContent::Display,
                    vec![],
                    egui::vec2(width, 700.0),
                );
                let footer = output
                    .shapes
                    .iter()
                    .find_map(|shape| text_position(&shape.shape, "RMS"))
                    .expect("DM statistics footer");
                assert!(
                    footer.y > canvas_rect(&output).bottom() && footer.y < 680.0,
                    "clipped summary at width {width}: {footer:?}"
                );
                assert!(canvas_rect(&output).right() <= width);
            }
        }
    }

    #[test]
    fn dm_help_contains_complete_key_and_display_specific_controls() {
        for smooth in [false, true] {
            let context = egui::Context::default();
            let mut panel = SurfacePanel::new("dm", DeformableMirrorValues::Demanded, false);
            panel.presentation.smooth = smooth;
            let output = context.run_test_ui(egui::RawInput::default(), |ui| panel.show_help(ui));
            for label in [
                "Actuator values",
                "Select actuator",
                "Directly controlled",
                "Extrapolated",
                "No correction",
                "Unavailable",
                "Healthy",
                "Degraded",
                "Dead",
                "Unknown",
                "Clipping",
            ] {
                assert!(
                    output
                        .shapes
                        .iter()
                        .any(|shape| text_position(&shape.shape, label).is_some()),
                    "help missing {label}"
                );
            }
            let has_rotate = output
                .shapes
                .iter()
                .any(|shape| text_position(&shape.shape, "Rotate").is_some());
            assert!(!has_rotate);
        }
    }

    #[test]
    fn live_dm_footer_omits_role_health_and_clipping_text() {
        let context = egui::Context::default();
        let data = live_data();
        let mut panel = SurfacePanel::new("dm", DeformableMirrorValues::Demanded, false);
        let output = frame(&context, &mut panel, &data, PanelContent::Display, vec![]);
        for label in ["Roles", "Health —", "Clipping: —"] {
            assert!(
                !output
                    .shapes
                    .iter()
                    .any(|shape| text_position(&shape.shape, label).is_some()),
                "unexpected live footer: {label}"
            );
        }
        for label in [
            "Healthy",
            "Directly controlled",
            "Device health:",
            "Correction role:",
        ] {
            assert!(
                !output
                    .shapes
                    .iter()
                    .any(|shape| text_position(&shape.shape, label).is_some()),
                "live values cannot establish {label}"
            );
        }
    }

    #[test]
    fn mirror_range_hover_keeps_stable_rows_and_ignores_map_limits() {
        let ctx = egui::Context::default();
        ctx.global_style_mut(|style| style.interaction.tooltip_delay = 0.0);
        let mut fixture = DeformableMirrorFixture::new();
        let values = fixture.demanded.clone();
        let data = SurfaceData::Preview(&mut fixture);
        let mut panel = SurfacePanel::new("dm", DeformableMirrorValues::Demanded, false);
        use DeformableMirrorMeasurement::{Maximum, Minimum};
        panel.presentation.measurements = vec![Minimum, Maximum];
        let unit = panel.display_unit(&data, &values);
        let extent = unit.to_display(data.mirror_limit().unwrap().into());
        let expected = format!("Bar range  ±{}", crate::array_display::format_level(extent));
        let mut widths = Vec::new();
        for x in [0.0, 0.000001, 0.13, 0.0] {
            panel.displayed_readouts = Some([-x, x, x]);
            let draw = || {
                ctx.run_test_ui(
                    egui::RawInput {
                        events: vec![egui::Event::PointerMoved(egui::pos2(32., 43.))],
                        ..Default::default()
                    },
                    |ui| {
                        panel.show_surface_summary(
                            ui,
                            &values,
                            unit,
                            &data,
                            Some(extent * 0.25),
                            None,
                        )
                    },
                )
            };
            draw();
            draw();
            let out = draw();
            let rows = out
                .shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    egui::Shape::Text(t) => Some(&t.galley),
                    _ => None,
                })
                .collect::<Vec<_>>();
            assert!(
                rows.iter().any(|row| row.text() == expected),
                "{:?}",
                rows.iter().map(|r| r.text()).collect::<Vec<_>>()
            );
            for prefix in ["Minimum  ", "Maximum  "] {
                let line = rows
                    .iter()
                    .find(|row| row.text().starts_with(prefix))
                    .unwrap();
                assert_eq!(line.rows.len(), 1);
                widths.push(line.size().x);
            }
        }
        assert!(widths.iter().all(|w| *w == widths[0]));
    }

    #[test]
    fn preview_and_native_summaries_have_no_usage_or_status_footer() {
        let context = egui::Context::default();
        let mut fixture = DeformableMirrorFixture::new();
        let values = fixture.demanded.clone();
        let data = SurfaceData::Preview(&mut fixture);
        let panel = SurfacePanel::new("dm", DeformableMirrorValues::Demanded, false);
        let preview = context.run_test_ui(egui::RawInput::default(), |ui| {
            let unit = panel.display_unit(&data, &values);
            panel.show_surface_summary(ui, &values, unit, &data, Some(1.0), None);
        });
        let native = live_data();
        let mut panel = SurfacePanel::new("dm", DeformableMirrorValues::Demanded, false);
        let output = frame(&context, &mut panel, &native, PanelContent::Display, vec![]);
        for output in [preview, output] {
            for label in [
                "Actuator range use",
                "Requested actuator range use",
                "Roles",
                "Health —",
                "Clipping: —",
                "Correction role:",
                "Device health:",
            ] {
                assert!(
                    !output
                        .shapes
                        .iter()
                        .any(|shape| text_position(&shape.shape, label).is_some())
                );
            }
        }
    }

    #[test]
    fn colour_range_uses_configured_mirror_extent_and_retains_custom_values() {
        for (lower, upper, units, custom, expected_label) in [
            (-1.8_f32, 1.2_f32, "V", 0.7_f32, "±1.8 V"),
            (-2e-9, 3e-9, "m OPD", 7e-9, "±3 nm OPD"),
        ] {
            let context = egui::Context::default();
            context.global_style_mut(|style| style.animation_time = 0.0);
            let mut data = live_data();
            data.binding.units = units.into();
            data.binding.limiter = Some(
                crate::operator_view::NativeDeformableMirrorLimiter::Amplitude {
                    lower: vec![lower; data.values.len()],
                    upper: vec![upper; data.values.len()],
                },
            );
            let original_values = data.values.clone();
            let mut panel = SurfacePanel::new("dm", DeformableMirrorValues::Demanded, false);
            let mut presentation = panel.presentation();
            presentation.symmetric_limit = Some(custom);
            panel.restore_presentation(&presentation);
            let output = frame(&context, &mut panel, &data, PanelContent::Settings, vec![]);
            let output = click(&context, &mut panel, &data, &output, "Colour scale");
            let output = click(&context, &mut panel, &data, &output, "Custom");
            let output = click(&context, &mut panel, &data, &output, "Mirror limits");
            let extent = lower.abs().max(upper.abs());
            assert_eq!(panel.presentation.symmetric_limit, Some(extent));
            assert!(panel.presentation.use_mirror_limits);
            assert!(
                output
                    .shapes
                    .iter()
                    .any(|shape| text_position(&shape.shape, expected_label).is_some())
            );
            let output = click(&context, &mut panel, &data, &output, "Mirror limits");
            let output = click(&context, &mut panel, &data, &output, "Auto");
            assert_eq!(panel.presentation.symmetric_limit, None);
            assert!(!panel.presentation.use_mirror_limits);
            let output = click(&context, &mut panel, &data, &output, "Auto");
            let _ = click(&context, &mut panel, &data, &output, "Custom");
            assert_eq!(panel.presentation.symmetric_limit, Some(custom));
            assert!(!panel.presentation.use_mirror_limits);
            assert_eq!(data.values, original_values);
        }
    }

    #[test]
    fn mirror_range_tracks_metadata_with_settings_hidden() {
        let context = egui::Context::default();
        let mut data = live_data();
        data.binding.limiter = Some(
            crate::operator_view::NativeDeformableMirrorLimiter::Amplitude {
                lower: vec![-1.0; data.values.len()],
                upper: vec![2.0; data.values.len()],
            },
        );
        let mut panel = SurfacePanel::new("dm", DeformableMirrorValues::Demanded, false);
        panel.colour_range = Some(ColourRange::MirrorLimits);
        panel.presentation.symmetric_limit = Some(0.4);
        let _ = frame(&context, &mut panel, &data, PanelContent::Display, vec![]);
        assert_eq!(panel.presentation.symmetric_limit, Some(2.0));
        data.binding.limiter = None;
        let _ = frame(&context, &mut panel, &data, PanelContent::Display, vec![]);
        assert_eq!(panel.presentation.symmetric_limit, None);
    }

    #[test]
    fn mirror_range_survives_panel_replacement_and_uses_new_owner_limits() {
        let mut original = SurfacePanel::new("dm", DeformableMirrorValues::Demanded, false);
        original.presentation.symmetric_limit = Some(0.4);
        original.presentation.use_mirror_limits = true;
        let encoded = serde_json::to_string(&original.presentation()).unwrap();
        let saved: DeformableMirrorPresentation = serde_json::from_str(&encoded).unwrap();
        let mut replacement = SurfacePanel::new("dm", DeformableMirrorValues::Demanded, false);
        replacement.restore_presentation(&saved);
        let mut data = live_data();
        data.binding.limiter = Some(
            crate::operator_view::NativeDeformableMirrorLimiter::Amplitude {
                lower: vec![-2.0; data.values.len()],
                upper: vec![3.0; data.values.len()],
            },
        );
        let context = egui::Context::default();
        let _ = frame(
            &context,
            &mut replacement,
            &data,
            PanelContent::Display,
            vec![],
        );
        assert_eq!(replacement.presentation.symmetric_limit, Some(3.0));
        assert!(replacement.presentation.use_mirror_limits);

        // Existing saved records retain their numerical Custom display range.
        let mut legacy: serde_json::Value = serde_json::from_str(&encoded).unwrap();
        legacy.as_object_mut().unwrap().remove("use_mirror_limits");
        let saved: DeformableMirrorPresentation = serde_json::from_value(legacy).unwrap();
        replacement.restore_presentation(&saved);
        let _ = frame(
            &context,
            &mut replacement,
            &data,
            PanelContent::Display,
            vec![],
        );
        assert_eq!(replacement.presentation.symmetric_limit, Some(0.4));
        assert!(!replacement.presentation.use_mirror_limits);
    }

    #[test]
    fn missing_mirror_limits_offer_auto_and_custom_from_observed_native_values() {
        let context = egui::Context::default();
        context.global_style_mut(|style| style.animation_time = 0.0);
        let mut data = live_data();
        data.binding.limiter = None;
        data.binding.units = "m OPD".into();
        data.values = vec![-2e-9, 3e-9, f32::NAN];
        let mut panel = SurfacePanel::new("dm", DeformableMirrorValues::Demanded, false);
        let output = frame(&context, &mut panel, &data, PanelContent::Settings, vec![]);
        let output = click(&context, &mut panel, &data, &output, "Colour scale");
        let output = click(&context, &mut panel, &data, &output, "Auto");
        assert!(
            !output
                .shapes
                .iter()
                .any(|shape| text_position(&shape.shape, "Mirror limits").is_some())
        );
        let _ = click(&context, &mut panel, &data, &output, "Custom");
        assert_eq!(panel.presentation.symmetric_limit, Some(3e-9));
    }

    #[test]
    fn existing_dm_display_controls_and_export_work_on_live_values() {
        let context = egui::Context::default();
        crate::export::set_available(&context);
        context.global_style_mut(|style| style.animation_time = 0.0);
        let data = live_data();
        let mut panel = SurfacePanel::new("dm", DeformableMirrorValues::Demanded, false);
        let output = frame(&context, &mut panel, &data, PanelContent::Settings, vec![]);
        let output = click(&context, &mut panel, &data, &output, "Correction roles");
        assert!(panel.presentation.show_correction_roles);
        let output = click(&context, &mut panel, &data, &output, "Remove piston");
        assert!(panel.presentation.remove_piston);
        let output = click(&context, &mut panel, &data, &output, "Smooth");
        assert!(panel.presentation.smooth);
        for removed in [
            "Surface height",
            "Rotation",
            "Constrain edge",
            "Actuator overlay",
        ] {
            assert!(
                !output
                    .shapes
                    .iter()
                    .any(|shape| text_position(&shape.shape, removed).is_some())
            );
        }
        let output = click(&context, &mut panel, &data, &output, "Colour scale");
        let output = click(&context, &mut panel, &data, &output, "Auto");
        let output = click(&context, &mut panel, &data, &output, "Custom");
        assert_eq!(panel.presentation.symmetric_limit, Some(1.0));
        let output = click(&context, &mut panel, &data, &output, "Export");
        let output = click(
            &context,
            &mut panel,
            &data,
            &output,
            "Copy displayed values",
        );
        assert!(output.platform_output.commands.iter().any(|command| matches!(command, egui::OutputCommand::CopyText(text) if text == &values_as_csv(&[-1.0, 0.0, 1.0]))));
        assert_eq!(data.values, [1.0, 2.0, 3.0]);
        let _ = click(&context, &mut panel, &data, &output, "Export FITS…");
        let pending = crate::export::take(&context).expect("deliberate export captures sample");
        let values: Vec<_> = pending
            .request
            .array
            .bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|value| f32::from_le_bytes(*value))
            .collect();
        assert_eq!(values, [1.0, 2.0, 3.0]);
        assert_eq!(
            pending
                .request
                .dm
                .as_ref()
                .unwrap()
                .displayed_values
                .as_deref(),
            Some(&[-1.0, 0.0, 1.0][..])
        );
        assert!(pending.request.dm.as_ref().unwrap().piston_removed);
        assert_eq!(pending.request.properties["product"], "Demanded");
        assert!(crate::fits_export::encode_fits(&pending.request).is_ok());
        assert!(crate::export::take(&context).is_none());
    }

    #[test]
    fn unavailable_clipboard_does_not_emit_copy_actions() {
        let context = egui::Context::default();
        context.global_style_mut(|style| style.animation_time = 0.0);
        crate::clipboard::set_available(&context, false);
        let data = live_data();
        let mut panel = SurfacePanel::new("dm", DeformableMirrorValues::Demanded, false);
        let output = frame(&context, &mut panel, &data, PanelContent::Settings, vec![]);
        let output = click(&context, &mut panel, &data, &output, "Export");
        let output = click(
            &context,
            &mut panel,
            &data,
            &output,
            "Copy displayed values",
        );
        assert!(
            !output
                .platform_output
                .commands
                .iter()
                .any(|command| matches!(command, egui::OutputCommand::CopyText(_)))
        );
    }

    #[test]
    fn applied_and_offset_use_existing_renderer_statistics_and_export_with_product_labels() {
        for (product, label) in [
            (DeformableMirrorValues::Applied, "RMS"),
            (DeformableMirrorValues::EngineeringOffset, "RMS"),
            (DeformableMirrorValues::Residual, "RMS"),
        ] {
            let context = egui::Context::default();
            crate::export::set_available(&context);
            context.global_style_mut(|style| style.animation_time = 0.0);
            let mut data = NativeDmData::for_product(
                super::super::live_data::tests::product_binding(product),
                product,
            );
            data.update(
                &super::super::live_data::tests::product_snapshot(product),
                "dm",
            );
            let mut panel = SurfacePanel::new("dm", product, false);
            let output = frame(&context, &mut panel, &data, PanelContent::Display, vec![]);
            for forbidden in [
                "Actuator range use",
                "Requested actuator range use",
                "Roles",
                "Health —",
                "Clipping: —",
            ] {
                assert!(
                    !output
                        .shapes
                        .iter()
                        .any(|shape| text_position(&shape.shape, forbidden).is_some()),
                    "{product:?} summary contains removed footer {forbidden}"
                );
            }
            assert!(
                output
                    .shapes
                    .iter()
                    .any(|shape| text_position(&shape.shape, label).is_some())
            );
            assert!(output.shapes.iter().any(|shape| {
                text_position(
                    &shape.shape,
                    &format!("{} values (µm OPD)", product.label()),
                )
                .is_some()
            }));
            assert!(
                !output
                    .shapes
                    .iter()
                    .any(|shape| text_position(&shape.shape, "Demanded power").is_some())
            );
            let output = frame(&context, &mut panel, &data, PanelContent::Settings, vec![]);
            let output = click(&context, &mut panel, &data, &output, "Remove piston");
            let output = click(&context, &mut panel, &data, &output, "Export");
            let output = click(
                &context,
                &mut panel,
                &data,
                &output,
                "Copy displayed values",
            );
            assert!(output.platform_output.commands.iter().any(|command| matches!(command, egui::OutputCommand::CopyText(text) if text == &values_as_csv(&[-1.0, 0.0, 1.0]))));
            assert_eq!(data.values, [1.0, 2.0, 3.0]);
            let _ = click(&context, &mut panel, &data, &output, "Export FITS…");
            let export = crate::export::take(&context).unwrap();
            assert_eq!(export.request.properties["product"], product.label());
            assert_eq!(
                &export.request.array.bytes[..],
                &data.current_sample.as_ref().unwrap().bytes[..]
            );
            assert!(crate::fits_export::encode_fits(&export.request).is_ok());
        }
    }

    fn draft_frame(
        context: &egui::Context,
        panel: &mut SurfacePanel,
        data: &NativeDmData,
        draft: &[f32],
        content: PanelContent,
        events: Vec<egui::Event>,
    ) -> egui::FullOutput {
        let details = crate::view_panel::tests::deformable_mirror_panel("dm").details();
        context.run_test_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(900.0, 1200.0),
                )),
                events,
                ..Default::default()
            },
            |ui| {
                panel.show_native_draft_content(
                    ui, data, draft, &mut None, &mut false, &details, content,
                )
            },
        )
    }

    #[test]
    fn shape_control_canvas_stays_fixed_when_offset_data_arrives_or_disappears() {
        let context = egui::Context::default();
        let mut panel = SurfacePanel::new("shape", DeformableMirrorValues::EngineeringOffset, true);
        let mut data = live_data();
        data.clear();
        let empty = frame(&context, &mut panel, &data, PanelContent::Display, vec![]);
        let expected = canvas_rect(&empty);
        let values = [0.0; 3];
        let available = draft_frame(
            &context,
            &mut panel,
            &live_data(),
            &values,
            PanelContent::Display,
            vec![],
        );
        assert_eq!(canvas_rect(&available), expected);
        let absent = frame(&context, &mut panel, &data, PanelContent::Display, vec![]);
        assert_eq!(canvas_rect(&absent), expected);
    }

    fn click_draft(
        context: &egui::Context,
        panel: &mut SurfacePanel,
        data: &NativeDmData,
        draft: &[f32],
        output: &egui::FullOutput,
        label: &str,
    ) -> egui::FullOutput {
        let pos = output
            .shapes
            .iter()
            .find_map(|shape| text_position(&shape.shape, label))
            .unwrap_or_else(|| panic!("Missing draft control: {label}"));
        let _ = draft_frame(
            context,
            panel,
            data,
            draft,
            PanelContent::Settings,
            vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
        let mut output = draft_frame(
            context,
            panel,
            data,
            draft,
            PanelContent::Settings,
            vec![egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
        );
        output.append(draft_frame(
            context,
            panel,
            data,
            draft,
            PanelContent::Settings,
            vec![],
        ));
        output
    }

    #[test]
    fn native_draft_reuses_owner_layout_and_display_export_without_replacing_observed_values() {
        let context = egui::Context::default();
        context.global_style_mut(|style| style.animation_time = 0.0);
        let data = live_data();
        let before_status = data.status();
        let before_source = data.source();
        let draft = [10.0, 20.0, 30.0];
        // Label follows the borrowed draft even on a non-draft panel.
        let mut panel = SurfacePanel::new("dm", DeformableMirrorValues::EngineeringOffset, false);
        let output = draft_frame(
            &context,
            &mut panel,
            &data,
            &draft,
            PanelContent::Display,
            vec![],
        );
        assert!(canvas_rect(&output).width() > 0.0);
        for label in ["Offset values (µm OPD)", "RMS"] {
            assert!(
                output
                    .shapes
                    .iter()
                    .any(|shape| text_position(&shape.shape, label).is_some()),
                "missing {label}"
            );
        }
        for label in [
            "Demanded power",
            "Offset sum of squares",
            "Applied sum of squares",
        ] {
            assert!(
                !output
                    .shapes
                    .iter()
                    .any(|shape| text_position(&shape.shape, label).is_some())
            );
        }
        let output = draft_frame(
            &context,
            &mut panel,
            &data,
            &draft,
            PanelContent::Settings,
            vec![],
        );
        let output = click_draft(
            &context,
            &mut panel,
            &data,
            &draft,
            &output,
            "Remove piston",
        );
        let output = click_draft(&context, &mut panel, &data, &draft, &output, "Export");
        let output = click_draft(
            &context,
            &mut panel,
            &data,
            &draft,
            &output,
            "Copy displayed values",
        );
        assert!(output.platform_output.commands.iter().any(|command| matches!(command, egui::OutputCommand::CopyText(text) if text == &values_as_csv(&[-10.0, 0.0, 10.0]))));
        let output = click_draft(
            &context,
            &mut panel,
            &data,
            &draft,
            &output,
            "Copy offset values",
        );
        assert!(output.platform_output.commands.iter().any(|command| matches!(command, egui::OutputCommand::CopyText(text) if text == &values_as_csv(&draft))));
        assert!(
            output.shapes.iter().all(|shape| match &shape.shape {
                egui::Shape::Text(text) => !text.galley.text().to_lowercase().contains("draft"),
                _ => true,
            }),
            "shape settings and export labels use Offset"
        );
        assert_eq!(data.values, [1.0, 2.0, 3.0]);
        assert_eq!(data.source(), before_source);
        assert_eq!(data.status(), before_status);
    }

    #[test]
    fn native_draft_rejects_shape_and_nonfinite_values_and_does_not_require_observed_adoption() {
        let context = egui::Context::default();
        let mut data = live_data();
        let mut panel = SurfacePanel::new("dm", DeformableMirrorValues::EngineeringOffset, true);
        for (draft, error) in [
            (
                vec![1.0, 2.0],
                "Offset length does not match the declared native command layout",
            ),
            (vec![1.0, f32::NAN, 3.0], "Offset contains nonfinite values"),
            (
                vec![1.0, f32::INFINITY, 3.0],
                "Offset contains nonfinite values",
            ),
        ] {
            let output = draft_frame(
                &context,
                &mut panel,
                &data,
                &draft,
                PanelContent::Settings,
                vec![],
            );
            assert!(
                output
                    .shapes
                    .iter()
                    .any(|shape| text_position(&shape.shape, error).is_some())
            );
            assert_eq!(data.values, [1.0, 2.0, 3.0]);
        }
        data.clear();
        let output = draft_frame(
            &context,
            &mut panel,
            &data,
            &[4.0, 5.0, 6.0],
            PanelContent::Display,
            vec![],
        );
        assert!(canvas_rect(&output).width() > 0.0);
        assert!(!data.has_sample());
        assert!(data.values.is_empty());
        assert!(
            output
                .shapes
                .iter()
                .any(|shape| { text_position(&shape.shape, "Offset values (µm OPD)").is_some() })
        );
    }
}
