use super::*;
use crate::operator_view::NativeDeformableMirrorFeedback;
use crate::test_ui::HeadlessContext as _;

pub(crate) fn native_mirror_view() -> ViewPanel {
    native_mirror_view_with_feedback(None)
}

fn native_mirror_view_with_feedback(feedback: Option<NativeDeformableMirrorFeedback>) -> ViewPanel {
    use crate::{
        artifact::{ArrayLayout, ParameterBinding},
        dm_control::ShapeControlBinding,
        operator_view::{
            DeformableMirrorActuatorMapView, NativeDeformableMirrorDemand, OperatorViewSpec,
            SourceBinding,
        },
    };
    let layout = crate::actuator_layout::ActuatorLayout::parse(
        r#"schema_version: 1
name: "Synthetic owner layout"
command_order: "Owner command order"
axis_labels: ["column", "row"]
grid_shape: [3, 1]
command_positions: [[1, 1], [2, 1], [3, 1]]
"#,
    )
    .unwrap();
    let binding = |role: &str, schema: &str| {
        Box::new(NativeDeformableMirrorDemand {
            source: SourceBinding {
                optical_classification: None,
                trigger_state: None,
                node_name: role.into(),
                media_name: role.into(),
            },
            expected_schema: schema.into(),
            units: "µm OPD".into(),
            layout: layout.clone(),
            pupil_coordinates: None,
            pupil_registration: None,
            pupil: None,
            clear_aperture: None,
            limiter: Some(
                crate::operator_view::NativeDeformableMirrorLimiter::Amplitude {
                    lower: vec![-1.0; 3],
                    upper: vec![1.0; 3],
                },
            ),
        })
    };
    ViewPanel::new(OperatorViewSpec::DeformableMirrorActuatorMap(
        DeformableMirrorActuatorMapView {
            instrument: None,
            instrument_bindings: None,
            id: "dm".into(),
            title: "Native mirror".into(),
            group: None,
            native_demanded: Some(binding("demanded", crate::schemas::DEMANDED_PDM_COMMAND_V1)),
            native_applied: Some(binding(
                "applied",
                crate::schemas::APPLIED_DM_COMMAND_OPD_UM_V1,
            )),
            native_residual: Some(binding("residual", "synthetic.owner.residual/1")),
            native_engineering_offset: Some(binding(
                "offset",
                crate::schemas::PDM_ENGINEERING_OFFSET_V1,
            )),
            native_feedback: feedback.map(Box::new),
            native_shape_control: Some(Box::new(ShapeControlBinding {
                controlled_actuators: None,
                parameter: ParameterBinding {
                    title: "Engineering offset".into(),
                    graph: "graph".into(),
                    parameter: "offset".into(),
                    shape: vec![3],
                    layout: ArrayLayout::RowMajor,
                    schema: crate::schemas::PDM_ENGINEERING_OFFSET_V1.into(),
                    units: Some("µm OPD".into()),
                },
                bases: vec![crate::dm_control::Basis {
                    id: "basis".into(),
                    name: "Owner basis".into(),
                    units: "µm OPD".into(),
                    coefficient_limit: 1.0,
                    normalization: "supplied".into(),
                    definition: crate::dm_control::BasisDefinition::Sampled {
                        artifact_sha256: "a".repeat(64),
                        modes: vec![crate::dm_control::ShapeMode {
                            name: "Piston".into(),
                            values: vec![1.0; 3],
                        }],
                    },
                }],
            })),
            layout: None,
            demanded: None,
            applied: None,
            engineering_offset: None,
            egui: None,
        },
    ))
}

#[test]
fn same_poll_feedback_invalidation_retires_the_displayed_match() {
    use crate::{
        client::{
            ConnectionGeneration, ConnectionStatus, GraphSnapshot, NdArrayElementType,
            NdArrayFrameSnapshot, NdArrayLayout, NdArraySelection, NodeIdentity, NodeSnapshot,
            ObservationKind, SampleBytes, SampleHeader, SampleSnapshot,
        },
        operator_view::{
            NativeDeformableMirrorFeedbackProduct, NativeDeformableMirrorLimiter,
            NativeFrameAssociation, SourceBinding, TriggerState,
        },
    };
    use std::sync::Arc;

    let generation = ConnectionGeneration(1);
    let names = ["demanded", "roles", "constraints", "applied"];
    let [demanded, roles, constraints, applied] =
        [1, 2, 3, 4].map(|serial| NodeIdentity::new(generation, serial));
    let product = |name: &str| NativeDeformableMirrorFeedbackProduct {
        source: SourceBinding {
            optical_classification: None,
            trigger_state: None,
            node_name: name.into(),
            media_name: name.into(),
        },
        expected_schema: name.into(),
    };
    let feedback = NativeDeformableMirrorFeedback {
        frame_association: NativeFrameAssociation::SpaHeaderSequence,
        units: "µm OPD".into(),
        correction_role: product("roles"),
        constraint_feedback: product("constraints"),
        limiter: NativeDeformableMirrorLimiter::Amplitude {
            lower: vec![-1.0; 3],
            upper: vec![1.0; 3],
        },
    };

    let sample = |source, sequence| {
        let (schema, element_type, bytes) = if source == roles {
            ("roles", NdArrayElementType::U8, vec![1; 3])
        } else {
            let schema = if source == demanded {
                crate::schemas::DEMANDED_PDM_COMMAND_V1
            } else {
                "constraints"
            };
            (schema, NdArrayElementType::F32Le, vec![0; 12])
        };
        AdapterEvent::Sample {
            generation,
            sample: SampleSnapshot::NdArray(NdArrayFrameSnapshot {
                metadata_records: Vec::new(),
                trigger_classification: None,
                optical_classification: None,
                acquisition: None,
                source,
                sample_revision: sequence,
                header: Some(SampleHeader {
                    sequence,
                    timestamp_nanoseconds: Some(sequence as i64),
                    flags: 0,
                    offset: 0,
                    discontinuity: false,
                    corrupted: false,
                }),
                native_shape: vec![3],
                native_rank: 1,
                rows: 1,
                columns: 3,
                element_type,
                layout: NdArrayLayout::RowMajor,
                schema: schema.into(),
                bytes: Arc::new(SampleBytes::new(bytes)),
            }),
        }
    };
    let invalidation = |source| AdapterEvent::ObservationInvalidated {
        generation,
        source,
        kind: ObservationKind::NdArray,
        diagnostic: None,
    };
    let selection_invalidation =
        |source, selection| AdapterEvent::ObservationSelectionInvalidated {
            generation,
            source,
            kind: ObservationKind::NdArray,
            selection,
            diagnostic: None,
        };

    for (affected, unaffected, invalidate) in [
        (roles, constraints, invalidation(roles)),
        (
            constraints,
            roles,
            selection_invalidation(constraints, NdArraySelection::default()),
        ),
    ] {
        let mut model = ClientModel::default();
        model.reduce_event(AdapterEvent::Graph {
            generation,
            revision: 1,
            snapshot: GraphSnapshot {
                connection_status: ConnectionStatus::Connected,
                nodes: [demanded, roles, constraints, applied]
                    .into_iter()
                    .zip(names)
                    .map(|(source, name)| NodeSnapshot {
                        identity: Some(source),
                        name: name.into(),
                        media_name: name.into(),
                        media_class: "Data/Source".into(),
                        ..Default::default()
                    })
                    .collect(),
                ..Default::default()
            },
        });
        let mut views = [native_mirror_view_with_feedback(Some(feedback.clone()))];
        let mut saved = views[0].presentation().unwrap();
        let ViewPresentation::DeformableMirrorActuatorMap { presentation, .. } = &mut saved else {
            unreachable!()
        };
        presentation.show_correction_roles = true;
        assert!(views[0].restore_presentation(&saved));
        views[0].update_sources(model.snapshot());
        let mut intents = Vec::new();
        views[0].request_dm_observation(DeformableMirrorValues::Demanded, &mut intents);
        for intent in intents {
            model.reduce_intent(intent);
        }

        let context = egui::Context::default();
        let mut poll = |events: Vec<AdapterEvent>| {
            for event in events {
                reduce_observation_event(&mut model, event, None, true, &mut views);
            }
            views[0].update_sources(model.snapshot());
            let output = context.run_test_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(600.0, 600.0),
                    )),
                    ..Default::default()
                },
                |ui| {
                    views[0].show_dm_values_content(
                        ui,
                        DeformableMirrorValues::Demanded,
                        PanelContent::Display,
                    )
                },
            );
            output
                .shapes
                .iter()
                .filter(|clipped| {
                    matches!(&clipped.shape, egui::Shape::Circle(circle)
                    if circle.stroke.color == egui::Color32::from_rgb(205, 220, 225))
                })
                .count()
        };

        assert_eq!(
            poll(vec![
                sample(demanded, 1),
                sample(roles, 1),
                sample(constraints, 1)
            ]),
            3
        );
        assert_eq!(
            poll(vec![
                invalidation(applied),
                AdapterEvent::ObservationInvalidated {
                    generation: ConnectionGeneration(0),
                    source: affected,
                    kind: ObservationKind::NdArray,
                    diagnostic: None,
                },
                selection_invalidation(
                    affected,
                    NdArraySelection {
                        trigger_state: Some(TriggerState::High),
                        ..Default::default()
                    }
                ),
                sample(unaffected, 3),
            ]),
            3
        );
        assert_eq!(
            poll(vec![
                invalidate,
                sample(affected, 3),
                sample(unaffected, 4),
                sample(demanded, 2),
            ]),
            0
        );
        // The other feedback stream has advanced. Recovery still uses its cached acquisition 3.
        assert_eq!(poll(vec![sample(demanded, 3)]), 3);
        assert_eq!(poll(vec![invalidation(demanded), sample(demanded, 4)]), 0);
        assert_eq!(poll(vec![sample(affected, 4)]), 3);
    }
}

#[test]
fn closing_native_dm_tabs_releases_only_their_unneeded_product() {
    use crate::client::ViewBinding;
    let tabs = [
        PanelTab::View("dm".into()),
        PanelTab::DmApplied("dm".into()),
        PanelTab::DmOffset("dm".into()),
        PanelTab::DmControl("dm".into()),
        PanelTab::DmResidual("dm".into()),
    ];
    for (closed, expected) in [
        (vec![0], vec![ViewBinding::Demanded]),
        (vec![1], vec![ViewBinding::Applied]),
        (vec![2], vec![]),
        (vec![3], vec![]),
        (vec![2, 3], vec![ViewBinding::EngineeringOffset]),
        (vec![4], vec![ViewBinding::Residual]),
        (
            vec![0, 1, 2, 3, 4],
            vec![
                ViewBinding::Demanded,
                ViewBinding::Applied,
                ViewBinding::EngineeringOffset,
                ViewBinding::Residual,
            ],
        ),
    ] {
        let open: HashSet<_> = tabs
            .iter()
            .enumerate()
            .filter(|(index, _)| !closed.contains(index))
            .map(|(_, tab)| tab.clone())
            .collect();
        let mut views = vec![native_mirror_view()];
        let mut intents = Vec::new();
        release_closed_observations(|tab| open.contains(tab), &mut views, &mut intents);
        let roles = intents
            .into_iter()
            .map(|intent| match intent {
                ClientIntent::StopObservation { observation, .. } => {
                    assert_eq!(observation.view_id, "dm");
                    observation.binding
                }
                _ => panic!("Closing tabs must only release observations"),
            })
            .collect::<Vec<_>>();
        assert_eq!(roles, expected, "closed tab indices {closed:?}");
    }
}

#[test]
fn live_shape_session_match_requires_configured_label_and_fresh_verified_identity() {
    use crate::{
        operator_view::SessionBinding,
        rtc::{RtcSelectedSession, RtcSessionLifecycle, RtcSessionRecord, RtcSnapshot},
    };
    let binding = SessionBinding {
        instrument: None,
        correction_loops: vec![],
        label: "configured-session".into(),
        graphs: vec!["graph".into()],
    };
    let selected = RtcSelectedSession {
        record: RtcSessionRecord {
            label: binding.label.clone(),
            session_id: "session-a".into(),
            owner_pid: 42,
            incarnation: 1,
            remote: "remote".into(),
            node_name: "endpoint".into(),
        },
        global_id: 10,
        object_serial: 20,
        query_token: 1,
        lifecycle: RtcSessionLifecycle::Running,
    };
    let rtc = RtcSnapshot {
        connected: true,
        fresh_status: true,
        session_id: Some("session-a".into()),
        ..Default::default()
    };
    assert!(shape_session_matches(
        Some(&binding),
        Some(&selected),
        &rtc,
        true
    ));
    assert!(!shape_session_matches(None, Some(&selected), &rtc, true));
    assert!(!shape_session_matches(Some(&binding), None, &rtc, true));
    assert!(!shape_session_matches(
        Some(&binding),
        Some(&selected),
        &rtc,
        false
    ));
    for invalid in [
        RtcSnapshot {
            connected: false,
            ..rtc.clone()
        },
        RtcSnapshot {
            fresh_status: false,
            ..rtc.clone()
        },
        RtcSnapshot {
            session_id: None,
            ..rtc.clone()
        },
        RtcSnapshot {
            session_id: Some("replacement".into()),
            ..rtc.clone()
        },
    ] {
        assert!(!shape_session_matches(
            Some(&binding),
            Some(&selected),
            &invalid,
            true
        ));
    }
    let mut wrong_label = selected;
    wrong_label.record.label = "different-session".into();
    assert!(!shape_session_matches(
        Some(&binding),
        Some(&wrong_label),
        &rtc,
        true
    ));
}

#[test]
fn native_tile_hiding_releases_the_exact_product_and_cancels_unsent_shape_edits() {
    use crate::client::ViewBinding;
    let mut views = vec![native_mirror_view()];
    let mut tiles = TileWorkspace::new(&panel_choices(&views), &views);
    let binding = views[0]
        .dm_shape_control_binding()
        .unwrap()
        .parameter
        .clone();
    let mut actions = vec![
        RtcPanelAction::ApplyDmOffset {
            source: crate::client::NodeIdentity::new(crate::client::ConnectionGeneration(1), 10),
            view_id: "dm".into(),
            binding,
            values: vec![0.1, 0.0, 0.0],
            generation: 1,
            session_id: "session".into(),
        },
        RtcPanelAction::ViewGraph,
    ];
    tiles.queue(PanelAction::Hide(PanelTab::View("dm".into())));
    tiles.queue(PanelAction::Hide(PanelTab::DmControl("dm".into())));
    let mut intents = Vec::new();
    release_closed_observations(|tab| tiles.admits(tab), &mut views, &mut intents);
    let released: Vec<_> = intents
        .into_iter()
        .filter_map(|intent| match intent {
            ClientIntent::StopObservation { observation, .. } => Some(observation.binding),
            _ => None,
        })
        .collect();
    assert_eq!(released, vec![ViewBinding::Demanded]);
    discard_closed_shape_edits(|tab| tiles.admits(tab), &mut views, &mut actions);
    assert!(matches!(actions.as_slice(), [RtcPanelAction::ViewGraph]));
}

#[test]
fn file_inspection_title_keeps_the_saved_panel_identity() {
    let tab = PanelTab::FitsInspection;
    assert_eq!(tab.title(&[]), "File inspection");
    let encoded = serde_json::to_string(&tab).unwrap();
    assert_eq!(encoded, "\"FitsInspection\"");
    assert_eq!(serde_json::from_str::<PanelTab>(&encoded).unwrap(), tab);
}

#[test]
fn residual_only_tiles_restore_independently_and_release_only_the_closed_product() {
    use crate::operator_view::{ConfigLimits, parse_and_validate};
    let document = parse_and_validate(
        include_str!("../../../../config/dm-residual.example.yaml"),
        ConfigLimits {
            max_views: std::num::NonZeroUsize::new(4).unwrap(),
            max_identifier_bytes: std::num::NonZeroUsize::new(128).unwrap(),
            max_title_bytes: std::num::NonZeroUsize::new(256).unwrap(),
        },
    )
    .unwrap();
    let mut views = ViewPanel::from_document(&document);
    for view in &views {
        assert_eq!(
            view_tabs(view).collect::<Vec<_>>(),
            [PanelTab::DmResidual(view.id().into())]
        );
    }
    let tiles = default_workspace(&views);
    for id in ["lowfs-residual", "scc-residual"] {
        assert!(tiles.visible(&PanelTab::DmResidual(id.into())));
        assert!(!tiles.visible(&PanelTab::View(id.into())));
    }
    let removed = PanelTab::View("lowfs-residual".into());
    let mut old_choices = panel_choices(&views);
    old_choices.push((removed.clone(), "Unavailable Demanded".into()));
    let mut old = TileWorkspace::new(&old_choices, &views);
    old.reveal(&removed);
    let mut restored = default_workspace(&views);
    restored.restore(old.capture(), |_| true);
    restored.set_visible(removed.clone(), true);
    assert!(!restored.visible(&removed));
    restored.set_visible(PanelTab::DmResidual("lowfs-residual".into()), false);
    assert!(restored.visible(&PanelTab::DmResidual("scc-residual".into())));
    let mut intents = Vec::new();
    release_closed_observations(|tab| restored.admits(tab), &mut views, &mut intents);
    assert!(
        matches!(&intents[..], [ClientIntent::StopObservation { observation, .. }]
        if observation.view_id == "lowfs-residual" && observation.binding == crate::client::ViewBinding::Residual)
    );
}

#[test]
fn startup_opens_the_shared_tools_and_selects_the_first_open_image() {
    let empty = default_workspace(&[]);
    assert_eq!(empty.selected_target(), Some(PanelTab::RtcSession));
    for tab in [
        PanelTab::Graph,
        PanelTab::RtcSession,
        PanelTab::FitsInspection,
    ] {
        assert!(empty.visible(&tab));
    }
    assert!(!empty.visible(&PanelTab::RtcTransaction));
    assert!(!empty.visible(&PanelTab::EventLog));

    let config = crate::operator_view::parse_and_validate(
        "schema_version: 11\nview:\n- id: camera\n  kind: video_source\n  title: Camera\n  source: {node_name: camera, media_name: pixels}\n  egui: {open_on_start: true}\n",
        crate::operator_view::ConfigLimits {
            max_views: std::num::NonZeroUsize::new(4).unwrap(),
            max_identifier_bytes: std::num::NonZeroUsize::new(64).unwrap(),
            max_title_bytes: std::num::NonZeroUsize::new(64).unwrap(),
        },
    ).unwrap();
    let tiles = default_workspace(&ViewPanel::from_document(&config));
    let camera = PanelTab::View("camera".into());
    assert_eq!(tiles.selected_target(), Some(camera.clone()));
    assert!(tiles.displayed(&camera));
}

#[test]
fn mirror_copies_restore_the_actual_product_and_reject_the_control_editor() {
    let mut views = [native_mirror_view()];
    assert!(views[0].add_view(ViewRole::ShapeControl).is_none());
    let copy = views[0]
        .add_view(ViewRole::Values(DeformableMirrorValues::Applied))
        .unwrap();
    let second = views[0].add_view(ViewRole::Instance(1)).unwrap();
    assert!(copy.title(&views).ends_with("Applied 2"));
    let mut tiles = default_workspace(&views);
    tiles.reveal(&second);
    let saved = WorkspaceState::capture(
        &views,
        &tiles,
        DEFAULT_OBSERVATION_UPDATE_RATE,
        true,
        &Default::default(),
    );
    let saved: WorkspaceState =
        serde_json::from_str(&serde_json::to_string(&saved).unwrap()).unwrap();
    let mut fresh = vec![native_mirror_view()];
    assert_eq!(saved.copies["dm"].len(), 2);
    restore_workspace(&mut fresh, &mut Default::default(), Some(&saved));
    assert_eq!(fresh[0].copy_count(), 2);
    assert!(second.title(&fresh).ends_with("Applied 3"));
    let mut intents = Vec::new();
    release_closed_observations(|id| id == &second || id == &copy, &mut fresh, &mut intents);
    let applied = intents.iter().filter(|intent| match intent {
        ClientIntent::RequestObservation { observation, .. }
        | ClientIntent::StopObservation { observation, .. } => {
            observation.binding == crate::client::ViewBinding::Applied
        }
        _ => false,
    });
    assert_eq!(applied.count(), 1);
}
