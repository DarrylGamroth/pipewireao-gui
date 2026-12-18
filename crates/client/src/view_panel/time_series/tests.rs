use super::*;
use crate::{
    client::{ConnectionGeneration, NdArrayElementType, NodeSnapshot, SampleBytes, SampleHeader},
    operator_view::{ConfigLimits, OperatorViewSpec, parse_and_validate},
    test_ui::HeadlessContext as _,
    view_panel::layout::DATA_AVAILABLE,
    view_panel::{ViewPanel, ViewPanelOptions},
};
use std::{num::NonZeroUsize, sync::Arc};

const CONFIG: &str = r#"
schema_version: 11
view:
- id: "measurements"
  kind: "time_series"
  title: "Owner measurements"
  expected_schema: "test-measurements/1"
  units: "nm"
  y_axis_title: "OPD RMS"
  history_capacity: 3
  channels: [{ index: 0, title: "Input" }, { index: 1, title: "Output" }]
  source:
    node_name: "measurement-owner"
    media_name: "paired measurements"
"#;

fn spec() -> TimeSeriesView {
    let document = parse_and_validate(CONFIG, limits()).unwrap();
    let OperatorViewSpec::TimeSeries(spec) = document.views()[0].clone() else {
        panic!()
    };
    spec
}
fn limits() -> ConfigLimits {
    ConfigLimits {
        max_views: NonZeroUsize::new(16).unwrap(),
        max_identifier_bytes: NonZeroUsize::new(96).unwrap(),
        max_title_bytes: NonZeroUsize::new(160).unwrap(),
    }
}
fn frame(revision: u64, sequence: u64, timestamp: i64) -> NdArrayFrameSnapshot {
    NdArrayFrameSnapshot {
        metadata_records: Vec::new(),
        trigger_classification: None,
        optical_classification: None,
        acquisition: None,
        source: NodeIdentity::new(ConnectionGeneration(1), 1),
        sample_revision: revision,
        header: Some(SampleHeader {
            sequence,
            flags: 0,
            offset: 0,
            timestamp_nanoseconds: Some(timestamp),
            discontinuity: false,
            corrupted: false,
        }),
        native_shape: vec![1, 2],
        native_rank: 2,
        rows: 1,
        columns: 2,
        element_type: NdArrayElementType::F32Le,
        layout: NdArrayLayout::RowMajor,
        schema: "test-measurements/1".into(),
        bytes: Arc::new(SampleBytes::new(
            [1.25f32, 0.5]
                .into_iter()
                .flat_map(f32::to_le_bytes)
                .collect(),
        )),
    }
}
fn snapshot(frame: NdArrayFrameSnapshot) -> ClientSnapshot {
    let mut snapshot = ClientSnapshot {
        connection_status: ConnectionStatus::Connected,
        ..Default::default()
    };
    snapshot.nodes.push(NodeSnapshot {
        identity: Some(frame.source),
        name: "measurement-owner".into(),
        media_name: "paired measurements".into(),
        media_class: "Data/Source".into(),
        ..Default::default()
    });
    snapshot.ndarray_frames.insert(frame.source, frame);
    snapshot
}

#[test]
fn chart_names_are_local_to_each_copy_and_restore_by_id() {
    use crate::workspace::panel_routing::ViewRole;
    let mut v = ViewPanel::new(OperatorViewSpec::TimeSeries(spec()));
    let tab = v.add_view(ViewRole::Primary).unwrap();
    v.chart_settings().unwrap().rename("Primary").unwrap();
    let mut copy = v.chart_mut(1).unwrap().chart_settings().unwrap();
    copy.rename("  Focus Δ  ").unwrap();
    assert!(copy.rename("bad\nname").is_err());
    assert!(copy.rename(&"α".repeat(81)).is_err());
    let mut restored = ViewPanel::new(OperatorViewSpec::TimeSeries(spec()));
    restored.restore_charts(&v.saved_charts());
    assert_eq!(restored.id(), "measurements");
    assert_eq!(restored.title(), "Primary");
    assert_eq!(tab.title(std::slice::from_ref(&restored)), "Focus Δ");
    restored
        .chart_mut(1)
        .unwrap()
        .chart_settings()
        .unwrap()
        .rename("")
        .unwrap();
    assert_eq!(
        tab.title(std::slice::from_ref(&restored)),
        "Owner measurements 2"
    );
    restored.chart_settings().unwrap().rename(" ").unwrap();
    assert_eq!(restored.title(), "Owner measurements");
}

#[test]
fn admitted_history_expires_once_and_replay_does_not_extend_it() {
    let mut panel = TimeSeriesPanel::new(&spec());
    panel.update(&snapshot(frame(1, 1, 11)), &spec());
    let deadline = panel.deadline().unwrap();
    assert!(!panel.expire_history(deadline - Duration::from_millis(1)));
    panel.update(&snapshot(frame(2, 1, 11)), &spec());
    assert_eq!(panel.deadline(), Some(deadline));
    assert!(panel.expire_history(deadline));
    assert_eq!(panel.status(), DATA_STALE);
    assert!(!panel.expire_history(deadline));
    assert_eq!(panel.measurement_plot(&spec()).unwrap().points().len(), 1);
    panel.paused = true;
    assert_eq!(panel.status(), "Paused");
    panel.paused = false;
    panel.update(&snapshot(frame(3, 0, 0)), &spec());
    assert_eq!(panel.status(), "Observed measurements");
    assert_eq!(panel.history.len(), 1);
}

#[test]
fn analysis_uses_only_visible_samples_and_snaps_to_real_source_timestamps() {
    let mut spec = spec();
    spec.channels[0].title = "=input,\"a\"".into();
    let mut panel = TimeSeriesPanel::new(&spec);
    for (i, x) in [99., 1., 3.].into_iter().enumerate() {
        let mut f = frame(i as u64, i as u64, i as i64 * 1_000_000_000);
        f.bytes = Arc::new(SampleBytes::new(
            [x, 5f32].into_iter().flat_map(f32::to_le_bytes).collect(),
        ));
        panel.update(&snapshot(f), &spec);
    }
    let mut c = ChartSettings {
        panel: &mut panel,
        spec: &spec,
    };
    c.set_time_window(1.).unwrap();
    c.toggle_channel(1);
    c.set_cursor(Some(0.7)).unwrap();
    assert_eq!(c.cursor_timestamp(), Some(1_000_000_000));
    assert_eq!(c.cursor_age(), Some(1.));
    assert!(c.set_cursor(Some(2.)).is_err());
    assert!(c.set_cursor(Some(f64::NAN)).is_err());
    let rows = c.panel.statistics(&spec);
    assert_eq!(rows.len(), 1);
    let r = &rows[0];
    assert_eq!(
        (r.cursor, r.count, r.mean, r.sd, r.low, r.high),
        (Some(1.), 2, 2., 1., 1., 3.)
    );
    assert!((r.rms - 5f64.sqrt()).abs() < 1e-12);
    let csv = c.history_csv().unwrap();
    assert!(csv.contains("\"'=input,\"\"a\"\" (nm)\""), "{csv}");
    assert!(csv.ends_with("1000000000,1,1\n2000000000,2,3\n"));
    assert!(!csv.contains("Output"));
    c.link_cursor(true);
    c.follow_cursor(Some(0));
    assert_eq!(c.cursor_age(), None);
    c.follow_cursor(Some(1_900_000_000));
    assert_eq!(c.cursor_age(), Some(0.));
    c.set_cursor(None).unwrap();
    c.toggle_channel(0);
    assert!(c.history_csv().is_none());
}

#[test]
fn chart_readout_keeps_columns_and_abbreviates_only_the_display_units() {
    let mut spec = spec();
    spec.units = "detector pixel; reference-subtracted centroid".into();
    let mut panel = TimeSeriesPanel::new(&spec);
    panel.presentation.time_window_seconds = 10.;
    let ctx = egui::Context::default();
    let mut origin = None;
    for (rev, seq, pts, expected) in [
        (1, 1, 0, " 0.000 / 10 s · gaps     0"),
        (2, 2, 9_999_000_000, " 9.999 / 10 s · gaps     0"),
        (3, 4, 10_000_000_000, "10.000 / 10 s · gaps     1"),
    ] {
        panel.update(&snapshot(frame(rev, seq, pts)), &spec);
        let output = ctx.run_test_ui(Default::default(), |ui| {
            panel.inspection_toolbar(ui, &spec);
        });
        let text = output
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.text().contains("gaps") => Some(t),
                _ => None,
            })
            .unwrap();
        assert_eq!(text.galley.text(), expected);
        let position = text.pos + text.galley.rows[0].glyphs[3].pos.to_vec2();
        assert_eq!(*origin.get_or_insert(position), position);
    }
    assert_eq!(panel.statistics(&spec)[0].channel, "Input (px)");
    let chart = ChartSettings {
        panel: &mut panel,
        spec: &spec,
    };
    assert!(chart.history_csv().unwrap().contains(&spec.units));
}

#[test]
fn history_details_distinguish_breaks_from_missing_sequence_numbers() {
    let spec = spec();
    let mut panel = TimeSeriesPanel::new(&spec);
    for (revision, sequence) in [(1, 10), (2, 14), (3, 16)] {
        panel.update(&snapshot(frame(revision, sequence, revision as i64)), &spec);
    }
    let chart = ChartSettings {
        panel: &mut panel,
        spec: &spec,
    };
    assert!(
        chart
            .coverage()
            .ends_with("2 gaps · 3 observed · 4 missing · longest skip 3")
    );
    // The oldest gap has left the three-sample window. A flag alone skips no numbers.
    let mut next = frame(4, 17, 4);
    next.header.as_mut().unwrap().discontinuity = true;
    chart.panel.update(&snapshot(next), &spec);
    assert!(
        chart
            .coverage()
            .ends_with("2 gaps · flags 1 · 3 observed · 1 missing · longest skip 1")
    );
    chart.panel.update(&snapshot(frame(5, 18, 5)), &spec);
    assert!(
        chart
            .coverage()
            .ends_with("1 gap · flags 1 · 3 observed · 0 missing")
    );
}

#[test]
fn inspect_action_stays_put_when_the_history_readout_changes() {
    use egui_kittest::{Harness, kittest::Queryable as _};
    let spec = xy_spec();
    let mut panel = TimeSeriesPanel::new(&spec);
    panel.update(&snapshot(frame(1, 1, 200)), &spec);
    let mut harness = Harness::builder()
        .with_size(egui::vec2(280., 100.))
        .build_ui_state(|ui, panel| panel.inspection_toolbar(ui, &spec), panel);
    let initial = harness.get_by_label("Inspect").rect();
    harness.state_mut().presentation.time_window_seconds = 1234.;
    harness.run();
    assert_eq!(initial, harness.get_by_label("Inspect").rect());
    assert!(initial.center().x > 210.);
}

#[test]
fn analysis_controls_link_clear_and_export_the_xy_window() {
    use egui_kittest::{Harness, kittest::Queryable as _};
    let spec = xy_spec();
    let mut panel = TimeSeriesPanel::new(&spec);
    panel.update(&snapshot(frame(1, 1, 200)), &spec);
    panel.update(&snapshot(frame(2, 2, 400)), &spec);
    panel.cursor_ns = Some(200);
    let id = analysis::cursor_id(panel.source);
    let mut harness = Harness::builder()
        .with_size(egui::vec2(440., 700.))
        .build_ui_state(
            |ui, panel| {
                crate::export::set_available(ui.ctx());
                panel.inspection_toolbar(ui, &spec);
            },
            panel,
        );
    for label in [
        "Inspect",
        "Link cursor by source timestamp",
        "Inspect",
        "Export window CSV…",
    ] {
        harness.get_by_label(label).click();
        harness.run();
    }
    assert!(harness.state().presentation.link_cursor);
    assert_eq!(
        harness.ctx.data(|d| d.get_temp::<Option<i64>>(id)),
        Some(Some(200))
    );
    let (filename, csv) = crate::export::take_text(&harness.ctx).unwrap();
    assert_eq!(filename, "measurements.csv");
    assert!(
        csv.starts_with("timestamp_ns,elapsed_s,\"Mean X slope (pixel)\",\"Mean Y slope (pixel)\""),
        "{csv}"
    );
    assert_eq!(csv.lines().count(), 3);
    harness.get_by_label("Inspect").click();
    harness.run();
    harness.get_by_label("Clear cursor").click();
    harness.run();
    assert_eq!(
        harness.ctx.data(|d| d.get_temp::<Option<i64>>(id)),
        Some(None)
    );
    assert_eq!(harness.state().cursor_ns, None);
}

#[test]
fn source_metadata_tracks_identity_and_duplicate_headers_do_not_refresh_idle_images() {
    use crate::client::{
        ObservationId, ObservationKind, ObservationSnapshot, ObservationState, ViewBinding,
    };
    use crate::view_panel::SourceHealth;
    let sample = frame(1, 1, 10);
    let source = sample.source;
    let mut s = snapshot(sample);
    s.connection_generation = Some(source.connection_generation);
    s.observations.push(ObservationSnapshot {
        id: ObservationId::new("image", ViewBinding::Source),
        kind: ObservationKind::NdArray,
        source,
        state: ObservationState::Established,
    });
    s.nodes[0].info_properties = Arc::new(
        [
            ("object.serial".into(), "999".into()),
            ("device.product.name".into(), "Camera".into()),
        ]
        .into(),
    );
    let mut h = SourceHealth::default();
    let now = Instant::now();
    h.observe(
        &s,
        "image",
        ViewBinding::Source,
        now - Duration::from_secs(6),
    );
    assert_eq!(h.fields(), &[("Model", "Camera".into())]);
    assert!(h.stale() && h.tick() && !h.tick());
    s.ndarray_frames.get_mut(&source).unwrap().sample_revision += 1;
    s.graph_revision += 1;
    Arc::make_mut(&mut s.nodes[0].info_properties).insert("device.serial".into(), "CAM-1".into());
    h.observe(&s, "image", ViewBinding::Source, now);
    assert!(h.stale());
    assert_eq!(h.fields()[1], ("Device serial", "CAM-1".into()));
    s.ndarray_frames.insert(source, frame(3, 2, 20));
    h.observe(&s, "image", ViewBinding::Source, now);
    assert!(!h.stale() && h.tick());
    s.connection_generation = None;
    h.observe(&s, "image", ViewBinding::Source, now);
    assert!(h.fields().is_empty());
}

const INDICATOR_CONFIG: &str = r#"
schema_version: 11
view:
- id: measurements
  kind: time_series
  title: Pair status
  expected_schema: test-measurements/1
  channels: [{ index: 0, title: Pair status }]
  source:
    node_name: measurement-owner
    media_name: paired measurements
  egui:
    open_on_start: true
    indicator:
      zero: Priming
      one: Complete
"#;

#[test]
fn indicator_only_accepts_one_configured_channel_and_distinct_labels() {
    for invalid in [
        INDICATOR_CONFIG.replace("index: 0", "index: 1"),
        INDICATOR_CONFIG.replace("one: Complete", "one: Priming"),
        INDICATOR_CONFIG.replace("one: Complete", "one: ''"),
        INDICATOR_CONFIG.replace("one: Complete", "one: Complete\n      stale_after_ms: 0"),
    ] {
        assert!(parse_and_validate(&invalid, limits()).is_err());
    }
    parse_and_validate(INDICATOR_CONFIG, limits()).unwrap();
}

#[test]
fn indicator_shows_current_valid_flag_without_history_and_clears_on_loss() {
    let configured =
        INDICATOR_CONFIG.replace("one: Complete", "one: Complete\n      stale_after_ms: 3000");
    let document = parse_and_validate(&configured, limits()).unwrap();
    let OperatorViewSpec::TimeSeries(spec) = &document.views()[0] else {
        panic!()
    };
    let mut view = ViewPanel::new(OperatorViewSpec::TimeSeries(spec.clone()));
    let flag = |revision, element_type, value| {
        let mut sample = frame(revision, revision, revision as i64 * 1_000_000);
        sample.element_type = element_type;
        sample.native_rank = 1;
        sample.native_shape = vec![1];
        sample.columns = 1;
        sample.bytes = Arc::new(SampleBytes::new(vec![value]));
        sample
    };
    let initial = snapshot(flag(1, NdArrayElementType::U8, 0));
    let complete = snapshot(flag(2, NdArrayElementType::U8, 1));
    view.update_time_series(&initial);
    assert!(matches!(
        view.time_series()
            .indicator_state(spec, &initial, Instant::now()),
        Some(IndicatorState::Current {
            label: "Priming",
            ..
        })
    ));
    view.update_time_series(&complete);
    let panel = view.time_series();
    let received = panel.last_indicator_received.unwrap();
    let expiry = received + Duration::from_secs(3);
    assert!(matches!(
        panel.indicator_state(spec, &complete, received),
        Some(IndicatorState::Current { label: "Complete", expires_at: Some(time) }) if time == expiry
    ));
    view.update_time_series(&complete);
    assert!(matches!(
        view.time_series().indicator_state(spec, &complete, expiry),
        Some(IndicatorState::Stale)
    ));
    assert_eq!(view.status(&complete), DATA_AVAILABLE);
    assert!(view.time_series().history.is_empty());
    assert!(!view.background_history_enabled());

    view.pause_observations(&mut Vec::new());
    view.update_time_series(&complete);
    assert_eq!(view.status(&complete), DATA_UNAVAILABLE);
    let resumed = snapshot(flag(3, NdArrayElementType::Bool8, 1));
    view.update_time_series(&resumed);
    assert!(matches!(
        view.time_series()
            .indicator_state(spec, &resumed, Instant::now()),
        Some(IndicatorState::Current {
            label: "Complete",
            ..
        })
    ));

    let invalid = snapshot(flag(4, NdArrayElementType::Bool8, 2));
    view.update_time_series(&invalid);
    assert_eq!(view.status(&invalid), DATA_UNAVAILABLE);
    let mut wrong_schema = flag(5, NdArrayElementType::U8, 1);
    wrong_schema.schema = "unrelated-flag/1".into();
    let wrong_schema = snapshot(wrong_schema);
    view.update_time_series(&wrong_schema);
    assert_eq!(view.status(&wrong_schema), DATA_UNAVAILABLE);

    let resumed = snapshot(flag(6, NdArrayElementType::Bool8, 1));
    view.update_time_series(&resumed);
    assert_eq!(view.status(&resumed), DATA_AVAILABLE);
    // An adapter can invalidate its owned snapshot before polling the panel again.
    let mut no_frame = resumed;
    no_frame.ndarray_frames.clear();
    assert_eq!(view.status(&no_frame), DATA_UNAVAILABLE);
    let disconnected = ClientSnapshot::default();
    assert_eq!(view.status(&disconnected), DATA_UNAVAILABLE);
    assert!(
        view.time_series()
            .indicator_state(spec, &disconnected, Instant::now())
            .is_none()
    );
    view.update_time_series(&disconnected);
    assert_eq!(view.status(&disconnected), DATA_UNAVAILABLE);
}

#[test]
fn bounded_paired_history_deduplicates_owned_revision_and_header_sequence() {
    let spec = spec();
    let mut panel = TimeSeriesPanel::new(&spec);
    for i in 0..8 {
        panel.update(
            &snapshot(frame(i + 1, i + 10, 1_000_000_000 + i as i64 * 2_000_000)),
            &spec,
        );
    }
    assert_eq!(panel.history.len(), 3);
    assert_eq!(panel.history.front().unwrap().elapsed_seconds, 0.010);
    assert_eq!(panel.history.back().unwrap().values, [1.25, 0.5]);
    panel.update(&snapshot(frame(8, 17, 1_014_000_000)), &spec);
    panel.update(&snapshot(frame(9, 17, 1_014_000_000)), &spec);
    assert_eq!(panel.history.len(), 3);
    assert_eq!(panel.history.back().unwrap().elapsed_seconds, 0.014);
}

#[test]
fn model_time_uses_sequence_deltas_and_pts_remains_required() {
    let mut spec = spec();
    spec.sample_period_seconds = Some(0.002);
    let mut panel = TimeSeriesPanel::new(&spec);
    panel.update(&snapshot(frame(1, 100, 1_000)), &spec);
    panel.update(&snapshot(frame(2, 105, 50_000_000_000)), &spec);
    assert_eq!(panel.history.back().unwrap().elapsed_seconds, 0.01);
    let mut absent = frame(3, 106, 0);
    absent.header.as_mut().unwrap().timestamp_nanoseconds = None;
    panel.update(&snapshot(absent), &spec);
    assert!(panel.history.is_empty());
    assert!(panel.error.as_ref().unwrap().contains("timestamp"));
}

#[test]
fn source_disconnect_and_clock_regression_start_new_histories() {
    let spec = spec();
    let mut panel = TimeSeriesPanel::new(&spec);
    panel.update(&snapshot(frame(1, 100, 1000)), &spec);
    panel.update(&snapshot(frame(2, 101, 2000)), &spec);
    for next in [frame(3, 99, 3000), frame(4, 100, 2000)] {
        panel.update(&snapshot(next), &spec);
        assert_eq!(panel.history.len(), 1);
        assert_eq!(panel.history[0].elapsed_seconds, 0.0);
    }
    panel.update(&ClientSnapshot::default(), &spec);
    assert!(panel.history.is_empty());
    let mut replacement = frame(1, 900, 50_000);
    replacement.source = NodeIdentity::new(ConnectionGeneration(2), 1);
    panel.update(&snapshot(replacement), &spec);
    assert_eq!(panel.history.len(), 1);
    assert_eq!(panel.history[0].elapsed_seconds, 0.0);
    let mut replacement = frame(2, 901, 60_000);
    replacement.source = NodeIdentity::new(ConnectionGeneration(2), 2);
    panel.update(&snapshot(replacement), &spec);
    assert_eq!(panel.history.len(), 1);
}

#[test]
fn invalid_frames_are_unavailable_without_partial_channel_pairs() {
    let spec = spec();
    for failure in 0..8 {
        let mut panel = TimeSeriesPanel::new(&spec);
        panel.update(&snapshot(frame(1, 100, 1000)), &spec);
        let mut invalid = frame(2, 101, 2000);
        match failure {
            0 => invalid.schema = "wrong/1".into(),
            1 => invalid.header = None,
            2 => invalid.header.as_mut().unwrap().corrupted = true,
            3 => invalid.header.as_mut().unwrap().timestamp_nanoseconds = Some(-1),
            4 => {
                invalid.bytes = Arc::new(SampleBytes::new(
                    [1.0f32, f32::NAN]
                        .into_iter()
                        .flat_map(f32::to_le_bytes)
                        .collect(),
                ))
            }
            5 => {
                invalid.columns = 1;
                invalid.bytes = Arc::new(SampleBytes::new(1f32.to_le_bytes().to_vec()));
            }
            6 => invalid.layout = NdArrayLayout::Unsupported(99),
            _ => invalid.bytes = Arc::new(SampleBytes::new(vec![0])),
        }
        panel.update(&snapshot(invalid), &spec);
        assert!(panel.history.is_empty(), "failure {failure}");
        assert_eq!(panel.status(), DATA_UNAVAILABLE);
        assert!(!panel.error.as_ref().unwrap().is_empty());
    }
}

#[test]
fn logical_channel_indices_reuse_column_major_scalar_decoder() {
    let mut spec = spec();
    spec.channels[1].index = 2;
    let mut next = frame(1, 0, 0);
    next.rows = 2;
    next.columns = 2;
    next.layout = NdArrayLayout::ColumnMajor;
    next.bytes = Arc::new(SampleBytes::new(
        [1f32, 2., 3., 4.]
            .into_iter()
            .flat_map(f32::to_le_bytes)
            .collect(),
    ));
    let mut panel = TimeSeriesPanel::new(&spec);
    panel.update(&snapshot(next), &spec);
    assert_eq!(panel.history[0].values, [1., 2.]);
}

#[test]
fn config_is_bounded_and_rejects_ambiguous_or_nonfinite_declarations() {
    assert_eq!(spec().history_capacity, 3);
    let defaults = CONFIG.replace("history_capacity: 3", "");
    let document = parse_and_validate(&defaults, limits()).unwrap();
    let OperatorViewSpec::TimeSeries(defaults) = &document.views()[0] else {
        panic!()
    };
    assert_eq!(defaults.history_capacity, 2048);
    for invalid in [
        CONFIG.replace("history_capacity: 3", "history_capacity: 0"),
        CONFIG.replace("history_capacity: 3", "history_capacity: 65537"),
        CONFIG.replace("index: 1", "index: 0"),
        CONFIG.replace("index: 1", "index: 65536"),
        CONFIG.replace("history_capacity: 3", "sample_period_seconds: nan"),
        CONFIG.replace("history_capacity: 3", "sample_period_seconds: 0.0"),
        CONFIG.replace("history_capacity: 3", "sample_period_seconds: -1.0"),
        CONFIG.replace("units: \"nm\"", "units: \"\""),
    ] {
        assert!(parse_and_validate(&invalid, limits()).is_err(), "{invalid}");
    }
}

#[test]
fn view_ingests_without_paint_requests_chart_observation_and_renders_all_content_modes() {
    let spec = spec();
    let mut view = ViewPanel::new(OperatorViewSpec::TimeSeries(spec.clone()));
    let snapshot = snapshot(frame(1, 100, 1000));
    view.update(&snapshot);
    assert_eq!(view.time_series().history.len(), 1);
    let mut intents = Vec::new();
    view.request_observations(&mut intents);
    assert!(
        matches!(&intents[0], crate::client::ClientIntent::RequestObservation { observation, kind: crate::client::ObservationKind::NdArray, .. } if observation.binding == crate::client::ViewBinding::Chart)
    );
    let ctx = egui::Context::default();
    for content in [
        PanelContent::Display,
        PanelContent::Settings,
        PanelContent::Combined,
    ] {
        let output = ctx.run_test_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1100., 900.),
                )),
                ..Default::default()
            },
            |ui| {
                view.show_content(
                    ui,
                    &snapshot,
                    ViewPanelOptions {
                        show_tooltips: true,
                        direct_engineering_access: false,
                        content,
                    },
                    &mut intents,
                );
            },
        );
        assert!(!output.shapes.is_empty());
        assert_eq!(view.time_series().history.len(), 1);
    }
    let mut saved = view.presentation().unwrap();
    let super::super::ViewPresentation::TimeSeries { display, .. } = &mut saved else {
        panic!()
    };
    display.selected_channels[1] = false;
    display.time_window_seconds = 2.;
    let encoded = serde_json::to_string(&saved).unwrap();
    let decoded = serde_json::from_str(&encoded).unwrap();
    assert!(view.restore_presentation(&decoded));
    assert_eq!(view.presentation().unwrap(), saved);
    let mut other = spec;
    other.expected_schema = "another/1".into();
    assert!(!ViewPanel::new(OperatorViewSpec::TimeSeries(other)).restore_presentation(&decoded));
}

#[test]
fn chart_source_combobox_switches_and_restores_the_configured_binding() {
    use egui_kittest::{Harness, kittest::Queryable as _};
    let spec = spec();
    let mut current = snapshot(frame(1, 1, 1));
    current.nodes.push(NodeSnapshot {
        identity: Some(NodeIdentity::new(ConnectionGeneration(1), 2)),
        name: "slopes".into(),
        media_name: "calibrated".into(),
        media_class: "Data/Source".into(),
        ..Default::default()
    });
    let panel = TimeSeriesPanel::new(&spec);
    let mut harness = Harness::builder()
        .with_size(egui::vec2(720., 360.))
        .build_ui_state(
            |ui, panel: &mut TimeSeriesPanel| panel.source_settings(ui, &spec, &current),
            panel,
        );
    for (option, expected) in [
        ("slopes · calibrated", Some("slopes")),
        ("measurement-owner (configured)", None),
    ] {
        harness
            .get_by_role_and_label(egui::Role::ComboBox, "Ndarray source")
            .click();
        harness.run_steps(3);
        harness.get_by_label(option).click();
        harness.run_steps(3);
        assert_eq!(
            harness
                .state()
                .presentation()
                .selected_source
                .as_ref()
                .map(|s| s.name.as_str()),
            expected
        );
    }
}

#[test]
fn open_charts_default_to_background_history_and_honor_saved_preferences() {
    use egui_kittest::{Harness, kittest::Queryable as _};

    for spec in [spec(), xy_spec()] {
        let mut view = ViewPanel::new(OperatorViewSpec::TimeSeries(spec.clone()));
        assert!(view.background_history_enabled());
        let mut legacy = serde_json::to_value(view.presentation().unwrap()).unwrap();
        legacy["display"]
            .as_object_mut()
            .unwrap()
            .remove("background_history");
        assert!(view.restore_presentation(&serde_json::from_value(legacy).unwrap()));
        assert!(!view.background_history_enabled());

        let mut harness = Harness::builder()
            .with_size(egui::vec2(700., 1000.))
            // This test targets the labelled history checkbox; other existing
            // channel/source editors do not yet expose accessible names.
            .with_accessibility_check(false)
            .build_ui_state(
                |ui, view: &mut ViewPanel| {
                    let mut intents = Vec::new();
                    view.show_content(
                        ui,
                        &ClientSnapshot::default(),
                        ViewPanelOptions {
                            show_tooltips: true,
                            direct_engineering_access: false,
                            content: PanelContent::Settings,
                        },
                        &mut intents,
                    );
                    assert!(intents.is_empty());
                },
                view,
            );
        harness.get_by_label("Keep history in background").click();
        harness.run_steps(2);
        assert!(harness.state().background_history_enabled());
        let encoded = serde_json::to_string(&harness.state().presentation().unwrap()).unwrap();
        let mut restored = ViewPanel::new(OperatorViewSpec::TimeSeries(spec));
        assert!(restored.restore_presentation(&serde_json::from_str(&encoded).unwrap()));
        assert!(restored.background_history_enabled());
        assert!(restored.time_series().history.is_empty());

        // The host can ingest an inactive opted-in chart without painting it.
        for sequence in 1..=5 {
            let current = snapshot(frame(sequence, sequence, sequence as i64 * 1_000_000));
            restored.update_time_series(&current);
            restored.update_time_series(&current);
        }
        assert_eq!(restored.time_series().history.len(), 3);
        harness.get_by_label("Keep history in background").click();
        harness.run_steps(2);
        assert!(!harness.state().background_history_enabled());
    }
}

#[test]
fn chart_copies_share_one_feed_but_collect_and_clear_history_per_view() {
    use crate::workspace::{
        default_workspace, panel_routing::ViewRole, release_undisplayed_observations,
        update_chart_histories,
    };
    use crate::{client::ClientIntent, view_panel::ViewPresentation};

    let mut views = [ViewPanel::new(OperatorViewSpec::TimeSeries(spec()))];
    let copy = views[0].add_view(ViewRole::Primary).unwrap();
    let mut presentation = views[0].presentation().unwrap();
    let ViewPresentation::TimeSeries { display, .. } = &mut presentation else {
        panic!()
    };
    display.background_history = false;
    assert!(views[0].restore_presentation(&presentation));
    let mut presentation = views[0].presentation().unwrap();
    let ViewPresentation::TimeSeries { display, .. } = &mut presentation else {
        panic!()
    };
    display.background_history = true;
    assert!(
        views[0]
            .chart_mut(1)
            .unwrap()
            .restore_presentation(&presentation)
    );
    let mut tiles = default_workspace(&views);
    let primary = crate::workspace::instance_tab(views[0].id(), 0);
    tiles.reveal(&copy);
    tiles.reveal(&primary);
    let lengths = |views: &[ViewPanel]| {
        [0, 1].map(|i| views[0].chart(i).unwrap().time_series().history.len())
    };
    let first = snapshot(frame(1, 10, 1_000_000));
    update_chart_histories(Some(&tiles), true, &mut views, &first);
    assert_eq!(lengths(&views), [1, 1]);
    let next = snapshot(frame(2, 11, 1_500_000));
    update_chart_histories(Some(&tiles), false, &mut views, &next);
    assert_eq!(lengths(&views), [1, 2]);

    let disconnected = ClientSnapshot {
        connection_status: ConnectionStatus::Disconnected,
        ..Default::default()
    };
    update_chart_histories(Some(&tiles), false, &mut views, &disconnected);
    assert_eq!(lengths(&views), [0, 0]);
    for index in [0, 1] {
        assert_eq!(
            views[0].chart(index).unwrap().measurement_status(),
            "Disconnected"
        );
    }
    update_chart_histories(Some(&tiles), true, &mut views, &first);
    update_chart_histories(Some(&tiles), false, &mut views, &next);

    let inactive = |tiles: &crate::workspace::tiles::TileWorkspace, views: &mut [ViewPanel]| {
        let mut intents = Vec::new();
        release_undisplayed_observations(
            |tab| tiles.admits(tab),
            &Default::default(),
            &next,
            views,
            &mut intents,
        );
        intents
    };
    assert!(matches!(inactive(&tiles, &mut views).as_slice(),
        [ClientIntent::RequestObservation { observation, .. }] if observation.view_id == "measurements"));
    assert_eq!(lengths(&views), [1, 2]);
    tiles.set_visible(primary, false);
    assert!(matches!(
        inactive(&tiles, &mut views).as_slice(),
        [ClientIntent::RequestObservation { .. }]
    ));
    assert_eq!(lengths(&views), [0, 2]);
    tiles.set_visible(copy, false);
    assert!(matches!(
        inactive(&tiles, &mut views).as_slice(),
        [ClientIntent::StopObservation { .. }]
    ));
    assert_eq!(lengths(&views), [0, 0]);
}

#[test]
fn inactive_chart_pause_retains_history_and_source_boundaries_while_hide_clears_it() {
    for spec in [spec(), xy_spec()] {
        let mut view = ViewPanel::new(OperatorViewSpec::TimeSeries(spec));
        view.update_time_series(&snapshot(frame(1, 10, 1_000_000)));
        let mut stopped = Vec::new();
        view.pause_observations(&mut stopped);
        assert!(matches!(
            stopped.as_slice(),
            [crate::client::ClientIntent::StopObservation { observation, kind: crate::client::ObservationKind::NdArray }]
                if observation.binding == crate::client::ViewBinding::Chart
        ));
        assert_eq!(view.time_series().history.len(), 1);
        view.update_sources(&snapshot(frame(2, 11, 1_500_000)));
        assert_eq!(view.time_series().history.len(), 1);
        view.update_time_series(&snapshot(frame(1, 10, 1_000_000)));
        assert_eq!(view.time_series().history.len(), 1);
        view.update_time_series(&snapshot(frame(2, 20, 2_000_000)));
        assert_eq!(view.time_series().history.len(), 2);

        view.pause_observations(&mut Vec::new());
        view.update_time_series(&snapshot(frame(3, 1, 500_000)));
        assert_eq!(view.time_series().history.len(), 1);
        assert_eq!(view.time_series().history[0].elapsed_seconds, 0.);
        view.hide(&mut Vec::new());
        assert!(view.time_series().history.is_empty());
    }
}

#[test]
fn paused_chart_retains_history_while_native_cache_refills_then_resumes() {
    for spec in [spec(), xy_spec()] {
        let mut view = ViewPanel::new(OperatorViewSpec::TimeSeries(spec));
        let original = snapshot(frame(1, 10, 1_000_000));
        view.update_time_series(&original);
        view.pause_observations(&mut Vec::new());
        let mut waiting = original.clone();
        waiting.ndarray_frames.clear();
        for _ in 0..2 {
            view.update_time_series(&waiting);
            let panel = view.time_series();
            assert_eq!(
                panel.history.len(),
                1,
                "waiting must retain the paused history"
            );
            assert_eq!(panel.status(), AWAITING_DATA);
        }
        // A snapshot of the old sample cannot establish fresh resumed data.
        view.update_time_series(&original);
        assert_eq!(view.time_series().status(), AWAITING_DATA);
        view.update_time_series(&snapshot(frame(2, 20, 3_000_000)));
        let panel = view.time_series();
        assert_eq!(panel.history.len(), 2);
        assert_eq!(panel.history.back().unwrap().elapsed_seconds, 0.002);
        assert_eq!(panel.status(), "Observed measurements");
        // The pause exception ends with the first new sample.
        view.update_time_series(&waiting);
        assert!(view.time_series().history.is_empty());
    }
}

#[test]
fn paused_chart_revalidates_source_connection_and_new_samples_before_retaining_history() {
    for spec in [spec(), xy_spec()] {
        for failure in 0..5 {
            let mut view = ViewPanel::new(OperatorViewSpec::TimeSeries(spec.clone()));
            view.update_time_series(&snapshot(frame(1, 10, 1_000_000)));
            view.pause_observations(&mut Vec::new());
            let mut invalid = snapshot(frame(2, 20, 2_000_000));
            match failure {
                0 => invalid.connection_status = ConnectionStatus::Disconnected,
                1 => {
                    invalid.nodes[0].identity = Some(NodeIdentity::new(ConnectionGeneration(2), 1));
                    invalid.ndarray_frames.clear();
                }
                2 => {
                    invalid.ndarray_frames.values_mut().next().unwrap().schema = "changed/1".into()
                }
                3 => {
                    invalid
                        .ndarray_frames
                        .values_mut()
                        .next()
                        .unwrap()
                        .header
                        .as_mut()
                        .unwrap()
                        .corrupted = true
                }
                4 => {
                    invalid
                        .ndarray_frames
                        .values_mut()
                        .next()
                        .unwrap()
                        .header
                        .as_mut()
                        .unwrap()
                        .timestamp_nanoseconds = None
                }
                _ => unreachable!(),
            }
            view.update_time_series(&invalid);
            let panel = view.time_series();
            assert!(panel.history.is_empty(), "failure {failure}");
            assert!(!panel.awaiting_resume);
            assert_eq!(
                panel.status(),
                if failure == 0 {
                    "Disconnected"
                } else if failure == 1 {
                    AWAITING_DATA
                } else {
                    DATA_UNAVAILABLE
                },
                "failure {failure}",
            );
        }
        let mut panel = TimeSeriesPanel::new(&spec);
        panel.update(&snapshot(frame(1, 10, 1_000_000)), &spec);
        panel.pause_observation();
        panel.clear_history();
        assert!(!panel.awaiting_resume);
        panel.pause_observation();
        panel.clear();
        assert!(!panel.awaiting_resume);
    }
}

#[test]
fn conflicting_duplicate_payload_is_unavailable_and_pause_still_validates_source_boundaries() {
    let spec = spec();
    let mut panel = TimeSeriesPanel::new(&spec);
    panel.update(&snapshot(frame(1, 100, 1000)), &spec);
    let mut conflict = frame(2, 100, 1000);
    conflict.bytes = Arc::new(SampleBytes::new(
        [2f32, 0.5].into_iter().flat_map(f32::to_le_bytes).collect(),
    ));
    panel.update(&snapshot(conflict), &spec);
    assert!(panel.history.is_empty());
    assert!(panel.error.as_ref().unwrap().contains("inconsistent"));
    panel.update(&snapshot(frame(3, 101, 2000)), &spec);
    panel.paused = true;
    panel.update(&snapshot(frame(4, 102, 3000)), &spec);
    assert_eq!(panel.history.len(), 1);
    panel.paused = false;
    panel.update(&snapshot(frame(5, 103, 4000)), &spec);
    assert_eq!(panel.history.len(), 2);
    assert!((panel.history[1].elapsed_seconds - 0.000002).abs() < 1e-15);
    panel.paused = true;
    panel.update(&ClientSnapshot::default(), &spec);
    assert!(panel.history.is_empty());
}

#[test]
fn maintained_example_is_an_admitted_generic_view_and_restoration_is_bounded() {
    let document = parse_and_validate(
        include_str!("../../../../../config/time-series.example.yaml"),
        limits(),
    )
    .unwrap();
    assert!(matches!(
        &document.views()[0],
        OperatorViewSpec::TimeSeries(_)
    ));
    let spec = spec();
    let mut panel = TimeSeriesPanel::new(&spec);
    let before = panel.presentation();
    for window in [f64::NAN, f64::INFINITY, 0., -1., 86401.] {
        let mut saved = before.clone();
        saved.time_window_seconds = window;
        assert!(!panel.restore(&saved, &spec));
        assert_eq!(panel.presentation(), before);
    }
    let mut saved = before.clone();
    saved.selected_channels.clear();
    assert!(!panel.restore(&saved, &spec));
}

#[test]
fn standard_plot_bounds_follow_the_trailing_window_and_reset_after_disconnect() {
    let mut spec = spec();
    spec.history_capacity = 16;
    let mut view = ViewPanel::new(OperatorViewSpec::TimeSeries(spec.clone()));
    let details = view.details();
    let panel = view.time_series_mut();
    panel.presentation.time_window_seconds = 2.;
    let context = egui::Context::default();
    let panel_id = egui::Id::unique("series-bound-test");
    let render = |panel: &mut TimeSeriesPanel| {
        context.run_test_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1100., 900.),
                )),
                ..Default::default()
            },
            |ui| {
                panel.show(
                    ui,
                    &spec,
                    &ClientSnapshot::default(),
                    &details,
                    PanelContent::Display,
                    panel_id,
                );
            },
        );
        egui_plot::PlotMemory::load(&context, panel_id.with("measurement-series")).unwrap()
    };
    panel.update(&snapshot(frame(1, 100, 0)), &spec);
    panel.update(&snapshot(frame(2, 101, 1_000_000_000)), &spec);
    assert!(render(panel).bounds().max()[0] < 2.);
    panel.update(&snapshot(frame(3, 102, 11_000_000_000)), &spec);
    let memory = render(panel);
    assert!(memory.auto_bounds.x);
    assert!(memory.bounds().min()[0] > 8., "{:?}", memory.bounds());
    assert!(memory.bounds().max()[0] >= 11.);
    panel.update(&ClientSnapshot::default(), &spec);
    panel.update(&snapshot(frame(4, 200, 30_000_000_000)), &spec);
    assert!(render(panel).bounds().max()[0] < 1.);
}

fn interaction_fixture() -> (TimeSeriesView, TimeSeriesPanel, PanelDetails) {
    let spec = spec();
    let view = ViewPanel::new(OperatorViewSpec::TimeSeries(spec.clone()));
    let details = view.details();
    let mut panel = TimeSeriesPanel::new(&spec);
    for (index, values) in [[2., 8.], [4., 6.], [7., 3.]].into_iter().enumerate() {
        panel.history.push_back(Measurement {
            provenance: Default::default(),
            sequence: index as u64,
            gap: false,
            timestamp_ns: index as i64 * 1_000_000_000,
            elapsed_seconds: index as f64,
            values: values.to_vec(),
        });
    }
    (spec, panel, details)
}

fn interaction_frame(
    context: &egui::Context,
    panel: &mut TimeSeriesPanel,
    spec: &TimeSeriesView,
    details: &PanelDetails,
    panel_id: egui::Id,
    events: Vec<egui::Event>,
) -> egui::FullOutput {
    context.run_test_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(900., 600.),
            )),
            events,
            ..Default::default()
        },
        |ui| {
            panel.show(
                ui,
                spec,
                &ClientSnapshot::default(),
                details,
                PanelContent::Display,
                panel_id,
            )
        },
    )
}

#[test]
fn missing_measurement_source_uses_one_canvas_message() {
    let (spec, mut panel, details) = interaction_fixture();
    let context = egui::Context::default();
    let id = egui::Id::unique("missing-measurement-source");
    panel.update(&snapshot(frame(1, 1, 200)), &spec);
    assert!(panel.source.is_some());
    assert!(panel.expire_history(panel.deadline().unwrap()));
    let stale = interaction_frame(&context, &mut panel, &spec, &details, id, vec![]);
    assert!(stale.shapes.iter().any(|s| matches!(&s.shape, egui::Shape::Text(t)
        if t.galley.text() == DATA_STALE && t.galley.job.sections[0].format.color == context.global_style().visuals.warn_fg_color)));
    let mut snapshot = ClientSnapshot::default();
    for (connection, expected) in [
        (ConnectionStatus::Disconnected, "Disconnected"),
        (ConnectionStatus::Connected, DATA_UNAVAILABLE),
    ] {
        snapshot.connection_status = connection;
        panel.update(&snapshot, &spec);
        let output = interaction_frame(&context, &mut panel, &spec, &details, id, vec![]);
        let labels = output.shapes.iter().filter_map(|s| match &s.shape {
            egui::Shape::Text(t) => Some(t.galley.text()),
            _ => None,
        });
        assert_eq!(labels.collect::<Vec<_>>(), [expected]);
        let settings = context.run_test_ui(Default::default(), |ui| {
            panel.show(ui, &spec, &snapshot, &details, PanelContent::Settings, id);
        });
        assert!(
            !settings
                .shapes
                .iter()
                .any(|s| matches!(&s.shape, egui::Shape::Text(t)
            if t.galley.text().contains("unavailable") || t.galley.text() == "Observed span"))
        );
    }
}

#[test]
fn chart_without_a_sample_shows_only_the_shared_empty_state() {
    let (spec, mut panel, details) = interaction_fixture();
    panel.clear_history();
    panel.error = Some("Source channel description changed".into());
    let context = egui::Context::default();
    let id = egui::Id::unique("chart-empty-state");
    let output = interaction_frame(&context, &mut panel, &spec, &details, id, vec![]);
    let labels: Vec<_> = output
        .shapes
        .iter()
        .filter_map(|shape| match &shape.shape {
            egui::Shape::Text(text) => Some(text.galley.text()),
            _ => None,
        })
        .collect();
    assert_eq!(labels, [DATA_UNAVAILABLE]);
    assert!(egui_plot::PlotMemory::load(&context, id.with("measurement-series")).is_none());
}

#[test]
fn ordinary_wheel_zooms_about_the_pointer_without_panning() {
    for unit in [egui::MouseWheelUnit::Point, egui::MouseWheelUnit::Line] {
        for direction in [-1., 1.] {
            let (spec, mut panel, details) = interaction_fixture();
            let context = egui::Context::default();
            let id = egui::Id::unique(("wheel-series", format!("{unit:?}"), direction as i32));
            for _ in 0..3 {
                interaction_frame(&context, &mut panel, &spec, &details, id, vec![]);
            }
            let memory =
                egui_plot::PlotMemory::load(&context, id.with("measurement-series")).unwrap();
            let transform = memory.transform();
            let pointer = transform.frame().lerp_inside(egui::vec2(0.3, 0.7));
            let anchor = transform.value_from_position(pointer);
            let before = *memory.bounds();
            interaction_frame(
                &context,
                &mut panel,
                &spec,
                &details,
                id,
                vec![
                    egui::Event::PointerMoved(pointer),
                    egui::Event::MouseWheel {
                        source: egui::MouseWheelSource::Wheel,
                        unit,
                        phase: egui::TouchPhase::Move,
                        delta: egui::vec2(0., direction * 20.),
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
            );
            let after =
                egui_plot::PlotMemory::load(&context, id.with("measurement-series")).unwrap();
            for axis in 0..2 {
                let before_span = before.max()[axis] - before.min()[axis];
                let after_span = after.bounds().max()[axis] - after.bounds().min()[axis];
                assert!(if direction > 0. {
                    after_span < before_span
                } else {
                    after_span > before_span
                });
            }
            let after_anchor = after.transform().position_from_point(&anchor);
            assert!(
                after_anchor.distance(pointer) < 0.01,
                "{after_anchor:?} != {pointer:?}"
            );
            assert!(!after.auto_bounds.any());
        }
    }
}

#[test]
fn hover_links_time_and_xy_plots_only_for_a_matching_connection_and_visible_sample() {
    let (spec, mut trace, details) = interaction_fixture();
    let (_, mut xy, xy_details) = interaction_fixture();
    let context = egui::Context::default();
    let id = egui::Id::unique("linked-waveform");
    trace.presentation.link_cursor = true;
    trace.source = Some(frame(1, 1, 0).source);
    for _ in 0..3 {
        interaction_frame(&context, &mut trace, &spec, &details, id, vec![]);
    }
    let memory = egui_plot::PlotMemory::load(&context, id.with("measurement-series")).unwrap();
    let pointer = memory
        .transform()
        .position_from_point(&egui_plot::PlotPoint::new(0.8, 7.8));
    interaction_frame(
        &context,
        &mut trace,
        &spec,
        &details,
        id,
        vec![egui::Event::PointerMoved(pointer)],
    );
    let id = egui::Id::unique("linked-xy");
    xy.presentation.link_cursor = true;
    let draw = |xy: &mut TimeSeriesPanel| {
        interaction_frame(
            &context,
            xy,
            &xy_spec(),
            &xy_details,
            id,
            vec![egui::Event::PointerGone],
        )
    };
    draw(&mut xy);
    assert!(xy.cursor().is_none());
    xy.source = trace.source;
    draw(&mut xy);
    assert_eq!(xy.cursor().unwrap().values, [4., 6.]);
    xy.presentation.time_window_seconds = 0.5;
    draw(&mut xy);
    assert!(xy.cursor().is_none());
}

#[test]
fn waveform_cursor_reports_nearest_real_time_and_all_enabled_channels() {
    let (spec, mut panel, details) = interaction_fixture();
    let context = egui::Context::default();
    context.global_style_mut(|style| {
        style.interaction.tooltip_delay = 0.;
        style.animation_time = 0.;
    });
    let id = egui::Id::unique("waveform-cursor");
    for _ in 0..3 {
        interaction_frame(&context, &mut panel, &spec, &details, id, vec![]);
    }
    let memory = egui_plot::PlotMemory::load(&context, id.with("measurement-series")).unwrap();
    let pointer = memory
        .transform()
        .position_from_point(&egui_plot::PlotPoint::new(0.8, 7.8));
    let mut output = interaction_frame(
        &context,
        &mut panel,
        &spec,
        &details,
        id,
        vec![egui::Event::PointerMoved(pointer)],
    );
    for _ in 0..3 {
        output = interaction_frame(&context, &mut panel, &spec, &details, id, vec![]);
    }
    fn text(shape: &egui::Shape) -> String {
        match shape {
            egui::Shape::Text(text) => text.galley.text().to_owned(),
            egui::Shape::Vec(shapes) => shapes.iter().map(text).collect::<Vec<_>>().join("\n"),
            _ => String::new(),
        }
    }
    let labels = output
        .shapes
        .iter()
        .map(|shape| text(&shape.shape))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(labels.contains("Elapsed time (s): 1.000000"), "{labels}");
    assert!(labels.contains("Input: 4.000000 nm"), "{labels}");
    assert!(labels.contains("Output: 6.000000 nm"), "{labels}");
    fn marker(shape: &egui::Shape, position: egui::Pos2) -> bool {
        match shape {
            egui::Shape::Circle(circle) => {
                circle.radius == 4. && circle.center.distance(position) < 0.01
            }
            egui::Shape::Vec(shapes) => shapes.iter().any(|shape| marker(shape, position)),
            _ => false,
        }
    }
    let memory = egui_plot::PlotMemory::load(&context, id.with("measurement-series")).unwrap();
    for y in [4., 6.] {
        let position = memory
            .transform()
            .position_from_point(&egui_plot::PlotPoint::new(1., y));
        assert!(
            output
                .shapes
                .iter()
                .any(|shape| marker(&shape.shape, position)),
            "missing real-sample marker at {position:?}"
        );
    }
    let mut memory = memory;
    memory.hidden_items.insert(egui_plot::ItemId::new(1usize));
    memory.store(&context, id.with("measurement-series"));
    let output = interaction_frame(&context, &mut panel, &spec, &details, id, vec![]);
    let labels = output
        .shapes
        .iter()
        .map(|shape| text(&shape.shape))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(labels.contains("Input: 4.000000 nm"), "{labels}");
    assert!(!labels.contains("Output: 6.000000 nm"), "{labels}");
}

fn alternate_snapshot(revision: u64, rank: u32) -> ClientSnapshot {
    let mut frame = frame(revision, 100 + revision, revision as i64 * 1_000_000_000);
    frame.schema = "owner-raw-vector/1".into();
    frame.native_rank = rank;
    frame.source = NodeIdentity::new(ConnectionGeneration(1), 2);
    let mut snapshot = snapshot(frame);
    snapshot.nodes[0].name = "raw-owner".into();
    snapshot.nodes[0].media_name = "raw elements".into();
    snapshot
}

#[test]
fn exploratory_rank_one_and_two_inputs_use_raw_values_and_pts_not_configured_model_period() {
    for rank in [1, 2] {
        let mut spec = spec();
        spec.sample_period_seconds = Some(0.002);
        let mut panel = TimeSeriesPanel::new(&spec);
        let first = alternate_snapshot(1, rank);
        let criteria = SourceMatchCriteria::from_node(&first.nodes[0]);
        panel.select_source(Some(criteria), &spec, &first);
        assert!(panel.error.is_none(), "{:?}", panel.error);
        assert_eq!(panel.history[0].values, [1.25]);
        assert_eq!(panel.units(&spec), "raw value");
        panel.update(&alternate_snapshot(2, rank), &spec);
        assert_eq!(panel.history[1].elapsed_seconds, 1.);
        assert!(panel.input_contract.is_some());
        panel.select_source(None, &spec, &snapshot(frame(3, 100, 0)));
        panel.update(&snapshot(frame(4, 101, 1_000_000_000)), &spec);
        assert_eq!(panel.history[1].elapsed_seconds, 0.002);
        assert_eq!(panel.history[1].values, [1.25, 0.5]);
        assert_eq!(panel.units(&spec), "nm");
    }
}

#[test]
fn exploratory_input_contract_rejects_schema_format_layout_rank_and_shape_changes_until_reset() {
    for change in 0..5 {
        let spec = spec();
        let mut panel = TimeSeriesPanel::new(&spec);
        let first = alternate_snapshot(1, 2);
        panel.select_source(
            Some(SourceMatchCriteria::from_node(&first.nodes[0])),
            &spec,
            &first,
        );
        let mut changed = alternate_snapshot(2, 2);
        let frame = changed.ndarray_frames.values_mut().next().unwrap();
        match change {
            0 => frame.schema = "changed/2".into(),
            1 => frame.element_type = NdArrayElementType::I32Le,
            2 => frame.layout = NdArrayLayout::ColumnMajor,
            3 => frame.native_rank = 1,
            4 => {
                frame.rows = 2;
                frame.columns = 1;
            }
            _ => unreachable!(),
        }
        panel.update(&changed, &spec);
        assert!(panel.history.is_empty());
        assert!(panel.input_changed);
        assert!(panel.error.as_ref().unwrap().contains("reload source"));
        // Returning to the previous contract does not silently resume.
        panel.update(&alternate_snapshot(3, 2), &spec);
        assert!(panel.history.is_empty());
        panel.reset_input();
        panel.update(&changed, &spec);
        assert_eq!(panel.history.len(), 1);
        assert!(panel.error.is_none(), "{:?}", panel.error);
    }
}

#[test]
fn exploratory_replacement_ambiguity_disconnect_and_restore_are_fenced() {
    let spec = spec();
    let mut panel = TimeSeriesPanel::new(&spec);
    let first = alternate_snapshot(1, 1);
    let criteria = SourceMatchCriteria::from_node(&first.nodes[0]);
    panel.select_source(Some(criteria.clone()), &spec, &first);
    let saved = panel.presentation();
    let mut duplicate = first.clone();
    let mut node = first.nodes[0].clone();
    node.identity = Some(NodeIdentity::new(ConnectionGeneration(1), 3));
    duplicate.nodes.push(node);
    panel.update(&duplicate, &spec);
    assert!(panel.source.is_none());
    assert!(panel.history.is_empty());
    assert!(panel.input_contract.is_none());
    panel.update(&first, &spec);
    assert_eq!(panel.history.len(), 1);
    panel.update(&ClientSnapshot::default(), &spec);
    assert!(panel.history.is_empty());
    let mut replacement = alternate_snapshot(1, 2);
    let mut frame = replacement.ndarray_frames.pop_first().unwrap().1;
    frame.source = NodeIdentity::new(ConnectionGeneration(2), 8);
    frame.schema = "owner-new-schema/2".into();
    replacement.nodes[0].identity = Some(frame.source);
    replacement.ndarray_frames.insert(frame.source, frame);
    panel.update(&replacement, &spec);
    assert_eq!(panel.history.len(), 1);
    assert!(panel.error.is_none());
    let mut restored = TimeSeriesPanel::new(&spec);
    assert!(restored.restore(&saved, &spec));
    assert!(restored.source.is_none());
    assert!(restored.input_contract.is_none());
    restored.update(&replacement, &spec);
    assert_eq!(restored.presentation.selected_source, Some(criteria));
    assert_eq!(restored.history.len(), 1);
    assert!(restored.error.is_none());
}

#[test]
fn restored_channel_overrides_are_bounded_and_do_not_preserve_latched_contracts() {
    let spec = spec();
    let mut panel = TimeSeriesPanel::new(&spec);
    let mut saved = panel.presentation();
    for channels in [
        vec![],
        vec![spec.channels[0].clone(); 65],
        vec![spec.channels[0].clone(); 2],
        vec![TimeSeriesChannel {
            index: 65536,
            title: "invalid".into(),
        }],
    ] {
        saved.channels = Some(channels);
        saved.selected_channels = vec![true; saved.channels.as_ref().unwrap().len()];
        assert!(!panel.restore(&saved, &spec));
    }
    saved.channels = Some(vec![TimeSeriesChannel {
        index: 1,
        title: "Selected scalar".into(),
    }]);
    saved.selected_channels = vec![true];
    assert!(panel.restore(&saved, &spec));
    panel.update(&snapshot(frame(1, 1, 0)), &spec);
    assert_eq!(panel.history[0].values, [0.5]);
    saved.channels = Some(vec![TimeSeriesChannel {
        index: 2,
        title: "Absent scalar".into(),
    }]);
    assert!(panel.restore(&saved, &spec));
    panel.update(&snapshot(frame(2, 2, 1)), &spec);
    assert!(panel.history.is_empty());
    assert!(panel.error.as_ref().unwrap().contains("absent"));
}

#[test]
fn source_override_requests_only_the_selected_read_only_observation_and_config_changes_reject_restore()
 {
    let spec = spec();
    let snapshot = alternate_snapshot(1, 1);
    let mut view = ViewPanel::new(OperatorViewSpec::TimeSeries(spec.clone()));
    view.time_series_mut().select_source(
        Some(SourceMatchCriteria::from_node(&snapshot.nodes[0])),
        &spec,
        &snapshot,
    );
    let mut intents = Vec::new();
    view.request_observations(&mut intents);
    assert!(
        matches!(&intents[..], [crate::client::ClientIntent::RequestObservation { source, kind: crate::client::ObservationKind::NdArray, .. }] if Some(*source) == snapshot.nodes[0].identity)
    );
    let saved = view.presentation().unwrap();
    let encoded = serde_json::to_string(&saved).unwrap();
    let saved = serde_json::from_str(&encoded).unwrap();
    let mut restored = ViewPanel::new(OperatorViewSpec::TimeSeries(spec.clone()));
    assert!(restored.restore_presentation(&saved));
    restored.update(&snapshot);
    assert_eq!(restored.time_series().history[0].values, [1.25]);
    let mut changed = spec.clone();
    changed.expected_schema = "changed-contract/2".into();
    assert!(!ViewPanel::new(OperatorViewSpec::TimeSeries(changed)).restore_presentation(&saved));
    let legacy: TimeSeriesPresentation =
        serde_json::from_str(r#"{"selected_channels":[true,true],"time_window_seconds":10.0}"#)
            .unwrap();
    assert_eq!(legacy.persistence, 30);
    assert!(TimeSeriesPanel::new(&spec).restore(&legacy, &spec));
}

#[test]
fn plot_keeps_drag_pan_pinch_zoom_and_double_click_reset() {
    let (spec, mut panel, details) = interaction_fixture();
    let context = egui::Context::default();
    let id = egui::Id::unique("retained-plot-navigation");
    for _ in 0..3 {
        interaction_frame(&context, &mut panel, &spec, &details, id, vec![]);
    }
    let memory = || egui_plot::PlotMemory::load(&context, id.with("measurement-series")).unwrap();
    let before = memory();
    let pointer = before.transform().frame().center();
    let button = |position, pressed| egui::Event::PointerButton {
        pos: position,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    interaction_frame(
        &context,
        &mut panel,
        &spec,
        &details,
        id,
        vec![egui::Event::PointerMoved(pointer), button(pointer, true)],
    );
    let moved = pointer + egui::vec2(45., 25.);
    interaction_frame(
        &context,
        &mut panel,
        &spec,
        &details,
        id,
        vec![egui::Event::PointerMoved(moved)],
    );
    interaction_frame(
        &context,
        &mut panel,
        &spec,
        &details,
        id,
        vec![button(moved, false)],
    );
    let panned = memory();
    assert!(panned.bounds().min()[0] < before.bounds().min()[0]);
    for axis in 0..2 {
        let span = |bounds: &egui_plot::PlotBounds| bounds.max()[axis] - bounds.min()[axis];
        assert!((span(panned.bounds()) - span(before.bounds())).abs() < 1e-8);
    }
    interaction_frame(
        &context,
        &mut panel,
        &spec,
        &details,
        id,
        vec![egui::Event::Zoom(1.5)],
    );
    assert!(memory().bounds().width() < panned.bounds().width());
    for _ in 0..2 {
        interaction_frame(
            &context,
            &mut panel,
            &spec,
            &details,
            id,
            vec![button(moved, true), button(moved, false)],
        );
    }
    assert!(memory().auto_bounds.all());
}

#[test]
fn wheel_over_plot_consumes_nested_scroll_and_wheel_outside_still_scrolls() {
    let (spec, mut panel, details) = interaction_fixture();
    let context = egui::Context::default();
    let id = egui::Id::unique("nested-plot-scroll");
    let mut render = |events| {
        let mut offset = egui::Vec2::ZERO;
        context.run_test_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(900., 600.),
                )),
                events,
                ..Default::default()
            },
            |ui| {
                let output = egui::ScrollArea::vertical()
                    .id_salt("outer")
                    .show(ui, |ui| {
                        ui.add_space(50.);
                        panel.show(
                            ui,
                            &spec,
                            &ClientSnapshot::default(),
                            &details,
                            PanelContent::Display,
                            id,
                        );
                        ui.add_space(1000.);
                    });
                offset = output.state.clamped_offset();
            },
        );
        offset
    };
    for _ in 0..3 {
        render(vec![]);
    }
    let memory = egui_plot::PlotMemory::load(&context, id.with("measurement-series")).unwrap();
    let pointer = memory.transform().frame().center();
    let wheel = || egui::Event::MouseWheel {
        source: egui::MouseWheelSource::Wheel,
        unit: egui::MouseWheelUnit::Point,
        phase: egui::TouchPhase::Move,
        delta: egui::vec2(0., -40.),
        modifiers: egui::Modifiers::NONE,
    };
    assert_eq!(
        render(vec![egui::Event::PointerMoved(pointer), wheel()]).y,
        0.
    );
    for _ in 0..40 {
        assert_eq!(render(vec![]).y, 0.);
    }
    assert!(
        render(vec![
            egui::Event::PointerMoved(egui::pos2(100., 25.)),
            wheel()
        ])
        .y > 0.
    );
}

#[test]
fn source_and_channel_settings_fit_narrow_panes() {
    for width in [240., 320., 600.] {
        let spec = spec();
        let mut panel = TimeSeriesPanel::new(&spec);
        let snapshot = alternate_snapshot(1, 1);
        panel.select_source(
            Some(SourceMatchCriteria::from_node(&snapshot.nodes[0])),
            &spec,
            &snapshot,
        );
        let context = egui::Context::default();
        for _ in 0..3 {
            context.run_test_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(width, 600.),
                    )),
                    ..Default::default()
                },
                |ui| {
                    let available = ui.available_width();
                    panel.source_settings(ui, &spec, &snapshot);
                    panel.channel_settings(ui, &spec);
                    assert!(
                        ui.min_rect().width() <= available + 1.,
                        "settings expanded from {available} to {}",
                        ui.min_rect().width()
                    );
                },
            );
        }
    }
}

fn xy_spec() -> TimeSeriesView {
    let config = CONFIG.replace("history_capacity: 3", "history_capacity: 3\n  xy_axes: { x_index: 0, y_index: 1, x_axis_title: 'Mean X slope', y_axis_title: 'Mean Y slope', x_units: 'pixel', y_units: 'pixel', equal_axes: true }");
    let document = parse_and_validate(&config, limits()).unwrap();
    let OperatorViewSpec::TimeSeries(spec) = document.views()[0].clone() else {
        panic!()
    };
    spec
}

#[test]
fn chart_help_matches_the_displayed_chart_and_range_mode() {
    let mut fixed = xy_spec();
    let axes = fixed.xy_axes.as_mut().unwrap();
    axes.x_range = Some([-1.0, 1.0]);
    axes.y_range = Some([-1.0, 1.0]);
    let indicator = parse_and_validate(INDICATOR_CONFIG, limits()).unwrap();
    let cases = [
        (
            OperatorViewSpec::TimeSeries(spec()),
            "nearest sample in time",
            "near a point",
        ),
        (
            OperatorViewSpec::TimeSeries(spectrum_spec()),
            "Zero maximum follows Nyquist",
            "nearest sample in time",
        ),
        (
            OperatorViewSpec::TimeSeries(xy_spec()),
            "Hover near a point",
            "Turn on Autoscale",
        ),
        (
            OperatorViewSpec::TimeSeries(fixed),
            "Turn on Autoscale",
            "Drag to pan",
        ),
        (
            indicator.views()[0].clone(),
            "current state published by the source",
            "zoom",
        ),
    ];
    for (configured, expected, misleading) in cases {
        let view = ViewPanel::new(configured);
        let ctx = egui::Context::default();
        let output = ctx.run_test_ui(Default::default(), |ui| view.show_help(ui));
        let rendered = output
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::Shape::Text(text) => Some(text.galley.text()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join(" ");
        assert!(rendered.contains(expected), "{rendered}");
        assert!(!rendered.contains(misleading), "{rendered}");
    }
}

#[test]
fn runtime_charts_restore_sources_and_independent_history_preferences_without_frames() {
    use crate::workspace::{WorkspaceState, default_workspace, restore_workspace};
    let mut live = snapshot(frame(1, 1, 1));
    let (source, _) = ChartSource::choices(&live).pop().unwrap();
    let mut views = vec![source.create(ChartKind::Time, &live, |_| false).unwrap()];
    let mut xy = source
        .create(ChartKind::Xy, &live, |id| {
            views.iter().any(|view| view.id() == id)
        })
        .unwrap();
    assert_ne!(views[0].id(), xy.id());
    assert!(
        views[0]
            .chart_settings()
            .unwrap()
            .set_persistence(70)
            .is_err()
    );
    assert!(xy.chart_settings().unwrap().set_persistence(101).is_err());
    xy.chart_settings().unwrap().set_persistence(85).unwrap();
    for (i, t) in [(2, 100_000_001), (3, 2_000_000_001)] {
        live = snapshot(frame(i, i, t));
        xy.update(&live);
    }
    let plot = xy.measurement_plot().unwrap();
    assert_eq!(plot.points().len(), 3);
    assert_eq!(plot.trail_bands()[0].strength, 0.85);
    xy.chart_settings().unwrap().set_persistence(0).unwrap();
    assert_eq!(xy.measurement_plot().unwrap().trail_bands()[0].strength, 0.);
    xy.chart_settings().unwrap().set_persistence(100).unwrap();
    let bands = xy.measurement_plot().unwrap().trail_bands();
    assert_eq!(bands.len(), 1);
    assert_eq!(bands[0].samples, 0..=2);
    assert_eq!(bands[0].strength, 1.);
    views.push(xy);
    let tiles = default_workspace(&views);
    let saved = WorkspaceState::capture(
        &views,
        &tiles,
        Duration::from_millis(50),
        true,
        &Default::default(),
    );
    let encoded = serde_json::to_string(&saved).unwrap();
    let saved = serde_json::from_str(&encoded).unwrap();
    let mut restored = vec![];
    restore_workspace(&mut restored, &mut Default::default(), Some(&saved));
    assert_eq!(restored.len(), 2);
    for chart in &mut restored {
        assert!(chart.measurement_plot().is_none());
        let original = views.iter().find(|v| v.id() == chart.id()).unwrap();
        assert_eq!(
            original.time_series().presentation,
            chart.time_series().presentation
        );
        chart.update(&live);
        assert_eq!(chart.measurement_plot().unwrap().points().len(), 1);
    }
}

#[test]
fn runtime_picker_rejects_replaced_and_ambiguous_sources_and_invalid_settings() {
    let mut live = snapshot(frame(1, 1, 1));
    let (source, _) = ChartSource::choices(&live).pop().unwrap();
    let mut view = source.create(ChartKind::Xy, &live, |_| false).unwrap();
    let id = view.id().to_owned();
    let mut display = view.time_series().presentation.clone();
    assert!(ViewPanel::restore_runtime_chart("runtime-chart-0", &display).is_none());
    display.persistence = 101;
    assert!(ViewPanel::restore_runtime_chart(&id, &display).is_none());
    live.nodes.push(live.nodes[0].clone());
    live.nodes[1].identity = Some(NodeIdentity::new(ConnectionGeneration(2), 1));
    assert!(source.create(ChartKind::Xy, &live, |_| false).is_err());
    live.nodes.remove(0);
    assert!(source.create(ChartKind::Time, &live, |_| false).is_err());
    live.nodes[0].media_name = "changed".into();
    view.chart_settings()
        .unwrap()
        .select_source(Some(&live.nodes[0]), &live);
    assert!(view.title().ends_with("changed"));
    live.connection_status = ConnectionStatus::Disconnected;
    assert!(ChartSource::choices(&live).is_empty());
    assert!(source.create(ChartKind::Time, &live, |_| false).is_err());
}

#[test]
fn xy_fade_follows_elapsed_time_across_irregular_samples_and_window_changes() {
    let history = |times: &[f64]| {
        times
            .iter()
            .enumerate()
            .map(|(index, &elapsed_seconds)| Measurement {
                provenance: Default::default(),
                sequence: index as u64,
                gap: false,
                timestamp_ns: 0,
                elapsed_seconds,
                values: vec![],
            })
            .collect::<VecDeque<_>>()
    };
    let trail_bands =
        |samples: &VecDeque<_>, start| trail_bands(samples, start, default_persistence());
    assert!(trail_bands(&history(&[]), 0.).is_empty());
    assert!(trail_bands(&history(&[1.]), 1.).is_empty());
    let sparse = trail_bands(&history(&[0., 9., 10.]), 0.);
    let dense = trail_bands(&history(&[0., 0.5, 1., 1.5, 9., 10.]), 0.);
    assert_eq!(dense.len(), 3);
    assert_eq!(dense[0].samples, 0..=3);
    assert_eq!(dense[1].samples, 3..=4);
    assert_eq!(dense[1].strength, sparse[0].strength);
    assert!(dense[0].strength >= 0.30);
    assert!(dense[0].strength < dense[1].strength && dense[1].strength < 1.);
    assert_eq!(dense[2].strength, 1.);
    let clipped = trail_bands(&history(&[0., 9., 10.]), 9.);
    assert_eq!(clipped.len(), 1);
    assert_eq!(clipped[0].samples, 0..=1);
    assert_eq!(clipped[0].strength, 1.);
    assert_eq!(trail_bands(&history(&[1., 1.]), 1.)[0].strength, 1.);
}

#[test]
fn xy_chart_pairs_owned_values_and_uses_bounded_trail_and_latest_marker() {
    let spec = xy_spec();
    let view = ViewPanel::new(OperatorViewSpec::TimeSeries(spec.clone()));
    let mut panel = TimeSeriesPanel::new(&spec);
    for index in 0..5 {
        let mut next = frame(index + 1, index, index as i64 * 1_000_000_000);
        next.bytes = Arc::new(SampleBytes::new(
            [index as f32, -(index as f32)]
                .into_iter()
                .flat_map(f32::to_le_bytes)
                .collect(),
        ));
        panel.update(&snapshot(next), &spec);
    }
    assert_eq!(panel.history.len(), 3);
    assert_eq!(panel.history.back().unwrap().values, [4., -4.]);
    let context = egui::Context::default();
    let id = egui::Id::unique("xy-pairs");
    let output = interaction_frame(&context, &mut panel, &spec, &view.details(), id, vec![]);
    let memory = egui_plot::PlotMemory::load(&context, id.with("measurement-xy")).unwrap();
    let latest = memory
        .transform()
        .position_from_point(&egui_plot::PlotPoint::new(4., -4.));
    let at = |x: f64| {
        memory
            .transform()
            .position_from_point(&egui_plot::PlotPoint::new(x, -x))
    };
    let segment = |from, to| {
        output
            .shapes
            .iter()
            .enumerate()
            .find_map(|(i, shape)| {
                let egui::Shape::Path(path) = &shape.shape else {
                    return None;
                };
                let egui::epaint::ColorMode::Solid(color) = path.stroke.color else {
                    return None;
                };
                (path.points == [from, to]).then_some((i, color))
            })
            .expect("continuous time-coloured segment")
    };
    let (old, faded) = segment(at(2.), at(3.));
    let (trajectory, bright) = segment(at(3.), latest);
    assert!(old < trajectory);
    // Mid-window samples should remain visible without saturating at crossings.
    assert!((100..=150).contains(&faded.a()));
    assert!(faded.b() > 40 && faded.b() < faded.a());
    assert_eq!(bright, channel_color(1));
    let marker = output.shapes.iter().position(|shape| {
        matches!(&shape.shape, egui::Shape::Circle(circle) if circle.center == latest && circle.radius >= 4.)
    }).expect("latest sample marker");
    assert!(
        trajectory < marker,
        "the trajectory must paint behind the marker"
    );
    assert!(memory.bounds().min()[0] < 2. && memory.bounds().max()[0] > 4.);
    assert!(memory.bounds().min()[1] < -4. && memory.bounds().max()[1] > -2.);
    let saved = panel.presentation();
    assert!(panel.restore(
        &serde_json::from_str(&serde_json::to_string(&saved).unwrap()).unwrap(),
        &spec
    ));
    assert!(panel.history.is_empty());
}

#[test]
fn xy_source_override_uses_raw_pair_and_restores_configured_units_and_period() {
    let mut spec = xy_spec();
    spec.sample_period_seconds = Some(0.002);
    let configured_axes = spec.xy_axes.as_mut().unwrap();
    configured_axes.x_range = Some([-1.0, 1.0]);
    configured_axes.y_range = Some([-1.0, 1.0]);
    let mut panel = TimeSeriesPanel::new(&spec);
    let snapshot = snapshot(frame(1, 0, 0));
    let criteria = SourceMatchCriteria::from_node(&snapshot.nodes[0]);
    panel.select_source(Some(criteria), &spec, &snapshot);
    let axes = panel.presentation.xy_axes.as_ref().unwrap();
    assert_eq!([axes.x_index, axes.y_index], [0, 1]);
    assert_eq!(axes.x_units, "raw value");
    assert_eq!(panel.channels(&spec).len(), 2);
    let mut axes = axes.clone();
    axes.x_units = "V".into();
    axes.y_units = "V".into();
    assert!(panel.set_xy_axes(&spec, axes));
    panel.history.back_mut().unwrap().values = vec![0.012, 0.017];
    assert!(panel.xy_range(&spec).is_none());
    let MeasurementAxes::Xy { x_unit, .. } = panel.measurement_plot(&spec).unwrap().axes else {
        panic!("expected an X–Y plot");
    };
    assert_eq!(x_unit.label(), "mV");
    panel.select_source(None, &spec, &snapshot);
    assert!(panel.presentation.xy_axes.is_none());
    assert_eq!(panel.channels(&spec), spec.channels);
    assert_eq!(panel.xy_range(&spec), Some([[-1., 1.]; 2]));
    assert_eq!(spec.xy_axes.unwrap().x_units, "pixel");
}

#[test]
fn xy_lock_uses_the_selected_sources_visible_samples_and_survives_restore() {
    let mut spec = xy_spec();
    let axes = spec.xy_axes.as_mut().unwrap();
    axes.x_range = Some([-1000., 1000.]);
    axes.y_range = Some([-2000., 2000.]);
    let mut panel = TimeSeriesPanel::new(&spec);
    let mut current = snapshot(frame(1, 0, 0));
    current.nodes[0].name = "alternate measurement source".into();
    let criteria = SourceMatchCriteria::from_node(&current.nodes[0]);
    panel.select_source(Some(criteria), &spec, &current);
    // Keep an older, larger sample outside the visible time window.
    panel.history.back_mut().unwrap().values = vec![100., 200.];
    panel.history.push_back(Measurement {
        provenance: Default::default(),
        sequence: 0,
        gap: false,
        timestamp_ns: 0,
        elapsed_seconds: 30.,
        values: vec![-0.012, 0.017],
    });
    let mut controls = ChartSettings {
        panel: &mut panel,
        spec: &spec,
    };
    controls.activate(ChartSetting::Autoscale);
    let captured = [[-0.012, 0.012], [-0.017, 0.017]];
    assert_eq!(controls.range(), Some(captured));
    let mut saved = panel.presentation();
    let mut restored = TimeSeriesPanel::new(&spec);
    assert!(restored.restore(&saved, &spec));
    assert_eq!(restored.xy_range(&spec), Some(captured));

    // Older layouts could save "fixed" for an alternate source without its bounds.
    saved.xy_range = None;
    assert!(restored.restore(&saved, &spec));
    assert!(restored.presentation().xy_range.is_none());
    assert_eq!(restored.presentation().xy_auto_scale, Some(false));
    assert_eq!(
        restored.presentation().selected_source,
        saved.selected_source
    );
    let mut controls = ChartSettings {
        panel: &mut restored,
        spec: &spec,
    };
    assert_eq!(controls.toggle_state(ChartSetting::Autoscale), Some(false));
    controls.activate(ChartSetting::CenterOnZero);
    assert!(restored.presentation().xy_range.is_none());
    restored.update(&current, &spec);
    let first_sample = [[-1.25, 1.25], [-0.5, 0.5]];
    assert_eq!(restored.xy_range(&spec), Some(first_sample));

    // An explicit range entered while waiting takes precedence over the first sample.
    assert!(restored.restore(&saved, &spec));
    assert!(restored.set_xy_range(captured));
    restored.update(&current, &spec);
    assert_eq!(restored.xy_range(&spec), Some(captured));

    restored.select_source(None, &spec, &current);
    assert_eq!(
        restored.xy_range(&spec),
        Some([[-1000., 1000.], [-2000., 2000.]])
    );
}

#[test]
fn xy_plot_wheel_zooms_around_cursor_and_drag_pans_real_samples() {
    let (mut spec, mut panel, details) = interaction_fixture();
    spec.xy_axes = xy_spec().xy_axes;
    let context = egui::Context::default();
    let id = egui::Id::unique("xy-navigation");
    for _ in 0..3 {
        interaction_frame(&context, &mut panel, &spec, &details, id, vec![]);
    }
    let key = id.with("measurement-xy");
    let before = egui_plot::PlotMemory::load(&context, key).unwrap();
    let pointer = before.transform().frame().center();
    let anchor = before.transform().value_from_position(pointer);
    interaction_frame(
        &context,
        &mut panel,
        &spec,
        &details,
        id,
        vec![
            egui::Event::PointerMoved(pointer),
            egui::Event::MouseWheel {
                source: egui::MouseWheelSource::Wheel,
                unit: egui::MouseWheelUnit::Point,
                phase: egui::TouchPhase::Move,
                delta: egui::vec2(0., 20.),
                modifiers: egui::Modifiers::NONE,
            },
        ],
    );
    let zoomed = egui_plot::PlotMemory::load(&context, key).unwrap();
    assert!(zoomed.bounds().width() < before.bounds().width());
    assert!(
        zoomed
            .transform()
            .position_from_point(&anchor)
            .distance(pointer)
            < 0.01
    );
    interaction_frame(
        &context,
        &mut panel,
        &spec,
        &details,
        id,
        vec![egui::Event::PointerButton {
            pos: pointer,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        }],
    );
    interaction_frame(
        &context,
        &mut panel,
        &spec,
        &details,
        id,
        vec![egui::Event::PointerMoved(pointer + egui::vec2(50., 20.))],
    );
    let panned = egui_plot::PlotMemory::load(&context, key).unwrap();
    assert_ne!(panned.bounds().min(), zoomed.bounds().min());
    assert_eq!(panel.history.len(), 3);
}

#[test]
fn restored_xy_axes_require_both_effective_channel_indices() {
    let spec = xy_spec();
    let mut panel = TimeSeriesPanel::new(&spec);
    let mut saved = panel.presentation();
    saved.channels = Some(vec![
        TimeSeriesChannel {
            index: 0,
            title: "X".into(),
        },
        TimeSeriesChannel {
            index: 2,
            title: "Other".into(),
        },
    ]);
    assert!(saved.xy_axes.is_none());
    assert!(!panel.restore(&saved, &spec));
    saved.xy_axes = spec.xy_axes.clone();
    assert!(!panel.restore(&saved, &spec));
    saved.channels = None;
    assert!(panel.restore(&saved, &spec));
}

#[test]
fn xy_settings_hide_time_chart_channel_visibility_controls() {
    let spec = xy_spec();
    let mut panel = TimeSeriesPanel::new(&spec);
    let context = egui::Context::default();
    let output = context.run_test_ui(egui::RawInput::default(), |ui| {
        panel.channel_settings(ui, &spec)
    });
    fn text(shape: &egui::Shape) -> String {
        match shape {
            egui::Shape::Text(text) => text.galley.text().to_owned(),
            egui::Shape::Vec(shapes) => shapes.iter().map(text).collect::<Vec<_>>().join("\n"),
            _ => String::new(),
        }
    }
    let labels = output
        .shapes
        .iter()
        .map(|shape| text(&shape.shape))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(labels.contains("Index"));
    assert!(!labels.contains("Show"));
}

#[test]
fn discontinuous_measurements_retain_history_and_repeated_packet_checks() {
    let spec = spec();
    let mut panel = TimeSeriesPanel::new(&spec);
    for (revision, sequence) in [(1, 10), (2, 20), (3, 30), (4, 40)] {
        let mut sample = frame(revision, sequence, sequence as i64 * 1_000_000);
        sample.header.as_mut().unwrap().discontinuity = true;
        panel.update(&snapshot(sample), &spec);
    }
    assert_eq!(panel.history.len(), 3);
    assert_eq!(panel.history.front().unwrap().elapsed_seconds, 0.01);
    assert!((panel.history.back().unwrap().elapsed_seconds - 0.03).abs() < 1e-12);
    let mut duplicate = frame(5, 40, 40_000_000);
    duplicate.header.as_mut().unwrap().discontinuity = true;
    panel.update(&snapshot(duplicate.clone()), &spec);
    assert_eq!(panel.history.len(), 3);
    duplicate.sample_revision = 6;
    duplicate.header.as_mut().unwrap().timestamp_nanoseconds = Some(41_000_000);
    panel.update(&snapshot(duplicate), &spec);
    assert!(panel.error.as_ref().unwrap().contains("inconsistent"));
}

#[test]
fn xy_stage_preserves_rank_one_normalized_pupil_opd_coefficients() {
    let mut spec = xy_spec();
    spec.units = "m OPD".into();
    let axes = spec.xy_axes.as_mut().unwrap();
    axes.x_axis_title = "X normalized-pupil OPD coefficient".into();
    axes.y_axis_title = "Y normalized-pupil OPD coefficient".into();
    axes.x_units = "m OPD".into();
    axes.y_units = "m OPD".into();
    let mut panel = TimeSeriesPanel::new(&spec);
    let mut owned = frame(1, 100, 200_000_000);
    owned.native_rank = 1;
    owned.bytes = Arc::new(SampleBytes::new(
        [-5e-9f32, 7e-9f32]
            .into_iter()
            .flat_map(f32::to_le_bytes)
            .collect(),
    ));
    panel.update(&snapshot(owned.clone()), &spec);
    assert_eq!(panel.history.len(), 1);
    assert_eq!(
        panel.history[0].values,
        [f64::from(-5e-9f32), f64::from(7e-9f32)]
    );
    assert_eq!(spec.xy_axes.as_ref().unwrap().x_units, "m OPD");
    let mut next = owned.clone();
    next.sample_revision = 2;
    next.header.as_mut().unwrap().sequence += 1;
    next.header.as_mut().unwrap().timestamp_nanoseconds = Some(201_000_000);
    next.bytes = Arc::new(SampleBytes::new(
        [6e-9f32, -3e-9f32]
            .into_iter()
            .flat_map(f32::to_le_bytes)
            .collect(),
    ));
    panel.update(&snapshot(next), &spec);
    let view = ViewPanel::new(OperatorViewSpec::TimeSeries(spec.clone()));
    let context = egui::Context::default();
    let id = egui::Id::unique("normalized-pupil-opd");
    interaction_frame(&context, &mut panel, &spec, &view.details(), id, vec![]);
    let memory = egui_plot::PlotMemory::load(&context, id.with("measurement-xy")).unwrap();
    assert!(memory.bounds().min()[0] < -5e-9 && memory.bounds().max()[0] > -5e-9);
    assert!(memory.bounds().max()[0] - memory.bounds().min()[0] < 1e-6);
    owned.schema = "different-owner-contract".into();
    owned.sample_revision = 3;
    panel.update(&snapshot(owned), &spec);
    assert!(panel.history.is_empty());
}

#[test]
fn xy_hover_reports_real_sample_axes_units_and_time() {
    let (mut spec, mut panel, details) = interaction_fixture();
    spec.xy_axes = xy_spec().xy_axes;
    let axes = spec.xy_axes.as_mut().unwrap();
    axes.x_units = "V".into();
    axes.y_units = "nV".into();
    for point in &mut panel.history {
        point.values[0] *= 1e-3;
        point.values[1] *= 1e6;
    }
    // Exclude the oldest sample to exercise indices into the visible trail.
    panel.presentation.time_window_seconds = 1.;
    let context = egui::Context::default();
    context.global_style_mut(|style| {
        style.interaction.tooltip_delay = 0.;
        style.animation_time = 0.;
    });
    let id = egui::Id::unique("xy-hover");
    for _ in 0..3 {
        interaction_frame(&context, &mut panel, &spec, &details, id, vec![]);
    }
    for (value, time) in [([4., 6.], 1.), ([7., 3.], 2.)] {
        let memory = egui_plot::PlotMemory::load(&context, id.with("measurement-xy")).unwrap();
        let [x, y] = memory.transform().dvalue_dpos();
        assert!((x.abs() / y.abs() - 1.0).abs() < 1e-5);
        let pointer = memory
            .transform()
            .position_from_point(&value.map(|coordinate| coordinate * 1e6).into());
        let mut output = interaction_frame(
            &context,
            &mut panel,
            &spec,
            &details,
            id,
            vec![egui::Event::PointerMoved(pointer)],
        );
        for _ in 0..3 {
            output = interaction_frame(&context, &mut panel, &spec, &details, id, vec![]);
        }
        fn text(shape: &egui::Shape) -> String {
            match shape {
                egui::Shape::Text(text) => text.galley.text().to_owned(),
                egui::Shape::Vec(shapes) => shapes.iter().map(text).collect::<Vec<_>>().join("\n"),
                _ => String::new(),
            }
        }
        let labels = output
            .shapes
            .iter()
            .map(|shape| text(&shape.shape))
            .collect::<Vec<_>>()
            .join("\n");
        for expected in [
            "Mean X slope (mV)".to_owned(),
            "Mean Y slope (mV)".to_owned(),
            format!("Mean X slope: {:.6} mV", value[0]),
            format!("Mean Y slope: {:.6} mV", value[1]),
            format!("Elapsed time (s): {time:.6}"),
        ] {
            assert!(labels.contains(&expected), "missing {expected}: {labels}");
        }
    }
}

#[test]
fn time_series_prefix_uses_visible_selected_values_and_respects_the_clock_label() {
    let mut spec = spec();
    spec.units = "V".into();
    let mut panel = TimeSeriesPanel::new(&spec);
    panel.presentation.time_window_seconds = 0.002;
    panel.presentation.selected_channels = vec![true, false];
    for (time, values) in [(0.0, [9000.0, 9000.0]), (0.01, [0.012, 9000.0])] {
        panel.history.push_back(Measurement {
            provenance: Default::default(),
            sequence: panel.history.len() as u64,
            gap: false,
            timestamp_ns: 0,
            elapsed_seconds: time,
            values: values.to_vec(),
        });
    }
    let plot = panel.measurement_plot(&spec).unwrap();
    let MeasurementAxes::Time {
        x_title,
        x_unit,
        y_unit,
        ..
    } = &plot.axes
    else {
        panic!()
    };
    assert_eq!(x_title.as_ref(), "Elapsed time (ms)");
    assert_eq!(x_unit.to_display(0.01), 10.0);
    assert_eq!(y_unit.label(), "mV");
    assert_eq!(y_unit.to_display(0.012), 12.0);
    assert_eq!(plot.points().next().unwrap(), (0.01, &[0.012, 9000.0][..]));

    spec.time_axis_title = "Simulation time (s)".into();
    let (title, unit) = panel.time_display_axis(&spec, panel.time_bounds());
    assert_eq!(title, spec.time_axis_title);
    assert_eq!(unit.to_display(0.01), 0.01);
}

#[test]
fn legend_hidden_series_do_not_set_plot_units() {
    let (mut spec, mut panel, details) = interaction_fixture();
    spec.units = "V".into();
    for point in &mut panel.history {
        point.values = vec![0.012, 9000.0];
    }
    let context = egui::Context::default();
    let id = egui::Id::unique("legend-hidden-prefix");
    let key = id.with("measurement-series");
    interaction_frame(&context, &mut panel, &spec, &details, id, vec![]);
    let mut memory = egui_plot::PlotMemory::load(&context, key).unwrap();
    memory.hidden_items.insert(egui_plot::ItemId::new(1_usize));
    memory.store(&context, key);

    let output = interaction_frame(&context, &mut panel, &spec, &details, id, vec![]);
    let label = format!("{} (mV)", spec.y_axis_title);
    assert!(output.shapes.iter().any(|shape| {
        matches!(&shape.shape, egui::Shape::Text(text) if text.galley.text() == label)
    }));
}

#[test]
fn xy_prefix_uses_fixed_override_then_autoscaled_samples() {
    let mut spec = xy_spec();
    let axes = spec.xy_axes.as_mut().unwrap();
    axes.x_units = "m OPD".into();
    axes.y_units = "m OPD".into();
    axes.x_range = Some([-1.0, 1.0]);
    axes.y_range = Some([-1.0, 1.0]);
    let mut panel = TimeSeriesPanel::new(&spec);
    panel.history.push_back(Measurement {
        provenance: Default::default(),
        sequence: 0,
        gap: false,
        timestamp_ns: 0,
        elapsed_seconds: 0.0,
        values: vec![8e-7, -8e-7],
    });
    let unit = |panel: &TimeSeriesPanel| {
        let MeasurementAxes::Xy { x_unit, .. } = panel.measurement_plot(&spec).unwrap().axes else {
            panic!("expected an X–Y plot");
        };
        x_unit.label().to_owned()
    };
    assert_eq!(unit(&panel), "m OPD");

    let custom_bounds = [[-1e-9, 1e-9]; 2];
    assert!(panel.set_xy_range(custom_bounds));
    assert_eq!(unit(&panel), "nm OPD");
    assert_eq!(panel.xy_range(&spec), Some(custom_bounds));
    panel.set_xy_autoscale(&spec, true);
    assert_eq!(unit(&panel), "µm OPD");
}

#[test]
fn editing_xy_units_resets_viewport_when_coordinates_change() {
    let (mut spec, mut panel, details) = interaction_fixture();
    spec.xy_axes = xy_spec().xy_axes;
    let axes = spec.xy_axes.as_mut().unwrap();
    axes.x_units = "m".into();
    axes.y_units = "m".into();
    let mut axes = axes.clone();
    let context = egui::Context::default();
    let id = egui::Id::unique("xy-unit-viewport");
    let key = id.with("measurement-xy");
    for _ in 0..3 {
        interaction_frame(&context, &mut panel, &spec, &details, id, vec![]);
    }
    let mut memory = egui_plot::PlotMemory::load(&context, key).unwrap();
    memory.auto_bounds = false.into();
    memory.set_bounds(egui_plot::PlotBounds::from_min_max([3., 4.], [5., 6.]));
    memory.store(&context, key);

    axes.x_axis_title = "New X title".into();
    assert!(panel.set_xy_axes(&spec, axes.clone()));
    interaction_frame(&context, &mut panel, &spec, &details, id, vec![]);
    let memory = egui_plot::PlotMemory::load(&context, key).unwrap();
    assert!(!memory.auto_bounds.x);

    axes.x_units = "nm".into();
    assert!(panel.set_xy_axes(&spec, axes));
    interaction_frame(&context, &mut panel, &spec, &details, id, vec![]);
    let memory = egui_plot::PlotMemory::load(&context, key).unwrap();
    assert!(memory.auto_bounds.x);
    assert!(memory.bounds().min()[0] <= 2e-9);
    assert!(memory.bounds().max()[0] >= 7e-9);
    assert_eq!(panel.history.len(), 3);
}

#[test]
fn fixed_xy_bounds_remain_centered_across_new_samples_and_pointer_navigation() {
    for equal in [false, true] {
        let mut spec = xy_spec();
        let axes = spec.xy_axes.as_mut().unwrap();
        axes.x_range = Some([-1e-6, 1e-6]);
        axes.y_range = Some([-1e-6, 1e-6]);
        axes.equal_axes = equal;
        let view = ViewPanel::new(OperatorViewSpec::TimeSeries(spec.clone()));
        let mut panel = TimeSeriesPanel::new(&spec);
        panel.history.push_back(Measurement {
            provenance: Default::default(),
            sequence: 0,
            gap: false,
            timestamp_ns: 0,
            elapsed_seconds: 0.,
            values: vec![1e-7, 2e-7],
        });
        let context = egui::Context::default();
        let id = egui::Id::unique(("xy-fixed", equal));
        for _ in 0..3 {
            interaction_frame(&context, &mut panel, &spec, &view.details(), id, vec![]);
        }
        let key = id.with("measurement-xy");
        let before = egui_plot::PlotMemory::load(&context, key).unwrap();
        let bounds = *before.bounds();
        for axis in 0..2 {
            assert!((bounds.min()[axis] + bounds.max()[axis]).abs() < 1e-15);
            assert!(bounds.min()[axis] <= -1e-6 && bounds.max()[axis] >= 1e-6);
            if !equal {
                assert_eq!([bounds.min()[axis], bounds.max()[axis]], [-1e-6, 1e-6]);
            }
        }
        panel.history.push_back(Measurement {
            provenance: Default::default(),
            sequence: 1,
            gap: false,
            timestamp_ns: 0,
            elapsed_seconds: 1.,
            values: vec![100., -50.],
        });
        let pointer = before.transform().frame().center();
        let button = |position, pressed| egui::Event::PointerButton {
            pos: position,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        for events in [
            vec![
                egui::Event::PointerMoved(pointer),
                egui::Event::MouseWheel {
                    source: egui::MouseWheelSource::Wheel,
                    unit: egui::MouseWheelUnit::Point,
                    phase: egui::TouchPhase::Move,
                    delta: egui::vec2(0., 30.),
                    modifiers: egui::Modifiers::NONE,
                },
                button(pointer, true),
            ],
            vec![egui::Event::PointerMoved(pointer + egui::vec2(30., 20.))],
            vec![button(pointer + egui::vec2(30., 20.), false)],
        ] {
            interaction_frame(&context, &mut panel, &spec, &view.details(), id, events);
            assert_eq!(
                *egui_plot::PlotMemory::load(&context, key).unwrap().bounds(),
                bounds
            );
        }
        let saved = panel.presentation();
        let mut restored = TimeSeriesPanel::new(&spec);
        assert!(restored.restore(&saved, &spec));
        assert_eq!(restored.xy_range(&spec), Some([[-1e-6, 1e-6]; 2]));
        restored.presentation.xy_auto_scale = Some(true);
        let saved = restored.presentation();
        assert!(panel.restore(&saved, &spec));
        assert!(panel.xy_range(&spec).is_none());
        let mut invalid = saved;
        invalid.xy_range = Some([[1., -1.], [-1., 1.]]);
        assert!(!panel.restore(&invalid, &spec));
    }
}

#[test]
fn xy_range_configuration_requires_both_finite_ordered_min_max_pairs() {
    let raw = CONFIG.replace("history_capacity: 3", "history_capacity: 3\n  xy_axes: {x_index: 0, y_index: 1, x_axis_title: X, y_axis_title: Y, x_units: m, y_units: m, x_range: [-1e-6, 1e-6], y_range: [-2e-6, 2e-6]}");
    let document = parse_and_validate(&raw, limits()).unwrap();
    let OperatorViewSpec::TimeSeries(spec) = &document.views()[0] else {
        panic!()
    };
    assert_eq!(
        TimeSeriesPanel::new(spec).xy_range(spec),
        Some([[-1e-6, 1e-6], [-2e-6, 2e-6]])
    );
    for changed in [
        raw.replace(", y_range: [-2e-6, 2e-6]", ""),
        raw.replace("[-1e-6, 1e-6]", "[1e-6, -1e-6]"),
        raw.replace("[-1e-6, 1e-6]", "[0, 0]"),
        raw.replace("[-1e-6, 1e-6]", "[-.inf, .inf]"),
    ] {
        assert!(parse_and_validate(&changed, limits()).is_err());
    }
}

#[test]
fn center_on_zero_settings_action_locks_and_symmetrizes_current_ranges() {
    use egui_kittest::{Harness, kittest::Queryable as _};
    let mut spec = xy_spec();
    let axes = spec.xy_axes.as_mut().unwrap();
    axes.x_range = Some([-2e-6, 4e-6]);
    axes.y_range = Some([-7e-6, 1e-6]);
    let panel = TimeSeriesPanel::new(&spec);
    let mut harness = Harness::builder()
        .with_size(egui::vec2(480., 500.))
        .build_ui_state(|ui, panel| panel.xy_plot_settings(ui, &spec), panel);
    harness.get_by_label("Center on zero").click();
    harness.run_steps(2);
    assert_eq!(
        harness.state().xy_range(&spec),
        Some([[-4e-6, 4e-6], [-7e-6, 7e-6]])
    );
    assert_eq!(harness.state().presentation.xy_auto_scale, Some(false));
    harness.get_by_label("Autoscale").click();
    harness.run_steps(2);
    assert!(harness.state().xy_range(&spec).is_none());
}

#[test]
fn review_poll_batch_keeps_intermediate_chart_revisions() {
    use crate::client::{
        AdapterEvent, ClientIntent, ClientModel, ObservationId, ObservationKind, SampleSnapshot,
        ViewBinding,
    };
    let generation = ConnectionGeneration(1);
    let first = frame(1, 10, 1_000_000);
    let graph = snapshot(first.clone());
    let make_model = || {
        let mut model = ClientModel::default();
        model.reduce_event(AdapterEvent::Graph {
            generation,
            revision: 1,
            snapshot: crate::client::GraphSnapshot {
                nodes: graph.nodes.clone(),
                connection_status: ConnectionStatus::Connected,
                ..Default::default()
            },
        });
        model.reduce_intent(ClientIntent::RequestObservation {
            observation: ObservationId::new("measurements", ViewBinding::Source),
            kind: ObservationKind::NdArray,
            source: first.source,
        });
        model
    };
    let spec = spec();
    let mut per_event = TimeSeriesPanel::new(&spec);
    let mut final_only = TimeSeriesPanel::new(&spec);
    let mut model = make_model();
    for sample in [first, frame(2, 11, 2_000_000), frame(3, 12, 3_000_000)] {
        model.reduce_event(AdapterEvent::Sample {
            generation,
            sample: SampleSnapshot::NdArray(sample),
        });
        per_event.update(model.snapshot(), &spec);
    }
    final_only.update(model.snapshot(), &spec);
    per_event.update(model.snapshot(), &spec);
    assert_eq!(per_event.history.len(), 3);
    // Opening a panel after the batch replays the same source-time window.
    assert!(
        per_event
            .history
            .iter()
            .map(|p| (p.timestamp_ns, &p.values))
            .eq(final_only
                .history
                .iter()
                .map(|p| (p.timestamp_ns, &p.values)))
    );
    final_only.update(model.snapshot(), &spec);
    assert_eq!(final_only.history.len(), 3);
}
fn spectrum_spec() -> TimeSeriesView {
    let mut view = spec();
    view.expected_schema = crate::schemas::WELCH_PSD_F64_V1.into();
    view.units = "m OPD".into();
    view
}

fn spectrum_frame(words: &[f64], revision: u64) -> NdArrayFrameSnapshot {
    let mut input = frame(revision, revision, revision as i64);
    input.schema = crate::schemas::WELCH_PSD_F64_V1.into();
    input.native_rank = 1;
    input.native_shape = vec![words.len() as u32];
    input.columns = words.len() as u32;
    input.element_type = NdArrayElementType::F64Le;
    input.bytes = Arc::new(SampleBytes::new(
        words.iter().copied().flat_map(f64::to_le_bytes).collect(),
    ));
    input
}

// Eight samples at 16 Hz give five one-sided bins at 0, 2, 4, 6 and 8 Hz.
const PACKET: [f64; 18] = [
    16., 8., 4., 8., 2., 8., 3., 2., 0., 2e-18, 6e-18, 0., 0., 0., 0., 0., 0., 8e-18,
];

#[test]
fn spectrum_uses_physical_bins_and_integrates_linear_power_before_display_transforms() {
    let view = spectrum_spec();
    let mut panel = TimeSeriesPanel::new(&view);
    panel.update(&snapshot(spectrum_frame(&PACKET, 1)), &view);
    let data = panel.spectrum_plot(&view).unwrap();
    assert!(data.caption.contains("2/8 averages"));
    assert!(data.caption.contains("3 gaps"));
    assert_eq!(data.traces[0].peak.unwrap().0, 4.);
    assert_eq!(data.traces[1].peak.unwrap().0, 8.);
    for trace in data.traces {
        assert!(
            trace.summary.contains("4.000 nm OPD RMS"),
            "{}",
            trace.summary
        );
    }
    let options = panel.presentation.spectrum.as_mut().unwrap();
    assert!(options.set_limit(0, 4.));
    assert!(!options.set_limit(1, 2.));
    assert!(options.set_limit(1, 7.9));
    options.log_frequency = true;
    options.log_density = false;
    options.amplitude = true;
    let saved = panel.presentation();
    let plot = panel.spectrum_plot(&view).unwrap();
    let trace = &plot.traces[0];
    assert_eq!(trace.points.len(), 2);
    assert!((trace.points[0].1 - 6f64.sqrt()).abs() < 1e-12);
    assert!((trace.peak.unwrap().0 - 4f64.log10()).abs() < 1e-12);
    assert!(trace.summary.contains("3.464 nm OPD RMS"));
    assert!(plot.traces[1].peak.is_none());
    let csv = ChartSettings {
        spec: &view,
        panel: &mut panel,
    }
    .spectrum_csv()
    .unwrap();
    assert!(csv.starts_with("frequency_hz,\"Input PSD (m OPD)²/Hz\""));
    assert_eq!(csv.lines().count(), 6);
    assert_eq!(
        csv.lines()
            .nth(3)
            .unwrap()
            .split(',')
            .nth(1)
            .unwrap()
            .parse::<f64>()
            .unwrap(),
        6e-18
    );
    let mut restored = TimeSeriesPanel::new(&view);
    let saved = serde_json::from_str(&serde_json::to_string(&saved).unwrap()).unwrap();
    assert!(restored.restore(&saved, &view));
    assert_eq!(restored.presentation(), saved);
    assert!(restored.spectrum_plot(&view).is_none());
    assert!(!TimeSeriesPanel::new(&spec()).restore(&saved, &spec()));
}

#[test]
fn spectrum_expires_once_without_source_progress_and_accepts_a_restarted_clock() {
    let spec = spectrum_spec();
    let mut panel = TimeSeriesPanel::new(&spec);
    let mut packet = spectrum_frame(&PACKET, 41);
    packet.header.as_mut().unwrap().timestamp_nanoseconds = None;
    let before = Instant::now();
    panel.update(&snapshot(packet.clone()), &spec);
    let deadline = panel.spectrum_deadline().unwrap();
    assert!(deadline >= before + Duration::from_secs(3));
    assert!(deadline <= Instant::now() + Duration::from_secs(3));
    assert!(!panel.expire_spectrum(deadline - Duration::from_nanos(1)));

    // Polling a retained snapshot and receiving a new adapter copy of it
    // must both leave the *original* deadline intact.
    panel.update(&snapshot(packet.clone()), &spec);
    packet.sample_revision += 1;
    panel.update(&snapshot(packet.clone()), &spec);
    assert_eq!(panel.spectrum_deadline(), Some(deadline));
    assert!(panel.expire_spectrum(deadline));
    assert!(!panel.expire_spectrum(deadline));
    packet.sample_revision += 1;
    panel.update(&snapshot(packet.clone()), &spec);
    assert_eq!(panel.status(), DATA_STALE);
    assert!(panel.spectrum_plot(&spec).is_none());
    let mut chart = ChartSettings {
        spec: &spec,
        panel: &mut panel,
    };
    assert!(chart.spectrum_csv().is_none());
    chart.activate(ChartSetting::Pause);
    assert_eq!(chart.toggle_state(ChartSetting::Pause), Some(false));

    // An untimed source resets its sequence on restart. Identical bins
    // are normal between FFT hops, including after another silent period.
    for sequence in [0, 1] {
        packet.sample_revision += 1;
        packet.header.as_mut().unwrap().sequence = sequence;
        panel.update(&snapshot(packet.clone()), &spec);
        assert_eq!(panel.status(), "Observed measurements");
        assert_eq!(panel.spectrum_plot(&spec).unwrap().traces.len(), 2);
        assert!(panel.expire_spectrum(panel.spectrum_deadline().unwrap()));
    }
    panel.update(&ClientSnapshot::default(), &spec);
    assert_eq!(panel.status(), "Disconnected");
}

#[test]
fn spectrum_uses_acquisition_progress_even_when_transport_headers_change() {
    let spec = spectrum_spec();
    let mut panel = TimeSeriesPanel::new(&spec);
    let mut packet = spectrum_frame(&PACKET, 1);
    packet.acquisition = Some(crate::client::SampleAcquisition {
        domain: [3; 16],
        generation: 7,
        sequence: 1,
    });
    panel.update(&snapshot(packet.clone()), &spec);
    assert!(panel.expire_spectrum(panel.spectrum_deadline().unwrap()));
    packet.sample_revision += 1;
    packet.header.as_mut().unwrap().sequence += 1;
    panel.update(&snapshot(packet.clone()), &spec);
    assert_eq!(panel.status(), DATA_STALE);
    packet.sample_revision += 1;
    packet.acquisition.as_mut().unwrap().generation += 1;
    panel.update(&snapshot(packet), &spec);
    assert!(panel.spectrum_plot(&spec).is_some());
}

#[test]
fn frozen_spectrum_remains_exportable_but_resume_does_not_rejuvenate_a_stopped_source() {
    let spec = spectrum_spec();
    let mut panel = TimeSeriesPanel::new(&spec);
    panel.update(&snapshot(spectrum_frame(&PACKET, 1)), &spec);
    panel.toggle_spectrum_freeze();
    let mut changed = PACKET;
    changed[10] = 0.;
    let latest = snapshot(spectrum_frame(&changed, 2));
    panel.update(&latest, &spec);
    assert!(panel.expire_spectrum(panel.spectrum_deadline().unwrap()));
    let frozen = panel.spectrum_plot(&spec).unwrap();
    assert!(frozen.caption.starts_with("Frozen · Data stale"));
    let context = egui::Context::default();
    let details = ViewPanel::new(OperatorViewSpec::TimeSeries(spec.clone())).details();
    let output = interaction_frame(
        &context,
        &mut panel,
        &spec,
        &details,
        egui::Id::unique("frozen"),
        vec![],
    );
    assert!(output.shapes.iter().any(|s| matches!(&s.shape, egui::Shape::Text(t)
        if t.galley.text() == frozen.caption && t.galley.job.sections[0].format.color == context.global_style().visuals.warn_fg_color)));
    assert_eq!(frozen.traces[0].peak.unwrap().0, 4.);
    let mut chart = ChartSettings {
        spec: &spec,
        panel: &mut panel,
    };
    assert!(chart.spectrum_csv().is_some());
    chart.activate(ChartSetting::Pause);
    panel.update(&latest, &spec);
    assert_eq!(panel.status(), DATA_STALE);
    assert!(panel.spectrum_plot(&spec).is_none());
    panel.update(&snapshot(spectrum_frame(&changed, 3)), &spec);
    assert_eq!(
        panel.spectrum_plot(&spec).unwrap().traces[0]
            .peak
            .unwrap()
            .0,
        2.
    );
}

#[test]
fn spectrum_warmup_gaps_and_reconnect_never_show_phantom_power() {
    let view = spectrum_spec();
    let mut panel = TimeSeriesPanel::new(&view);
    panel.update(&snapshot(spectrum_frame(&PACKET, 1)), &view);
    let mut warm = PACKET;
    warm[4] = 0.;
    warm[5] = 2.;
    warm[8..].fill(0.);
    let next = snapshot(spectrum_frame(&warm, 2));
    ChartSettings {
        spec: &view,
        panel: &mut panel,
    }
    .activate(ChartSetting::Pause);
    panel.update(&next, &view);
    assert!(
        panel
            .spectrum_plot(&view)
            .unwrap()
            .caption
            .starts_with("Frozen")
    );
    ChartSettings {
        spec: &view,
        panel: &mut panel,
    }
    .activate(ChartSetting::Pause);
    panel.update(&next, &view);
    let plot = panel.spectrum_plot(&view).unwrap();
    assert!(plot.caption.starts_with("Collecting 2/8 samples"));
    assert!(plot.traces.is_empty());
    assert!(
        ChartSettings {
            spec: &view,
            panel: &mut panel
        }
        .spectrum_csv()
        .is_none()
    );
    panel.update(&ClientSnapshot::default(), &view);
    assert!(panel.spectrum_plot(&view).is_none());
}

#[test]
fn spectrum_rejects_bad_metadata_density_and_configuration() {
    let view = spectrum_spec();
    for (index, value) in [
        (0, 0.),
        (0, f64::NAN),
        (1, 7.),
        (1, 1e18),
        (2, 2.),
        (3, 0.),
        (4, 9.),
        (5, 3.),
        (6, -1.),
        (7, 1.),
        (9, -1e-16),
        (16, f64::INFINITY),
    ] {
        let mut words = PACKET;
        words[index] = value;
        let mut panel = TimeSeriesPanel::new(&view);
        panel.update(&snapshot(spectrum_frame(&words, 1)), &view);
        assert!(panel.spectrum_plot(&view).is_none(), "field {index}");
        assert_eq!(panel.status(), DATA_UNAVAILABLE);
    }
    let config = CONFIG.replace("test-measurements/1", crate::schemas::WELCH_PSD_F64_V1);
    assert!(parse_and_validate(&config, limits()).is_ok());
    assert!(
        parse_and_validate(
            &config.replace("history_capacity: 3", "sample_period_seconds: 0.001"),
            limits()
        )
        .is_err()
    );
}

#[test]
fn spectrum_saturated_counter_and_zero_bins_preserve_the_band() {
    let view = spectrum_spec();
    let mut packet = PACKET;
    packet[6] = 9_007_199_254_740_992.;
    let mut panel = TimeSeriesPanel::new(&view);
    let mut untimed = spectrum_frame(&packet, 1);
    untimed.header.as_mut().unwrap().timestamp_nanoseconds = None;
    panel.update(&snapshot(untimed), &view);
    let plot = panel.spectrum_plot(&view).unwrap();
    assert!(plot.caption.contains("9007199254740992 gaps"));
    assert!(plot.scatter);
    assert_eq!(plot.frequency_bounds, [0., 8.]);
    packet[8..].fill(0.);
    panel.update(&snapshot(spectrum_frame(&packet, 2)), &view);
    let plot = panel.spectrum_plot(&view).unwrap();
    assert_eq!(plot.caption, "No positive power on log scale");
    assert!(
        plot.traces
            .iter()
            .all(|t| t.peak.is_none() && t.summary.contains("0.000 nm OPD RMS"))
    );
    panel.presentation.spectrum.as_mut().unwrap().log_density = false;
    let plot = panel.spectrum_plot(&view).unwrap();
    assert!(!plot.scatter);
    assert!(plot.traces.iter().all(|t| t.points.len() == 5));
    let mut malformed = spectrum_frame(&packet, 3);
    malformed.native_shape = vec![2];
    panel.update(&snapshot(malformed), &view);
    assert_eq!(panel.status(), DATA_UNAVAILABLE);
    assert!(panel.spectrum_plot(&view).is_none());
}

#[test]
fn spectrum_settings_export_all_channels_from_a_frozen_view_and_reset_to_live() {
    use egui_kittest::{Harness, kittest::Queryable as _};

    let spec = spectrum_spec();
    let mut panel = TimeSeriesPanel::new(&spec);
    panel.update(&snapshot(spectrum_frame(&PACKET, 1)), &spec);
    let details = ViewPanel::new(OperatorViewSpec::TimeSeries(spec.clone())).details();
    let mut harness = Harness::builder()
        .with_size(egui::vec2(600., 900.))
        .build_ui_state(
            |ui, panel| {
                crate::export::set_available(ui.ctx());
                panel.show(
                    ui,
                    &spec,
                    &ClientSnapshot::default(),
                    &details,
                    PanelContent::Settings,
                    egui::Id::unique("spectrum-settings"),
                );
            },
            panel,
        );
    for label in ["Output", "Freeze spectrum", "Export"] {
        harness.get_by_label(label).click();
        harness.run();
    }
    let panel = harness.state_mut();
    assert!(panel.expire_spectrum(panel.spectrum_deadline().unwrap()));
    let frozen = panel.spectrum_plot(&spec).unwrap();
    assert!(frozen.caption.contains(DATA_STALE));
    assert_eq!(frozen.traces.len(), 1);

    harness.get_by_label("Export spectrum CSV…").click();
    harness.run();
    let (filename, csv) = crate::export::take_text(&harness.ctx).unwrap();
    assert_eq!(filename, "spectrum.csv");
    let mut lines = csv.lines();
    assert!(lines.next().unwrap().contains("\"Output PSD (m OPD)²/Hz\""));
    let output = lines.next_back().unwrap().strip_prefix("8,0,").unwrap();
    assert_eq!(output.parse::<f64>().unwrap(), 8e-18);
    assert!(crate::export::take_text(&harness.ctx).is_none());

    harness.get_by_label("Reset display").click();
    harness.run();
    assert!(harness.state().spectrum_plot(&spec).is_none());
    harness
        .state_mut()
        .update(&snapshot(spectrum_frame(&PACKET, 2)), &spec);
    assert_eq!(
        harness.state().spectrum_plot(&spec).unwrap().traces.len(),
        2
    );
}

#[test]
fn spectrum_egui_draws_graph_status_and_channel_peaks() {
    let spec = spectrum_spec();
    let details = ViewPanel::new(OperatorViewSpec::TimeSeries(spec.clone())).details();
    let mut panel = TimeSeriesPanel::new(&spec);
    panel.update(&snapshot(spectrum_frame(&PACKET, 1)), &spec);
    let context = egui::Context::default();
    let id = egui::Id::unique("spectrum");
    let output = interaction_frame(&context, &mut panel, &spec, &details, id, vec![]);
    let labels = output
        .shapes
        .iter()
        .filter_map(|s| match &s.shape {
            egui::Shape::Text(text) => Some(text.galley.text()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join(" ");
    assert!(
        labels.contains("4.00 Hz") && labels.contains("8.00 Hz"),
        "{labels}"
    );
    assert!(labels.contains("2/8 averages"));
    assert!(panel.expire_spectrum(panel.spectrum_deadline().unwrap()));
    let stale = interaction_frame(&context, &mut panel, &spec, &details, id, vec![]);
    let messages = stale.shapes.iter().filter_map(|shape| match &shape.shape {
        egui::Shape::Text(text) => Some(text.galley.text()),
        _ => None,
    });
    assert!(messages.eq([DATA_STALE]));
}

#[test]
fn sliding_operations_use_population_rms_and_restart_after_a_gap() {
    use transform::Pipeline;
    let mut stage = Pipeline::default();
    let graph = AnalysisGraph {
        stages: [Operation::Absolute, Operation::Rms],
        window: 2,
    };
    assert_eq!(
        graph.description(),
        "Absolute value → Moving RMS · 2 samples"
    );
    for (x, expected) in [(-1., 1.), (3., 5f64.sqrt()), (-5., 17f64.sqrt())] {
        let mut pair = [x, 0.];
        stage.apply(graph, &mut pair).unwrap();
        assert!((pair[0] - expected).abs() < 1e-6, "{pair:?}");
        assert_eq!(pair[1], 0.);
    }
    stage.reset();
    let mut values = [-2., 4.];
    stage.apply(graph, &mut values).unwrap();
    assert_eq!(values, [2., 4.]);
    assert!(stage.apply(graph, &mut [f64::MAX, 1.]).is_err());
    let mut pipeline = Pipeline::default();
    for (x, y) in [(1., 0.), (3., 0.5), (7., 1.5)] {
        let mut v = [x];
        pipeline
            .apply(
                AnalysisGraph {
                    stages: [Operation::Demean, Operation::Mean],
                    window: 2,
                },
                &mut v,
            )
            .unwrap();
        assert_eq!(v, [y]);
    }
}

#[test]
fn replay_prefix_is_ordered_bounded_and_only_admitted_to_the_matching_chart() {
    use crate::client::ObservationHistory;
    let mut host = ObservationHistory::default();
    let mut live = frame(5, 5, 5_000_000_000);
    for seq in [1, 2, 4, 5, 5] {
        host.push(&frame(seq, seq, seq as i64 * 1_000_000_000));
    }
    let prefix = host.before(&live, None);
    assert_eq!(prefix.len(), 3 * (17 + 8));
    assert_eq!(host.before(&live, Some(2)), prefix[2 * 25..]);
    let mut wrong = frame(5, 5, 6);
    assert!(host.before(&wrong, None).is_empty());
    wrong.source = NodeIdentity::new(ConnectionGeneration(2), 1);
    assert!(host.before(&wrong, None).is_empty());
    assert!(ObservationHistory::attach(&mut live, vec![0; 24]).is_err());
    let mut malformed = prefix.clone();
    malformed[16] = 2;
    assert!(ObservationHistory::attach(&mut live, malformed).is_err());
    assert!(
        ObservationHistory::attach(&mut live, [prefix.clone(), prefix.clone()].concat()).is_err()
    );
    ObservationHistory::attach(&mut live, prefix).unwrap();
    let mut local = ObservationHistory::default();
    local.push(&live);
    local.push(&live);
    let mut snap = snapshot(live.clone());
    snap.history.insert(live.source, Arc::new(local));
    let mut panel = TimeSeriesPanel::new(&spec());
    // A newly opened chart can see the live display's cached frame before
    // the shared subscription is upgraded and the sparse cache invalidated.
    panel.update(&snapshot(frame(4, 4, 4_000_000_000)), &spec());
    let mut invalidated = snap.clone();
    invalidated.ndarray_frames.clear();
    invalidated.history.clear();
    panel.update(&invalidated, &spec());
    assert!(panel.history.is_empty());
    panel.update(&snap, &spec());
    panel.update(&snap, &spec());
    assert_eq!(
        panel
            .history
            .iter()
            .map(|m| m.timestamp_ns / 1_000_000_000)
            .collect::<Vec<_>>(),
        [2, 4, 5]
    );
    let config = spec();
    let plot = panel.measurement_plot(&config).unwrap();
    assert_eq!(plot.gaps(), [1]);
    assert!(
        plot.trail_bands()
            .iter()
            .all(|b| !(b.samples.contains(&0) && b.samples.contains(&1)))
    );
    assert!(
        (ChartSettings {
            panel: &mut panel,
            spec: &spec()
        })
        .coverage()
        .contains("1 gap")
    );
    host.push(&frame(6, 0, 0));
    assert!(host.before(&live, None).is_empty());
    for n in 1..=8200 {
        host.push(&frame(n, n, n as i64));
    }
    assert_eq!(host.before(&frame(8200, 8200, 8200), None).len(), 8191 * 25);
    let mut image = frame(1, 1, 1);
    image.rows = 3;
    image.columns = 4;
    assert!(!ObservationHistory::eligible(&image));
    host.push(&image);
    assert!(host.before(&frame(8200, 8200, 8200), None).is_empty());
}

#[test]
fn pause_and_acquisition_change_cannot_join_unrelated_filter_windows() {
    let mut spec = spec();
    spec.history_capacity = 2048;
    spec.sample_period_seconds = Some(0.002);
    let mut panel = TimeSeriesPanel::new(&spec);
    panel.presentation.time_window_seconds = 10.;
    assert_eq!(panel.capacity(&spec), 5001);
    panel.presentation.graph = AnalysisGraph {
        stages: [Operation::Mean, Operation::Identity],
        window: 2,
    };
    for n in 1..=4 {
        let mut f = frame(n, n, n as i64);
        f.bytes = Arc::new(SampleBytes::new(
            [n as f32, 2.]
                .into_iter()
                .flat_map(f32::to_le_bytes)
                .collect(),
        ));
        f.acquisition = Some(crate::client::SampleAcquisition {
            domain: [0; 16],
            generation: u64::from(n == 4),
            sequence: n,
        });
        panel.paused = n == 2;
        panel.update(&snapshot(f), &spec);
        if n == 3 {
            assert_eq!(panel.measurement_plot(&spec).unwrap().gaps(), [1]);
            assert_eq!(panel.history.back().unwrap().values[0], 3.);
        }
    }
    assert_eq!(panel.history.len(), 1);
    assert_eq!(panel.history[0].values[0], 4.);
}

#[test]
fn linked_statistics_take_the_visible_signal_recipe_and_restore_without_samples() {
    let snap = snapshot(frame(1, 1, 1));
    let mut parent = ViewPanel::new(OperatorViewSpec::TimeSeries(spec()));
    let mut chart = parent.chart_settings().unwrap();
    chart.toggle_channel(1);
    let graph = AnalysisGraph {
        stages: [Operation::Absolute, Operation::Mean],
        window: 5,
    };
    chart.set_graph(graph).unwrap();
    assert!(
        chart
            .set_graph(AnalysisGraph { window: 1, ..graph })
            .is_err()
    );
    parent.update(&snap);
    let (kind, source, _) = ChartSource::linked(&snap, &parent).remove(0);
    assert_eq!(kind, ChartKind::Analysis);
    let mut output = source.create(kind, &snap, |_| false).unwrap();
    output.update(&snap);
    let rows = output.analysis_rows().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].mean, 1.25);
    assert_eq!(rows[0].cell(1), "1");
    assert!(rows[0].cell(0).contains("Input"));
    let mut display = output.time_series().presentation.clone();
    assert_eq!(display.graph, graph);
    assert!(display.link_cursor);
    display.record_hidden = true;
    let saved = serde_json::to_string(&display).unwrap();
    let restored =
        ViewPanel::restore_runtime_chart(output.id(), &serde_json::from_str(&saved).unwrap())
            .unwrap();
    assert!(restored.analysis_rows().is_none());
    assert!(restored.record_hidden());
    display.graph.window = 257;
    assert!(ViewPanel::restore_runtime_chart(output.id(), &display).is_none());
}

#[test]
fn analysis_table_shows_untruncated_measurements_in_narrow_and_wide_panels() {
    use egui_kittest::{Harness, kittest::Queryable as _};
    let spec = spec();
    let mut panel = TimeSeriesPanel::new(&spec);
    panel.update(&snapshot(frame(1, 1, 100)), &spec);
    for (width, header) in [(610., "Metric"), (1150., "Channel")] {
        let mut harness = Harness::builder()
            .with_size(egui::vec2(width, 360.))
            .build_ui(|ui| {
                panel.draw_statistics(ui, &spec, ui.scope_id());
            });
        harness.run();
        harness.get_by_label(header);
        harness.get_by_label("Input (nm)");
        harness.get_by_label("Output (nm)");
        harness.get_by_label("Mean");
        assert!(harness.query_all_by_label("1.25000e0").count() >= 3);
        assert!(harness.query_all_by_label("5.00000e-1").count() >= 3);
    }
}

#[test]
fn changing_the_processing_preset_rebuilds_the_egui_output() {
    use egui_kittest::{Harness, kittest::Queryable as _};
    let spec = spec();
    let mut panel = TimeSeriesPanel::new(&spec);
    panel.update(&snapshot(frame(1, 1, 100)), &spec);
    let mut harness = Harness::builder()
        .with_size(egui::vec2(420., 400.))
        .build_ui_state(
            |ui, panel: &mut TimeSeriesPanel| panel.transform_settings(ui, &spec),
            panel,
        );
    if harness
        .query_by_role_and_label(egui::Role::ComboBox, "Preset")
        .is_none()
    {
        harness.get_by_label("Signal processing").click();
        harness.run();
    }
    harness
        .get_by_role_and_label(egui::Role::ComboBox, "Preset")
        .click();
    harness.run_steps(3);
    harness.get_by_label("Residual RMS").click();
    harness.run_steps(3);
    assert_eq!(
        harness.state().presentation.graph.stages,
        [Operation::Demean, Operation::Rms]
    );
    assert!(harness.state().history.is_empty());
    harness
        .state_mut()
        .update(&snapshot(frame(1, 1, 100)), &spec);
    assert_eq!(harness.state().history.front().unwrap().values, [0., 0.]);
}

#[test]
fn history_readers_keep_acquisition_identity_and_restart_independently() {
    use crate::client::{HistoryReader, ObservationHistory, SampleAcquisition};
    let acquired = |n: u64, generation, id| {
        let mut f = frame(n, n, n as i64 * 100);
        f.acquisition = Some(SampleAcquisition {
            domain: [0xab; 16],
            generation,
            sequence: id,
        });
        f.bytes = Arc::new(SampleBytes::new(
            [n as f32, 1.]
                .into_iter()
                .flat_map(f32::to_le_bytes)
                .collect(),
        ));
        f
    };
    let mut source = ObservationHistory::default();
    let mut fast = HistoryReader::new(true);
    let mut slow = HistoryReader::new(true);
    source.push(&acquired(1, 7, 100));
    assert!(source.read(&acquired(1, 7, 100), &mut fast).is_empty());
    source.push(&acquired(2, 7, 101));
    source.push(&acquired(3, 7, 105));
    assert!(source.read(&acquired(3, 7, 999), &mut fast).is_empty());
    assert_eq!(source.read(&acquired(3, 7, 105), &mut fast).len(), 33);
    let mut latest = acquired(3, 7, 105);
    let prefix = source.read(&latest, &mut slow);
    assert_eq!(prefix.len(), 66);
    assert!(source.read(&latest, &mut slow).is_empty());
    assert!(ObservationHistory::attach_history(&mut latest, prefix[..65].to_vec(), true).is_err());
    ObservationHistory::attach_history(&mut latest, prefix, true).unwrap();
    let mut client = ObservationHistory::default();
    client.push(&latest);
    let mut snap = snapshot(latest.clone());
    snap.history.insert(latest.source, Arc::new(client));
    let spec = spec();
    let mut panel = TimeSeriesPanel::new(&spec);
    panel.presentation.graph = AnalysisGraph {
        stages: [Operation::Mean, Operation::Identity],
        window: 2,
    };
    panel.update(&snap, &spec);
    let chart = ChartSettings {
        panel: &mut panel,
        spec: &spec,
    };
    assert_eq!(chart.panel.measurement_plot(&spec).unwrap().gaps(), [2]);
    assert!(chart.coverage().contains("acquisition skips 3"));
    assert!(chart.coverage().contains("0 missing"));
    assert_eq!(chart.panel.history[1].values[0], 1.5);
    assert_eq!(chart.panel.history[2].values[0], 3.);
    let csv = chart.history_csv().unwrap();
    assert!(
        csv.contains(",abababababababababababababababab,7,101,0,"),
        "{csv}"
    );
    assert!(csv.contains(",7,105,1,"));
    chart.panel.update(&snapshot(acquired(4, 7, 105)), &spec);
    assert!(chart.coverage().contains("repeated or reversed 1"));
    chart.panel.paused = true;
    chart.panel.update(&snapshot(acquired(5, 7, 106)), &spec);
    chart.panel.paused = false;
    chart.panel.update(&snapshot(acquired(9, 7, 110)), &spec);
    assert!(chart.coverage().contains("pauses 1"));
    assert!(chart.coverage().contains("0 missing"));

    let mut legacy = acquired(3, 7, 105);
    ObservationHistory::attach(&mut legacy, source.before(&latest, None)).unwrap();
    let mut old = ObservationHistory::default();
    old.push(&legacy);
    assert!(old.read(&legacy, &mut HistoryReader::new(true)).is_empty());
    let mut archived = snapshot(legacy.clone());
    archived.history.insert(legacy.source, Arc::new(old));
    let mut panel = TimeSeriesPanel::new(&spec);
    panel.update(&archived, &spec);
    assert_eq!(panel.history[0].provenance.acquisition, None);
    assert!(
        ChartSettings {
            panel: &mut panel,
            spec: &spec
        }
        .history_csv()
        .unwrap()
        .contains(",1,,,,0,")
    );

    for generation in [8, 8] {
        source.push(&acquired(1, generation, 200));
        source.push(&acquired(2, generation, 201));
        let latest = acquired(2, generation, 201);
        assert_eq!(source.read(&latest, &mut fast).len(), 33);
        assert_eq!(source.read(&latest, &mut slow).len(), 33);
    }
}

#[test]
fn history_windows_use_source_or_model_time_and_warm_filters() {
    use crate::client::ObservationHistory;
    let mut source = ObservationHistory::default();
    let sample = |n| {
        let mut f = frame(n, n, n as i64 * 100_000_000);
        f.bytes = Arc::new(SampleBytes::new(
            [n as f32, 1.]
                .into_iter()
                .flat_map(f32::to_le_bytes)
                .collect(),
        ));
        f
    };
    source.retain_window(10., true, None);
    for i in 0..=5100 {
        source.push(&sample(i));
    }
    let live = sample(5100);
    let mut device = source.clone();
    device.retain_window(10., true, None);
    assert_eq!(device.before(&live, None).len(), 100 * 25);
    source.retain_window(10., false, Some(0.002));
    assert_eq!(source.before(&live, None).len(), 5000 * 25);
    source.retain_window(10., true, Some(0.002));
    assert_eq!(source.before(&live, None).len(), 5000 * 25);
    let mut snap = snapshot(live.clone());
    snap.history.insert(live.source, Arc::new(source));
    let mut spec = spec();
    spec.history_capacity = 2048;
    let mut fast = TimeSeriesPanel::new(&spec);
    fast.presentation.time_window_seconds = 0.2;
    fast.update(&snap, &spec);
    assert_eq!(fast.history.len(), 3);
    spec.sample_period_seconds = Some(0.002);
    let mut simulated = TimeSeriesPanel::new(&spec);
    simulated.update(&snap, &spec);
    assert_eq!(simulated.history.len(), 5001);
    let mut analysis = TimeSeriesPanel::new(&spec);
    analysis.presentation.time_window_seconds = 0.004;
    analysis.presentation.graph = AnalysisGraph {
        stages: [Operation::Mean, Operation::Mean],
        window: 2,
    };
    analysis.update(&snap, &spec);
    assert_eq!(analysis.history.len(), 5);
    assert_eq!(analysis.history[2].values[0], 5097.);
}
