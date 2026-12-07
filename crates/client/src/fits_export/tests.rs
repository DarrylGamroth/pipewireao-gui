use super::*;

fn request(shape: &[usize], element_type: NdArrayElementType, bytes: Vec<u8>) -> FitsExportRequest {
    FitsExportRequest {
        array: FitsArray {
            shape: shape.to_vec(),
            element_type,
            layout: NdArrayLayout::RowMajor,
            bytes: Arc::new(SampleBytes::new(bytes)),
        },
        properties: json!({"origin": "local_file", "units": "unchanged"}),
        dm: None,
    }
}

fn actuator(index: u32) -> ActuatorGeometry {
    ActuatorGeometry {
        index,
        native_position: Some([index as f64 - 0.25, -(index as f64)]),
        pupil_position: Some([index as f64 / 10.0, -0.5]),
        row_column: Some([index / 2, index % 2]),
        inside_pupil: Some(index != 2),
    }
}

fn fidelity_requests() -> Vec<(FitsExportRequest, usize)> {
    use NdArrayElementType::*;
    let mut exports = Vec::new();
    for (element_type, width) in [
        (Bool8, 1),
        (U8, 1),
        (I8, 1),
        (I16Le, 2),
        (U16Le, 2),
        (I32Le, 4),
        (U32Le, 4),
        (F32Le, 4),
        (I64Le, 8),
        (U64Le, 8),
        (F64Le, 8),
    ] {
        for layout in [NdArrayLayout::RowMajor, NdArrayLayout::ColumnMajor] {
            let mut export = request(
                &[3, 17, 19],
                element_type,
                (0..3 * 17 * 19 * width)
                    .map(|n| (n * 73 + n / 7) as u8)
                    .collect(),
            );
            export.array.layout = layout;
            exports.push((export, width));
        }
    }
    for fields in 0..=16 {
        for displayed in [false, true] {
            let mut export = request(
                &[3],
                F32Le,
                [0.0f32, -1.5, 2.0]
                    .into_iter()
                    .flat_map(f32::to_le_bytes)
                    .collect(),
            );
            export.properties["units"] = json!("µm OPD");
            export.dm = Some(DmExport {
                geometry: if fields == 16 {
                    vec![]
                } else {
                    (0..3)
                        .map(|index| {
                            let facts = actuator(index);
                            ActuatorGeometry {
                                index,
                                native_position: facts.native_position.filter(|_| fields & 1 != 0),
                                pupil_position: facts.pupil_position.filter(|_| fields & 2 != 0),
                                row_column: facts.row_column.filter(|_| fields & 4 != 0),
                                inside_pupil: facts.inside_pupil.filter(|_| fields & 8 != 0),
                            }
                        })
                        .collect()
                },
                displayed_values: displayed
                    .then(|| vec![f32::from_bits(0x7fc1_2345), f32::NEG_INFINITY, -0.0]),
                piston_removed: displayed,
                tip_tilt_removed: false,
            });
            exports.push((export, 4));
        }
    }
    exports
}

#[test]
fn streamed_exports_match_original_complete_files() {
    use sha2::{Digest, Sha256};

    let mut digest = Sha256::new();
    for (export, width) in fidelity_requests() {
        let mut bytes = Vec::new();
        write_fits(&export, &mut bytes).unwrap();
        digest.update(&bytes);
        assert_eq!(encode_fits(&export).unwrap(), bytes);
        if export.array.layout == NdArrayLayout::RowMajor {
            let mut stream = FitsStream::new(
                Vec::new(),
                &export.array.shape,
                export.array.element_type,
                export.array.bytes.len(),
                &export.properties,
                export.dm,
            )
            .unwrap();
            for chunk in export.array.bytes.chunks(7 * width) {
                stream.write_source(chunk).unwrap();
            }
            assert_eq!(stream.finish().unwrap(), bytes);
        }
    }
    // SHA-256 of the concatenated complete files from revision 5b70501.
    assert_eq!(
        format!("{:x}", digest.finalize()),
        "08fc2f6074768103d594e0b3a42a7eb7bb6a01aa5e20c7744d28e79e45451693"
    );
}

#[derive(Default, Debug)]
struct CountingSink {
    bytes: usize,
    largest_write: usize,
    fail_at: Option<usize>,
}

impl Write for CountingSink {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let n = self
            .fail_at
            .map_or(bytes.len(), |limit| bytes.len().min(limit - self.bytes));
        if n == 0 {
            return Err(io::Error::other("test sink failed"));
        }
        self.largest_write = self.largest_write.max(bytes.len());
        self.bytes += n;
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        panic!("encoder should leave flushing to the caller")
    }
}

#[test]
fn stream_accepts_a_128_mib_primary_with_bounded_sink_writes() {
    let mut stream = FitsStream::new(
        CountingSink::default(),
        &[MAX_ARRAY_BYTES],
        NdArrayElementType::U8,
        MAX_ARRAY_BYTES,
        &json!({}),
        None,
    )
    .unwrap();
    let chunk = vec![42; 2 * CHUNK_BYTES];
    for _ in 0..MAX_ARRAY_BYTES / chunk.len() {
        stream.write_source(&chunk).unwrap();
    }
    let output = stream.finish().unwrap();
    assert_eq!(
        output.bytes,
        3 * BLOCK_SIZE + padded_byte_len(MAX_ARRAY_BYTES)
    );
    assert_eq!(output.largest_write, CHUNK_BYTES);
}

#[test]
fn stream_checks_chunk_lengths_and_sink_failures() {
    let stream = |output| {
        FitsStream::new(output, &[2], NdArrayElementType::U16Le, 4, &json!({}), None).unwrap()
    };
    let mut incomplete = stream(CountingSink::default());
    assert!(
        incomplete
            .write_source(&[1])
            .unwrap_err()
            .contains("inside a scalar")
    );
    assert!(
        incomplete
            .write_source(&[1; 6])
            .unwrap_err()
            .contains("more bytes")
    );
    incomplete.write_source(&[1; 2]).unwrap();
    assert!(incomplete.finish().unwrap_err().contains("fewer bytes"));

    let mut failing = stream(CountingSink {
        fail_at: Some(BLOCK_SIZE + 1),
        ..Default::default()
    });
    assert!(
        failing
            .write_source(&[1; 4])
            .unwrap_err()
            .contains("test sink failed")
    );
    assert!(
        failing
            .write_source(&[1; 4])
            .unwrap_err()
            .contains("prior write failure")
    );
    assert!(
        failing
            .finish()
            .unwrap_err()
            .contains("prior write failure")
    );

    let mut output = CountingSink {
        fail_at: Some(2 * BLOCK_SIZE + 1),
        ..Default::default()
    };
    let export = request(&[2], NdArrayElementType::U16Le, vec![0; 4]);
    assert!(
        write_fits(&export, &mut output)
            .unwrap_err()
            .contains("test sink failed")
    );
    assert_eq!(output.bytes, 2 * BLOCK_SIZE + 1);
}

#[test]
fn request_errors_leave_the_sink_empty() {
    let mut output = Vec::new();
    let mut export = request(&[2], NdArrayElementType::U16Le, vec![0; 4]);
    export.properties["metadata_records"] = json!(["invalid sample metadata"]);
    assert!(
        write_fits(&export, &mut output)
            .unwrap_err()
            .contains("metadata")
    );
    assert!(output.is_empty());
    assert!(
        FitsStream::new(
            &mut output,
            &[MAX_ARRAY_BYTES / 2 + 1],
            NdArrayElementType::I8,
            MAX_ARRAY_BYTES / 2 + 1,
            &json!({}),
            None,
        )
        .err()
        .unwrap()
        .contains("image exceeds")
    );
    assert!(output.is_empty());
}

#[test]
fn invalid_shapes_payloads_types_and_sizes_fail_before_encoding() {
    let mut export = request(&[2, 3], NdArrayElementType::U8, vec![0; 6]);
    for shape in [
        vec![],
        vec![0],
        vec![usize::MAX, 3],
        vec![1; 65],
        vec![MAX_ARRAY_BYTES + 1],
    ] {
        export.array.shape = shape;
        assert!(encode_fits(&export).is_err());
    }
    export.array.shape = vec![2, 3];
    export.array.element_type = NdArrayElementType::U16Le;
    assert!(encode_fits(&export).unwrap_err().contains("byte length"));
    export.array.element_type = NdArrayElementType::U128Le;
    assert!(
        encode_fits(&export)
            .unwrap_err()
            .contains("Unsupported scalar")
    );
    export.array.element_type = NdArrayElementType::U8;
    export.array.layout = NdArrayLayout::Unsupported(0);
    assert!(encode_fits(&export).unwrap_err().contains("layout"));
    export.array.layout = NdArrayLayout::RowMajor;
    export.properties = json!({"oversized": "a".repeat(MAX_PROPERTIES_BYTES)});
    assert!(encode_fits(&export).unwrap_err().contains("metadata size"));
}

#[test]
fn invalid_dm_geometry_is_rejected() {
    let mut export = request(&[3], NdArrayElementType::U8, vec![1, 2, 3]);
    export.dm = Some(DmExport {
        geometry: (0..3).map(actuator).collect(),
        displayed_values: None,
        piston_removed: false,
        tip_tilt_removed: false,
    });
    assert!(encode_fits(&export).is_ok());
    export.dm.as_mut().unwrap().geometry[1].index = 0;
    assert!(
        encode_fits(&export)
            .unwrap_err()
            .contains("command indices")
    );
    export.dm.as_mut().unwrap().geometry[1] = actuator(1);
    export.dm.as_mut().unwrap().geometry[1].native_position = Some([f64::NAN, 0.0]);
    assert!(encode_fits(&export).unwrap_err().contains("finite"));
    export.dm.as_mut().unwrap().geometry[1] = actuator(1);
    export.dm.as_mut().unwrap().geometry[1].pupil_position = None;
    assert!(encode_fits(&export).unwrap_err().contains("consistently"));
    export.dm.as_mut().unwrap().geometry.pop();
    assert!(
        encode_fits(&export)
            .unwrap_err()
            .contains("geometry length")
    );
    export.dm.as_mut().unwrap().geometry.clear();
    export.dm.as_mut().unwrap().displayed_values = Some(vec![0.0]);
    assert!(
        encode_fits(&export)
            .unwrap_err()
            .contains("Displayed DM vector length")
    );
    export.dm.as_mut().unwrap().displayed_values = None;
    export.dm.as_mut().unwrap().piston_removed = true;
    assert!(
        encode_fits(&export)
            .unwrap_err()
            .contains("Display transforms")
    );
    export.dm.as_mut().unwrap().piston_removed = false;
    export.dm.as_mut().unwrap().tip_tilt_removed = true;
    assert!(
        encode_fits(&export)
            .unwrap_err()
            .contains("Display transforms")
    );
    export.dm.as_mut().unwrap().tip_tilt_removed = false;
    export.array.shape = vec![1, 3];
    assert!(encode_fits(&export).unwrap_err().contains("rank-one"));
}

#[cfg(not(target_arch = "wasm32"))]
mod native {
    use super::*;
    use crate::client::{
        ConnectionGeneration, NdArrayFrameSnapshot, NodeIdentity, SampleAcquisition, SampleHeader,
        SampleMetadataRecord, VideoFrameSnapshot,
    };
    use fitsio::{FitsFile, hdu::HduInfo};

    fn open(export: &FitsExportRequest) -> (tempfile::TempDir, FitsFile, Vec<u8>) {
        let bytes = encode_fits(export).unwrap();
        assert_eq!(bytes.len() % 2880, 0);
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("export.fits");
        std::fs::write(&path, &bytes).unwrap();
        let file = FitsFile::open(path).unwrap();
        (directory, file, bytes)
    }

    fn properties(file: &mut FitsFile) -> serde_json::Value {
        let hdu = file.hdu("PROPERTIES").unwrap();
        let bytes: Vec<u8> = hdu.read_col(file, "JSON_UTF8").unwrap();
        serde_json::from_slice(&bytes).unwrap()
    }

    fn timing_record(type_id: u32, timing: crate::client::SampleTiming) -> SampleMetadataRecord {
        SampleMetadataRecord {
            type_id,
            name: "Timing".into(),
            validity: Some(true),
            fields: vec![],
            bytes: vec![],
            timing: Some(timing),
        }
    }

    #[test]
    fn headers_use_owned_timing_and_keep_publication_and_acquisition_separate() {
        use crate::client::{SampleClock, SampleTiming};
        let mut export = request(&[1], NdArrayElementType::U8, vec![7]);
        export.properties = json!({
            "exported_at_unix_nanoseconds":"1000000000",
            "source_node_at_export":{"name":"detector-output"},
            "publication_header":{"sequence":u64::MAX.to_string(), "timestamp_nanoseconds":"42"},
            "acquisition":{"domain":vec![5;16],"generation":"17","sequence":"11"},
            "metadata_records":[timing_record(0x301, SampleTiming::Exposure {
                clock:SampleClock::Realtime,
                start_nanoseconds:Some("-1".into()),
                duration_nanoseconds:Some("9007199254740993".into()),
            })],
        });
        let (_directory, mut file, _) = open(&export);
        let hdu = file.primary_hdu().unwrap();
        for (key, value) in [
            ("DATE", "1970-01-01T00:00:01.000000000"),
            ("DATE-BEG", "1969-12-31T23:59:59.999999999"),
            ("TIMESYS", "UTC"),
            ("SRCNAME", "detector-output"),
            ("PUBSEQ", "18446744073709551615"),
            ("PUBPTS", "42"),
            ("ACQGEN", "17"),
            ("ACQSEQ", "11"),
            ("ACQDOM", "05050505050505050505050505050505"),
            ("EXPDURNS", "9007199254740993"),
        ] {
            assert_eq!(
                hdu.read_key::<String>(&mut file, key).unwrap(),
                value,
                "{key}"
            );
        }
        let seconds = hdu.read_key::<f64>(&mut file, "EXPTIME").unwrap();
        assert!((seconds - 9_007_199.254_740_993).abs() < 1e-7);
    }

    #[test]
    fn reference_duration_and_noncalendar_clocks_do_not_invent_exposure_or_utc() {
        use crate::client::{SampleClock, SampleTiming};
        for clock in [SampleClock::Monotonic, SampleClock::Model, SampleClock::Tai] {
            let mut export = request(&[1], NdArrayElementType::U8, vec![7]);
            export.properties = json!({"metadata_records":[
                timing_record(0x301, SampleTiming::Exposure {clock,
                    start_nanoseconds:Some("42".into()), duration_nanoseconds:None}),
                timing_record(0x305, SampleTiming::Reference {clock,
                    timestamp_nanoseconds:(u64::MAX-1).to_string(),
                    duration_nanoseconds:Some("0".into())}),
            ]});
            let (_directory, mut file, _) = open(&export);
            let hdu = file.primary_hdu().unwrap();
            for key in ["DATE-BEG", "TIMESYS", "EXPTIME", "EXPDURNS"] {
                assert!(hdu.read_key::<String>(&mut file, key).is_err(), "{key}");
            }
            assert_eq!(
                hdu.read_key::<String>(&mut file, "REFNS").unwrap(),
                "18446744073709551614"
            );
            assert_eq!(hdu.read_key::<String>(&mut file, "REFDUR").unwrap(), "0");
            assert_eq!(hdu.read_key::<String>(&mut file, "EXPSTNS").unwrap(), "42");
        }
        let mut reference = request(&[1], NdArrayElementType::U8, vec![7]);
        reference.properties = json!({"metadata_records":[timing_record(0x305,
            SampleTiming::Reference {clock:SampleClock::Realtime,
                timestamp_nanoseconds:"1000000000".into(), duration_nanoseconds:Some("1000".into())})]});
        let (_directory, mut file, _) = open(&reference);
        let hdu = file.primary_hdu().unwrap();
        for key in ["DATE-BEG", "TIMESYS", "EXPTIME"] {
            assert!(hdu.read_key::<String>(&mut file, key).is_err());
        }
        assert_eq!(
            hdu.read_key::<String>(&mut file, "REFNS").unwrap(),
            "1000000000"
        );
        let mut export = request(&[1], NdArrayElementType::U8, vec![7]);
        export.properties = json!({"metadata_records":[timing_record(0x301,
            SampleTiming::Exposure {clock:SampleClock::Unavailable, start_nanoseconds:None,
                duration_nanoseconds:Some("1000".into())})],
            "source_node_at_export":{"name":"source α"}});
        let (_directory, mut file, _) = open(&export);
        let hdu = file.primary_hdu().unwrap();
        assert!(hdu.read_key::<String>(&mut file, "SRCNAME").is_err());
        assert_eq!(
            properties(&mut file)["properties"]["source_node_at_export"]["name"],
            "source α"
        );
        assert!((hdu.read_key::<f64>(&mut file, "EXPTIME").unwrap() - 1e-6).abs() < 1e-15);
    }

    #[test]
    fn non_square_coordinates_preserve_axes_for_both_layouts() {
        for (layout, samples) in [
            (NdArrayLayout::RowMajor, [0i32, 1, 2, 10, 11, 12]),
            (NdArrayLayout::ColumnMajor, [0i32, 10, 1, 11, 2, 12]),
        ] {
            let mut export = request(
                &[2, 3],
                NdArrayElementType::I32Le,
                samples.into_iter().flat_map(i32::to_le_bytes).collect(),
            );
            export.array.layout = layout;
            let (_directory, mut file, _) = open(&export);
            let hdu = file.primary_hdu().unwrap();
            assert!(matches!(&hdu.info, HduInfo::ImageInfo { shape, .. } if shape == &[2, 3]));
            assert_eq!(hdu.read_key::<i64>(&mut file, "NAXIS1").unwrap(), 3);
            assert_eq!(hdu.read_key::<i64>(&mut file, "NAXIS2").unwrap(), 2);
            let values: Vec<i32> = hdu.read_image(&mut file).unwrap();
            assert_eq!(values, [0, 1, 2, 10, 11, 12]);
            // fitsio passes region coordinates directly to CFITSIO in FITS
            // axis order, despite reversing axes for HduInfo::shape.
            let pixel: Vec<i32> = hdu.read_region(&mut file, &[&(2..3), &(1..2)]).unwrap();
            assert_eq!(pixel, [12]);
            let metadata = properties(&mut file);
            assert_eq!(metadata["native_shape"], json!([2, 3]));
        }
    }

    #[test]
    fn rank_three_column_major_preserves_logical_axes() {
        // Native column-major (i,j,k) index is i + 2*j + 6*k.
        let samples: Vec<i16> = (0..4)
            .flat_map(|k| (0..3).flat_map(move |j| (0..2).map(move |i| 100 * i + 10 * j + k)))
            .collect();
        let mut export = request(
            &[2, 3, 4],
            NdArrayElementType::I16Le,
            samples.into_iter().flat_map(i16::to_le_bytes).collect(),
        );
        export.array.layout = NdArrayLayout::ColumnMajor;
        let (_directory, mut file, _) = open(&export);
        let hdu = file.primary_hdu().unwrap();
        let values: Vec<i16> = hdu.read_image(&mut file).unwrap();
        let expected: Vec<i16> = (0..2)
            .flat_map(|i| (0..3).flat_map(move |j| (0..4).map(move |k| 100 * i + 10 * j + k)))
            .collect();
        assert_eq!(values, expected);
        assert!(matches!(&hdu.info, HduInfo::ImageInfo { shape, .. } if shape == &[2, 3, 4]));
    }

    #[test]
    fn cfitsio_recovers_exact_signed_unsigned_extrema_and_boolean_bytes() {
        macro_rules! check {
            ($dtype:ident, $ty:ty, $values:expr) => {{
                let values: Vec<$ty> = $values;
                let export = request(
                    &[values.len()],
                    NdArrayElementType::$dtype,
                    values.iter().flat_map(|n| n.to_le_bytes()).collect(),
                );
                let (_directory, mut file, _) = open(&export);
                let actual: Vec<$ty> = file.primary_hdu().unwrap().read_image(&mut file).unwrap();
                assert_eq!(actual, values, stringify!($dtype));
            }};
        }
        check!(Bool8, u8, vec![0, 1]);
        check!(U8, u8, vec![0, 1, 255]);
        check!(I8, i8, vec![i8::MIN, -1, 0, i8::MAX]);
        check!(I16Le, i16, vec![i16::MIN, -1, 0, i16::MAX]);
        check!(U16Le, u16, vec![0, 32767, 32768, u16::MAX]);
        check!(I32Le, i32, vec![i32::MIN, -1, 0, i32::MAX]);
        check!(U32Le, u32, vec![0, 2147483647, 2147483648, u32::MAX]);
        check!(I64Le, i64, vec![i64::MIN, -1, 0, i64::MAX]);
        check!(
            U64Le,
            u64,
            vec![
                0,
                (1 << 53) + 1,
                (1 << 63) - 1,
                1 << 63,
                (1 << 63) + 1,
                u64::MAX
            ]
        );
    }

    #[test]
    fn floating_point_bits_and_nonfinite_values_survive() {
        let bits = [
            0u32,
            0x8000_0000,
            0x7fc1_2345,
            f32::INFINITY.to_bits(),
            f32::NEG_INFINITY.to_bits(),
            1,
            f32::MAX.to_bits(),
        ];
        let export = request(
            &[bits.len()],
            NdArrayElementType::F32Le,
            bits.iter().flat_map(|n| n.to_le_bytes()).collect(),
        );
        let (_directory, mut file, bytes) = open(&export);
        let values: Vec<f32> = file.primary_hdu().unwrap().read_image(&mut file).unwrap();
        for (&actual, &expected) in values.iter().zip(&bits) {
            if f32::from_bits(expected).is_nan() {
                assert!(actual.is_nan());
            } else {
                assert_eq!(actual.to_bits(), expected);
            }
        }
        let raw: Vec<u32> = bytes[2880..2880 + bits.len() * 4]
            .as_chunks::<4>()
            .0
            .iter()
            .map(|b| u32::from_be_bytes(*b))
            .collect();
        assert_eq!(raw, bits, "NaN payloads remain exact in the FITS image");

        let bits = [
            0u64,
            1 << 63,
            0x7ff8_0000_0001_2345,
            f64::INFINITY.to_bits(),
            f64::NEG_INFINITY.to_bits(),
            1,
            f64::MAX.to_bits(),
        ];
        let export = request(
            &[bits.len()],
            NdArrayElementType::F64Le,
            bits.iter().flat_map(|n| n.to_le_bytes()).collect(),
        );
        let (_directory, mut file, bytes) = open(&export);
        let values: Vec<f64> = file.primary_hdu().unwrap().read_image(&mut file).unwrap();
        for (&actual, &expected) in values.iter().zip(&bits) {
            if f64::from_bits(expected).is_nan() {
                assert!(actual.is_nan());
            } else {
                assert_eq!(actual.to_bits(), expected);
            }
        }
        let raw: Vec<u64> = bytes[2880..2880 + bits.len() * 8]
            .as_chunks::<8>()
            .0
            .iter()
            .map(|b| u64::from_be_bytes(*b))
            .collect();
        assert_eq!(raw, bits);
    }

    #[test]
    fn geometry_and_displayed_are_separate_from_exact_source_vector() {
        let values = [1.5f32, 2.5, 8.0];
        let mut export = request(
            &[3],
            NdArrayElementType::F32Le,
            values.into_iter().flat_map(f32::to_le_bytes).collect(),
        );
        export.dm = Some(DmExport {
            geometry: (0..3).map(actuator).collect(),
            displayed_values: Some(vec![-2.5, -1.5, 4.0]),
            piston_removed: true,
            tip_tilt_removed: true,
        });
        let (_directory, mut file, _) = open(&export);
        assert_eq!(file.num_hdus().unwrap(), 4);
        let original: Vec<f32> = file.primary_hdu().unwrap().read_image(&mut file).unwrap();
        assert_eq!(original, values);
        let geometry = file.hdu("GEOMETRY").unwrap();
        assert!(matches!(
            geometry.info,
            HduInfo::TableInfo { num_rows: 3, .. }
        ));
        assert_eq!(
            geometry.read_col::<i64>(&mut file, "INDEX").unwrap(),
            [0, 1, 2]
        );
        assert_eq!(
            geometry.read_col::<f64>(&mut file, "NATIVE_X").unwrap(),
            [-0.25, 0.75, 1.75]
        );
        assert_eq!(
            geometry.read_col::<f64>(&mut file, "PUPIL_Y").unwrap(),
            [-0.5; 3]
        );
        assert_eq!(
            geometry.read_col::<bool>(&mut file, "INSIDE").unwrap(),
            [true, true, false]
        );
        let displayed = file.hdu("DISPLAYED").unwrap();
        assert!(displayed.read_key::<bool>(&mut file, "PISTONRM").unwrap());
        assert!(displayed.read_key::<bool>(&mut file, "TIPTLTRM").unwrap());
        assert_eq!(properties(&mut file)["displayed"]["tip_tilt_removed"], true);
        let actual: Vec<f32> = displayed.read_image(&mut file).unwrap();
        assert_eq!(actual, [-2.5, -1.5, 4.0]);
        assert_eq!(properties(&mut file)["displayed"]["piston_removed"], true);
    }

    #[test]
    fn owned_metadata_and_wide_identifiers_survive_without_clock_conflation() {
        let frame = NdArrayFrameSnapshot {
            metadata_records: vec![SampleMetadataRecord {
                timing: None,
                type_id: 0x3fe,
                name: "Properties α".into(),
                validity: None,
                fields: vec![("unknown_u64".into(), u64::MAX.to_string())],
                bytes: vec![0, 255, 12, 64],
            }],
            source: NodeIdentity::with_object_serial(
                ConnectionGeneration(u64::MAX),
                7,
                Some(u64::MAX),
            ),
            sample_revision: u64::MAX,
            header: Some(SampleHeader {
                sequence: u64::MAX,
                flags: 3,
                offset: 1,
                timestamp_nanoseconds: Some(i64::MIN),
                discontinuity: true,
                corrupted: false,
            }),
            acquisition: Some(SampleAcquisition {
                domain: [0x42; 16],
                generation: u64::MAX,
                sequence: 45,
            }),
            trigger_classification: None,
            optical_classification: None,
            native_shape: vec![1, 2],
            native_rank: 2,
            rows: 1,
            columns: 2,
            element_type: NdArrayElementType::U16Le,
            layout: NdArrayLayout::RowMajor,
            schema: "owner.schema".into(),
            bytes: Arc::new(SampleBytes::new(vec![0, 0, 255, 255])),
        };
        let export = FitsExportRequest::from_sample(&SampleSnapshot::NdArray(frame.clone()));
        let (_directory, mut file, _) = open(&export);
        let metadata = properties(&mut file);
        let facts = &metadata["properties"];
        assert_eq!(
            facts["publication_header"]["sequence"],
            u64::MAX.to_string()
        );
        assert_eq!(
            facts["publication_header"]["timestamp_nanoseconds"],
            i64::MIN.to_string()
        );
        assert_eq!(facts["acquisition"]["sequence"], "45");
        assert_eq!(
            facts["node_identity"]["object_serial"],
            u64::MAX.to_string()
        );
        let decoded: Vec<SampleMetadataRecord> =
            serde_json::from_value(facts["metadata_records"].clone()).unwrap();
        assert_eq!(decoded, frame.metadata_records);
    }

    #[test]
    fn video_gray16_uses_unsigned_image_scaling() {
        let sample = SampleSnapshot::Video(VideoFrameSnapshot {
            metadata_records: Vec::new(),
            trigger_classification: None,
            optical_classification: None,
            acquisition: None,
            source: NodeIdentity::new(ConnectionGeneration(1), 2),
            sample_revision: 3,
            header: None,
            width: 3,
            height: 2,
            format: VideoPixelFormat::Gray16Le,
            pixels: Arc::new(SampleBytes::new(
                [0u16, 1, 2, 65533, 65534, 65535]
                    .into_iter()
                    .flat_map(u16::to_le_bytes)
                    .collect(),
            )),
        });
        let (_directory, mut file, _) = open(&FitsExportRequest::from_sample(&sample));
        let hdu = file.primary_hdu().unwrap();
        assert_eq!(hdu.read_key::<i64>(&mut file, "BZERO").unwrap(), 32768);
        let values: Vec<u16> = hdu.read_image(&mut file).unwrap();
        assert_eq!(values, [0, 1, 2, 65533, 65534, 65535]);
    }

    #[test]
    fn units_keep_original_utf8_and_use_ascii_si_micro_prefix_in_headers() {
        for original in ["μm OPD", "µm OPD", "um OPD"] {
            let mut export = request(&[1], NdArrayElementType::U8, vec![3]);
            export.properties["units"] = json!(original);
            export.dm = Some(DmExport {
                geometry: vec![],
                displayed_values: Some(vec![3.0]),
                piston_removed: false,
                tip_tilt_removed: false,
            });
            let (_directory, mut file, _) = open(&export);
            let primary = file.primary_hdu().unwrap();
            assert_eq!(
                primary.read_key::<String>(&mut file, "BUNIT").unwrap(),
                "um OPD"
            );
            let displayed = file.hdu("DISPLAYED").unwrap();
            assert_eq!(
                displayed.read_key::<String>(&mut file, "BUNIT").unwrap(),
                "um OPD"
            );
            assert_eq!(properties(&mut file)["properties"]["units"], original);
        }
    }
}
