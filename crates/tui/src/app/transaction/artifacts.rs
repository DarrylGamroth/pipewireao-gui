use std::path::PathBuf;

use crossterm::event::KeyCode;
use pipewireao_gui::{
    artifact::{
        ArtifactPreview, ParameterBinding, catalog_matches_parameter,
        catalog_registration_arguments, validate_catalog_binding,
    },
    configuration::{CatalogArtifact, CatalogPage},
    rtc::RtcSnapshot,
};
use pipewireao_gui_native::{
    artifact_loader::{ArtifactJob, ImportResult, PreparedArtifact},
    configuration_service::{ConfigurationService, ServiceError},
};
use serde_json::{Value, json};

/// Only an artifact prepared for this exact connection can be staged.
pub struct StagedArtifact {
    pub prepared: Box<PreparedArtifact>,
    generation: u64,
    session: String,
}

impl StagedArtifact {
    pub fn belongs_to(&self, rtc: &RtcSnapshot) -> bool {
        rtc.generation == self.generation && rtc.session_id.as_deref() == Some(&self.session)
    }
}

enum Phase {
    Listing(Option<u64>),
    Choosing(CatalogPage),
    Import {
        path: String,
        hdu: String,
        entering_path: bool,
    },
    Registering,
    Fetching(String),
    Preparing(ArtifactJob),
}

pub struct ArtifactPicker {
    pub binding: ParameterBinding,
    generation: u64,
    session: String,
    label: String,
    service: ConfigurationService,
    phase: Phase,
    pub row: usize,
}

impl ArtifactPicker {
    pub fn new(binding: ParameterBinding, rtc: &RtcSnapshot, label: &str) -> Result<Self, String> {
        Self::with_service(binding, rtc, label, ConfigurationService::configured()?)
    }

    pub(in crate::app) fn with_service(
        binding: ParameterBinding,
        rtc: &RtcSnapshot,
        label: &str,
        service: ConfigurationService,
    ) -> Result<Self, String> {
        binding.validate()?;
        let mut picker = Self {
            binding,
            generation: rtc.generation,
            session: rtc
                .session_id
                .clone()
                .ok_or("RTC session identity is missing")?,
            label: label.to_owned(),
            service,
            phase: Phase::Listing(None),
            row: 0,
        };
        picker.list(None)?;
        Ok(picker)
    }

    pub fn belongs_to(&self, rtc: &RtcSnapshot) -> bool {
        rtc.generation == self.generation && rtc.session_id.as_deref() == Some(&self.session)
    }

    fn list(&mut self, after: Option<u64>) -> Result<(), String> {
        self.service
            .request("list", json!({"limit": 50, "after_sequence": after}))?;
        self.phase = Phase::Listing(after);
        self.row = 0;
        Ok(())
    }

    pub fn items(&self) -> &[CatalogArtifact] {
        match &self.phase {
            Phase::Choosing(page) => &page.items,
            _ => &[],
        }
    }

    pub fn message(&self) -> &str {
        match &self.phase {
            Phase::Listing(_) => "Loading artifacts…",
            Phase::Choosing(page) if page.items.is_empty() => {
                "No compatible artifacts on this page."
            }
            Phase::Choosing(_) => "",
            Phase::Import { .. } => "Enter FITS path and HDU.",
            Phase::Registering => "Registering FITS artifact…",
            Phase::Fetching(_) | Phase::Preparing(_) => "Preparing artifact…",
        }
    }

    pub fn import_fields(&self) -> Option<(&str, &str, bool)> {
        match &self.phase {
            Phase::Import {
                path,
                hdu,
                entering_path,
            } => Some((path, hdu, *entering_path)),
            _ => None,
        }
    }

    fn fetch(&mut self, id: String) -> Result<(), String> {
        self.service
            .request("get", json!({"id": id, "layout": self.binding.layout}))?;
        self.phase = Phase::Fetching(id);
        Ok(())
    }

    pub fn key(&mut self, key: KeyCode) -> Result<(), String> {
        if let Phase::Import {
            path,
            hdu,
            entering_path,
        } = &mut self.phase
        {
            match key {
                KeyCode::Enter if *entering_path && !path.is_empty() => *entering_path = false,
                KeyCode::Enter if !*entering_path => {
                    let number = hdu
                        .parse::<usize>()
                        .ok()
                        .filter(|number| *number > 0)
                        .ok_or("Enter a positive FITS HDU number.")?;
                    let path = std::path::Path::new(path);
                    self.service.request(
                        "register",
                        catalog_registration_arguments(path, number, &self.binding, &self.label),
                    )?;
                    self.phase = Phase::Registering;
                }
                KeyCode::Tab => *entering_path = !*entering_path,
                KeyCode::Char(ch) if !ch.is_control() => {
                    let input = if *entering_path { path } else { hdu };
                    if input.len() < 4096 {
                        input.push(ch);
                    }
                }
                KeyCode::Backspace => {
                    let input = if *entering_path { path } else { hdu };
                    input.pop();
                }
                _ => {}
            }
            return Ok(());
        }
        let Phase::Choosing(page) = &self.phase else {
            return Ok(());
        };
        match key {
            KeyCode::Up => self.row = self.row.saturating_sub(1),
            KeyCode::Down => self.row = (self.row + 1).min(page.items.len().saturating_sub(1)),
            KeyCode::PageDown if page.next_after_sequence.is_some() => {
                self.list(page.next_after_sequence)?
            }
            KeyCode::Home => self.list(None)?,
            KeyCode::Char('i') => {
                self.phase = Phase::Import {
                    path: String::new(),
                    hdu: String::new(),
                    entering_path: true,
                }
            }
            KeyCode::Enter if let Some(artifact) = page.items.get(self.row) => {
                self.fetch(artifact.id.clone())?;
            }
            _ => {}
        }
        Ok(())
    }

    pub fn poll(&mut self) -> Option<Result<Option<StagedArtifact>, String>> {
        if let Phase::Preparing(job) = &self.phase {
            return job.poll().map(|response| {
                response.and_then(|response| {
                    let ImportResult::Prepared(prepared) = response else {
                        return Err("Artifact preparation cancelled.".into());
                    };
                    Ok(Some(StagedArtifact {
                        prepared,
                        generation: self.generation,
                        session: self.session.clone(),
                    }))
                })
            });
        }
        self.service.poll().map(|response| {
            let result = response.map_err(|error| match error {
                ServiceError::Rejected(error) | ServiceError::Unavailable(error) => error,
            })?;
            self.receive(result)?;
            Ok(None)
        })
    }

    fn compatible(&self, artifact: &CatalogArtifact) -> bool {
        artifact
            .manifest
            .pointer("/scope/session_label")
            .and_then(Value::as_str)
            == Some(self.label.as_str())
            && catalog_matches_parameter(artifact, &self.binding)
    }

    fn receive(&mut self, result: Value) -> Result<(), String> {
        match &self.phase {
            Phase::Listing(after) => {
                let mut page: CatalogPage =
                    serde_json::from_value(result).map_err(|e| e.to_string())?;
                if page.items.len() > 100
                    || page
                        .next_after_sequence
                        .is_some_and(|next| Some(next) == *after)
                {
                    return Err("Invalid catalog page".into());
                }
                page.items.retain(|artifact| self.compatible(artifact));
                self.phase = Phase::Choosing(page);
            }
            Phase::Registering => {
                let artifact: CatalogArtifact =
                    serde_json::from_value(result).map_err(|e| e.to_string())?;
                if !self.compatible(&artifact) {
                    return Err(
                        "Registered artifact does not match the RTC parameter declaration".into(),
                    );
                }
                self.fetch(artifact.id)?;
            }
            Phase::Fetching(id) => {
                let artifact: CatalogArtifact =
                    serde_json::from_value(result.clone()).map_err(|e| e.to_string())?;
                if artifact.id != *id {
                    return Err("Owner returned a different artifact identity".into());
                }
                validate_catalog_binding(&artifact, &result, &self.binding, &self.label)?;
                let path = result
                    .get("prepared_path")
                    .and_then(Value::as_str)
                    .ok_or("Owner omitted prepared payload")?;
                let preview = ArtifactPreview {
                    file: artifact.label().to_owned(),
                    dataset: artifact.id.clone(),
                    source_type: "Float32".into(),
                    shape: self.binding.shape.clone(),
                    units: self.binding.units.clone(),
                    attributes: Default::default(),
                };
                self.phase = Phase::Preparing(ArtifactJob::catalog(
                    PathBuf::from(path),
                    self.binding.clone(),
                    preview,
                )?);
            }
            _ => return Err("Unexpected catalog response".into()),
        }
        Ok(())
    }
}
