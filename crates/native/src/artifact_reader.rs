//! Bounded readers for local scientific array artifacts.
//!
//! FITS dimensions retain logical `NAXIS1, NAXIS2, …` order. Values use
//! first-axis-fast storage; reading does not transpose or convert units.

use std::collections::BTreeMap;
use std::fs::{File, Metadata, OpenOptions};
use std::io::Read;
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use fitsio::FitsFile;
use fitsio::errors::Error;
use fitsio::hdu::{FitsHdu, HduInfo};
use fitsio::headers::ReadsKey;
use fitsio::images::ImageType;
use pipewireao_gui::fits_inspection::InspectionDataset;

const MAX_FILE_BYTES: u64 = 512 * 1024 * 1024;
const MAX_ELEMENTS: usize = 128 * 1024 * 1024;
const MAX_HDUS: usize = 1024;
const MAX_RANK: usize = 8;
const READ_CHUNK_ELEMENTS: usize = 64 * 1024;
const FITS_KEY_NOT_FOUND: i32 = 202;

/// Metadata for one supported array dataset within an artifact.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArtifactDataset {
    /// Physical dataset index; for FITS this is the zero-based HDU number.
    pub index: usize,
    /// Declared extension name, or a label identifying the HDU.
    pub name: String,
    /// Logical FITS dimensions, with the first axis varying fastest.
    pub shape: Vec<usize>,
    /// Number of array elements, validated with checked multiplication.
    pub element_count: usize,
    /// Declared units, without interpretation or conversion.
    pub units: Option<String>,
    /// Storage type before CFITSIO decodes scaling into `f64` values.
    pub source_type: String,
    /// Selected source metadata retained as provenance.
    pub attributes: BTreeMap<String, String>,
}

impl ArtifactDataset {
    /// Convert this image description and its ordered cards for display.
    pub fn into_inspection(self, header: Vec<String>) -> InspectionDataset {
        InspectionDataset {
            index: self.index,
            name: self.name,
            shape: self.shape,
            units: self.units,
            source_type: self.source_type,
            attributes: self.attributes,
            header,
        }
    }
}

/// An owned decoded array and its source provenance.
#[derive(Debug)]
pub struct ArrayArtifact {
    /// Canonical local source path.
    #[allow(dead_code)] // Used by the explicit importer tool.
    pub source_path: PathBuf,
    /// Validated metadata for the selected dataset.
    pub dataset: ArtifactDataset,
    /// Ordered header cards, collected only when reading for display.
    pub header: Vec<String>,
    /// Linear storage order, independent of logical axis order.
    #[allow(dead_code)] // Used by the explicit importer tool.
    pub layout: pipewireao_gui::artifact::ArrayLayout,
    /// Decoded values in the explicitly declared linear storage order.
    /// Strict artifact reads reject non-finite samples; inspection preserves them.
    pub values: Vec<f64>,
}

/// A format-independent boundary for local artifact inspection and reading.
pub trait ArtifactReader: Send {
    /// Inspect available array datasets without allocating their pixel data.
    fn inspect(&self, path: &Path) -> Result<Vec<ArtifactDataset>, String>;
    /// Read the selected physical dataset index from a newly opened source.
    /// FITS parameter import rejects all undefined or non-finite samples.
    fn read(&self, path: &Path, dataset_index: usize) -> Result<ArrayArtifact, String>;
    /// Read for display only. FITS preserves NaN/Inf with a 256 MiB decoded limit.
    /// The default retains strict import behavior for other formats.
    fn read_for_inspection(
        &self,
        path: &Path,
        dataset_index: usize,
    ) -> Result<ArrayArtifact, String> {
        self.read(path, dataset_index)
    }

    /// Decode for display, checking whether the caller cancelled between sections.
    fn read_for_inspection_until_cancelled(
        &self,
        path: &Path,
        dataset_index: usize,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<ArrayArtifact, String> {
        if cancelled() {
            return Err("FITS read cancelled".into());
        }
        self.read_for_inspection(path, dataset_index)
    }
}

/// Reader for ordinary, uncompressed FITS image HDUs.
#[derive(Default)]
pub struct FitsArtifactReader;

/// Select the reader for a supported local artifact filename.
pub fn reader_for(path: &Path) -> Result<Box<dyn ArtifactReader>, String> {
    let extension = path
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or_default();
    if ["fits", "fit", "fts"]
        .iter()
        .any(|supported| extension.eq_ignore_ascii_case(supported))
    {
        Ok(Box::new(FitsArtifactReader))
    } else {
        Err("Unsupported artifact format; select an uncompressed FITS file".to_owned())
    }
}

impl ArtifactReader for FitsArtifactReader {
    fn inspect(&self, path: &Path) -> Result<Vec<ArtifactDataset>, String> {
        let mut source = FitsSource::open(path)?;
        let mut datasets = Vec::new();
        for index in 0..source.hdu_count {
            if let Some(dataset) = inspect_image(&mut source.fits, index, source.metadata.len())? {
                datasets.push(dataset);
            }
        }
        source.check_unchanged()?;
        if datasets.is_empty() {
            return Err("FITS file contains no supported nonempty image HDUs".to_owned());
        }
        Ok(datasets)
    }

    fn read(&self, path: &Path, dataset_index: usize) -> Result<ArrayArtifact, String> {
        self.read_image(path, dataset_index, false, &|| false)
    }

    fn read_for_inspection(
        &self,
        path: &Path,
        dataset_index: usize,
    ) -> Result<ArrayArtifact, String> {
        self.read_for_inspection_until_cancelled(path, dataset_index, &|| false)
    }

    fn read_for_inspection_until_cancelled(
        &self,
        path: &Path,
        dataset_index: usize,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<ArrayArtifact, String> {
        self.read_image(path, dataset_index, true, cancelled)
    }
}

impl FitsArtifactReader {
    fn read_image(
        &self,
        path: &Path,
        dataset_index: usize,
        inspection: bool,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<ArrayArtifact, String> {
        if cancelled() {
            return Err("FITS read cancelled".into());
        }
        let mut source = FitsSource::open(path)?;
        if dataset_index >= source.hdu_count {
            return Err(format!("FITS HDU {dataset_index} is unavailable"));
        }
        let dataset = inspect_image(&mut source.fits, dataset_index, source.metadata.len())?
            .ok_or_else(|| format!("FITS HDU {dataset_index} is not a nonempty image"))?;

        if inspection
            && dataset.element_count
                > pipewireao_gui::fits_inspection::MAX_DECODED_BYTES / size_of::<f64>()
        {
            return Err("FITS image exceeds the 256 MiB decoded inspection limit".to_owned());
        }

        // inspect_image has selected this HDU through its keyword reads.
        let header = if inspection {
            read_header(&mut source.fits)?
        } else {
            Vec::new()
        };

        // FitsHdu's public metadata allows header validation before fitsio's
        // eager metadata reader allocates axes or table-column descriptions.
        // Its image read uses only the validated HDU identity and image kind.
        let mut c_shape = dataset.shape.clone();
        c_shape.reverse();
        let bitpix = dataset.attributes["BITPIX"]
            .parse::<i64>()
            .map_err(|error| format!("Invalid validated FITS BITPIX: {error}"))?;
        let hdu = FitsHdu {
            info: HduInfo::ImageInfo {
                shape: c_shape,
                image_type: image_type(bitpix)?,
            },
            number: dataset_index,
        };
        let mut values = Vec::new();
        values
            .try_reserve_exact(dataset.element_count)
            .map_err(|error| format!("Cannot allocate FITS array: {error}"))?;
        for start in (0..dataset.element_count).step_by(READ_CHUNK_ELEMENTS) {
            if cancelled() {
                return Err("FITS read cancelled".into());
            }
            let end = start
                .saturating_add(READ_CHUNK_ELEMENTS)
                .min(dataset.element_count);
            // CFITSIO applies BSCALE/BZERO while converting into f64. A
            // contiguous section retains native first-axis-fast FITS order.
            let chunk: Vec<f64> = hdu
                .read_section(&mut source.fits, start, end)
                .map_err(|error| format!("Cannot decode FITS HDU {dataset_index}: {error}"))?;
            if chunk.len() != end - start {
                return Err("FITS reader returned an unexpected element count".to_owned());
            }
            if !inspection && let Some(offset) = chunk.iter().position(|value| !value.is_finite()) {
                return Err(format!(
                    "FITS HDU {dataset_index} contains an undefined or non-finite value at element {}",
                    start + offset
                ));
            }
            values.extend(chunk);
        }
        source.check_unchanged()?;
        Ok(ArrayArtifact {
            source_path: source.path,
            dataset,
            header,
            layout: pipewireao_gui::artifact::ArrayLayout::ColumnMajor,
            values,
        })
    }
}

struct FitsSource {
    // Drop CFITSIO before the descriptor that pins the source inode.
    fits: FitsFile,
    file: File,
    path: PathBuf,
    metadata: Metadata,
    hdu_count: usize,
}

impl FitsSource {
    fn open(path: &Path) -> Result<Self, String> {
        let path = path
            .canonicalize()
            .map_err(|error| format!("Cannot resolve artifact path: {error}"))?;
        let mut file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
            .open(&path)
            .map_err(|error| format!("Cannot open FITS artifact: {error}"))?;
        let metadata = file
            .metadata()
            .map_err(|error| format!("Cannot inspect FITS file: {error}"))?;
        if !metadata.is_file() {
            return Err("FITS artifact must be a regular local file".to_owned());
        }
        if metadata.len() > MAX_FILE_BYTES {
            return Err("FITS file exceeds the 512 MiB input limit".to_owned());
        }
        if metadata.len() < 2880 || metadata.len() % 2880 != 0 {
            return Err("FITS file must contain complete 2880-byte records".to_owned());
        }
        // This envelope check rejects externally compressed files before
        // CFITSIO can decompress them into unbounded memory, even if renamed.
        let mut signature = [0; 8];
        file.read_exact(&mut signature)
            .map_err(|error| format!("Cannot read FITS signature: {error}"))?;
        if signature != *b"SIMPLE  " {
            return Err(
                "Select an ordinary uncompressed FITS file with a SIMPLE primary header".to_owned(),
            );
        }
        // The Linux native GUI already depends on PipeWire. Opening through
        // this pinned descriptor avoids path replacement and CFITSIO extended
        // filename syntax (filters, URLs, and bracketed selectors).
        let descriptor_path = PathBuf::from(format!("/proc/self/fd/{}", file.as_raw_fd()));
        let mut fits = FitsFile::open(descriptor_path)
            .map_err(|error| format!("Cannot open FITS data: {error}"))?;
        let hdu_count = fits
            .num_hdus()
            .map_err(|error| format!("Cannot inspect FITS HDUs: {error}"))?;
        if hdu_count == 0 || hdu_count > MAX_HDUS {
            return Err("FITS file must contain between 1 and 1024 HDUs".to_owned());
        }
        let source = Self {
            fits,
            file,
            path,
            metadata,
            hdu_count,
        };
        source.check_unchanged()?;
        Ok(source)
    }

    fn check_unchanged(&self) -> Result<(), String> {
        let current = self
            .file
            .metadata()
            .map_err(|error| format!("Cannot recheck FITS file: {error}"))?;
        if current.len() != self.metadata.len()
            || current
                .modified()
                .map_err(|error| format!("Cannot read FITS modification time: {error}"))?
                != self
                    .metadata
                    .modified()
                    .map_err(|error| format!("Cannot read FITS modification time: {error}"))?
        {
            return Err("FITS source changed while being read; select a stable file".to_owned());
        }
        Ok(())
    }
}

fn inspect_image(
    fits: &mut FitsFile,
    index: usize,
    file_bytes: u64,
) -> Result<Option<ArtifactDataset>, String> {
    let hdu = FitsHdu {
        info: HduInfo::AnyInfo,
        number: index,
    };
    if optional_key::<bool>(&hdu, fits, "ZIMAGE")?.unwrap_or(false)
        || optional_key::<bool>(&hdu, fits, "ZTABLE")?.unwrap_or(false)
    {
        return Err(format!("Compressed FITS HDU {index} is unsupported"));
    }
    let extension = optional_key::<String>(&hdu, fits, "XTENSION")?;
    if index > 0 && extension.as_deref().map(str::trim) != Some("IMAGE") {
        // Tables are not array datasets; do not allocate their column metadata.
        return Ok(None);
    }
    if index == 0 && !required_key::<bool>(&hdu, fits, "SIMPLE")? {
        return Err("FITS primary header does not declare SIMPLE = T".to_owned());
    }
    if optional_key::<bool>(&hdu, fits, "GROUPS")?.unwrap_or(false)
        || optional_key::<i64>(&hdu, fits, "PCOUNT")?.unwrap_or(0) != 0
        || optional_key::<i64>(&hdu, fits, "GCOUNT")?.unwrap_or(1) != 1
    {
        return Err(format!("FITS HDU {index} uses unsupported image groups"));
    }
    let rank = required_key::<i64>(&hdu, fits, "NAXIS")?;
    if rank == 0 {
        return Ok(None);
    }
    if !(1..=MAX_RANK as i64).contains(&rank) {
        return Err(format!(
            "FITS HDU {index} exceeds the supported rank of 1–8"
        ));
    }
    let bitpix = required_key::<i64>(&hdu, fits, "BITPIX")?;
    let source_type = match image_type(bitpix)? {
        ImageType::UnsignedByte => "U8",
        ImageType::Short => "I16",
        ImageType::Long => "I32",
        ImageType::LongLong => "I64",
        ImageType::Float => "F32",
        ImageType::Double => "F64",
        _ => return Err(format!("Unsupported FITS BITPIX {bitpix}")),
    };
    // fitsio does not expose a null mask and CFITSIO can otherwise return an
    // integer BLANK sentinel as an ordinary number. Reject the entire image.
    if optional_key::<String>(&hdu, fits, "BLANK")?.is_some() {
        return Err(format!(
            "FITS HDU {index} declares BLANK; undefined integer pixels are unsupported"
        ));
    }
    let mut header = BTreeMap::new();
    header.insert("BITPIX".to_owned(), bitpix.to_string());
    header.insert("NAXIS".to_owned(), rank.to_string());
    let mut shape = Vec::with_capacity(rank as usize);
    let mut element_count = 1usize;
    for axis in 1..=rank {
        let key = format!("NAXIS{axis}");
        let length = required_key::<i64>(&hdu, fits, &key)?;
        let length = usize::try_from(length)
            .ok()
            .filter(|length| *length > 0)
            .ok_or_else(|| format!("FITS HDU {index} has invalid {key}"))?;
        element_count = element_count
            .checked_mul(length)
            .filter(|count| *count <= MAX_ELEMENTS)
            .ok_or_else(|| format!("FITS HDU {index} exceeds the 128 Mi element limit"))?;
        header.insert(key, length.to_string());
        for prefix in ["CTYPE", "CUNIT"] {
            let key = format!("{prefix}{axis}");
            if let Some(value) = optional_key::<String>(&hdu, fits, &key)? {
                header.insert(key, value);
            }
        }
        shape.push(length);
    }
    let storage_bytes = (element_count as u64)
        .checked_mul(bitpix.unsigned_abs() / 8)
        .ok_or_else(|| format!("FITS HDU {index} byte count overflows"))?;
    if storage_bytes > file_bytes {
        return Err(format!(
            "FITS HDU {index} declares more image data than the source file contains"
        ));
    }
    let name = optional_key::<String>(&hdu, fits, "EXTNAME")?;
    let units = optional_key::<String>(&hdu, fits, "BUNIT")?;
    for (key, value) in [
        ("EXTNAME", &name),
        ("BUNIT", &units),
        ("XTENSION", &extension),
    ] {
        if let Some(value) = value {
            header.insert(key.to_owned(), value.clone());
        }
    }
    for key in ["BSCALE", "BZERO"] {
        if let Some(value) = optional_key::<f64>(&hdu, fits, key)? {
            if !value.is_finite() {
                return Err(format!("FITS HDU {index} has non-finite {key}"));
            }
            header.insert(key.to_owned(), value.to_string());
        }
    }
    Ok(Some(ArtifactDataset {
        index,
        name: name
            .filter(|name| !name.trim().is_empty())
            .unwrap_or_else(|| {
                if index == 0 {
                    "Primary HDU".to_owned()
                } else {
                    format!("HDU {index}")
                }
            }),
        shape,
        element_count,
        units,
        source_type: source_type.to_owned(),
        attributes: header,
    }))
}

fn read_header(fits: &mut FitsFile) -> Result<Vec<String>, String> {
    use fitsio::sys::{FLEN_CARD, ffghsp, ffgrec};
    use pipewireao_gui::fits_inspection::MAX_HEADER_CARDS;

    let mut count = 0;
    let mut available = 0;
    let mut status = 0;
    // SAFETY: fits is open and each output points to a valid integer.
    let raw = unsafe {
        let raw = fits.as_raw();
        ffghsp(raw, &mut count, &mut available, &mut status);
        raw
    };
    fitsio::errors::check_status(status)
        .map_err(|error| format!("Cannot read FITS header: {error}"))?;
    let count = (count.max(0) as usize).min(MAX_HEADER_CARDS);
    let mut cards = Vec::with_capacity(count);
    for index in 1..=count {
        let mut card = [0; FLEN_CARD as usize];
        // SAFETY: CFITSIO writes an 80-byte card plus its terminator.
        unsafe { ffgrec(raw, index as i32, card.as_mut_ptr(), &mut status) };
        fitsio::errors::check_status(status)
            .map_err(|error| format!("Cannot read FITS header card: {error}"))?;
        let bytes: Vec<u8> = card
            .into_iter()
            .take_while(|byte| *byte != 0)
            .map(|byte| byte as u8)
            .collect();
        cards.push(String::from_utf8_lossy(&bytes).trim_end().to_owned());
    }
    Ok(cards)
}

fn image_type(bitpix: i64) -> Result<ImageType, String> {
    match bitpix {
        8 => Ok(ImageType::UnsignedByte),
        16 => Ok(ImageType::Short),
        32 => Ok(ImageType::Long),
        64 => Ok(ImageType::LongLong),
        -32 => Ok(ImageType::Float),
        -64 => Ok(ImageType::Double),
        _ => Err(format!("Unsupported FITS BITPIX {bitpix}")),
    }
}

fn required_key<T: ReadsKey>(hdu: &FitsHdu, fits: &mut FitsFile, key: &str) -> Result<T, String> {
    hdu.read_key(fits, key)
        .map_err(|error| format!("Cannot read FITS HDU {} header {key}: {error}", hdu.number))
}

fn optional_key<T: ReadsKey>(
    hdu: &FitsHdu,
    fits: &mut FitsFile,
    key: &str,
) -> Result<Option<T>, String> {
    match hdu.read_key(fits, key) {
        Ok(value) => Ok(Some(value)),
        Err(Error::Fits(error)) if error.status == FITS_KEY_NOT_FOUND => Ok(None),
        Err(error) => Err(format!(
            "Cannot read FITS HDU {} header {key}: {error}",
            hdu.number
        )),
    }
}
