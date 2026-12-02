//! Local validation test input conversion, never an RTC graph or lifecycle authority.

use fitsio::{
    FitsFile,
    images::{ImageDescription, ImageType},
};
use std::{fs, path::Path};

/// Write a known row-major F32_LE 221×376 reconstructor as ordinary FITS.
/// FITS storage is first-axis-fast; logical axes retain their declared order.
pub fn make_fits(raw: &Path, output: &Path, scale: f32) -> Result<(), String> {
    const ROWS: usize = 221;
    const COLS: usize = 376;
    if !scale.is_finite() {
        return Err("Test input scale must be finite".into());
    }
    let metadata = fs::metadata(raw).map_err(|error| error.to_string())?;
    if !metadata.is_file() || metadata.len() != (ROWS * COLS * 4) as u64 {
        return Err("Expected exactly 221×376 row-major F32_LE values".into());
    }
    let bytes = fs::read(raw).map_err(|error| error.to_string())?;
    if bytes.len() != ROWS * COLS * 4 {
        return Err("Raw test input extent changed while reading".into());
    }
    let mut column_major = Vec::with_capacity(ROWS * COLS);
    for column in 0..COLS {
        for row in 0..ROWS {
            let offset = (row * COLS + column) * 4;
            let value = f32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap()) * scale;
            if !value.is_finite() {
                return Err("Test input values must remain finite Float32".into());
            }
            column_major.push(value);
        }
    }
    // fitsio's safe image API uses C dimension order and reverses it for NAXISn.
    let description = ImageDescription {
        data_type: ImageType::Float,
        dimensions: &[COLS, ROWS],
    };
    let mut fits = FitsFile::create(output)
        .with_custom_primary(&description)
        .open()
        .map_err(|error| error.to_string())?;
    fits.primary_hdu()
        .and_then(|hdu| hdu.write_image(&mut fits, &column_major))
        .map_err(|error| error.to_string())?;
    Ok(())
}
