use super::*;
use pipewireao_gui::{
    client::{
        AdapterEvent, AdapterRequest, ClientModel, ConnectionGeneration, ConnectionStatus,
        GraphSnapshot, NdArrayElementType, NdArrayFrameSnapshot, NdArrayLayout, NodeIdentity,
        NodeSnapshot, SampleBytes, SampleSnapshot, ViewBinding,
    },
    operator_view::parse_and_validate,
    schemas::{APPLIED_DM_COMMAND_OPD_UM_V1, DEMANDED_PDM_COMMAND_V1},
};
use ratatui::{Terminal, backend::TestBackend, style::Color};
use std::sync::Arc;

fn mirrors() -> Mirrors {
    mirrors_with_grid(2, 2)
}

fn mirrors_with_grid(columns: usize, rows: usize) -> Mirrors {
    let config = format!(
        r#"schema_version: 11
view:
- id: dm
  title: Test mirror
  kind: deformable_mirror_actuator_map
  native_demanded:
    units: µm OPD
    expected_schema: {DEMANDED_PDM_COMMAND_V1}
    source: {{ node_name: dm.demanded, media_name: demand }}
    layout: &layout
      schema_version: 1
      name: Test mirror
      command_order: Declared
      axis_labels: [column, row]
      grid_shape: [{columns}, {rows}]
      command_positions: [[2, 2], [2, 1], [1, 1]]
  native_applied:
    units: µm OPD
    expected_schema: {APPLIED_DM_COMMAND_OPD_UM_V1}
    source: {{ node_name: dm.applied, media_name: applied }}
    layout: *layout
"#
    );
    Mirrors::new(Some(
        parse_and_validate(&config, crate::VIEW_LIMITS).unwrap(),
    ))
}

fn model() -> (ClientModel, [NodeIdentity; 2]) {
    let mut model = ClientModel::default();
    let generation = ConnectionGeneration(1);
    let sources = [
        NodeIdentity::new(generation, 10),
        NodeIdentity::new(generation, 11),
    ];
    model.reduce_event(AdapterEvent::Graph {
        generation,
        revision: 1,
        snapshot: GraphSnapshot {
            connection_status: ConnectionStatus::Connected,
            nodes: sources
                .into_iter()
                .zip([("dm.demanded", "demand"), ("dm.applied", "applied")])
                .map(|(identity, (name, media_name))| NodeSnapshot {
                    identity: Some(identity),
                    name: name.into(),
                    media_name: media_name.into(),
                    media_class: "Data/Source".into(),
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        },
    });
    (model, sources)
}

fn apply_intents(
    mirrors: &mut Mirrors,
    model: &mut ClientModel,
    session_matches: bool,
) -> Vec<AdapterRequest> {
    let requests = mirrors
        .observe(model.snapshot(), session_matches)
        .into_iter()
        .flat_map(|intent| model.reduce_intent(intent))
        .collect::<Vec<_>>();
    for request in &requests {
        model.adapter_submission_succeeded(request);
    }
    requests
}

fn publish(
    model: &mut ClientModel,
    source: NodeIdentity,
    schema: &str,
    revision: u64,
    values: [f32; 3],
) {
    model.reduce_event(AdapterEvent::Sample {
        generation: source.connection_generation,
        sample: SampleSnapshot::NdArray(NdArrayFrameSnapshot {
            source,
            sample_revision: revision,
            header: None,
            metadata_records: Vec::new(),
            acquisition: None,
            trigger_classification: None,
            optical_classification: None,
            native_shape: vec![3],
            native_rank: 1,
            rows: 1,
            columns: 3,
            element_type: NdArrayElementType::F32Le,
            layout: NdArrayLayout::RowMajor,
            schema: schema.into(),
            bytes: Arc::new(SampleBytes::new(
                values.into_iter().flat_map(f32::to_le_bytes).collect(),
            )),
        }),
    });
}

#[test]
fn only_the_visible_product_observes_and_stale_values_are_cleared() {
    let mut mirrors = mirrors();
    let (mut model, [demanded, applied]) = model();
    assert!(apply_intents(&mut mirrors, &mut model, false).is_empty());
    let requests = apply_intents(&mut mirrors, &mut model, true);
    let [
        AdapterRequest::RequestObservation {
            observation,
            source,
            ..
        },
    ] = requests.as_slice()
    else {
        panic!("expected one visible product request, got {requests:?}");
    };
    assert_eq!(*source, demanded);
    assert_eq!(observation.binding, ViewBinding::Demanded);

    publish(
        &mut model,
        demanded,
        DEMANDED_PDM_COMMAND_V1,
        1,
        [-2.0, 1.0, 0.0],
    );
    apply_intents(&mut mirrors, &mut model, true);
    assert_eq!(mirrors.sample().unwrap().values, [-2.0, 1.0, 0.0]);
    assert!(mirrors.is_streaming());

    mirrors.switch_panel(true);
    assert!(matches!(
        apply_intents(&mut mirrors, &mut model, true).as_slice(),
        [AdapterRequest::StopObservation { .. }, AdapterRequest::RequestObservation { source, .. }] if *source == applied
    ));
    assert!(mirrors.sample().is_none());
    publish(
        &mut model,
        applied,
        APPLIED_DM_COMMAND_OPD_UM_V1,
        1,
        [4.0; 3],
    );
    apply_intents(&mut mirrors, &mut model, true);
    assert_eq!(mirrors.sample().unwrap().values, [4.0; 3]);
    publish(
        &mut model,
        applied,
        APPLIED_DM_COMMAND_OPD_UM_V1,
        2,
        [f32::NAN; 3],
    );
    apply_intents(&mut mirrors, &mut model, true);
    assert!(mirrors.sample().is_none());
    assert_eq!(mirrors.status(), "Incompatible data");

    assert!(matches!(
        apply_intents(&mut mirrors, &mut model, false).as_slice(),
        [AdapterRequest::StopObservation { .. }]
    ));
    mirrors.reset();
    assert!(mirrors.sample().is_none());
}

#[test]
fn terminal_draws_command_order_units_and_measurements() {
    let mut mirrors = mirrors();
    let (mut model, [demanded, _]) = model();
    apply_intents(&mut mirrors, &mut model, true);
    publish(
        &mut model,
        demanded,
        DEMANDED_PDM_COMMAND_V1,
        1,
        [-2.0, 1.0, 0.0],
    );
    apply_intents(&mut mirrors, &mut model, true);
    let mut terminal = Terminal::new(TestBackend::new(110, 28)).unwrap();
    let frame = terminal
        .draw(|frame| {
            crate::mirror_view::draw(
                frame,
                frame.area(),
                &mirrors,
                &mut crate::mouse::MouseTargets::default(),
            )
        })
        .unwrap();
    let text = frame
        .buffer
        .content
        .iter()
        .map(|cell| cell.symbol())
        .collect::<String>();
    assert!(text.contains("Actuator 1 / 3 · column 2, row 2"));
    assert!(text.contains("-2.0000e0 µm OPD"));
    assert!(text.contains("RMS 1.2910e0"));
    assert!(text.contains("-2.000e0 █████████████████████████ +2.000e0"));
    let selected = frame
        .buffer
        .content
        .iter()
        .filter(|cell| cell.bg == Color::Yellow)
        .count();
    assert_eq!(
        selected, 1,
        "the selected command is the lower half of column two"
    );
    mirrors.select_actuator(true);
    assert_eq!(mirrors.actuator, 1);
    mirrors.select_actuator(false);
    mirrors.select_actuator(false);
    assert_eq!(mirrors.actuator, 0);
    mirrors.switch_panel(false);
    assert_eq!(mirrors.selected(), 1);
}

#[test]
fn side_colorbar_preserves_grid_size_and_falls_back_in_a_narrow_pane() {
    let mut mirrors = mirrors_with_grid(24, 10);
    let (mut model, [demanded, _]) = model();
    apply_intents(&mut mirrors, &mut model, true);
    publish(
        &mut model,
        demanded,
        DEMANDED_PDM_COMMAND_V1,
        1,
        [-2.0, 1.0, 0.0],
    );
    apply_intents(&mut mirrors, &mut model, true);

    for (width, beside) in [(110, true), (42, false)] {
        let mut terminal = Terminal::new(TestBackend::new(width, 28)).unwrap();
        let mut mouse = crate::mouse::MouseTargets::default();
        let frame = terminal
            .draw(|frame| crate::mirror_view::draw(frame, frame.area(), &mirrors, &mut mouse))
            .unwrap();
        let grid = mouse.grid.unwrap().area;
        assert_eq!((grid.width, grid.height), (24, 5));
        let top = &frame.buffer[(grid.right() + 1, grid.y)];
        let bottom = &frame.buffer[(grid.right() + 1, grid.bottom() - 1)];
        if beside {
            assert_eq!(top.symbol(), "▀");
            assert_eq!(top.fg, Color::Rgb(221, 69, 51));
            assert_eq!(bottom.bg, Color::Rgb(55, 112, 211));
            assert_eq!(frame.buffer[(grid.right() + 4, grid.y)].symbol(), "+");
            assert_eq!(
                frame.buffer[(grid.right() + 4, grid.bottom() - 1)].symbol(),
                "-"
            );
        } else {
            assert_eq!(top.symbol(), " ");
            assert!(frame.buffer.content.iter().any(|cell| cell.symbol() == "█"));
        }
    }
}

#[test]
fn mouse_picks_a_visible_actuator_and_cycles_shared_cells() {
    use crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};

    let mut app = crate::app::App::new(None, None);
    app.mirrors = mirrors();
    app.page = crate::app::Page::Mirrors;
    let (mut model, [demanded, _]) = model();
    apply_intents(&mut app.mirrors, &mut model, true);
    publish(
        &mut model,
        demanded,
        DEMANDED_PDM_COMMAND_V1,
        1,
        [-2.0, 1.0, 0.0],
    );
    apply_intents(&mut app.mirrors, &mut model, true);

    let mut terminal = Terminal::new(TestBackend::new(110, 28)).unwrap();
    let mut mouse = crate::mouse::MouseTargets::default();
    terminal
        .draw(|frame| {
            mouse = crate::view::draw(frame, &app);
        })
        .unwrap();
    let grid = mouse.grid.as_ref().unwrap().area;
    let click = |app: &mut crate::app::App, column, row| {
        mouse.handle(
            app,
            MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column,
                row,
                modifiers: KeyModifiers::empty(),
            },
        )
    };
    assert!(click(&mut app, grid.x + 1, grid.y));
    assert_eq!(app.mirrors.actuator, 1);
    assert!(click(&mut app, grid.x + 1, grid.y));
    assert_eq!(app.mirrors.actuator, 0);
    assert!(click(&mut app, grid.x, grid.y));
    assert_eq!(app.mirrors.actuator, 2);
}
