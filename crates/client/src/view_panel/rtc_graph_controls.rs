//! RTC processing controls over the existing Version 1 local owner interface.

pub(crate) mod observations;
#[cfg(test)]
mod tests;

use super::layout::PanelContent;
use super::rtc::RtcPanelAction;
use crate::rtc::{RtcCommand, RtcSnapshot};
use crate::settings_search::Section;

#[derive(Default)]
pub struct RtcGraphControlsPanel {
    error: Option<String>,
    bindings: Vec<crate::artifact::ParameterBinding>,
    import_target: Option<crate::artifact::ParameterBinding>,
    /// A completed inspection can have zero compatible images.
    artifact_datasets: Option<Vec<(usize, String)>>,
    artifact_dataset: usize,
    artifact_busy: bool,
    artifact_controls_unavailable: bool,
    configuration: crate::configuration::ConfigurationSnapshot,
    pub(crate) properties: crate::property_editor::RtcPropertyEditor,
    settings_properties: crate::property_editor::RtcPropertyEditor,
    settings_editor: crate::property_editor::PropertyEditor,
    session_matches: bool,
}

impl RtcGraphControlsPanel {
    pub fn show_help(&self, ui: &mut egui::Ui) {
        super::help::show_controls(
            ui,
            &[
                (
                    "Single property",
                    "Edit in Session Settings or the selected node's Settings",
                ),
                (
                    "Transaction",
                    "Choose a target, enter Proposed, then Add to stage it",
                ),
                (
                    "Artifacts",
                    "Select or import in Proposed; prepare before Add",
                ),
                (
                    "Observed values",
                    "Do not establish writability or scientific metadata",
                ),
                ("Submission", "Does not establish active adoption"),
                (
                    "Unknown outcome",
                    "Retained · no automatic retry; queries cannot resolve a lost response",
                ),
            ],
        );
    }

    /// Reconcile advertised graph controls against current native identities and RTC observations.
    pub fn update_advertised_controls(
        &mut self,
        client: &crate::client::ClientSnapshot,
        rtc: &RtcSnapshot,
        graphs: &[String],
        session_matches: bool,
    ) {
        self.properties.update(client, rtc, graphs, session_matches);
        self.settings_properties
            .update(client, rtc, graphs, session_matches);
        self.session_matches = session_matches;
    }

    /// Keep unavailable artifact operations outside this connection's controls.
    pub fn set_artifact_controls(&mut self, available: bool) {
        self.artifact_controls_unavailable = !available;
    }

    pub fn set_configuration(&mut self, snapshot: crate::configuration::ConfigurationSnapshot) {
        self.properties.set_configuration(snapshot.clone());
        self.configuration = snapshot;
    }

    pub fn set_parameter_bindings(&mut self, bindings: &[crate::artifact::ParameterBinding]) {
        self.properties.set_parameter_bindings(bindings);
        if self.bindings != bindings {
            self.bindings = bindings.to_vec();
            self.import_target = None;
            self.reset_import_choices(false);
        }
    }

    pub fn reset_import_choices(&mut self, busy: bool) {
        self.set_import_choices(busy, None);
    }

    /// Publish an inspection for the current target. Only a matching file is needed for registration.
    pub fn set_import_datasets(
        &mut self,
        binding: &crate::artifact::ParameterBinding,
        datasets: impl IntoIterator<Item = crate::fits_inspection::InspectionDataset>,
    ) -> bool {
        if self.import_target.as_ref() != Some(binding) {
            return false;
        }
        let choices: Vec<_> = datasets
            .into_iter()
            .filter(|dataset| {
                dataset
                    .shape
                    .iter()
                    .copied()
                    .eq(binding.shape.iter().map(|&extent| extent as usize))
                    && (binding.units.is_none() || dataset.units == binding.units)
            })
            .map(|dataset| {
                (
                    dataset.index,
                    format!(
                        "{} · {:?} · {}",
                        dataset.name, dataset.shape, dataset.source_type
                    ),
                )
            })
            .collect();
        let has_match = !choices.is_empty();
        self.set_import_choices(false, Some(choices));
        has_match
    }

    fn set_import_choices(&mut self, busy: bool, choices: Option<Vec<(usize, String)>>) {
        self.error = None;
        self.artifact_busy = busy;
        self.properties.set_preparation_busy(busy);
        self.artifact_datasets = choices;
        self.artifact_dataset = 0;
    }
    /// Accept a preview only for an exact selection in the composer or a staged row.
    pub fn artifact_prepared(
        &mut self,
        selection: &crate::artifact::CatalogSelection,
        preview: crate::artifact::ArtifactPreview,
    ) -> bool {
        self.properties.artifact_prepared(selection, preview)
    }

    /// Clear drafts only after local submission preflight succeeds.
    pub fn transaction_submitted(&mut self) {
        self.properties.transaction_submitted();
    }

    /// Pause completion while the host verifies a deliberate update; retain local drafts.
    pub fn set_submission_busy(&mut self, busy: bool) {
        self.properties.set_submission_busy(busy);
        self.settings_properties.set_submission_busy(busy);
    }

    /// Cancel scalar edits in surfaces that were not drawn in the current frame.
    pub fn finish_frame(&mut self, frame: u64) {
        self.properties.finish_frame(frame);
        self.settings_properties.finish_frame(frame);
    }

    /// Take an explicit transaction read before automatic observations resume.
    pub fn take_reload_values(&mut self, snapshot: &RtcSnapshot) -> Option<RtcCommand> {
        self.properties.take_reload_values(snapshot)
    }

    /// Give a completed scalar edit the next idle frame before another automatic read.
    pub fn has_completed_scalar_edit(&self) -> bool {
        self.properties.has_completed_scalar_edit()
            || self.settings_properties.has_completed_scalar_edit()
    }

    pub fn set_batch_state(&mut self, busy: bool, status: Option<String>) {
        self.properties.set_batch_state(busy, status);
    }

    /// Set the exact table target for an import; file import never submits an RTC update.
    pub fn set_import_target(&mut self, target: Option<crate::artifact::ParameterBinding>) {
        self.import_target = target;
    }

    /// Select a newly registered artifact only when its table target still exists.
    pub fn registered_artifact(
        &mut self,
        artifact: &crate::configuration::CatalogArtifact,
        binding: &crate::artifact::ParameterBinding,
    ) -> Option<crate::artifact::CatalogSelection> {
        self.properties.registered_artifact(artifact, binding)
    }

    pub fn set_error(&mut self, error: String) {
        self.error = Some(error);
    }

    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        snapshot: &RtcSnapshot,
        actions: &mut Vec<RtcPanelAction>,
    ) {
        self.show_content(ui, snapshot, PanelContent::Combined, actions);
    }

    pub fn show_content(
        &mut self,
        ui: &mut egui::Ui,
        snapshot: &RtcSnapshot,
        content: PanelContent,
        actions: &mut Vec<RtcPanelAction>,
    ) {
        if content == PanelContent::Settings {
            // The containing Session panel owns the Settings scroll viewport.
            self.show_settings(ui, snapshot, actions);
        } else {
            egui::ScrollArea::vertical()
                .id_salt("rtc-properties")
                .show(ui, |ui| {
                    observations::show_summary(ui, snapshot);
                    observations::show_activity(ui, snapshot);
                    self.show_settings(ui, snapshot, actions);
                });
        }
    }

    /// The transaction is an operator task with its own workspace, not a Settings category.
    pub fn show_transaction_content(
        &mut self,
        ui: &mut egui::Ui,
        snapshot: &RtcSnapshot,
        content: PanelContent,
        actions: &mut Vec<RtcPanelAction>,
    ) {
        if content == PanelContent::Settings {
            return;
        }
        egui::ScrollArea::vertical()
            .id_salt("rtc-transaction-workspace")
            .show(ui, |ui| {
                observations::show_summary(ui, snapshot);
                observations::show_activity(ui, snapshot);
                if self.artifact_controls_unavailable {
                    ui.weak("Artifact updates are not available in this browser connection.");
                }
                self.properties.show_transaction(ui, snapshot, actions);
                if let Some(error) = &self.error {
                    ui.colored_label(ui.visuals().error_fg_color, error);
                }
            });
        ui.add_enabled_ui(!self.artifact_controls_unavailable, |ui| {
            self.show_import(ui, actions)
        });
    }

    fn show_settings(
        &mut self,
        ui: &mut egui::Ui,
        snapshot: &RtcSnapshot,
        actions: &mut Vec<RtcPanelAction>,
    ) {
        Section::new("Scalar properties")
            .keywords("Graph Visibility")
            .matching_child(
                self.settings_editor
                    .matches_settings(ui, self.settings_properties.selected_settings_controls()),
            )
            .id_salt("rtc-scalar-settings")
            .default_open(true)
            .show(ui, |ui| {
                self.settings_properties.show_settings(
                    ui,
                    &mut self.settings_editor,
                    crate::property_editor::rtc_controls::RtcPropertySession {
                        snapshot,
                        matches: self.session_matches,
                        actions,
                    },
                );
            });
        Section::new("Artifacts")
            .keywords(
                "Catalog Refresh catalog Next artifacts Import Select artifact Register image",
            )
            .id_salt("rtc-artifact-settings")
            .show(ui, |ui| {
                if self.artifact_controls_unavailable {
                    ui.weak("The artifact catalog is not available in this browser connection.");
                } else {
                    self.show_catalog(ui, actions);
                }
            });
        Section::new("Transaction")
            .keywords("Open transaction Review staged changes")
            .id_salt("rtc-transaction-settings")
            .show(ui, |ui| {
                if ui
                    .button("Open transaction")
                    .on_hover_text("Review and submit staged changes in a workspace tab")
                    .clicked()
                {
                    actions.push(RtcPanelAction::OpenTransaction);
                }
            });
        if let Some(error) = &self.error {
            ui.colored_label(ui.visuals().error_fg_color, error);
        }
    }

    pub(super) fn show_diagnostics(&self, ui: &mut egui::Ui, snapshot: &RtcSnapshot) {
        observations::show_generations(ui, snapshot);
    }

    fn show_catalog(&self, ui: &mut egui::Ui, actions: &mut Vec<RtcPanelAction>) {
        let initial_read = self.configuration.available
            && !self.configuration.busy
            && !self.configuration.catalog_requested;
        if initial_read {
            actions.push(RtcPanelAction::RefreshCatalog(None));
        }
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(
                    !self.configuration.busy,
                    egui::Button::new("Refresh catalog"),
                )
                .clicked()
                && !initial_read
            {
                actions.push(RtcPanelAction::RefreshCatalog(None));
            }
            if let Some(cursor) = self.configuration.catalog.next_after_sequence
                && ui
                    .add_enabled(
                        self.configuration.available && !self.configuration.busy,
                        egui::Button::new("Next artifacts"),
                    )
                    .clicked()
            {
                actions.push(RtcPanelAction::RefreshCatalog(Some(cursor)));
            }
            ui.weak(&self.configuration.status);
        });
        if self.configuration.available && self.configuration.catalog.items.is_empty() {
            ui.weak(
                if !self.configuration.catalog_requested || self.configuration.busy {
                    "Loading artifacts…"
                } else {
                    "No artifacts in this catalog page."
                },
            );
        }
        for artifact in &self.configuration.catalog.items {
            ui.label(artifact.label()).on_hover_text(&artifact.id);
            let scope = &artifact.manifest["scope"];
            ui.weak(format!(
                "{} / {}",
                scope["graph"].as_str().unwrap_or("—"),
                scope["parameter"].as_str().unwrap_or("—"),
            ));
        }
    }

    fn show_import(&mut self, ui: &mut egui::Ui, actions: &mut Vec<RtcPanelAction>) {
        let (Some(target), Some(datasets)) = (&self.import_target, &self.artifact_datasets) else {
            return;
        };
        let mut cancel = false;
        let mut register = false;
        let response = egui::Modal::new(egui::Id::unique("rtc-artifact-import")).show(ui, |ui| {
            ui.set_max_width(480.0);
            ui.heading("Register artifact");
            ui.label(&target.title);
            if datasets.is_empty() {
                ui.colored_label(ui.visuals().error_fg_color, "File has no image matching the declared shape and units");
                cancel = ui.button("Close").clicked();
                return;
            }
            ui.weak("Register an image in the catalog, then prepare its proposed value. Registration does not update the RTC.");
            ui.add_enabled_ui(!self.artifact_busy && !self.configuration.busy, |ui| {
                egui::ComboBox::from_id_salt("artifact-dataset")
                    .selected_text(&datasets[self.artifact_dataset].1)
                    .show_ui(ui, |ui| {
                        for (index, (_, name)) in datasets.iter().enumerate() {
                            ui.selectable_value(&mut self.artifact_dataset, index, name);
                        }
                    });
                register = ui.button("Register image").clicked();
            });
            if self.artifact_busy || self.configuration.busy { ui.spinner(); }
            cancel = ui.button("Cancel").clicked();
        });
        if cancel || response.should_close() {
            self.import_target = None;
            actions.push(RtcPanelAction::ClearArtifact);
        } else if register {
            actions.push(RtcPanelAction::ReadArtifact(
                datasets[self.artifact_dataset].0,
            ));
        }
    }
}
