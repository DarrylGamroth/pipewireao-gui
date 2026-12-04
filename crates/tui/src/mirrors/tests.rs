use super::*;
use pipewireao_gui::{
    client::{
        AdapterEvent, AdapterRequest, ClientModel, ConnectionGeneration, ConnectionStatus,
        GraphSnapshot, NdArrayElementType, NdArrayFrameSnapshot, NdArrayLayout, NodeIdentity,
        NodeSnapshot, SampleBytes, SampleHeader, SampleSnapshot, ViewBinding,
    },
    operator_view::parse_and_validate,
    schemas::{
        APPLIED_DM_COMMAND_OPD_UM_V1, DEMANDED_PDM_COMMAND_V1, PDM_CONSTRAINT_FEEDBACK_V1,
        PDM_CORRECTION_ROLE_V1,
    },
};
use ratatui::{Terminal, backend::TestBackend, style::Color};
use std::sync::Arc;

fn mirrors() -> Mirrors {
    mirrors_with_grid(2, 2)
}

fn mirrors_with_grid(columns: usize, rows: usize) -> Mirrors {
    mirror_fixture(columns, rows, "[[2, 2], [2, 1], [1, 1]]", "")
}

fn mirror_fixture(columns: usize, rows: usize, positions: &str, feedback: &str) -> Mirrors {
    let config = format!(
        r#"schema_version: 11
view:
- id: dm
  title: Test mirror
  kind: deformable_mirror_actuator_map
{feedback}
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
      command_positions: {positions}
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
    model_with_sources([("dm.demanded", "demand"), ("dm.applied", "applied")])
}

fn model_with_sources<const N: usize>(
    bindings: [(&str, &str); N],
) -> (ClientModel, [NodeIdentity; N]) {
    let mut model = ClientModel::default();
    let generation = ConnectionGeneration(1);
    let sources = std::array::from_fn(|index| NodeIdentity::new(generation, 10 + index as u64));
    model.reduce_event(AdapterEvent::Graph {
        generation,
        revision: 1,
        snapshot: GraphSnapshot {
            connection_status: ConnectionStatus::Connected,
            nodes: sources
                .into_iter()
                .zip(bindings)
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
    publish_array(
        model,
        source,
        schema,
        revision,
        None,
        NdArrayElementType::F32Le,
        values.into_iter().flat_map(f32::to_le_bytes).collect(),
    );
}

fn publish_array(
    model: &mut ClientModel,
    source: NodeIdentity,
    schema: &str,
    revision: u64,
    header: Option<SampleHeader>,
    element_type: NdArrayElementType,
    bytes: Vec<u8>,
) {
    let element_size = if element_type == NdArrayElementType::U8 {
        1
    } else {
        4
    };
    let count = (bytes.len() / element_size) as u32;
    model.reduce_event(AdapterEvent::Sample {
        generation: source.connection_generation,
        sample: SampleSnapshot::NdArray(NdArrayFrameSnapshot {
            source,
            sample_revision: revision,
            header,
            metadata_records: Vec::new(),
            acquisition: None,
            trigger_classification: None,
            optical_classification: None,
            native_shape: vec![count],
            native_rank: 1,
            rows: 1,
            columns: count,
            element_type,
            layout: NdArrayLayout::RowMajor,
            schema: schema.into(),
            bytes: Arc::new(SampleBytes::new(bytes)),
        }),
    });
}

#[test]
fn clipping_animation_paints_both_mirror_sizes_and_resets_when_hidden() {
    for (side, count) in [(11, 97), (48, 2304)] {
        let positions = (0..side * side)
            .rev()
            .take(count)
            .map(|i| [i % side + 1, i / side + 1])
            .collect::<Vec<_>>();
        let lower = vec![-1.0; count];
        let upper = vec![1.0; count];
        let feedback = format!(
            r#"  native_feedback:
    frame_association: spa_header_sequence
    units: µm OPD
    correction_role:
      source: {{ node_name: dm.roles, media_name: roles }}
      expected_schema: {PDM_CORRECTION_ROLE_V1}
    constraint_feedback:
      source: {{ node_name: dm.constraints, media_name: constraints }}
      expected_schema: {PDM_CONSTRAINT_FEEDBACK_V1}
    limiter: {{ kind: amplitude, lower: {lower:?}, upper: {upper:?} }}"#
        );
        let mut mirrors = mirror_fixture(side, side, &format!("{positions:?}"), &feedback);
        let (mut model, [demand, roles, constraints]) = model_with_sources([
            ("dm.demanded", "demand"),
            ("dm.roles", "roles"),
            ("dm.constraints", "constraints"),
        ]);
        assert_eq!(apply_intents(&mut mirrors, &mut model, true).len(), 3);
        let actuator = count - 1;
        let mut publish = |mirrors: &mut Mirrors, revision, residual| {
            let header = Some(SampleHeader {
                sequence: revision,
                timestamp_nanoseconds: Some(revision as i64 * 20_000_000),
                flags: 0,
                offset: 0,
                discontinuity: false,
                corrupted: false,
            });
            let mut demanded = vec![0.0_f32; count];
            demanded[actuator] = 1.0;
            let mut constraint = vec![0.0_f32; count];
            constraint[actuator] = residual;
            let floats = |values: Vec<f32>| values.into_iter().flat_map(f32::to_le_bytes).collect();
            for (source, schema, element_type, bytes) in [
                (
                    demand,
                    DEMANDED_PDM_COMMAND_V1,
                    NdArrayElementType::F32Le,
                    floats(demanded),
                ),
                (
                    roles,
                    PDM_CORRECTION_ROLE_V1,
                    NdArrayElementType::U8,
                    vec![1; count],
                ),
                (
                    constraints,
                    PDM_CONSTRAINT_FEEDBACK_V1,
                    NdArrayElementType::F32Le,
                    floats(constraint),
                ),
            ] {
                publish_array(
                    &mut model,
                    source,
                    schema,
                    revision,
                    header,
                    element_type,
                    bytes,
                );
            }
            apply_intents(mirrors, &mut model, true);
        };
        let level = |mirrors: &Mirrors| mirrors.sample().unwrap().clipping_level(actuator);
        let mut terminal = Terminal::new(TestBackend::new(65, 28)).unwrap();
        let mut painted = |mirrors: &Mirrors, color| {
            terminal
                .draw(|frame| {
                    crate::mirror_view::draw(
                        frame,
                        frame.area(),
                        mirrors,
                        &mut crate::mouse::MouseTargets::default(),
                    )
                })
                .unwrap()
                .buffer
                .content
                .iter()
                .any(|cell| {
                    matches!(cell.symbol(), "▀" | "▄") && (cell.fg == color || cell.bg == color)
                })
        };

        mirrors.actuator = actuator;
        publish(&mut mirrors, 1, 0.0);
        assert!(!mirrors.update_clipping(0.0));
        publish(&mut mirrors, 2, 0.25);
        assert!(mirrors.update_clipping(0.04));
        assert!((level(&mirrors) - 0.5).abs() < 1e-5);
        assert!(painted(&mirrors, Color::Rgb(255, 128, 128)));
        assert!(mirrors.update_clipping(0.08));
        assert_eq!(level(&mirrors), 1.0);
        assert!(painted(&mirrors, Color::Rgb(255, 0, 255)));
        publish(&mut mirrors, 3, 0.0);
        assert_eq!(
            mirrors
                .sample()
                .unwrap()
                .feedback(actuator)
                .unwrap()
                .clipping,
            None
        );
        for step in 9..32 {
            assert!(mirrors.update_clipping(f64::from(step) * 0.01));
            assert_eq!(level(&mirrors), 1.0);
        }
        for step in 32..=175 {
            mirrors.update_clipping(f64::from(step) * 0.01);
            if step == 102 {
                assert!((level(&mirrors) - 0.5).abs() < 0.01);
            }
        }
        assert_eq!(level(&mirrors), 0.0);
        assert!(!mirrors.update_clipping(1.76));
        assert!(painted(&mirrors, Color::Rgb(255, 255, 0)));

        publish(&mut mirrors, 4, 0.25);
        assert!(mirrors.update_clipping(1.8));
        apply_intents(&mut mirrors, &mut model, false);
        assert!(mirrors.update_clipping(1.81));
        assert!(!mirrors.clipping_animating());
        apply_intents(&mut mirrors, &mut model, true);
        assert!(!mirrors.update_clipping(1.82));
    }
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
        .filter(|cell| cell.bg == Color::Rgb(255, 255, 0))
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
