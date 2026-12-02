use super::projection::{self, CHUNK_BYTES, MAX_SAMPLE, Metadata, SampleChunk};
use crate::client::{NodeIdentity, ObservationKind, SampleSnapshot};

#[derive(Default)]
pub(super) struct Assembler {
    pending: Option<Pending>,
    last_revision: Option<u64>,
    last_frame: Option<u64>,
    max_sample: Option<usize>,
}
struct Pending {
    frame: u64,
    metadata_bytes: Vec<u8>,
    metadata: Metadata,
    bytes: Vec<u8>,
}

/// Assign client ordering across sample socket lifetimes. Native revision checks
/// stay in each assembler; the SPA Header and sample data are unchanged.
pub(super) fn assign_revision(
    sample: &mut SampleSnapshot,
    revision: &mut u64,
) -> Result<(), String> {
    let next = revision
        .checked_add(1)
        .ok_or("local sample revision exhausted")?;
    match sample {
        SampleSnapshot::Video(frame) => frame.sample_revision = next,
        SampleSnapshot::NdArray(frame) => frame.sample_revision = next,
    }
    *revision = next;
    Ok(())
}

impl Assembler {
    pub fn for_profile(full: bool) -> Self {
        Self {
            max_sample: Some(if full {
                projection::MAX_FULL_SAMPLE
            } else {
                MAX_SAMPLE
            }),
            ..Self::default()
        }
    }
    /// One ordered, non-overlapping frame. Credit is released by the transport
    /// only after the returned owned sample has entered the client event queue.
    pub fn push(
        &mut self,
        frame: u64,
        chunk: SampleChunk<'_>,
        source: NodeIdentity,
        kind: ObservationKind,
    ) -> Result<Option<SampleSnapshot>, String> {
        let SampleChunk {
            offset,
            total,
            metadata: meta,
            bytes: chunk,
        } = chunk;
        let offset = usize::try_from(offset).map_err(|_| "negative sample offset")?;
        let total = usize::try_from(total).map_err(|_| "negative sample size")?;
        if total == 0
            || total > self.max_sample.unwrap_or(MAX_SAMPLE)
            || chunk.is_empty()
            || chunk.len() > CHUNK_BYTES
            || offset.checked_add(chunk.len()).is_none_or(|n| n > total)
        {
            return Err("sample chunk exceeds bounds".into());
        }
        if self.pending.is_none() {
            if offset != 0 || self.last_frame.is_some_and(|last| frame <= last) {
                return Err("sample frame is stale or begins at nonzero offset".into());
            }
            let metadata = projection::metadata_for_limit(
                meta,
                source,
                kind,
                self.max_sample.unwrap_or(MAX_SAMPLE),
            )?;
            if metadata.byte_len != total
                || self
                    .last_revision
                    .is_some_and(|last| metadata.revision <= last)
            {
                return Err("sample size or revision mismatch".into());
            }
            self.pending = Some(Pending {
                frame,
                metadata_bytes: meta.to_vec(),
                metadata,
                bytes: Vec::with_capacity(total),
            });
        }
        let pending = self.pending.as_mut().ok_or("missing sample assembly")?;
        if pending.frame != frame
            || pending.metadata_bytes != meta
            || pending.metadata.byte_len != total
            || pending.bytes.len() != offset
        {
            return Err("sample frame, metadata, or chunk order changed".into());
        }
        pending.bytes.extend_from_slice(chunk);
        if pending.bytes.len() != total {
            return Ok(None);
        }
        let pending = self.pending.take().ok_or("missing completed sample")?;
        let revision = pending.metadata.revision;
        let sample = pending.metadata.sample(pending.bytes)?;
        self.last_revision = Some(revision);
        self.last_frame = Some(frame);
        Ok(Some(sample))
    }
}
