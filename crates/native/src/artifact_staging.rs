//! Immutable native parameter staging shared by native GUI and bridge controls.
use pipewireao_gui::{artifact::ParameterBinding, rtc::RtcCommand};
use std::{
    fs::{self, OpenOptions},
    io::{BufWriter, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
use tempfile::NamedTempFile;
const CACHE_LIMIT: u64 = 1024 * 1024 * 1024;

/// Kept independently of GUI attachment until the owner has finished reading.
#[derive(Debug)]
pub struct StagedFile {
    file: Option<NamedTempFile>,
    path: PathBuf,
    retain: AtomicBool,
    pub(crate) settings: Option<String>,
}

impl StagedFile {
    /// The file always contains just the raw ndarray. Editor metadata stays
    /// with this one operation until the native response is known.
    pub fn attach_settings(
        file: &mut Arc<Self>,
        settings: Option<Box<pipewireao_gui::dm_control::ShapeSettings>>,
    ) {
        if let Some(staged) = Arc::get_mut(file) {
            staged.settings = settings.and_then(|settings| settings.encode());
        }
    }

    pub(super) fn persistent(path: PathBuf) -> Arc<Self> {
        Arc::new(Self {
            file: None,
            path,
            retain: AtomicBool::new(false),
            settings: None,
        })
    }
    #[cfg(any(test, feature = "test-support"))]
    pub fn test_file() -> Arc<Self> {
        finish_staging(tempfile::NamedTempFile::new().unwrap()).unwrap()
    }
    pub fn path(&self) -> &Path {
        &self.path
    }
    pub fn retain_on_drop(&self, retain: bool) {
        self.retain.store(retain, Ordering::Release);
    }
}

impl Drop for StagedFile {
    fn drop(&mut self) {
        if self.retain.load(Ordering::Acquire)
            && let Some(file) = self.file.take()
        {
            // An unknown request may still be using this pathname. Never unlink it.
            let _ = file.keep();
        }
    }
}

/// Stage a GUI-authored vector using the same immutable native parameter files.
/// This is control-side work, never RTC frame processing.
pub fn stage_parameter_values(
    binding: &ParameterBinding,
    values: &[f32],
) -> Result<Arc<StagedFile>, String> {
    let extent = binding.extent()?;
    let count = extent.element_count();
    if values.len() != count || values.iter().any(|v| !v.is_finite()) {
        return Err("Offset shape or finite-value validation failed".into());
    }
    let (mut file, _lock) = staging_file(extent.byte_count())?;
    {
        let mut writer = BufWriter::new(file.as_file_mut());
        for value in values {
            writer
                .write_all(&value.to_le_bytes())
                .map_err(|e| e.to_string())?;
        }
        writer.flush().map_err(|e| e.to_string())?;
    }
    finish_staging(file)
}

pub fn stage_parameter_command(
    binding: ParameterBinding,
    values: &[f32],
) -> Result<(RtcCommand, Arc<StagedFile>), String> {
    let file = stage_parameter_values(&binding, values)?;
    let command = RtcCommand::Parameter {
        graph: binding.graph,
        parameter: binding.parameter,
        element_type: "F32_LE".into(),
        dimensions: binding.shape,
        schema: binding.schema,
        path: file.path().to_string_lossy().into_owned(),
    };
    Ok((command, file))
}

pub(super) fn staging_file(expected_bytes: u64) -> Result<(NamedTempFile, std::fs::File), String> {
    let directory = cache_directory()?;
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(directory.join(".lock"))
        .map_err(|error| error.to_string())?;
    if !lock
        .metadata()
        .map_err(|error| error.to_string())?
        .is_file()
    {
        return Err("Invalid artifact cache lock".into());
    }
    lock.try_lock()
        .map_err(|_| "Artifact cache is busy".to_owned())?;
    let mut bytes = 0_u64;
    let mut files = 0;
    for entry in fs::read_dir(&directory).map_err(|error| error.to_string())? {
        let entry = entry.map_err(|error| error.to_string())?;
        let metadata = fs::symlink_metadata(entry.path()).map_err(|error| error.to_string())?;
        if !metadata.is_file() {
            return Err("Artifact cache contains a non-file entry".into());
        }
        bytes = bytes
            .checked_add(metadata.len())
            .ok_or("Artifact cache extent overflow")?;
        files += 1;
        if files >= 64 {
            return Err(
                "Artifact cache contains too many retained files; inspect it before removing them"
                    .into(),
            );
        }
    }
    if bytes + expected_bytes > CACHE_LIMIT {
        return Err(
            "Artifact cache exceeds 1 GiB; inspect retained unknown requests before removing files"
                .into(),
        );
    }
    let file = tempfile::Builder::new()
        .prefix("parameter-")
        .suffix(".f32le")
        .tempfile_in(&directory)
        .map_err(|error| error.to_string())?;
    Ok((file, lock))
}

pub(super) fn finish_staging(file: NamedTempFile) -> Result<Arc<StagedFile>, String> {
    file.as_file()
        .sync_all()
        .map_err(|error| error.to_string())?;
    let mut permissions = file
        .as_file()
        .metadata()
        .map_err(|error| error.to_string())?
        .permissions();
    permissions.set_readonly(true);
    file.as_file()
        .set_permissions(permissions)
        .map_err(|error| error.to_string())?;
    let path = file.path().to_owned();
    Ok(Arc::new(StagedFile {
        file: Some(file),
        path,
        retain: AtomicBool::new(false),
        settings: None,
    }))
}

fn cache_directory() -> Result<PathBuf, String> {
    let base = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".cache")))
        .filter(|path| path.is_absolute())
        .ok_or("An absolute user cache directory is required")?;
    let directory = base.join("pipewireao-gui-artifacts");
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&directory)
        .map_err(|error| error.to_string())?;
    let metadata = fs::symlink_metadata(&directory).map_err(|error| error.to_string())?;
    // The directory, unlike an input artifact, must be private to this user.
    let current_uid = rustix::process::getuid().as_raw();
    if !metadata.is_dir() || metadata.uid() != current_uid || metadata.mode() & 0o077 != 0 {
        return Err("Artifact cache must be a private, owned directory (mode 700)".into());
    }
    Ok(directory)
}
