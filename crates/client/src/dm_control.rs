//! Compose engineering offsets from owner-declared sampled and analytic shapes.
use crate::{artifact::ParameterBinding, rtc::RtcSnapshot};
use serde::{Deserialize, Serialize};
mod basis;
mod settings;
pub use settings::{MAX_SETTINGS, SHAPE_PROPERTY, ShapeSettings};
mod zernike;
pub use basis::{FourierControlBinding, ShapeBasis};
pub use zernike::{ZernikeControlBinding, ZernikeMode};
#[cfg(test)]
mod encapsulation_tests;
#[cfg(test)]
#[path = "dm_control/fourier_tests.rs"]
mod fourier_tests;
#[cfg(test)]
#[path = "dm_control/zernike_tests.rs"]
mod zernike_tests;

// FilterGraphAlgorithms' metre-OPD schema for the requested PDM command.
pub(crate) const REQUESTED_PDM_COMMAND_OPD_M_V1: &str =
    "pipewireao/requested-pdm-command-opd-m-f32/1";

/// One dimensionless sampled mode in the owner's physical command order.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ShapeMode {
    pub name: String,
    pub values: Vec<f32>,
}

/// Scientific basis definition published by the instrument owner.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum BasisDefinition {
    Zernike(ZernikeControlBinding),
    Fourier(FourierControlBinding),
    Sampled {
        modes: Vec<ShapeMode>,
        artifact_sha256: String,
    },
}

/// Owner-published basis; coefficients carry the mirror command units.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Basis {
    pub id: String,
    pub name: String,
    pub units: String,
    pub coefficient_limit: f32,
    pub normalization: String,
    pub definition: BasisDefinition,
}

impl Basis {
    /// Resolve the settings label and initial collapsed state for either frontend.
    pub fn display<'a>(
        &'a self,
        presentation: &'a [crate::operator_view::instrument::ModalBasisPresentation],
    ) -> (&'a str, bool) {
        let settings = presentation.iter().find(|settings| settings.id == self.id);
        let label = settings
            .and_then(|settings| settings.label.as_deref())
            .unwrap_or(&self.name);
        (label, settings.is_some_and(|settings| settings.collapsed))
    }

    /// Use the owner's full coefficient range so the display scale stays stable during edits.
    pub fn coefficient_unit(&self) -> crate::units::DisplayUnit<'_> {
        crate::units::DisplayUnit::for_range(&self.units, self.coefficient_limit.into())
    }

    pub fn coefficient_label(&self, name: &str) -> String {
        let unit = self.coefficient_unit();
        if unit.label().is_empty() {
            name.to_owned()
        } else {
            format!("{name} ({})", unit.label())
        }
    }

    pub fn settings_title(
        &self,
        presentation: &[crate::operator_view::instrument::ModalBasisPresentation],
    ) -> String {
        let (name, _) = self.display(presentation);
        match self.definition {
            BasisDefinition::Fourier(_) => name.to_owned(),
            _ => self.coefficient_label(name),
        }
    }

    fn prepare(&self, count: usize, units: &str) -> Result<Vec<ShapeMode>, String> {
        let text = |s: &str, max| !s.trim().is_empty() && s.len() <= max && !s.contains('\0');
        let id = self.id.as_bytes();
        if id.is_empty()
            || id.len() > 128
            || !id[0].is_ascii_lowercase()
            || !id.iter().all(|c| {
                c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'_' | b'.' | b'-')
            })
            || !text(&self.name, 128)
            || self.units != units
            || !self.coefficient_limit.is_finite()
            || self.coefficient_limit <= 0.0
        {
            return Err("Invalid owner basis identity, units or coefficient limit".into());
        }
        match &self.definition {
            BasisDefinition::Zernike(basis) if self.normalization == "sampled_peak" => {
                basis.prepare(count)
            }
            BasisDefinition::Fourier(basis) if self.normalization == "sampled_rms" => {
                basis.validate(count)?;
                Ok(Vec::new())
            }
            BasisDefinition::Sampled {
                modes,
                artifact_sha256,
            } if self.normalization == "supplied" => {
                let mut names = std::collections::BTreeSet::new();
                if modes.is_empty()
                    || modes.len() > 64
                    || artifact_sha256.len() != 64
                    || !artifact_sha256
                        .bytes()
                        .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
                    || modes.iter().any(|mode| {
                        !text(&mode.name, 128)
                            || !names.insert(&mode.name)
                            || mode.values.len() != count
                            || mode.values.iter().any(|x| !x.is_finite())
                            || mode.values.iter().all(|x| *x == 0.0)
                    })
                {
                    return Err("Invalid sampled basis modes or artifact SHA-256".into());
                }
                Ok(modes.clone())
            }
            _ => Err("Basis normalization does not match its definition".into()),
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ShapeControlBinding {
    pub parameter: ParameterBinding,
    pub bases: Vec<Basis>,
    /// Editable physical channels, in command order. Absent means all channels.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub controlled_actuators: Option<Vec<bool>>,
}
impl ShapeControlBinding {
    pub fn controls_actuator(&self, index: usize) -> bool {
        self.controlled_actuators.as_ref().map_or(
            self.parameter
                .shape
                .first()
                .is_some_and(|&count| index < count as usize),
            |mask| mask.get(index).copied().unwrap_or(false),
        )
    }

    pub fn validate(&self, count: usize, units: &str) -> Result<(), String> {
        self.parameter.validate()?;
        let count_dimension = u32::try_from(count)
            .map_err(|_| "Shape command count exceeds the native dimension range")?;
        if self.parameter.shape != [count_dimension]
            || !matches!(
                (self.parameter.schema.as_str(), units),
                (crate::schemas::PDM_ENGINEERING_OFFSET_V1, "µm OPD")
                    | (REQUESTED_PDM_COMMAND_OPD_M_V1, "m OPD")
                    | (crate::schemas::REQUESTED_PDM_COMMAND_V1, "m OPD")
                    | (crate::schemas::REQUESTED_PDM_COMMAND_V1, "µm OPD")
                    | (crate::schemas::REQUESTED_PDM_COMMAND_V1, "native command")
            )
            || self.parameter.units.as_deref() != Some(units)
        {
            return Err("Shape control requires the matching rank-one engineering-offset parameter and units".into());
        }
        if self.bases.is_empty() {
            return Err("Shape control requires at least one owner basis".into());
        }
        validate_shape_definition(
            count,
            units,
            &self.bases,
            self.controlled_actuators.as_deref(),
        )
    }
}

pub(crate) fn validate_shape_definition(
    count: usize,
    units: &str,
    bases: &[Basis],
    controlled_actuators: Option<&[bool]>,
) -> Result<(), String> {
    if count == 0 || bases.len() > 16 {
        return Err("Invalid shape command count or basis bound".into());
    }
    if controlled_actuators.is_some_and(|mask| mask.len() != count) {
        return Err("Controlled actuator mask must match command count".into());
    }
    let mut ids = std::collections::BTreeSet::new();
    for basis in bases {
        if !ids.insert(&basis.id) {
            return Err("Duplicate basis id".into());
        }
        prepare_controlled_modes(basis, count, units, controlled_actuators)?;
    }
    Ok(())
}

fn prepare_controlled_modes(
    basis: &Basis,
    count: usize,
    units: &str,
    mask: Option<&[bool]>,
) -> Result<Vec<ShapeMode>, String> {
    let mut modes = basis.prepare(count, units)?;
    if let Some(mask) = mask {
        let selected = mask.iter().filter(|&&controlled| controlled).count();
        if selected == 0 {
            return Err("Shape basis has no controlled actuators".into());
        }
        if let BasisDefinition::Fourier(definition) = &basis.definition {
            FourierControlBinding {
                axis_units: definition.axis_units.clone(),
                positions: definition
                    .positions
                    .iter()
                    .zip(mask)
                    .filter_map(|(&position, &controlled)| controlled.then_some(position))
                    .collect(),
                frequencies: definition.frequencies.clone(),
            }
            .validate(selected)?;
        }
        for mode in &mut modes {
            for (sample, &controlled) in mode.values.iter_mut().zip(mask) {
                if !controlled {
                    *sample = 0.0;
                }
            }
            let norm = match basis.normalization.as_str() {
                "sampled_peak" => mode
                    .values
                    .iter()
                    .map(|x| f64::from(x.abs()))
                    .fold(0.0, f64::max),
                "sampled_rms" => (mode
                    .values
                    .iter()
                    .map(|&x| f64::from(x).powi(2))
                    .sum::<f64>()
                    / selected as f64)
                    .sqrt(),
                _ => 1.0,
            };
            if !norm.is_finite() || norm <= 1e-6 || mode.values.iter().all(|&x| x == 0.0) {
                return Err("Shape mode is degenerate on controlled actuators".into());
            }
            if basis.normalization != "supplied" {
                for value in &mut mode.values {
                    *value = (f64::from(*value) / norm) as f32;
                }
            }
        }
    }
    Ok(modes)
}

/// One immutable issued vector, kept independently from the moving editor.
struct IssuedOffset {
    settings: Option<Box<ShapeSettings>>,
    values: Vec<f32>,
    request: Option<crate::rtc::RtcRequest>,
    accepted: bool,
    observed: bool,
    conflicted: bool,
    timed_out: bool,
    deadline: f64,
}

fn same_offset(left: &[f32], right: &[f32]) -> bool {
    left.iter()
        .map(|value| value.to_bits())
        .eq(right.iter().map(|value| value.to_bits()))
}

/// One selected owner-declared spatial frequency with signed RMS amplitude.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FourierContribution {
    pub frequency: [i32; 2],
    pub phase_degrees: f32,
    pub amplitude: f32,
}

/// Editable controls selected by the owner's declared basis kind.
pub enum BasisEdit<'a> {
    Modes {
        basis: &'a Basis,
        modes: &'a [ShapeMode],
        coefficients: &'a mut [f32],
    },
    Fourier {
        basis: &'a Basis,
        contribution: &'a mut FourierContribution,
    },
}

/// Contributions borrowed for one edit; command and coefficient lengths stay fixed.
pub struct ShapeEdit<'a> {
    binding: &'a ShapeControlBinding,
    pub manual: &'a mut [f32],
    coefficients: &'a mut [f32],
    modes: &'a [ShapeMode],
    ranges: &'a [std::ops::Range<usize>],
    fourier: &'a mut [Option<FourierContribution>],
}

impl<'a> ShapeEdit<'a> {
    pub fn binding(&self) -> &'a ShapeControlBinding {
        self.binding
    }

    pub fn coefficients_mut(&mut self) -> impl Iterator<Item = (&ShapeMode, &mut f32)> {
        self.modes.iter().zip(self.coefficients.iter_mut())
    }

    pub fn bases_mut(&mut self) -> impl Iterator<Item = BasisEdit<'_>> {
        self.binding
            .bases
            .iter()
            .zip(self.ranges)
            .zip(self.fourier.iter_mut())
            .scan(
                &mut self.coefficients[..],
                |remaining, ((basis, range), fourier)| {
                    let (values, rest) = std::mem::take(remaining).split_at_mut(range.len());
                    *remaining = rest;
                    Some(match fourier {
                        Some(contribution) => BasisEdit::Fourier {
                            basis,
                            contribution,
                        },
                        None => BasisEdit::Modes {
                            basis,
                            modes: &self.modes[range.clone()],
                            coefficients: values,
                        },
                    })
                },
            )
    }
}

pub struct ShapeControl {
    binding_digest: String,
    binding: ShapeControlBinding,
    manual: Vec<f32>,
    coefficients: Vec<f32>,
    modes: Vec<ShapeMode>,
    ranges: Vec<std::ops::Range<usize>>,
    fourier: Vec<Option<FourierContribution>>,
    pub(crate) presentation: Vec<crate::operator_view::instrument::ModalBasisPresentation>,
    draft: Vec<f32>,
    error: Option<String>,
    needs_rebase: bool,
    awaiting_settings: bool,
    settings_revision: Option<u64>,
    observed: Vec<f32>,
    identity: Option<(u64, String)>,
    source: Option<crate::client::NodeIdentity>,
    issued: Option<IssuedOffset>,
    latest: Option<Vec<f32>>,
    last_issue_at: Option<f64>,
    acknowledged: bool,
}
impl ShapeControl {
    pub const EDIT_INTERVAL: f64 = 1.0 / 30.0;
    const ADOPTION_DEADLINE: f64 = 30.0;

    pub fn new(binding: ShapeControlBinding, count: usize, units: &str) -> Result<Self, String> {
        binding.validate(count, units)?;
        let mut modes = Vec::new();
        let mut ranges = Vec::new();
        let mut fourier = Vec::new();
        for basis in &binding.bases {
            let start = modes.len();
            modes.extend(prepare_controlled_modes(
                basis,
                count,
                units,
                binding.controlled_actuators.as_deref(),
            )?);
            ranges.push(start..modes.len());
            fourier.push(match &basis.definition {
                BasisDefinition::Fourier(definition) => Some(FourierContribution {
                    frequency: definition.frequencies[0],
                    phase_degrees: 0.0,
                    amplitude: 0.0,
                }),
                _ => None,
            });
        }
        Ok(Self {
            manual: vec![0.0; count],
            draft: vec![0.0; count],
            coefficients: vec![0.0; modes.len()],
            modes,
            ranges,
            fourier,
            presentation: Vec::new(),
            binding_digest: settings::binding_digest(&binding)?,
            binding,
            observed: Vec::new(),
            identity: None,
            source: None,
            issued: None,
            latest: None,
            last_issue_at: None,
            acknowledged: false,
            needs_rebase: false,
            awaiting_settings: false,
            settings_revision: None,
            error: None,
        })
    }

    pub fn binding(&self) -> &ShapeControlBinding {
        &self.binding
    }

    pub fn manual(&self) -> &[f32] {
        &self.manual
    }

    pub fn coefficients(&self) -> &[f32] {
        &self.coefficients
    }

    /// Prepared modes and their current coefficients in the selected basis.
    pub fn mode_values(&self, basis: usize) -> Option<(&[ShapeMode], &[f32])> {
        let range = self.ranges.get(basis)?.clone();
        Some((&self.modes[range.clone()], &self.coefficients[range]))
    }

    pub fn fourier_contribution(&self, basis: usize) -> Option<FourierContribution> {
        self.fourier.get(basis).copied().flatten()
    }

    pub fn basis_presentation(
        &self,
    ) -> &[crate::operator_view::instrument::ModalBasisPresentation] {
        &self.presentation
    }

    pub fn draft(&self) -> &[f32] {
        &self.draft
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// Compose after a scoped contribution edit, queueing only a reported deliberate change.
    /// The closure must report true only for a deliberate value edit; drawing reports false.
    pub fn edit(
        &mut self,
        snapshot: &RtcSnapshot,
        session_matches: bool,
        edit: impl FnOnce(ShapeEdit<'_>) -> bool,
    ) {
        let previous_fourier = self.fourier.clone();
        let changed = edit(ShapeEdit {
            binding: &self.binding,
            manual: &mut self.manual,
            coefficients: &mut self.coefficients,
            modes: &self.modes,
            ranges: &self.ranges,
            fourier: &mut self.fourier,
        });
        let invalid_fourier =
            self.binding
                .bases
                .iter()
                .zip(&self.fourier)
                .any(
                    |(basis, contribution)| match (&basis.definition, contribution) {
                        (BasisDefinition::Fourier(definition), Some(contribution)) => {
                            !definition.frequencies.contains(&contribution.frequency)
                                || !contribution.phase_degrees.is_finite()
                                || !contribution.amplitude.is_finite()
                                || contribution.amplitude.abs() > basis.coefficient_limit
                        }
                        _ => false,
                    },
                );
        if invalid_fourier {
            self.fourier = previous_fourier;
            self.latest = None;
            self.error =
                Some("Invalid Fourier contribution; the previous selection was retained.".into());
        }
        self.compose();
        if changed && !invalid_fourier {
            self.edited(snapshot, session_matches);
        }
    }

    fn invalidate_edits(&mut self) {
        self.latest = None;
        self.issued = None;
        self.acknowledged = false;
        self.needs_rebase = true;
        self.observed.clear();
    }

    pub fn reconcile_source(&mut self, source: Option<crate::client::NodeIdentity>) {
        if source != self.source {
            self.invalidate_edits();
            self.source = source;
        }
    }

    pub fn reconcile(&mut self, snapshot: &RtcSnapshot, values: Option<&[f32]>) {
        // Resolve the exact request before connection retirement hides its identity.
        self.reconcile_outcome(snapshot);
        let identity = snapshot
            .connected
            .then(|| {
                snapshot
                    .session_id
                    .as_ref()
                    .map(|id| (snapshot.generation, id.clone()))
            })
            .flatten();
        if identity != self.identity {
            self.invalidate_edits();
            self.identity = identity;
        }
        if !snapshot.fresh_status {
            self.latest = None;
            self.needs_rebase = true;
        }
        let Some(values) = values.filter(|values| {
            values.len() == self.draft.len() && values.iter().all(|value| value.is_finite())
        }) else {
            self.latest = None;
            self.observed.clear();
            self.needs_rebase = true;
            return;
        };
        if self.identity.is_none() || self.source.is_none() {
            return;
        }
        let changed = !self.observed.is_empty() && !same_offset(&self.observed, values);
        let own_observation = self
            .issued
            .as_ref()
            .is_some_and(|issue| same_offset(&issue.values, values));
        if own_observation {
            if let Some(issue) = &mut self.issued {
                issue.observed = true;
                if issue.conflicted || issue.timed_out {
                    self.needs_rebase = true;
                }
            }
        } else if changed {
            let queued = self.latest.is_some();
            self.latest = None;
            self.acknowledged = false;
            self.needs_rebase = true;
            if let Some(issue) = &mut self.issued {
                issue.conflicted = true;
            }
            if self.issued.is_some() {
                self.error =
                    Some("Offset changed externally. Waiting for the issued offset sample.".into());
            } else if queued {
                self.error = Some("Offset changed externally. Queued edit discarded.".into());
            }
        }
        self.observed.clear();
        self.observed.extend_from_slice(values);
        if self.needs_rebase {
            // Adopting observed state is never a user edit and never queues a mutation.
            self.adopt_current();
            self.awaiting_settings = true;
            self.settings_revision = None;
        }
        self.finish_issue();
    }

    fn reconcile_outcome(&mut self, snapshot: &RtcSnapshot) {
        use crate::rtc::RtcLastOutcome;
        let Some(request) = self
            .issued
            .as_ref()
            .and_then(|issue| issue.request.as_ref())
        else {
            return;
        };
        match snapshot.request_outcome(request) {
            Some(RtcLastOutcome::Accepted { .. }) => {
                if let Some(issue) = &mut self.issued {
                    issue.accepted = true;
                }
            }
            Some(RtcLastOutcome::Rejected {
                accepted,
                rejection,
                ..
            }) => {
                self.issued = None;
                self.latest = None;
                self.needs_rebase = true;
                self.error = Some(
                    if *accepted
                        && rejection
                            .message
                            .to_ascii_lowercase()
                            .contains("outcome unknown")
                    {
                        "RTC could not confirm the offset. Check the observed offset and RTC status before editing again.".into()
                    } else if *accepted {
                        format!("Offset update failed. {}", rejection.message)
                    } else {
                        format!("Offset request rejected. {}", rejection.message)
                    },
                );
            }
            Some(RtcLastOutcome::Unknown { .. }) => {
                self.issued = None;
                self.latest = None;
                self.needs_rebase = true;
                self.error = Some(
                    "RTC could not confirm the offset. Check the observed offset and RTC status before editing again.".into()
                );
            }
            None => {}
        }
    }

    fn finish_issue(&mut self) {
        if self
            .issued
            .as_ref()
            .is_some_and(|issue| issue.accepted && issue.observed)
        {
            self.acknowledged = self
                .issued
                .as_ref()
                .is_some_and(|issue| issue.observed && !issue.conflicted && !issue.timed_out);
            self.issued = None;
        }
    }

    fn adopt_current(&mut self) {
        self.manual.copy_from_slice(&self.observed);
        self.coefficients.fill(0.0);
        for contribution in self.fourier.iter_mut().flatten() {
            contribution.amplitude = 0.0;
        }
        self.draft.copy_from_slice(&self.observed);
        self.needs_rebase = false;
    }

    fn compose(&mut self) {
        self.draft.copy_from_slice(&self.manual);
        let result = (|| {
            for (mode, &coefficient) in self.modes.iter().zip(&self.coefficients) {
                mode.accumulate(coefficient, &mut self.draft)?;
            }
            for (basis, contribution) in self.binding.bases.iter().zip(&self.fourier) {
                if let (BasisDefinition::Fourier(definition), Some(contribution)) =
                    (&basis.definition, contribution)
                {
                    definition.compose_controlled(
                        contribution.frequency,
                        contribution.phase_degrees,
                        contribution.amplitude,
                        self.binding.controlled_actuators.as_deref(),
                        &mut self.draft,
                    )?;
                }
            }
            Ok::<_, String>(())
        })();
        if let Err(error) = result {
            self.error = Some(error);
            self.draft.fill(f32::NAN);
        }
        // Untargeted channels retain the exact observed baseline, including -0.
        if self.observed.len() == self.draft.len() {
            for index in 0..self.draft.len() {
                if !self.binding.controls_actuator(index) {
                    self.manual[index] = self.observed[index];
                    self.draft[index] = self.observed[index];
                }
            }
        }
    }

    pub fn can_edit(&self, snapshot: &RtcSnapshot, session_matches: bool) -> bool {
        session_matches
            && snapshot.connected
            && snapshot.fresh_status
            && self.source.is_some()
            && !self.needs_rebase
            && !self.observed.is_empty()
            && !self
                .issued
                .as_ref()
                .is_some_and(|issue| issue.timed_out || issue.conflicted)
            && self.identity.as_ref().is_some_and(|(generation, id)| {
                *generation == snapshot.generation && Some(id) == snapshot.session_id.as_ref()
            })
    }

    /// Call only for a deliberate value edit, never for rendering or reconciliation.
    fn edited(&mut self, snapshot: &RtcSnapshot, session_matches: bool) {
        if !self.can_edit(snapshot, session_matches)
            || self.draft.iter().any(|value| !value.is_finite())
        {
            self.latest = None;
            return;
        }
        self.awaiting_settings = false;
        self.error = None;
        self.acknowledged = false;
        self.latest = if self.issued.is_none() && self.draft == self.observed {
            None
        } else {
            Some(self.draft.clone())
        };
    }

    /// At most one native issue and one replaceable latest vector are retained.
    pub fn take_live_edit(
        &mut self,
        snapshot: &RtcSnapshot,
        session_matches: bool,
        now: f64,
    ) -> Option<Vec<f32>> {
        self.expire_observation(now);
        let can_edit = self.can_edit(snapshot, session_matches);
        if !can_edit {
            self.latest = None;
        }
        if self.issued.is_some() {
            return None;
        }
        if !can_edit
            || snapshot.pending.is_some()
            || self
                .last_issue_at
                .is_some_and(|at| now - at < Self::EDIT_INTERVAL)
        {
            return None;
        }
        let values = self.latest.take()?;
        if values == self.observed {
            return None;
        }
        self.issued = Some(IssuedOffset {
            settings: self.capture_settings(),
            values: values.clone(),
            request: None,
            accepted: false,
            observed: false,
            conflicted: false,
            timed_out: false,
            deadline: now + Self::ADOPTION_DEADLINE,
        });
        self.last_issue_at = Some(now);
        Some(values)
    }

    /// Recheck an unsent issued vector after asynchronous session verification.
    /// Use the current monotonic time even if observation expiry has not run.
    pub fn can_submit_values(
        &self,
        values: &[f32],
        snapshot: &RtcSnapshot,
        session_matches: bool,
        now: f64,
    ) -> bool {
        self.can_edit(snapshot, session_matches)
            && snapshot.pending.is_none()
            && self.issued.as_ref().is_some_and(|issue| {
                issue.request.is_none()
                    && !issue.observed
                    && !issue.conflicted
                    && !issue.timed_out
                    && now < issue.deadline
                    && same_offset(&issue.values, values)
            })
    }

    /// Current owner-published engineering offset used by the shared editor.
    pub fn observed(&self) -> &[f32] {
        &self.observed
    }

    /// Native dispatch supplies the exact request after queue admission.
    pub fn set_request(&mut self, request: crate::rtc::RtcRequest) {
        if let Some(issue) = &mut self.issued
            && self.identity.as_ref().is_some_and(|(generation, id)| {
                *generation == request.generation && Some(id) == request.session_id.as_ref()
            })
        {
            issue.request = Some(request);
        }
    }

    pub fn set_error(&mut self, error: String) {
        self.issued = None;
        self.latest = None;
        self.needs_rebase = true;
        self.acknowledged = false;
        self.error = Some(error);
    }

    pub fn source(&self) -> Option<crate::client::NodeIdentity> {
        self.source
    }
    pub fn has_queued_edit(&self) -> bool {
        self.latest.is_some()
    }

    /// Cancel queued and prepared unsent vectors; keep admitted requests and editor state.
    pub fn cancel_queued_edit(&mut self) {
        self.latest = None;
        if self
            .issued
            .as_ref()
            .is_some_and(|issue| issue.request.is_none())
        {
            self.issued = None;
        }
    }

    /// Evaluate the adoption deadline in the same monotonic time as issue admission.
    /// Keep the issued record for late readback without retaining a hidden subscription.
    pub fn expire_observation(&mut self, now: f64) {
        if let Some(issue) = &mut self.issued
            && !issue.timed_out
            && now >= issue.deadline
        {
            issue.timed_out = true;
            self.latest = None;
            self.error = Some(
                "Offset observation timed out; queued edit discarded. Request was not retried."
                    .into(),
            );
        }
    }

    pub fn awaiting_observation(&self) -> bool {
        self.issued.as_ref().is_some_and(|issue| !issue.timed_out)
    }
    /// Whether the exact issued request has an accepted owner outcome.
    pub(crate) fn issued_accepted(&self) -> bool {
        self.issued.as_ref().is_some_and(|issue| issue.accepted)
    }

    /// Whether the owner-published offset matches the exact issued vector.
    pub(crate) fn issued_observed(&self) -> bool {
        self.issued.as_ref().is_some_and(|issue| issue.observed)
    }

    pub fn matches_observed(&self) -> bool {
        !self.observed.is_empty() && self.draft == self.observed
    }
    pub fn observed_acknowledged(&self) -> bool {
        self.acknowledged
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    pub(super) fn binding() -> ShapeControlBinding {
        ShapeControlBinding {
            controlled_actuators: None,
            parameter: ParameterBinding {
                title: "Offset".into(),
                graph: "rtc".into(),
                parameter: "engineering-offset".into(),
                shape: vec![2],
                layout: crate::artifact::ArrayLayout::RowMajor,
                schema: crate::schemas::PDM_ENGINEERING_OFFSET_V1.into(),
                units: Some("µm OPD".into()),
            },
            bases: vec![Basis {
                id: "sampled".into(),
                name: "Owner basis".into(),
                units: "µm OPD".into(),
                coefficient_limit: 0.05,
                normalization: "supplied".into(),
                definition: BasisDefinition::Sampled {
                    artifact_sha256: "a".repeat(64),
                    modes: vec![ShapeMode {
                        name: "Mode".into(),
                        values: vec![1.0, -1.0],
                    }],
                },
            }],
        }
    }
    fn snapshot() -> RtcSnapshot {
        RtcSnapshot {
            connected: true,
            fresh_status: true,
            generation: 3,
            session_id: Some("a".into()),
            ..Default::default()
        }
    }
    fn source(id: u64) -> crate::client::NodeIdentity {
        crate::client::NodeIdentity::new(crate::client::ConnectionGeneration(1), id)
    }
    pub(super) fn ready() -> (ShapeControl, RtcSnapshot) {
        let mut control = ShapeControl::new(binding(), 2, "µm OPD").unwrap();
        let snapshot = snapshot();
        control.reconcile_source(Some(source(7)));
        control.reconcile(&snapshot, Some(&[0.01, 0.02]));
        (control, snapshot)
    }
    fn edit(control: &mut ShapeControl, snapshot: &RtcSnapshot, value: f32) {
        control.edit(snapshot, true, |edit| {
            edit.manual[0] = value;
            true
        });
    }
    fn request(id: &str, snapshot: &RtcSnapshot) -> crate::rtc::RtcRequest {
        crate::rtc::RtcRequest {
            id: id.into(),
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
        }
    }
    fn accepted(snapshot: &mut RtcSnapshot, request: crate::rtc::RtcRequest) {
        snapshot.pending = None;
        snapshot.last = Some(crate::rtc::RtcLastOutcome::Accepted {
            request,
            outcome: crate::rtc::RtcOutcome::Submitted,
            result: crate::rtc::RtcResult::Parameter {
                graph: "rtc".into(),
                parameter: "engineering-offset".into(),
                generation: None,
                active_adoption_observed: false,
            },
        });
    }

    #[test]
    fn delayed_dispatch_requires_the_exact_unsent_unconflicted_vector() {
        for change in 0..5 {
            let (mut control, mut snapshot) = ready();
            edit(&mut control, &snapshot, 0.04);
            let values = control.take_live_edit(&snapshot, true, 0.0).unwrap();
            assert!(control.can_submit_values(&values, &snapshot, true, 0.0));
            match change {
                0 => control.reconcile(&snapshot, Some(&[0.05, 0.02])),
                1 => control.expire_observation(31.0),
                2 => {
                    snapshot.generation += 1;
                    control.reconcile(&snapshot, Some(&[0.01, 0.02]));
                }
                3 => control.set_request(request("already-sent", &snapshot)),
                _ => {
                    snapshot.fresh_status = false;
                }
            }
            assert!(!control.can_submit_values(&values, &snapshot, true, 0.0));
        }
        let (mut control, snapshot) = ready();
        edit(&mut control, &snapshot, 0.04);
        let values = control.take_live_edit(&snapshot, true, 0.0).unwrap();
        assert!(!control.can_submit_values(&[0.07, 0.02], &snapshot, true, 0.0));
        assert!(!control.can_submit_values(&values, &snapshot, false, 0.0));
        control.reconcile(&snapshot, Some(&values));
        assert!(!control.can_submit_values(&values, &snapshot, true, 0.0));
    }

    #[test]
    fn prepared_offset_expires_without_timed_reconciliation() {
        let (mut control, snapshot) = ready();
        edit(&mut control, &snapshot, 0.04);
        let issued_at = 12.345;
        let values = control.take_live_edit(&snapshot, true, issued_at).unwrap();
        let deadline = issued_at + ShapeControl::ADOPTION_DEADLINE;

        // A queued Status reply can be handled before the next layout expires the edit.
        assert!(control.awaiting_observation());
        assert!(control.can_submit_values(&values, &snapshot, true, deadline - 0.001));
        assert!(!control.can_submit_values(&values, &snapshot, true, deadline));
        assert!(!control.can_submit_values(&values, &snapshot, true, deadline + 0.001));
    }

    #[test]
    fn observation_and_reconnect_never_emit_a_mutation() {
        let (mut control, mut snapshot) = ready();
        assert_eq!(control.draft, [0.01, 0.02]);
        assert!(control.take_live_edit(&snapshot, true, 0.0).is_none());
        edit(&mut control, &snapshot, 0.04);
        snapshot.generation += 1;
        control.reconcile(&snapshot, Some(&[0.02, 0.03]));
        assert_eq!(control.draft, [0.02, 0.03]);
        assert!(control.take_live_edit(&snapshot, true, 1.0).is_none());
        edit(&mut control, &snapshot, 0.04);
        control.reconcile_source(Some(source(8)));
        control.reconcile(&snapshot, Some(&[0.03, 0.01]));
        assert_eq!(control.draft, [0.03, 0.01]);
        assert!(control.take_live_edit(&snapshot, true, 2.0).is_none());
    }

    #[test]
    fn latest_edit_waits_for_exact_issued_vector_and_owner_outcome() {
        let (mut control, mut snapshot) = ready();
        edit(&mut control, &snapshot, 0.03);
        assert_eq!(
            control.take_live_edit(&snapshot, true, 0.0),
            Some(vec![0.03, 0.02])
        );
        let issued = request("one", &snapshot);
        control.set_request(issued.clone());
        snapshot.pending = Some(issued.clone());
        for value in [0.04, 0.05, 0.06] {
            edit(&mut control, &snapshot, value);
        }
        control.reconcile(&snapshot, Some(&[0.01, 0.02]));
        assert!(control.can_edit(&snapshot, true));
        assert!(control.has_queued_edit());
        assert!(control.take_live_edit(&snapshot, true, 0.1).is_none());
        accepted(&mut snapshot, issued);
        control.reconcile(&snapshot, Some(&[0.01, 0.02]));
        assert!(control.take_live_edit(&snapshot, true, 0.2).is_none());
        control.reconcile(&snapshot, Some(&[0.03, 0.02]));
        assert!(control.observed_acknowledged());
        assert_eq!(control.draft, [0.06, 0.02]);
        assert_eq!(
            control.take_live_edit(&snapshot, true, 0.3),
            Some(vec![0.06, 0.02])
        );
    }

    #[test]
    fn cancelling_hidden_editor_queue_preserves_issued_adoption_and_draft() {
        for sample_first in [false, true] {
            let (mut control, mut snapshot) = ready();
            edit(&mut control, &snapshot, 0.03);
            let values = control.take_live_edit(&snapshot, true, 0.0).unwrap();
            let issued = request("hidden", &snapshot);
            control.set_request(issued.clone());
            snapshot.pending = Some(issued.clone());
            edit(&mut control, &snapshot, 0.04);
            assert!(control.has_queued_edit());
            control.cancel_queued_edit();
            // Closing cancels delivery only; source, readback and editor remain intact.
            assert!(!control.has_queued_edit());
            assert!(control.awaiting_observation());
            assert_eq!(control.source(), Some(source(7)));
            assert_eq!(control.observed, [0.01, 0.02]);
            assert_eq!(control.manual, [0.04, 0.02]);
            assert_eq!(control.draft, [0.04, 0.02]);
            assert!(!control.needs_rebase);
            assert_eq!(control.issued.as_ref().unwrap().values, values);
            assert_eq!(
                control.issued.as_ref().unwrap().request,
                Some(issued.clone())
            );
            if sample_first {
                control.reconcile(&snapshot, Some(&values));
            } else {
                accepted(&mut snapshot, issued.clone());
                control.reconcile(&snapshot, Some(&[0.01, 0.02]));
            }
            assert!(control.awaiting_observation());
            assert!(!control.observed_acknowledged());
            assert!(control.take_live_edit(&snapshot, true, 0.1).is_none());
            accepted(&mut snapshot, issued);
            control.reconcile(&snapshot, Some(&values));
            assert!(!control.awaiting_observation());
            assert!(control.observed_acknowledged());
            assert_eq!(control.observed, values);
            assert_eq!(control.draft, [0.04, 0.02]);
            // Repeated hidden updates and reopening cannot revive the cancelled vector.
            control.cancel_queued_edit();
            control.reconcile(&snapshot, Some(&values));
            assert!(control.take_live_edit(&snapshot, true, 1.0).is_none());
            assert!(!control.has_queued_edit());
        }
    }

    #[test]
    fn cancelling_prepared_unsent_vector_preserves_draft_without_adoption_wait_or_retry() {
        let (mut control, snapshot) = ready();
        edit(&mut control, &snapshot, 0.03);
        assert_eq!(
            control.take_live_edit(&snapshot, true, 0.0),
            Some(vec![0.03, 0.02])
        );
        assert!(control.awaiting_observation());
        assert!(control.issued.as_ref().unwrap().request.is_none());
        edit(&mut control, &snapshot, 0.04);
        control.cancel_queued_edit();
        assert!(!control.awaiting_observation());
        assert!(control.issued.is_none());
        assert!(!control.has_queued_edit());
        assert_eq!(control.source(), Some(source(7)));
        assert_eq!(control.observed, [0.01, 0.02]);
        assert_eq!(control.manual, [0.04, 0.02]);
        assert_eq!(control.draft, [0.04, 0.02]);
        assert!(!control.needs_rebase);
        control.reconcile(&snapshot, Some(&[0.01, 0.02]));
        assert!(control.take_live_edit(&snapshot, true, 1.0).is_none());
        // Only a new deliberate edit may submit after the cancelled preparation.
        edit(&mut control, &snapshot, 0.05);
        assert_eq!(
            control.take_live_edit(&snapshot, true, 2.0),
            Some(vec![0.05, 0.02])
        );
    }

    #[test]
    fn cancelled_queue_never_rebinds_an_issue_after_source_or_session_replacement() {
        for change_session in [false, true] {
            let (mut control, mut snapshot) = ready();
            edit(&mut control, &snapshot, 0.03);
            control.take_live_edit(&snapshot, true, 0.0).unwrap();
            let issued = request("old-owner", &snapshot);
            control.set_request(issued.clone());
            edit(&mut control, &snapshot, 0.04);
            control.cancel_queued_edit();
            accepted(&mut snapshot, issued);
            if change_session {
                snapshot.generation += 1;
                snapshot.session_id = Some("replacement".into());
            } else {
                control.reconcile_source(Some(source(8)));
            }
            control.reconcile(&snapshot, Some(&[0.03, 0.02]));
            assert!(!control.awaiting_observation());
            assert!(!control.observed_acknowledged());
            assert!(!control.has_queued_edit());
            assert_eq!(control.draft, [0.03, 0.02]);
            assert!(control.take_live_edit(&snapshot, true, 1.0).is_none());
        }
    }

    #[test]
    fn sample_before_response_is_not_native_completion_and_rate_is_bounded() {
        let (mut control, mut snapshot) = ready();
        edit(&mut control, &snapshot, 0.03);
        control.take_live_edit(&snapshot, true, 0.0).unwrap();
        let issued = request("one", &snapshot);
        control.set_request(issued.clone());
        edit(&mut control, &snapshot, 0.04);
        control.reconcile(&snapshot, Some(&[0.03, 0.02]));
        assert!(control.take_live_edit(&snapshot, true, 0.001).is_none());
        accepted(&mut snapshot, issued);
        control.reconcile(&snapshot, Some(&[0.03, 0.02]));
        assert!(control.take_live_edit(&snapshot, true, 0.01).is_none());
        assert_eq!(
            control.take_live_edit(&snapshot, true, 0.04),
            Some(vec![0.04, 0.02])
        );
    }

    #[test]
    fn idle_peer_recovers_contributions_only_for_exact_readback_without_writing() {
        use crate::client::{ClientSnapshot, ConnectionStatus, NodeSnapshot};
        let (mut sender, rtc) = super::encapsulation_tests::fourier_control();
        let (mut receiver, _) = super::encapsulation_tests::fourier_control();
        let id = crate::client::NodeIdentity {
            object_serial: Some(17),
            ..source(7)
        };
        for control in [&mut sender, &mut receiver] {
            control.reconcile_source(Some(id));
            control.reconcile(&rtc, Some(&[0.01, 0.02, -0.0, 0.04]));
        }
        sender.edit(&rtc, true, |edit| {
            edit.coefficients[0] = 0.025;
            edit.fourier[1] = Some(FourierContribution {
                frequency: [1, 1],
                phase_degrees: -30.0,
                amplitude: 0.02,
            });
            true
        });
        let values = sender.take_live_edit(&rtc, true, 0.0).unwrap();
        let settings = sender.issued_settings().unwrap();
        let mut graph = ClientSnapshot {
            connection_generation: Some(id.connection_generation),
            connection_status: ConnectionStatus::Connected,
            ..Default::default()
        };
        receiver.reconcile(&rtc, Some(&values));
        receiver.sync_settings(&graph);
        assert!(receiver.error().is_none());
        assert_eq!(receiver.manual(), values);
        graph.nodes.push(NodeSnapshot {
            identity: Some(crate::client::NodeIdentity {
                object_id: 9,
                object_serial: Some(25),
                ..id
            }),
            info_properties: std::sync::Arc::new(std::collections::BTreeMap::from([
                (
                    "pipewireao.rtc-control.profile".into(),
                    "pipewireao.rtc.controller/1".into(),
                ),
                (SHAPE_PROPERTY.into(), settings.encode().unwrap()),
            ])),
            ..Default::default()
        });
        // An untrusted marker cannot change the controlled channels, the mask,
        // or the number of slider contributions.
        let original = serde_json::to_value(&settings).unwrap();
        for (key, value) in [
            ("binding", serde_json::json!("wrong")),
            ("coefficients", serde_json::json!([])),
            ("coefficients", serde_json::json!([50.0])),
            ("fourier", serde_json::json!([null, null])),
            ("manual", serde_json::json!([0.01, 0.02, 1.0, 0.04])),
        ] {
            let mut invalid = original.clone();
            invalid[key] = value;
            std::sync::Arc::make_mut(&mut graph.nodes[0].info_properties)
                .insert(SHAPE_PROPERTY.into(), invalid.to_string());
            graph.graph_revision += 1;
            receiver.sync_settings(&graph);
            assert_eq!(receiver.manual(), values);
            assert_eq!(receiver.coefficients(), [0.0]);
            assert!(!receiver.has_queued_edit());
        }
        std::sync::Arc::make_mut(&mut graph.nodes[0].info_properties)
            .insert(SHAPE_PROPERTY.into(), settings.encode().unwrap());
        graph.graph_revision += 1;
        receiver.sync_settings(&graph);
        assert_eq!(receiver.coefficients(), [0.025]);
        assert_eq!(receiver.manual(), sender.manual());
        assert_eq!(receiver.fourier, sender.fourier);
        assert_eq!(receiver.draft()[2].to_bits(), (-0.0_f32).to_bits());
        assert!(receiver.take_live_edit(&rtc, true, 1.0).is_none());
        receiver.reconcile(&rtc, Some(&[0.04, 0.03, -0.0, 0.01]));
        receiver.sync_settings(&graph);
        assert_eq!(receiver.coefficients(), [0.0]);
        assert_eq!(receiver.manual(), [0.04, 0.03, -0.0, 0.01]);
        assert!(receiver.take_live_edit(&rtc, true, 2.0).is_none());
    }

    #[test]
    fn external_offset_cancels_queued_edit_and_adopts_without_emission() {
        let (mut control, mut snapshot) = ready();
        edit(&mut control, &snapshot, 0.03);
        control.take_live_edit(&snapshot, true, 0.0).unwrap();
        let issued = request("one", &snapshot);
        control.set_request(issued.clone());
        edit(&mut control, &snapshot, 0.04);
        control.reconcile(&snapshot, Some(&[0.02, 0.03]));
        assert_eq!(control.draft, [0.02, 0.03]);
        accepted(&mut snapshot, issued);
        control.reconcile(&snapshot, Some(&[0.02, 0.03]));
        assert!(control.take_live_edit(&snapshot, true, 0.1).is_none());
        assert!(control.error.is_some());
        assert!(!control.can_edit(&snapshot, true));
        // Even after publisher submission, a conflicted issue awaits its own sample.
        control.reconcile(&snapshot, Some(&[0.03, 0.02]));
        assert_eq!(control.draft, [0.03, 0.02]);
        assert!(control.can_edit(&snapshot, true));
        edit(&mut control, &snapshot, 0.05);
        assert!(control.error.is_none());
        assert_eq!(
            control.take_live_edit(&snapshot, true, 0.2),
            Some(vec![0.05, 0.02])
        );
    }

    #[test]
    fn rejection_and_unknown_never_replay_latest_edit() {
        for (unknown, cancelled) in [false, true]
            .into_iter()
            .flat_map(|unknown| [false, true].map(|cancelled| (unknown, cancelled)))
        {
            let (mut control, mut snapshot) = ready();
            edit(&mut control, &snapshot, 0.03);
            control.take_live_edit(&snapshot, true, 0.0).unwrap();
            let issued = request("one", &snapshot);
            control.set_request(issued.clone());
            edit(&mut control, &snapshot, 0.04);
            if cancelled {
                control.cancel_queued_edit();
                assert!(control.awaiting_observation());
                assert_eq!(control.draft, [0.04, 0.02]);
            }
            snapshot.last = Some(if unknown {
                crate::rtc::RtcLastOutcome::Unknown {
                    request: issued,
                    detail: "lost response".into(),
                }
            } else {
                crate::rtc::RtcLastOutcome::Rejected {
                    request: issued,
                    accepted: false,
                    rejection: crate::rtc::RtcRejection {
                        field: "fixture".into(),
                        message: "rejected".into(),
                    },
                }
            });
            control.reconcile(&snapshot, Some(&[0.01, 0.02]));
            assert_eq!(control.draft, [0.01, 0.02]);
            assert!(!control.awaiting_observation());
            assert!(control.take_live_edit(&snapshot, true, 1.0).is_none());
            assert!(control.error.is_some());
        }
    }

    #[test]
    fn accepted_offset_timeout_explains_uncertain_effect() {
        let (mut control, mut snapshot) = ready();
        edit(&mut control, &snapshot, 0.03);
        control.take_live_edit(&snapshot, true, 0.0).unwrap();
        let issued = request("one", &snapshot);
        control.set_request(issued.clone());
        snapshot.last = Some(crate::rtc::RtcLastOutcome::Rejected {
            request: issued,
            accepted: true,
            rejection: crate::rtc::RtcRejection {
                field: "session".into(),
                message: "Session effect expired; outcome unknown; effect outcome unknown".into(),
            },
        });
        control.reconcile(&snapshot, Some(&[0.01, 0.02]));
        assert_eq!(
            control.error.as_deref(),
            Some(
                "RTC could not confirm the offset. Check the observed offset and RTC status before editing again."
            ),
        );
        assert!(control.take_live_edit(&snapshot, true, 1.0).is_none());
    }

    #[test]
    fn stale_status_wrong_session_and_missing_sample_discard_unsent_edits() {
        let (mut control, mut snapshot) = ready();
        edit(&mut control, &snapshot, 0.03);
        assert!(control.take_live_edit(&snapshot, false, 0.0).is_none());
        assert!(!control.has_queued_edit());
        edit(&mut control, &snapshot, 0.03);
        snapshot.fresh_status = false;
        control.reconcile(&snapshot, Some(&[0.01, 0.02]));
        snapshot.fresh_status = true;
        assert!(control.take_live_edit(&snapshot, true, 1.0).is_none());
        edit(&mut control, &snapshot, 0.04);
        control.reconcile(&snapshot, None);
        control.reconcile(&snapshot, Some(&[0.01, 0.02]));
        assert!(control.take_live_edit(&snapshot, true, 2.0).is_none());
    }

    #[test]
    fn completed_modal_contribution_returns_to_exact_baseline_on_zero_edit() {
        for sample_first in [false, true] {
            let (mut control, mut snapshot) = ready();
            let baseline = control.manual().to_vec();
            control.edit(&snapshot, true, |mut edit| {
                *edit.coefficients_mut().next().unwrap().1 = 0.001;
                true
            });
            let values = control.take_live_edit(&snapshot, true, 0.0).unwrap();
            let issued = request("modal", &snapshot);
            control.set_request(issued.clone());
            snapshot.pending = Some(issued.clone());
            if sample_first {
                control.reconcile(&snapshot, Some(&values));
                control.reconcile(&snapshot, Some(&values));
            } else {
                accepted(&mut snapshot, issued.clone());
                control.reconcile(&snapshot, Some(&baseline));
                control.reconcile(&snapshot, Some(&baseline));
            }
            accepted(&mut snapshot, issued);
            control.reconcile(&snapshot, Some(&values));
            control.reconcile(&snapshot, Some(&values));
            assert!(control.observed_acknowledged());
            assert_eq!(control.manual(), baseline);
            assert_eq!(control.coefficients(), [0.001]);
            control.edit(&snapshot, true, |mut edit| {
                *edit.coefficients_mut().next().unwrap().1 = 0.0;
                true
            });
            control.reconcile(&snapshot, Some(&values));
            control.reconcile(&snapshot, Some(&values));
            assert_eq!(control.take_live_edit(&snapshot, true, 1.0), Some(baseline));
        }
    }

    #[test]
    fn adoption_timeout_discards_latest_without_retry() {
        let (mut control, mut snapshot) = ready();
        edit(&mut control, &snapshot, 0.03);
        control.take_live_edit(&snapshot, true, 0.0).unwrap();
        let issued = request("one", &snapshot);
        control.set_request(issued.clone());
        edit(&mut control, &snapshot, 0.04);
        accepted(&mut snapshot, issued);
        control.reconcile(&snapshot, Some(&[0.01, 0.02]));
        assert!(control.take_live_edit(&snapshot, true, 30.0).is_none());
        assert!(!control.has_queued_edit());
        assert!(control.error.as_deref().unwrap().contains("timed out"));
        control.reconcile(&snapshot, Some(&[0.03, 0.02]));
        assert!(control.take_live_edit(&snapshot, true, 31.0).is_none());
    }

    #[test]
    fn hidden_adoption_timeout_retains_issued_record_without_retrying_or_rebasing() {
        let (mut control, mut snapshot) = ready();
        edit(&mut control, &snapshot, 0.03);
        let values = control.take_live_edit(&snapshot, true, 0.0).unwrap();
        let issued = request("hidden", &snapshot);
        control.set_request(issued.clone());
        edit(&mut control, &snapshot, 0.04);
        control.cancel_queued_edit();
        accepted(&mut snapshot, issued.clone());
        control.reconcile(&snapshot, Some(&[0.01, 0.02]));
        control.expire_observation(29.999);
        assert!(control.awaiting_observation());
        control.expire_observation(30.0);
        assert!(!control.awaiting_observation());
        assert_eq!(control.issued.as_ref().unwrap().request, Some(issued));
        assert_eq!(control.issued.as_ref().unwrap().values, values);
        assert!(control.issued.as_ref().unwrap().accepted);
        assert_eq!(control.draft, [0.04, 0.02]);
        assert_eq!(control.observed, [0.01, 0.02]);
        assert!(!control.needs_rebase);
        assert!(!control.has_queued_edit());
        assert!(!control.can_edit(&snapshot, true));
        assert!(control.error.as_deref().unwrap().contains("timed out"));
        control.expire_observation(31.0);
        assert!(control.take_live_edit(&snapshot, true, 31.0).is_none());
        // A late exact sample is still reconciled against the original issue.
        control.reconcile(&snapshot, Some(&values));
        assert!(control.issued.is_none());
        assert_eq!(control.draft, values);
        assert!(!control.observed_acknowledged());
        assert!(control.take_live_edit(&snapshot, true, 32.0).is_none());
    }
}
