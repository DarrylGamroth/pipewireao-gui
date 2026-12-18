//! Independent deformable-mirror value and shape-control fixture panels.

mod clipping;
mod control_panel;
mod editor;
mod fixture;
pub(in crate::view_panel) mod input;
mod live_data;
mod native_feedback;
mod observation;
pub(in crate::view_panel) mod render;
mod surface_panel;
pub(super) struct SurfaceCopy(Box<surface_panel::SurfacePanel>);
impl SurfaceCopy {
    pub(super) fn values(&self) -> DeformableMirrorValues {
        self.0.presentation.values
    }
    pub(super) fn presentation(&self) -> DeformableMirrorPresentation {
        self.0.presentation()
    }
}

use egui;
use serde::{Deserialize, Serialize};
use std::borrow::Cow;

use crate::panel::{Panel, PanelPresentation};
use crate::units::DisplayUnit;
use fixture::DeformableMirrorFixture;

use super::{PanelContent, finite_panel_extent};

pub use fixture::ClipSide;
pub use input::ActuatorCorrectionRole;

pub const OBSERVED_OFFSET_LABEL: &str = "Observed offset";

/// Independently observed deformable-mirror product.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DeformableMirrorValues {
    Demanded,
    Applied,
    EngineeringOffset,
    Residual,
}

impl DeformableMirrorValues {
    pub const ALL: [Self; 4] = [
        Self::Demanded,
        Self::Applied,
        Self::EngineeringOffset,
        Self::Residual,
    ];

    pub(super) fn binding(self) -> crate::client::ViewBinding {
        match self {
            Self::Demanded => crate::client::ViewBinding::Demanded,
            Self::Applied => crate::client::ViewBinding::Applied,
            Self::EngineeringOffset => crate::client::ViewBinding::EngineeringOffset,
            Self::Residual => crate::client::ViewBinding::Residual,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Demanded => "Demanded",
            Self::Applied => "Applied",
            Self::EngineeringOffset => "Offset",
            Self::Residual => "Residual",
        }
    }
}

/// Borrowed owner values in the declared actuator command order.
pub struct DeformableMirrorSample<'a> {
    pub layout: &'a crate::actuator_layout::ActuatorLayout,
    pub values: &'a [f32],
    pub units: &'a str,
    data: &'a live_data::NativeDmData,
    clipping_levels: &'a [f32],
}

/// Published feedback matched to one demanded actuator value.
pub struct ActuatorFeedback {
    pub correction_role: Option<ActuatorCorrectionRole>,
    pub clipping: Option<ClipSide>,
}

impl<'a> DeformableMirrorSample<'a> {
    /// Metadata from the observed frame, including when the displayed values are a draft.
    pub fn metadata_rows(&self) -> Vec<(&'static str, String)> {
        self.data
            .metadata(&self.data.values.len().to_string())
            .rows()
    }

    /// Minimum, maximum, and RMS of the observed values in their native units.
    pub fn measurements(&self) -> Option<[f64; 3]> {
        surface_panel::readout_targets(self.values)
    }

    /// Minimum, maximum and RMS persistence uses the live sample identity and the mirror's amplitude limit when available.
    pub fn meter_levels(
        &self,
        meter: &mut super::MirrorMeters,
        time: f64,
        presentation: &DeformableMirrorPresentation,
        values: [f64; 3],
        limit: f32,
    ) -> Option<[super::MeterLevel; 2]> {
        let scope = egui::Id::unique((
            self.data.source(),
            presentation.values,
            presentation.remove_piston,
            presentation.remove_tip_tilt,
        ));
        let revision = egui::Id::unique(self.data.sample_revision()?);
        let [minimum, maximum, rms] = meter.update(time, scope, revision, values)?;
        let limit = f64::from(self.data.mirror_limit().unwrap_or(limit));
        Some([
            super::MeterLevel::range(minimum, maximum, limit)?,
            super::MeterLevel::new(rms, limit)?,
        ])
    }

    /// Count in the matched observed snapshot, independent of marker hold and fade.
    pub fn clipped_count(&self) -> Option<usize> {
        self.data.clipped_count()
    }

    /// Symmetric colour scale in the sample's units, using published limits when available.
    pub fn symmetric_limit(&self) -> f32 {
        self.data
            .mirror_limit()
            .unwrap_or_else(|| render::automatic_symmetric_limit(self.values))
    }

    pub fn display_limit(&self, presentation: &DeformableMirrorPresentation) -> f32 {
        let mirror_limit = presentation
            .use_mirror_limits
            .then(|| self.data.mirror_limit())
            .flatten();
        presentation.display_limit(mirror_limit, self.values)
    }

    /// Display unit chosen for the current values and colour range.
    pub fn display_unit(&self, presentation: &DeformableMirrorPresentation) -> DisplayUnit<'a> {
        presentation.display_unit(self.units, self.data.mirror_limit(), self.values)
    }

    /// Transform the displayed vector and report whether a tip/tilt fit succeeded.
    pub fn displayed_values(
        &self,
        presentation: &DeformableMirrorPresentation,
    ) -> (Cow<'a, [f32]>, bool) {
        surface_panel::transform_values(self.values.into(), &self.data.surface_layout, presentation)
    }

    /// Whether the demanded product declares correction roles and constraint feedback.
    pub fn feedback_declared(&self) -> bool {
        self.data.feedback_declared
    }

    /// Current intensity of the clipping marker, including attack, hold and fade.
    pub fn clipping_level(&self, index: usize) -> f32 {
        self.clipping_levels.get(index).copied().unwrap_or(0.0)
    }

    /// Correction role and current clipping of one actuator from the same owner frame.
    pub fn feedback(&self, index: usize) -> Option<ActuatorFeedback> {
        if self.data.correction_roles_matched && self.data.constraint_feedback_matched {
            Some(ActuatorFeedback {
                correction_role: self
                    .data
                    .surface_layout
                    .actuators
                    .get(index)?
                    .correction_role,
                clipping: self.data.clipping.get(index)?.side,
            })
        } else {
            None
        }
    }
}

/// Existing deformable-mirror summary measurements available in each panel.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DeformableMirrorMeasurement {
    /// Number of displayed actuator values.
    Actuators,
    /// Root mean square of displayed actuator values.
    Rms,
    /// Actuators clipped in the matched observed constraint-feedback snapshot.
    Clipped,
    /// Minimum displayed actuator value.
    Minimum,
    /// Maximum displayed actuator value.
    Maximum,
    /// Square of the displayed RMS readout.
    RmsSquared,
}

impl DeformableMirrorMeasurement {
    const OPTIONS: [(Self, &'static str, &'static str); 6] = [
        (
            Self::Actuators,
            "Actuators",
            "Number of actuator values in the displayed vector.",
        ),
        (
            Self::Rms,
            "RMS",
            "RMS of displayed actuator values, using the existing display envelope.",
        ),
        (
            Self::Clipped,
            "Clipped",
            "Currently clipped actuators in the matched observed feedback snapshot; excludes marker hold and fade. Unavailable feedback is shown as —.",
        ),
        (
            Self::Minimum,
            "Minimum",
            "Minimum displayed actuator value, using the existing display envelope.",
        ),
        (
            Self::Maximum,
            "Maximum",
            "Maximum displayed actuator value, using the existing display envelope.",
        ),
        (
            Self::RmsSquared,
            "RMS²",
            "Square of the displayed RMS readout.",
        ),
    ];

    fn defaults() -> Vec<Self> {
        vec![
            Self::Actuators,
            Self::Rms,
            Self::Clipped,
            Self::Minimum,
            Self::Maximum,
        ]
    }

    #[cfg(test)]
    fn all() -> Vec<Self> {
        Self::OPTIONS
            .map(|(measurement, _, _)| measurement)
            .to_vec()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DeformableMirrorColourRange {
    Auto,
    MirrorLimits,
    Custom,
}

impl DeformableMirrorColourRange {
    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::MirrorLimits => "Mirror limits",
            Self::Custom => "Custom",
        }
    }
}

/// Persisted display-only state for a deformable-mirror actuator map.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct DeformableMirrorPresentation {
    #[serde(default = "crate::operator_view::ScalarColormap::blue_white_red")]
    pub colormap: crate::operator_view::ScalarColormap,
    pub values: DeformableMirrorValues,
    /// Cubic B-spline filtering of the displayed command colours only.
    #[serde(default)]
    pub smooth: bool,
    #[serde(default)]
    pub remove_piston: bool,
    #[serde(default)]
    pub remove_tip_tilt: bool,
    /// Optional role markers; owner role/health details remain available on hover.
    #[serde(default)]
    pub show_correction_roles: bool,
    pub symmetric_limit: Option<f32>,
    /// Follow verified mirror bounds instead of a saved numeric display limit.
    #[serde(default)]
    pub use_mirror_limits: bool,
    pub show_shape_editor: bool,
    /// Summary measurements selected independently for this logical DM panel.
    #[serde(default = "DeformableMirrorMeasurement::defaults")]
    pub measurements: Vec<DeformableMirrorMeasurement>,
}

impl Default for DeformableMirrorPresentation {
    fn default() -> Self {
        Self {
            colormap: crate::operator_view::ScalarColormap::blue_white_red(),
            values: DeformableMirrorValues::Demanded,
            smooth: false,
            remove_piston: false,
            remove_tip_tilt: false,
            show_correction_roles: false,
            symmetric_limit: None,
            use_mirror_limits: false,
            show_shape_editor: true,
            measurements: DeformableMirrorMeasurement::defaults(),
        }
    }
}

impl DeformableMirrorPresentation {
    pub const CUSTOM_LIMIT_RANGE: std::ops::RangeInclusive<f32> = f32::from_bits(1)..=1.0e6;

    pub fn colour_range(&self) -> DeformableMirrorColourRange {
        if self.use_mirror_limits {
            DeformableMirrorColourRange::MirrorLimits
        } else if self.symmetric_limit.is_some() {
            DeformableMirrorColourRange::Custom
        } else {
            DeformableMirrorColourRange::Auto
        }
    }

    pub fn display_limit(&self, mirror_limit: Option<f32>, displayed_values: &[f32]) -> f32 {
        let limit = if self.use_mirror_limits {
            mirror_limit
        } else {
            self.symmetric_limit
        };
        limit.unwrap_or_else(|| render::automatic_symmetric_limit(displayed_values))
    }

    /// Prefer the configured mirror extent so a live sample cannot change the display unit.
    pub fn display_unit<'a>(
        &self,
        units: &'a str,
        mirror_limit: Option<f32>,
        displayed_values: &[f32],
    ) -> DisplayUnit<'a> {
        DisplayUnit::for_range(
            units,
            self.unit_reference(mirror_limit, displayed_values).into(),
        )
    }

    fn unit_reference(&self, mirror_limit: Option<f32>, displayed_values: &[f32]) -> f32 {
        mirror_limit.unwrap_or_else(|| self.display_limit(None, displayed_values))
    }

    /// Apply the same display limits to restored desktop and terminal maps.
    pub fn normalized(mut self) -> Self {
        self.symmetric_limit = self
            .symmetric_limit
            .filter(|limit| limit.is_finite() && *limit > 0.0)
            .map(|limit| limit.min(1.0e6));
        self
    }
}

pub(super) struct DeformableMirrorPanel {
    demanded: surface_panel::SurfacePanel,
    applied: surface_panel::SurfacePanel,
    offset: surface_panel::SurfacePanel,
    residual: surface_panel::SurfacePanel,
    control: surface_panel::SurfacePanel,
    fixture: Option<DeformableMirrorFixture>,
    native: Option<live_data::NativeDmData>,
    native_applied: Option<live_data::NativeDmData>,
    native_offset: Option<live_data::NativeDmData>,
    native_residual: Option<live_data::NativeDmData>,
    pub(super) native_control: Option<crate::dm_control::ShapeControl>,
    native_feedback: Option<native_feedback::NativeFeedback>,
    pub(super) selected_actuator: Option<usize>,
    coarse_adjustment: bool,
}

impl DeformableMirrorPanel {
    pub(super) fn show_help(
        &self,
        ui: &mut egui::Ui,
        values: DeformableMirrorValues,
        control: bool,
    ) {
        let panel = if control {
            &self.control
        } else {
            self.surface(values)
        };
        panel.show_help(ui);
    }

    pub(super) fn new(view_id: &str) -> Self {
        Self {
            demanded: surface_panel::SurfacePanel::new(
                view_id,
                DeformableMirrorValues::Demanded,
                false,
            ),
            applied: surface_panel::SurfacePanel::new(
                view_id,
                DeformableMirrorValues::Applied,
                false,
            ),
            offset: surface_panel::SurfacePanel::new(
                view_id,
                DeformableMirrorValues::EngineeringOffset,
                false,
            ),
            residual: surface_panel::SurfacePanel::new(
                view_id,
                DeformableMirrorValues::Residual,
                false,
            ),
            control: surface_panel::SurfacePanel::new(
                view_id,
                DeformableMirrorValues::EngineeringOffset,
                true,
            ),
            fixture: None,
            native: None,
            native_applied: None,
            native_offset: None,
            native_residual: None,
            native_control: None,
            native_feedback: None,
            selected_actuator: None,
            coarse_adjustment: false,
        }
    }

    pub(super) fn set_colormaps(
        &mut self,
        catalog: std::sync::Arc<crate::operator_view::ColormapCatalog>,
    ) {
        for surface in [
            &mut self.demanded,
            &mut self.applied,
            &mut self.offset,
            &mut self.residual,
            &mut self.control,
        ] {
            surface.set_colormaps(catalog.clone());
        }
    }

    pub(super) fn set_initial_colormap(&mut self, colormap: &crate::operator_view::ScalarColormap) {
        for surface in [
            &mut self.demanded,
            &mut self.applied,
            &mut self.offset,
            &mut self.residual,
            &mut self.control,
        ] {
            surface.presentation.colormap = colormap.clone();
        }
    }

    pub(super) fn presentation(&self) -> DeformableMirrorPresentation {
        self.demanded.presentation()
    }

    pub(super) fn values_presentation(
        &self,
        values: DeformableMirrorValues,
    ) -> DeformableMirrorPresentation {
        self.surface(values).presentation()
    }

    pub(super) fn control_presentation(&self) -> DeformableMirrorPresentation {
        self.control.presentation()
    }

    pub(super) fn restore_presentations(
        &mut self,
        presentation: &DeformableMirrorPresentation,
        applied: Option<&DeformableMirrorPresentation>,
        offset: Option<&DeformableMirrorPresentation>,
        control: Option<&DeformableMirrorPresentation>,
    ) {
        self.demanded.restore_presentation(presentation);
        self.applied
            .restore_presentation(&applied.cloned().unwrap_or_default());
        self.offset
            .restore_presentation(&offset.cloned().unwrap_or_default());
        self.control
            .restore_presentation(&control.cloned().unwrap_or_default());
    }

    pub(super) fn copy_surface(
        &self,
        id: &str,
        saved: &DeformableMirrorPresentation,
    ) -> SurfaceCopy {
        let mut copy = surface_panel::SurfacePanel::new(id, saved.values, false);
        copy.set_colormaps(self.surface(saved.values).catalog.clone());
        copy.restore_presentation(saved);
        SurfaceCopy(Box::new(copy))
    }

    pub(super) fn exchange_surface(&mut self, copy: &mut SurfaceCopy) {
        let owner = self.surface_mut(copy.values());
        std::mem::swap(owner, &mut *copy.0);
        // Clipping follows the actuator stream, including when the original is hidden.
        std::mem::swap(&mut owner.clipping, &mut copy.0.clipping);
    }
    fn surface(&self, values: DeformableMirrorValues) -> &surface_panel::SurfacePanel {
        match values {
            DeformableMirrorValues::Demanded => &self.demanded,
            DeformableMirrorValues::Applied => &self.applied,
            DeformableMirrorValues::EngineeringOffset => &self.offset,
            DeformableMirrorValues::Residual => &self.residual,
        }
    }

    fn surface_mut(&mut self, values: DeformableMirrorValues) -> &mut surface_panel::SurfacePanel {
        match values {
            DeformableMirrorValues::Demanded => &mut self.demanded,
            DeformableMirrorValues::Applied => &mut self.applied,
            DeformableMirrorValues::EngineeringOffset => &mut self.offset,
            DeformableMirrorValues::Residual => &mut self.residual,
        }
    }

    pub(super) fn restore_residual_presentation(
        &mut self,
        presentation: Option<&DeformableMirrorPresentation>,
    ) {
        self.residual
            .restore_presentation(&presentation.cloned().unwrap_or_default());
    }

    pub(super) fn show_surface(
        &mut self,
        ui: &mut egui::Ui,
        details: &super::header::PanelDetails,
    ) {
        self.show_values(ui, DeformableMirrorValues::Demanded, details);
    }

    pub(super) fn show_values(
        &mut self,
        ui: &mut egui::Ui,
        values: DeformableMirrorValues,
        details: &super::header::PanelDetails,
    ) {
        self.show_values_content(ui, values, details, PanelContent::Combined);
    }

    pub(super) fn show_values_content(
        &mut self,
        ui: &mut egui::Ui,
        values: DeformableMirrorValues,
        details: &super::header::PanelDetails,
        content: PanelContent,
    ) {
        let surface = match values {
            DeformableMirrorValues::Demanded => &mut self.demanded,
            DeformableMirrorValues::Applied => &mut self.applied,
            DeformableMirrorValues::EngineeringOffset => &mut self.offset,
            DeformableMirrorValues::Residual => &mut self.residual,
        };
        if values == DeformableMirrorValues::Residual && self.fixture.is_some() {
            show_unavailable_content(ui, None, details, content, surface.panel_id);
        } else if let Some(fixture) = &mut self.fixture {
            surface.show_content(
                ui,
                fixture,
                &mut self.selected_actuator,
                &mut self.coarse_adjustment,
                details,
                content,
            );
        } else if let Some(data) = match values {
            DeformableMirrorValues::Demanded => &self.native,
            DeformableMirrorValues::Applied => &self.native_applied,
            DeformableMirrorValues::EngineeringOffset => &self.native_offset,
            DeformableMirrorValues::Residual => &self.native_residual,
        } {
            surface.show_native_content(
                ui,
                data,
                &mut self.selected_actuator,
                &mut self.coarse_adjustment,
                details,
                content,
            );
        } else {
            show_unavailable_content(ui, None, details, content, surface.panel_id);
        }
    }

    pub(super) fn configure_native(
        &mut self,
        binding: crate::operator_view::NativeDeformableMirrorDemand,
    ) {
        self.native = Some(live_data::NativeDmData::new(binding));
        self.demanded.reset_readouts();
        self.fixture = None;
    }

    pub(super) fn configure_native_feedback(
        &mut self,
        binding: crate::operator_view::NativeDeformableMirrorFeedback,
    ) {
        let Some(demanded) = &mut self.native else {
            return;
        };
        let count = demanded.surface_layout.actuators.len();
        // Inline views supply amplitude limits with feedback. Resolved
        // instruments already carry them on each compatible product.
        if demanded.binding.units == binding.units {
            demanded
                .binding
                .limiter
                .get_or_insert_with(|| binding.limiter.clone());
        }
        demanded.feedback_declared = true;
        demanded.frame_association = binding.frame_association;
        self.native_feedback = Some(native_feedback::NativeFeedback::new(binding, count));
    }

    pub(super) fn configure_native_control(
        &mut self,
        binding: crate::dm_control::ShapeControlBinding,
    ) -> Result<(), String> {
        let offset = self
            .native_offset
            .as_ref()
            .ok_or("Shape control requires a configured native offset")?;
        self.native_control = Some(crate::dm_control::ShapeControl::new(
            binding,
            offset.binding.layout.command_positions().len(),
            &offset.binding.units,
        )?);
        self.fixture = None;
        Ok(())
    }

    pub(super) fn configure_modal_presentation(
        &mut self,
        presentation: Vec<crate::operator_view::instrument::ModalBasisPresentation>,
    ) {
        if let Some(control) = &mut self.native_control {
            control.presentation = presentation;
        }
    }

    pub(super) fn configure_native_product(
        &mut self,
        product: DeformableMirrorValues,
        binding: crate::operator_view::NativeDeformableMirrorDemand,
    ) {
        *self.native_product_mut(product) =
            Some(live_data::NativeDmData::for_product(binding, product));
        self.surface_mut(product).reset_readouts();
        self.fixture = None;
    }

    fn native_product(&self, product: DeformableMirrorValues) -> Option<&live_data::NativeDmData> {
        match product {
            DeformableMirrorValues::Demanded => self.native.as_ref(),
            DeformableMirrorValues::Applied => self.native_applied.as_ref(),
            DeformableMirrorValues::EngineeringOffset => self.native_offset.as_ref(),
            DeformableMirrorValues::Residual => self.native_residual.as_ref(),
        }
    }

    pub(super) fn native_mirror_limit(&self, product: DeformableMirrorValues) -> Option<f32> {
        self.native_product(product)?.mirror_limit()
    }

    pub(super) fn native_product_units(&self, product: DeformableMirrorValues) -> Option<&str> {
        Some(&self.native_product(product)?.binding.units)
    }

    fn native_product_mut(
        &mut self,
        product: DeformableMirrorValues,
    ) -> &mut Option<live_data::NativeDmData> {
        match product {
            DeformableMirrorValues::Demanded => &mut self.native,
            DeformableMirrorValues::Applied => &mut self.native_applied,
            DeformableMirrorValues::EngineeringOffset => &mut self.native_offset,
            DeformableMirrorValues::Residual => &mut self.native_residual,
        }
    }

    pub(super) fn update_native(
        &mut self,
        snapshot: &crate::client::ClientSnapshot,
        view_id: &str,
    ) {
        let demanded_source = self.native.as_ref().and_then(|data| data.source());
        for product in DeformableMirrorValues::ALL {
            if let Some(data) = self.native_product_mut(product) {
                let before = data.source();
                data.update(snapshot, view_id);
                let changed = data.source() != before;
                let reset = changed || !data.has_sample();
                if changed {
                    self.selected_actuator = None;
                }
                if reset {
                    self.surface_mut(product).reset_readouts();
                }
            }
        }
        if self.native.as_ref().and_then(|data| data.source()) != demanded_source {
            self.demanded.clipping = clipping::ClippingEnvelope::default();
        }
        if let Some(feedback) = &mut self.native_feedback {
            feedback.update(snapshot, view_id);
            if let Some(data) = &mut self.native {
                feedback.apply(data);
            }
        }
    }

    pub(super) fn native_sample(
        &self,
        product: DeformableMirrorValues,
    ) -> Option<DeformableMirrorSample<'_>> {
        let mut sample = self.native_product(product)?.sample()?;
        sample.clipping_levels = self.surface(product).clipping.actuator_levels();
        Some(sample)
    }

    pub(super) fn update_native_clipping(&mut self, time_seconds: f64) -> bool {
        self.native
            .as_ref()
            .filter(|data| data.has_sample() && data.feedback_declared)
            .is_some_and(|data| self.demanded.clipping.update(time_seconds, &data.clipping))
    }

    pub(super) fn native_values_status(
        &self,
        product: DeformableMirrorValues,
    ) -> Option<&'static str> {
        self.native_product(product)
            .map(live_data::NativeDmData::status)
    }

    pub(super) fn invalidate_native_feedback(&mut self, source: crate::client::NodeIdentity) {
        let Some(feedback) = &mut self.native_feedback else {
            return;
        };
        feedback.invalidate(source);
        if self.native.as_ref().and_then(|data| data.source()) == Some(source) {
            self.clear_native_product(DeformableMirrorValues::Demanded);
        }
    }

    pub(super) fn clear_native_product(&mut self, product: DeformableMirrorValues) {
        if let Some(data) = self.native_product_mut(product) {
            data.clear();
            // Retire the last clip sequences with their animation. A new
            // subscription must not treat an old sequence as a missed clip.
            data.clipping.clear();
        }
        let surface = self.surface_mut(product);
        surface.clipping = clipping::ClippingEnvelope::default();
        surface.reset_readouts();
        // Sibling product tabs share this selection. Retiring one observation
        // leaves the declared geometry and the other tabs' selection intact.
    }

    #[cfg(test)]
    pub(super) fn clear_native(&mut self) {
        for product in DeformableMirrorValues::ALL {
            self.clear_native_product(product);
        }
        self.selected_actuator = None;
    }

    pub(super) fn set_preview(&mut self, enabled: bool) {
        if enabled
            && self.native.is_none()
            && self.native_applied.is_none()
            && self.native_offset.is_none()
            && self.native_residual.is_none()
        {
            self.fixture
                .get_or_insert_with(DeformableMirrorFixture::new);
        } else {
            self.fixture = None;
            self.selected_actuator = None;
            for surface in [
                &mut self.demanded,
                &mut self.applied,
                &mut self.offset,
                &mut self.residual,
                &mut self.control,
            ] {
                surface.clipping = clipping::ClippingEnvelope::default();
                surface.reset_readouts();
            }
        }
    }
}

pub(super) fn show_unavailable_content(
    ui: &mut egui::Ui,
    diagnostic: Option<&str>,
    details: &super::header::PanelDetails,
    content: PanelContent,
    panel_id: egui::Id,
) {
    super::layout::show_panel_content(
        ui,
        egui::vec2(900.0, 620.0),
        content,
        panel_id,
        |area, ui| match area {
            super::layout::PanelArea::Display => {
                let available = ui.available_size_before_wrap();
                let size = egui::vec2(
                    finite_panel_extent(available.x, 640.0).min(980.0),
                    finite_panel_extent(available.y, 380.0).clamp(1.0, 620.0),
                );
                let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
                super::layout::paint_data_status(ui, rect, 4.0, super::DATA_UNAVAILABLE);
            }
            super::layout::PanelArea::Settings => {
                if let Some(diagnostic) = diagnostic {
                    ui.colored_label(ui.visuals().error_fg_color, diagnostic);
                }
                details.show(ui);
            }
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_ui::HeadlessContext as _;

    fn offset_only_panel() -> (DeformableMirrorPanel, crate::client::ClientSnapshot) {
        let mut panel = DeformableMirrorPanel::new("dm");
        for product in [
            DeformableMirrorValues::Demanded,
            DeformableMirrorValues::Applied,
            DeformableMirrorValues::EngineeringOffset,
        ] {
            panel.configure_native_product(product, live_data::tests::product_binding(product));
        }
        let snapshot =
            live_data::tests::product_snapshot(DeformableMirrorValues::EngineeringOffset);
        panel.update_native(&snapshot, "dm");
        panel.selected_actuator = Some(1);
        (panel, snapshot)
    }

    fn live_offset_view() -> (crate::view_panel::ViewPanel, crate::rtc::RtcSnapshot) {
        let (mut panel, _) = offset_only_panel();
        let mut view = crate::view_panel::tests::deformable_mirror_panel("dm");
        assert!(!view.dm_control_awaiting_observation());
        view.cancel_queued_dm_control_edit();
        panel
            .configure_native_control(crate::dm_control::ShapeControlBinding {
                controlled_actuators: None,
                parameter: crate::artifact::ParameterBinding {
                    title: "Offset".into(),
                    graph: "rtc".into(),
                    parameter: "engineering-offset".into(),
                    shape: vec![3],
                    layout: crate::artifact::ArrayLayout::RowMajor,
                    schema: crate::schemas::PDM_ENGINEERING_OFFSET_V1.into(),
                    units: Some("µm OPD".into()),
                },
                bases: vec![crate::dm_control::Basis {
                    id: "basis".into(),
                    name: "Owner basis".into(),
                    units: "µm OPD".into(),
                    coefficient_limit: 0.05,
                    normalization: "supplied".into(),
                    definition: crate::dm_control::BasisDefinition::Sampled {
                        artifact_sha256: "a".repeat(64),
                        modes: vec![crate::dm_control::ShapeMode {
                            name: "Piston".into(),
                            values: vec![1.0; 3],
                        }],
                    },
                }],
            })
            .unwrap();
        *view.dm_mut().unwrap() = panel;
        let rtc = crate::rtc::RtcSnapshot {
            connected: true,
            fresh_status: true,
            generation: 1,
            session_id: Some("owner".into()),
            ..Default::default()
        };
        view.update_dm_control_at(&rtc, 0.0);
        (view, rtc)
    }

    #[test]
    fn rejected_control_replacement_preserves_pending_control_and_fixture() {
        let (mut view, rtc) = live_offset_view();
        let panel = view.dm_mut().unwrap();
        let control = panel.native_control.as_mut().unwrap();
        control.edit(&rtc, true, |edit| {
            edit.manual[0] = 4.0;
            true
        });
        let issued = control.take_live_edit(&rtc, true, 0.0).unwrap();
        let admitted = control.binding().clone();
        for invalid in 0..3 {
            let mut binding = admitted.clone();
            match invalid {
                0 => binding.parameter.shape = vec![2],
                1 => binding.parameter.units = Some("nm OPD".into()),
                _ => {
                    binding.bases[0].definition = crate::dm_control::BasisDefinition::Zernike(
                        crate::dm_control::ZernikeControlBinding {
                            positions: vec![[0.0, 0.0]; 3],
                            modes: vec![crate::dm_control::ZernikeMode {
                                name: "Invalid".into(),
                                n: 1,
                                m: 2,
                            }],
                        },
                    );
                    binding.bases[0].normalization = "sampled_peak".into();
                }
            }
            assert!(panel.configure_native_control(binding).is_err());
            let retained = panel.native_control.as_mut().unwrap();
            assert_eq!(retained.binding(), &admitted);
            assert_eq!(retained.draft(), issued);
            assert!(retained.awaiting_observation());
            assert!(retained.take_live_edit(&rtc, true, 1.0).is_none());
            assert!(panel.fixture.is_none());
        }

        // Missing native offset admission must also preserve an existing preview fixture.
        let mut preview = DeformableMirrorPanel::new("preview");
        preview.set_preview(true);
        assert!(preview.configure_native_control(admitted).is_err());
        assert!(preview.fixture.is_some());
        assert!(preview.native_control.is_none());
    }

    #[test]
    fn painting_keeps_queued_offset_for_explicit_headless_progress() {
        let (mut view, rtc) = live_offset_view();
        let control = view.dm_mut().unwrap().native_control.as_mut().unwrap();
        control.edit(&rtc, true, |edit| {
            edit.manual[0] = 4.0;
            true
        });
        let source = view.dm_control_source().unwrap();
        let context = egui::Context::default();
        for content in [
            PanelContent::Display,
            PanelContent::Settings,
            PanelContent::Combined,
        ] {
            let _ = context.run_test_ui(egui::RawInput::default(), |ui| {
                view.show_live_dm_control_content(ui, content, &rtc, true);
            });
            assert!(view.dm_control_needs_update());
            assert!(
                !view.dm_control_awaiting_observation(),
                "painting admitted the queued vector"
            );
        }
        view.update_dm_control_at(&rtc, 0.0);
        let action = view.take_dm_control_action(&rtc, true, 0.0).unwrap();
        assert!(
            matches!(action, crate::view_panel::RtcPanelAction::ApplyDmOffset {
            values, source: issued_source, generation: 1, session_id, ..
        } if values == [4.0, 2.0, 3.0] && issued_source == source && session_id == "owner")
        );
        assert!(view.dm_control_awaiting_observation());
        assert!(view.take_dm_control_action(&rtc, true, 1.0).is_none());
    }

    #[test]
    fn painting_does_not_reconcile_changed_identity_or_readback() {
        let (mut view, mut rtc) = live_offset_view();
        let panel = view.dm_mut().unwrap();
        let control = panel.native_control.as_mut().unwrap();
        control.edit(&rtc, true, |edit| {
            edit.manual[0] = 4.0;
            true
        });
        let draft = control.draft().to_vec();
        panel.native_offset.as_mut().unwrap().values = vec![9.0, 8.0, 7.0];
        rtc.generation += 1;
        rtc.session_id = Some("replacement-owner".into());
        let context = egui::Context::default();
        let _ = context.run_test_ui(egui::RawInput::default(), |ui| {
            view.show_live_dm_control_content(ui, PanelContent::Settings, &rtc, true);
        });
        let control = view.dm().unwrap().native_control.as_ref().unwrap();
        assert!(
            control.has_queued_edit(),
            "painting reconciled away the queued edit"
        );
        assert_eq!(control.draft(), draft);
        view.update_dm_control_at(&rtc, 1.0);
        assert!(!view.dm_control_needs_update());
        assert!(view.take_dm_control_action(&rtc, true, 1.0).is_none());
    }

    #[test]
    fn hidden_view_control_preserves_readback_until_adoption_or_deadline() {
        for timed_out in [false, true] {
            let (mut view, mut rtc) = live_offset_view();
            let control = view.dm_mut().unwrap().native_control.as_mut().unwrap();
            control.edit(&rtc, true, |edit| {
                edit.manual[0] = 4.0;
                true
            });
            let values = control.take_live_edit(&rtc, true, 0.0).unwrap();
            control.edit(&rtc, true, |edit| {
                edit.manual[0] = 5.0;
                true
            });
            let request = crate::rtc::RtcRequest {
                id: "hidden".into(),
                generation: rtc.generation,
                session_id: rtc.session_id.clone(),
                command: crate::rtc::RtcCommand::Parameter {
                    graph: "rtc".into(),
                    parameter: "engineering-offset".into(),
                    element_type: "F32_LE".into(),
                    dimensions: vec![3],
                    schema: crate::schemas::PDM_ENGINEERING_OFFSET_V1.into(),
                    path: "/fixture".into(),
                },
            };
            view.set_dm_control_request(request.clone());
            view.cancel_queued_dm_control_edit();
            assert!(view.dm_control_awaiting_observation());
            rtc.last = Some(crate::rtc::RtcLastOutcome::Accepted {
                request,
                outcome: crate::rtc::RtcOutcome::Submitted,
                result: crate::rtc::RtcResult::Parameter {
                    graph: "rtc".into(),
                    parameter: "engineering-offset".into(),
                    generation: None,
                    active_adoption_observed: false,
                },
            });
            // No control rendering is required for cancellation, outcome or expiry.
            view.update_dm_control_at(&rtc, 29.999);
            assert!(view.dm_control_awaiting_observation());
            if timed_out {
                view.update_dm_control_at(&rtc, 30.0);
                assert!(!view.dm_control_awaiting_observation());
            }
            let panel = view.dm_mut().unwrap();
            assert_eq!(
                panel.native_control.as_ref().unwrap().draft(),
                [5.0, 2.0, 3.0]
            );
            assert!(!panel.native_control.as_ref().unwrap().has_queued_edit());
            panel.native_offset.as_mut().unwrap().values = values.clone();
            view.update_dm_control_at(&rtc, 30.01);
            assert!(!view.dm_control_awaiting_observation());
            let control = view.dm_mut().unwrap().native_control.as_mut().unwrap();
            assert_eq!(control.observed_acknowledged(), !timed_out);
            assert!(control.take_live_edit(&rtc, true, 31.0).is_none());
            assert_eq!(
                control.draft(),
                if timed_out {
                    values
                } else {
                    vec![5.0, 2.0, 3.0]
                }
            );
        }
    }

    #[test]
    fn native_source_replacement_and_disconnect_reset_clipping_envelopes() {
        for disconnect in [false, true] {
            let mut panel = DeformableMirrorPanel::new("dm");
            panel.configure_native(live_data::tests::binding());
            let mut snapshot = live_data::tests::snapshot();
            panel.update_native(&snapshot, "dm");
            let data = panel.native.as_mut().unwrap();
            data.clipping = vec![
                fixture::ActuatorClipping {
                    side: Some(fixture::ClipSide::Upper),
                    last_sequence: 9,
                };
                data.values.len()
            ];
            panel.demanded.clipping.update(0.0, &data.clipping);
            panel.demanded.clipping.update(0.1, &data.clipping);
            assert!(panel.demanded.clipping.clip_level() > 0.0);
            if disconnect {
                snapshot.connection_status = crate::client::ConnectionStatus::Disconnected;
            } else {
                snapshot.nodes[0].identity = Some(crate::client::NodeIdentity::new(
                    crate::client::ConnectionGeneration(2),
                    42,
                ));
            }
            panel.update_native(&snapshot, "dm");
            assert_eq!(panel.demanded.clipping.clip_level(), 0.0);
            assert!(panel.native.as_ref().unwrap().clipping.is_empty());
        }
    }

    #[test]
    fn inactive_products_preserve_manual_offset_selection_between_updates() {
        let (mut panel, mut snapshot) = offset_only_panel();
        panel.update_native(&snapshot, "dm");
        assert_eq!(panel.selected_actuator, Some(1));
        assert!(panel.native_offset.as_ref().unwrap().has_sample());
        assert!(!panel.native.as_ref().unwrap().has_sample());
        assert!(!panel.native_applied.as_ref().unwrap().has_sample());
        snapshot.connection_status = crate::client::ConnectionStatus::Disconnected;
        panel.update_native(&snapshot, "dm");
        assert!(panel.selected_actuator.is_none());
    }

    #[test]
    fn releasing_closed_sibling_products_preserves_manual_offset_selection() {
        let (mut panel, _) = offset_only_panel();
        panel.clear_native_product(DeformableMirrorValues::Demanded);
        panel.clear_native_product(DeformableMirrorValues::Applied);
        assert_eq!(panel.selected_actuator, Some(1));
        assert!(panel.native_offset.as_ref().unwrap().has_sample());
        panel.clear_native();
        assert!(panel.selected_actuator.is_none());
    }

    #[test]
    fn live_updates_preserve_existing_presentation_without_creating_preview_data() {
        let mut panel = DeformableMirrorPanel::new("dm");
        let presentation = DeformableMirrorPresentation {
            smooth: true,
            remove_piston: true,
            remove_tip_tilt: true,
            symmetric_limit: Some(0.2),
            ..Default::default()
        };
        panel.restore_presentations(&presentation, None, None, None);
        panel.configure_native(live_data::tests::binding());
        panel.set_preview(true);
        assert!(panel.fixture.is_none());
        let mut snapshot = live_data::tests::snapshot();
        panel.update_native(&snapshot, "dm");
        panel.selected_actuator = Some(1);
        let source = panel
            .native_product(DeformableMirrorValues::Demanded)
            .and_then(live_data::NativeDmData::source)
            .unwrap();
        snapshot
            .ndarray_frames
            .get_mut(&source)
            .unwrap()
            .sample_revision += 1;
        panel.update_native(&snapshot, "dm");
        assert_eq!(panel.selected_actuator, Some(1));
        assert_eq!(panel.presentation(), presentation);
        panel.clear_native();
        assert!(panel.selected_actuator.is_none());
        assert!(!panel.native.as_ref().unwrap().has_sample());
        assert_eq!(panel.presentation(), presentation);
    }

    #[test]
    fn presentation_restore_preserves_smoothing_and_normalizes_colour_settings() {
        let mut panel = DeformableMirrorPanel::new("dm");
        let expected = DeformableMirrorPresentation {
            values: DeformableMirrorValues::Applied,
            smooth: true,
            remove_piston: true,
            remove_tip_tilt: true,
            symmetric_limit: Some(f32::NAN),
            show_shape_editor: false,
            ..Default::default()
        };

        panel.restore_presentations(
            &DeformableMirrorPresentation::default(),
            Some(&expected),
            None,
            None,
        );

        let restored = panel.values_presentation(DeformableMirrorValues::Applied);
        assert!(!panel.presentation().smooth);
        assert_eq!(restored.symmetric_limit, None);
        assert!(restored.smooth);
        assert!(restored.remove_piston);
    }

    #[test]
    fn panel_preview_does_not_survive_leaving_preview() {
        let mut panel = DeformableMirrorPanel::new("dm");
        panel.set_preview(true);
        panel.fixture.as_mut().unwrap().draft.mode_coefficients[0] = 0.1;
        panel.set_preview(false);
        panel.set_preview(true);

        assert!(
            panel
                .fixture
                .as_ref()
                .unwrap()
                .composed_draft()
                .iter()
                .all(|value| value.abs() < 1.0e-6)
        );
    }

    #[test]
    fn independent_displays_share_submission_and_preserve_unavailable_applied_values() {
        let mut panel = DeformableMirrorPanel::new("dm");
        panel.set_preview(true);
        panel.demanded.presentation.smooth = true;
        panel.applied.presentation.smooth = false;
        panel.applied.presentation.remove_piston = true;
        panel.offset.presentation.smooth = true;
        panel.offset.presentation.symmetric_limit = Some(0.04);
        panel.control.presentation.smooth = false;
        assert!(panel.demanded.presentation.smooth);
        assert!(!panel.applied.presentation.smooth);
        assert!(panel.offset.presentation.smooth);
        assert_eq!(panel.applied.presentation.symmetric_limit, None);
        assert!(!panel.offset.presentation.remove_piston);
        let fixture = panel.fixture.as_mut().unwrap();
        let demanded_before = fixture.demanded.clone();
        let offset_before = fixture.engineering_offset.clone();
        fixture.draft.mode_coefficients[0] = 0.02;
        fixture.draft.manual_offsets[0] = 0.01;
        let draft = fixture.composed_draft();
        assert_eq!(panel.control.displayed_fixture_values(fixture), draft);
        assert_eq!(fixture.demanded, demanded_before);
        assert_eq!(fixture.engineering_offset, offset_before);
        assert!(matches!(fixture.submission, fixture::Submission::None));
        fixture.submit_draft();
        assert!(matches!(
            fixture.submission,
            fixture::Submission::Accepted { .. }
        ));
        assert_eq!(panel.offset.displayed_fixture_values(fixture), draft);
        assert_ne!(
            panel.demanded.displayed_fixture_values(fixture),
            demanded_before
        );
        let applied = panel.applied.displayed_fixture_values(fixture);
        for (displayed, raw) in applied.iter().zip(&fixture.applied) {
            assert_eq!(displayed.is_finite(), raw.is_finite());
        }
        assert!(!panel.control.presentation.smooth);
        assert_eq!(panel.offset.presentation.symmetric_limit, Some(0.04));
    }

    #[test]
    fn rejected_draft_remains_visible_without_changing_any_value_panel() {
        let mut panel = DeformableMirrorPanel::new("dm");
        panel.set_preview(true);
        let fixture = panel.fixture.as_mut().unwrap();
        let demanded_before = fixture.demanded.clone();
        let applied_before = fixture.applied.clone();
        let offset_before = fixture.engineering_offset.clone();
        fixture.draft.manual_offsets[0] = fixture.contribution_limit + 0.01;
        let draft = fixture.composed_draft();

        assert_eq!(panel.control.displayed_fixture_values(fixture), draft);
        assert_eq!(
            panel.offset.displayed_fixture_values(fixture),
            offset_before
        );
        assert!(matches!(fixture.submission, fixture::Submission::None));
        fixture.submit_draft();

        assert!(matches!(
            fixture.submission,
            fixture::Submission::Rejected { .. }
        ));
        assert_eq!(panel.control.displayed_fixture_values(fixture), draft);
        assert_eq!(
            panel.offset.displayed_fixture_values(fixture),
            offset_before
        );
        assert_eq!(fixture.demanded, demanded_before);
        assert!(
            fixture
                .applied
                .iter()
                .zip(&applied_before)
                .all(|(current, before)| current.to_bits() == before.to_bits())
        );
    }

    #[test]
    fn fixture_panels_survive_window_resize_sequence() {
        let context = egui::Context::default();
        let mut panel = DeformableMirrorPanel::new("dm");
        let details = crate::view_panel::tests::deformable_mirror_panel("dm").details();
        panel.set_preview(true);
        for size in [
            egui::vec2(1100.0, 800.0),
            egui::vec2(320.0, 220.0),
            egui::vec2(80.0, 40.0),
            egui::vec2(1.0, 1.0),
            egui::vec2(900.0, 700.0),
        ] {
            for panel_index in 0..4 {
                let input = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                    ..Default::default()
                };
                let output = context.run_test_ui(input, |ui| match panel_index {
                    0 => panel.show_surface(ui, &details),
                    1 => panel.show_control_content(ui, &details, PanelContent::Combined),
                    2 => panel.show_values(ui, DeformableMirrorValues::Applied, &details),
                    _ => panel.show_values(ui, DeformableMirrorValues::EngineeringOffset, &details),
                });
                assert!(output.platform_output.num_completed_passes > 0);
            }
        }
    }
    #[test]
    fn shape_draft_survives_split_rendering_detachment_and_resize() {
        let context = egui::Context::default();
        let mut panel = DeformableMirrorPanel::new("dm");
        panel.set_preview(true);
        let fixture = panel.fixture.as_mut().unwrap();
        fixture.draft.mode_coefficients[3] = 0.01;
        fixture.draft.manual_offsets[0] = -0.02;
        let before = fixture.clone();
        let details = crate::view_panel::tests::deformable_mirror_panel("dm").details();
        for (parent, content, size) in [
            ("docked", PanelContent::Display, egui::vec2(800.0, 700.0)),
            ("shared", PanelContent::Settings, egui::vec2(320.0, 1000.0)),
            (
                "detached",
                PanelContent::Combined,
                egui::vec2(1100.0, 800.0),
            ),
            ("detached", PanelContent::Combined, egui::vec2(320.0, 220.0)),
            ("docked", PanelContent::Display, egui::vec2(800.0, 700.0)),
            ("shared", PanelContent::Settings, egui::vec2(475.0, 1000.0)),
        ] {
            let _ = context.run_test_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                    ..Default::default()
                },
                |ui| {
                    ui.push_id(parent, |ui| {
                        panel.show_control_content(ui, &details, content)
                    });
                },
            );
            let fixture = panel.fixture.as_ref().unwrap();
            assert_eq!(fixture.draft, before.draft);
            assert_eq!(fixture.submission, before.submission);
            assert_eq!(
                fixture.requested_engineering_offset,
                before.requested_engineering_offset
            );
            assert_eq!(fixture.engineering_offset, before.engineering_offset);
            assert_eq!(fixture.demanded, before.demanded);
            assert_eq!(fixture.clipping, before.clipping);
        }
    }
}
