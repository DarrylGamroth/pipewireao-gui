//! Ordered GUI submissions over the existing RTC operations; no atomic mixed commit.
use super::PipeWireAoApp;
use pipewireao_gui::{
    artifact::CatalogSelection,
    rtc::{RtcCommand, UpdateProgress as Progress, transaction_graph},
};
pub(super) use pipewireao_gui_native::rtc_session::PreparedUpdate;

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
        let graph = transaction_graph(
            properties.as_ref(),
            artifacts.iter().map(|selection| &selection.binding),
        )?;
        if !self
            .session_binding
            .as_ref()
            .is_some_and(|binding| binding.graphs.iter().any(|declared| declared == graph))
        {
            return Err("The graph is not declared for this RTC session".into());
        }
        let mut updates: Vec<_> = properties.into_iter().map(PreparedUpdate::scalar).collect();
        for selection in artifacts {
            updates.push(self.prepared_update(&selection)?);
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
