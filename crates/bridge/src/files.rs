//! Connection-owned bounded uploads and native read-only FITS inspection.
//!
//! Upload reservations cap disk at the native reader's 512 MiB file limit,
//! both per connection and across this process. Decoded reservations cap owned
//! f64 samples at the shared inspection limit (256 MiB) across this process.
//! At most eight files and one decoded dataset are retained per connection.

use crate::artifact_reader::reader_for;
use pipewireao_gui::{
    file_transfer::{self, FileId, FileRequest, FileResponse, MAX_FILE_BYTES, MAX_FILES},
    fits_inspection::MAX_DECODED_BYTES,
};
use std::{
    collections::HashMap,
    fs::{File, Metadata},
    io::{Read, Write},
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::{
        Arc, LazyLock,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

const TRANSFER_IDLE_TIMEOUT: Duration = Duration::from_secs(30);
static RESERVED_DISK: AtomicU64 = AtomicU64::new(0);
static RESERVED_DECODED: AtomicU64 = AtomicU64::new(0);
static FILE_SEQUENCE: AtomicU64 = AtomicU64::new(1);
static FILE_ID_MASK: LazyLock<Result<u64, String>> = LazyLock::new(|| {
    let mut bits = [0; 8];
    File::open("/dev/urandom")
        .and_then(|mut source| source.read_exact(&mut bits))
        .map_err(|e| format!("Cannot create file identity: {e}"))?;
    Ok(u64::from_le_bytes(bits))
});

fn next_file_id() -> Result<FileId, String> {
    let mask = FILE_ID_MASK.as_ref().copied().map_err(Clone::clone)?;
    // Multiplication by an odd integer, rotation and XOR form a bijection.
    // Process-unique serials therefore cannot rebind a retired file identity.
    // At most one serial maps to zero, so this loop takes at most two steps.
    loop {
        let serial = FILE_SEQUENCE
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |value| {
                value.checked_add(1)
            })
            .map_err(|_| "File identity space exhausted")?;
        let id = serial.wrapping_mul(0x9e37_79b9_7f4a_7c15).rotate_left(19) ^ mask;
        if id != 0 {
            return Ok(id);
        }
    }
}

struct Reservation {
    counter: &'static AtomicU64,
    bytes: u64,
}
impl Reservation {
    fn acquire(counter: &'static AtomicU64, bytes: u64, limit: u64) -> Result<Self, String> {
        counter
            .try_update(Ordering::AcqRel, Ordering::Acquire, |current| {
                current.checked_add(bytes).filter(|total| *total <= limit)
            })
            .map_err(|_| {
                "File service resource limit reached; close unused files or datasets".to_owned()
            })?;
        Ok(Self { counter, bytes })
    }
}
impl Drop for Reservation {
    fn drop(&mut self) {
        self.counter.fetch_sub(self.bytes, Ordering::AcqRel);
    }
}

/// Native lease on an immutable completed upload and its disk reservation.
/// The service lends this handle only after verifying upload completion.
pub struct CompletedFile {
    file: tempfile::NamedTempFile,
    display_name: String,
    bytes: u64,
    received: u64,
    completed: Option<Metadata>,
    upload_deadline: Instant,
    _disk: Reservation,
    _directory: Arc<tempfile::TempDir>,
}

impl CompletedFile {
    /// Private native source path, retained until the last lease is dropped.
    pub fn path(&self) -> &Path {
        self.file.path()
    }
}

struct DecodedDataset {
    file_id: FileId,
    values: Vec<f64>,
    next_offset: usize,
    deadline: Instant,
    _memory: Reservation,
}

/// One service belongs to exactly one backend WebSocket connection.
#[derive(Default)]
pub struct FileService {
    files: HashMap<FileId, Arc<CompletedFile>>,
    decoded: Option<DecodedDataset>,
    directory: Option<Arc<tempfile::TempDir>>,
}

impl FileService {
    /// Construct an empty service without creating files or decoding samples.
    pub fn new() -> Self {
        Self::default()
    }

    /// Execute one bounded request. File operations never register RTC artifacts.
    pub fn process(&mut self, request: FileRequest) -> Result<FileResponse, String> {
        self.expire_stalled(Instant::now());
        file_transfer::validate_request(&request)?;
        match request {
            FileRequest::Begin {
                display_name,
                bytes,
            } => self.begin(display_name, bytes),
            FileRequest::Chunk {
                file_id,
                offset,
                payload,
            } => {
                let file = self
                    .files
                    .get_mut(&file_id)
                    .ok_or("Unknown file identity")?;
                if file.completed.is_some() {
                    return Err("File upload is already complete".into());
                }
                let file = Arc::get_mut(file).ok_or("File upload is already leased")?;
                if offset != file.received {
                    return Err("File chunks must be contiguous and ordered".into());
                }
                let received = offset
                    .checked_add(payload.len() as u64)
                    .filter(|end| *end <= file.bytes)
                    .ok_or("File chunk exceeds declared size")?;
                if let Err(error) = file.file.write_all(&payload) {
                    // A partially written chunk cannot be retried against an
                    // unchanged cursor. Retire the failed identity completely.
                    self.files.remove(&file_id);
                    return Err(format!("Cannot write uploaded file: {error}"));
                }
                file.received = received;
                file.upload_deadline = Instant::now() + TRANSFER_IDLE_TIMEOUT;
                Ok(FileResponse::Uploaded {
                    file_id,
                    bytes: received,
                })
            }
            FileRequest::Finish { file_id } => {
                let file = self
                    .files
                    .get_mut(&file_id)
                    .ok_or("Unknown file identity")?;
                if file.completed.is_some() {
                    return Err("File upload is already complete".into());
                }
                let file = Arc::get_mut(file).ok_or("File upload is already leased")?;
                if file.received != file.bytes {
                    return Err("File upload is incomplete".into());
                }
                file.file
                    .flush()
                    .map_err(|e| format!("Cannot finish uploaded file: {e}"))?;
                let metadata = file.file.as_file().metadata().map_err(|e| e.to_string())?;
                if metadata.len() != file.bytes {
                    return Err("Uploaded file size changed".into());
                }
                file.completed = Some(metadata);
                self.completed_path(file_id)?;
                Ok(FileResponse::Finished { file_id })
            }
            FileRequest::Inspect { file_id } => {
                let path = self.completed_path(file_id)?;
                let datasets = reader_for(&path)?
                    .inspect(&path)?
                    .into_iter()
                    .map(|dataset| dataset.into_inspection(Vec::new()))
                    .collect();
                let response = FileResponse::Inspected {
                    file_id,
                    display_name: self.files[&file_id].display_name.clone(),
                    datasets,
                };
                // Admit bounded metadata before handing it to the transport.
                file_transfer::encode_response(&response)?;
                self.completed_path(file_id)?;
                Ok(response)
            }
            FileRequest::ReadDataset {
                file_id,
                dataset: index,
            } => {
                let path = self.completed_path(file_id)?;
                let reader = reader_for(&path)?;
                let metadata = reader
                    .inspect(&path)?
                    .into_iter()
                    .find(|d| d.index == index)
                    .ok_or_else(|| format!("FITS HDU {index} is unavailable"))?;
                let bytes = metadata
                    .element_count
                    .checked_mul(size_of::<f64>())
                    .filter(|bytes| *bytes <= MAX_DECODED_BYTES)
                    .ok_or("FITS image exceeds the 256 MiB decoded inspection limit")?;
                // Release the previous owned array before allocating its replacement.
                self.decoded = None;
                let memory = Reservation::acquire(
                    &RESERVED_DECODED,
                    bytes as u64,
                    MAX_DECODED_BYTES as u64,
                )?;
                let array = reader.read_for_inspection(&path, index)?;
                if array.values.len() != metadata.element_count || array.dataset != metadata {
                    return Err("FITS dataset changed while being read".into());
                }
                self.completed_path(file_id)?;
                let response = FileResponse::Dataset {
                    file_id,
                    dataset: array.dataset.into_inspection(array.header),
                    count: array.values.len() as u64,
                };
                file_transfer::encode_response(&response)?;
                self.decoded = Some(DecodedDataset {
                    file_id,
                    values: array.values,
                    next_offset: 0,
                    deadline: Instant::now() + TRANSFER_IDLE_TIMEOUT,
                    _memory: memory,
                });
                Ok(response)
            }
            FileRequest::ReadValues {
                file_id,
                offset,
                count,
            } => {
                self.completed_path(file_id)?;
                let decoded = self
                    .decoded
                    .as_mut()
                    .filter(|d| d.file_id == file_id)
                    .ok_or("No decoded dataset for this file identity")?;
                let start = usize::try_from(offset).map_err(|_| "Value offset is too large")?;
                if start != decoded.next_offset {
                    return Err("FITS value chunks must be read in order".into());
                }
                let end = start
                    .checked_add(count)
                    .filter(|end| *end <= decoded.values.len())
                    .ok_or("Value range exceeds the decoded dataset")?;
                let mut payload = Vec::with_capacity(count * size_of::<f64>());
                for value in &decoded.values[start..end] {
                    payload.extend_from_slice(&value.to_le_bytes());
                }
                // The response owns the final chunk, so the full decoded array
                // and its quota can be released before the transport sends it.
                if end == decoded.values.len() {
                    self.decoded = None;
                } else {
                    decoded.next_offset = end;
                    decoded.deadline = Instant::now() + TRANSFER_IDLE_TIMEOUT;
                }
                Ok(FileResponse::Values {
                    file_id,
                    offset,
                    payload,
                })
            }
            FileRequest::Close { file_id } => {
                self.files.remove(&file_id);
                self.release_dataset(file_id);
                Ok(FileResponse::Closed { file_id })
            }
            FileRequest::ReleaseDataset { file_id } => {
                self.release_dataset(file_id);
                let file_available = self.completed_path(file_id).is_ok();
                if !file_available {
                    self.files.remove(&file_id);
                }
                Ok(FileResponse::ReleasedDataset {
                    file_id,
                    file_available,
                })
            }
        }
    }

    fn release_dataset(&mut self, file_id: FileId) {
        if self.decoded.as_ref().is_some_and(|d| d.file_id == file_id) {
            self.decoded = None;
        }
    }

    pub(super) fn next_deadline(&self) -> Option<Instant> {
        self.files
            .values()
            .filter(|file| file.completed.is_none())
            .map(|file| file.upload_deadline)
            .chain(self.decoded.as_ref().map(|decoded| decoded.deadline))
            .min()
    }

    pub(super) fn expire_stalled(&mut self, now: Instant) {
        self.files
            .retain(|_, file| file.completed.is_some() || file.upload_deadline > now);
        if self
            .decoded
            .as_ref()
            .is_some_and(|decoded| decoded.deadline <= now)
        {
            self.decoded = None;
        }
    }

    fn begin(&mut self, display_name: String, bytes: u64) -> Result<FileResponse, String> {
        if self.files.len() >= MAX_FILES {
            return Err("At most eight uploaded files may be retained".into());
        }
        // Validate the operator's format choice, without using it as a path.
        reader_for(Path::new(&display_name))?;
        let reserved = self.files.values().map(|file| file.bytes).sum::<u64>();
        if reserved
            .checked_add(bytes)
            .is_none_or(|total| total > MAX_FILE_BYTES)
        {
            return Err("Connection file reservations exceed 512 MiB".into());
        }
        let disk = Reservation::acquire(&RESERVED_DISK, bytes, MAX_FILE_BYTES)?;
        if self.directory.is_none() {
            self.directory = Some(Arc::new(
                tempfile::Builder::new()
                    .prefix("pipewireao-files-")
                    .tempdir()
                    .map_err(|e| format!("Cannot create private upload directory: {e}"))?,
            ));
        }
        let file = tempfile::Builder::new()
            .prefix("upload-")
            .suffix(".fits")
            .tempfile_in(self.directory.as_ref().unwrap().path())
            .map_err(|e| format!("Cannot create uploaded file: {e}"))?;
        // IDs disclose neither filenames nor native paths. Every lookup stays
        // scoped to this connection, including while native leases survive it.
        let file_id = next_file_id()?;
        self.files.insert(
            file_id,
            Arc::new(CompletedFile {
                file,
                display_name,
                bytes,
                received: 0,
                completed: None,
                upload_deadline: Instant::now() + TRANSFER_IDLE_TIMEOUT,
                _disk: disk,
                _directory: Arc::clone(self.directory.as_ref().unwrap()),
            }),
        );
        Ok(FileResponse::Begun { file_id })
    }

    /// Resolve only a completed identity owned by this connection. This native
    /// path is internal input for inspection/import and is never sent remotely.
    pub(crate) fn completed_path(&self, file_id: FileId) -> Result<PathBuf, String> {
        Ok(self.completed_file(file_id)?.path().to_path_buf())
    }

    /// Keep a verified upload and its quota alive across Close or disconnect
    /// while an already authorized native importer is still reading it.
    pub(crate) fn completed_file(&self, file_id: FileId) -> Result<Arc<CompletedFile>, String> {
        let file = self.files.get(&file_id).ok_or("Unknown file identity")?;
        let original = file.completed.as_ref().ok_or("File upload is incomplete")?;
        let current = std::fs::symlink_metadata(file.file.path())
            .map_err(|e| format!("Cannot verify uploaded file: {e}"))?;
        let pinned = file.file.as_file().metadata().map_err(|e| e.to_string())?;
        for metadata in [&current, &pinned] {
            if !metadata.is_file()
                || metadata.dev() != original.dev()
                || metadata.ino() != original.ino()
                || metadata.len() != original.len()
                || metadata.mtime() != original.mtime()
                || metadata.mtime_nsec() != original.mtime_nsec()
                || metadata.ctime() != original.ctime()
                || metadata.ctime_nsec() != original.ctime_nsec()
            {
                return Err("Uploaded file changed after completion".into());
            }
        }
        Ok(Arc::clone(file))
    }
}

#[cfg(test)]
mod tests;
