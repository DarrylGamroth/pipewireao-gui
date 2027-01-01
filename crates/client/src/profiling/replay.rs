//! The CPU/GPU panel selects paired calls from the same waterfall model.
use super::{Profile, Replay, Timing, WaterfallSection};

impl Profile {
    pub fn replays(&self) -> impl Iterator<Item = (&Timing, &Replay)> {
        self.rows
            .iter()
            .filter_map(|r| r.gpu.as_ref().map(|gpu| (r, gpu)))
    }

    pub fn replay_sections(&self) -> Vec<WaterfallSection<'_>> {
        self.replays()
            .map(|(row, _)| {
                let mut section = WaterfallSection { spans: Vec::new() };
                section.push(row, None);
                section
            })
            .collect()
    }
}
