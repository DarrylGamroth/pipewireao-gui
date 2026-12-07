use crate::client::{
    NdArrayElementType, NdArrayFrameSnapshot, NdArrayLayout, NodeIdentity, VideoFrameSnapshot,
    VideoPixelFormat,
};

pub(crate) trait ScalarFrame {
    /// Shared immutable sample storage and the selected plane, if any.
    fn shared_sample(
        &self,
    ) -> Option<(&std::sync::Arc<crate::client::SampleBytes>, Option<usize>)> {
        None
    }

    fn fits_export(&self) -> Result<crate::fits_export::FitsExportRequest, String> {
        let count = self.validate()?;
        if count > crate::fits_export::MAX_ARRAY_BYTES / 8 {
            return Err("Image exceeds the FITS export byte limit".into());
        }
        Ok(crate::fits_export::FitsExportRequest {
            array: crate::fits_export::FitsArray {
                shape: vec![self.rows() as usize, self.columns() as usize],
                element_type: NdArrayElementType::F64Le,
                layout: NdArrayLayout::RowMajor,
                bytes: std::sync::Arc::new(crate::client::SampleBytes::new(
                    (0..count)
                        .flat_map(|index| self.value(index).to_le_bytes())
                        .collect(),
                )),
            },
            properties: serde_json::json!({"origin":"display_fixture", "representation":"scalar display values", "format":self.format_label()}),
            dm: None,
        })
    }

    fn metadata_records(&self) -> &[crate::client::SampleMetadataRecord] {
        &[]
    }
    fn sample_header(&self) -> Option<crate::client::SampleHeader> {
        None
    }
    fn ndarray_schema(&self) -> Option<&str> {
        None
    }
    fn ndarray_element_type(&self) -> Option<NdArrayElementType> {
        None
    }
    fn ndarray_rank(&self) -> Option<u32> {
        None
    }
    /// A scalar vector has no independent vertical sampling axis.
    fn is_vector(&self) -> bool {
        self.ndarray_rank() == Some(1)
    }
    fn node_identity(&self) -> Option<NodeIdentity>;
    fn columns(&self) -> u32;
    fn rows(&self) -> u32;
    fn sample_revision(&self) -> u64;
    fn format_label(&self) -> String;
    fn validate(&self) -> Result<usize, String>;
    fn value(&self, logical_index: usize) -> f64;
    fn integer_values(&self) -> bool;
}

impl ScalarFrame for VideoFrameSnapshot {
    fn shared_sample(
        &self,
    ) -> Option<(&std::sync::Arc<crate::client::SampleBytes>, Option<usize>)> {
        Some((&self.pixels, None))
    }

    fn fits_export(&self) -> Result<crate::fits_export::FitsExportRequest, String> {
        self.validate()?;
        Ok(crate::fits_export::FitsExportRequest::from_sample(
            &crate::client::SampleSnapshot::Video(self.clone()),
        ))
    }

    fn metadata_records(&self) -> &[crate::client::SampleMetadataRecord] {
        &self.metadata_records
    }
    fn sample_header(&self) -> Option<crate::client::SampleHeader> {
        self.header
    }
    fn node_identity(&self) -> Option<NodeIdentity> {
        Some(self.source)
    }

    fn columns(&self) -> u32 {
        self.width
    }

    fn rows(&self) -> u32 {
        self.height
    }

    fn sample_revision(&self) -> u64 {
        self.sample_revision
    }

    fn format_label(&self) -> String {
        format!("{:?}", self.format)
    }

    fn validate(&self) -> Result<usize, String> {
        pixel_count(self)
    }

    fn value(&self, index: usize) -> f64 {
        f64::from(raw_video_value(self, index))
    }

    fn integer_values(&self) -> bool {
        true
    }
}

impl ScalarFrame for NdArrayFrameSnapshot {
    fn shared_sample(
        &self,
    ) -> Option<(&std::sync::Arc<crate::client::SampleBytes>, Option<usize>)> {
        Some((&self.bytes, None))
    }

    fn fits_export(&self) -> Result<crate::fits_export::FitsExportRequest, String> {
        self.validate()?;
        Ok(crate::fits_export::FitsExportRequest::from_sample(
            &crate::client::SampleSnapshot::NdArray(self.clone()),
        ))
    }

    fn metadata_records(&self) -> &[crate::client::SampleMetadataRecord] {
        &self.metadata_records
    }
    fn sample_header(&self) -> Option<crate::client::SampleHeader> {
        self.header
    }
    fn ndarray_schema(&self) -> Option<&str> {
        Some(&self.schema)
    }
    fn ndarray_element_type(&self) -> Option<NdArrayElementType> {
        Some(self.element_type)
    }
    fn ndarray_rank(&self) -> Option<u32> {
        Some(self.native_rank)
    }
    fn node_identity(&self) -> Option<NodeIdentity> {
        Some(self.source)
    }

    fn columns(&self) -> u32 {
        self.columns
    }

    fn rows(&self) -> u32 {
        self.rows
    }

    fn sample_revision(&self) -> u64 {
        self.sample_revision
    }

    fn format_label(&self) -> String {
        format!("{:?} · {:?}", self.element_type, self.layout)
    }

    fn validate(&self) -> Result<usize, String> {
        ndarray_count(self)
    }

    fn value(&self, logical_index: usize) -> f64 {
        ndarray_value(self, logical_index)
    }

    fn integer_values(&self) -> bool {
        matches!(
            self.element_type,
            NdArrayElementType::Bool8
                | NdArrayElementType::I8
                | NdArrayElementType::U8
                | NdArrayElementType::I16Le
                | NdArrayElementType::U16Le
                | NdArrayElementType::I32Le
                | NdArrayElementType::U32Le
                | NdArrayElementType::I64Le
                | NdArrayElementType::U64Le
                | NdArrayElementType::I128Le
                | NdArrayElementType::U128Le
        )
    }
}

fn pixel_count(frame: &VideoFrameSnapshot) -> Result<usize, String> {
    if frame.width == 0 || frame.height == 0 {
        return Err("video frame dimensions must be non-zero".to_owned());
    }
    let count = (frame.width as usize)
        .checked_mul(frame.height as usize)
        .ok_or_else(|| "video dimensions overflow addressable memory".to_owned())?;
    let expected = match frame.format {
        VideoPixelFormat::Gray8 => count,
        VideoPixelFormat::Gray16Le => count
            .checked_mul(2)
            .ok_or_else(|| "video byte count overflows addressable memory".to_owned())?,
    };
    if frame.pixels.len() != expected {
        return Err(format!(
            "{:?} video frame has an invalid byte count",
            frame.format
        ));
    }
    Ok(count)
}

fn ndarray_count(frame: &NdArrayFrameSnapshot) -> Result<usize, String> {
    if !matches!(frame.native_rank, 1 | 2) {
        return Err("higher-rank ndarray requires a named plane selection".into());
    }
    if !matches!(
        frame.layout,
        NdArrayLayout::RowMajor | NdArrayLayout::ColumnMajor
    ) {
        return Err("unsupported ndarray layout".into());
    }
    if frame.rows == 0 || frame.columns == 0 {
        return Err("ndarray dimensions must be non-zero".to_owned());
    }
    let count = (frame.rows as usize)
        .checked_mul(frame.columns as usize)
        .ok_or_else(|| "ndarray dimensions overflow addressable memory".to_owned())?;
    let element_size = display_element_size(frame.element_type).ok_or_else(|| {
        format!(
            "ndarray element type {:?} is not a real scalar display type",
            frame.element_type
        )
    })?;
    let expected = count
        .checked_mul(element_size)
        .ok_or_else(|| "ndarray byte count overflows addressable memory".to_owned())?;
    if frame.bytes.len() != expected {
        return Err(format!(
            "ndarray {:?} has {} bytes; expected {expected}",
            frame.element_type,
            frame.bytes.len()
        ));
    }
    Ok(count)
}

fn display_element_size(element_type: NdArrayElementType) -> Option<usize> {
    match element_type {
        NdArrayElementType::Bool8 | NdArrayElementType::I8 | NdArrayElementType::U8 => Some(1),
        NdArrayElementType::I16Le | NdArrayElementType::U16Le => Some(2),
        NdArrayElementType::I32Le | NdArrayElementType::U32Le | NdArrayElementType::F32Le => {
            Some(4)
        }
        NdArrayElementType::I64Le | NdArrayElementType::U64Le | NdArrayElementType::F64Le => {
            Some(8)
        }
        NdArrayElementType::I128Le | NdArrayElementType::U128Le => Some(16),
        NdArrayElementType::Unsupported(_) => None,
    }
}

fn ndarray_value(frame: &NdArrayFrameSnapshot, logical_index: usize) -> f64 {
    let row = logical_index / frame.columns as usize;
    let column = logical_index % frame.columns as usize;
    let physical_index = if frame.layout == NdArrayLayout::ColumnMajor {
        column * frame.rows as usize + row
    } else {
        logical_index
    };
    ndarray_physical_value(frame, physical_index)
}

fn ndarray_physical_value(frame: &NdArrayFrameSnapshot, physical_index: usize) -> f64 {
    let size = display_element_size(frame.element_type).expect("validated display element type");
    let offset = physical_index * size;
    let bytes = &frame.bytes[offset..offset + size];
    match frame.element_type {
        NdArrayElementType::Bool8 => {
            if bytes[0] == 0 {
                0.0
            } else {
                1.0
            }
        }
        NdArrayElementType::I8 => f64::from(bytes[0] as i8),
        NdArrayElementType::U8 => f64::from(bytes[0]),
        NdArrayElementType::I16Le => f64::from(i16::from_le_bytes(bytes.try_into().unwrap())),
        NdArrayElementType::U16Le => f64::from(u16::from_le_bytes(bytes.try_into().unwrap())),
        NdArrayElementType::I32Le => f64::from(i32::from_le_bytes(bytes.try_into().unwrap())),
        NdArrayElementType::U32Le => f64::from(u32::from_le_bytes(bytes.try_into().unwrap())),
        NdArrayElementType::I64Le => i64::from_le_bytes(bytes.try_into().unwrap()) as f64,
        NdArrayElementType::U64Le => u64::from_le_bytes(bytes.try_into().unwrap()) as f64,
        NdArrayElementType::I128Le => i128::from_le_bytes(bytes.try_into().unwrap()) as f64,
        NdArrayElementType::U128Le => u128::from_le_bytes(bytes.try_into().unwrap()) as f64,
        NdArrayElementType::F32Le => f64::from(f32::from_le_bytes(bytes.try_into().unwrap())),
        NdArrayElementType::F64Le => f64::from_le_bytes(bytes.try_into().unwrap()),
        NdArrayElementType::Unsupported(_) => unreachable!("validated display element type"),
    }
}

fn raw_video_value(frame: &VideoFrameSnapshot, index: usize) -> u16 {
    match frame.format {
        VideoPixelFormat::Gray8 => u16::from(frame.pixels[index]),
        VideoPixelFormat::Gray16Le => {
            let offset = index * 2;
            u16::from_le_bytes([frame.pixels[offset], frame.pixels[offset + 1]])
        }
    }
}

/// A checked scalar image borrowed from one leading-axis plane of owned samples.
pub(crate) struct NdArrayPlane<'a> {
    frame: &'a NdArrayFrameSnapshot,
    index: usize,
    units: Option<&'a str>,
    rows: u32,
    columns: u32,
    count: usize,
}

impl<'a> NdArrayPlane<'a> {
    pub(crate) fn new(
        frame: &'a NdArrayFrameSnapshot,
        index: usize,
        units: Option<&'a str>,
    ) -> Result<Self, String> {
        let [planes, rows, columns] = frame.native_shape.as_slice() else {
            return Err("named plane requires a rank-three ndarray".into());
        };
        if frame.native_rank != 3
            || *planes == 0
            || *rows == 0
            || *columns == 0
            || index >= *planes as usize
        {
            return Err("named plane is outside the native ndarray shape".into());
        }
        if !matches!(
            frame.layout,
            NdArrayLayout::RowMajor | NdArrayLayout::ColumnMajor
        ) {
            return Err("unsupported ndarray plane layout".into());
        }
        let element_size = display_element_size(frame.element_type)
            .ok_or("ndarray plane requires a real scalar element type")?;
        let count = (*rows as usize)
            .checked_mul(*columns as usize)
            .ok_or("ndarray plane dimensions overflow")?;
        let expected = count
            .checked_mul(*planes as usize)
            .and_then(|count| count.checked_mul(element_size))
            .ok_or("ndarray plane byte count overflows")?;
        if frame.bytes.len() != expected {
            return Err("ndarray plane native byte count differs from its shape".into());
        }
        Ok(Self {
            frame,
            index,
            units,
            rows: *rows,
            columns: *columns,
            count,
        })
    }
    fn physical_index(&self, logical_index: usize) -> usize {
        match self.frame.layout {
            NdArrayLayout::RowMajor => self.index * self.count + logical_index,
            NdArrayLayout::ColumnMajor => {
                let row = logical_index / self.columns as usize;
                let column = logical_index % self.columns as usize;
                self.index
                    + self.frame.native_shape[0] as usize * (row + self.rows as usize * column)
            }
            NdArrayLayout::Unsupported(_) => unreachable!("validated plane layout"),
        }
    }
}

impl ScalarFrame for NdArrayPlane<'_> {
    fn shared_sample(
        &self,
    ) -> Option<(&std::sync::Arc<crate::client::SampleBytes>, Option<usize>)> {
        Some((&self.frame.bytes, Some(self.index)))
    }

    fn fits_export(&self) -> Result<crate::fits_export::FitsExportRequest, String> {
        let size =
            display_element_size(self.frame.element_type).ok_or("Unsupported plane scalar type")?;
        if self.count > crate::fits_export::MAX_ARRAY_BYTES / size {
            return Err("Image plane exceeds the FITS export byte limit".into());
        }
        let mut bytes = Vec::with_capacity(self.count * size);
        for logical in 0..self.count {
            let physical = self.physical_index(logical);
            bytes.extend_from_slice(&self.frame.bytes[physical * size..(physical + 1) * size]);
        }
        let mut request = crate::fits_export::FitsExportRequest::from_sample(
            &crate::client::SampleSnapshot::NdArray(self.frame.clone()),
        );
        request.properties["selected_plane"] = serde_json::json!({"axis":0,"index":self.index,"source_shape":self.frame.native_shape,"source_layout":format!("{:?}",self.frame.layout)});
        if let Some(units) = self.units {
            request.properties["units"] = serde_json::json!(units);
        }
        request.array.shape = vec![self.rows as usize, self.columns as usize];
        request.array.layout = NdArrayLayout::RowMajor;
        request.array.bytes = std::sync::Arc::new(crate::client::SampleBytes::new(bytes));
        Ok(request)
    }

    fn metadata_records(&self) -> &[crate::client::SampleMetadataRecord] {
        &self.frame.metadata_records
    }
    fn sample_header(&self) -> Option<crate::client::SampleHeader> {
        self.frame.header
    }
    fn ndarray_schema(&self) -> Option<&str> {
        Some(&self.frame.schema)
    }
    fn ndarray_element_type(&self) -> Option<NdArrayElementType> {
        Some(self.frame.element_type)
    }
    fn ndarray_rank(&self) -> Option<u32> {
        Some(self.frame.native_rank)
    }
    fn node_identity(&self) -> Option<NodeIdentity> {
        Some(self.frame.source)
    }
    fn columns(&self) -> u32 {
        self.columns
    }
    fn rows(&self) -> u32 {
        self.rows
    }
    fn sample_revision(&self) -> u64 {
        self.frame.sample_revision
    }
    fn format_label(&self) -> String {
        self.frame.format_label()
    }
    fn validate(&self) -> Result<usize, String> {
        Ok(self.count)
    }
    fn value(&self, logical_index: usize) -> f64 {
        let physical_index = self.physical_index(logical_index);
        ndarray_physical_value(self.frame, physical_index)
    }
    fn integer_values(&self) -> bool {
        self.frame.integer_values()
    }
}

#[cfg(test)]
mod plane_tests {
    use super::*;
    use crate::client::{ConnectionGeneration, SampleBytes, SampleHeader};
    use std::sync::Arc;

    fn frame(layout: NdArrayLayout) -> NdArrayFrameSnapshot {
        let mut values = vec![0f32; 12];
        for q in 0..2 {
            for y in 0..2 {
                for x in 0..3 {
                    let physical = if layout == NdArrayLayout::RowMajor {
                        q * 6 + y * 3 + x
                    } else {
                        q + 2 * (y + 2 * x)
                    };
                    values[physical] = (100 * q + 10 * y + x) as f32;
                }
            }
        }
        NdArrayFrameSnapshot {
            metadata_records: Vec::new(),
            trigger_classification: None,
            optical_classification: None,
            acquisition: None,
            source: NodeIdentity::new(ConnectionGeneration(1), 42),
            sample_revision: 7,
            header: Some(SampleHeader {
                sequence: 123,
                flags: 0,
                offset: 0,
                timestamp_nanoseconds: Some(456),
                discontinuity: false,
                corrupted: false,
            }),
            native_shape: vec![2, 2, 3],
            native_rank: 3,
            rows: 2,
            columns: 3,
            element_type: NdArrayElementType::F32Le,
            layout,
            schema: "test/named-planes/1".into(),
            bytes: Arc::new(SampleBytes::new(
                values.into_iter().flat_map(f32::to_le_bytes).collect(),
            )),
        }
    }

    #[test]
    fn plane_export_copies_exact_source_values_in_display_order() {
        for layout in [NdArrayLayout::RowMajor, NdArrayLayout::ColumnMajor] {
            let mut source = frame(layout);
            let request = NdArrayPlane::new(&source, 1, None)
                .unwrap()
                .fits_export()
                .unwrap();
            source.bytes = Arc::new(SampleBytes::new(vec![0; source.bytes.len()]));
            assert_eq!(request.array.shape, [2, 3]);
            assert_eq!(request.array.layout, NdArrayLayout::RowMajor);
            let values: Vec<_> = request
                .array
                .bytes
                .as_chunks::<4>()
                .0
                .iter()
                .map(|value| f32::from_le_bytes(*value))
                .collect();
            assert_eq!(values, [100.0, 101.0, 102.0, 110.0, 111.0, 112.0]);
            assert_eq!(request.properties["selected_plane"]["index"], 1);
            assert_eq!(
                request.properties["selected_plane"]["source_layout"],
                format!("{layout:?}")
            );
            assert_eq!(request.properties["publication_header"]["sequence"], "123");
            assert!(crate::fits_export::encode_fits(&request).is_ok());
        }
    }

    #[test]
    fn plane_export_freezes_the_selected_unit_for_the_fits_image() {
        let mut source = frame(NdArrayLayout::RowMajor);
        source.native_shape[0] = 3;
        let mut bytes = source.bytes.to_vec();
        bytes.extend((200..206).flat_map(|value| (value as f32).to_le_bytes()));
        source.bytes = Arc::new(SampleBytes::new(bytes));
        let directory = tempfile::tempdir().unwrap();

        let mut units = [Some("m".to_owned()), Some("V".to_owned()), None];
        let requests: Vec<_> = units
            .iter()
            .enumerate()
            .map(|(index, unit)| {
                NdArrayPlane::new(&source, index, unit.as_deref())
                    .unwrap()
                    .fits_export()
                    .unwrap()
            })
            .collect();
        units.fill(None);
        for (index, (request, unit)) in requests
            .iter()
            .zip([Some("m"), Some("V"), None])
            .enumerate()
        {
            assert_eq!(request.properties["selected_plane"]["index"], index);
            assert_eq!(request.properties["units"].as_str(), unit);
            let path = directory.path().join(format!("plane-{index}.fits"));
            std::fs::write(&path, crate::fits_export::encode_fits(request).unwrap()).unwrap();
            let mut file = fitsio::FitsFile::open(path).unwrap();
            let image = file.primary_hdu().unwrap();
            assert_eq!(
                image.read_key::<String>(&mut file, "BUNIT").ok().as_deref(),
                unit
            );
            assert_eq!(
                image.read_section::<Vec<f32>>(&mut file, 0, 1).unwrap(),
                [(100 * index) as f32]
            );
        }
    }

    #[test]
    fn rectangular_named_planes_preserve_layout_values_and_native_identity() {
        for layout in [NdArrayLayout::RowMajor, NdArrayLayout::ColumnMajor] {
            let frame = frame(layout);
            assert!(ScalarFrame::validate(&frame).is_err());
            for q in 0..2 {
                let plane = NdArrayPlane::new(&frame, q, None).unwrap();
                assert_eq!(plane.validate().unwrap(), 6);
                assert_eq!((plane.rows(), plane.columns()), (2, 3));
                assert_eq!(plane.ndarray_rank(), Some(3));
                assert_eq!(plane.sample_header(), frame.header);
                assert_eq!(plane.sample_revision(), frame.sample_revision);
                assert_eq!(plane.node_identity(), Some(frame.source));
                assert_eq!(plane.ndarray_schema(), Some(frame.schema.as_str()));
                let actual: Vec<_> = (0..6).map(|i| plane.value(i)).collect();
                let base = (100 * q) as f64;
                assert_eq!(
                    actual,
                    [
                        base,
                        base + 1.,
                        base + 2.,
                        base + 10.,
                        base + 11.,
                        base + 12.
                    ]
                );
            }
        }
    }

    #[test]
    fn named_plane_rejects_invalid_shape_layout_payload_and_selection() {
        let original = frame(NdArrayLayout::RowMajor);
        assert!(NdArrayPlane::new(&original, 2, None).is_err());
        for mutation in 0..7 {
            let mut frame = original.clone();
            match mutation {
                0 => frame.native_rank = 2,
                1 => frame.native_shape = vec![2, 3],
                2 => frame.native_shape = vec![2, 0, 3],
                3 => frame.bytes = Arc::new(SampleBytes::new(vec![0; 47])),
                4 => frame.layout = NdArrayLayout::Unsupported(0),
                5 => frame.element_type = NdArrayElementType::Unsupported(0),
                _ => frame.native_shape = vec![u32::MAX; 3],
            }
            assert!(
                NdArrayPlane::new(&frame, 0, None).is_err(),
                "case {mutation}"
            );
        }
    }
}
