//! Native attachment, request dispatch and receipt draining shared by frontends.

use std::sync::Arc;

use pipewireao_gui::{
    client::{ClientSnapshot, ConnectionStatus},
    event_log::EventLog,
    operator_view::SessionBinding,
    rtc::{
        RtcAdapterEvent, RtcAdapterRequest, RtcCommand, RtcEvent, RtcModel, RtcRequest,
        RtcSelectedSession, RtcSessionEntry, RtcSnapshot,
    },
};

use crate::{
    artifact_loader::{PreparedArtifact, StagedFile},
    rtc_adapter::RtcAdapter,
};

/// A native update owns the artifact payload until the transport takes a lease.
pub struct PreparedUpdate {
    pub command: RtcCommand,
    pub file: Option<Arc<StagedFile>>,
    pub binding: Option<pipewireao_gui::artifact::ParameterBinding>,
}

impl PreparedUpdate {
    pub fn scalar(command: RtcCommand) -> Self {
        Self {
            command,
            file: None,
            binding: None,
        }
    }

    pub fn artifact(prepared: &PreparedArtifact) -> Self {
        Self {
            command: prepared.command(),
            file: Some(prepared.file.clone()),
            binding: Some(prepared.binding.clone()),
        }
    }
}

#[derive(Default)]
pub struct NativeRtcSession {
    pub active: Option<RtcAdapter>,
    candidate: Option<RtcAdapter>,
}

pub enum SubmitError {
    Admission(String),
    NotSent(String),
}

impl NativeRtcSession {
    pub fn stage_selection(&mut self, adapter: RtcAdapter) {
        self.candidate = Some(adapter);
    }

    pub fn selecting(&self) -> bool {
        self.candidate.is_some()
    }

    pub fn cancel_selection(&mut self) {
        self.candidate = None;
    }

    pub fn poll_selection(
        &mut self,
    ) -> Option<Result<(RtcAdapter, RtcSelectedSession), RtcSessionEntry>> {
        let result = self.candidate.as_ref()?.poll_session()?;
        let adapter = self.candidate.take().expect("selection was pending");
        Some(result.map(|selected| (adapter, selected)))
    }

    pub fn poll(&mut self, generation: u64) -> Vec<RtcEvent> {
        self.active
            .as_mut()
            .map_or_else(Vec::new, |adapter| match events(adapter) {
                Ok(events) => events,
                Err(detail) => vec![RtcEvent::ConnectionLost { generation, detail }],
            })
    }

    /// Process receipts before the frontend retires the old model generation.
    pub fn detach(
        &mut self,
        model: &mut RtcModel,
        log: &mut EventLog,
        selected: Option<&RtcSelectedSession>,
    ) {
        if let Some(mut adapter) = self.active.take()
            && let Ok(events) = events(&mut adapter)
        {
            for event in events {
                log.apply_rtc(model, event, selected);
            }
        }
        self.cancel_selection();
    }

    pub fn submit(
        &mut self,
        model: &mut RtcModel,
        log: &mut EventLog,
        selected: Option<&RtcSelectedSession>,
        command: RtcCommand,
        artifact: Option<Arc<StagedFile>>,
        observation: bool,
    ) -> Result<RtcRequest, SubmitError> {
        let request = if observation {
            model.request_observation(command)
        } else {
            model.request(command)
        }
        .map_err(SubmitError::Admission)?;
        let result = self
            .active
            .as_mut()
            .ok_or_else(|| "RTC adapter is disconnected".to_owned())
            .and_then(|adapter| {
                pipewireao_gui::rtc::RtcAdapter::submit(
                    adapter,
                    RtcAdapterRequest::Command(request.clone()),
                    artifact,
                )
            });
        if let Err(detail) = result {
            log.apply_rtc(
                model,
                RtcEvent::NotSent {
                    generation: request.generation,
                    id: request.id,
                    detail: detail.clone(),
                },
                selected,
            );
            return Err(SubmitError::NotSent(detail));
        }
        Ok(request)
    }
}

fn events(adapter: &mut RtcAdapter) -> Result<Vec<RtcEvent>, String> {
    Ok(pipewireao_gui::rtc::RtcAdapter::poll(adapter)?
        .into_iter()
        .filter_map(|event| match event {
            RtcAdapterEvent::Rtc(event) => Some(event),
            _ => None,
        })
        .collect())
}

pub fn graph_session_matches(
    binding: Option<&SessionBinding>,
    selected: Option<&RtcSelectedSession>,
    rtc: &RtcSnapshot,
    observed_remote: Option<&str>,
    graph: &ClientSnapshot,
) -> bool {
    rtc.connected
        && rtc.fresh_status
        && graph.connection_status == ConnectionStatus::Connected
        && selected.is_some_and(|selected| {
            binding.is_some_and(|binding| binding.label == selected.record.label)
                && rtc.session_id.as_deref() == Some(selected.record.session_id.as_str())
                && observed_remote == Some(selected.record.remote.as_str())
        })
}

/// Same host monotonic epoch as owner recovery evidence.
pub fn recovery_clock_ns() -> Option<u64> {
    use nix::time::{ClockId, clock_gettime};
    let now = clock_gettime(ClockId::CLOCK_MONOTONIC).ok()?;
    u64::try_from(now.tv_sec())
        .ok()?
        .checked_mul(1_000_000_000)?
        .checked_add(u64::try_from(now.tv_nsec()).ok()?)
}
