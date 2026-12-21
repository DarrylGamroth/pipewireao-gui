use super::*;
use crate::mirrors::tests::model_with_sources;
use pipewireao_gui::{
    client::{
        AdapterEvent, AdapterRequest, ClientModel, NdArrayElementType, NdArrayFrameSnapshot,
        NdArrayLayout, NodeIdentity, SampleBytes, SampleHeader, SampleSnapshot,
    },
    operator_view::parse_and_validate,
    schemas::{
        PYRAMID_PUPIL_FLUX_ADU_F64_V1, SHACK_HARTMANN_FLUX_V1, SHACK_HARTMANN_SLOPES_V1,
        SHACK_HARTMANN_VALIDITY_V1,
    },
};
use ratatui::{Terminal, backend::TestBackend};
use std::sync::Arc;

const VIEWS: &str = r#"
schema_version: 11
overlay:
- id: sh
  kind: shack_hartmann_wavefront_sensor
  native_layout:
    expected_schema: raw-u16
    detector_shape: [4, 4]
    subaperture_shape: [2, 2]
    subaperture_origins: [[0, 2], [2, 0]]
  native_products:
    source_group: lenslets
    frame_association: spa_header_sequence
    slope_to_image: [1, 1]
    slope_units: "detector pixel; reference-subtracted centroid"
    flux_display_scale: 0.001
    flux_units: calibrated ADU per exposure
    slopes:
      source: {node_name: slopes, media_name: slopes}
      expected_schema: pipewireao/shack-hartmann-slopes-f32/1
    flux:
      source: {node_name: flux, media_name: flux}
      expected_schema: pipewireao/shack-hartmann-flux-f32/1
    validity:
      source: {node_name: validity, media_name: validity}
      expected_schema: pipewireao/shack-hartmann-validity-bool/1
- id: pyramid
  kind: pyramid_wavefront_sensor
  native_layout:
    kind: pyramid
    expected_schema: raw-u16
    detector_shape: [4, 4]
    pupil_shape: [2, 2]
    pupil_origins: [[0, 0], [0, 2], [2, 0], [2, 2]]
  native_flux:
    source: {node_name: pupils, media_name: flux}
    expected_schema: pipewireao/pyramid-pupil-flux-adu-f64/1
    units: ADC counts
view:
- id: shwfs
  kind: ndarray
  title: SHWFS
  source: {node_name: detector, media_name: pixels}
  overlay: sh
- id: pyramid-detector
  kind: ndarray
  title: Pyramid detector
  source: {node_name: detector, media_name: pixels}
  overlay: pyramid
"#;

pub(crate) fn views() -> OperatorViewDocument {
    parse_and_validate(VIEWS, crate::VIEW_LIMITS).unwrap()
}

fn frame(
    source: NodeIdentity,
    schema: &str,
    shape: Vec<u32>,
    element_type: NdArrayElementType,
    bytes: Vec<u8>,
) -> NdArrayFrameSnapshot {
    NdArrayFrameSnapshot {
        source,
        sample_revision: 1,
        header: Some(SampleHeader {
            sequence: 1,
            timestamp_nanoseconds: Some(20),
            flags: 0,
            offset: 0,
            discontinuity: false,
            corrupted: false,
        }),
        metadata_records: Vec::new(),
        trigger_classification: None,
        optical_classification: None,
        acquisition: None,
        native_rank: shape.len() as u32,
        rows: if shape.len() == 2 { shape[0] } else { 1 },
        columns: *shape.last().unwrap(),
        native_shape: shape,
        element_type,
        layout: NdArrayLayout::RowMajor,
        schema: schema.into(),
        bytes: Arc::new(SampleBytes::new(bytes)),
    }
}

fn observe(wfs: &mut Wfs, model: &mut ClientModel, visible: bool) -> Vec<AdapterRequest> {
    let mut requests = Vec::new();
    for intent in wfs.observe(
        model.snapshot(),
        visible.then_some(wfs.selected()).into_iter().collect(),
    ) {
        for request in model.reduce_intent(intent) {
            model.adapter_submission_succeeded(&request);
            requests.push(request);
        }
    }
    requests
}

fn render(wfs: &mut Wfs, snapshot: &ClientSnapshot) -> String {
    render_size(wfs, snapshot, 110, 24)
}

fn render_size(wfs: &mut Wfs, snapshot: &ClientSnapshot, width: u16, height: u16) -> String {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal
        .draw(|frame| {
            wfs.draw_panel(
                frame,
                frame.area(),
                wfs.selected(),
                snapshot,
                &mut MouseTargets::default(),
                Default::default(),
            )
        })
        .unwrap()
        .buffer
        .content
        .iter()
        .map(|cell| cell.symbol())
        .collect()
}

#[test]
fn subapertures_use_only_matched_products_and_hide_releases_the_group() {
    let mut wfs = Wfs::default();
    wfs.configure(Some(&views()));
    let flux_panel = wfs.add_view(wfs.selected).unwrap();
    wfs.select_sensor(flux_panel);
    assert!(wfs.showing_map());
    wfs.toggle_view();
    wfs.sensors[flux_panel].scale = crate::view::MapScale::Compact;
    let (mut model, [slopes, flux, validity, detector]) = model_with_sources([
        ("slopes", "slopes"),
        ("flux", "flux"),
        ("validity", "validity"),
        ("detector", "pixels"),
    ]);
    assert!(
        render(&mut wfs, &ClientSnapshot::default()).contains("Data unavailable · Geometry only")
    );
    let mut incomplete_sources = model.snapshot().clone();
    incomplete_sources
        .nodes
        .retain(|node| node.name != "validity");
    assert!(render(&mut wfs, &incomplete_sources).contains("Data unavailable · Geometry only"));
    let requests = observe(&mut wfs, &mut model, true);
    assert!(render(&mut wfs, model.snapshot()).contains("Awaiting data · Geometry only"));
    assert_eq!(requests.len(), 3);
    assert!(requests.iter().all(|request| matches!(
        request, AdapterRequest::RequestObservation { source, .. } if *source != detector
    )));
    let frames = [
        frame(
            slopes,
            SHACK_HARTMANN_SLOPES_V1,
            vec![2, 2],
            NdArrayElementType::F32Le,
            [0.25_f32, -0.5, f32::NAN, 1.0]
                .into_iter()
                .flat_map(f32::to_le_bytes)
                .collect(),
        ),
        frame(
            flux,
            SHACK_HARTMANN_FLUX_V1,
            vec![2],
            NdArrayElementType::F32Le,
            [1600.0_f32, 40.0]
                .into_iter()
                .flat_map(f32::to_le_bytes)
                .collect(),
        ),
        frame(
            validity,
            SHACK_HARTMANN_VALIDITY_V1,
            vec![2],
            NdArrayElementType::Bool8,
            vec![1, 0],
        ),
    ];
    let group = |frames| AdapterEvent::NdArrayObservationGroup {
        generation: slopes.connection_generation,
        view_id: "shwfs".into(),
        frames,
    };
    let mut mismatched = frames.clone();
    mismatched[2].header.as_mut().unwrap().sequence += 1;
    model.reduce_event(group(mismatched.to_vec()));
    assert!(!render(&mut wfs, model.snapshot()).contains("1.60000e3"));

    model.reduce_event(group(frames.to_vec()));
    let screen = render(&mut wfs, model.snapshot());
    let slope_columns = format!(
        "{:<14} {:<12} {:<12}",
        "(2, 0)", " 2.50000e-1", "-5.00000e-1"
    );
    for text in [&slope_columns, "1.60000e3", "Yes", "No"] {
        assert!(screen.contains(text), "missing {text}");
    }
    wfs.move_row(true);
    assert_eq!(wfs.sensors[wfs.selected()].rows.selected(), Some(1));

    wfs.toggle_view();
    let mut terminal = Terminal::new(TestBackend::new(110, 24)).unwrap();
    let mut mouse = MouseTargets::default();
    let plotted = terminal
        .draw(|frame| {
            wfs.draw_panel(
                frame,
                frame.area(),
                wfs.selected(),
                model.snapshot(),
                &mut mouse,
                Default::default(),
            );
        })
        .unwrap();
    let (map, zoom) = mouse.wfs_maps[0];
    assert_eq!([map.width, map.height], [2, 1]);
    assert_eq!(
        plotted.buffer[(map.x, map.y)].fg,
        ratatui::style::Color::Rgb(255, 255, 0)
    );
    wfs.select_from_map(map, Position::new(map.x + 1, map.y), zoom);
    assert_eq!(wfs.sensors[wfs.selected()].rows.selected(), Some(0));
    let readout = render(&mut wfs, model.snapshot());
    assert!(!readout.contains("Geometry only"));
    for line in [
        "Subaperture  1 / 2",
        "Slope X       0.25000",
        "Slope Y      -0.50000",
        "Flux         1600.000",
        "Slopes (px)",
        "Flux (calibrated ADU per exposure)",
    ] {
        assert!(readout.contains(line), "missing {line}");
    }
    assert!(observe(&mut wfs, &mut model, true).is_empty());

    assert_eq!(observe(&mut wfs, &mut model, false).len(), 3);
    assert!(!wfs.is_streaming());
    assert!(!render(&mut wfs, model.snapshot()).contains("1600.000"));
}

#[test]
fn settings_search_edits_selection_and_switches_the_map_scale() {
    let mut wfs = Wfs::default();
    wfs.configure(Some(&views()));
    wfs.toggle_settings();
    let edit = |wfs: &mut Wfs, label: &str| {
        for key in [KeyCode::Char('/')]
            .into_iter()
            .chain(std::iter::repeat_n(KeyCode::Backspace, 16))
            .chain(label.chars().map(KeyCode::Char))
            .chain([KeyCode::Enter, KeyCode::Enter])
        {
            assert!(wfs.settings_key(key));
        }
    };
    edit(&mut wfs, "Subaperture");
    assert!(wfs.settings_input().is_some());
    wfs.settings_key(KeyCode::Enter);
    assert_eq!(wfs.sensors[wfs.selected()].rows.selected(), Some(0));
    edit(&mut wfs, "Subaperture");
    wfs.settings_key(KeyCode::Char('9'));
    wfs.settings_key(KeyCode::Enter);
    assert!(wfs.settings_input().is_some());
    assert_eq!(wfs.sensors[wfs.selected()].rows.selected(), Some(0));
    wfs.settings_key(KeyCode::Backspace);
    wfs.settings_key(KeyCode::Char('2'));
    wfs.settings_key(KeyCode::Enter);
    assert_eq!(wfs.sensors[wfs.selected()].rows.selected(), Some(1));
    edit(&mut wfs, "Map scale");
    wfs.settings_key(KeyCode::Down);
    wfs.settings_key(KeyCode::Enter);
    assert_eq!(wfs.sensors[0].scale.label(), "1×");
    let mut terminal = Terminal::new(TestBackend::new(120, 28)).unwrap();
    let mut mouse = MouseTargets::default();
    let frame = terminal
        .draw(|frame| {
            let [content, settings] = crate::view::settings_sidebar(frame.area());
            mouse.settings = wfs.draw_settings(frame, settings);
            wfs.draw_panel(
                frame,
                content,
                wfs.selected(),
                &ClientSnapshot::default(),
                &mut mouse,
                Default::default(),
            );
        })
        .unwrap();
    let text: String = frame
        .buffer
        .content
        .iter()
        .map(|cell| cell.symbol())
        .collect();
    assert!(text.contains("Settings · SHWFS") && text.contains("1×"));
    assert!(wfs.click_settings(Position::new(mouse.settings.x + 4, mouse.settings.y + 1)));
    assert!(wfs.settings_key(KeyCode::Esc));
    assert!(!wfs.settings_open());
}

#[test]
fn pupils_keep_owner_order_and_reject_corrupted_flux() {
    let mut wfs = Wfs::default();
    wfs.configure(Some(&views()));
    wfs.move_sensor(true);
    let (mut model, [pupils]) = model_with_sources([("pupils", "flux")]);
    assert!(matches!(
        observe(&mut wfs, &mut model, true).as_slice(),
        [AdapterRequest::RequestObservation { source, .. }] if *source == pupils
    ));
    let mut flux = frame(
        pupils,
        PYRAMID_PUPIL_FLUX_ADU_F64_V1,
        vec![4],
        NdArrayElementType::F64Le,
        [10_f64, 700., 200., 400.]
            .into_iter()
            .flat_map(f64::to_le_bytes)
            .collect(),
    );
    let sample = |frame| AdapterEvent::Sample {
        generation: pupils.connection_generation,
        sample: SampleSnapshot::NdArray(frame),
    };
    model.reduce_event(sample(flux.clone()));
    let screen = render(&mut wfs, model.snapshot());
    assert!(screen.contains("Flux (ADU per exposure)"));
    assert!(screen.find("700").unwrap() < screen.find("200").unwrap());
    for share in ["0.8%", "53.4%", "15.3%", "30.5%"] {
        assert!(screen.contains(share), "missing {share}: {screen}");
    }

    let mut terminal = Terminal::new(TestBackend::new(110, 24)).unwrap();
    let rendered = terminal
        .draw(|frame| {
            wfs.draw_panel(
                frame,
                frame.area(),
                wfs.selected(),
                model.snapshot(),
                &mut MouseTargets::default(),
                Default::default(),
            );
        })
        .unwrap();
    for index in 0..4 {
        let [r, g, b] = pupil_color(index);
        assert!(
            rendered
                .buffer
                .content
                .iter()
                .any(|cell| cell.symbol() == (index + 1).to_string()
                    && cell.fg == Color::Rgb(r, g, b))
        );
    }

    flux.sample_revision += 1;
    flux.header.as_mut().unwrap().corrupted = true;
    model.reduce_event(sample(flux.clone()));
    let screen = render(&mut wfs, model.snapshot());
    assert!(!screen.contains("700"));
    assert!(!screen.contains('%'));

    flux.sample_revision += 1;
    flux.header.as_mut().unwrap().corrupted = false;
    flux.bytes = Arc::new(SampleBytes::new(vec![0; 32]));
    model.reduce_event(sample(flux));
    let screen = render(&mut wfs, model.snapshot());
    assert!(screen.contains("Flux (ADU per exposure)"));
    assert!(!screen.contains('%'));
    assert!(screen.contains('—'));
    assert!(!screen.contains("Geometry only"));
    wfs.configure(None);
    assert!(!wfs.has_sensors());
}

#[test]
fn two_visible_sensors_observe_independently_and_keep_their_selection() {
    let mut wfs = Wfs::default();
    wfs.configure(Some(&views()));
    wfs.toggle_view();
    wfs.select_row(1);
    wfs.select_sensor(1);
    wfs.select_row(2);
    wfs.select_sensor(0);
    assert_eq!(wfs.sensors[0].rows.selected(), Some(1));
    assert!(!wfs.showing_map());
    assert_eq!(wfs.sensors[1].rows.selected(), Some(2));

    let (mut model, _) = model_with_sources([
        ("slopes", "slopes"),
        ("flux", "flux"),
        ("validity", "validity"),
        ("pupils", "flux"),
    ]);
    let requests = wfs
        .observe(model.snapshot(), vec![0, 1])
        .into_iter()
        .flat_map(|intent| model.reduce_intent(intent))
        .collect::<Vec<_>>();
    assert_eq!(requests.len(), 4);
    for request in &requests {
        model.adapter_submission_succeeded(request);
    }
    let requests = wfs
        .observe(model.snapshot(), vec![1])
        .into_iter()
        .flat_map(|intent| model.reduce_intent(intent))
        .collect::<Vec<_>>();
    assert_eq!(requests.len(), 3);
    assert!(
        requests
            .iter()
            .all(|request| matches!(request, AdapterRequest::StopObservation { .. }))
    );
    assert!(wfs.is_streaming());
    wfs.configure(Some(&views()));
    assert!(!wfs.showing_map());
    assert_eq!(wfs.sensors[0].rows.selected(), Some(1));
    assert_eq!(wfs.sensors[1].rows.selected(), Some(2));
}

#[test]
fn scalar_image_handles_signed_pixels_zoom_restore_and_release() {
    let config=parse_and_validate("schema_version: 11\nview:\n- id: science\n  title: Residual\n  kind: ndarray\n  source: {node_name: detector, media_name: pixels}\n",crate::VIEW_LIMITS).unwrap();
    let mut wfs = Wfs::default();
    wfs.configure(Some(&config));
    let (mut model, [id]) = model_with_sources([("detector", "pixels")]);
    assert_eq!(observe(&mut wfs, &mut model, true).len(), 1);
    let bytes = [-0.03, -0.02, -0.01, 0., 0.01, 0.02, 0.03, 0.04]
        .into_iter()
        .flat_map(f32::to_le_bytes)
        .collect();
    let pixels = frame(id, "science", vec![2, 4], NdArrayElementType::F32Le, bytes);
    model.reduce_event(AdapterEvent::Sample {
        generation: id.connection_generation,
        sample: SampleSnapshot::NdArray(pixels),
    });
    let mut terminal = Terminal::new(TestBackend::new(80, 16)).unwrap();
    let mut mouse = MouseTargets::default();
    let buffer = terminal
        .draw(|f| {
            wfs.draw_panel(
                f,
                f.area(),
                0,
                model.snapshot(),
                &mut mouse,
                Default::default(),
            )
        })
        .unwrap()
        .buffer
        .clone();
    let map = mouse.wfs_maps[0].0;
    assert!(wfs.sensors[0].detector.colors.levels().is_some());
    assert_eq!(map.width, 4 * map.height);
    assert_ne!(
        buffer[(map.x, map.y)].fg,
        buffer[(map.x + map.width / 4, map.y)].fg
    );
    wfs.select_from_map(map, Position::new(map.x, map.y), Some(1));
    wfs.zoom(KeyCode::Char('='));
    let copy = wfs.add_view(0).unwrap();
    assert_eq!(wfs.sensors[copy].label(), "Residual 2");
    let saved = wfs.saved_views();
    wfs.restore_views(&saved);
    assert_eq!(wfs.sensors[copy].detector.zoom, 2);
    assert!(wfs.setting_sections().len() >= 3);
    assert_eq!(wfs.observe(model.snapshot(), vec![0, copy]).len(), 1);
    assert_eq!(observe(&mut wfs, &mut model, false).len(), 1);
}

#[test]
fn summary_presets_admit_only_the_published_flux_and_rms_channels() {
    use pipewireao_gui::{schemas::SHACK_HARTMANN_SUMMARY_V1, view_panel::ViewPanel};
    let config = VIEWS.replace(
        "    validity:",
        r#"    summary:
      source: {node_name: summary, media_name: stats}
      expected_schema: pipewireao/shack-hartmann-summary-f32/1
    validity:"#,
    );
    let document = parse_and_validate(&config, crate::VIEW_LIMITS).unwrap();
    let panels = ViewPanel::from_document(&document);
    let (mut model, [id]) = model_with_sources([("summary", "stats")]);
    let presets = pipewireao_gui::view_panel::ChartSource::sensor(
        model.snapshot(),
        panels[0].wfs_readout().unwrap(),
        "SHWFS",
    );
    assert_eq!(presets.len(), 2);
    let mut charts = crate::measurements::Measurements::default();
    for (kind, source, _) in presets {
        charts.create_chart(kind, source, model.snapshot()).unwrap();
    }
    for intent in charts.observe(model.snapshot(), vec![0, 1]) {
        for request in model.reduce_intent(intent) {
            model.adapter_submission_succeeded(&request);
        }
    }
    let bytes = [2., 1., 235., 3., 4., 5., 6., 7.]
        .into_iter()
        .flat_map(f32::to_le_bytes)
        .collect();
    let mut summary = frame(
        id,
        SHACK_HARTMANN_SUMMARY_V1,
        vec![8],
        NdArrayElementType::F32Le,
        bytes,
    );
    model.reduce_event(AdapterEvent::Sample {
        generation: id.connection_generation,
        sample: SampleSnapshot::NdArray(summary.clone()),
    });
    charts.ingest(model.snapshot(), &[0, 1]);
    for (view, expected) in charts.views().iter().zip([&[235.][..], &[3., 4., 5.]]) {
        assert_eq!(
            view.measurement_plot().unwrap().points().next().unwrap().1,
            expected
        );
    }
    summary.schema = "different/1".into();
    summary.sample_revision += 1;
    model.reduce_event(AdapterEvent::Sample {
        generation: id.connection_generation,
        sample: SampleSnapshot::NdArray(summary),
    });
    charts.ingest(model.snapshot(), &[0, 1]);
    assert!(
        charts
            .views()
            .iter()
            .all(|v| v.measurement_plot().is_none())
    );
}

#[test]
fn selected_lenslet_presets_read_the_second_interleaved_pair() {
    let mut wfs = Wfs::default();
    wfs.configure(Some(&views()));
    wfs.select_row(1);
    let choices = wfs.chart_presets(0, detector_fixture().0.snapshot());
    assert_eq!(choices.len(), 4);
    assert!(
        choices
            .iter()
            .any(|(kind, _, _)| *kind == pipewireao_gui::view_panel::ChartKind::Analysis)
    );
    for (kind, source, label) in choices {
        let (mut model, frames) = detector_fixture();
        assert!(label.contains("subaperture 2"));
        let mut chart = source.create(kind, model.snapshot(), |_| false).unwrap();
        let mut intents = vec![];
        chart.request_primary_observations(&mut intents);
        for intent in intents {
            for req in model.reduce_intent(intent) {
                model.adapter_submission_succeeded(&req);
            }
        }
        for f in &frames {
            model.reduce_event(AdapterEvent::Sample {
                generation: f.source.connection_generation,
                sample: SampleSnapshot::NdArray(f.clone()),
            });
        }
        chart.update_time_series(model.snapshot());
        let settings = chart.chart_settings().unwrap();
        let csv = settings.history_csv().unwrap();
        if label.contains("Flux") {
            assert!(csv.ends_with(",35\n"));
        } else {
            assert!(csv.ends_with(",-0.25,0.25\n"));
        }
        let saved = settings.presentation().clone();
        assert!(
            pipewireao_gui::view_panel::ViewPanel::restore_runtime_chart(chart.id(), &saved)
                .is_some()
        );
    }
}

fn detector_fixture() -> (ClientModel, Vec<NdArrayFrameSnapshot>) {
    let (model, [image, vectors, light, flags]) = model_with_sources([
        ("detector", "pixels"),
        ("slopes", "slopes"),
        ("flux", "flux"),
        ("validity", "validity"),
    ]);
    (model, detector_products([image, vectors, light, flags]))
}

fn detector_products(
    [image, vectors, light, flags]: [NodeIdentity; 4],
) -> Vec<NdArrayFrameSnapshot> {
    let floats = |v: &[f32]| v.iter().flat_map(|n| n.to_le_bytes()).collect();
    vec![
        frame(
            image,
            "raw-u16",
            vec![4, 4],
            NdArrayElementType::U16Le,
            (1u16..=16).flat_map(u16::to_le_bytes).collect(),
        ),
        frame(
            vectors,
            SHACK_HARTMANN_SLOPES_V1,
            vec![2, 2],
            NdArrayElementType::F32Le,
            floats(&[0., 0., -0.25, 0.25]),
        ),
        frame(
            light,
            SHACK_HARTMANN_FLUX_V1,
            vec![2],
            NdArrayElementType::F32Le,
            floats(&[23., 35.]),
        ),
        frame(
            flags,
            SHACK_HARTMANN_VALIDITY_V1,
            vec![2],
            NdArrayElementType::Bool8,
            vec![0, 1],
        ),
    ]
}

fn group(frames: Vec<NdArrayFrameSnapshot>) -> AdapterEvent {
    AdapterEvent::NdArrayObservationGroup {
        generation: frames[0].source.connection_generation,
        view_id: "shwfs".into(),
        frames,
    }
}

#[test]
fn detector_uses_full_frame_levels_and_zooms_into_the_selected_pixels() {
    let mut wfs = Wfs::default();
    wfs.configure(Some(&views()));
    let (mut model, frames) = detector_fixture();
    assert_eq!(observe(&mut wfs, &mut model, true).len(), 4);
    model.reduce_event(group(frames));
    let mut terminal = Terminal::new(TestBackend::new(100, 34)).unwrap();
    let mut draw = |wfs: &mut Wfs| {
        let mut mouse = MouseTargets::default();
        let buffer = terminal
            .draw(|frame| {
                wfs.draw_panel(
                    frame,
                    frame.area(),
                    wfs.selected(),
                    model.snapshot(),
                    &mut mouse,
                    Default::default(),
                );
            })
            .unwrap()
            .buffer
            .clone();
        (buffer, mouse.wfs_maps[0])
    };
    let (first, (area, zoom)) = draw(&mut wfs);
    assert_eq!(zoom, Some(1));
    // Data range is 1..=16. The upper left corner is not selected.
    assert_eq!(first[(area.x, area.y)].fg, Color::Rgb(0, 0, 0));
    assert_eq!(
        first[(area.right() + 1, area.y)].fg,
        Color::Rgb(255, 255, 255)
    );
    wfs.sensors[0].detector.colors.settings.colormap = Some(ScalarColormap::Viridis);
    wfs.zoom(KeyCode::Char('='));
    let (second, (area, zoom)) = draw(&mut wfs);
    assert_eq!(zoom, Some(2));
    assert_eq!(
        second[(area.right() + 1, area.y)].fg,
        Color::Rgb(253, 231, 37)
    );
    assert_eq!(
        second[(area.right() + 1, area.bottom() - 1)].bg,
        Color::Rgb(68, 1, 84)
    );
    let pixel = (area.x + 2, area.y + 1);
    let viridis = |level| {
        let [r, g, b] = ScalarColormap::Viridis.rgb(level);
        Color::Rgb(r, g, b)
    };
    // Raw value 3 in the top-right lenslet and 9 in the bottom-left.
    assert_eq!(second[pixel].fg, viridis(34));
    assert_eq!(second[(area.x, area.y)].fg, Color::Rgb(255, 255, 0));
    wfs.move_row(true);
    let (third, _) = draw(&mut wfs);
    assert_eq!(third[pixel].fg, viridis(136));
    wfs.select_from_map(area, Position::new(pixel.0, pixel.1), zoom);
    assert_eq!(wfs.sensors[0].selected(), 1);
    wfs.zoom(KeyCode::Char('-'));
    assert_eq!(draw(&mut wfs).1.1, Some(1));
    wfs.zoom(KeyCode::Char('='));
    wfs.zoom(KeyCode::Char('0'));
    assert_eq!(draw(&mut wfs).1.1, Some(1));
    let small = {
        let (mut tiny, mut mouse) = (
            Terminal::new(TestBackend::new(27, 33)).unwrap(),
            MouseTargets::default(),
        );
        let cells = tiny
            .draw(|frame| {
                wfs.draw_panel(
                    frame,
                    frame.area(),
                    0,
                    model.snapshot(),
                    &mut mouse,
                    Default::default(),
                )
            })
            .unwrap()
            .buffer;
        cells
            .content
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>()
    };
    assert!(small.contains("1 ████████ 16"));
    wfs.sensors[0].detector.colors.settings.scale = Scale::Power;
    assert_eq!(draw(&mut wfs).0[pixel].fg, viridis(0));
    wfs.sensors[0]
        .detector
        .colors
        .edit(Field::White, "11")
        .unwrap();
    let (fourth, _) = draw(&mut wfs);
    assert_eq!(fourth[(area.right() - 2, area.y + 1)].fg, viridis(140));
    assert!(observe(&mut wfs, &mut model, true).is_empty());
}

fn choose(wfs: &mut Wfs, field: &str, value: &str) {
    for key in [KeyCode::Char('/')]
        .into_iter()
        .chain(std::iter::repeat_n(KeyCode::Backspace, 24))
        .chain(field.chars().map(KeyCode::Char))
        .chain([KeyCode::Enter, KeyCode::Enter])
        .chain(value.chars().map(KeyCode::Char))
        .chain([KeyCode::Enter])
    {
        assert!(wfs.settings_key(key));
    }
}

#[test]
fn flux_choices_are_independent_of_detector_and_other_views() {
    use pipewireao_gui::array_display::{DisplayLevels, ScaleSettings};
    let mut wfs = Wfs::default();
    wfs.configure(Some(&views()));
    let copy = wfs.add_view(wfs.selected).unwrap();
    wfs.select_sensor(copy);
    wfs.toggle_settings();
    choose(&mut wfs, "Colormap", "vir");
    choose(&mut wfs, "Colour scale", "log");
    choose(&mut wfs, "Percentile", "98");
    wfs.sensors[copy].flux.automatic = Some(DisplayLevels {
        black: 1.,
        white: 100.,
    });
    choose(&mut wfs, "Black", "3");
    let mut expected = ScaleSettings::flux();
    expected.colormap = Some(ScalarColormap::Viridis);
    expected.scale = Scale::Log;
    expected.percentile = 98.;
    expected
        .set_levels(DisplayLevels {
            black: 3.,
            white: 100.,
        })
        .unwrap();
    assert_eq!(wfs.sensors[copy].flux.settings, expected);
    assert_eq!(
        wfs.sensors[copy].detector.colors.settings,
        ScaleSettings::default()
    );
    assert_eq!(wfs.sensors[0].flux.settings, ScaleSettings::flux());
    let saved = serde_json::to_string(&wfs.saved_views()).unwrap();
    let mut restored = Wfs::default();
    restored.configure(Some(&views()));
    restored.restore_views(&serde_json::from_str(&saved).unwrap());
    assert_eq!(restored.sensors[copy].flux.settings, expected);
    choose(&mut wfs, "Reset levels", "");
    assert_eq!(wfs.sensors[copy].flux.settings.levels.get(), None);
    choose(&mut wfs, "Colormap", "blue");
    assert_eq!(wfs.sensors[copy].flux.settings.colormap, None);
}

#[test]
fn detector_choices_filter_validate_and_restore_per_view() {
    let mut wfs = Wfs::default();
    wfs.configure(Some(&views()));
    let copy = wfs.add_view(wfs.selected).unwrap();
    wfs.toggle_settings();
    choose(&mut wfs, "Colormap", "vir");
    assert_eq!(
        *wfs.sensors[0].detector.colors.palette().unwrap(),
        ScalarColormap::Viridis
    );
    choose(&mut wfs, "Percentile", "97");
    assert_eq!(wfs.sensors[0].detector.colors.settings.percentile, 97.);
    choose(&mut wfs, "Percentile", "101");
    assert!(wfs.settings_input().is_some());
    wfs.settings_key(KeyCode::Esc);
    assert_eq!(wfs.sensors[0].detector.colors.settings.percentile, 97.);
    choose(&mut wfs, "Colour scale", "log");
    let detector = &mut wfs.sensors[0].detector.colors;
    assert_eq!(detector.settings.scale, Scale::Log);
    detector
        .settings
        .levels
        .set(Some(pipewireao_gui::array_display::DisplayLevels {
            black: 1.,
            white: 10.,
        }));
    assert!(detector.edit(Field::Black, "0").is_err());
    assert!(detector.edit(Field::White, "NaN").is_err());
    detector.edit(Field::Black, "0.5").unwrap();
    choose(&mut wfs, "Colour scale", "asinh");
    let detector = &mut wfs.sensors[0].detector.colors;
    assert!(detector.settings.levels.get().is_none());
    assert!(detector.edit(Field::Threshold, "-1").is_err());
    detector.edit(Field::Threshold, "1").unwrap();
    detector.edit(Field::Threshold, "auto").unwrap();
    assert!(detector.settings.linear_threshold.is_none());
    choose(&mut wfs, "Colour scale", "power");
    let detector = &mut wfs.sensors[0].detector.colors;
    assert!(detector.edit(Field::Exponent, "0").is_err());
    choose(&mut wfs, "Exponent", "2");
    assert_eq!(wfs.sensors[0].detector.colors.settings.power_exponent, 2.);
    choose(&mut wfs, "Reset levels", "");
    assert!(
        wfs.sensors[0]
            .detector
            .colors
            .settings
            .levels
            .get()
            .is_none()
    );
    assert_eq!(
        wfs.sensors[copy].detector.colors.settings,
        Default::default()
    );
    let saved = wfs.saved_views();
    let json = serde_json::to_string(&saved).unwrap();
    let mut restored = Wfs::default();
    restored.configure(Some(&views()));
    restored.restore_views(&serde_json::from_str(&json).unwrap());
    assert_eq!(restored.saved_views(), saved);
    let legacy: WfsViewSettings = serde_json::from_str(r#"{"compact":true}"#).unwrap();
    assert_eq!(legacy.detector, Default::default());
    assert_eq!(
        legacy.flux,
        pipewireao_gui::array_display::ScaleSettings::flux()
    );
    let mut catalog = ColormapCatalog::default();
    catalog
        .append_yaml(
            "schema_version: 1\ncolormap: [{id: local, name: Local, colors: [[1,2,3], [4,5,6]]}]",
        )
        .unwrap();
    let mut custom = saved;
    custom.get_mut("shwfs").unwrap()[0].detector.colormap = catalog.resolve("local");
    restored.catalog = Arc::new(catalog);
    restored
        .restore_views(&serde_json::from_str(&serde_json::to_string(&custom).unwrap()).unwrap());
    assert_eq!(
        restored.sensors[0]
            .detector
            .colors
            .palette()
            .unwrap()
            .rgb(255),
        [4, 5, 6]
    );
    restored.configure(Some(&views()));
    assert_eq!(
        *restored.sensors[0].detector.colors.palette().unwrap(),
        ScalarColormap::Grayscale
    );
}

#[test]
fn wfs_detector_flux_slopes_and_table_follow_one_selection_and_subscription() {
    let mut wfs = Wfs::default();
    wfs.configure(Some(&views()));
    let detector = wfs.panel_index(&PanelTab::View("shwfs".into())).unwrap();
    wfs.select_sensor(detector);
    let flux = wfs.add_view(wfs.selected).unwrap();
    wfs.select_sensor(flux);
    let slopes = wfs.add_view(wfs.selected).unwrap();
    assert_eq!(wfs.sensors[slopes].display, WfsDisplay::Slopes);
    wfs.select_sensor(detector);
    let (mut model, mut frames) = detector_fixture();
    let manage = |wfs: &mut Wfs, model: &mut ClientModel, visible| {
        let mut requests = Vec::new();
        for intent in wfs.observe(model.snapshot(), visible) {
            for request in model.reduce_intent(intent) {
                model.adapter_submission_succeeded(&request);
                requests.push(request);
            }
        }
        requests
    };
    assert_eq!(
        manage(&mut wfs, &mut model, vec![flux, detector, slopes]).len(),
        4
    );
    model.reduce_event(group(frames.clone()));
    let sensor = &wfs.sensors[detector];
    let pixels = sensor
        .readout
        .as_ref()
        .unwrap()
        .detector(model.snapshot(), "shwfs", &sensor.source)
        .unwrap();
    assert_eq!(pixels.value(0, 2), Some(3.));
    assert_eq!(pixels.value(4, 0), None);
    wfs.select_sensor(flux);
    wfs.navigate_rows(KeyCode::Down);
    for i in [slopes, detector, flux] {
        wfs.select_sensor(i);
        let screen = render(&mut wfs, model.snapshot());
        for text in ["2 / 2", "(0, 2)", "-0.25000", " 0.25000", "35.000", "Yes"] {
            assert!(screen.contains(text), "missing {text}");
        }
        if i == slopes {
            assert!(screen.contains('↙') && screen.contains('×'));
        }
    }
    let stops = manage(&mut wfs, &mut model, vec![flux, slopes]);
    assert_eq!(stops.len(), 1);
    assert!(matches!(stops[0], AdapterRequest::StopObservation { .. }));
    frames.remove(0);
    model.reduce_event(group(frames));
    assert!(manage(&mut wfs, &mut model, vec![slopes]).is_empty());
    wfs.select_sensor(slopes);
    wfs.toggle_view();
    wfs.navigate_rows(KeyCode::Home);
    wfs.select_sensor(flux);
    let screen = render(&mut wfs, model.snapshot());
    assert!(screen.contains("1 / 2") && screen.contains("23.000"));
    assert_eq!(manage(&mut wfs, &mut model, vec![]).len(), 3);
}

#[test]
fn added_shwfs_views_keep_their_identity_and_settings_on_reload() {
    let mut wfs = Wfs::default();
    wfs.configure(Some(&views()));
    assert_eq!(
        wfs.panel_index(&PanelTab::Instance("shwfs".into(), 1)),
        None
    );
    wfs.toggle_settings();
    let find = |wfs: &mut Wfs, label: &str| {
        for key in [KeyCode::Char('/')]
            .into_iter()
            .chain(label.chars().map(KeyCode::Char))
            .chain([KeyCode::Enter])
        {
            assert!(wfs.settings_key(key));
        }
    };
    let added = wfs.add_view(wfs.selected).unwrap();
    let tab = wfs.sensors[added].tab();
    assert_eq!(wfs.sensors[added].display, WfsDisplay::Flux);
    wfs.select_sensor(added);
    find(&mut wfs, "Display");
    for key in [KeyCode::Enter, KeyCode::Home, KeyCode::Enter] {
        assert!(wfs.settings_key(key));
    }
    assert_eq!(wfs.sensors[added].display, WfsDisplay::Detector);
    for key in [KeyCode::Enter, KeyCode::End, KeyCode::Enter] {
        assert!(wfs.settings_key(key));
    }
    assert_eq!(wfs.sensors[added].display, WfsDisplay::Slopes);
    assert_eq!(wfs.sensors[0].display, WfsDisplay::Detector);
    for key in [KeyCode::Enter, KeyCode::Home, KeyCode::Enter] {
        assert!(wfs.settings_key(key));
    }
    assert_eq!(wfs.sensors[added].display, WfsDisplay::Detector);
    wfs.sensors[added].scale = MapScale::Compact;
    wfs.select_row(1);
    assert_eq!(wfs.sensors[0].selected(), 1);
    assert!(matches!(wfs.sensors[0].scale, MapScale::Fit));
    let saved = wfs.saved_views();
    wfs.configure(Some(&views()));
    assert_eq!(wfs.sensors[wfs.selected()].tab(), tab);
    assert_eq!(wfs.sensors[wfs.selected()].selected(), 1);
    let mut restored = Wfs::default();
    restored.configure(Some(&views()));
    restored.restore_views(&saved);
    assert_eq!(restored.saved_views(), saved);
    let copy = restored.panel_index(&tab).unwrap();
    assert_eq!(restored.sensors[copy].display, WfsDisplay::Detector);
    assert!(matches!(restored.sensors[copy].scale, MapScale::Compact));
    assert_eq!(
        restored
            .observe(&ClientSnapshot::default(), vec![0, copy])
            .len(),
        4
    );
}

#[test]
fn relative_flux_settings_label_the_bar_and_keep_the_raw_readout() {
    let mut wfs = Wfs::default();
    wfs.configure(Some(&views()));
    let (mut model, frames) = detector_fixture();
    observe(&mut wfs, &mut model, true);
    model.reduce_event(group(frames));
    let copy = wfs.add_view(wfs.selected).unwrap();
    wfs.select_sensor(copy);
    wfs.navigate_rows(KeyCode::Down);
    wfs.toggle_settings();
    choose(&mut wfs, "Normalization", "median");
    let screen = render(&mut wfs, model.snapshot());
    for label in ["150.0%", "0.0%", "35.000"] {
        assert!(screen.contains(label), "missing {label}");
    }
    choose(&mut wfs, "Range", "hold");
    assert_eq!(wfs.sensors[copy].flux.range(), DisplayRange::Hold);
    choose(&mut wfs, "Range", "auto");
    assert_eq!(wfs.sensors[copy].flux.range(), DisplayRange::Auto);
    assert!(render(&mut wfs, model.snapshot()).contains("100.0%"));
    choose(&mut wfs, "Normalization", "none");
    assert!(!render(&mut wfs, model.snapshot()).contains("100.0%"));
}

#[test]
fn detector_symmetric_range_and_manual_edits_are_specific_to_a_view() {
    let mut wfs = Wfs::default();
    wfs.configure(Some(&views()));
    wfs.toggle_settings();
    choose(&mut wfs, "Range", "sym");
    choose(&mut wfs, "Limit", "12.5");
    let colors = &mut wfs.sensors[0].detector.colors;
    assert!(colors.edit(Field::Limit, "0").is_err());
    let levels = colors.levels().unwrap();
    assert_eq!((levels.black, levels.white), (-12.5, 12.5));
    let saved = serde_json::to_string(&wfs.saved_views()).unwrap();
    let mut copy = Wfs::default();
    copy.configure(Some(&views()));
    copy.restore_views(&serde_json::from_str(&saved).unwrap());
    let restored = &copy.sensors[0].detector.colors;
    assert_eq!(restored.range(), DisplayRange::Symmetric);
    assert_eq!(restored.levels(), Some(levels));
    choose(&mut wfs, "Range", "custom");
    choose(&mut wfs, "White", "20");
    assert_eq!(wfs.sensors[0].detector.colors.levels().unwrap().white, 20.);
    choose(&mut wfs, "Range", "auto");
    assert_eq!(wfs.sensors[0].detector.colors.range(), DisplayRange::Auto);
    assert_eq!(wfs.sensors[0].detector.colors.levels(), None);
}

#[test]
fn detector_auto_tracks_new_frames_while_hold_freezes_display_only() {
    let mut wfs = Wfs::default();
    wfs.configure(Some(&views()));
    let (mut model, mut frames) = detector_fixture();
    observe(&mut wfs, &mut model, true);
    model.reduce_event(group(frames.clone()));
    wfs.toggle_settings();
    choose(&mut wfs, "Range", "auto");
    let levels = |wfs: &mut Wfs, model: &ClientModel| {
        render(wfs, model.snapshot());
        wfs.sensors[0].detector.colors.levels().unwrap().white
    };
    assert_eq!(levels(&mut wfs, &model), 16.);
    for (offset, expected) in [(10, 26.), (20, 26.)] {
        frames[0].bytes = Arc::new(SampleBytes::new(
            (1u16..=16)
                .flat_map(|v| (v + offset).to_le_bytes())
                .collect(),
        ));
        for frame in &mut frames {
            frame.sample_revision += 1;
            frame.header.as_mut().unwrap().sequence += 1;
        }
        model.reduce_event(group(frames.clone()));
        assert_eq!(levels(&mut wfs, &model), expected);
        if offset == 10 {
            choose(&mut wfs, "Range", "hold");
        }
    }
    choose(&mut wfs, "Reset levels", "");
    assert_eq!(levels(&mut wfs, &model), 36.);
}

#[test]
fn deleting_a_flux_copy_keeps_its_sibling_mode_and_original_sensor() {
    let mut wfs = Wfs::default();
    wfs.configure(Some(&views()));
    assert!(wfs.remove_view(0).is_none());
    let flux = wfs.add_view(0).unwrap();
    let slopes = wfs.add_view(flux).unwrap();
    wfs.select_sensor(slopes);
    wfs.remove_view(flux).unwrap();
    assert_eq!(wfs.selected(), flux);
    assert_eq!(wfs.sensors[flux].instance, 1);
    assert_eq!(wfs.sensors[flux].display, WfsDisplay::Slopes);
    wfs.remove_view(flux).unwrap();
    assert_eq!(wfs.selected(), 0);
    assert_eq!(wfs.add_view(0), Some(flux));
}

#[test]
fn detector_meters_follow_the_matched_summary_and_release_it_with_pixels() {
    let config = VIEWS.replace(
        "    slopes:",
        "    summary:
      source: {node_name: summary, media_name: stats}
      expected_schema: pipewireao/shack-hartmann-summary-f32/1
    slopes:",
    );
    let mut wfs = Wfs::default();
    wfs.configure(Some(
        &parse_and_validate(&config, crate::VIEW_LIMITS).unwrap(),
    ));
    let (mut model, [image, vectors, light, flags, summary]) = model_with_sources([
        ("detector", "pixels"),
        ("slopes", "slopes"),
        ("flux", "flux"),
        ("validity", "validity"),
        ("summary", "stats"),
    ]);
    assert_eq!(observe(&mut wfs, &mut model, true).len(), 5);
    let mut frames = detector_products([image, vectors, light, flags]);
    frames.push(frame(
        summary,
        pipewireao_gui::schemas::SHACK_HARTMANN_SUMMARY_V1,
        vec![8],
        NdArrayElementType::F32Le,
        [2.0f32, 1., 123.75, 0.25, 0.5, 0.75, 0., 0.]
            .into_iter()
            .flat_map(f32::to_le_bytes)
            .collect(),
    ));
    model.reduce_event(group(frames.clone()));
    let text = render(&mut wfs, model.snapshot());
    for label in [
        "⟨F⟩",
        "123.750",
        "xᵣₘₛ",
        "0.2500",
        "yᵣₘₛ",
        "0.5000",
        "‖s‖ᵣₘₛ",
        "0.7500",
    ] {
        assert!(text.contains(label), "missing {label}: {text}");
    }
    // A wide panel has room for four tall meters in addition to the colour scale.
    assert_eq!(text.matches("⟨F⟩").count(), 2);
    assert!(text.contains("▀▀    ▀▀    ▀▀    ▀▀"));
    let narrow = render_size(&mut wfs, model.snapshot(), 60, 48);
    assert_eq!(narrow.matches("⟨F⟩").count(), 1);
    assert!(narrow.contains("123.750 █████"));
    assert!(narrow.contains("0.7500 █████"));
    let mut snapshot = model.snapshot().clone();
    snapshot.nodes.retain(|node| node.name != "summary");
    assert!(!render(&mut wfs, &snapshot).contains("123.750"));
    wfs.toggle_view();
    let stop = observe(&mut wfs, &mut model, true);
    assert_eq!(stop.len(), 2);
    assert!(!render(&mut wfs, model.snapshot()).contains("123.750"));
}

#[test]
fn detector_limits_are_source_specific_and_saturation_is_independent_of_contrast() {
    let configured = |max| {
        parse_and_validate(
            &VIEWS.replacen(
                "  overlay: sh",
                &format!("  detector_max_adu: {max}\n  overlay: sh"),
                1,
            ),
            crate::VIEW_LIMITS,
        )
    };
    assert!(configured(0).is_err());
    assert!(configured(65536).is_err());
    let mut wfs = Wfs::default();
    wfs.configure(Some(&configured(15).unwrap()));
    let (mut model, frames) = detector_fixture();
    observe(&mut wfs, &mut model, true);
    model.reduce_event(group(frames));
    wfs.toggle_settings();
    choose(&mut wfs, "Range", "detector");
    assert!(render(&mut wfs, model.snapshot()).contains("2 saturated ≥ 15 ADU"));
    let colors = &wfs.sensors[0].detector.colors;
    let levels = colors.levels().unwrap();
    assert_eq!((levels.black, levels.white), (0., 15.));
    assert_eq!(wfs.sensors[0].flux.detector, DetectorScale::None);
    let saved = serde_json::to_string(&wfs.saved_views()).unwrap();
    let mut copy = Wfs::default();
    copy.configure(Some(&configured(31).unwrap()));
    copy.restore_views(&serde_json::from_str(&saved).unwrap());
    assert_eq!(copy.sensors[0].detector.colors.levels().unwrap().white, 31.);
    wfs.zoom(KeyCode::Char('='));
    assert_eq!(wfs.sensors[0].detector.zoom, 2);
    choose(&mut wfs, "Range", "auto");
    assert!(render(&mut wfs, model.snapshot()).contains("2 saturated ≥ 15 ADU"));
    assert_eq!(wfs.sensors[0].detector.colors.levels().unwrap().white, 16.);
}

#[test]
fn detector_range_uses_pipewire_metadata_even_before_the_first_sample() {
    let mut wfs = Wfs::default();
    wfs.configure(Some(&views()));
    let (model, _) = detector_fixture();
    let mut graph = model.snapshot().clone();
    let property = |value: &str| {
        Arc::new(std::collections::BTreeMap::from([(
            "pipewireao.detector.max-adu".into(),
            value.to_string(),
        )]))
    };
    graph.nodes[0].info_properties = property("4095");
    wfs.observe(&graph, vec![0]);
    wfs.toggle_settings();
    choose(&mut wfs, "Range", "detector");
    let white = |w: &Wfs| w.sensors[0].detector.colors.levels().unwrap().white;
    assert_eq!(white(&wfs), 4095.);
    assert_eq!(wfs.sensors[0].flux.detector, DetectorScale::None);
    graph.nodes[0].info_properties = property("1023");
    wfs.observe(&graph, vec![0]);
    assert_eq!(white(&wfs), 1023.);
    graph.nodes.clear();
    wfs.observe(&graph, vec![]);
    assert_eq!(wfs.sensors[0].detector.colors.range(), DisplayRange::Hold);
    assert_eq!(wfs.sensors[0].detector.colors.levels(), None);
}

#[test]
fn focal_plane_panels_share_only_matching_samples_and_restore_layers() {
    use pipewireao_gui::{client::SampleAcquisition, operator_view::OpticalClassification};
    let doc = parse_and_validate(
        include_str!("../../../../config/focal-plane.example.yaml"),
        crate::VIEW_LIMITS,
    )
    .unwrap();
    let mut wfs = Wfs::default();
    wfs.configure(Some(&doc));
    assert_eq!(wfs.sensors.len(), 4);
    let (mut model, [camera, orders, grid]) = model_with_sources([
        ("scc-camera", "pixels"),
        ("scc-orders", "orders"),
        ("scc-grid", "grid"),
    ]);
    assert_eq!(observe(&mut wfs, &mut model, true).len(), 3);
    for intent in wfs.observe(model.snapshot(), vec![0, 2]) {
        for request in model.reduce_intent(intent) {
            model.adapter_submission_succeeded(&request);
        }
    }
    let mut pixels = frame(
        camera,
        "example/scc/1",
        vec![64, 96],
        NdArrayElementType::F32Le,
        vec![0; 64 * 96 * 4],
    );
    pixels.optical_classification = Some(OpticalClassification::Unfringed);
    let values = |id, schema, values: Vec<f64>| {
        frame(
            id,
            schema,
            vec![values.len() as u32],
            NdArrayElementType::F64Le,
            values.into_iter().flat_map(f64::to_le_bytes).collect(),
        )
    };
    let mut spots = vec![];
    for (i, [x, y]) in [[68.5, 32.5], [48.5, 52.5], [28.5, 32.5], [48.5, 12.5]]
        .into_iter()
        .enumerate()
    {
        spots.extend([
            if i == 3 { 2. } else { 0. },
            x,
            y,
            42.,
            0.,
            2.,
            1.,
            0.,
            0.,
            -0.5,
        ]);
    }
    for mut sample in [
        pixels,
        values(orders, "pipewireao/satellite-orders-f64/1", spots),
        values(
            grid,
            "pipewireao/satellite-grid-f64/1",
            vec![0., 48.5, 32.5, 2., 0., 0., 0., 0., 0.],
        ),
    ] {
        sample.acquisition = Some(SampleAcquisition {
            domain: [3; 16],
            generation: 1,
            sequence: 9,
        });
        if sample.source == camera {
            model.reduce_event(AdapterEvent::SelectedSample {
                generation: camera.connection_generation,
                selection: pipewireao_gui::client::NdArraySelection::from_binding(
                    &wfs.sensors[0].source,
                ),
                frame: sample,
            });
            continue;
        }
        model.reduce_event(AdapterEvent::Sample {
            generation: camera.connection_generation,
            sample: SampleSnapshot::NdArray(sample),
        });
    }
    wfs.toggle_settings();
    for key in [KeyCode::Char('/')]
        .into_iter()
        .chain("Photometric apertures".chars().map(KeyCode::Char))
        .chain([KeyCode::Enter, KeyCode::Enter])
    {
        wfs.settings_key(key);
    }
    assert!(wfs.take_settings_change());
    let saved = wfs.saved_views();
    wfs.configure(Some(&doc));
    wfs.restore_views(&saved);
    assert!(*wfs.sensors[0].layers.value(Layer::Apertures));
    observe(&mut wfs, &mut model, true);
    let screen = render(&mut wfs, model.snapshot());
    for symbol in ['1', '2', '3', 'X', '+', '·'] {
        assert!(screen.contains(symbol), "missing {symbol}");
    }
    assert!(!screen.contains("4.200e1"));
    wfs.zoom(KeyCode::Char('='));
    assert!(render(&mut wfs, model.snapshot()).contains('+'));
    wfs.select_sensor(2);
    assert_eq!(wfs.observe(model.snapshot(), vec![0, 2]).len(), 6);
    let table = render(&mut wfs, model.snapshot());
    for text in ["Phase (rad)", "4.200e1", "-1.571", "Saturated", "Center 1"] {
        assert!(table.contains(text), "missing {text}: {table}");
    }
    wfs.navigate_rows(KeyCode::End);
    assert!(render_size(&mut wfs, model.snapshot(), 38, 18).contains("Saturated"));
    let mut stale = model.snapshot().ndarray_frame(orders).unwrap().clone();
    stale.acquisition = None;
    stale.sample_revision += 1;
    model.reduce_event(AdapterEvent::Sample {
        generation: orders.connection_generation,
        sample: SampleSnapshot::NdArray(stale),
    });
    assert!(render(&mut wfs, model.snapshot()).contains("No spot measurements"));
    assert_eq!(wfs.observe(model.snapshot(), vec![]).len(), 6);
}
