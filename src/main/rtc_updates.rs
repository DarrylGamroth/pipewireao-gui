//! Ordered GUI submissions over the existing RTC operations; no atomic mixed commit.
use super::PipeWireAoApp;
use crate::artifact_loader::StagedFile;
use pipewireao_gui::{
    artifact::{CatalogSelection, ParameterBinding},
    rtc::{RtcCommand, UpdateProgress as Progress},
};
use std::sync::Arc;

pub(super) struct PreparedUpdate {
    pub command: RtcCommand,
    pub file: Option<Arc<StagedFile>>,
    pub binding: Option<ParameterBinding>,
}

pub(super) type UpdateBatch = pipewireao_gui::rtc::UpdateBatch<PreparedUpdate>;

impl PipeWireAoApp {
    pub(super) fn submit_updates(
        &mut self,
        properties: Option<RtcCommand>,
        artifacts: Vec<CatalogSelection>,
    ) {
        let result = self.prepare_updates(properties, artifacts);
        match result {
            Ok(batch) => {
                self.update_batch = Some(batch);
                self.rtc_graph_controls_panel.transaction_submitted();
                self.advance_updates();
            }
            Err(error) => self.rtc_graph_controls_panel.set_error(error),
        }
    }

    pub(super) fn prepare_updates(
        &self,
        properties: Option<RtcCommand>,
        artifacts: Vec<CatalogSelection>,
    ) -> Result<UpdateBatch, String> {
        if self.update_batch.is_some() {
            return Err("An update sequence is already running".into());
        }
        if !self.rtc_selected_status_fresh || !self.graph_session_matches() {
            return Err("The selected RTC session no longer matches the configured graph".into());
        }
        if artifacts.len() > 64 {
            return Err("At most 64 parameter targets may be staged".into());
        }
        let mut graph = None;
        let mut updates = Vec::new();
        if let Some(command) = properties {
            let RtcCommand::PropertiesSet {
                graph: name,
                values,
            } = &command
            else {
                return Err("Only scalar-property updates can be staged with artifacts".into());
            };
            if values.is_empty() {
                return Err("The scalar transaction is empty".into());
            }
            graph = Some(name.clone());
            updates.push(PreparedUpdate {
                command,
                file: None,
                binding: None,
            });
        }
        let mut targets = std::collections::BTreeSet::new();
        for selection in artifacts {
            if graph
                .as_ref()
                .is_some_and(|graph| graph != &selection.binding.graph)
                || !targets.insert((
                    selection.binding.graph.clone(),
                    selection.binding.parameter.clone(),
                ))
            {
                return Err(
                    "A staged sequence requires one graph and unique parameter targets".into(),
                );
            }
            graph = Some(selection.binding.graph.clone());
            updates.push(self.prepared_update(&selection)?);
        }
        if graph.as_ref().is_some_and(|graph| {
            !self
                .session_binding
                .as_ref()
                .is_some_and(|binding| binding.graphs.contains(graph))
        }) {
            return Err("The graph is not declared for this RTC session".into());
        }
        UpdateBatch::new(&self.rtc_model.snapshot(), updates)
    }

    pub(super) fn advance_updates(&mut self) {
        let Some(mut batch) = self.update_batch.take() else {
            return;
        };
        match batch.observe(&self.rtc_model.snapshot()) {
            Progress::Waiting => self.update_batch = Some(batch),
            Progress::Stopped(reason) => {
                self.rtc_graph_controls_panel
                    .set_batch_state(false, Some(batch.stopped_status(&reason)));
            }
            Progress::Complete => {
                self.rtc_graph_controls_panel.set_batch_state(false, Some(format!(
                    "All {} operations acknowledged. See each history outcome for adoption evidence.", batch.total())));
                self.queue_session_properties();
                self.forget_staged_artifacts();
            }
            Progress::Ready => {
                if !self.graph_session_matches() {
                    self.rtc_graph_controls_panel.set_batch_state(
                        false,
                        Some(
                            batch.stopped_status(
                                "Graph observation no longer matches the RTC session",
                            ),
                        ),
                    );
                    return;
                }
                let update = batch.next_update().expect("ready sequence has an update");
                if update
                    .binding
                    .as_ref()
                    .is_some_and(|binding| !self.artifact_binding_current(binding))
                {
                    self.rtc_graph_controls_panel.set_batch_state(
                        false,
                        Some(batch.stopped_status("Parameter declaration changed")),
                    );
                    return;
                }
                self.rtc_graph_controls_panel.set_batch_state(
                    true,
                    Some(format!(
                        "Submitting operation {} of {}. Mixed updates are sequential, not atomic.",
                        batch.acknowledged() + 1,
                        batch.total()
                    )),
                );
                // The batch is temporarily owned here so admission cannot interleave another GUI action.
                self.submit_rtc_command_with_artifact(update.command.clone(), update.file.clone());
                if let Some(request) = self.rtc_model.snapshot().pending {
                    match batch.mark_submitted(&request) {
                        Ok(()) => self.update_batch = Some(batch),
                        Err(reason) => self
                            .rtc_graph_controls_panel
                            .set_batch_state(false, Some(batch.stopped_status(&reason))),
                    }
                } else {
                    self.rtc_graph_controls_panel.set_batch_state(
                        false,
                        Some(
                            batch.stopped_status(
                                "Update was not sent; inspect the RTC request error",
                            ),
                        ),
                    );
                }
            }
        }
    }
}
