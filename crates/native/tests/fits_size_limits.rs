//! Exercise the inspection and export bounds with padded FITS files.

use std::{
    fs::{self, File, OpenOptions},
    io::{Seek, SeekFrom, Write},
    path::Path,
};

use fitsio::{
    FitsFile,
    images::{ImageDescription, ImageType},
};
use pipewireao_gui::{
    export,
    fits_export::{MAX_ARRAY_BYTES, encode_fits, write_fits},
    fits_inspection::{FitsInspectionPanel, InspectionArray},
    view_panel::PanelContent,
};
use pipewireao_gui_native::artifact_reader::reader_for;

const RECORD_BYTES: u64 = 2880;
const MIB: u64 = 1024 * 1024;

fn write_header(file: &mut File, cards: &[&str]) {
    let mut header = [b' '; RECORD_BYTES as usize];
    for (card, field) in cards
        .iter()
        .copied()
        .chain(std::iter::once("END"))
        .zip(header.as_chunks_mut::<80>().0)
    {
        field[..card.len()].copy_from_slice(card.as_bytes());
    }
    file.write_all(&header).unwrap();
}

fn float_image(path: &Path, shape: &[u64]) -> File {
    let mut file = File::create(path).unwrap();
    let rank = format!("NAXIS   = {:>20}", shape.len());
    let axes: Vec<_> = shape
        .iter()
        .enumerate()
        .map(|(axis, extent)| format!("NAXIS{}  = {extent:>20}", axis + 1))
        .collect();
    let mut cards = vec![
        "SIMPLE  =                    T",
        "BITPIX  =                  -32",
        &rank,
    ];
    cards.extend(axes.iter().map(String::as_str));
    cards.push("EXTEND  =                    T");
    write_header(&mut file, &cards);
    let image_bytes = shape.iter().product::<u64>() * 4;
    file.set_len(RECORD_BYTES + image_bytes.div_ceil(RECORD_BYTES) * RECORD_BYTES)
        .unwrap();
    file
}

fn append_byte_table(file: &mut File, offset: u64, file_bytes: u64) {
    file.seek(SeekFrom::Start(offset)).unwrap();
    let rows = format!("NAXIS2  = {:>20}", file_bytes - offset - RECORD_BYTES);
    write_header(
        file,
        &[
            "XTENSION= 'BINTABLE'",
            "BITPIX  =                    8",
            "NAXIS   =                    2",
            "NAXIS1  =                    1",
            &rows,
            "PCOUNT  =                    0",
            "GCOUNT  =                    1",
            "TFIELDS =                    1",
            "TTYPE1  = 'VALUE   '",
            "TFORM1  = '1B      '",
        ],
    );
    file.set_len(file_bytes).unwrap();
}

fn click_export(array: InspectionArray) -> (Option<export::PendingExport>, egui::FullOutput) {
    let mut panel = FitsInspectionPanel::new();
    panel.set_datasets("test.fits".into(), vec![array.dataset().clone()]);
    panel.adopt_array(array).unwrap();
    let context = egui::Context::default();
    context.global_style_mut(|style| style.animation_time = 0.0);
    export::set_available(&context);
    let mut frame = |click: Option<egui::Pos2>| {
        let events = click.map_or_else(Vec::new, |position| {
            vec![
                egui::Event::PointerMoved(position),
                egui::Event::PointerButton {
                    pos: position,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
                egui::Event::PointerButton {
                    pos: position,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                },
            ]
        });
        let mut output = context.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(750.0, 900.0),
                )),
                events,
                ..Default::default()
            },
            |ui| {
                assert!(panel.show_content(ui, PanelContent::Settings).is_empty());
            },
        );
        output.textures_delta.clear();
        output
    };
    let position = |output: egui::FullOutput, text| {
        output
            .shapes
            .into_iter()
            .find_map(|shape| match shape.shape {
                egui::Shape::Text(shape) if shape.galley.text() == text => {
                    Some(shape.pos + shape.galley.rect.center().to_vec2())
                }
                _ => None,
            })
            .unwrap()
    };
    let section = position(frame(None), "Export");
    frame(Some(section));
    let button = position(frame(None), "Export FITS…");
    let output = frame(Some(button));
    (export::take(&context), output)
}

#[test]
fn catalog_skips_unsupported_image_hdus_and_rejects_a_malformed_sibling() {
    let directory = tempfile::tempdir().unwrap();
    let source = directory.path().join("mixed.fits");
    let image = ImageDescription {
        data_type: ImageType::UnsignedByte,
        dimensions: &[1],
    };
    let unsupported = ImageDescription {
        data_type: ImageType::UnsignedByte,
        dimensions: &[1; 9],
    };
    let mut file = FitsFile::create(&source)
        .with_custom_primary(&image)
        .open()
        .unwrap();
    file.primary_hdu()
        .unwrap()
        .write_image(&mut file, &[17u8])
        .unwrap();
    file.create_image("RANK9", &unsupported)
        .unwrap()
        .write_image(&mut file, &[0u8])
        .unwrap();
    file.create_image("USABLE", &image)
        .unwrap()
        .write_image(&mut file, &[42u8])
        .unwrap();
    drop(file);

    let reader = reader_for(&source).unwrap();
    let catalog = reader.inspect(&source).unwrap();
    assert_eq!(
        catalog
            .iter()
            .map(|dataset| dataset.index)
            .collect::<Vec<_>>(),
        [0, 2]
    );
    assert_eq!(
        reader.read_for_inspection(&source, 0).unwrap().values,
        [17.]
    );
    assert_eq!(
        reader.read_for_inspection(&source, 2).unwrap().values,
        [42.]
    );
    assert!(
        reader
            .read_for_inspection(&source, 1)
            .unwrap_err()
            .contains("supported rank of 1–8")
    );

    // A malformed trailing HDU must not turn into an apparently valid prefix.
    let mut file = OpenOptions::new().append(true).open(&source).unwrap();
    write_header(
        &mut file,
        &["XTENSION= 'IMAGE   '", "BITPIX  =                   12"],
    );
    assert!(
        reader
            .inspect(&source)
            .unwrap_err()
            .contains("Cannot inspect FITS HDU 3")
    );

    let source = directory.path().join("unsupported.fits");
    let mut file = FitsFile::create(&source)
        .with_custom_primary(&unsupported)
        .open()
        .unwrap();
    file.primary_hdu()
        .unwrap()
        .write_image(&mut file, &[0u8])
        .unwrap();
    drop(file);
    let error = reader.inspect(&source).unwrap_err();
    assert!(error.contains("no supported nonempty image HDUs"));
    assert!(error.contains("HDU 0 exceeds the supported rank of 1–8"));
}

#[test]
fn inspection_exports_physical_axes_coordinates_pixels_and_ordered_source_cards() {
    let directory = tempfile::tempdir().unwrap();
    let source = directory.path().join("source.fits");
    let exported = directory.path().join("exported.fits");
    let reader = reader_for(&source).unwrap();
    for (shape, axes, coordinates, expected) in [
        (&[3][..], &[1][..], &[][..], &[0., 1., 2.][..]),
        (
            &[2, 3][..],
            &[1, 2][..],
            &[][..],
            &[0., 1., 2., 3., 4., 5.][..],
        ),
        (
            &[2, 3, 4][..],
            &[3, 2, 1][..],
            &[1][..],
            &[1., 7., 13., 19., 3., 9., 15., 21., 5., 11., 17., 23.][..],
        ),
        (
            &[2, 3, 2, 2][..],
            &[1, 2, 3, 4][..],
            &[1, 1][..],
            &[18., 19., 20., 21., 22., 23.][..],
        ),
    ] {
        let dimensions: Vec<_> = shape.iter().rev().copied().collect();
        let mut file = FitsFile::create(&source)
            .overwrite()
            .with_custom_primary(&ImageDescription {
                data_type: ImageType::Double,
                dimensions: &dimensions,
            })
            .open()
            .unwrap();
        let hdu = file.primary_hdu().unwrap();
        hdu.write_key(&mut file, "OBJECT", "Fixture target")
            .unwrap();
        hdu.write_key(&mut file, "CRVAL1", 123.0).unwrap();
        for card in [c"HISTORY First entry", c"HISTORY Second entry"] {
            let mut status = 0;
            // SAFETY: The primary HDU is open and the card is NUL-terminated.
            unsafe { fitsio::sys::ffprec(file.as_raw(), card.as_ptr(), &mut status) };
            fitsio::errors::check_status(status).unwrap();
        }
        hdu.write_image(
            &mut file,
            &(0..shape.iter().product::<usize>())
                .map(|value| value as f64)
                .collect::<Vec<_>>(),
        )
        .unwrap();
        drop(file);

        let decoded = reader.read_for_inspection(&source, 0).unwrap();
        let header = decoded.header.clone();
        assert!(header.iter().any(|card| card.starts_with("OBJECT ")));
        assert!(header.iter().any(|card| card.starts_with("CRVAL1 ")));
        assert_eq!(
            header
                .iter()
                .filter(|card| card.starts_with("HISTORY "))
                .map(String::as_str)
                .collect::<Vec<_>>(),
            ["HISTORY First entry", "HISTORY Second entry"]
        );
        let mut array = InspectionArray::new(
            decoded.dataset.into_inspection(decoded.header),
            decoded.values,
        )
        .unwrap();
        if shape.len() == 3 {
            array.set_axes([2, 1, 0]).unwrap();
        }
        for (position, &coordinate) in coordinates.iter().enumerate() {
            array.set_coordinate(position + 2, coordinate).unwrap();
        }
        let request = click_export(array).0.unwrap().request;
        fs::write(&exported, encode_fits(&request).unwrap()).unwrap();
        let mut file = FitsFile::open(&exported).unwrap();
        let primary = file.primary_hdu().unwrap();
        assert_eq!(primary.read_image::<Vec<f64>>(&mut file).unwrap(), expected);
        assert!(primary.read_key::<String>(&mut file, "CRVAL1").is_err());
        let table = file.hdu("PROPERTIES").unwrap();
        let json: Vec<u8> = table.read_col(&mut file, "JSON_UTF8").unwrap();
        let document: serde_json::Value = serde_json::from_slice(&json).unwrap();
        let properties = &document["properties"];
        assert_eq!(properties["dataset"]["shape"], serde_json::json!(shape));
        assert_eq!(properties["dataset"]["header"], serde_json::json!(header));
        assert_eq!(properties["axis_order"], serde_json::json!(axes));
        assert_eq!(
            properties["selected_coordinates"],
            serde_json::json!(coordinates)
        );
    }
}

#[test]
#[ignore = "decodes a 256 MiB cube and exports a 64 MiB plane"]
fn fits_inspection_and_plane_export_at_size_limits() {
    let directory = tempfile::tempdir().unwrap();
    let source = directory.path().join("cube.fits");
    let shape = [2048, 4096, 4];
    let plane_samples = shape[0] * shape[1];
    let mut file = float_image(&source, &shape);
    let cube_bytes = file.metadata().unwrap().len();
    assert_eq!(cube_bytes, 134_222_400);

    for (index, value) in [
        (0, 12.0_f32),
        (3 * plane_samples - 1, -5.0),
        (2 * plane_samples, 3.5),
    ] {
        file.seek(SeekFrom::Start(RECORD_BYTES + index * 4))
            .unwrap();
        file.write_all(&value.to_be_bytes()).unwrap();
    }

    let reader = reader_for(&source).unwrap();
    let at_file_limit = 512 * MIB / RECORD_BYTES * RECORD_BYTES;
    append_byte_table(&mut file, cube_bytes, at_file_limit);
    assert_eq!(reader.inspect(&source).unwrap().len(), 1);
    let decoded = reader.read_for_inspection(&source, 0).unwrap();
    assert_eq!(decoded.dataset.shape, [2048, 4096, 4]);
    assert_eq!(
        decoded.values.len() * size_of::<f64>(),
        (256 * MIB) as usize
    );
    assert_eq!(decoded.values[0], 12.0);

    let mut array = InspectionArray::new(
        decoded.dataset.into_inspection(decoded.header),
        decoded.values,
    )
    .unwrap();
    array.set_coordinate(2, 2).unwrap();
    let request = click_export(array).0.unwrap().request;
    assert_eq!(request.array.bytes.len(), (64 * MIB) as usize);
    let output = encode_fits(&request).unwrap();
    assert_eq!(output.len(), 67_118_400);
    let saved = directory.path().join("plane.fits");
    fs::write(&saved, output).unwrap();
    let mut saved = FitsFile::open(saved).unwrap();
    let primary = saved.primary_hdu().unwrap();
    assert_eq!(saved.num_hdus().unwrap(), 2);
    assert_eq!(primary.read_key::<i32>(&mut saved, "BITPIX").unwrap(), -64);
    assert_eq!(primary.read_key::<i32>(&mut saved, "NAXIS").unwrap(), 2);
    assert_eq!(primary.read_key::<i32>(&mut saved, "NAXIS1").unwrap(), 2048);
    assert_eq!(primary.read_key::<i32>(&mut saved, "NAXIS2").unwrap(), 4096);
    let plane_samples = plane_samples as usize;
    assert_eq!(
        primary.read_section::<Vec<f64>>(&mut saved, 0, 2).unwrap(),
        [3.5, 0.0]
    );
    assert_eq!(
        primary
            .read_section::<Vec<f64>>(&mut saved, plane_samples - 1, plane_samples)
            .unwrap(),
        [-5.0]
    );
    let table = saved.hdu("PROPERTIES").unwrap();
    let json: Vec<u8> = table.read_col(&mut saved, "JSON_UTF8").unwrap();
    let properties: serde_json::Value = serde_json::from_slice(&json).unwrap();
    assert_eq!(
        properties["properties"]["selected_coordinates"],
        serde_json::json!([2])
    );
    assert_eq!(
        properties["properties"]["dataset"]["shape"],
        serde_json::json!(shape)
    );
    drop(request);

    append_byte_table(&mut file, cube_bytes, at_file_limit + RECORD_BYTES);
    assert_eq!(
        reader.inspect(&source).unwrap_err(),
        "FITS file exceeds the 512 MiB input limit"
    );

    let oversized_hdu = directory.path().join("oversized-hdu.fits");
    let decoded_limit = 256 * MIB / size_of::<f64>() as u64;
    float_image(&oversized_hdu, &[decoded_limit + 1]);
    assert_eq!(
        reader.inspect(&oversized_hdu).unwrap()[0].element_count as u64,
        decoded_limit + 1
    );
    assert_eq!(
        reader.read_for_inspection(&oversized_hdu, 0).unwrap_err(),
        "FITS image exceeds the 256 MiB decoded inspection limit"
    );
}

#[test]
#[ignore = "decodes and exports a 128 MiB plane and decodes one just over the limit"]
fn inspection_plane_export_primary_payload_limit() {
    let directory = tempfile::tempdir().unwrap();
    let source = directory.path().join("limit.fits");
    let shape = [4096, 4096];
    let count = shape.iter().product::<u64>();
    assert_eq!(count * size_of::<f64>() as u64, 128 * MIB);
    assert_eq!(MAX_ARRAY_BYTES, (128 * MIB) as usize);

    let mut file = float_image(&source, &shape);
    file.write_all(&1.25_f32.to_be_bytes()).unwrap();
    file.seek(SeekFrom::Start(RECORD_BYTES + (count - 1) * 4))
        .unwrap();
    file.write_all(&(-9.5_f32).to_be_bytes()).unwrap();
    let reader = reader_for(&source).unwrap();
    let decoded = reader.read_for_inspection(&source, 0).unwrap();
    let array = InspectionArray::new(
        decoded.dataset.into_inspection(decoded.header),
        decoded.values,
    )
    .unwrap();
    let request = click_export(array).0.unwrap().request;
    assert_eq!(request.array.bytes.len(), MAX_ARRAY_BYTES);
    let saved = directory.path().join("export.fits");
    let mut output = File::create(&saved).unwrap();
    write_fits(&request, &mut output).unwrap();
    drop(request);
    let padded = (128 * MIB).div_ceil(RECORD_BYTES) * RECORD_BYTES;
    assert_eq!(output.metadata().unwrap().len(), padded + 3 * RECORD_BYTES);
    drop(output);
    let mut saved = FitsFile::open(saved).unwrap();
    let primary = saved.primary_hdu().unwrap();
    assert_eq!(saved.num_hdus().unwrap(), 2);
    assert_eq!(primary.read_key::<i32>(&mut saved, "BITPIX").unwrap(), -64);
    assert_eq!(primary.read_key::<i32>(&mut saved, "NAXIS").unwrap(), 2);
    assert_eq!(primary.read_key::<i32>(&mut saved, "NAXIS1").unwrap(), 4096);
    assert_eq!(primary.read_key::<i32>(&mut saved, "NAXIS2").unwrap(), 4096);
    assert_eq!(
        primary.read_section::<Vec<f64>>(&mut saved, 0, 2).unwrap(),
        [1.25, 0.0]
    );
    assert_eq!(
        primary
            .read_section::<Vec<f64>>(&mut saved, count as usize - 2, count as usize)
            .unwrap(),
        [0.0, -9.5]
    );

    let oversized_plane = directory.path().join("oversized-plane.fits");
    float_image(&oversized_plane, &[count + 1]);
    let decoded = reader.read_for_inspection(&oversized_plane, 0).unwrap();
    let array = InspectionArray::new(
        decoded.dataset.into_inspection(decoded.header),
        decoded.values,
    )
    .unwrap();
    let (pending, output) = click_export(array);
    assert!(pending.is_none());
    assert!(output.shapes.iter().any(|shape| matches!(&shape.shape,
        egui::Shape::Text(shape)
        if shape.galley.text() == "Export failed: Inspection plane exceeds the FITS export byte limit"
    )));
}
