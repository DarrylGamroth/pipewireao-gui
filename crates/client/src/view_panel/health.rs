//! Bounded display metadata for an exact observed source. Never used for control admission.
use super::*;
use crate::client::{ConnectionStatus, NodeIdentity, ObservationState};
use std::time::Duration;
use web_time::Instant;

pub(super) const IDLE: Duration = Duration::from_secs(5);
#[derive(Clone, Default)]
pub struct SourceHealth {
    source: Option<NodeIdentity>,
    progress: Option<(u64, Option<i64>)>,
    received: Option<Instant>,
    expired: bool,
    device: Vec<(&'static str, String)>,
    graph: Option<u64>,
}

impl SourceHealth {
    pub fn fields(&self) -> &[(&'static str, String)] {
        &self.device
    }
    pub fn stale(&self) -> bool {
        self.received.is_some_and(|t| t.elapsed() >= IDLE)
    }
    pub fn tick(&mut self) -> bool {
        let stale = self.stale();
        let changed = self.expired != stale;
        self.expired = stale;
        changed
    }
    pub(super) fn schedule(&self, ui: &egui::Ui) {
        if let Some(t) = self.received
            && t.elapsed() < IDLE
        {
            ui.ctx()
                .request_repaint_after(IDLE.saturating_sub(t.elapsed()));
        }
    }

    pub fn observe(
        &mut self,
        snapshot: &ClientSnapshot,
        id: &str,
        role: ViewBinding,
        now: Instant,
    ) {
        let Some(obs) = snapshot.observations.iter().find(|o| {
            o.id.view_id == id
                && o.id.binding == role
                && o.state == ObservationState::Established
                && snapshot.connection_status == ConnectionStatus::Connected
                && snapshot.connection_generation == Some(o.source.connection_generation)
        }) else {
            *self = Self::default();
            return;
        };
        let source = obs.source;
        if self.source != Some(source) {
            *self = Self {
                source: Some(source),
                ..Default::default()
            };
        }
        if self.graph != Some(snapshot.graph_revision) {
            self.graph = Some(snapshot.graph_revision);
            self.device.clear();
            if let Some(node) = snapshot.nodes.iter().find(|n| n.identity == Some(source)) {
                for (label, keys) in [
                    ("Manufacturer", &["device.vendor.name"][..]),
                    ("Model", &["device.product.name"][..]),
                    ("Device serial", &["device.serial", "api.alpao.serial"][..]),
                ] {
                    if let Some(value) = keys
                        .iter()
                        .find_map(|k| node.info_properties.get(*k))
                        .filter(|v| {
                            !v.trim().is_empty()
                                && v.len() <= 160
                                && !v.chars().any(char::is_control)
                        })
                    {
                        self.device.push((label, value.clone()));
                    }
                }
            }
        }
        let sample = match obs.kind {
            ObservationKind::NdArray => snapshot
                .ndarray_observation_group(id)
                .and_then(|g| g.frames.iter().find(|f| f.source == source))
                .or_else(|| snapshot.ndarray_frame(source))
                .map(|f| (f.sample_revision, f.header)),
            ObservationKind::Video => snapshot
                .video_frame(source)
                .map(|f| (f.sample_revision, f.header)),
        };
        let progress = sample.map(|(revision, header)| {
            header.map_or((revision, None), |h| (h.sequence, h.timestamp_nanoseconds))
        });
        if self.progress != progress {
            self.progress = progress;
            self.received = progress.map(|_| now);
        }
    }
}

impl ViewPanel {
    pub fn product_health(&self, product: DeformableMirrorValues) -> Option<&SourceHealth> {
        self.health.get(&product.binding())
    }
    pub fn tick_sources(&mut self) -> bool {
        let mut changed = false;
        for h in self.health.values_mut() {
            changed |= h.tick();
        }
        changed
    }
    pub(super) fn refresh_health(&mut self, snapshot: &ClientSnapshot, now: Instant) {
        if let ViewState::DeformableMirror { spec, .. } = &self.state {
            for p in DeformableMirrorValues::ALL {
                let role = p.binding();
                self.health
                    .entry(role)
                    .or_default()
                    .observe(snapshot, &spec.id, role, now);
            }
        } else {
            let id = match &self.state {
                ViewState::VideoSource { spec, .. } => &spec.id,
                ViewState::NdArray { spec, .. } => &spec.id,
                _ => return,
            };
            use crate::workspace::WfsDisplay;
            let displays = if self.wfs_display(0).is_some() {
                &WfsDisplay::ALL[..]
            } else {
                &[WfsDisplay::Detector][..]
            };
            for display in displays {
                let role = display.binding();
                self.health
                    .entry(role)
                    .or_default()
                    .observe(snapshot, id, role, now);
            }
        }
    }
}
