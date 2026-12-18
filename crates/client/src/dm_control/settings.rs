//! A controller can explain an offset but only the observed vector can authorize
//! displaying that explanation. No peer message enters the edit or write path.
use super::*;
use crate::client::{ClientSnapshot, ConnectionStatus};
use sha2::{Digest, Sha256};

pub const SHAPE_PROPERTY: &str = "pipewireao.ui.shape.v1";
pub const MAX_SETTINGS: usize = 16384;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ShapeSettings {
    session: String,
    serial: u64,
    binding: String,
    manual: Vec<f32>,
    coefficients: Vec<f32>,
    fourier: Vec<Option<FourierContribution>>,
}

impl ShapeSettings {
    pub fn decode(json: &str) -> Option<Self> {
        if json.len() > MAX_SETTINGS {
            return None;
        }
        serde_json::from_str(json).ok()
    }
    pub fn encode(&self) -> Option<String> {
        serde_json::to_string(self)
            .ok()
            .filter(|json| json.len() <= MAX_SETTINGS)
    }
    pub fn targets(&self, session: &str, serial: Option<u64>) -> bool {
        self.session == session && Some(self.serial) == serial
    }
}

pub(super) fn binding_digest(binding: &ShapeControlBinding) -> Result<String, String> {
    let mut hash = Sha256::new();
    serde_json::to_writer(&mut hash, binding).map_err(|e| e.to_string())?;
    Ok(format!("{:x}", hash.finalize()))
}

impl ShapeControl {
    pub(super) fn capture_settings(&self) -> Option<Box<ShapeSettings>> {
        let serial = self.source?.object_serial?;
        if self.manual.len() + self.coefficients.len() > MAX_SETTINGS / 2 {
            return None;
        }
        let settings = ShapeSettings {
            session: self.identity.as_ref()?.1.clone(),
            serial,
            binding: self.binding_digest.clone(),
            manual: self.manual.clone(),
            coefficients: self.coefficients.clone(),
            fourier: self.fourier.clone(),
        };
        settings.encode()?;
        Some(Box::new(settings))
    }

    pub fn issued_settings(&self) -> Option<Box<ShapeSettings>> {
        self.issued.as_ref()?.settings.clone()
    }

    // Only consider peer hints while adopting readback. A late marker can
    // arrive after its sample. An edit or source replacement ends that wait.
    pub fn sync_settings(&mut self, graph: &ClientSnapshot) {
        let Some(source) = self.source else { return };
        let Some((_, session)) = &self.identity else {
            return;
        };
        if !self.awaiting_settings
            || self.settings_revision == Some(graph.graph_revision)
            || self.issued.is_some()
            || self.latest.is_some()
            || self.needs_rebase
            || graph.connection_status != ConnectionStatus::Connected
            || graph.connection_generation != Some(source.connection_generation)
            || !same_offset(&self.draft, &self.observed)
        {
            return;
        }
        self.settings_revision = Some(graph.graph_revision);
        let candidates: Vec<_> = graph
            .nodes
            .iter()
            .filter_map(|node| {
                let id = node.identity?;
                if id.connection_generation != source.connection_generation
                    || id.object_serial.is_none()
                    || node.info_properties.get("pipewireao.rtc-control.profile")?
                        != "pipewireao.rtc.controller/1"
                {
                    return None;
                }
                let settings = ShapeSettings::decode(node.info_properties.get(SHAPE_PROPERTY)?)?;
                settings
                    .targets(session, source.object_serial)
                    .then_some(settings)
            })
            .collect();
        if candidates.is_empty() {
            return;
        }
        let mut found = None;
        for settings in candidates {
            if settings.binding != self.binding_digest || !self.matches_readback(&settings) {
                continue;
            }
            if found.as_ref().is_some_and(|other| other != &settings) {
                return;
            }
            found = Some(settings);
        }
        if let Some(settings) = found {
            self.manual = settings.manual;
            self.coefficients = settings.coefficients;
            self.fourier = settings.fourier;
            self.awaiting_settings = false;
        }
    }

    fn matches_readback(&mut self, settings: &ShapeSettings) -> bool {
        if settings.manual.len() != self.manual.len()
            || settings.coefficients.len() != self.coefficients.len()
            || settings.fourier.len() != self.fourier.len()
        {
            return false;
        }
        for ((basis, range), fourier) in self
            .binding
            .bases
            .iter()
            .zip(&self.ranges)
            .zip(&settings.fourier)
        {
            if settings.coefficients[range.clone()]
                .iter()
                .any(|v| !v.is_finite() || v.abs() > basis.coefficient_limit)
            {
                return false;
            }
            match (&basis.definition, fourier) {
                (BasisDefinition::Fourier(def), Some(v))
                    if def.frequencies.contains(&v.frequency)
                        && v.phase_degrees.is_finite()
                        && v.amplitude.abs() <= basis.coefficient_limit => {}
                (BasisDefinition::Fourier(_), _) | (_, Some(_)) => return false,
                _ => {}
            }
        }
        // Reuse the exact command-order composer, including controlled channels.
        let old_error = self.error.take();
        self.manual.clone_from(&settings.manual);
        self.coefficients.clone_from(&settings.coefficients);
        let previous = std::mem::replace(&mut self.fourier, settings.fourier.clone());
        self.compose();
        let valid = self.error.is_none()
            && same_offset(&self.draft, &self.observed)
            && same_offset(&self.manual, &settings.manual);
        self.error = old_error;
        self.fourier = previous;
        self.adopt_current();
        valid
    }
}
