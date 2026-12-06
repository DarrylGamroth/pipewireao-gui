//! Native background import and immutable staging for the path-based protocol.

use std::{
    fs::OpenOptions,
    io::{BufWriter, Write},
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
};

use crate::artifact_reader::{ArtifactDataset, reader_for};
use pipewireao_gui::{
    artifact::{ArrayLayout, ArtifactPreview, ParameterBinding, validate_catalog_binding},
    configuration::CatalogArtifact,
};
#[path = "artifact_staging.rs"]
mod staging;
pub use staging::{StagedFile, stage_parameter_command, stage_parameter_values};
use staging::{finish_staging, staging_file};

static IMPORT_ACTIVE: AtomicBool = AtomicBool::new(false);

pub struct PreparedArtifact {
    pub binding: ParameterBinding,
    pub preview: ArtifactPreview,
    pub file: Arc<StagedFile>,
}

impl PreparedArtifact {
    pub fn command(&self) -> pipewireao_gui::rtc::RtcCommand {
        pipewireao_gui::rtc::RtcCommand::Parameter {
            graph: self.binding.graph.clone(),
            parameter: self.binding.parameter.clone(),
            element_type: "F32_LE".into(),
            dimensions: self.binding.shape.clone(),
            schema: self.binding.schema.clone(),
            path: self.file.path().to_string_lossy().into_owned(),
        }
    }
}

pub enum ImportResult {
    Selection {
        path: PathBuf,
        datasets: Vec<ArtifactDataset>,
    },
    Prepared(Box<PreparedArtifact>),
    Cancelled,
}

/// One job; native GUI jobs can detach, while bridge jobs retain their workers.
pub struct ArtifactJob {
    events: mpsc::Receiver<Result<ImportResult, String>>,
    worker: Option<std::thread::JoinHandle<()>>,
    stop: Arc<AtomicBool>,
    join_on_drop: bool,
}

impl ArtifactJob {
    fn start(
        work: impl FnOnce(&AtomicBool) -> Result<ImportResult, String> + Send + 'static,
    ) -> Result<Self, String> {
        IMPORT_ACTIVE
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| "An artifact import is still finishing".to_owned())?;
        let (sender, events) = mpsc::sync_channel(1);
        struct Permit;
        impl Drop for Permit {
            fn drop(&mut self) {
                IMPORT_ACTIVE.store(false, Ordering::Release);
            }
        }
        let permit = Permit;
        let stop = Arc::new(AtomicBool::new(false));
        let worker_stop = Arc::clone(&stop);
        let worker = std::thread::Builder::new()
            .name("artifact-loader".into())
            .spawn(move || {
                let result = work(&worker_stop);
                drop(permit);
                let _ = sender.try_send(result);
            })
            .map_err(|error| error.to_string())?;
        Ok(Self {
            events,
            worker: Some(worker),
            stop,
            join_on_drop: false,
        })
    }

    pub fn choose_with(
        choose: impl FnOnce() -> Option<PathBuf> + Send + 'static,
    ) -> Result<Self, String> {
        Self::start(move |_| {
            let Some(path) = choose() else {
                return Ok(ImportResult::Cancelled);
            };
            let datasets = reader_for(&path)?.inspect(&path)?;
            Ok(ImportResult::Selection { path, datasets })
        })
    }

    // Shared with the importer integration tests.
    #[allow(dead_code)]
    pub fn load(path: PathBuf, dataset: usize, binding: ParameterBinding) -> Result<Self, String> {
        Self::start(move |_| {
            prepare(&path, dataset, binding)
                .map(|candidate| ImportResult::Prepared(Box::new(candidate)))
        })
    }

    /// Check the returned identity and declaration before opening an owner-prepared payload.
    pub fn prepare_catalog_response(
        result: serde_json::Value,
        id: &str,
        binding: ParameterBinding,
        session_label: &str,
    ) -> Result<Self, String> {
        let artifact: CatalogArtifact =
            serde_json::from_value(result.clone()).map_err(|error| error.to_string())?;
        if artifact.id != id {
            return Err("Owner returned a different artifact identity".into());
        }
        validate_catalog_binding(&artifact, &result, &binding, session_label)?;
        let path = result
            .get("prepared_path")
            .and_then(serde_json::Value::as_str)
            .ok_or("Owner omitted prepared payload")?;
        let preview = ArtifactPreview {
            file: format!("{} · {}", artifact.label(), artifact.id),
            dataset: "Stored artifact".into(),
            source_type: "Float32".into(),
            shape: binding.shape.clone(),
            units: binding.units.clone(),
            attributes: std::collections::BTreeMap::from([
                ("Artifact ID".into(), artifact.id),
                ("Content OID".into(), artifact.content_oid),
                ("Commit OID".into(), artifact.commit_oid),
                ("Object format".into(), artifact.object_format),
            ]),
        };
        Self::catalog(PathBuf::from(path), binding, preview)
    }

    /// Validate the owner's persistent immutable materialization off the UI thread.
    pub fn catalog(
        path: PathBuf,
        binding: ParameterBinding,
        preview: ArtifactPreview,
    ) -> Result<Self, String> {
        Self::start(move |stop| {
            use std::io::Read;
            let extent = binding.extent()?;
            if !path.is_absolute() {
                return Err("Catalog materialization path must be absolute".into());
            }
            let mut source = OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
                .open(&path)
                .map_err(|e| e.to_string())?;
            let metadata = source.metadata().map_err(|e| e.to_string())?;
            if !metadata.is_file()
                || metadata.len() != extent.byte_count()
                || !metadata.permissions().readonly()
            {
                return Err("Catalog materialization must be an immutable regular file with the declared extent".into());
            }
            let mut chunk = [0; 64 * 1024];
            let mut remaining = extent.byte_count();
            while remaining > 0 {
                if stop.load(Ordering::Acquire) {
                    return Ok(ImportResult::Cancelled);
                }
                let count = remaining.min(chunk.len() as u64) as usize;
                source
                    .read_exact(&mut chunk[..count])
                    .map_err(|e| e.to_string())?;
                if chunk[..count]
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .any(|bytes| !f32::from_le_bytes(*bytes).is_finite())
                {
                    return Err("Catalog payload contains non-finite Float32 values".into());
                }
                remaining -= count as u64;
            }
            Ok(ImportResult::Prepared(Box::new(PreparedArtifact {
                binding,
                preview,
                file: StagedFile::persistent(path),
            })))
        })
    }

    /// Join this bridge-owned job on every retirement path.
    #[allow(dead_code)] // Used by bridge hosts; native GUI keeps prompt detach.
    pub fn join_on_drop(&mut self) {
        self.join_on_drop = true;
    }

    pub fn poll(&self) -> Option<Result<ImportResult, String>> {
        match self.events.try_recv() {
            Ok(result) => Some(result),
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => {
                Some(Err("Artifact worker stopped before completion".into()))
            }
        }
    }
}

impl Drop for ArtifactJob {
    fn drop(&mut self) {
        if self.join_on_drop {
            self.stop.store(true, Ordering::Release);
        }
        if let Some(worker) = self.worker.take()
            && (self.join_on_drop || worker.is_finished())
        {
            let _ = worker.join();
        }
    }
}

#[allow(dead_code)]
fn prepare(
    path: &Path,
    dataset: usize,
    binding: ParameterBinding,
) -> Result<PreparedArtifact, String> {
    let extent = binding.extent()?;
    let array = reader_for(path)?.read(path, dataset)?;
    let shape: Vec<usize> = binding.shape.iter().map(|&value| value as usize).collect();
    if array.dataset.shape != shape {
        return Err(format!(
            "Image shape {:?} differs from target {:?}; axes are never transposed automatically",
            array.dataset.shape, shape
        ));
    }
    if let Some(units) = &binding.units
        && array.dataset.units.as_ref() != Some(units)
    {
        return Err(format!(
            "Target requires units {units:?}; file reports {:?}",
            array.dataset.units
        ));
    }
    let count = extent.element_count();
    if array.values.len() != count {
        return Err("Reader returned an inconsistent array extent".into());
    }
    let (mut file, _lock) = staging_file(extent.byte_count())?;
    {
        let mut writer = BufWriter::new(file.as_file_mut());
        for index in 0..count {
            let source_index = if binding.layout == array.layout {
                index
            } else {
                let mut remainder = index;
                let mut coordinates = [0_usize; 8];
                match binding.layout {
                    ArrayLayout::RowMajor => {
                        for axis in (0..shape.len()).rev() {
                            coordinates[axis] = remainder % shape[axis];
                            remainder /= shape[axis];
                        }
                    }
                    ArrayLayout::ColumnMajor => {
                        for axis in 0..shape.len() {
                            coordinates[axis] = remainder % shape[axis];
                            remainder /= shape[axis];
                        }
                    }
                }
                let mut stride = 1;
                let mut source = 0;
                match array.layout {
                    ArrayLayout::ColumnMajor => {
                        for axis in 0..shape.len() {
                            source += coordinates[axis] * stride;
                            stride *= shape[axis];
                        }
                    }
                    ArrayLayout::RowMajor => {
                        for axis in (0..shape.len()).rev() {
                            source += coordinates[axis] * stride;
                            stride *= shape[axis];
                        }
                    }
                }
                source
            };
            let value = array.values[source_index] as f32;
            if !value.is_finite() {
                return Err("Array cannot be represented as finite Float32 values".into());
            }
            writer
                .write_all(&value.to_le_bytes())
                .map_err(|error| error.to_string())?;
        }
        writer.flush().map_err(|error| error.to_string())?;
    }
    let file = finish_staging(file)?;
    let preview = ArtifactPreview {
        file: array.source_path.display().to_string(),
        dataset: array.dataset.name,
        source_type: array.dataset.source_type,
        shape: binding.shape.clone(),
        units: array.dataset.units,
        attributes: array.dataset.attributes,
    };
    Ok(PreparedArtifact {
        binding,
        preview,
        file,
    })
}

#[cfg(test)]
#[path = "artifact_loader/tests.rs"]
mod tests;
