use std::{
    fs,
    path::{Path, PathBuf},
};

use crossterm::event::KeyCode;
use pipewireao_gui::{
    artifact::{ParameterBinding, catalog_matches_parameter, catalog_registration_arguments},
    configuration::{CatalogArtifact, CatalogPage, catalog_list_arguments},
    rtc::RtcSnapshot,
};
use pipewireao_gui_native::{
    artifact_loader::{ArtifactJob, ImportResult, PreparedArtifact},
    artifact_reader::{ArtifactDataset, reader_for},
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
        catalog: CatalogPage,
        browser: FileBrowser,
        step: ImportStep,
    },
    Registering,
    Fetching(String),
    Preparing(ArtifactJob),
}

enum ImportStep {
    Browse,
    Path(String),
    Inspect(ArtifactJob),
    Hdu(PathBuf, Vec<ArtifactDataset>),
}

pub enum ArtifactImportView<'a> {
    Files(&'a FileBrowser),
    Path(&'a str),
    Inspecting,
    Hdu(&'a Path, &'a [ArtifactDataset]),
}

pub struct FileBrowser {
    pub directory: PathBuf,
    pub entries: Vec<FileEntry>,
}

pub struct FileEntry {
    pub path: PathBuf,
    pub directory: bool,
}

impl FileBrowser {
    fn read(directory: PathBuf) -> Result<Self, String> {
        let mut entries = fs::read_dir(&directory)
            .map_err(|error| format!("Cannot open {}: {error}", directory.display()))?
            .filter_map(|entry| {
                let entry = entry.ok()?;
                let kind = entry.file_type().ok()?;
                let path = entry.path();
                let directory = kind.is_dir();
                (directory || (kind.is_file() && reader_for(&path).is_ok()))
                    .then_some(FileEntry { path, directory })
            })
            .collect::<Vec<_>>();
        entries.sort_unstable_by(|a, b| {
            b.directory
                .cmp(&a.directory)
                .then_with(|| a.path.cmp(&b.path))
        });
        Ok(Self { directory, entries })
    }

    fn open(&mut self, path: PathBuf, step: &mut ImportStep) -> Result<(), String> {
        if path.is_dir() {
            *self = Self::read(path)?;
            *step = ImportStep::Browse;
        } else {
            *step = ImportStep::Inspect(ArtifactJob::choose_with(move || Some(path))?);
        }
        Ok(())
    }
}

pub struct ArtifactPicker {
    pub binding: ParameterBinding,
    generation: u64,
    session: String,
    label: String,
    service: ConfigurationService,
    phase: Phase,
    pub row: usize,
    pub(super) staged: bool,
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
            staged: false,
        };
        picker.list(None)?;
        Ok(picker)
    }

    pub fn belongs_to(&self, rtc: &RtcSnapshot) -> bool {
        rtc.generation == self.generation && rtc.session_id.as_deref() == Some(&self.session)
    }

    fn list(&mut self, after: Option<u64>) -> Result<(), String> {
        self.service
            .request("list", catalog_list_arguments(after))?;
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
            Phase::Import { .. } => "Inspecting FITS file…",
            Phase::Registering => "Registering FITS artifact…",
            Phase::Fetching(_) | Phase::Preparing(_) => "Preparing artifact…",
        }
    }

    pub fn import_view(&self) -> Option<ArtifactImportView<'_>> {
        let Phase::Import { browser, step, .. } = &self.phase else {
            return None;
        };
        Some(match step {
            ImportStep::Browse => ArtifactImportView::Files(browser),
            ImportStep::Path(path) => ArtifactImportView::Path(path),
            ImportStep::Inspect(_) => ArtifactImportView::Inspecting,
            ImportStep::Hdu(path, datasets) => ArtifactImportView::Hdu(path, datasets),
        })
    }

    pub fn choosing_catalog(&self) -> bool {
        matches!(self.phase, Phase::Choosing(_))
    }

    pub fn back(&mut self) -> bool {
        let Phase::Import { catalog, step, .. } = &mut self.phase else {
            return false;
        };
        self.row = 0;
        if matches!(step, ImportStep::Browse) {
            self.phase = Phase::Choosing(std::mem::take(catalog));
        } else {
            *step = ImportStep::Browse;
        }
        true
    }

    fn fetch(&mut self, id: String) -> Result<(), String> {
        self.service
            .request("get", json!({"id": id, "layout": self.binding.layout}))?;
        self.phase = Phase::Fetching(id);
        Ok(())
    }

    pub fn key(&mut self, key: KeyCode) -> Result<(), String> {
        if let Phase::Import { browser, step, .. } = &mut self.phase {
            match step {
                ImportStep::Browse => match key {
                    KeyCode::Up => self.row = self.row.saturating_sub(1),
                    KeyCode::Down => {
                        self.row = (self.row + 1).min(browser.entries.len().saturating_sub(1))
                    }
                    KeyCode::Left | KeyCode::Backspace => {
                        if let Some(parent) = browser.directory.parent() {
                            *browser = FileBrowser::read(parent.to_owned())?;
                            self.row = 0;
                        }
                    }
                    KeyCode::Char('p') => *step = ImportStep::Path(String::new()),
                    KeyCode::Enter if let Some(entry) = browser.entries.get(self.row) => {
                        browser.open(entry.path.clone(), step)?;
                        self.row = 0;
                    }
                    _ => {}
                },
                ImportStep::Path(path) => match key {
                    KeyCode::Enter if !path.is_empty() => {
                        browser.open(browser.directory.join(path.as_str()), step)?;
                        self.row = 0;
                    }
                    KeyCode::Char(ch) if !ch.is_control() && path.len() < 4096 => path.push(ch),
                    KeyCode::Backspace => {
                        path.pop();
                    }
                    _ => {}
                },
                ImportStep::Inspect(_) => {}
                ImportStep::Hdu(path, datasets) => match key {
                    KeyCode::Up => self.row = self.row.saturating_sub(1),
                    KeyCode::Down => {
                        self.row = (self.row + 1).min(datasets.len().saturating_sub(1))
                    }
                    KeyCode::Enter if let Some(dataset) = datasets.get(self.row) => {
                        let path = path.to_str().ok_or("The FITS path must be valid UTF-8")?;
                        self.service.request(
                            "register",
                            catalog_registration_arguments(
                                Path::new(path),
                                dataset.index + 1,
                                &self.binding,
                                &self.label,
                            ),
                        )?;
                        self.phase = Phase::Registering;
                    }
                    _ => {}
                },
            }
            return Ok(());
        }
        let Phase::Choosing(page) = &mut self.phase else {
            return Ok(());
        };
        match key {
            KeyCode::Up => self.row = self.row.saturating_sub(1),
            KeyCode::Down => self.row = (self.row + 1).min(page.items.len().saturating_sub(1)),
            KeyCode::PageDown if page.next_after_sequence.is_some() => {
                let cursor = page.next_after_sequence;
                self.list(cursor)?
            }
            KeyCode::Home => self.list(None)?,
            KeyCode::Char('i') => {
                let directory = std::env::current_dir().map_err(|error| error.to_string())?;
                let browser = FileBrowser::read(directory)?;
                self.phase = Phase::Import {
                    catalog: std::mem::take(page),
                    browser,
                    step: ImportStep::Browse,
                };
                self.row = 0;
            }
            KeyCode::Enter if let Some(artifact) = page.items.get(self.row) => {
                let id = artifact.id.clone();
                self.fetch(id)?;
            }
            _ => {}
        }
        Ok(())
    }

    pub fn poll(&mut self) -> Option<Result<Option<StagedArtifact>, String>> {
        if let Phase::Import { step, .. } = &mut self.phase {
            let ImportStep::Inspect(job) = step else {
                return None;
            };
            return job.poll().map(|result| match result {
                Ok(ImportResult::Selection { path, datasets }) => {
                    *step = ImportStep::Hdu(path, datasets);
                    self.row = 0;
                    Ok(None)
                }
                result => {
                    *step = ImportStep::Browse;
                    Err(result
                        .err()
                        .unwrap_or_else(|| "FITS inspection cancelled.".into()))
                }
            });
        }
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
                self.phase = Phase::Preparing(ArtifactJob::prepare_catalog_response(
                    result,
                    id,
                    self.binding.clone(),
                    &self.label,
                )?);
            }
            _ => return Err("Unexpected catalog response".into()),
        }
        Ok(())
    }
}
