//! FITS import checks using independent byte test inputs and production preparation.
#![allow(dead_code)]

use pipewireao_gui_native::artifact_loader;
use pipewireao_gui_native::artifact_reader;
#[path = "../src/fits_loader.rs"]
mod fits_loader;
#[path = "../src/live_fits_input.rs"]
mod live_fits_input;

use pipewireao_gui::schemas;

use artifact_loader::{ArtifactJob, ImportResult, PreparedArtifact};
use artifact_reader::{ArtifactReader, FitsArtifactReader};
use pipewireao_gui::artifact::{ArrayLayout, ParameterBinding};
use std::{
    fs,
    path::Path,
    thread,
    time::{Duration, Instant},
};

static STAGING: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[test]
fn parameter_staging_rejects_invalid_extents_and_payloads_before_creating_files() {
    for shape in [
        vec![],
        vec![0],
        vec![1; 9],
        vec![134_217_729],
        vec![u32::MAX; 8],
    ] {
        let binding = binding(&shape, ArrayLayout::RowMajor);
        let expected = binding.extent().unwrap_err();
        let actual = artifact_loader::stage_parameter_values(&binding, &[])
            .err()
            .unwrap();
        assert_eq!(actual, expected);
    }
    let binding = binding(&[2, 3], ArrayLayout::RowMajor);
    for values in [&[1.0_f32][..], &[1., 2., 3., 4., 5., f32::NAN][..]] {
        assert_eq!(
            artifact_loader::stage_parameter_values(&binding, values)
                .err()
                .unwrap(),
            "Offset shape or finite-value validation failed"
        );
    }
}

fn write_fits(path: &Path, shape: &[usize], bitpix: i32, extra: &[(&str, &str)], data: &[u8]) {
    let mut bytes = Vec::new();
    let mut card = |key: &str, value: &str| {
        let text = if key == "END" {
            "END".to_owned()
        } else {
            format!("{key:<8}= {value:>20}")
        };
        assert!(text.len() <= 80);
        bytes.extend(text.bytes());
        bytes.resize(bytes.len() + 80 - text.len(), b' ');
    };
    card("SIMPLE", "T");
    card("BITPIX", &bitpix.to_string());
    card("NAXIS", &shape.len().to_string());
    for (axis, length) in shape.iter().enumerate() {
        card(&format!("NAXIS{}", axis + 1), &length.to_string());
    }
    for (key, value) in extra {
        card(key, value);
    }
    card("END", "");
    bytes.resize(bytes.len().div_ceil(2880) * 2880, b' ');
    bytes.extend(data);
    bytes.resize(bytes.len().div_ceil(2880) * 2880, 0);
    fs::write(path, bytes).unwrap();
}

fn doubles(values: &[f64]) -> Vec<u8> {
    values
        .iter()
        .flat_map(|value| value.to_be_bytes())
        .collect()
}

fn binding(shape: &[u32], layout: ArrayLayout) -> ParameterBinding {
    ParameterBinding {
        title: "Test reconstructor".into(),
        graph: "test-graph".into(),
        parameter: "reconstructor".into(),
        shape: shape.to_vec(),
        layout,
        schema: crate::schemas::SHWFS_RECONSTRUCTOR_V1.into(),
        units: None,
    }
}

fn load(path: &Path, binding: ParameterBinding) -> Result<PreparedArtifact, String> {
    let job = ArtifactJob::load(path.to_owned(), 0, binding)?;
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(result) = job.poll() {
            return match result? {
                ImportResult::Prepared(artifact) => Ok(*artifact),
                _ => Err("Unexpected import event".into()),
            };
        }
        assert!(Instant::now() < deadline, "bounded importer did not finish");
        thread::sleep(Duration::from_millis(1));
    }
}

fn staged_values(artifact: &PreparedArtifact) -> Vec<f32> {
    let bytes = fs::read(artifact.file.path()).unwrap();
    assert_eq!(bytes.len() % 4, 0);
    bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|bytes| f32::from_le_bytes(*bytes))
        .collect()
}

#[test]
fn fits_reader_preserves_axis_order_storage_and_provenance() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("matrix.FITS");
    let values = [11., 21., 12., 22., 13., 23.];
    write_fits(
        &path,
        &[2, 3],
        -64,
        &[
            ("BUNIT", "'rad'"),
            ("CTYPE1", "'ACTUATOR'"),
            ("CUNIT1", "'index'"),
        ],
        &doubles(&values),
    );
    let reader = artifact_reader::reader_for(&path).unwrap();
    let datasets = reader.inspect(&path).unwrap();
    assert_eq!(datasets.len(), 1);
    assert_eq!(datasets[0].shape, [2, 3]);
    assert_eq!(datasets[0].element_count, 6);
    assert_eq!(datasets[0].source_type, "F64");
    assert_eq!(datasets[0].units.as_deref(), Some("rad"));
    assert_eq!(datasets[0].attributes["CTYPE1"], "ACTUATOR");
    assert_eq!(datasets[0].attributes["CUNIT1"], "index");
    let array = reader.read(&path, 0).unwrap();
    assert_eq!(array.values, values);
    assert_eq!(array.layout, ArrayLayout::ColumnMajor);
    assert_eq!(array.source_path, path.canonicalize().unwrap());
    assert!(reader.read(&path, 1).unwrap_err().contains("unavailable"));
}

#[test]
fn fits_reader_decodes_integer_scaling_once() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("scaled.fits");
    let bytes: Vec<_> = [1_i16, 2, 3, 4, 5, 6]
        .iter()
        .flat_map(|value| value.to_be_bytes())
        .collect();
    write_fits(
        &path,
        &[2, 3],
        16,
        &[("BSCALE", "2"), ("BZERO", "10")],
        &bytes,
    );
    let array = FitsArtifactReader.read(&path, 0).unwrap();
    assert_eq!(array.values, [12., 14., 16., 18., 20., 22.]);
    assert_eq!(array.dataset.source_type, "I16");
    assert_eq!(array.dataset.attributes["BSCALE"], "2");
    assert_eq!(array.dataset.attributes["BZERO"], "10");
}

#[test]
fn fits_reader_reads_across_chunk_boundary() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("chunked.fits");
    let values: Vec<_> = (0..257 * 257).map(|index| index as f64 - 32000.).collect();
    write_fits(&path, &[257, 257], -64, &[], &doubles(&values));
    assert_eq!(FitsArtifactReader.read(&path, 0).unwrap().values, values);
}

#[test]
fn fits_reader_rejects_invalid_envelopes_and_undefined_images() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("invalid.fits");
    fs::write(&path, b"SIMPLE  ").unwrap();
    assert!(
        FitsArtifactReader
            .inspect(&path)
            .unwrap_err()
            .contains("2880")
    );
    fs::write(&path, vec![0; 2880]).unwrap();
    assert!(
        FitsArtifactReader
            .inspect(&path)
            .unwrap_err()
            .contains("uncompressed")
    );
    write_fits(&path, &[1], -64, &[], &doubles(&[f64::NAN]));
    assert!(
        FitsArtifactReader
            .read(&path, 0)
            .unwrap_err()
            .contains("non-finite")
    );
    write_fits(&path, &[1], 16, &[("BLANK", "-1")], &(-1_i16).to_be_bytes());
    assert!(
        FitsArtifactReader
            .inspect(&path)
            .unwrap_err()
            .contains("BLANK")
    );
    write_fits(&path, &[1], -64, &[("ZIMAGE", "T")], &doubles(&[1.]));
    assert!(
        FitsArtifactReader
            .inspect(&path)
            .unwrap_err()
            .contains("Compressed")
    );
    assert!(artifact_reader::reader_for(&directory.path().join("matrix.npy")).is_err());
}

#[test]
fn fits_loader_roundtrip_layout_scaling_validation_and_cleanup() {
    let _guard = STAGING.lock().unwrap();
    // Serialize staging/cache access without mutating process environment.
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("matrix.fits");
    write_fits(
        &path,
        &[2, 3],
        -64,
        &[("BUNIT", "'rad'")],
        &doubles(&[11., 21., 12., 22., 13., 23.]),
    );
    for (layout, expected) in [
        (ArrayLayout::RowMajor, vec![11., 12., 13., 21., 22., 23.]),
        (ArrayLayout::ColumnMajor, vec![11., 21., 12., 22., 13., 23.]),
    ] {
        let prepared = load(&path, binding(&[2, 3], layout)).unwrap();
        assert_eq!(staged_values(&prepared), expected);
        assert_eq!(prepared.preview.shape, [2, 3]);
        assert_eq!(prepared.preview.units.as_deref(), Some("rad"));
        assert!(
            fs::metadata(prepared.file.path())
                .unwrap()
                .permissions()
                .readonly()
        );
        let staged = prepared.file.path().to_owned();
        drop(prepared);
        assert!(!staged.exists());
    }
    assert!(
        load(&path, binding(&[3, 2], ArrayLayout::RowMajor))
            .err()
            .unwrap()
            .contains("axes are never transposed")
    );
    let mut required_units = binding(&[2, 3], ArrayLayout::RowMajor);
    required_units.units = Some("nm".into());
    assert!(
        load(&path, required_units)
            .err()
            .unwrap()
            .contains("requires units")
    );
    write_fits(&path, &[1], -64, &[], &doubles(&[f64::MAX]));
    assert!(
        load(&path, binding(&[1], ArrayLayout::RowMajor))
            .err()
            .unwrap()
            .contains("finite Float32")
    );
    write_fits(
        &path,
        &[2, 3],
        16,
        &[("BSCALE", "2"), ("BZERO", "10")],
        &[1_i16, 2, 3, 4, 5, 6]
            .iter()
            .flat_map(|value| value.to_be_bytes())
            .collect::<Vec<_>>(),
    );
    let prepared = load(&path, binding(&[2, 3], ArrayLayout::RowMajor)).unwrap();
    assert_eq!(staged_values(&prepared), [12., 16., 20., 14., 18., 22.]);
    drop(prepared);
    let values: Vec<_> = (0..24).map(|index| index as f64).collect();
    write_fits(&path, &[2, 3, 4], -64, &[], &doubles(&values));
    let prepared = load(&path, binding(&[2, 3, 4], ArrayLayout::RowMajor)).unwrap();
    let expected: Vec<f32> = (0..2)
        .flat_map(|x| (0..3).flat_map(move |y| (0..4).map(move |z| (x + 2 * y + 6 * z) as f32)))
        .collect();
    assert_eq!(staged_values(&prepared), expected);
}

#[test]
fn live_reconstructor_fits_roundtrip_preserves_all_float32_bits() {
    // Reuse the cache-using loader test's staging lock to avoid parallel imports.
    let _guard = STAGING.lock().unwrap();
    let directory = tempfile::tempdir().unwrap();
    let raw = directory.path().join("original.f32le");
    let mut values: Vec<f32> = (0..221 * 376)
        .map(|index| ((index as f32) - 40000.) / 1024.)
        .collect();
    values[..4].copy_from_slice(&[-0.0, f32::from_bits(1), f32::MAX, -f32::MIN_POSITIVE]);
    let original: Vec<u8> = values
        .iter()
        .flat_map(|value| value.to_le_bytes())
        .collect();
    fs::write(&raw, &original).unwrap();
    for scale in [1.0_f32, 0.9] {
        let fits = directory.path().join(format!("matrix-{scale}.fits"));
        live_fits_input::make_fits(&raw, &fits, scale).unwrap();
        let prepared = load(&fits, binding(&[221, 376], ArrayLayout::RowMajor)).unwrap();
        let expected: Vec<u8> = values
            .iter()
            .flat_map(|value| (value * scale).to_le_bytes())
            .collect();
        assert_eq!(
            fs::read(prepared.file.path()).unwrap(),
            expected,
            "all staged Float32 bytes agree at scale {scale}"
        );
        assert_eq!(prepared.preview.shape, [221, 376]);
    }
}

#[test]
fn inspection_preserves_nonfinite_fits_samples_without_weakening_import() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("nonfinite.fits");
    let values = [1., f64::NAN, f64::INFINITY, f64::NEG_INFINITY, -2., 3.];
    write_fits(&path, &[2, 3], -64, &[], &doubles(&values));
    assert!(
        FitsArtifactReader
            .read(&path, 0)
            .unwrap_err()
            .contains("non-finite")
    );
    let array = FitsArtifactReader.read_for_inspection(&path, 0).unwrap();
    assert_eq!(array.dataset.shape, [2, 3]);
    assert_eq!(array.layout, ArrayLayout::ColumnMajor);
    assert_eq!(array.values[0], 1.);
    assert!(array.values[1].is_nan());
    assert_eq!(array.values[2], f64::INFINITY);
    assert_eq!(array.values[3], f64::NEG_INFINITY);
    assert_eq!(&array.values[4..], &[-2., 3.]);
    // A later strict read must still reject the same immutable file.
    assert!(
        FitsArtifactReader
            .read(&path, 0)
            .unwrap_err()
            .contains("non-finite")
    );
}

#[test]
fn inspection_rejects_oversized_decoded_array_before_allocating_samples() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("too-large.fits");
    let count = 256 * 1024 * 1024 / size_of::<f64>() + 1;
    write_fits(&path, &[count], 8, &[], &[1]);
    let file = fs::OpenOptions::new().write(true).open(&path).unwrap();
    file.set_len((2880 + count as u64).div_ceil(2880) * 2880)
        .unwrap();
    assert!(
        FitsArtifactReader
            .read_for_inspection(&path, 0)
            .unwrap_err()
            .contains("256 MiB")
    );
}

#[test]
fn asynchronous_inspection_reads_owned_values_without_rtc_staging() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("local.fits");
    write_fits(
        &path,
        &[2, 3],
        -64,
        &[],
        &doubles(&[1., 2., 3., 4., 5., f64::NAN]),
    );
    let job = fits_loader::FitsInspectionJob::load(egui::Context::default(), path, 0).unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(result) = job.poll() {
            let fits_loader::InspectionResult::Read(array) = result.unwrap() else {
                panic!("unexpected inspection result");
            };
            assert_eq!(array.dataset().shape, [2, 3]);
            break;
        }
        assert!(
            Instant::now() < deadline,
            "bounded inspection worker did not finish"
        );
        thread::sleep(Duration::from_millis(1));
    }
}
