//! Local property drafts submitted only through the selected RTC owner.

use std::collections::BTreeMap;

use crate::client::{
    ClientSnapshot, DraftSubmissionState, FloatStorage, IntegerStorage, NodeIdentity,
    ObservedPropertyValue, PropInfoSnapshot, PropertyDraft, PropertyKey, PropertyRole,
    PropertyShape, PropertyValue, SourceControlSnapshot,
};
use crate::rtc::{RtcCommand, RtcScalar, RtcSnapshot};

pub fn rtc_graph_controls<'a>(
    client: &'a ClientSnapshot,
    graph: &str,
) -> Option<&'a SourceControlSnapshot> {
    let mut nodes = client.nodes.iter().filter(|node| node.name == graph);
    let node = nodes.next()?;
    if nodes.next().is_some() {
        return None;
    }
    client.controls_for(node.identity?)
}

#[derive(Clone, Debug, PartialEq)]
struct Binding {
    graph: String,
    source: NodeIdentity,
    prop_info_revision: u64,
    generation: u64,
    session_id: Option<String>,
}

impl Binding {
    fn new(graph: &str, controls: &SourceControlSnapshot, rtc: &RtcSnapshot) -> Self {
        Self {
            graph: graph.to_owned(),
            source: controls.source,
            prop_info_revision: controls.prop_info_revision,
            generation: rtc.generation,
            session_id: rtc.session_id.clone(),
        }
    }

    fn matches(&self, controls: &SourceControlSnapshot, rtc: &RtcSnapshot) -> bool {
        *self == Self::new(&self.graph, controls, rtc)
    }
}

/// The owner observation that a scalar proposal was edited against.
#[derive(Clone, Debug)]
pub struct RtcScalarProposal {
    pub key: PropertyKey,
    pub observed: RtcScalar,
    binding: Binding,
}

impl RtcScalarProposal {
    pub fn new(
        graph: &str,
        key: &PropertyKey,
        controls: &SourceControlSnapshot,
        rtc: &RtcSnapshot,
    ) -> Result<Self, String> {
        let binding = Binding::new(graph, controls, rtc);
        let info = property_info(controls, key)?;
        Ok(Self {
            key: key.clone(),
            observed: current_scalar(&binding, info, rtc)?.clone(),
            binding,
        })
    }

    pub fn validate(
        &self,
        graph: &str,
        controls: &SourceControlSnapshot,
        rtc: &RtcSnapshot,
    ) -> Result<(), String> {
        if graph != self.binding.graph || !self.binding.matches(controls, rtc) {
            return Err(
                "The graph or its property metadata changed. Select the target again.".into(),
            );
        }
        let info = property_info(controls, &self.key)?;
        if current_scalar(&self.binding, info, rtc)? != &self.observed {
            return Err("The observed value changed. Select the target again.".into());
        }
        Ok(())
    }
}

#[derive(Clone, Debug)]
struct Draft {
    value: PropertyValue,
    base: RtcScalar,
}

/// Draft state has no transport or automatic submission behavior.
#[derive(Default)]
pub struct RtcPropertyDrafts {
    binding: Option<Binding>,
    session_matches: bool,
    drafts: BTreeMap<PropertyKey, Draft>,
}

impl RtcPropertyDrafts {
    /// Bind to exact graph/node/schema/session identity. A lost fresh, matching
    /// owner observation discards drafts but retains the current binding.
    pub fn reconcile(
        &mut self,
        graph: &str,
        controls: &SourceControlSnapshot,
        rtc: &RtcSnapshot,
        session_matches: bool,
    ) {
        let binding = Binding::new(graph, controls, rtc);
        if self.binding.as_ref() != Some(&binding) || !owner_available(rtc, session_matches) {
            self.clear_drafts();
        }
        self.binding = Some(binding);
        self.session_matches = session_matches;
    }

    /// Project RTC observations and local drafts through the unchanged generic
    /// editor metadata. Direct native requests/results never enter this view.
    pub fn projected_controls(
        &self,
        controls: &SourceControlSnapshot,
        rtc: &RtcSnapshot,
        session_matches: bool,
    ) -> SourceControlSnapshot {
        let mut projection = controls.clone();
        let binding = self
            .binding
            .as_ref()
            .filter(|binding| binding.matches(controls, rtc));
        let values = binding.and_then(|binding| rtc.properties.get(&binding.graph));
        let editable = binding.is_some()
            && self.session_matches
            && owner_available(rtc, session_matches)
            && rtc
                .pending
                .as_ref()
                .is_none_or(|request| !request.command.is_mutation());
        for property in &mut projection.properties {
            property.draft = None;
            property.in_flight = None;
            property.last_result = None;
            let observed = values
                .and_then(|values| values.get(&property.info.name))
                .and_then(|value| observed_value(&property.info, value).ok());
            if let Some(value) = observed.as_ref() {
                property.observed = ObservedPropertyValue::Value(value.clone());
            } else if property.info.writable {
                // A native value is not evidence that the owner accepts this key.
                property.observed = ObservedPropertyValue::Unavailable;
            }
            property.info.writable =
                editable && writable_name(&property.info).is_ok() && observed.is_some();
            if let Some(draft) = binding.and_then(|_| self.drafts.get(&property.info.key)) {
                property.draft = Some(PropertyDraft {
                    value: draft.value.clone(),
                    submission_state: if values.and_then(|values| values.get(&property.info.name))
                        == Some(&draft.base)
                    {
                        DraftSubmissionState::ReadyToSubmit
                    } else {
                        DraftSubmissionState::NeedsValidation
                    },
                });
            }
        }
        projection
    }

    /// Stage an explicit value against its current owner observation. Staging
    /// does not submit, even when the requested value equals the observed value.
    pub fn stage(
        &mut self,
        key: &PropertyKey,
        value: PropertyValue,
        controls: &SourceControlSnapshot,
        rtc: &RtcSnapshot,
    ) -> Result<(), String> {
        let binding = self.validate_binding(controls, rtc, self.session_matches)?;
        if rtc
            .pending
            .as_ref()
            .is_some_and(|request| request.command.is_mutation())
        {
            return Err("Wait for the pending RTC request to finish.".into());
        }
        let info = property_info(controls, key)?;
        let current = current_scalar(binding, info, rtc)?;
        encode_value(info, &value, current)?;
        let base = self
            .drafts
            .get(key)
            .map(|draft| draft.base.clone())
            .unwrap_or_else(|| current.clone());
        self.drafts.insert(key.clone(), Draft { value, base });
        Ok(())
    }

    pub fn stage_text(
        &mut self,
        key: &PropertyKey,
        text: &str,
        controls: &SourceControlSnapshot,
        rtc: &RtcSnapshot,
    ) -> Result<(), String> {
        let binding = self.validate_binding(controls, rtc, self.session_matches)?;
        let info = property_info(controls, key)?;
        let scalar = RtcScalar::parse(current_scalar(binding, info, rtc)?.type_name(), text)?;
        self.stage(key, observed_value(info, &scalar)?, controls, rtc)
    }

    /// Construct one transaction after editing finishes or an explicit batch
    /// submission. Conflicts require an explicit rebase; this method neither
    /// changes nor submits drafts.
    pub fn command(
        &self,
        controls: &SourceControlSnapshot,
        rtc: &RtcSnapshot,
        session_matches: bool,
    ) -> Result<RtcCommand, String> {
        self.command_for(
            &self.drafts.keys().cloned().collect::<Vec<_>>(),
            controls,
            rtc,
            session_matches,
        )
    }

    /// Construct a transaction containing only explicitly completed edits.
    /// Other drafts, including unfinished or conflicting edits, remain local.
    pub(crate) fn command_for(
        &self,
        keys: &[PropertyKey],
        controls: &SourceControlSnapshot,
        rtc: &RtcSnapshot,
        session_matches: bool,
    ) -> Result<RtcCommand, String> {
        let binding = self.ready_binding(controls, rtc, session_matches)?;
        self.command_values(keys, controls, rtc, binding)
    }

    /// Validate an explicit transaction intent while its current automatic read
    /// finishes. The caller must revalidate through `command` before dispatch.
    pub(crate) fn command_during_observation(
        &self,
        controls: &SourceControlSnapshot,
        rtc: &RtcSnapshot,
        session_matches: bool,
    ) -> Result<RtcCommand, String> {
        if !rtc.pending_observation
            || rtc
                .pending
                .as_ref()
                .is_none_or(|request| request.command.is_mutation())
        {
            return Err("A routine RTC observation is required.".into());
        }
        let binding = self.validate_binding(controls, rtc, session_matches)?;
        self.command_values(
            &self.drafts.keys().cloned().collect::<Vec<_>>(),
            controls,
            rtc,
            binding,
        )
    }

    fn command_values(
        &self,
        keys: &[PropertyKey],
        controls: &SourceControlSnapshot,
        rtc: &RtcSnapshot,
        binding: &Binding,
    ) -> Result<RtcCommand, String> {
        if keys.is_empty() {
            return Err("No property edits to submit.".into());
        }
        let mut values = BTreeMap::new();
        for key in keys {
            let draft = self
                .drafts
                .get(key)
                .ok_or("The selected property has no pending edit.")?;
            let info = property_info(controls, key)?;
            let name = writable_name(info)?;
            let current = current_scalar(binding, info, rtc)?;
            if *current != draft.base {
                return Err(format!(
                    "{} changed at the RTC. Refresh or explicitly keep the draft before submitting.",
                    info.name
                ));
            }
            values.insert(name.to_owned(), encode_value(info, &draft.value, current)?);
        }
        Ok(RtcCommand::PropertiesSet {
            guard: None,
            graph: binding.graph.clone(),
            values,
        })
    }

    pub fn has_drafts(&self) -> bool {
        !self.drafts.is_empty()
    }

    pub fn proposed(&self, key: &PropertyKey) -> Option<&PropertyValue> {
        self.drafts.get(key).map(|draft| &draft.value)
    }

    /// Pending changes retain the exact key, owner value at edit start, and draft.
    pub fn changes(&self) -> impl Iterator<Item = (&PropertyKey, &RtcScalar, &PropertyValue)> {
        self.drafts
            .iter()
            .map(|(key, draft)| (key, &draft.base, &draft.value))
    }

    /// Missing observations and a replaced owner also invalidate draft bases.
    pub fn has_conflict(&self, rtc: &RtcSnapshot) -> bool {
        let Some(binding) = &self.binding else {
            return self.has_drafts();
        };
        if self.drafts.is_empty() {
            return false;
        }
        if binding.generation != rtc.generation || binding.session_id != rtc.session_id {
            return true;
        }
        self.drafts.iter().any(|(key, draft)| {
            let PropertyKey::Name(name) = key else {
                return true;
            };
            rtc.properties
                .get(&binding.graph)
                .and_then(|values| values.get(name))
                != Some(&draft.base)
        })
    }

    /// Explicitly retain all edited values against fresh owner observations.
    /// Validation is atomic: a failed rebase leaves every draft unchanged.
    pub fn rebase(
        &mut self,
        controls: &SourceControlSnapshot,
        rtc: &RtcSnapshot,
        session_matches: bool,
    ) -> Result<(), String> {
        let binding = self.ready_binding(controls, rtc, session_matches)?;
        let mut bases = BTreeMap::new();
        for (key, draft) in &self.drafts {
            let info = property_info(controls, key)?;
            let current = current_scalar(binding, info, rtc)?;
            encode_value(info, &draft.value, current)?;
            bases.insert(key.clone(), current.clone());
        }
        for (key, base) in bases {
            self.drafts.get_mut(&key).expect("validated draft").base = base;
        }
        Ok(())
    }

    pub(crate) fn clear_drafts(&mut self) {
        self.drafts.clear();
    }

    /// Remove one explicitly discarded or submitted edit without touching others.
    pub fn remove(&mut self, key: &PropertyKey) {
        self.drafts.remove(key);
    }

    fn ready_binding(
        &self,
        controls: &SourceControlSnapshot,
        rtc: &RtcSnapshot,
        session_matches: bool,
    ) -> Result<&Binding, String> {
        let binding = self.validate_binding(controls, rtc, session_matches)?;
        if rtc.pending.is_some() {
            return Err("Wait for the pending RTC request to finish.".into());
        }
        Ok(binding)
    }

    fn validate_binding(
        &self,
        controls: &SourceControlSnapshot,
        rtc: &RtcSnapshot,
        session_matches: bool,
    ) -> Result<&Binding, String> {
        let binding = self
            .binding
            .as_ref()
            .filter(|binding| binding.matches(controls, rtc))
            .ok_or("The selected graph, schema or RTC session changed.")?;
        if !self.session_matches || !owner_available(rtc, session_matches) {
            return Err("A fresh status from the matching RTC session is required.".into());
        }
        Ok(binding)
    }
}

fn owner_available(rtc: &RtcSnapshot, session_matches: bool) -> bool {
    session_matches && rtc.connected && rtc.fresh_status && rtc.session_id.is_some()
}

fn property_info<'a>(
    controls: &'a SourceControlSnapshot,
    key: &PropertyKey,
) -> Result<&'a PropInfoSnapshot, String> {
    controls
        .properties
        .iter()
        .find(|property| &property.info.key == key)
        .map(|property| &property.info)
        .ok_or_else(|| "The property is no longer advertised by this node.".into())
}

fn writable_name(info: &PropInfoSnapshot) -> Result<&str, String> {
    if !info.writable || info.role != PropertyRole::Value {
        return Err("This property is not an editable scalar value.".into());
    }
    match &info.key {
        PropertyKey::Name(name) if name == &info.name => Ok(name),
        _ => Err("RTC property edits require the exact advertised string key.".into()),
    }
}

fn current_scalar<'a>(
    binding: &Binding,
    info: &PropInfoSnapshot,
    rtc: &'a RtcSnapshot,
) -> Result<&'a RtcScalar, String> {
    let name = writable_name(info)?;
    let value = rtc
        .properties
        .get(&binding.graph)
        .and_then(|values| values.get(name))
        .ok_or_else(|| format!("The RTC has not reported {}.", info.name))?;
    observed_value(info, value)?;
    Ok(value)
}

/// Recover the editor value only when the owner scalar has compatible storage.
fn observed_value(info: &PropInfoSnapshot, scalar: &RtcScalar) -> Result<PropertyValue, String> {
    let value = match (&info.shape, scalar) {
        (PropertyShape::Boolean { .. }, RtcScalar::Bool(value)) => PropertyValue::Boolean(*value),
        (
            PropertyShape::Integer {
                storage: IntegerStorage::Int,
                ..
            },
            RtcScalar::Int(value),
        ) => PropertyValue::Integer(i64::from(*value)),
        (
            PropertyShape::Integer {
                storage: IntegerStorage::Long,
                ..
            },
            RtcScalar::Long(value),
        ) => PropertyValue::Integer(*value),
        (
            PropertyShape::Float {
                storage: FloatStorage::Float,
                ..
            },
            RtcScalar::Float(value),
        ) if value.is_finite() => PropertyValue::Float(f64::from(*value)),
        (
            PropertyShape::Float {
                storage: FloatStorage::Double,
                ..
            },
            RtcScalar::Double(value),
        ) if value.is_finite() => PropertyValue::Float(*value),
        (PropertyShape::Enumeration { .. }, RtcScalar::Int(value)) => {
            PropertyValue::Enumeration(*value)
        }
        (PropertyShape::Enumeration { .. }, RtcScalar::Long(value)) => PropertyValue::Enumeration(
            i32::try_from(*value)
                .map_err(|_| "The RTC enumeration is outside its advertised type.")?,
        ),
        (PropertyShape::Enumeration { .. }, RtcScalar::Id(value)) => PropertyValue::Enumeration(
            i32::try_from(*value)
                .map_err(|_| "The RTC enumeration is outside its advertised type.")?,
        ),
        (PropertyShape::String { .. }, RtcScalar::String(value)) => {
            PropertyValue::String(value.clone())
        }
        _ => {
            return Err(format!(
                "{} has an incompatible RTC scalar type.",
                info.name
            ));
        }
    };
    Ok(value)
}

/// Identify a writable scalar advertised by this node and observed from its RTC.
pub fn observed_rtc_control(info: &PropInfoSnapshot, observed: &RtcScalar) -> bool {
    writable_name(info).is_ok() && observed_value(info, observed).is_ok()
}

/// Validate an explicit scalar through the same declared type and constraints as the editor.
pub fn validate_rtc_scalar(
    info: &PropInfoSnapshot,
    observed: &RtcScalar,
    proposed: &RtcScalar,
) -> Result<(), String> {
    writable_name(info)?;
    let value = observed_value(info, proposed)?;
    if encode_value(info, &value, observed)? != *proposed {
        return Err("RTC scalar storage differs from its owner observation".into());
    }
    Ok(())
}

/// Validate generic engineering values against the exact owner's advertised
/// storage and constraints, using the same numeric checks as RTC editors.
pub fn validate_property_value(
    info: &PropInfoSnapshot,
    value: &PropertyValue,
) -> Result<(), String> {
    if !info.writable {
        return Err("The advertised property is read-only".into());
    }
    let storage = match &info.shape {
        PropertyShape::Boolean { .. } => RtcScalar::Bool(false),
        PropertyShape::Integer {
            storage: IntegerStorage::Int,
            ..
        }
        | PropertyShape::Enumeration { .. } => RtcScalar::Int(0),
        PropertyShape::Integer {
            storage: IntegerStorage::Long,
            ..
        } => RtcScalar::Long(0),
        PropertyShape::Float {
            storage: FloatStorage::Float,
            ..
        } => RtcScalar::Float(0.0),
        PropertyShape::Float {
            storage: FloatStorage::Double,
            ..
        } => RtcScalar::Double(0.0),
        PropertyShape::String { .. } => RtcScalar::String(String::new()),
    };
    encode_value(info, value, &storage).map(|_| ())
}

fn encode_value(
    info: &PropInfoSnapshot,
    value: &PropertyValue,
    observed: &RtcScalar,
) -> Result<RtcScalar, String> {
    observed_value(info, observed)?;
    let invalid = || {
        format!(
            "{} is outside its advertised type or constraints.",
            info.name
        )
    };
    match (&info.shape, value, observed) {
        (PropertyShape::Boolean { .. }, PropertyValue::Boolean(value), RtcScalar::Bool(_)) => {
            Ok(RtcScalar::Bool(*value))
        }
        (PropertyShape::Integer { constraint, .. }, PropertyValue::Integer(value), _) => {
            if constraint.minimum.is_some_and(|minimum| *value < minimum)
                || constraint.maximum.is_some_and(|maximum| *value > maximum)
            {
                return Err(invalid());
            }
            if let Some(step) = constraint.step {
                let origin = i128::from(constraint.minimum.unwrap_or(0));
                if step <= 0 || (i128::from(*value) - origin) % i128::from(step) != 0 {
                    return Err(invalid());
                }
            }
            match observed {
                RtcScalar::Int(_) => i32::try_from(*value)
                    .map(RtcScalar::Int)
                    .map_err(|_| invalid()),
                RtcScalar::Long(_) => Ok(RtcScalar::Long(*value)),
                _ => Err(invalid()),
            }
        }
        (PropertyShape::Float { constraint, .. }, PropertyValue::Float(value), _) => {
            if !value.is_finite() {
                return Err(invalid());
            }
            // The editor uses f64 for both floating storage types. Compare in
            // the advertised storage so Float(0.99) remains valid at max0.99
            // after its exact f32 value has been expanded for display.
            let normalize = |value: f64| match observed {
                RtcScalar::Float(_) => f64::from(value as f32),
                _ => value,
            };
            let normalized = normalize(*value);
            if !normalized.is_finite()
                || (*value != 0.0 && normalized == 0.0)
                || constraint
                    .minimum
                    .is_some_and(|minimum| minimum.is_nan() || normalized < normalize(minimum))
                || constraint
                    .maximum
                    .is_some_and(|maximum| maximum.is_nan() || normalized > normalize(maximum))
            {
                return Err(invalid());
            }
            let epsilon = match observed {
                RtcScalar::Float(_) => f64::from(f32::EPSILON),
                _ => f64::EPSILON,
            };
            if let Some(step) = constraint.step {
                let origin = normalize(constraint.minimum.unwrap_or(0.0));
                let step = normalize(step);
                let steps = (normalized - origin) / step;
                let grid_value = origin + steps.round() * step;
                let tolerance =
                    8.0 * epsilon * normalized.abs().max(origin.abs()).max(grid_value.abs());
                if !step.is_finite()
                    || step <= 0.0
                    || !steps.is_finite()
                    || !grid_value.is_finite()
                    || (normalized - grid_value).abs() > tolerance
                {
                    return Err(invalid());
                }
            }
            match observed {
                RtcScalar::Float(_) => Ok(RtcScalar::Float(normalized as f32)),
                RtcScalar::Double(_) => Ok(RtcScalar::Double(*value)),
                _ => Err(invalid()),
            }
        }
        (
            PropertyShape::Enumeration { choices, .. },
            PropertyValue::Enumeration(value),
            observed,
        ) if choices.iter().any(|choice| choice.value == *value) => match observed {
            RtcScalar::Int(_) => Ok(RtcScalar::Int(*value)),
            RtcScalar::Long(_) => Ok(RtcScalar::Long(i64::from(*value))),
            RtcScalar::Id(_) => u32::try_from(*value)
                .map(RtcScalar::Id)
                .map_err(|_| invalid()),
            _ => Err(invalid()),
        },
        (PropertyShape::String { .. }, PropertyValue::String(value), RtcScalar::String(_)) => {
            Ok(RtcScalar::String(value.clone()))
        }
        _ => Err(invalid()),
    }
}

#[cfg(test)]
mod tests;
