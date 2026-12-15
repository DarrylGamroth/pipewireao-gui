//! Owned raw telemetry for charts. These records never enter live controls, grouped
//! acquisition, or the last-frame cache. A new format or source epoch starts a new ring.
use super::{NdArrayFrameSnapshot, SampleBytes};
use std::{collections::VecDeque, sync::Arc};

const MAX_RECORDS: usize = 8192;
const MAX_BYTES: usize = 8 * 1024 * 1024;
const PREFIX: usize = 17;

#[derive(Clone, Debug, Default)]
pub struct ObservationHistory {
    template: Option<NdArrayFrameSnapshot>,
    records: VecDeque<Record>,
}
#[derive(Clone, Debug)]
struct Record {
    sequence: u64,
    time: i64,
    gap: bool,
    bytes: Arc<SampleBytes>,
}

impl ObservationHistory {
    pub fn eligible(f: &NdArrayFrameSnapshot) -> bool {
        f.header
            .is_some_and(|h| !h.corrupted && h.timestamp_nanoseconds.is_some_and(|t| t >= 0))
            && (f.native_rank == 1
                || (f.native_rank == 2
                    && (f.columns == 1 || f.rows == 1 || f.rows == 2 || f.columns == 2)))
            && !f.bytes.is_empty()
            && f.bytes.len() <= 4096
            && f.schema != crate::schemas::WELCH_PSD_F64_V1
    }
    fn compatible(&self, f: &NdArrayFrameSnapshot) -> bool {
        self.template.as_ref().is_some_and(|t| {
            t.source == f.source
                && t.schema == f.schema
                && t.native_shape == f.native_shape
                && t.element_type == f.element_type
                && t.layout == f.layout
                && t.bytes.len() == f.bytes.len()
                && match (t.acquisition, f.acquisition) {
                    (Some(a), Some(b)) => a.same_epoch(b),
                    (None, None) => true,
                    _ => false,
                }
        })
    }
    fn append(&mut self, r: Record) {
        if let Some(last) = self.records.back() {
            if last.sequence == r.sequence && last.time == r.time && last.bytes[..] == r.bytes[..] {
                return;
            }
            if last.sequence >= r.sequence || last.time >= r.time {
                self.records.clear();
            }
        }
        let cap = MAX_RECORDS.min(MAX_BYTES / (r.bytes.len() + 64));
        if self.records.len() >= cap {
            self.records.pop_front();
        }
        self.records.push_back(r);
    }
    pub fn push(&mut self, frame: &NdArrayFrameSnapshot) {
        if !Self::eligible(frame) {
            *self = Self::default();
            return;
        }
        if !self.compatible(frame) {
            self.records.clear();
            let mut template = frame.clone();
            template.metadata_records.clear();
            template.bytes = Arc::new(SampleBytes::new(frame.bytes.to_vec()));
            self.template = Some(template);
        }
        let h = frame.header.unwrap();
        if !frame.bytes.backfill.is_empty() {
            let watermark = self.records.back().map(|r| r.sequence);
            let width = PREFIX + frame.bytes.len();
            for row in frame.bytes.backfill.chunks_exact(width) {
                let sequence = u64::from_le_bytes(row[..8].try_into().unwrap());
                let time = i64::from_le_bytes(row[8..16].try_into().unwrap());
                if watermark.is_none_or(|s| sequence > s) {
                    self.append(Record {
                        sequence,
                        time,
                        gap: row[16] != 0,
                        bytes: Arc::new(SampleBytes::new(row[PREFIX..].to_vec())),
                    });
                }
            }
        }
        self.append(Record {
            sequence: h.sequence,
            time: h.timestamp_nanoseconds.unwrap(),
            gap: h.discontinuity,
            bytes: if frame.bytes.backfill.is_empty() {
                frame.bytes.clone()
            } else {
                Arc::new(SampleBytes::new(frame.bytes.to_vec()))
            },
        });
    }

    /// Serialize complete records strictly before the matching live watermark.
    pub fn before(&self, frame: &NdArrayFrameSnapshot, after: Option<u64>) -> Vec<u8> {
        if !self.compatible(frame) {
            return vec![];
        }
        let Some(h) = frame.header else { return vec![] };
        let end = self.records.partition_point(|r| r.sequence < h.sequence);
        if self
            .records
            .get(end)
            .is_none_or(|r| r.sequence != h.sequence || Some(r.time) != h.timestamp_nanoseconds)
        {
            return vec![];
        }
        let start = after
            .map_or(0, |s| self.records.partition_point(|r| r.sequence <= s))
            .min(end);
        let mut data = Vec::with_capacity((end - start) * (PREFIX + frame.bytes.len()));
        for r in self.records.range(start..end) {
            data.extend(r.sequence.to_le_bytes());
            data.extend(r.time.to_le_bytes());
            data.push(u8::from(r.gap));
            data.extend_from_slice(&r.bytes);
        }
        data
    }
    /// Admit only complete, monotonically ordered prefixes of this delivery.
    pub fn attach(frame: &mut NdArrayFrameSnapshot, bytes: Vec<u8>) -> Result<(), String> {
        let width = PREFIX + frame.bytes.len();
        if !Self::eligible(frame)
            || bytes.len() > MAX_BYTES
            || !bytes.len().is_multiple_of(width)
            || bytes.len() / width > MAX_RECORDS
        {
            return Err("Invalid telemetry history size or format".into());
        }
        let h = frame.header.unwrap();
        let (mut seq, mut ts) = (h.sequence, h.timestamp_nanoseconds.unwrap());
        for row in bytes.rchunks_exact(width) {
            let s = u64::from_le_bytes(row[..8].try_into().unwrap());
            let t = i64::from_le_bytes(row[8..16].try_into().unwrap());
            if t < 0 || t >= ts || s >= seq || row[16] > 1 {
                return Err("Invalid telemetry history order".into());
            }
            (seq, ts) = (s, t);
        }
        Arc::get_mut(&mut frame.bytes)
            .ok_or("History requires a fresh frame")?
            .backfill = bytes;
        Ok(())
    }
    pub(crate) fn visit(
        &self,
        f: &NdArrayFrameSnapshot,
        after: Option<(u64, i64)>,
        limit: usize,
        mut visit: impl FnMut(&NdArrayFrameSnapshot),
    ) {
        if !self.compatible(f) {
            return;
        }
        let Some(h) = f.header else { return };
        let first = after
            .map_or(0, |(s, t)| {
                self.records
                    .partition_point(|r| r.sequence <= s || r.time <= t)
            })
            .max(self.records.len().saturating_sub(limit));
        if first + 1 >= self.records.len() {
            return;
        }
        let mut point = f.clone();
        point.metadata_records.clear();
        point.acquisition = None;
        for r in self
            .records
            .range(first..)
            .take_while(|r| r.sequence < h.sequence)
        {
            point.bytes = r.bytes.clone();
            point.header = Some(super::SampleHeader {
                sequence: r.sequence,
                timestamp_nanoseconds: Some(r.time),
                discontinuity: r.gap,
                ..h
            });
            visit(&point);
        }
    }
}
