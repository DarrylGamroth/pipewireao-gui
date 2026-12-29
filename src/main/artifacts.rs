//! Headless catalog management is separate from native mutation admission.

use super::PipeWireAoApp;
use crate::{
    artifact_loader::{ArtifactJob, ImportResult, PreparedArtifact},
    configuration_service::{ConfigurationService, ServiceError},
};
use pipewireao_gui::{
    artifact::{CatalogSelection, ParameterBinding, catalog_registration_arguments},
    configuration::{CatalogArtifact, CatalogPage, ConfigurationSnapshot, catalog_list_arguments},
    rtc::RtcSnapshot,
};
use serde_json::{Value, json};
use std::path::PathBuf;

#[derive(Default)]
pub(super) struct ArtifactImport {
    pub declared: Vec<ParameterBinding>,
    job: Option<ArtifactJob>,
    identity: Option<(u64, String)>,
    binding: Option<ParameterBinding>,
    path: Option<PathBuf>,
    staged: Vec<StagedCatalogArtifact>,
    service: Option<ConfigurationService>,
    shared: ConfigurationSnapshot,
    pending: Option<Pending>,
    initialized: bool,
    epoch: u64,
}

struct StagedCatalogArtifact {
    identity: (u64, String),
    selection: CatalogSelection,
    prepared: PreparedArtifact,
}

enum Pending {
    List(Option<u64>),
    Register {
        epoch: u64,
    },
    Get {
        id: String,
        epoch: u64,
        binding: ParameterBinding,
        session_label: String,
    },
}

fn identity(snapshot: &RtcSnapshot) -> Option<(u64, String)> {
    snapshot.connected.then_some(())?;
    Some((snapshot.generation, snapshot.session_id.clone()?))
}

impl ArtifactImport {
    pub(super) fn busy(&self) -> bool {
        self.job.is_some() || self.pending.is_some()
    }

    pub(super) fn new(declared: Vec<ParameterBinding>) -> Self {
        Self {
            declared,
            ..Default::default()
        }
    }
}

impl PipeWireAoApp {
    pub(super) fn clear_artifact(&mut self) {
        self.rtc_graph_controls_panel.set_import_target(None);
        self.artifact_import.epoch = self.artifact_import.epoch.wrapping_add(1);
        self.artifact_import.job = None;
        self.artifact_import.identity = None;
        self.artifact_import.binding = None;
        self.artifact_import.path = None;
        self.rtc_graph_controls_panel.reset_import_choices(false);
    }

    pub(super) fn artifact_binding_current(&self, binding: &ParameterBinding) -> bool {
        self.artifact_import.declared.contains(binding)
            && self.session_binding.as_ref().is_some_and(|configuration| {
                self.rtc_selected_session
                    .as_ref()
                    .is_some_and(|selected| selected.record.label == configuration.label)
            })
    }

    fn catalog_scope(&self, binding: &ParameterBinding) -> Result<String, String> {
        if !self.artifact_import.declared.contains(binding) {
            return Err("Parameter declaration changed".into());
        }
        self.session_binding
            .as_ref()
            .map(|binding| binding.label.clone())
            .ok_or_else(|| "Catalog operations require an explicit operator session scope".into())
    }

    pub(super) fn choose_artifact(&mut self, binding: ParameterBinding) {
        if let Err(error) = self.catalog_scope(&binding) {
            self.rtc_graph_controls_panel.set_error(error);
            return;
        }
        self.clear_artifact();
        match ArtifactJob::choose_with(|| {
            rfd::FileDialog::new()
                .add_filter("FITS arrays", &["fits", "fit", "fts"])
                .pick_file()
        }) {
            Ok(job) => {
                self.artifact_import.job = Some(job);
                self.rtc_graph_controls_panel
                    .set_import_target(Some(binding.clone()));
                self.artifact_import.binding = Some(binding);
                self.rtc_graph_controls_panel.reset_import_choices(true);
            }
            Err(error) => self.rtc_graph_controls_panel.set_error(error),
        }
    }

    pub(super) fn read_artifact(&mut self, dataset: usize) {
        let Some(binding) = self.artifact_import.binding.clone() else {
            return;
        };
        let scope = match self.catalog_scope(&binding) {
            Ok(scope) => scope,
            Err(error) => {
                self.rtc_graph_controls_panel.set_error(error);
                return;
            }
        };
        let Some(path) = self.artifact_import.path.clone() else {
            return;
        };
        let arguments = catalog_registration_arguments(&path, dataset + 1, &binding, &scope);
        self.configuration_request(
            "register",
            arguments,
            Pending::Register {
                epoch: self.artifact_import.epoch,
            },
        );
    }

    pub(super) fn refresh_catalog(&mut self, after: Option<u64>) {
        self.configuration_request("list", catalog_list_arguments(after), Pending::List(after));
    }
    fn configuration_request(&mut self, op: &str, arguments: Value, pending: Pending) {
        let result = self
            .artifact_import
            .service
            .as_mut()
            .ok_or_else(|| "Shared configuration service unavailable".to_owned())
            .and_then(|service| service.request(op, arguments));
        match result {
            Ok(()) => {
                self.artifact_import.pending = Some(pending);
                self.artifact_import.shared.busy = true;
                if op == "list" {
                    self.artifact_import.shared.catalog_requested = true;
                }
                self.artifact_import.shared.status = match op {
                    "list" => "Loading artifacts…",
                    "register" => "Registering artifact…",
                    "get" => "Preparing artifact…",
                    _ => "Configuration store request…",
                }
                .into();
            }
            Err(error) => self.rtc_graph_controls_panel.set_error(error),
        }
        self.rtc_graph_controls_panel
            .set_configuration(self.artifact_import.shared.clone());
    }

    pub(super) fn load_catalog_artifact(&mut self, id: String, binding: ParameterBinding) {
        let session_label = match self.catalog_scope(&binding) {
            Ok(scope) => scope,
            Err(error) => {
                self.rtc_graph_controls_panel.set_error(error);
                return;
            }
        };
        self.clear_artifact();
        self.artifact_import.identity = identity(&self.rtc_model.snapshot());
        self.artifact_import.binding = Some(binding.clone());
        let layout = serde_json::to_value(binding.layout).unwrap();
        self.configuration_request(
            "get",
            json!({"id":id,"layout":layout}),
            Pending::Get {
                id,
                epoch: self.artifact_import.epoch,
                binding,
                session_label,
            },
        );
    }

    fn poll_configuration(&mut self) {
        let mut changed = false;
        if !self.artifact_import.initialized {
            changed = true;
            self.artifact_import.initialized = true;
            if !self.panel_preview {
                match ConfigurationService::configured() {
                    Ok(service) => {
                        self.artifact_import.service = Some(service);
                        self.artifact_import.shared.available = true;
                        self.artifact_import.shared.status =
                            "Configuration store configured.".into();
                    }
                    Err(error) => {
                        self.artifact_import.shared.status =
                            "Configuration store unavailable.".into();
                        self.rtc_graph_controls_panel.set_error(error);
                    }
                }
            }
        }
        let result = self
            .artifact_import
            .service
            .as_mut()
            .and_then(ConfigurationService::poll);
        if let Some(result) = result {
            changed = true;
            self.artifact_import.shared.busy = false;
            let pending = self.artifact_import.pending.take();
            let (result, owner_rejection) = match result {
                Ok(value) => (self.accept_configuration(pending, value), false),
                Err(ServiceError::Rejected(error)) => (Err(error), true),
                Err(ServiceError::Unavailable(error)) => (Err(error), false),
            };
            if let Err(error) = result {
                self.artifact_import.shared.status = if owner_rejection {
                    "Configuration request rejected."
                } else {
                    "Configuration store unavailable."
                }
                .into();
                self.artifact_import.shared.available = owner_rejection;
                self.rtc_graph_controls_panel.set_error(error);
            } else {
                self.artifact_import.shared.available = true;
            }
        }
        if changed {
            self.rtc_graph_controls_panel
                .set_configuration(self.artifact_import.shared.clone());
        }
    }

    fn accept_configuration(
        &mut self,
        pending: Option<Pending>,
        value: Value,
    ) -> Result<(), String> {
        self.artifact_import.shared.status = "Configuration store connected.".into();
        match pending {
            Some(Pending::List(after)) => {
                self.artifact_import.shared.catalog = CatalogPage::decode(value, after)?;
            }
            Some(Pending::Register { epoch }) => {
                let artifact: CatalogArtifact =
                    serde_json::from_value(value).map_err(|e| e.to_string())?;
                if epoch == self.artifact_import.epoch {
                    self.rtc_graph_controls_panel.reset_import_choices(false);
                    self.artifact_import.shared.status =
                        format!("Registered {} in the artifact catalog.", artifact.label());
                }
                self.artifact_import
                    .shared
                    .catalog
                    .items
                    .retain(|a| a.id != artifact.id);
                self.artifact_import
                    .shared
                    .catalog
                    .items
                    .insert(0, artifact.clone());
                self.artifact_import.shared.catalog.items.truncate(100);
                if epoch == self.artifact_import.epoch {
                    self.rtc_graph_controls_panel.set_import_target(None);
                    if let Some(binding) = self.artifact_import.binding.clone()
                        && let Some(selection) = self
                            .rtc_graph_controls_panel
                            .registered_artifact(&artifact, &binding)
                    {
                        self.load_catalog_artifact(selection.id, selection.binding);
                    }
                }
            }
            Some(Pending::Get {
                id,
                epoch,
                binding,
                session_label,
            }) => {
                if epoch != self.artifact_import.epoch {
                    return Ok(());
                }
                self.artifact_import.job = Some(ArtifactJob::prepare_catalog_response(
                    value,
                    &id,
                    binding,
                    &session_label,
                )?);
                self.rtc_graph_controls_panel.reset_import_choices(true);
            }
            None => return Err("Unexpected configuration response".into()),
        }
        Ok(())
    }

    pub(super) fn poll_artifact(&mut self) {
        self.poll_configuration();
        let Some(result) = self
            .artifact_import
            .job
            .as_ref()
            .and_then(ArtifactJob::poll)
        else {
            return;
        };
        self.artifact_import.job = None;
        self.accept_import_result(result);
    }

    fn accept_import_result(&mut self, result: Result<ImportResult, String>) {
        if !self
            .artifact_import
            .binding
            .as_ref()
            .is_some_and(|b| self.catalog_scope(b).is_ok())
        {
            self.clear_artifact();
            return;
        }
        match result {
            Ok(ImportResult::Selection { path, datasets }) => {
                let binding = self.artifact_import.binding.as_ref().unwrap();
                let has_match = self.rtc_graph_controls_panel.set_import_datasets(
                    binding,
                    datasets
                        .into_iter()
                        .map(|dataset| dataset.into_inspection(Vec::new())),
                );
                self.artifact_import.path = has_match.then_some(path);
            }
            Ok(ImportResult::Prepared(candidate)) => {
                let current = identity(&self.rtc_model.snapshot());
                if current.is_none() || current != self.artifact_import.identity {
                    self.clear_artifact();
                    self.rtc_graph_controls_panel.set_error(
                        "Session changed during preparation; load the stored artifact again".into(),
                    );
                    return;
                }
                self.rtc_graph_controls_panel.reset_import_choices(false);
                let Some(id) = candidate.preview.attributes.get("Artifact ID").cloned() else {
                    self.rtc_graph_controls_panel
                        .set_error("Prepared artifact has no Git identity".into());
                    return;
                };
                let selection = CatalogSelection {
                    id,
                    binding: candidate.binding.clone(),
                };
                if self
                    .rtc_graph_controls_panel
                    .artifact_prepared(&selection, candidate.preview.clone())
                {
                    self.artifact_import.staged.retain(|entry| {
                        entry.selection.binding != selection.binding
                            && self
                                .artifact_import
                                .declared
                                .contains(&entry.selection.binding)
                            && Some(&entry.identity) == self.artifact_import.identity.as_ref()
                    });
                    // At most one prepared payload for each of the 64 declared targets.
                    self.artifact_import.staged.push(StagedCatalogArtifact {
                        identity: self
                            .artifact_import
                            .identity
                            .clone()
                            .expect("preparation identity checked"),
                        selection,
                        prepared: *candidate,
                    });
                }
            }
            Ok(ImportResult::Cancelled) => self.clear_artifact(),
            Err(error) => {
                self.rtc_graph_controls_panel.reset_import_choices(false);
                self.rtc_graph_controls_panel.set_error(error);
            }
        }
    }

    pub(super) fn prepared_update(
        &self,
        selection: &CatalogSelection,
    ) -> Result<super::rtc_updates::PreparedUpdate, String> {
        let snapshot = self.rtc_model.snapshot();
        let current =
            identity(&snapshot).ok_or("Connect to the matching RTC session before submitting")?;
        let entry = self
            .artifact_import
            .staged
            .iter()
            .find(|entry| entry.selection == *selection && entry.identity == current)
            .ok_or("Artifact was not prepared for this session; select it again")?;
        let candidate = &entry.prepared;
        if !self.artifact_binding_current(&candidate.binding) {
            return Err("Parameter declaration changed; select the artifact again".into());
        }
        Ok(super::rtc_updates::PreparedUpdate::artifact(candidate))
    }

    pub(super) fn forget_staged_artifacts(&mut self) {
        self.artifact_import.staged.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pipewireao_gui::{
        artifact::{ArrayLayout, ArtifactPreview, validate_catalog_binding},
        rtc::RtcCommand,
    };

    fn declaration() -> ParameterBinding {
        ParameterBinding {
            title: "Reconstructor".into(),
            graph: "processing".into(),
            parameter: "reconstruction:matrix".into(),
            shape: vec![2, 3],
            layout: ArrayLayout::RowMajor,
            schema: "matrix/1".into(),
            units: Some("m".into()),
        }
    }
    fn record(binding: &ParameterBinding) -> Value {
        json!({"id":"artifact","content_oid":"content","commit_oid":"commit","object_format":"sha256","sequence":1,
            "manifest":{"label":"Matrix","scope":{"session_label":"fixture","graph":binding.graph,"parameter":binding.parameter},"schema":binding.schema,"preparation":{"BUNIT":"m","target_type":"Float32","target_shape":binding.shape}},
            "target_type":"Float32","shape":binding.shape,"schema":binding.schema,"storage_order":"row-major","prepared_path":"/unused"})
    }
    #[test]
    fn desktop_import_displays_incompatible_images_and_registers_the_physical_hdu() {
        use egui_kittest::{Harness, kittest::Queryable as _};
        use fitsio::{
            FitsFile,
            images::{ImageDescription, ImageType},
        };
        use pipewireao_gui::{
            operator_view::SessionBinding,
            view_panel::{PanelContent, RtcPanelAction},
        };
        use std::time::{Duration, Instant};

        const NO_MATCH: &str = "File has no image matching the declared shape and units";
        let directory = tempfile::tempdir().unwrap();
        let binding = declaration();
        let mut app = PipeWireAoApp::new(crate::tests::example_config(), None, false);
        app.session_binding = Some(SessionBinding {
            instrument: None,
            correction_loops: vec![],
            label: "fixture".into(),
            graphs: vec![binding.graph.clone()],
        });
        app.artifact_import.declared = vec![binding.clone()];
        // Catalog transport is outside this test. Exercise the completed local
        // file chooser and the transaction workspace without a running service.
        app.artifact_import.initialized = true;
        app.rtc_graph_controls_panel
            .set_parameter_bindings(std::slice::from_ref(&binding));
        let mut harness = Harness::builder()
            .with_size(egui::vec2(1000.0, 700.0))
            .with_accessibility_check(false)
            .build_ui_state(
                |ui, (app, actions)| {
                    app.rtc_graph_controls_panel.show_transaction_content(
                        ui,
                        &app.rtc_model.snapshot(),
                        PanelContent::Display,
                        actions,
                    );
                },
                (app, Vec::new()),
            );

        let wrong_shape = ("WRONG_SHAPE", [3, 2], "m");
        let wrong_units = ("WRONG_UNITS", [2, 3], "mm");
        let matching = ("SCIENCE", [2, 3], "m");
        for (name, images, accepted) in [
            ("wrong-shape", &[wrong_shape][..], false),
            ("wrong-units", &[wrong_units][..], false),
            ("matching", &[wrong_shape, wrong_units, matching][..], true),
        ] {
            let path = directory.path().join(format!("{name}.fits"));
            let mut file = FitsFile::create(&path).open().unwrap();
            for &(extension, [first_axis, second_axis], units) in images {
                // fitsio takes the shape in C order and reverses it for NAXISn.
                let hdu = file
                    .create_image(
                        extension,
                        &ImageDescription {
                            data_type: ImageType::Float,
                            dimensions: &[second_axis, first_axis],
                        },
                    )
                    .unwrap();
                hdu.write_key(&mut file, "BUNIT", units).unwrap();
                hdu.write_image(&mut file, &[1.0_f32; 6]).unwrap();
            }
            drop(file);

            let (app, actions) = harness.state_mut();
            actions.clear();
            app.clear_artifact();
            let selected_path = path.clone();
            app.artifact_import.job =
                Some(ArtifactJob::choose_with(move || Some(selected_path)).unwrap());
            app.artifact_import.binding = Some(binding.clone());
            app.rtc_graph_controls_panel
                .set_import_target(Some(binding.clone()));
            app.rtc_graph_controls_panel.reset_import_choices(true);
            let deadline = Instant::now() + Duration::from_secs(5);
            while app.artifact_import.job.is_some() {
                assert!(Instant::now() < deadline, "FITS selection did not finish");
                app.poll_artifact();
                std::thread::sleep(Duration::from_millis(1));
            }
            assert_eq!(app.artifact_import.path, accepted.then_some(path), "{name}");

            harness.run_steps(3);
            if accepted {
                assert!(harness.query_by_label(NO_MATCH).is_none());
                harness.get_by_value("SCIENCE · [2, 3] · F32");
                harness.get_by_label("Register image").click();
                harness.run_steps(2);
                assert!(matches!(
                    harness.state().1.as_slice(),
                    [RtcPanelAction::ReadArtifact(3)]
                ));
            } else {
                assert!(harness.query_by_label(NO_MATCH).is_some(), "{name}");
                assert!(harness.query_by_label("Register image").is_none(), "{name}");
                assert!(harness.state().1.is_empty(), "{name}");
                harness.get_by_label("Close").click();
                harness.run_steps(2);
                assert!(matches!(
                    harness.state().1.as_slice(),
                    [RtcPanelAction::ClearArtifact]
                ));
            }
        }
    }

    #[test]
    fn catalog_requires_exact_declaration_scope_schema_units_shape_type_and_layout() {
        let binding = declaration();
        let value = record(&binding);
        let artifact: CatalogArtifact = serde_json::from_value(value.clone()).unwrap();
        assert!(validate_catalog_binding(&artifact, &value, &binding, "fixture").is_ok());
        for (path, replacement) in [
            ("/manifest/scope/session_label", json!("other")),
            ("/manifest/scope/graph", json!("other")),
            ("/manifest/scope/parameter", json!("other")),
            ("/manifest/schema", json!("other")),
            ("/manifest/preparation/BUNIT", json!("mm")),
            ("/target_type", json!("Float64")),
            ("/manifest/preparation/target_type", json!("Float64")),
            ("/manifest/preparation/target_shape", json!([3, 2])),
            ("/shape", json!([3, 2])),
            ("/schema", json!("other")),
            ("/storage_order", json!("column-major")),
        ] {
            let mut invalid = value.clone();
            *invalid.pointer_mut(path).unwrap() = replacement;
            let artifact: CatalogArtifact = serde_json::from_value(invalid.clone()).unwrap();
            assert!(
                validate_catalog_binding(&artifact, &invalid, &binding, "fixture").is_err(),
                "accepted {path}"
            );
        }
    }
    #[test]
    fn changed_selection_discards_late_preparation_and_registration_never_submits() {
        let mut app = PipeWireAoApp::new(crate::tests::example_config(), None, true);
        let binding = declaration();
        let epoch = app.artifact_import.epoch;
        app.clear_artifact();
        // A late get is discarded before any pathname is opened, even if malformed.
        app.accept_configuration(
            Some(Pending::Get {
                id: "old".into(),
                epoch,
                binding: binding.clone(),
                session_label: "fixture".into(),
            }),
            Value::Null,
        )
        .unwrap();
        assert!(app.artifact_import.job.is_none() && app.artifact_import.staged.is_empty());
        app.accept_configuration(Some(Pending::Register { epoch }), record(&binding))
            .unwrap();
        assert_eq!(app.artifact_import.shared.catalog.items.len(), 1);
        assert!(app.artifact_import.staged.is_empty());
        assert!(app.rtc_model.snapshot().pending.is_none());
        assert!(app.rtc_session.active.is_none());
    }
    fn staged_transaction() -> (PipeWireAoApp, CatalogSelection) {
        use pipewireao_gui::{
            client::{AdapterEvent, ConnectionGeneration, ConnectionStatus, GraphSnapshot},
            operator_view::SessionBinding,
            rtc::{
                RtcEvent, RtcOutcome, RtcReply, RtcResult, RtcSelectedSession, RtcSessionLifecycle,
                RtcSessionRecord, RtcState,
            },
        };
        let mut app = PipeWireAoApp::new(crate::tests::example_config(), None, false);
        app.rtc_auto_select = false;
        app.session_binding = Some(SessionBinding {
            instrument: None,
            correction_loops: vec![],
            label: "fixture".into(),
            graphs: vec!["processing".into()],
        });
        app.remote = "test-owned".into();
        app.rtc_graph_remote = Some(app.remote.clone());
        app.client_model.reduce_event(AdapterEvent::Graph {
            generation: ConnectionGeneration(1),
            revision: 1,
            snapshot: GraphSnapshot {
                connection_status: ConnectionStatus::Connected,
                ..Default::default()
            },
        });
        app.rtc_selected_session = Some(RtcSelectedSession {
            record: RtcSessionRecord {
                label: "fixture".into(),
                session_id: "session-a".into(),
                owner_pid: 42,
                incarnation: 1,
                remote: app.remote.clone(),
                node_name: "endpoint".into(),
            },
            global_id: 10,
            object_serial: 20,
            query_token: 1,
            lifecycle: RtcSessionLifecycle::Running,
        });
        let generation = app.rtc_model.connect();
        let query = app.rtc_model.request(RtcCommand::Status).unwrap();
        app.rtc_model.apply(RtcEvent::Reply {
            generation,
            reply: RtcReply {
                accepted: Some(true),
                id: query.id,
                session_id: Some("session-a".into()),
                state: Some(RtcState::Running),
                response: Ok((
                    RtcOutcome::Observed,
                    RtcResult::Status {
                        lifecycle_state: RtcState::Running,
                        running: true,
                        owned_nodes: 0,
                        owned_links: 0,
                        discarded_buffers: 0,
                    },
                )),
            },
        });
        app.rtc_selected_status_fresh = true;
        assert!(app.graph_session_matches());
        let mut binding = declaration();
        binding.shape = vec![3];
        let selection = CatalogSelection {
            id: "verified-first".into(),
            binding: binding.clone(),
        };
        app.artifact_import.declared = vec![binding.clone()];
        // These cases verify routing. Avoid the process-wide cache used by real imports.
        let file = crate::artifact_loader::StagedFile::test_file();
        app.artifact_import.staged.push(StagedCatalogArtifact {
            identity: (generation, "session-a".into()),
            selection: selection.clone(),
            prepared: PreparedArtifact {
                binding: binding.clone(),
                file,
                preview: ArtifactPreview {
                    file: "verified".into(),
                    dataset: "test".into(),
                    source_type: "Float32".into(),
                    shape: vec![3],
                    units: Some("m".into()),
                    attributes: Default::default(),
                },
            },
        });
        assert!(app.prepared_update(&selection).is_ok());
        (app, selection)
    }

    #[test]
    fn late_preparation_for_a_previous_session_releases_the_payload_without_staging_it() {
        let (mut app, selection) = staged_transaction();
        let staged = app.artifact_import.staged.pop().unwrap();
        let path = staged.prepared.file.path().to_owned();
        assert!(path.exists());
        app.artifact_import.identity = Some((staged.identity.0, "previous-session".into()));
        app.artifact_import.binding = Some(selection.binding);
        app.accept_import_result(Ok(ImportResult::Prepared(Box::new(staged.prepared))));
        assert!(!path.exists());
        assert!(app.artifact_import.identity.is_none());
        assert!(app.artifact_import.binding.is_none());
        assert!(app.artifact_import.staged.is_empty());
        assert!(app.rtc_model.snapshot().pending.is_none());
    }

    fn scalar(graph: &str) -> RtcCommand {
        RtcCommand::PropertiesSet {
            guard: None,
            graph: graph.into(),
            values: [(
                "filter:closed".into(),
                pipewireao_gui::rtc::RtcScalar::Bool(true),
            )]
            .into(),
        }
    }

    #[test]
    fn mixed_preflight_rejects_a_missing_second_payload_without_sending_the_first() {
        let (mut app, selection) = staged_transaction();
        let mut missing = selection.clone();
        missing.binding.parameter = "second-parameter".into();
        missing.id = "missing".into();
        app.artifact_import.declared.push(missing.binding.clone());
        let before = app.rtc_model.snapshot();
        let result = app.prepare_updates(None, vec![selection.clone(), missing]);
        assert!(matches!(result, Err(error) if error.contains("not prepared")));
        assert_eq!(app.rtc_model.snapshot(), before);
        assert!(app.rtc_session.active.is_none());
        assert!(app.update_batch.is_none());
        // A later observation-remote change stops a prepared sequence before dispatch.
        app.update_batch = Some(app.prepare_updates(None, vec![selection]).unwrap());
        app.rtc_graph_remote = None;
        app.advance_updates();
        assert!(app.update_batch.is_none());
        assert_eq!(app.rtc_model.snapshot(), before);
    }
    #[test]
    fn transaction_admission_stops_before_dispatch_if_scope_or_transport_is_lost() {
        let (mut app, selection) = staged_transaction();
        app.rtc_selected_status_fresh = false;
        assert!(app.prepare_updates(None, vec![selection.clone()]).is_err());
        app.rtc_selected_status_fresh = true;
        assert!(
            matches!(app.prepare_updates(Some(scalar("other")), vec![]), Err(e) if e.contains("not declared"))
        );
        app.artifact_import.declared.clear();
        assert!(
            matches!(app.prepared_update(&selection), Err(e) if e.contains("declaration changed"))
        );
        app.submit_updates(None, vec![selection]);
        assert!(app.rtc_model.snapshot_ref().pending.is_none());
        // No adapter. Local admission must not leave a batch waiting for a receipt.
        app.submit_updates(Some(scalar("processing")), vec![]);
        assert!(app.update_batch.is_none());
        assert!(app.rtc_model.snapshot_ref().pending.is_none());
        assert!(app.rtc_queries.is_empty());
    }

    #[test]
    fn mixed_desktop_submission_waits_for_receipts_and_revalidates_the_artifact() {
        use pipewireao_gui::rtc::{RtcEvent, RtcOutcome, RtcReply, RtcResult, RtcState};
        enum AfterScalar {
            Complete,
            Redeclare,
            LoseReceipt,
        }
        for next in [
            AfterScalar::Complete,
            AfterScalar::Redeclare,
            AfterScalar::LoseReceipt,
        ] {
            let (mut app, selection) = staged_transaction();
            let generation = app.rtc_model.snapshot_ref().generation;
            let (adapter, peer) = crate::rtc_adapter::RtcAdapter::test_peer(generation);
            app.rtc_session.active = Some(adapter);
            let context = egui::Context::default();
            let receipt = |id, result| RtcEvent::Reply {
                generation,
                reply: RtcReply {
                    accepted: Some(true),
                    id,
                    session_id: Some("session-a".into()),
                    state: Some(RtcState::Running),
                    response: Ok((RtcOutcome::Submitted, result)),
                },
            };
            let graph = selection.binding.graph.clone();
            let command = scalar(&graph);
            app.submit_updates(Some(command.clone()), vec![selection.clone()]);
            let first = peer.take_request().unwrap();
            assert_eq!(first.command, command);
            app.poll_rtc(&context);
            assert!(peer.take_request().is_none());
            assert!(
                matches!(app.prepare_updates(None, vec![selection.clone()]), Err(e) if e.contains("already running"))
            );
            if matches!(next, AfterScalar::Redeclare) {
                app.artifact_import.declared[0].shape = vec![2, 3];
            }
            if matches!(next, AfterScalar::LoseReceipt) {
                peer.send(RtcEvent::ConnectionLost {
                    generation,
                    detail: "lost scalar receipt".into(),
                });
            } else {
                peer.send(receipt(
                    first.id,
                    RtcResult::PropertiesSet {
                        graph: graph.clone(),
                        generations: Default::default(),
                        active_adoption_observed: false,
                    },
                ));
            }
            app.poll_rtc(&context);
            if matches!(next, AfterScalar::Complete) {
                let second = peer.take_request().unwrap();
                assert_eq!(
                    second.command,
                    app.artifact_import.staged[0].prepared.command()
                );
                assert!(app.rtc_queries.is_empty());
                peer.send(receipt(
                    second.id,
                    RtcResult::Parameter {
                        graph: graph.clone(),
                        parameter: selection.binding.parameter,
                        generation: None,
                        active_adoption_observed: false,
                    },
                ));
                app.poll_rtc(&context);
                assert!(app.artifact_import.staged.is_empty());
                assert_eq!(
                    peer.take_request().unwrap().command,
                    RtcCommand::Properties { graph }
                );
            }
            assert!(app.update_batch.is_none());
            app.poll_rtc(&context);
            if let Some(request) = peer.take_request() {
                assert!(
                    !request.command.is_mutation(),
                    "unexpected dispatch or replay: {request:?}"
                );
            }
        }
    }

    #[test]
    fn declared_catalog_scope_does_not_require_a_live_rtc() {
        let mut app = PipeWireAoApp::new(crate::tests::example_config(), None, true);
        let binding = declaration();
        app.artifact_import.declared = vec![binding.clone()];
        assert!(app.catalog_scope(&binding).is_err());
        app.session_binding = Some(pipewireao_gui::operator_view::SessionBinding {
            instrument: None,
            correction_loops: vec![],
            label: "fixture".into(),
            graphs: vec!["processing".into()],
        });
        assert_eq!(app.catalog_scope(&binding).unwrap(), "fixture");
        assert!(!app.rtc_model.snapshot().connected);
        assert!(!app.artifact_binding_current(&binding));
    }
}
