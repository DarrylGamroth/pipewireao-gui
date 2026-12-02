//! Private handoff between the browser UI and its FITS encoder worker.

use std::{io::Write, sync::Arc};

use pipewireao_gui::{
    client::{NdArrayElementType, NdArrayLayout, SampleBytes},
    fits_export::{
        DmExport, FitsArray, FitsExportRequest, FitsStream, MAX_ARRAY_BYTES, write_fits,
    },
};
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
struct Description {
    shape: Vec<usize>,
    element_type: NdArrayElementType,
    layout: NdArrayLayout,
    properties: serde_json::Value,
    dm: Option<DmExport>,
}

/// Serialize the description while keeping the source bytes in their existing allocation.
pub fn split(request: FitsExportRequest) -> Result<(Vec<u8>, Arc<SampleBytes>), String> {
    let FitsExportRequest {
        array,
        properties,
        dm,
    } = request;
    let FitsArray {
        shape,
        element_type,
        layout,
        bytes,
    } = array;
    let description = Description {
        shape,
        element_type,
        layout,
        properties,
        dm,
    };
    let description = rmp_serde::to_vec(&description)
        .map_err(|error| format!("Encode FITS worker request: {error}"))?;
    Ok((description, bytes))
}

/// Receives the physical source chunks transferred to one worker.
pub struct ExportWriter<W: Write>(Input<W>);

enum Input<W: Write> {
    RowMajor(FitsStream<W>),
    // Reordering a column-major array needs random access to its source.
    ColumnMajor {
        output: W,
        description: Description,
        pixels: Vec<u8>,
        expected: usize,
    },
}

impl<W: Write> ExportWriter<W> {
    pub fn new(output: W, description: &[u8], size: usize) -> Result<Self, String> {
        let description: Description = rmp_serde::from_slice(description)
            .map_err(|error| format!("Decode FITS worker request: {error}"))?;
        match description.layout {
            NdArrayLayout::RowMajor => FitsStream::new(
                output,
                &description.shape,
                description.element_type,
                size,
                &description.properties,
                description.dm,
            )
            .map(|stream| Self(Input::RowMajor(stream))),
            NdArrayLayout::ColumnMajor => {
                if size > MAX_ARRAY_BYTES {
                    return Err("FITS source exceeds the array byte limit".into());
                }
                let mut pixels = Vec::new();
                pixels
                    .try_reserve_exact(size)
                    .map_err(|_| "Unable to allocate FITS source")?;
                Ok(Self(Input::ColumnMajor {
                    output,
                    description,
                    pixels,
                    expected: size,
                }))
            }
            NdArrayLayout::Unsupported(_) => Err("Unsupported FITS source layout".into()),
        }
    }

    pub fn write_source(&mut self, bytes: &[u8]) -> Result<(), String> {
        match &mut self.0 {
            Input::RowMajor(stream) => stream.write_source(bytes),
            Input::ColumnMajor {
                pixels, expected, ..
            } => {
                if bytes.len() > *expected - pixels.len() {
                    return Err("FITS source exceeds its declared byte length".into());
                }
                pixels.extend_from_slice(bytes);
                Ok(())
            }
        }
    }

    pub fn finish(self) -> Result<W, String> {
        match self.0 {
            Input::RowMajor(stream) => stream.finish(),
            Input::ColumnMajor {
                mut output,
                description,
                pixels,
                expected,
            } => {
                if pixels.len() != expected {
                    return Err("Incomplete FITS source".into());
                }
                let request = FitsExportRequest {
                    array: FitsArray {
                        shape: description.shape,
                        element_type: description.element_type,
                        layout: description.layout,
                        bytes: Arc::new(SampleBytes::new(pixels)),
                    },
                    properties: description.properties,
                    dm: description.dm,
                };
                write_fits(&request, &mut output)?;
                Ok(output)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pipewireao_gui::fits_export::{ActuatorGeometry, encode_fits};
    use serde_json::json;

    fn round_trip(request: FitsExportRequest) -> Vec<u8> {
        let expected = encode_fits(&request).unwrap();
        let source = request.array.bytes.clone();
        let (description, pixels) = split(request).unwrap();
        assert!(Arc::ptr_eq(&source, &pixels));
        let mut writer = ExportWriter::new(Vec::new(), &description, pixels.len()).unwrap();
        for chunk in pixels.chunks(8) {
            writer.write_source(chunk).unwrap();
        }
        let actual = writer.finish().unwrap();
        assert_eq!(actual, expected);
        actual
    }

    #[test]
    fn preserves_column_major_u64_and_scientific_metadata() {
        let values = [0, (1_u64 << 53) + 1, u64::MAX, 1_u64 << 63];
        let fits = round_trip(FitsExportRequest {
            array: FitsArray {
                shape: vec![2, 2],
                element_type: NdArrayElementType::U64Le,
                layout: NdArrayLayout::ColumnMajor,
                bytes: Arc::new(SampleBytes::new(
                    values.into_iter().flat_map(u64::to_le_bytes).collect(),
                )),
            },
            properties: json!({
                "source_node_at_export": {"name": "camera"},
                "publication_header": {
                    "sequence": u64::MAX.to_string(),
                    "timestamp_nanoseconds": i64::MIN.to_string()
                },
                "acquisition": {
                    "domain": [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15],
                    "generation": u64::MAX.to_string(),
                    "sequence": "9007199254740993"
                },
                "metadata_records": [
                    {
                        "type_id": 0x301,
                        "name": "exposure",
                        "validity": true,
                        "fields": [],
                        "bytes": [0, 128, 255],
                        "timing": {
                            "kind": "exposure",
                            "clock": "realtime",
                            "start_nanoseconds": "1796200000123456789",
                            "duration_nanoseconds": "123456"
                        }
                    },
                    {
                        "type_id": 0x308,
                        "name": "opaque",
                        "validity": null,
                        "fields": [["label", "λ"]],
                        "bytes": [0, 128, 255]
                    }
                ],
                "calibration": {"scale": 0.12345678901234567, "offset": -17, "id": u64::MAX},
            }),
            dm: None,
        });
        let expected = [values[0], values[2], values[1], values[3]]
            .into_iter()
            .flat_map(|value| (value ^ (1_u64 << 63)).to_be_bytes())
            .collect::<Vec<_>>();
        assert_eq!(&fits[2880..2880 + expected.len()], expected);
    }

    #[test]
    fn preserves_dm_geometry_and_nonfinite_displayed_bits() {
        let displayed = [
            f32::from_bits(0x7fc1_2345),
            f32::INFINITY,
            f32::NEG_INFINITY,
            -0.0,
        ];
        let fits = round_trip(FitsExportRequest {
            array: FitsArray {
                shape: vec![displayed.len()],
                element_type: NdArrayElementType::F32Le,
                layout: NdArrayLayout::RowMajor,
                bytes: Arc::new(SampleBytes::new(
                    [0.0_f32, 1.0, -2.0, 3.0]
                        .into_iter()
                        .flat_map(f32::to_le_bytes)
                        .collect(),
                )),
            },
            properties: json!({"product": "native_dm", "units": "um"}),
            dm: Some(DmExport {
                geometry: (0..displayed.len() as u32)
                    .map(|index| ActuatorGeometry {
                        index,
                        native_position: Some([f64::from(index), -2.5]),
                        pupil_position: Some([0.25, -0.5]),
                        row_column: Some([0, index]),
                        inside_pupil: Some(index > 0),
                    })
                    .collect(),
                displayed_values: Some(displayed.to_vec()),
                piston_removed: true,
                tip_tilt_removed: false,
            }),
        });
        let expected = displayed
            .into_iter()
            .flat_map(f32::to_be_bytes)
            .collect::<Vec<_>>();
        assert!(fits.windows(expected.len()).any(|bytes| bytes == expected));
    }
}
