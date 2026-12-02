//! Target-neutral, lossless FITS encoding of already owned sample snapshots.
//!
//! FITS axis one is the last logical ndarray axis. Column-major input is
//! reordered without changing scalar representations. No rendering, acquisition,
//! interpolation or device access takes place here.

mod headers;
mod stream;

pub use stream::FitsStream;
use stream::{write_array, write_chunks, write_padding, write_samples};

use std::{
    io::{self, Write},
    sync::Arc,
};

use fitsio_pure::{
    bintable::{self, BinaryColumnDescriptor, BinaryColumnType},
    block::{BLOCK_SIZE, padded_byte_len},
    extension::{ExtensionType, build_extension_header},
    header::{Card, serialize_header},
    primary::build_primary_header,
    value::Value,
};
use serde::Serialize;
use serde_json::json;

use crate::client::{
    NdArrayElementType, NdArrayLayout, SampleBytes, SampleSnapshot, VideoPixelFormat,
};

/// Maximum raw or encoded primary array payload admitted by one export.
pub const MAX_ARRAY_BYTES: usize = 128 * 1024 * 1024;
/// Maximum encoded metadata payload.
pub const MAX_PROPERTIES_BYTES: usize = 4 * 1024 * 1024;
/// Maximum complete encoded file, including optional geometry and display data.
pub const MAX_EXPORT_BYTES: usize = 192 * 1024 * 1024;

const MAX_GEOMETRY_BYTES: usize = 64 * 1024 * 1024;
const MAX_GEOMETRY_ROW_BYTES: usize = 57;
const CHUNK_BYTES: usize = 1024 * 1024;

/// Owned scalar bytes and exact logical dimensions, independent of transport.
#[derive(Clone, Debug)]
pub struct FitsArray {
    /// Logical ndarray dimensions, with the last axis represented by FITS NAXIS1.
    pub shape: Vec<usize>,
    /// Native scalar representation. Unsupported FITS types cause an error.
    pub element_type: NdArrayElementType,
    /// Native contiguous storage order.
    pub layout: NdArrayLayout,
    /// Owned little-endian sample bytes; floats retain their original bits.
    pub bytes: Arc<SampleBytes>,
}

/// One actuator's owner or layout facts, in unchanged command order.
#[derive(Clone, Debug, PartialEq, Serialize, serde::Deserialize)]
pub struct ActuatorGeometry {
    /// Original zero-based command index; must equal its vector position.
    pub index: u32,
    /// Native Cartesian coordinates, when available from the selected layout.
    pub native_position: Option<[f64; 2]>,
    /// Owner-published normalized pupil coordinates, when available.
    pub pupil_position: Option<[f64; 2]>,
    /// Source layout row and column, when available.
    pub row_column: Option<[u32; 2]>,
    /// Available pupil membership fact, without inferring absent geometry.
    pub inside_pupil: Option<bool>,
}

/// Optional DM facts accompanying an unchanged native actuator vector.
#[derive(Clone, Debug, PartialEq, Serialize, serde::Deserialize)]
pub struct DmExport {
    /// Exact command-indexed geometry. Empty means unavailable.
    pub geometry: Vec<ActuatorGeometry>,
    /// Optional values already prepared by the panel, before interpolation.
    pub displayed_values: Option<Vec<f32>>,
    /// Whether the optional displayed vector has piston removed.
    pub piston_removed: bool,
    /// Whether the optional displayed vector has its fitted tip and tilt removed.
    pub tip_tilt_removed: bool,
}

/// Frozen export content. Hosts manage the destination and publish completed files.
#[derive(Clone, Debug)]
pub struct FitsExportRequest {
    /// Primary, unmodified numerical product.
    pub array: FitsArray,
    /// Owned typed properties and provenance; exact wide integers use strings.
    pub properties: serde_json::Value,
    /// Optional DM geometry and separately labelled displayed values.
    pub dm: Option<DmExport>,
}

impl FitsExportRequest {
    /// Copy already owned sample facts; publication and acquisition stay distinct.
    ///
    /// No native calls occur. Adapter revisions and all full-width identifiers
    /// use decimal strings, so JSON consumers cannot silently round them.
    pub fn from_sample(sample: &SampleSnapshot) -> Self {
        let (array, records, header, acquisition, schema) = match sample {
            SampleSnapshot::NdArray(frame) => (
                FitsArray {
                    shape: frame.native_shape.iter().map(|&n| n as usize).collect(),
                    element_type: frame.element_type,
                    layout: frame.layout,
                    bytes: frame.bytes.clone(),
                },
                &frame.metadata_records,
                frame.header,
                frame.acquisition,
                Some(frame.schema.as_str()),
            ),
            SampleSnapshot::Video(frame) => (
                FitsArray {
                    shape: vec![frame.height as usize, frame.width as usize],
                    element_type: match frame.format {
                        VideoPixelFormat::Gray8 => NdArrayElementType::U8,
                        VideoPixelFormat::Gray16Le => NdArrayElementType::U16Le,
                    },
                    layout: NdArrayLayout::RowMajor,
                    bytes: frame.pixels.clone(),
                },
                &frame.metadata_records,
                frame.header,
                None,
                None,
            ),
        };
        let source = sample.source();
        let mut properties = json!({
            "origin": "owned_observation",
            "node_identity": {
                "connection_generation": source.connection_generation.0.to_string(),
                "object_id": source.object_id.to_string(),
                "object_serial": source.object_serial.map(|n| n.to_string()),
            },
            "adapter_sample_revision": sample.sample_revision().to_string(),
            "schema": schema,
            "publication_header": header.map(|h| json!({
                "sequence": h.sequence.to_string(), "flags": h.flags, "offset": h.offset,
                "timestamp_nanoseconds": h.timestamp_nanoseconds.map(|n| n.to_string()),
                "discontinuity": h.discontinuity, "corrupted": h.corrupted,
            })),
            "acquisition": acquisition.map(|a| json!({
                "domain": a.domain, "generation": a.generation.to_string(),
                "sequence": a.sequence.to_string(),
            })),
            "metadata_records": records,
        });
        if let SampleSnapshot::NdArray(frame) = sample {
            properties["trigger_classification"] = json!(frame.trigger_classification);
            properties["optical_classification"] = json!(frame.optical_classification);
        }
        Self {
            array,
            properties,
            dm: None,
        }
    }
}

/// Return a complete FITS file in memory. See [`write_fits`] for the file format.
pub fn encode_fits(request: &FitsExportRequest) -> Result<Vec<u8>, String> {
    let export = PreparedExport::from_request(request)?;
    let mut output = Vec::new();
    output
        .try_reserve_exact(export.byte_len)
        .map_err(|_| "Unable to allocate FITS export")?;
    export.write(request, &mut output).map_err(write_error)?;
    Ok(output)
}

/// Stream a bounded FITS file to a sink in writes of at most 1 MiB.
///
/// The primary HDU contains exact source values. Optional GEOMETRY and DISPLAYED
/// extensions retain native command indexing. PROPERTIES contains the complete
/// UTF-8 JSON document in a fixed-length byte column named JSON_UTF8.
///
/// Request validation takes place before the first write. An I/O failure can
/// leave a partial file in the sink. The caller owns flushing and publication.
pub fn write_fits(request: &FitsExportRequest, output: &mut impl Write) -> Result<(), String> {
    PreparedExport::from_request(request)?
        .write(request, output)
        .map_err(write_error)
}

struct PreparedExport {
    dimensions: Dimensions,
    primary_header: Vec<u8>,
    geometry: Option<Geometry>,
    displayed_header: Option<Vec<u8>>,
    properties_header: Vec<u8>,
    properties: Vec<u8>,
    byte_len: usize,
}

impl PreparedExport {
    fn from_request(request: &FitsExportRequest) -> Result<Self, String> {
        Self::new(
            &request.array.shape,
            request.array.element_type,
            request.array.layout,
            request.array.bytes.len(),
            &request.properties,
            request.dm.as_ref(),
        )
    }

    fn new(
        shape: &[usize],
        element_type: NdArrayElementType,
        layout: NdArrayLayout,
        source_len: usize,
        facts: &serde_json::Value,
        dm: Option<&DmExport>,
    ) -> Result<Self, String> {
        let dimensions = Dimensions::validate(shape, element_type, layout, source_len)?;
        if let Some(dm) = dm {
            validate_dm(dm, shape, dimensions.count)?;
        }
        let properties = encode_properties(shape, element_type, layout, facts, dm)?;
        let primary_header = primary_header(shape, element_type, &dimensions, facts)?;
        let properties_header = table_header(
            "PROPERTIES",
            &[column(
                "JSON_UTF8",
                BinaryColumnType::Byte,
                properties.len(),
            )],
            1,
            &[card("ENCODING", Value::String("UTF-8".into()))?],
        )?;
        let mut byte_len = primary_header.len()
            + padded_byte_len(dimensions.output_bytes)
            + properties_header.len()
            + padded_byte_len(properties.len());
        let mut geometry = None;
        let mut displayed_header = None;
        if let Some(dm) = dm {
            if !dm.geometry.is_empty() {
                let table = Geometry::new(&dm.geometry)?;
                byte_len += table.header.len() + padded_byte_len(table.data_bytes());
                geometry = Some(table);
            }
            if let Some(values) = &dm.displayed_values {
                let header = displayed_image_header(dm, values.len(), facts)?;
                byte_len +=
                    header.len() + padded_byte_len(std::mem::size_of_val(values.as_slice()));
                displayed_header = Some(header);
            }
        }
        if byte_len > MAX_EXPORT_BYTES {
            return Err("FITS export exceeds the bounded file size".into());
        }
        Ok(Self {
            dimensions,
            primary_header,
            geometry,
            displayed_header,
            properties_header,
            properties,
            byte_len,
        })
    }

    fn write(&self, request: &FitsExportRequest, output: &mut impl Write) -> io::Result<()> {
        let mut scratch = vec![0; self.byte_len.min(CHUNK_BYTES)];
        let array = &request.array;
        let column_major = (array.layout == NdArrayLayout::ColumnMajor).then_some((
            array.shape.as_slice(),
            self.dimensions.column_strides.as_slice(),
        ));
        write_chunks(output, &self.primary_header)?;
        write_array(
            output,
            &mut scratch,
            array.element_type,
            &array.bytes,
            column_major,
        )?;
        self.write_extensions(output, &mut scratch, request.dm.as_ref())
    }

    fn write_extensions(
        &self,
        output: &mut impl Write,
        scratch: &mut [u8],
        dm: Option<&DmExport>,
    ) -> io::Result<()> {
        write_padding(output, self.dimensions.output_bytes)?;
        if let Some(dm) = dm {
            if let Some(geometry) = &self.geometry {
                geometry.write(output, scratch, &dm.geometry)?;
            }
            if let (Some(header), Some(values)) = (&self.displayed_header, &dm.displayed_values) {
                write_chunks(output, header)?;
                write_samples(output, scratch, values.iter().copied(), f32::to_be_bytes)?;
                write_padding(output, std::mem::size_of_val(values.as_slice()))?;
            }
        }
        write_chunks(output, &self.properties_header)?;
        write_chunks(output, &self.properties)?;
        write_padding(output, self.properties.len())
    }
}

struct Dimensions {
    count: usize,
    source_width: usize,
    bitpix: i64,
    output_bytes: usize,
    column_strides: Vec<usize>,
}

impl Dimensions {
    fn validate(
        shape: &[usize],
        element_type: NdArrayElementType,
        layout: NdArrayLayout,
        source_len: usize,
    ) -> Result<Self, String> {
        if shape.is_empty()
            || shape.len() > crate::client::MAX_NDARRAY_DIMENSIONS
            || shape.contains(&0)
        {
            return Err("FITS requires a nonempty, bounded shape with nonzero dimensions".into());
        }
        if matches!(layout, NdArrayLayout::Unsupported(_)) {
            return Err("Unsupported ndarray layout for FITS export".into());
        }
        let (width, bitpix): (usize, i64) = match element_type {
            NdArrayElementType::Bool8 | NdArrayElementType::U8 => (1, 8),
            // FITS has no signed byte image, so I8 is stored exactly as I16.
            NdArrayElementType::I8 => (1, 16),
            NdArrayElementType::I16Le | NdArrayElementType::U16Le => (2, 16),
            NdArrayElementType::I32Le | NdArrayElementType::U32Le => (4, 32),
            NdArrayElementType::I64Le | NdArrayElementType::U64Le => (8, 64),
            NdArrayElementType::F32Le => (4, -32),
            NdArrayElementType::F64Le => (8, -64),
            _ => return Err("Unsupported scalar type for lossless FITS export".into()),
        };
        let mut count = 1usize;
        let mut column_strides = Vec::with_capacity(shape.len());
        for &dimension in shape {
            if dimension > i64::MAX as usize {
                return Err("FITS dimension exceeds its integer range".into());
            }
            column_strides.push(count);
            count = count
                .checked_mul(dimension)
                .ok_or("FITS dimensions overflow")?;
        }
        let bytes = count
            .checked_mul(width)
            .filter(|&n| n <= MAX_ARRAY_BYTES)
            .ok_or("FITS source array exceeds the bounded payload size")?;
        if bytes != source_len {
            return Err("FITS source byte length does not match its dtype and shape".into());
        }
        let output_bytes = count
            .checked_mul(bitpix.unsigned_abs() as usize / 8)
            .filter(|&n| n <= MAX_ARRAY_BYTES)
            .ok_or("FITS image exceeds the bounded payload size")?;
        Ok(Self {
            count,
            source_width: width,
            bitpix,
            output_bytes,
            column_strides,
        })
    }
}

fn primary_header(
    shape: &[usize],
    element_type: NdArrayElementType,
    dims: &Dimensions,
    properties: &serde_json::Value,
) -> Result<Vec<u8>, String> {
    let mut extra = headers::cards(properties)?;
    extra.push(card("EXTEND", Value::Logical(true))?);
    if let Some(units) = units_card(properties)? {
        extra.push(units);
    }
    match element_type {
        NdArrayElementType::U16Le => extra.push(card("BZERO", Value::Integer(32768))?),
        NdArrayElementType::U32Le => extra.push(card("BZERO", Value::Integer(2147483648))?),
        NdArrayElementType::U64Le => {
            // The library's Value::Integer is i64. A fixed standard numeric card
            // avoids routing 2^63 through its shortened floating-point formatter.
            extra.push(Card {
                keyword: *b"BZERO   ",
                value: None,
                comment: Some("=  9223372036854775808".into()),
            });
        }
        _ => {}
    }
    if matches!(
        element_type,
        NdArrayElementType::U16Le | NdArrayElementType::U32Le | NdArrayElementType::U64Le
    ) {
        extra.push(card("BSCALE", Value::Integer(1))?);
    }
    let axes: Vec<_> = shape.iter().copied().rev().collect();
    let mut cards = build_primary_header(dims.bitpix, &axes).map_err(fits_error)?;
    cards.extend(extra);
    serialize_header(&cards).map_err(fits_error)
}

fn displayed_image_header(
    dm: &DmExport,
    count: usize,
    properties: &serde_json::Value,
) -> Result<Vec<u8>, String> {
    let mut cards =
        build_extension_header(ExtensionType::Image, -32, &[count], 0, 1).map_err(fits_error)?;
    cards.extend([
        card("EXTNAME", Value::String("DISPLAYED".into()))?,
        card("PISTONRM", Value::Logical(dm.piston_removed))?,
        card("TIPTLTRM", Value::Logical(dm.tip_tilt_removed))?,
    ]);
    cards.extend(units_card(properties)?);
    serialize_header(&cards).map_err(fits_error)
}

fn validate_dm(dm: &DmExport, shape: &[usize], count: usize) -> Result<(), String> {
    if shape.len() != 1 {
        return Err("DM FITS export requires a rank-one actuator vector".into());
    }
    if !dm.geometry.is_empty() && dm.geometry.len() != count {
        return Err("DM geometry length differs from the actuator vector".into());
    }
    if count > MAX_GEOMETRY_BYTES / MAX_GEOMETRY_ROW_BYTES {
        return Err("DM geometry exceeds the bounded payload size".into());
    }
    if let Some(values) = &dm.displayed_values {
        if values.len() != count {
            return Err("Displayed DM vector length differs from the source".into());
        }
    } else if dm.piston_removed || dm.tip_tilt_removed {
        return Err("Display transforms require a supplied displayed vector".into());
    }
    if let Some(first) = dm.geometry.first() {
        for (index, actuator) in dm.geometry.iter().enumerate() {
            if actuator.index as usize != index {
                return Err("DM geometry must preserve native command indices".into());
            }
            if actuator.native_position.is_some() != first.native_position.is_some()
                || actuator.pupil_position.is_some() != first.pupil_position.is_some()
                || actuator.row_column.is_some() != first.row_column.is_some()
                || actuator.inside_pupil.is_some() != first.inside_pupil.is_some()
            {
                return Err(
                    "DM geometry facts must be consistently available across actuators".into(),
                );
            }
            if actuator
                .native_position
                .iter()
                .chain(&actuator.pupil_position)
                .flatten()
                .any(|n| !n.is_finite())
            {
                return Err("DM geometry coordinates must be finite".into());
            }
        }
    }
    Ok(())
}

struct Geometry {
    header: Vec<u8>,
    row_width: usize,
    rows: usize,
}

impl Geometry {
    fn new(geometry: &[ActuatorGeometry]) -> Result<Self, String> {
        let mut columns = vec![column("INDEX", BinaryColumnType::Long, 1)];
        let first = &geometry[0];
        if first.native_position.is_some() {
            columns.push(column("NATIVE_X", BinaryColumnType::Double, 1));
            columns.push(column("NATIVE_Y", BinaryColumnType::Double, 1));
        }
        if first.pupil_position.is_some() {
            columns.push(column("PUPIL_X", BinaryColumnType::Double, 1));
            columns.push(column("PUPIL_Y", BinaryColumnType::Double, 1));
        }
        if first.row_column.is_some() {
            columns.push(column("ROW", BinaryColumnType::Long, 1));
            columns.push(column("COLUMN", BinaryColumnType::Long, 1));
        }
        if first.inside_pupil.is_some() {
            columns.push(column("INSIDE", BinaryColumnType::Logical, 1));
        }
        Ok(Self {
            header: table_header("GEOMETRY", &columns, geometry.len(), &[])?,
            row_width: columns.iter().map(|column| column.byte_width).sum(),
            rows: geometry.len(),
        })
    }

    fn data_bytes(&self) -> usize {
        self.row_width * self.rows
    }

    fn write(
        &self,
        output: &mut impl Write,
        scratch: &mut [u8],
        geometry: &[ActuatorGeometry],
    ) -> io::Result<()> {
        write_chunks(output, &self.header)?;
        for rows in geometry.chunks(scratch.len() / self.row_width) {
            let chunk = &mut scratch[..rows.len() * self.row_width];
            for (row, actuator) in chunk.chunks_exact_mut(self.row_width).zip(rows) {
                let (columns, logical) = row.as_chunks_mut::<8>();
                let (index, columns) = columns.split_first_mut().expect("INDEX column");
                *index = u64::from(actuator.index).to_be_bytes();
                let coordinates = [actuator.native_position, actuator.pupil_position]
                    .into_iter()
                    .flatten()
                    .flatten()
                    .map(f64::to_be_bytes);
                let row_column = actuator
                    .row_column
                    .into_iter()
                    .flatten()
                    .map(|n| u64::from(n).to_be_bytes());
                for (dst, value) in columns.iter_mut().zip(coordinates.chain(row_column)) {
                    *dst = value;
                }
                if let Some(inside) = actuator.inside_pupil {
                    logical[0] = if inside { b'T' } else { b'F' };
                }
            }
            output.write_all(chunk)?;
        }
        write_padding(output, self.data_bytes())
    }
}

fn column(name: &str, col_type: BinaryColumnType, repeat: usize) -> BinaryColumnDescriptor {
    BinaryColumnDescriptor {
        name: Some(name.into()),
        repeat,
        col_type,
        byte_width: repeat * bintable::binary_type_byte_size(&col_type),
        tdim: None,
    }
}

fn table_header(
    name: &str,
    columns: &[BinaryColumnDescriptor],
    rows: usize,
    extra: &[Card],
) -> Result<Vec<u8>, String> {
    let mut cards = bintable::build_binary_table_cards(columns, rows, 0).map_err(fits_error)?;
    cards.push(card("EXTNAME", Value::String(name.into()))?);
    cards.extend_from_slice(extra);
    serialize_header(&cards).map_err(fits_error)
}

#[derive(Serialize)]
struct Properties<'a> {
    format: &'static str,
    native_shape: &'a [usize],
    native_dtype: String,
    native_layout: &'static str,
    fits_axis_order: &'static str,
    properties: &'a serde_json::Value,
    displayed: Option<Displayed>,
}

#[derive(Serialize)]
struct Displayed {
    extension: &'static str,
    piston_removed: bool,
    tip_tilt_removed: bool,
}

fn encode_properties(
    shape: &[usize],
    element_type: NdArrayElementType,
    layout: NdArrayLayout,
    facts: &serde_json::Value,
    dm: Option<&DmExport>,
) -> Result<Vec<u8>, String> {
    let properties = Properties {
        format: "pipewireao-gui-fits",
        native_shape: shape,
        native_dtype: format!("{element_type:?}"),
        native_layout: match layout {
            NdArrayLayout::RowMajor => "row_major",
            NdArrayLayout::ColumnMajor => "column_major",
            NdArrayLayout::Unsupported(_) => unreachable!("validated layout"),
        },
        fits_axis_order: "NAXIS1 is the last native shape axis",
        properties: facts,
        displayed: dm.and_then(|dm| {
            dm.displayed_values.as_ref().map(|_| Displayed {
                extension: "DISPLAYED",
                piston_removed: dm.piston_removed,
                tip_tilt_removed: dm.tip_tilt_removed,
            })
        }),
    };
    struct Bounded(Vec<u8>);
    impl std::io::Write for Bounded {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            if bytes.len() > MAX_PROPERTIES_BYTES.saturating_sub(self.0.len()) {
                return Err(std::io::Error::other(
                    "FITS properties exceed the bounded metadata size",
                ));
            }
            self.0.extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut output = Bounded(Vec::new());
    serde_json::to_writer(&mut output, &properties).map_err(|e| format!("FITS properties: {e}"))?;
    Ok(output.0)
}

fn card(keyword: &str, value: Value) -> Result<Card, String> {
    Card::new(keyword, value).map_err(fits_error)
}

fn units_card(properties: &serde_json::Value) -> Result<Option<Card>, String> {
    let Some(units) = properties.get("units").and_then(serde_json::Value::as_str) else {
        return Ok(None);
    };
    // FITS header strings are printable ASCII. The two SI micro symbols have
    // the same ASCII prefix spelling; the numerical samples are unchanged.
    // Preserve the complete original label in UTF-8 PROPERTIES in all cases.
    if units.len() > 256 {
        return Ok(None);
    }
    let ascii = units.replace(['μ', 'µ'], "u");
    if ascii.bytes().all(|b| (32..=126).contains(&b)) {
        card("BUNIT", Value::String(ascii)).map(Some)
    } else {
        Ok(None)
    }
}

fn fits_error(error: fitsio_pure::Error) -> String {
    format!("FITS encoding: {error}")
}

fn write_error(error: io::Error) -> String {
    format!("FITS writing: {error}")
}

#[cfg(test)]
mod tests;
