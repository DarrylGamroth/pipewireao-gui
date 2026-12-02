use super::{
    BLOCK_SIZE, CHUNK_BYTES, DmExport, NdArrayElementType, NdArrayLayout, PreparedExport,
    padded_byte_len, write_error,
};
use std::io::{self, Write};

/// Incremental FITS export from sequential row-major source bytes.
pub struct FitsStream<W> {
    output: W,
    export: PreparedExport,
    element_type: NdArrayElementType,
    remaining: usize,
    write_failed: bool,
    scratch: Vec<u8>,
    dm: Option<DmExport>,
}

impl<W: Write> FitsStream<W> {
    /// Validate the complete export and write the primary header.
    ///
    /// `source_len` is the exact length of the row-major, little-endian source.
    /// The caller owns flushing and publication of the completed file.
    pub fn new(
        mut output: W,
        shape: &[usize],
        element_type: NdArrayElementType,
        source_len: usize,
        properties: &serde_json::Value,
        dm: Option<DmExport>,
    ) -> Result<Self, String> {
        let export = PreparedExport::new(
            shape,
            element_type,
            NdArrayLayout::RowMajor,
            source_len,
            properties,
            dm.as_ref(),
        )?;
        let scratch = vec![0; export.byte_len.min(CHUNK_BYTES)];
        write_chunks(&mut output, &export.primary_header).map_err(write_error)?;
        Ok(Self {
            output,
            export,
            element_type,
            remaining: source_len,
            write_failed: false,
            scratch,
            dm,
        })
    }

    /// Write the next source chunk, which must end on a scalar boundary.
    ///
    /// A length error leaves the stream at the same position. A sink failure
    /// invalidates the stream because the sink may have stored a partial chunk.
    pub fn write_source(&mut self, bytes: &[u8]) -> Result<(), String> {
        if self.write_failed {
            return Err("FITS stream has a prior write failure".into());
        }
        if !bytes
            .len()
            .is_multiple_of(self.export.dimensions.source_width)
        {
            return Err("FITS source chunk ends inside a scalar".into());
        }
        if bytes.len() > self.remaining {
            return Err("FITS source contains more bytes than declared".into());
        }
        if let Err(error) = write_array(
            &mut self.output,
            &mut self.scratch,
            self.element_type,
            bytes,
            None,
        ) {
            self.write_failed = true;
            return Err(write_error(error));
        }
        self.remaining -= bytes.len();
        Ok(())
    }

    /// Validate the source length, write the remaining extensions and return the sink.
    pub fn finish(mut self) -> Result<W, String> {
        if self.write_failed {
            return Err("FITS stream has a prior write failure".into());
        }
        if self.remaining != 0 {
            return Err("FITS source contains fewer bytes than declared".into());
        }
        self.export
            .write_extensions(&mut self.output, &mut self.scratch, self.dm.as_ref())
            .map_err(write_error)?;
        Ok(self.output)
    }
}

pub(super) fn write_array(
    output: &mut impl Write,
    scratch: &mut [u8],
    element_type: NdArrayElementType,
    bytes: &[u8],
    column_major: Option<(&[usize], &[usize])>,
) -> io::Result<()> {
    macro_rules! convert {
        ($convert:expr) => {{
            let (samples, trailing) = bytes.as_chunks();
            debug_assert!(trailing.is_empty());
            if let Some((shape, strides)) = column_major {
                let ordered =
                    (0..samples.len()).map(|index| samples[column_index(index, shape, strides)]);
                write_samples(output, scratch, ordered, $convert)
            } else {
                write_samples(output, scratch, samples.iter().copied(), $convert)
            }
        }};
    }
    use NdArrayElementType::*;
    match element_type {
        Bool8 | U8 if column_major.is_none() => write_chunks(output, bytes),
        Bool8 | U8 => convert!(|bytes: [u8; 1]| bytes),
        I8 => convert!(|[n]| i16::from(n as i8).to_be_bytes()),
        I16Le => convert!(|bytes| u16::from_le_bytes(bytes).to_be_bytes()),
        U16Le => convert!(|bytes| (u16::from_le_bytes(bytes) ^ 0x8000).to_be_bytes()),
        I32Le | F32Le => convert!(|bytes| u32::from_le_bytes(bytes).to_be_bytes()),
        U32Le => convert!(|bytes| (u32::from_le_bytes(bytes) ^ 0x8000_0000).to_be_bytes()),
        I64Le | F64Le => convert!(|bytes| u64::from_le_bytes(bytes).to_be_bytes()),
        U64Le => convert!(|bytes| (u64::from_le_bytes(bytes) ^ (1 << 63)).to_be_bytes()),
        _ => unreachable!("validated scalar type"),
    }
}

fn column_index(mut index: usize, shape: &[usize], strides: &[usize]) -> usize {
    let mut native = 0;
    for (&dimension, &stride) in shape.iter().zip(strides).rev() {
        native += (index % dimension) * stride;
        index /= dimension;
    }
    native
}

pub(super) fn write_samples<T, const N: usize>(
    output: &mut impl Write,
    scratch: &mut [u8],
    mut samples: impl ExactSizeIterator<Item = T>,
    convert: impl Fn(T) -> [u8; N],
) -> io::Result<()> {
    let capacity = scratch.len() / N;
    while samples.len() > 0 {
        let count = samples.len().min(capacity);
        let chunk = &mut scratch[..count * N];
        let (encoded, _) = chunk.as_chunks_mut::<N>();
        for (dst, value) in encoded.iter_mut().zip(&mut samples) {
            *dst = convert(value);
        }
        output.write_all(chunk)?;
    }
    Ok(())
}

pub(super) fn write_chunks(output: &mut impl Write, bytes: &[u8]) -> io::Result<()> {
    for chunk in bytes.chunks(CHUNK_BYTES) {
        output.write_all(chunk)?;
    }
    Ok(())
}

pub(super) fn write_padding(output: &mut impl Write, len: usize) -> io::Result<()> {
    const ZEROS: [u8; BLOCK_SIZE] = [0; BLOCK_SIZE];
    output.write_all(&ZEROS[..padded_byte_len(len) - len])
}
