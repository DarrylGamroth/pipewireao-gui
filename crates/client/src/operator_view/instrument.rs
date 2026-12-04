//! Cold scientific metadata from the exact verified native RTC endpoint.
//!
//! The owning agreement is the session instrument schema. Source selectors and
//! parameter targets remain GUI configuration; no definition is read from disk.
use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::*;

/// Maximum UTF-8 bytes in one owner-published definition.
pub const MAX_INSTRUMENT_BYTES: usize = 1024 * 1024;
/// Public native RTC NodeInfo property containing the exact JSON document.
pub const INSTRUMENT_PROPERTY: &str = "pipewireao.rtc.session.instrument";
/// SHA-256 of the exact published document bytes.
pub const INSTRUMENT_SHA256_PROPERTY: &str = "pipewireao.rtc.session.instrument.sha256";

/// Checked scientific definition; native adapters retain its exact session binding.
/// Only the bounded, checksummed parser can construct this value.
#[derive(Clone, Debug, PartialEq)]
pub struct InstrumentDefinition {
    document: InstrumentDocument,
    exact_json: String,
    sha256: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct InstrumentDocument {
    schema_version: u16,
    id: String,
    calibration_identity: String,
    scientific_identity: String,
    deformable_mirrors: BTreeMap<String, DeformableMirrorDefinition>,
    wavefront_sensors: BTreeMap<String, WavefrontSensorDefinition>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct DeformableMirrorDefinition {
    layout: crate::actuator_layout::ActuatorLayout,
    units: String,
    command_scale_m: f64,
    limiter: NativeDeformableMirrorLimiter,
    shape_control: ShapeDefinition,
    /// Actual optical model coordinates; never substituted for shape positions.
    pupil_coordinates: Option<Vec<[f64; 2]>>,
    #[serde(default, deserialize_with = "deserialize_pupil_registration")]
    pupil_registration: Option<NativeDeformableMirrorPupilRegistration>,
    pupil: Option<NativeDeformableMirrorPupil>,
    clear_aperture: Option<NativeDeformableMirrorClearAperture>,
}

fn deserialize_pupil_registration<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<NativeDeformableMirrorPupilRegistration>, D::Error> {
    NativeDeformableMirrorPupilRegistration::deserialize(deserializer).map(Some)
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct ShapeDefinition {
    bases: Vec<crate::dm_control::Basis>,
    controlled_actuators: Option<Vec<bool>>,
}

impl ShapeDefinition {
    fn bind(
        &self,
        binding: &InstrumentShapeBinding,
    ) -> Result<crate::dm_control::ShapeControlBinding, String> {
        let bases = if let Some(modal) = &binding.modal_controls {
            if modal.bases.len() > 16 {
                return Err("Too many modal basis selections".into());
            }
            let mut ids = std::collections::BTreeSet::new();
            modal
                .bases
                .iter()
                .map(|presentation| {
                    if !ids.insert(&presentation.id)
                        || presentation
                            .label
                            .as_ref()
                            .is_some_and(|s| !valid_text(s, 128))
                    {
                        return Err("Duplicate basis id or invalid modal label".into());
                    }
                    self.bases
                        .iter()
                        .find(|basis| basis.id == presentation.id)
                        .cloned()
                        .ok_or_else(|| {
                            format!("Instrument basis {} is unavailable", presentation.id)
                        })
                })
                .collect::<Result<Vec<_>, String>>()?
        } else {
            self.bases.clone()
        };
        Ok(crate::dm_control::ShapeControlBinding {
            parameter: binding.parameter.clone(),
            bases,
            controlled_actuators: self.controlled_actuators.clone(),
        })
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct WavefrontSensorDefinition {
    layout: WavefrontSensorLayout,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(untagged)]
enum WavefrontSensorLayout {
    ShackHartmann(NativeShackHartmannLayout),
    Pyramid(NativePyramidLayout),
    Imaging(ImagingSensorLayout),
}

// RTC instruments/schema.jl and instruments/metadata.jl own these published fields.
// Imaging sensors do not imply a Shack–Hartmann or pyramid overlay geometry.
#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct ImagingSensorLayout {
    kind: ImagingSensorKind,
    detector: ImagingDetector,
    acquisition: Option<SensorAcquisition>,
    expected_schema: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
enum ImagingSensorKind {
    Scc,
    Llowfs,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct ImagingDetector {
    name: String,
    controller: Option<String>,
    rows: Option<u32>,
    columns: Option<u32>,
    pixel_sampling_m: Option<[f64; 2]>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct SensorAcquisition {
    exposure_duration_s: f64,
    roi_origin: Option<[u32; 2]>,
}

impl ImagingSensorLayout {
    fn validate(&self) -> Result<(), String> {
        let detector = &self.detector;
        if !valid_text(&detector.name, 256)
            || detector
                .controller
                .as_ref()
                .is_some_and(|s| !valid_text(s, 256))
            || self
                .expected_schema
                .as_ref()
                .is_some_and(|s| !valid_text(s, 256))
        {
            return Err("Invalid imaging sensor detector or schema name".into());
        }
        match (detector.rows, detector.columns, detector.pixel_sampling_m) {
            (None, None, None) => {}
            (Some(rows), Some(columns), Some(pitch))
                if (1..=16384).contains(&rows)
                    && (1..=16384).contains(&columns)
                    && pitch.iter().all(|v| v.is_finite() && *v > 0.0) => {}
            _ => return Err("Invalid or incomplete imaging detector geometry".into()),
        }
        if let Some(acquisition) = &self.acquisition {
            let seconds = acquisition.exposure_duration_s;
            let seconds_f32 = seconds as f32;
            let nanoseconds = seconds * 1e9;
            if !seconds_f32.is_finite()
                || seconds_f32 <= 0.0
                || !(1.0..u64::MAX as f64).contains(&nanoseconds)
                || acquisition
                    .roi_origin
                    .is_some_and(|v| v.iter().any(|n| *n > i32::MAX as u32))
            {
                return Err("Invalid imaging sensor acquisition".into());
            }
        }
        Ok(())
    }
}

/// Source binding awaiting the owner's command geometry.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct InstrumentDmProduct {
    pub source: SourceBinding,
    pub expected_schema: String,
    pub units: String,
}
impl InstrumentDmProduct {
    fn bind(
        &self,
        definition: &DeformableMirrorDefinition,
    ) -> Result<Box<NativeDeformableMirrorDemand>, String> {
        Ok(Box::new(NativeDeformableMirrorDemand {
            source: self.source.clone(),
            expected_schema: self.expected_schema.clone(),
            units: self.units.clone(),
            layout: definition.layout.clone(),
            pupil_coordinates: definition.pupil_coordinates.clone(),
            pupil_registration: definition.pupil_registration,
            pupil: definition.pupil,
            clear_aperture: definition.clear_aperture,
            limiter: (self.units == definition.units).then(|| definition.limiter.clone()),
        }))
    }
}

/// Explicit parameter target; shape sampling remains scientific owner metadata.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct InstrumentShapeBinding {
    pub parameter: crate::artifact::ParameterBinding,
    pub modal_controls: Option<ModalControls>,
}

/// GUI-only basis ordering and presentation. Scientific definitions remain with the RTC.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ModalControls {
    pub bases: Vec<ModalBasisPresentation>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ModalBasisPresentation {
    pub id: String,
    pub label: Option<String>,
    #[serde(default)]
    pub collapsed: bool,
}

/// Source bindings awaiting the owner's amplitude limits.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct InstrumentFeedbackBinding {
    pub frame_association: NativeFrameAssociation,
    pub units: String,
    pub correction_role: NativeDeformableMirrorFeedbackProduct,
    pub constraint_feedback: NativeDeformableMirrorFeedbackProduct,
}

/// GUI bindings retained while scientific metadata is unavailable.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct InstrumentDmBindings {
    pub native_demanded: Option<InstrumentDmProduct>,
    pub native_applied: Option<InstrumentDmProduct>,
    pub native_engineering_offset: Option<InstrumentDmProduct>,
    pub native_residual: Option<InstrumentDmProduct>,
    pub native_shape_control: Option<InstrumentShapeBinding>,
    pub native_feedback: Option<InstrumentFeedbackBinding>,
}

pub(super) fn extract_bindings(
    value: &mut serde_yaml_ng::Value,
) -> Result<Vec<(usize, InstrumentDmBindings)>, String> {
    let mut bindings = Vec::new();
    if let Some(views) = value
        .get_mut("view")
        .and_then(serde_yaml_ng::Value::as_sequence_mut)
    {
        for (index, view) in views.iter_mut().enumerate() {
            if view.get("native_shape_control").is_some() && view.get("instrument").is_none() {
                return Err("native_shape_control requires an instrument reference; YAML cannot define scientific bases".into());
            }
            if view.get("kind").and_then(serde_yaml_ng::Value::as_str)
                != Some("deformable_mirror_actuator_map")
                || view.get("instrument").is_none()
            {
                continue;
            }
            let table = view.as_mapping_mut().ok_or("Invalid instrument view")?;
            let mut native = serde_yaml_ng::Mapping::new();
            for key in [
                "native_demanded",
                "native_applied",
                "native_residual",
                "native_engineering_offset",
                "native_feedback",
                "native_shape_control",
            ] {
                if let Some(value) = table.remove(serde_yaml_ng::Value::String(key.into())) {
                    native.insert(serde_yaml_ng::Value::String(key.into()), value);
                }
            }
            bindings.push((
                index,
                serde_yaml_ng::from_value::<InstrumentDmBindings>(serde_yaml_ng::Value::Mapping(
                    native,
                ))
                .map_err(|e| e.to_string())?,
            ));
        }
    }
    Ok(bindings)
}

impl InstrumentDefinition {
    /// Scientific instrument identity declared by the owner.
    #[must_use]
    pub fn id(&self) -> &str {
        &self.document.id
    }

    /// Exact owner-published UTF-8 JSON, preserved after bounded validation.
    #[must_use]
    pub fn exact_json(&self) -> &str {
        &self.exact_json
    }

    /// Lowercase SHA-256 of the exact owner-published bytes.
    #[must_use]
    pub fn sha256(&self) -> &str {
        &self.sha256
    }

    /// Validate a bounded exact-byte document and its SHA-256 provenance.
    pub fn parse(json: &str, sha256: &str) -> Result<Self, String> {
        if json.len() > MAX_INSTRUMENT_BYTES
            || sha256.len() != 64
            || !sha256
                .bytes()
                .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
            || format!("{:x}", Sha256::digest(json.as_bytes())) != sha256
        {
            return Err("Instrument definition exceeds its bound or SHA-256 does not match".into());
        }
        let definition: InstrumentDocument = serde_json::from_str(json)
            .map_err(|e| format!("Invalid instrument definition: {e}"))?;
        if definition.schema_version != 2
            || !valid_text(&definition.id, 128)
            || !definition
                .calibration_identity
                .strip_prefix("sha256:")
                .is_some_and(|s| {
                    s.len() == 64
                        && s.bytes()
                            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
                })
            || !definition
                .scientific_identity
                .strip_prefix("sha256:")
                .is_some_and(|s| {
                    s.len() == 64
                        && s.bytes()
                            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
                })
            || definition.deformable_mirrors.len() > 64
            || definition.wavefront_sensors.len() > 64
        {
            return Err("Invalid instrument schema, identity or component bound".into());
        }
        for (key, dm) in &definition.deformable_mirrors {
            if !valid_text(key, 128)
                || !valid_text(&dm.units, 128)
                || !dm.command_scale_m.is_finite()
                || dm.command_scale_m <= 0.0
            {
                return Err("Invalid instrument component or units".into());
            }
            let count = dm.layout.command_positions().len();
            let NativeDeformableMirrorLimiter::Amplitude { lower, upper } = &dm.limiter;
            if lower.len() != count
                || upper.len() != count
                || lower
                    .iter()
                    .zip(upper)
                    .any(|(l, u)| !l.is_finite() || !u.is_finite() || l >= u)
                || dm.pupil_coordinates.as_ref().is_some_and(|coordinates| {
                    coordinates.len() != count
                        || coordinates
                            .iter()
                            .flatten()
                            .any(|x| !renderable_coordinate(*x))
                })
            {
                return Err("Invalid instrument amplitude bounds or pupil coordinates".into());
            }
            if let Some(pupil) = dm.pupil
                && (dm.pupil_coordinates.is_none()
                    || !renderable_coordinate(pupil.outer_radius)
                    || pupil.outer_radius as f32 <= 0.0
                    || !renderable_coordinate(pupil.inner_radius)
                    || pupil.inner_radius < 0.0
                    || pupil.inner_radius >= pupil.outer_radius
                    || pupil.inner_radius as f32 >= pupil.outer_radius as f32
                    || (pupil.inner_radius > 0.0 && pupil.inner_radius as f32 == 0.0))
            {
                return Err("Invalid instrument optical pupil or missing registration".into());
            }
            if let Some(registration) = dm.pupil_registration
                && (!renderable_coordinate(registration.actuator_pitch_pupil_radius)
                    || registration.actuator_pitch_pupil_radius <= 0.0
                    || !registration.rotation_deg.is_finite()
                    || registration
                        .offset_actuators
                        .iter()
                        .any(|value| !value.is_finite())
                    || registration
                        .pupil_center()
                        .iter()
                        .any(|value| !renderable_coordinate(*value))
                    || dm.pupil_coordinates.as_ref().is_none_or(|coordinates| {
                        coordinates
                            .iter()
                            .flat_map(|point| registration.native_position(*point))
                            .any(|value| !renderable_coordinate(value))
                    }))
            {
                return Err(
                    "Invalid instrument pupil registration or native display coordinates".into(),
                );
            }
            if let Some(aperture) = dm.clear_aperture
                && (dm.pupil_coordinates.is_none()
                    || !renderable_coordinate(aperture.radius)
                    || aperture.radius as f32 <= 0.0)
            {
                return Err("Invalid instrument clear aperture or missing registration".into());
            }
            crate::dm_control::validate_shape_definition(
                count,
                &dm.units,
                &dm.shape_control.bases,
                dm.shape_control.controlled_actuators.as_deref(),
            )?;
        }
        for (key, wfs) in &definition.wavefront_sensors {
            if !valid_text(key, 128) {
                return Err("Invalid instrument component".into());
            }
            match &wfs.layout {
                WavefrontSensorLayout::ShackHartmann(layout) => {
                    super::validation::validate_shack_hartmann_layout(layout, 256)
                        .map_err(|e| e.to_string())
                }
                WavefrontSensorLayout::Pyramid(layout) => {
                    super::validation::validate_pyramid_layout(layout, 256)
                        .map_err(|e| e.to_string())
                }
                WavefrontSensorLayout::Imaging(layout) => layout.validate(),
            }?;
        }
        Ok(Self {
            document: definition,
            exact_json: json.to_owned(),
            sha256: sha256.to_owned(),
        })
    }
}

fn valid_text(value: &str, maximum: usize) -> bool {
    !value.trim().is_empty() && value.len() <= maximum && !value.chars().any(char::is_control)
}

impl OperatorViewDocument {
    /// Whether this GUI document references scientific metadata from a native session.
    pub fn requires_instrument(&self) -> bool {
        self.views().iter().any(|v| matches!(v, OperatorViewSpec::DeformableMirrorActuatorMap(v) if v.instrument.is_some()))
            || self.overlays().iter().any(|v| match v {
                OverlaySpec::ShackHartmannWavefrontSensor(v) => v.instrument.is_some(),
                OverlaySpec::PyramidWavefrontSensor(v) => v.instrument.is_some(),
            })
    }

    /// Produce a runtime document with one owner component shared by all DM products.
    /// The original unresolved document remains the persistence/configuration owner.
    pub fn resolve_instrument(
        &self,
        definition: &InstrumentDefinition,
        limits: ConfigLimits,
    ) -> Result<Self, String> {
        let definition = &definition.document;
        if self
            .session()
            .and_then(|s| s.instrument.as_deref())
            .is_some_and(|id| id != definition.id)
        {
            return Err(
                "Verified session instrument differs from the configured instrument".into(),
            );
        }
        let mut document = self.clone();
        for spec in document.views_mut() {
            let OperatorViewSpec::DeformableMirrorActuatorMap(view) = spec else {
                continue;
            };
            let Some(component) = &view.instrument else {
                continue;
            };
            let dm = definition
                .deformable_mirrors
                .get(component)
                .ok_or_else(|| {
                    format!("Instrument deformable mirror {component} is unavailable")
                })?;
            let bindings = view
                .instrument_bindings
                .as_deref()
                .ok_or("Instrument bindings are absent")?;
            // Applied is an independently unit-declared observed product. Only
            // command-domain products participate in control/limiter units.
            for product in [
                &bindings.native_demanded,
                &bindings.native_engineering_offset,
                &bindings.native_residual,
            ]
            .into_iter()
            .flatten()
            {
                if product.units != dm.units {
                    return Err(
                        "Instrument command units differ from the configured product".into(),
                    );
                }
            }
            view.native_demanded = bindings
                .native_demanded
                .as_ref()
                .map(|p| p.bind(dm))
                .transpose()?;
            view.native_applied = bindings
                .native_applied
                .as_ref()
                .map(|p| p.bind(dm))
                .transpose()?;
            view.native_engineering_offset = bindings
                .native_engineering_offset
                .as_ref()
                .map(|p| p.bind(dm))
                .transpose()?;
            view.native_residual = bindings
                .native_residual
                .as_ref()
                .map(|p| p.bind(dm))
                .transpose()?;
            view.native_shape_control = bindings
                .native_shape_control
                .as_ref()
                .map(|b| dm.shape_control.bind(b).map(Box::new))
                .transpose()?;
            view.native_feedback = bindings.native_feedback.as_ref().map(|b| {
                Box::new(NativeDeformableMirrorFeedback {
                    frame_association: b.frame_association,
                    units: b.units.clone(),
                    correction_role: b.correction_role.clone(),
                    constraint_feedback: b.constraint_feedback.clone(),
                    limiter: dm.limiter.clone(),
                })
            });
        }
        for spec in document.overlays_mut() {
            let component = match &*spec {
                OverlaySpec::ShackHartmannWavefrontSensor(view) => &view.instrument,
                OverlaySpec::PyramidWavefrontSensor(view) => &view.instrument,
            };
            if let Some(component) = component {
                let layout = &definition
                    .wavefront_sensors
                    .get(component)
                    .ok_or_else(|| {
                        format!("Instrument wavefront sensor {component} is unavailable")
                    })?
                    .layout;
                match (spec, layout) {
                    (
                        OverlaySpec::ShackHartmannWavefrontSensor(view),
                        WavefrontSensorLayout::ShackHartmann(layout),
                    ) => view.native_layout = Some(layout.clone()),
                    (
                        OverlaySpec::PyramidWavefrontSensor(view),
                        WavefrontSensorLayout::Pyramid(layout),
                    ) => view.native_layout = Some(layout.clone()),
                    _ => {
                        return Err(
                            "Instrument wavefront sensor kind differs from the configured overlay"
                                .into(),
                        );
                    }
                }
            }
        }
        // Reuse the full established native validation contract after hydration.
        let mut native = document.clone();
        for spec in native.views_mut() {
            if let OperatorViewSpec::DeformableMirrorActuatorMap(v) = spec {
                v.instrument = None;
                v.instrument_bindings = None;
            }
        }
        for spec in native.overlays_mut() {
            match spec {
                OverlaySpec::ShackHartmannWavefrontSensor(v) => v.instrument = None,
                OverlaySpec::PyramidWavefrontSensor(v) => v.instrument = None,
            }
        }
        super::validate(&native, limits).map_err(|e| e.to_string())?;
        Ok(document)
    }
}

#[cfg(test)]
mod tests;

// Keep finite owner geometry representable through viewport arithmetic in f32.
fn renderable_coordinate(value: f64) -> bool {
    value.is_finite()
        && value.abs() < f64::from(f32::MAX) / 4.0
        && (value == 0.0 || value as f32 != 0.0)
}
