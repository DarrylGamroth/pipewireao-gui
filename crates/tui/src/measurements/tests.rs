use super::*;
use crate::mirrors::tests::{model_with_sources, publish_array};
use pipewireao_gui::{
    client::{AdapterRequest, ClientModel, NdArrayElementType, NodeIdentity, SampleHeader},
    operator_view::parse_and_validate,
};
use ratatui::{Terminal, backend::TestBackend};

const SCHEMA: &str = "test-measurements/1";

fn measurements() -> Measurements {
    let document = parse_and_validate(
        r#"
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
"#,
        crate::VIEW_LIMITS,
    )
    .unwrap();
    let mut measurements = Measurements::new(Some(&document));
    measurements.slots = 2;
    measurements
}

fn observe(measurements: &mut Measurements, model: &mut ClientModel) -> Vec<AdapterRequest> {
    let requests: Vec<_> = measurements
        .observe(model.snapshot(), measurements.visible())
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

#[test]
fn configured_plots_share_bounded_history_and_release_it_when_hidden() {
    let mut measurements = measurements();
    let new_model = || model_with_sources([("rms", "measurements"), ("slopes", "measurements")]);
    let (mut model, [rms, slopes]) = new_model();
    assert_eq!(measurements.visible(), [0, 1]);
    assert_eq!(observe(&mut measurements, &mut model).len(), 2);
    for sequence in 1..=3 {
        sample(&mut model, rms, sequence, &[sequence as f32, 4.0]);
        measurements.ingest(model.snapshot(), &[0, 1]);
    }
    sample(&mut model, slopes, 1, &[0.25, -0.25]);
    measurements.ingest(model.snapshot(), &[0, 1]);
    let plot = measurements.views[0].measurement_plot().unwrap();
    assert_eq!(
        plot.points().collect::<Vec<_>>(),
        [(1., &[2., 4.][..]), (2., &[3., 4.][..])]
    );

    let mut terminal = Terminal::new(TestBackend::new(160, 36)).unwrap();
    let frame = terminal
        .draw(|frame| {
            draw(
                frame,
                frame.area(),
                &measurements,
                &mut MouseTargets::default(),
            );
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
            .any(|cell| cell.fg == Color::LightRed)
    );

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
    sample(&mut model, rms, 4, &[4., 5.]);
    measurements.ingest(model.snapshot(), &[0, 1]);
    assert_eq!(
        measurements.views[0]
            .measurement_plot()
            .unwrap()
            .points()
            .next(),
        Some((0., &[4., 5.][..]))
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
        equalize_ranges(&mut ranges, chart);
        let [[xmin, xmax], [ymin, ymax]] = ranges;
        let aspect = f64::from(chart.width - 1) / (2. * f64::from(chart.height - 1));
        assert!(((xmax - xmin) / (ymax - ymin) - aspect).abs() < 1.0e-9);
        assert!(xmin <= -1. && xmax >= 1. && ymin <= -1. && ymax >= 1.);
    }
}

#[test]
fn selector_moves_out_of_the_way_without_retiring_visible_plots() {
    let area = Rect::new(0, 0, 120, 32);
    let mut app = crate::app::App::new(None, None);
    app.measurements = measurements();
    app.show_page(crate::app::Page::Measurements);
    let (mut model, _) = model_with_sources([("rms", "measurements"), ("slopes", "measurements")]);
    let [plots, selector] = regions(area, app.measurements.selector_visible());
    assert_eq!(plots.right(), selector.left());
    assert_eq!(selector.right(), area.right());
    assert_eq!(observe(&mut app.measurements, &mut model).len(), 2);

    app.key(crossterm::event::KeyCode::Char('s'));
    assert_eq!(regions(area, app.measurements.selector_visible())[0], area);
    assert!(observe(&mut app.measurements, &mut model).is_empty());
    assert_eq!(app.measurements.visible(), [0, 1]);

    let mut terminal = Terminal::new(TestBackend::new(area.width, area.height)).unwrap();
    let mut mouse = MouseTargets::default();
    terminal
        .draw(|frame| mouse = crate::view::draw(frame, &mut app))
        .unwrap();
    let (button, _) = mouse
        .buttons
        .iter()
        .find(|(_, button)| matches!(button, crate::mouse::Button::ToggleMeasurementSelector))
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
    assert!(app.measurements.selector_visible());
    assert_eq!(app.measurements.visible(), [0, 1]);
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
        ([-0.042, 0.042], 40, 10, false, vec!["-0.04", "0", "0.04"]),
        ([39.4, 592.], 32, 10, false, vec!["100", "300", "500"]),
        ([0., 1.62], 42, 42, true, vec!["0", "1"]),
    ] {
        let mut ticks = ticks(bounds, extent, width, horizontal);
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
