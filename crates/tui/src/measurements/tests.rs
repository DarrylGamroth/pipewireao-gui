use super::*;
use crate::{
    mirrors::tests::{model_with_sources, publish_array},
    mouse::MouseTargets,
};
use pipewireao_gui::{
    client::{AdapterRequest, ClientModel, NdArrayElementType, NodeIdentity, SampleHeader},
    operator_view::parse_and_validate,
};
use ratatui::{Terminal, backend::TestBackend};

const SCHEMA: &str = "test-measurements/1";

pub(crate) fn measurements() -> Measurements {
    measurements_with_xy_units(["detector pixel"; 2])
}

fn measurements_with_xy_units([x_units, y_units]: [&str; 2]) -> Measurements {
    let document = parse_and_validate(
        &r#"
schema_version: 11
view:
  - id: rms
    kind: time_series
    title: Wavefront RMS
    expected_schema: test-measurements/1
    source: { node_name: rms, media_name: measurements }
    channels: [{ index: 0, title: Corrected }, { index: 1, title: Uncorrected atmosphere RMS }]
    units: nm OPD
    time_axis_title: Simulation time (s)
    y_axis_title: Pupil OPD RMS
    history_capacity: 2
  - id: slopes
    kind: time_series
    title: WFS mean slopes · X–Y
    expected_schema: test-measurements/1
    source: { node_name: slopes, media_name: measurements }
    channels: [{ index: 0, title: X }, { index: 1, title: Y }]
    units: detector pixel
    xy_axes:
      x_index: 0
      y_index: 1
      x_axis_title: Mean X slope
      y_axis_title: Mean Y slope
      x_units: detector pixel
      y_units: detector pixel
      equal_axes: true
  - id: closed
    kind: time_series
    title: Hidden on start
    expected_schema: test-measurements/1
    source: { node_name: rms, media_name: measurements }
    channels: [{ index: 0, title: Corrected }]
    units: nm OPD
    egui: { open_on_start: false }
"#
        .replace("x_units: detector pixel", &format!("x_units: {x_units}"))
        .replace("y_units: detector pixel", &format!("y_units: {y_units}")),
        crate::VIEW_LIMITS,
    )
    .unwrap();
    Measurements::new(Some(&document))
}

fn visible(measurements: &Measurements) -> Vec<usize> {
    (0..measurements.panel_count())
        .filter(|&index| measurements.panel_open(index))
        .collect()
}

fn observe(measurements: &mut Measurements, model: &mut ClientModel) -> Vec<AdapterRequest> {
    let requests: Vec<_> = measurements
        .observe(model.snapshot(), visible(measurements))
        .into_iter()
        .flat_map(|intent| model.reduce_intent(intent))
        .collect();
    for request in &requests {
        model.adapter_submission_succeeded(request);
    }
    requests
}

fn sample(model: &mut ClientModel, source: NodeIdentity, sequence: u64, values: &[f32]) {
    publish_array(
        model,
        source,
        SCHEMA,
        sequence,
        Some(SampleHeader {
            sequence,
            timestamp_nanoseconds: Some(sequence as i64 * 1_000_000_000),
            flags: 0,
            offset: 0,
            discontinuity: false,
            corrupted: false,
        }),
        NdArrayElementType::F32Le,
        values.iter().copied().flat_map(f32::to_le_bytes).collect(),
    );
}

fn choose_setting(measurements: &mut Measurements, snapshot: &ClientSnapshot, query: &str) {
    measurements.settings = Some(settings::Settings::default());
    let keys = [KeyCode::Char('/')]
        .into_iter()
        .chain(query.chars().map(KeyCode::Char))
        .chain([KeyCode::Enter, KeyCode::Enter]);
    for key in keys {
        assert!(measurements.settings_key(key, snapshot));
    }
}

fn type_setting(measurements: &mut Measurements, snapshot: &ClientSnapshot, value: &str) {
    for key in value.chars().map(KeyCode::Char).chain([KeyCode::Enter]) {
        assert!(measurements.settings_key(key, snapshot));
    }
}

#[test]
fn runtime_chart_reserves_configured_non_chart_ids() {
    let document = parse_and_validate(
        r#"
schema_version: 11
view:
  - id: runtime-chart-1
    kind: ndarray
    title: Detector
    source: { node_name: camera, media_name: pixels }
"#,
        crate::VIEW_LIMITS,
    )
    .unwrap();
    let (model, _) = model_with_sources([("slopes", "measurements")]);
    let snapshot = model.snapshot();
    let (source, _) = ChartSource::choices(snapshot).pop().unwrap();
    let mut plots = Measurements::new(Some(&document));
    let i = plots
        .create_chart(ChartKind::Time, source, snapshot)
        .unwrap();
    assert_eq!(plots.chart(i).id(), "runtime-chart-2");

    // A saved chart can predate a new instrument binding with the same ID.
    let display = plots.chart(i).saved_charts();
    let mut fresh = Measurements::new(Some(&document));
    fresh.restore_views(
        &[
            ("runtime-chart-1".into(), display.clone()),
            ("runtime-chart-2".into(), display),
        ]
        .into(),
    );
    assert_eq!(fresh.panel_count(), 1);
    assert_eq!(fresh.chart(0).id(), "runtime-chart-2");
}

#[test]
fn runtime_xy_chart_edits_persistence_restores_and_releases_the_last_observation() {
    let (model, _) = model_with_sources([("slopes", "measurements")]);
    let snapshot = model.snapshot();
    let mut plots = Measurements::default();
    let (source, _) = ChartSource::choices(snapshot).pop().unwrap();
    let i = plots.create_chart(ChartKind::Xy, source, snapshot).unwrap();
    assert!(plots.removable(i));
    assert!(!plots.can_add_view(i));
    plots.select(i);
    choose_setting(&mut plots, snapshot, "Persistence");
    type_setting(&mut plots, snapshot, "101");
    assert!(plots.settings.as_ref().unwrap().entering_text());
    choose_setting(&mut plots, snapshot, "Persistence");
    type_setting(&mut plots, snapshot, "64");
    choose_setting(&mut plots, snapshot, "Chart name");
    type_setting(&mut plots, snapshot, "Tracked slope");
    let saved = [(
        plots.chart(i).id().to_owned(),
        plots.chart(i).saved_charts(),
    )]
    .into();
    let mut fresh = Measurements::default();
    fresh.restore_views(&saved);
    assert_eq!(fresh.chart(0).title(), "Tracked slope");
    assert_eq!(fresh.panel_count(), 1);
    assert_eq!(
        fresh
            .chart_mut(0)
            .chart_settings()
            .unwrap()
            .presentation()
            .persistence,
        64
    );
    assert!(
        plots
            .observe(snapshot, vec![i])
            .iter()
            .any(|intent| matches!(intent, ClientIntent::RequestObservation { .. }))
    );
    assert_eq!(plots.remove_view(i).unwrap().instance, 0);
    assert!(!plots.selected_is_open());
    assert!(
        plots
            .observe(snapshot, vec![])
            .iter()
            .any(|intent| matches!(intent, ClientIntent::StopObservation { .. }))
    );
    assert!(plots.observe(snapshot, vec![]).is_empty());
}

#[test]
fn linked_cursor_follows_source_time_and_csv_export_preserves_existing_files() {
    let mut plots = measurements();
    let (mut model, [rms, slopes]) =
        model_with_sources([("rms", "measurements"), ("slopes", "measurements")]);
    observe(&mut plots, &mut model);
    for sequence in 1..=2 {
        sample(&mut model, rms, sequence, &[2., 3.]);
        sample(&mut model, slopes, sequence, &[-0.25, 0.5]);
        plots.ingest(model.snapshot(), &[0, 1]);
    }
    let snapshot = model.snapshot();
    for index in [0, 1] {
        plots.select(index);
        choose_setting(&mut plots, snapshot, "Link cursor");
    }
    choose_setting(&mut plots, snapshot, "Seconds before latest");
    type_setting(&mut plots, snapshot, "1");
    for index in [0, 1] {
        assert_eq!(
            plots
                .chart_mut(index)
                .chart_settings()
                .unwrap()
                .cursor_age(),
            Some(1.)
        );
        let mut terminal = Terminal::new(TestBackend::new(96, 32)).unwrap();
        let frame = terminal
            .draw(|f| plots.draw_panel(f, f.area(), index, Default::default()))
            .unwrap();
        let text: String = frame.buffer.content.iter().map(|c| c.symbol()).collect();
        assert!(text.contains("cursor 0.000000 s"), "{text}");
    }
    let temporary = tempfile::tempdir().unwrap();
    let path = temporary.path().join("samples.csv");
    choose_setting(&mut plots, snapshot, "CSV path");
    type_setting(&mut plots, snapshot, path.to_str().unwrap());
    let csv = std::fs::read_to_string(&path).unwrap();
    assert!(
        csv.ends_with("1000000000,0,-0.25,0.5\n2000000000,1,-0.25,0.5\n"),
        "{csv}"
    );
    plots.select(0);
    choose_setting(&mut plots, snapshot, "CSV path");
    type_setting(&mut plots, snapshot, path.to_str().unwrap());
    assert!(plots.settings.as_ref().unwrap().entering_text());
    assert_eq!(std::fs::read_to_string(path).unwrap(), csv);
}

#[test]
fn chart_settings_edit_xy_bounds_and_history_with_shared_validation() {
    let mut measurements = measurements();
    measurements.select(1);
    let (mut model, [_, slopes]) =
        model_with_sources([("rms", "measurements"), ("slopes", "measurements")]);
    observe(&mut measurements, &mut model);
    sample(&mut model, slopes, 1, &[0.25, -0.5]);
    measurements.ingest(model.snapshot(), &[0, 1]);
    choose_setting(&mut measurements, model.snapshot(), "Center on zero");
    assert_eq!(
        measurements.views[1].chart_settings().unwrap().range(),
        Some([[-0.25, 0.25], [-0.5, 0.5]])
    );
    choose_setting(&mut measurements, model.snapshot(), "X minimum");
    type_setting(&mut measurements, model.snapshot(), "2");
    assert!(measurements.settings.as_ref().unwrap().entering_text());
    measurements.settings_key(KeyCode::Esc, model.snapshot());
    choose_setting(&mut measurements, model.snapshot(), "X minimum");
    type_setting(&mut measurements, model.snapshot(), "-1");
    choose_setting(&mut measurements, model.snapshot(), "equal axis scale");
    choose_setting(&mut measurements, model.snapshot(), "X label");
    type_setting(&mut measurements, model.snapshot(), "Cross-axis slope");
    choose_setting(&mut measurements, model.snapshot(), "X units");
    type_setting(&mut measurements, model.snapshot(), "px");
    assert_eq!(
        measurements.views[1]
            .chart_settings()
            .unwrap()
            .axes()
            .unwrap()
            .x_units,
        "detector pixel"
    );
    choose_setting(&mut measurements, model.snapshot(), "Time window");
    type_setting(&mut measurements, model.snapshot(), "3");
    let settings = measurements.views[1].chart_settings().unwrap();
    assert_eq!(settings.presentation().time_window_seconds, 3.);
    assert!(!settings.equal_axes());
    assert_eq!(settings.range(), Some([[-1., 0.25], [-0.5, 0.5]]));
    assert_eq!(settings.axes().unwrap().x_axis_title, "Cross-axis slope");
    assert_eq!(settings.retained_frames().0, 1);
    choose_setting(&mut measurements, model.snapshot(), "Pause history");
    sample(&mut model, slopes, 2, &[0.0, -0.5]);
    measurements.ingest(model.snapshot(), &[1]);
    assert_eq!(
        measurements.views[1]
            .chart_settings()
            .unwrap()
            .retained_frames()
            .0,
        1
    );
    choose_setting(
        &mut measurements,
        model.snapshot(),
        "Keep history in background",
    );
    assert_eq!(measurements.observed_plots(Vec::new()), [0]);
    choose_setting(&mut measurements, model.snapshot(), "Clear history");
    measurements.ingest(model.snapshot(), &[1]);
    assert_eq!(
        measurements.views[1]
            .chart_settings()
            .unwrap()
            .retained_frames()
            .0,
        0
    );
    measurements.toggle_selected();
    assert_eq!(measurements.observed_plots(Vec::new()), [0]);
}

#[test]
fn off_page_charts_keep_samples_without_starting_closed_charts() {
    let mut charts = measurements();
    let (mut model, [rms, slopes]) =
        model_with_sources([("rms", "measurements"), ("slopes", "measurements")]);
    observe(&mut charts, &mut model);
    for seq in 1..=2 {
        sample(&mut model, rms, seq, &[1., 2.]);
        sample(&mut model, slopes, seq, &[0.25, -0.5]);
        let active = charts.observed_plots(if seq == 1 { vec![0] } else { vec![] });
        assert_eq!(active, [0, 1]);
        charts.ingest(model.snapshot(), &active);
    }
    for index in 0..2 {
        assert_eq!(
            charts
                .chart_mut(index)
                .chart_settings()
                .unwrap()
                .retained_frames()
                .0,
            2
        );
    }
    charts.set_open(0, false);
    assert_eq!(charts.observed_plots(vec![]), [1]);
    charts
        .chart_mut(0)
        .chart_settings()
        .unwrap()
        .activate(pipewireao_gui::view_panel::ChartSetting::RecordHidden);
    assert_eq!(charts.observed_plots(vec![]), [0, 1]);
}

#[test]
fn chart_settings_change_channels_and_return_to_the_configured_source() {
    let mut measurements = measurements();
    let (model, _) = model_with_sources([("rms", "measurements"), ("slopes", "measurements")]);
    let snapshot = model.snapshot();
    choose_setting(&mut measurements, snapshot, "Show Corrected");
    choose_setting(&mut measurements, snapshot, "Add channel");
    choose_setting(&mut measurements, snapshot, "Channel 3 index");
    type_setting(&mut measurements, snapshot, "5");
    choose_setting(&mut measurements, snapshot, "Channel 3 label");
    type_setting(&mut measurements, snapshot, "Test sample");
    choose_setting(&mut measurements, snapshot, "Units");
    type_setting(&mut measurements, snapshot, "nm");
    let chart = measurements.views[0].chart_settings().unwrap();
    assert_eq!(chart.presentation().selected_channels, [false, true, true]);
    assert_eq!(
        (
            chart.channels()[2].index,
            chart.channels()[2].title.as_str()
        ),
        (5, "Test sample")
    );
    assert_eq!(chart.units(), "nm");
    choose_setting(&mut measurements, snapshot, "Remove channel 2");
    assert_eq!(
        measurements.views[0]
            .chart_settings()
            .unwrap()
            .channels()
            .len(),
        2
    );
    choose_setting(&mut measurements, snapshot, "Ndarray source");
    type_setting(&mut measurements, snapshot, "slopes");
    assert_eq!(
        measurements.views[0]
            .chart_settings()
            .unwrap()
            .presentation()
            .selected_source
            .as_ref()
            .unwrap()
            .name,
        "slopes"
    );
    choose_setting(&mut measurements, snapshot, "Reload source");
    choose_setting(&mut measurements, snapshot, "Ndarray source");
    type_setting(&mut measurements, snapshot, "configured");
    assert!(
        measurements.views[0]
            .chart_settings()
            .unwrap()
            .presentation()
            .selected_source
            .is_none()
    );
}

#[test]
fn source_picker_keeps_the_binding_until_a_live_choice_is_confirmed() {
    let mut charts = measurements();
    let (model, _) = model_with_sources([
        ("rms", "measurements"),
        ("slopes", "calibrated"),
        ("slopes", "raw"),
    ]);
    let snapshot = model.snapshot();
    let mut terminal = Terminal::new(TestBackend::new(40, 12)).unwrap();
    let mut screen = |charts: &mut Measurements| -> String {
        terminal
            .draw(|frame| {
                charts.draw_settings(frame, frame.area());
            })
            .unwrap()
            .buffer
            .content
            .iter()
            .map(|cell| cell.symbol())
            .collect()
    };
    choose_setting(&mut charts, snapshot, "Ndarray source");
    let list = screen(&mut charts);
    assert_eq!(list.matches("rms").count(), 1);
    assert!(list.contains("✓ rms (configured)"));
    assert!(list.contains("slopes · calibrated") && list.contains("slopes · raw"));
    for key in [KeyCode::Down, KeyCode::Char('q'), KeyCode::Enter] {
        assert!(charts.settings_key(key, snapshot));
    }
    assert!(screen(&mut charts).contains("No matching choices"));
    charts.settings_key(KeyCode::Esc, snapshot);
    assert!(charts.settings.as_ref().unwrap().input_mode().is_none());
    assert!(
        charts.views[0]
            .chart_settings()
            .unwrap()
            .presentation()
            .selected_source
            .is_none()
    );

    choose_setting(&mut charts, snapshot, "Ndarray source");
    charts.settings_key(KeyCode::End, snapshot);
    charts.settings_key(KeyCode::Enter, &ClientSnapshot::default());
    assert!(screen(&mut charts).contains("Source unavailable"));
    assert!(
        charts.views[0]
            .chart_settings()
            .unwrap()
            .presentation()
            .selected_source
            .is_none()
    );

    // A replacement can reuse the same object ID on a registry without serials.
    choose_setting(&mut charts, snapshot, "Ndarray source");
    charts.settings_key(KeyCode::End, snapshot);
    let mut reused = snapshot.clone();
    reused.nodes[2].media_name = "unrelated".into();
    charts.settings_key(KeyCode::Enter, &reused);
    assert!(screen(&mut charts).contains("Source unavailable"));

    choose_setting(&mut charts, snapshot, "Ndarray source");
    type_setting(&mut charts, snapshot, "raw slopes");
    let settings = charts.views[0].chart_settings().unwrap();
    let selected = settings.presentation().selected_source.as_ref().unwrap();
    assert_eq!((&*selected.name, &*selected.media_name), ("slopes", "raw"));
}

#[test]
fn published_channels_can_be_selected_by_title_for_histories_and_axes() {
    use pipewireao_gui::client::{
        AdapterEvent, GraphSnapshot, NDARRAY_CHANNELS_PROPERTY, PortDirection, PortSnapshot,
    };
    let mut charts = measurements();
    let (mut model, ids) =
        model_with_sources([("rms", "measurements"), ("slopes", "measurements")]);
    let mut snapshot = GraphSnapshot {
        connection_status: model.snapshot().connection_status,
        nodes: model.snapshot().nodes.clone(),
        ..GraphSnapshot::default()
    };
    let sources = ids.map(|id| {
        NodeIdentity::with_object_serial(
            id.connection_generation,
            id.object_id,
            Some(100 + id.object_id),
        )
    });
    for (node, id) in snapshot.nodes.iter_mut().zip(sources) {
        node.identity = Some(id);
        snapshot.ports.push(PortSnapshot {
            id: 100 + id.object_id,
            object_serial: Some(200 + id.object_id),
            node_id: id.object_id,
            name: "values".into(),
            direction: PortDirection::Output,
        });
        std::sync::Arc::make_mut(&mut node.info_properties).insert(
            NDARRAY_CHANNELS_PROPERTY.into(),
            serde_json::json!({"version":1,"outputs":[{
            "port":"values","schema":SCHEMA,"element_type":18,"layout":1,"shape":[3],
            "channels":[
                {"name":"first","index":0,"title":"First","units":"nm"},
                {"name":"second","index":1,"title":"Second","units":"nm"},
                {"name":"third","index":2,"title":"Third","units":"nm"}
            ]}]})
            .to_string(),
        );
    }
    model.reduce_event(AdapterEvent::Graph {
        generation: ids[0].connection_generation,
        revision: 2,
        snapshot,
    });
    observe(&mut charts, &mut model);
    for source in sources {
        sample(&mut model, source, 1, &[2., 5., 7.]);
    }
    let snapshot = model.snapshot();
    charts.ingest(snapshot, &[0, 1]);
    for (panel, label) in [(0, "Channel 1"), (1, "X channel")] {
        charts.select(panel);
        choose_setting(&mut charts, snapshot, label);
        assert_eq!(
            charts.settings.as_ref().unwrap().input_mode(),
            Some(crate::settings::InputMode::Choices),
            "{label}"
        );
        type_setting(&mut charts, snapshot, "Third");
        let settings = charts.views[panel].chart_settings().unwrap();
        assert_eq!(settings.channels()[0].title, "Third");
        assert_eq!(settings.channels()[1].title, "Second");
        if panel == 1 {
            let axes = settings.axes().unwrap();
            assert_eq!((axes.x_index, axes.y_index), (2, 1));
        }
    }
}

#[test]
fn configured_axes_offer_only_distinct_channel_indices() {
    let document = parse_and_validate(
        r#"
schema_version: 11
view:
  - id: slopes
    kind: time_series
    title: Slopes
    expected_schema: test-measurements/1
    source: { node_name: slopes, media_name: measurements }
    channels: [{index: 0, title: Tip}, {index: 1, title: Tilt}, {index: 2, title: Focus}]
    units: nm
    xy_axes: {x_index: 0, y_index: 1, x_axis_title: X, y_axis_title: Y, x_units: nm, y_units: nm}
"#,
        crate::VIEW_LIMITS,
    )
    .unwrap();
    let mut charts = Measurements::new(Some(&document));
    let snapshot = ClientSnapshot::default();
    choose_setting(&mut charts, &snapshot, "X channel");
    type_setting(&mut charts, &snapshot, "Tilt");
    assert!(charts.settings.as_ref().unwrap().entering_text());
    charts.settings_key(KeyCode::Esc, &snapshot);
    for (label, value) in [("X channel", "Focus"), ("Y channel", "Tip")] {
        choose_setting(&mut charts, &snapshot, label);
        type_setting(&mut charts, &snapshot, value);
    }
    let settings = charts.views[0].chart_settings().unwrap();
    let axes = settings.axes().unwrap();
    assert_eq!((axes.x_index, axes.y_index), (2, 0));
    assert_eq!((&*axes.x_axis_title, &*axes.y_axis_title), ("Focus", "Tip"));
}

#[test]
fn xy_settings_rebind_raw_axes_and_restore_the_configured_source() {
    let mut charts = measurements();
    charts.select(1);
    let (model, _) = model_with_sources([("rms", "measurements"), ("slopes", "measurements")]);
    let snapshot = model.snapshot();

    choose_setting(&mut charts, snapshot, "Ndarray source");
    type_setting(&mut charts, snapshot, "rms");
    choose_setting(&mut charts, snapshot, "Y source index");
    type_setting(&mut charts, snapshot, "2");
    choose_setting(&mut charts, snapshot, "X source index");
    type_setting(&mut charts, snapshot, "1");
    choose_setting(&mut charts, snapshot, "Y label");
    type_setting(&mut charts, snapshot, "Residual");
    choose_setting(&mut charts, snapshot, "Y units");
    type_setting(&mut charts, snapshot, "nm OPD");
    let settings = charts.views[1].chart_settings().unwrap();
    let axes = settings.axes().unwrap();
    assert_eq!((axes.x_index, axes.y_index), (1, 2));
    assert_eq!(
        (&*axes.y_axis_title, &*axes.y_units),
        ("Residual", "nm OPD")
    );

    choose_setting(&mut charts, snapshot, "Ndarray source");
    type_setting(&mut charts, snapshot, "configured");
    let settings = charts.views[1].chart_settings().unwrap();
    let axes = settings.axes().unwrap();
    assert_eq!((axes.x_index, axes.y_index), (0, 1));
    assert_eq!(axes.y_units, "detector pixel");
}

#[test]
fn chart_settings_draw_in_the_sidebar_and_follow_the_selected_chart() {
    let mut app = crate::app::App::new(None, None);
    app.measurements = measurements();
    app.show_page(crate::app::Page::Measurements);
    app.key(KeyCode::Char('s'));
    let mut terminal = Terminal::new(TestBackend::new(132, 36)).unwrap();
    let mut mouse = MouseTargets::default();
    let rendered = terminal
        .draw(|frame| mouse = crate::view::draw(frame, &mut app))
        .unwrap();
    let text: String = rendered
        .buffer
        .content
        .iter()
        .map(|cell| cell.symbol())
        .collect();
    for label in [
        "Settings · Wavefront RMS",
        "Search settings",
        "Source",
        "Channels",
        "History",
        "Metadata",
        "Details",
    ] {
        assert!(text.contains(label), "missing {label}");
    }
    let (_, second) = mouse.tiles[1];
    assert!(mouse.handle(
        &mut app,
        crossterm::event::MouseEvent {
            kind: crossterm::event::MouseEventKind::Down(crossterm::event::MouseButton::Left),
            column: second.x,
            row: second.y,
            modifiers: crossterm::event::KeyModifiers::empty(),
        }
    ));
    assert_eq!(app.measurements.selected, 1);
    let rendered = terminal
        .draw(|frame| mouse = crate::view::draw(frame, &mut app))
        .unwrap();
    let text: String = rendered
        .buffer
        .content
        .iter()
        .map(|cell| cell.symbol())
        .collect();
    for label in [
        "Settings · WFS mean slopes",
        "X/Y axes",
        "Plot range",
        "Equal axis scale",
    ] {
        assert!(text.contains(label), "missing {label}");
    }
    assert!(!mouse.settings.is_empty());
    app.key(KeyCode::Esc);
    assert!(app.measurements.settings.is_none());
    assert!(app.workspace.visible());
}

#[test]
fn xy_history_dims_old_cells_and_marks_the_latest_sample() {
    let mut measurements = measurements();
    let (mut model, [_, slopes]) =
        model_with_sources([("rms", "measurements"), ("slopes", "measurements")]);
    observe(&mut measurements, &mut model);
    for sequence in 1..=3 {
        sample(
            &mut model,
            slopes,
            sequence,
            &[sequence as f32, sequence as f32],
        );
        measurements.ingest(model.snapshot(), &[0, 1]);
    }
    let mut terminal = Terminal::new(TestBackend::new(82, 36)).unwrap();
    let frame = terminal
        .draw(|frame| measurements.draw_panel(frame, frame.area(), 1, Default::default()))
        .unwrap();
    let cells = &frame.buffer.content;
    let [r, g, b, _] = channel_color(1).to_array();
    assert!(cells.iter().any(|c| c.fg == Color::Rgb(r, g, b)));
    assert!(
        cells
            .iter()
            .any(|c| matches!(c.fg, Color::Rgb(_, _, blue) if blue > b / 3 && blue < b / 3 * 2))
    );
    assert!(
        cells
            .iter()
            .any(|c| c.fg == rgb(channel_color(0).to_array()))
    );
}

#[test]
fn configured_plots_share_bounded_history_and_release_it_when_hidden() {
    let mut measurements = measurements();
    let new_model = || model_with_sources([("rms", "measurements"), ("slopes", "measurements")]);
    let (mut model, [rms, slopes]) = new_model();
    assert_eq!(visible(&measurements), [0, 1]);
    assert_eq!(observe(&mut measurements, &mut model).len(), 2);
    for sequence in 1..=3 {
        sample(&mut model, rms, sequence, &[sequence as f32, 4.0]);
        measurements.ingest(model.snapshot(), &[0, 1]);
    }
    sample(&mut model, slopes, 1, &[0.25, -0.25]);
    measurements.ingest(model.snapshot(), &[0, 1]);
    let plot = measurements.views[0].measurement_plot().unwrap();
    assert_eq!(plot.time_bounds, [1., 2.]);
    assert_eq!(
        plot.points().collect::<Vec<_>>(),
        [(1., &[2., 4.][..]), (2., &[3., 4.][..])]
    );

    let mut terminal = Terminal::new(TestBackend::new(160, 36)).unwrap();
    let frame = terminal
        .draw(|frame| {
            let panels =
                Layout::horizontal([Constraint::Fill(1), Constraint::Fill(1)]).split(frame.area());
            for index in visible(&measurements) {
                measurements.draw_panel(frame, panels[index], index, Default::default());
            }
        })
        .unwrap();
    let rendered: String = frame
        .buffer
        .content
        .iter()
        .map(|cell| cell.symbol())
        .collect();
    assert!(rendered.contains("Wavefront RMS") && rendered.contains("WFS mean slopes · X–Y"));
    assert!(rendered.contains("2 samples") && rendered.contains("1 sample"));
    assert!(rendered.contains("Corrected"));
    assert!(rendered.contains("Uncorrected atmosphere RMS"));
    assert!(
        frame
            .buffer
            .content
            .iter()
            .any(|cell| cell.symbol() == ratatui::symbols::DOT
                && cell.fg == rgb(channel_color(0).to_array()))
    );

    for (slot, label) in ["Corrected", "Uncorrected"].into_iter().enumerate() {
        let legend = frame.buffer.content.chunks(160).find_map(|row| {
            let text: String = row.iter().map(|c| c.symbol()).collect();
            let start = text.find(label)?;
            Some(row[text[..start].chars().count()].fg)
        });
        assert_eq!(legend, Some(rgb(channel_color(slot).to_array())));
    }

    measurements.toggle_selected();
    assert!(matches!(
        observe(&mut measurements, &mut model).as_slice(),
        [AdapterRequest::StopObservation { .. }]
    ));
    assert!(measurements.views[0].measurement_plot().is_none());
    assert!(measurements.views[1].measurement_plot().is_some());
    measurements.toggle_selected();
    assert!(matches!(
        observe(&mut measurements, &mut model).as_slice(),
        [AdapterRequest::RequestObservation { source, .. }] if *source == rms
    ));
    assert!(measurements.views[0].measurement_plot().is_none());
    let frame = terminal
        .draw(|frame| {
            let panels =
                Layout::horizontal([Constraint::Fill(1), Constraint::Fill(1)]).split(frame.area());
            for index in visible(&measurements) {
                measurements.draw_panel(frame, panels[index], index, Default::default());
            }
        })
        .unwrap();
    assert!(
        frame
            .buffer
            .content
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>()
            .contains("Awaiting data")
    );
    sample(&mut model, rms, 4, &[4., 5.]);
    measurements.ingest(model.snapshot(), &[0, 1]);
    assert_eq!(
        measurements.views[0]
            .measurement_plot()
            .unwrap()
            .points()
            .collect::<Vec<_>>(),
        [(0., &[3., 4.][..]), (1., &[4., 5.][..])]
    );

    measurements.disconnect();
    assert!(
        measurements
            .views
            .iter()
            .all(|view| view.measurement_plot().is_none())
    );
    let (mut model, [rms, _]) = new_model();
    assert_eq!(observe(&mut measurements, &mut model).len(), 2);
    sample(&mut model, rms, 20, &[5., 6.]);
    measurements.ingest(model.snapshot(), &[0, 1]);
    assert_eq!(
        measurements.views[0]
            .measurement_plot()
            .unwrap()
            .points()
            .next(),
        Some((0., &[5., 6.][..]))
    );
}

#[test]
fn equal_axes_keep_the_measured_extent_when_the_canvas_resizes() {
    for chart in [Rect::new(0, 0, 84, 20), Rect::new(0, 0, 32, 24)] {
        let mut ranges = [[-1., 1.], [-1., 1.]];
        equalize_ranges(&mut ranges, chart, 1.);
        let [[xmin, xmax], [ymin, ymax]] = ranges;
        let aspect = f64::from(chart.width - 1) / (2. * f64::from(chart.height - 1));
        assert!(((xmax - xmin) / (ymax - ymin) - aspect).abs() < 1.0e-9);
        assert!(xmin <= -1. && xmax >= 1. && ymin <= -1. && ymax >= 1.);
    }
}

#[test]
fn workspace_moves_out_of_the_way_without_retiring_visible_plots() {
    let area = Rect::new(0, 0, 120, 32);
    let mut app = crate::app::App::new(None, None);
    app.measurements = measurements();
    app.show_page(crate::app::Page::Measurements);
    let (mut model, _) = model_with_sources([("rms", "measurements"), ("slopes", "measurements")]);
    let [sidebar, plots] = app.workspace.regions(area);
    assert_eq!(sidebar.right(), plots.left());
    assert_eq!(plots.right(), area.right());
    assert_eq!(observe(&mut app.measurements, &mut model).len(), 2);

    app.key(KeyCode::Char('h'));
    assert_eq!(app.workspace.regions(area)[1], area);
    assert!(observe(&mut app.measurements, &mut model).is_empty());
    assert_eq!(
        crate::view::displayed_panels(area, &app),
        [
            crate::workspace::Panel::Chart(0),
            crate::workspace::Panel::Chart(1)
        ]
    );

    let mut terminal = Terminal::new(TestBackend::new(area.width, area.height)).unwrap();
    let mut mouse = MouseTargets::default();
    terminal
        .draw(|frame| mouse = crate::view::draw(frame, &mut app))
        .unwrap();
    let (button, _) = mouse
        .buttons
        .iter()
        .find(|(_, button)| matches!(button, crate::mouse::Button::Workspace))
        .unwrap();
    mouse.handle(
        &mut app,
        crossterm::event::MouseEvent {
            kind: crossterm::event::MouseEventKind::Down(crossterm::event::MouseButton::Left),
            column: button.x,
            row: button.y,
            modifiers: crossterm::event::KeyModifiers::empty(),
        },
    );
    assert!(app.workspace.visible());
    assert_eq!(
        crate::view::displayed_panels(area, &app),
        [
            crate::workspace::Panel::Chart(0),
            crate::workspace::Panel::Chart(1)
        ]
    );
}

#[test]
fn captions_and_legend_stay_outside_the_graduated_axes() {
    let mut measurements = measurements();
    let (mut model, [rms, slopes]) =
        model_with_sources([("rms", "measurements"), ("slopes", "measurements")]);
    observe(&mut measurements, &mut model);
    for revision in 1..=2 {
        sample(&mut model, rms, revision, &[revision as f32, 4.]);
        sample(&mut model, slopes, revision, &[0.25, -0.25]);
        measurements.ingest(model.snapshot(), &[0, 1]);
    }
    let plot = measurements.views[0].measurement_plot().unwrap();
    for (width, height) in [(42, 24), (73, 36)] {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        let buffer = terminal
            .draw(|frame| draw_plot(frame, frame.area(), &plot))
            .unwrap()
            .buffer;
        let rows: Vec<String> = buffer
            .content
            .chunks(usize::from(width))
            .map(|row| row.iter().map(|cell| cell.symbol()).collect())
            .collect();
        let top_tick = rows.iter().position(|line| line.contains('├')).unwrap();
        let bottom_ticks = rows.iter().position(|line| line.contains('┬')).unwrap();
        assert!(
            rows[..top_tick]
                .iter()
                .any(|line| line.contains("Uncorrected atmosphere RMS"))
        );
        assert!(
            rows[..top_tick]
                .iter()
                .any(|line| line.contains("Pupil OPD RMS (nm OPD)"))
        );
        assert!(rows[bottom_ticks + 2].contains("Simulation time (s)"));
        assert!(rows[bottom_ticks].matches('┬').count() >= 2);
        assert!(
            rows[top_tick..bottom_ticks]
                .iter()
                .filter(|line| line.contains('├'))
                .count()
                > 2
        );
    }
}

#[test]
fn axis_ticks_use_egui_decimals_and_fit_the_terminal() {
    for (bounds, extent, width, horizontal, expected) in [
        ([-0.042, 0.042], 40, 10, false, vec!["-0.04", " 0", " 0.04"]),
        ([39.4, 592.], 32, 10, false, vec![" 100", " 300", " 500"]),
        ([0., 1.62], 42, 42, true, vec![" 0", " 1"]),
    ] {
        let mut ticks = axis_ticks(bounds, extent, width, horizontal, false);
        ticks.sort_by_key(|tick| tick.start);
        for label in expected {
            assert!(
                ticks.iter().any(|tick| tick.label == label),
                "missing {label}"
            );
        }
        assert!(ticks.iter().all(|tick| !tick.label.contains('e')));
        assert!(ticks.windows(2).all(|pair| pair[0].end < pair[1].start));
    }
}

#[test]
fn metre_opd_plot_uses_micrometre_ticks_without_altering_history() {
    let mut measurements = measurements_with_xy_units(["m OPD"; 2]);
    let (mut model, [_, slopes]) =
        model_with_sources([("rms", "measurements"), ("slopes", "measurements")]);
    observe(&mut measurements, &mut model);
    let values = [[-1.2e-6, -1.2e-6], [1.2e-6, 1.2e-6]];
    for (index, value) in values.iter().enumerate() {
        sample(&mut model, slopes, index as u64 + 1, value);
        measurements.ingest(model.snapshot(), &[1]);
    }
    let plot = measurements.views[1].measurement_plot().unwrap();
    assert_eq!(plot.points().last().unwrap().1, &values[1].map(f64::from));

    let mut terminal = Terminal::new(TestBackend::new(100, 40)).unwrap();
    let frame = terminal
        .draw(|frame| measurements.draw_panel(frame, frame.area(), 1, Default::default()))
        .unwrap();
    let rendered: String = frame
        .buffer
        .content
        .iter()
        .map(|cell| cell.symbol())
        .collect();
    assert!(rendered.contains("Mean X slope (µm OPD)"));
    assert!(rendered.contains("Mean Y slope (µm OPD)"));
    assert!(rendered.contains("-1├"));
    assert!(rendered.contains(" 1├"));
    assert!(!rendered.contains("0.000001"));

    measurements.select(1);
    choose_setting(&mut measurements, model.snapshot(), "Center on zero");
    choose_setting(&mut measurements, model.snapshot(), "X maximum (µm OPD)");
    type_setting(&mut measurements, model.snapshot(), "2");
    assert_eq!(
        measurements.views[1]
            .chart_settings()
            .unwrap()
            .range()
            .unwrap()[0][1],
        2.0e-6
    );
}

#[test]
fn equal_axes_share_metric_prefix_and_bounds_accept_each_owners_input_unit() {
    let mut measurements = measurements_with_xy_units(["V", "mV"]);
    let (mut model, [_, slopes]) =
        model_with_sources([("rms", "measurements"), ("slopes", "measurements")]);
    observe(&mut measurements, &mut model);
    sample(&mut model, slopes, 1, &[-1.2e-3, -1.2]);
    measurements.ingest(model.snapshot(), &[1]);
    sample(&mut model, slopes, 2, &[1.2e-3, 1.2]);
    measurements.ingest(model.snapshot(), &[1]);

    let plot = measurements.views[1].measurement_plot().unwrap();
    let MeasurementAxes::Xy {
        x_unit,
        y_unit,
        equal_axes_aspect: Some(aspect),
        ..
    } = plot.axes
    else {
        panic!()
    };
    assert_eq!([x_unit.label(), y_unit.label()], ["mV"; 2]);
    assert_eq!(aspect, 1e-3);

    measurements.select(1);
    choose_setting(&mut measurements, model.snapshot(), "Center on zero");
    choose_setting(&mut measurements, model.snapshot(), "X maximum (mV)");
    type_setting(&mut measurements, model.snapshot(), "2");
    choose_setting(&mut measurements, model.snapshot(), "Y maximum (mV)");
    type_setting(&mut measurements, model.snapshot(), "2");
    let settings = measurements.views[1].chart_settings().unwrap();
    let range = settings.range().unwrap();
    assert_eq!([range[0][1], range[1][1]], [2e-3, 2.0]);
    assert_eq!(settings.presentation().xy_range, Some(range));
}

#[test]
fn pupil_history_legend_keeps_shared_colors_after_reordering() {
    let schema = pipewireao_gui::schemas::PYRAMID_PUPIL_FLUX_ADU_F64_V1;
    let document = parse_and_validate(
        &format!(
            r#"
schema_version: 11
view:
- id: pupils
  kind: time_series
  title: Raw pupil flux
  expected_schema: {schema}
  source: {{node_name: pupils, media_name: measurements}}
  channels: [{{index: 3, title: Pupil 4}}, {{index: 1, title: Pupil 2}}]
  units: ADU per exposure
  history_capacity: 4
"#
        ),
        crate::VIEW_LIMITS,
    )
    .unwrap();
    let mut measurements = Measurements::new(Some(&document));
    let (mut model, [source]) = model_with_sources([("pupils", "measurements")]);
    observe(&mut measurements, &mut model);
    publish_array(
        &mut model,
        source,
        schema,
        1,
        Some(SampleHeader {
            sequence: 1,
            timestamp_nanoseconds: Some(1_000_000_000),
            flags: 0,
            offset: 0,
            discontinuity: false,
            corrupted: false,
        }),
        NdArrayElementType::F64Le,
        [10_f64, 20., 30., 40.]
            .into_iter()
            .flat_map(f64::to_le_bytes)
            .collect(),
    );
    measurements.ingest(model.snapshot(), &[0]);
    let plot = measurements.views[0]
        .measurement_plot()
        .expect("valid four-element F64 pupil frame");
    assert_eq!(plot.points().next().unwrap().1, &[40., 20.]);
    let mut terminal = Terminal::new(TestBackend::new(110, 24)).unwrap();
    let rendered = terminal
        .draw(|frame| measurements.draw_panel(frame, frame.area(), 0, Default::default()))
        .unwrap();
    for index in [3, 1] {
        let [r, g, b] = pipewireao_gui::view_panel::pupil_color(index);
        assert!(
            rendered
                .buffer
                .content
                .iter()
                .any(|cell| cell.symbol() == "P" && cell.fg == Color::Rgb(r, g, b)),
            "missing pupil {} legend color",
            index + 1
        );
    }
}
fn spectrum_chart() -> (Measurements, ClientModel, NodeIdentity) {
    let document = parse_and_validate(
        r#"
schema_version: 11
view:
  - id: vibration
    kind: time_series
    title: Residual tip/tilt PSD
    expected_schema: pipewireao/welch-psd-f64/1
    source: { node_name: residual, media_name: spectrum }
    channels: [{ index: 0, title: X }]
    units: m OPD
"#,
        crate::VIEW_LIMITS,
    )
    .unwrap();
    let mut charts = Measurements::new(Some(&document));
    let (mut model, [source]) = model_with_sources([("residual", "spectrum")]);
    observe(&mut charts, &mut model);
    (charts, model, source)
}

fn publish_spectrum(
    model: &mut ClientModel,
    source: NodeIdentity,
    revision: u64,
    sequence: u64,
    words: [f64; 11],
) {
    publish_array(
        model,
        source,
        pipewireao_gui::schemas::WELCH_PSD_F64_V1,
        revision,
        Some(SampleHeader {
            sequence,
            timestamp_nanoseconds: Some(sequence as i64),
            flags: 0,
            offset: 0,
            discontinuity: false,
            corrupted: false,
        }),
        NdArrayElementType::F64Le,
        words.into_iter().flat_map(f64::to_le_bytes).collect(),
    );
}

#[test]
fn spectrum_redraws_on_idle_and_recovers_on_the_same_subscription() {
    use std::time::{Duration, Instant};

    let (mut charts, mut model, source) = spectrum_chart();
    let mut terminal = Terminal::new(TestBackend::new(100, 30)).unwrap();
    let mut render = |charts: &Measurements| -> String {
        terminal
            .draw(|f| charts.draw_panel(f, f.area(), 0, Default::default()))
            .unwrap()
            .buffer
            .content
            .iter()
            .map(|c| c.symbol())
            .collect()
    };
    let mut send = |charts: &mut Measurements, revision, sequence, values| {
        publish_spectrum(&mut model, source, revision, sequence, values);
        charts.ingest(model.snapshot(), &[0]);
    };

    send(
        &mut charts,
        1,
        99,
        [1000., 4., 2., 8., 1., 4., 0., 1., 0., 4e-18, 1e-18],
    );
    assert!(render(&charts).contains("Peak 250.00 Hz"));
    let idle = Instant::now() + Duration::from_secs(4);
    assert!(charts.expire_spectra(idle));
    assert!(!charts.expire_spectra(idle));
    let stale = render(&charts);
    assert!(stale.contains("Data stale"));
    assert!(!stale.contains("Peak") && !stale.contains("RMS"));

    send(
        &mut charts,
        2,
        0,
        [1000., 4., 2., 8., 0., 1., 0., 1., 0., 0., 0.],
    );
    let warm = render(&charts);
    assert!(warm.contains("Collecting 1/4 samples"));
    assert!(!warm.contains("Data stale") && !warm.contains("Peak"));
    assert!(charts.expire_spectra(Instant::now() + Duration::from_secs(4)));
    assert!(render(&charts).contains("Data stale"));
    send(
        &mut charts,
        3,
        1,
        [1000., 4., 2., 8., 1., 4., 0., 1., 0., 1e-18, 4e-18],
    );
    let resumed = render(&charts);
    assert!(resumed.contains("Peak 500.00 Hz"));
    assert!(!resumed.contains("Data stale") && !resumed.contains("Peak 250.00 Hz"));
}

#[test]
fn spectrum_panel_uses_source_bins_and_keyboard_settings() {
    let (mut charts, mut model, source) = spectrum_chart();
    publish_spectrum(
        &mut model,
        source,
        1,
        1,
        [1000., 4., 2., 8., 1., 4., 0., 1., 0., 4e-18, 1e-18],
    );
    charts.ingest(model.snapshot(), &[0]);
    choose_setting(&mut charts, model.snapshot(), "Amplitude density");
    choose_setting(&mut charts, model.snapshot(), "Maximum (Hz");
    type_setting(&mut charts, model.snapshot(), "300");
    let data = charts.views[0].spectrum_plot().unwrap();
    assert!(data.y_title.starts_with("ASD"));
    assert_eq!(data.traces[0].points.len(), 1);
    let mut terminal = Terminal::new(TestBackend::new(100, 30)).unwrap();
    let rendered = terminal
        .draw(|f| charts.draw_panel(f, f.area(), 0, Default::default()))
        .unwrap();
    let text: String = rendered
        .buffer
        .content
        .iter()
        .map(|cell| cell.symbol())
        .collect();
    for label in ["Frequency (Hz)", "ASD", "250.00 Hz", "31.623 nm OPD RMS"] {
        assert!(text.contains(label), "{label} missing in {text}");
    }
    choose_setting(&mut charts, model.snapshot(), "Reset display");
    assert!(
        charts.views[0]
            .spectrum_plot()
            .unwrap()
            .y_title
            .starts_with("PSD")
    );
    let temporary = tempfile::tempdir().unwrap();
    let path = temporary.path().join("test.csv");
    choose_setting(&mut charts, model.snapshot(), "CSV path");
    type_setting(&mut charts, model.snapshot(), path.to_str().unwrap());
    assert!(
        std::fs::read_to_string(path)
            .unwrap()
            .starts_with("frequency_hz,")
    );
}

#[test]
fn chart_copies_observe_once_retain_distinct_windows_and_rebind_together() {
    let mut plots = measurements();
    let (mut model, [rms, slopes]) =
        model_with_sources([("rms", "measurements"), ("slopes", "measurements")]);
    let copy = plots.add_view(plots.selected).unwrap();
    assert_eq!(
        plots.panel_index(&PanelTab::Instance("rms".into(), 1)),
        Some(copy)
    );
    assert_eq!(plots.observe(model.snapshot(), vec![0, copy]).len(), 1);
    for intent in plots.observe(model.snapshot(), vec![0, copy]) {
        for request in model.reduce_intent(intent) {
            model.adapter_submission_succeeded(&request);
        }
    }
    sample(&mut model, rms, 1, &[3., 5.]);
    plots.ingest(model.snapshot(), &[0, copy]);
    for index in [0, copy] {
        assert!(plots.chart(index).measurement_plot().is_some());
    }
    plots.select(copy);
    choose_setting(&mut plots, model.snapshot(), "Time window");
    type_setting(&mut plots, model.snapshot(), "3");
    assert_eq!(
        plots
            .chart_mut(copy)
            .chart_settings()
            .unwrap()
            .presentation()
            .time_window_seconds,
        3.
    );
    assert_ne!(
        plots
            .chart_mut(0)
            .chart_settings()
            .unwrap()
            .presentation()
            .time_window_seconds,
        3.
    );
    plots.set_open(0, false);
    assert!(
        matches!(plots.observe(model.snapshot(),vec![copy]).as_slice(),[ClientIntent::RequestObservation{source,..}] if *source==rms)
    );
    assert!(plots.chart(0).measurement_plot().is_none());
    assert!(plots.chart(copy).measurement_plot().is_some());
    choose_setting(&mut plots, model.snapshot(), "Ndarray source");
    type_setting(&mut plots, model.snapshot(), "slopes");
    for index in [0, copy] {
        assert!(plots.chart(index).measurement_plot().is_none());
        assert_eq!(
            plots
                .chart_mut(index)
                .chart_settings()
                .unwrap()
                .presentation()
                .selected_source
                .as_ref()
                .unwrap()
                .name,
            "slopes"
        );
    }
    assert!(
        matches!(plots.observe(model.snapshot(),vec![copy]).as_slice(),[ClientIntent::RequestObservation{source,..}] if *source==slopes)
    );
    assert!(matches!(
        plots.observe(model.snapshot(), vec![]).as_slice(),
        [ClientIntent::StopObservation { .. }]
    ));
}

#[test]
fn analysis_renders_both_column_layouts_and_hidden_recording_is_opt_in() {
    let mut ms = measurements();
    let (mut model, [rms, _]) =
        model_with_sources([("rms", "measurements"), ("slopes", "measurements")]);
    observe(&mut ms, &mut model);
    sample(&mut model, rms, 1, &[3., 4.]);
    ms.ingest(model.snapshot(), &[0]);
    let (kind, src, _) = ChartSource::linked(model.snapshot(), ms.chart(0)).remove(0);
    let index = ms.create_chart(kind, src, model.snapshot()).unwrap();
    ms.ingest(model.snapshot(), &[index]);
    for width in [66, 130] {
        let mut term = Terminal::new(TestBackend::new(width, 24)).unwrap();
        let rendered = term
            .draw(|frame| ms.draw_panel(frame, frame.area(), index, Default::default()))
            .unwrap();
        let text = rendered
            .buffer
            .content
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>();
        for expected in ["Mean", "RMS", "3.00000e0", "4.00000e0"] {
            assert!(text.contains(expected), "{expected} missing");
        }
    }
    ms.set_open(index, false);
    assert!(!ms.observed_plots(vec![]).contains(&index));
    ms.chart_mut(index)
        .chart_settings()
        .unwrap()
        .activate(pipewireao_gui::view_panel::ChartSetting::RecordHidden);
    assert_eq!(ms.observed_plots(vec![]), [0, 1, index]);
}

#[test]
fn processing_picker_updates_the_same_recipe_as_the_chart_model() {
    use pipewireao_gui::view_panel::Operation;
    let mut ms = measurements();
    let (model, _) = model_with_sources([("rms", "measurements")]);
    ms.select(0);
    choose_setting(&mut ms, model.snapshot(), "Preset");
    type_setting(&mut ms, model.snapshot(), "Residual RMS");
    let graph = ms
        .chart_mut(0)
        .chart_settings()
        .unwrap()
        .presentation()
        .graph;
    assert_eq!(graph.stages, [Operation::Demean, Operation::Rms]);
    choose_setting(&mut ms, model.snapshot(), "Stage 1");
    type_setting(&mut ms, model.snapshot(), "Absolute value");
    choose_setting(&mut ms, model.snapshot(), "Window (samples)");
    type_setting(&mut ms, model.snapshot(), "31");
    let graph = ms
        .chart_mut(0)
        .chart_settings()
        .unwrap()
        .presentation()
        .graph;
    assert_eq!(graph.stages, [Operation::Absolute, Operation::Rms]);
    assert_eq!(graph.window, 31);
}

#[test]
fn a_sequence_gap_splits_the_time_plot_without_duplicating_the_legend() {
    let mut ms = measurements();
    let (mut model, [rms, _]) =
        model_with_sources([("rms", "measurements"), ("slopes", "measurements")]);
    observe(&mut ms, &mut model);
    for sequence in [1, 4] {
        sample(&mut model, rms, sequence, &[sequence as f32, 4.]);
        ms.ingest(model.snapshot(), &[0]);
    }
    assert_eq!(ms.chart(0).measurement_plot().unwrap().gaps(), [1]);
    let mut term = Terminal::new(TestBackend::new(112, 24)).unwrap();
    let rendered = term
        .draw(|frame| ms.draw_panel(frame, frame.area(), 0, Default::default()))
        .unwrap();
    let text = rendered
        .buffer
        .content
        .iter()
        .map(|cell| cell.symbol())
        .collect::<String>();
    assert!(text.contains("2 samples · 1 gap"));
    assert_eq!(text.matches("Corrected").count(), 1);
    assert_eq!(text.matches("Uncorrected atmosphere RMS").count(), 1);
}
