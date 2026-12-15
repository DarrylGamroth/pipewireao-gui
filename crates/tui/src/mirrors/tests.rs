use super::*;
use pipewireao_gui::{
    client::{
        AdapterEvent, AdapterRequest, ClientModel, ConnectionGeneration, ConnectionStatus,
        GraphSnapshot, NdArrayElementType, NdArrayFrameSnapshot, NdArrayLayout, NodeIdentity,
        NodeSnapshot, SampleBytes, SampleHeader, SampleSnapshot, ViewBinding,
    },
    operator_view::parse_and_validate,
    schemas::{
        ACTUATOR_COMMAND_OPD_M_V1, APPLIED_DM_COMMAND_OPD_UM_V1, DEMANDED_PDM_COMMAND_V1,
        PDM_CONSTRAINT_FEEDBACK_V1, PDM_CORRECTION_ROLE_V1,
    },
};
use ratatui::{Terminal, backend::TestBackend, style::Color};
use std::sync::Arc;

#[test]
fn paired_presets_follow_command_index_and_reject_replaced_sources() {
    use pipewireao_gui::view_panel::ChartKind;
    let mut mirrors = mirrors();
    mirrors.set_actuator(0, 2);
    let (model, _) = model();
    let mut choices = mirrors.chart_presets(0, model.snapshot());
    assert_eq!(choices.len(), 3);
    let (kind, pair, _) = choices.pop().unwrap();
    let mut charts = pair
        .create_group(kind, model.snapshot(), |id| id == "runtime-chart-1")
        .unwrap();
    assert_eq!(charts.len(), 2);
    assert_ne!(charts[0].id(), charts[1].id());
    for (view, role) in charts.iter_mut().zip(["Demanded", "Applied"]) {
        assert!(view.title().contains("actuator 3"));
        let settings = view.chart_settings().unwrap();
        assert!(settings.presentation().link_cursor);
        assert_eq!(settings.channels()[0].index, 2);
        assert_eq!(settings.channels()[0].title, role);
        assert_eq!(settings.units(), "µm OPD");
    }
    assert!(
        pair.create_group(ChartKind::Xy, model.snapshot(), |_| false)
            .is_err()
    );
    let mut changed = model.snapshot().clone();
    changed.nodes.pop();
    assert!(pair.create_group(kind, &changed, |_| false).is_err());
}

fn mirrors() -> Mirrors {
    mirrors_with_grid(2, 2)
}

fn mirrors_with_grid(columns: usize, rows: usize) -> Mirrors {
    mirror_fixture(columns, rows, "[[2, 2], [2, 1], [1, 1]]", "")
}

fn mirror_fixture(columns: usize, rows: usize, positions: &str, feedback: &str) -> Mirrors {
    mirror_fixture_with_demanded(
        columns,
        rows,
        positions,
        feedback,
        ("µm OPD", DEMANDED_PDM_COMMAND_V1),
    )
}

fn mirror_fixture_with_demanded(
    columns: usize,
    rows: usize,
    positions: &str,
    feedback: &str,
    (units, schema): (&str, &str),
) -> Mirrors {
    let config = format!(
        r#"schema_version: 11
view:
- id: dm
  title: Test mirror
  kind: deformable_mirror_actuator_map
{feedback}
  native_demanded:
    units: {units}
    expected_schema: {schema}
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

pub(crate) fn model_with_sources<const N: usize>(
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
    let visible = session_matches
        .then_some(mirrors.selected())
        .into_iter()
        .collect();
    observe_panels(mirrors, model, visible)
}

fn observe_panels(
    mirrors: &mut Mirrors,
    model: &mut ClientModel,
    visible: Vec<usize>,
) -> Vec<AdapterRequest> {
    let requests = mirrors
        .observe(model.snapshot(), visible)
        .into_iter()
        .flat_map(|intent| model.reduce_intent(intent))
        .collect::<Vec<_>>();
    for request in &requests {
        model.adapter_submission_succeeded(request);
    }
    requests
}

pub(crate) fn publish(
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

pub(crate) fn publish_array(
    model: &mut ClientModel,
    source: NodeIdentity,
    schema: &str,
    revision: u64,
    header: Option<SampleHeader>,
    element_type: NdArrayElementType,
    bytes: Vec<u8>,
) {
    let element_size = match element_type {
        NdArrayElementType::U8 => 1,
        NdArrayElementType::F64Le => 8,
        _ => 4,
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
        let publish = |mirrors: &mut Mirrors, model: &mut ClientModel, revision, residual| {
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
                publish_array(model, source, schema, revision, header, element_type, bytes);
            }
            apply_intents(mirrors, model, true);
        };
        let level = |mirrors: &Mirrors| {
            mirrors
                .sample(mirrors.selected())
                .unwrap()
                .clipping_level(actuator)
        };
        let mut terminal = Terminal::new(TestBackend::new(65, 28)).unwrap();
        let mut painted = |mirrors: &Mirrors, color| {
            terminal
                .draw(|frame| {
                    crate::mirror_view::draw_panel(
                        frame,
                        frame.area(),
                        mirrors,
                        mirrors.selected(),
                        Default::default(),
                    );
                })
                .unwrap()
                .buffer
                .content
                .iter()
                .any(|cell| {
                    matches!(cell.symbol(), "▀" | "▄") && (cell.fg == color || cell.bg == color)
                })
        };

        mirrors.set_actuator(mirrors.selected(), actuator);
        publish(&mut mirrors, &mut model, 1, 0.0);
        assert!(!mirrors.update_clipping(0.0));
        let sample = mirrors.sample(mirrors.selected()).unwrap();
        let levels = |map_limit| {
            sample
                .meter_levels(
                    &mut Default::default(),
                    0.,
                    &Default::default(),
                    sample.measurements().unwrap(),
                    map_limit,
                )
                .unwrap()
        };
        assert_eq!(levels(0.25), levels(1.0));
        assert_eq!(levels(4.), levels(1.0));
        publish(&mut mirrors, &mut model, 2, 0.25);
        assert!(mirrors.update_clipping(0.04));
        assert!((level(&mirrors) - 0.5).abs() < 1e-5);
        assert!(painted(&mirrors, Color::Rgb(255, 128, 128)));
        assert!(mirrors.update_clipping(0.08));
        assert_eq!(level(&mirrors), 1.0);
        assert!(painted(&mirrors, Color::Rgb(255, 0, 255)));
        publish(&mut mirrors, &mut model, 3, 0.0);
        assert_eq!(
            mirrors
                .sample(mirrors.selected())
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

        publish(&mut mirrors, &mut model, 4, 0.25);
        assert!(mirrors.update_clipping(1.8));
        apply_intents(&mut mirrors, &mut model, false);
        assert!(mirrors.update_clipping(1.81));
        assert!(!mirrors.clipping_animating());
        apply_intents(&mut mirrors, &mut model, true);
        assert!(!mirrors.update_clipping(1.82));
        // The first fresh unclipped acquisition must not replay an event
        // from the previous subscription, even if the node is unchanged.
        publish(&mut mirrors, &mut model, 5, 0.0);
        assert_eq!(
            mirrors.sample(mirrors.selected()).unwrap().clipped_count(),
            Some(0)
        );
        assert!(!mirrors.update_clipping(1.83));
        assert!(!mirrors.update_clipping(1.87));
        assert_eq!(level(&mirrors), 0.0);
        publish(&mut mirrors, &mut model, 6, 0.25);
        assert!(mirrors.update_clipping(1.91));
        assert!(level(&mirrors) > 0.0);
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
    assert_eq!(
        mirrors.sample(mirrors.selected()).unwrap().values,
        [-2.0, 1.0, 0.0]
    );
    assert!(mirrors.is_streaming());

    mirrors.switch_panel(true);
    assert!(matches!(
        apply_intents(&mut mirrors, &mut model, true).as_slice(),
        [AdapterRequest::StopObservation { .. }, AdapterRequest::RequestObservation { source, .. }] if *source == applied
    ));
    assert!(mirrors.sample(mirrors.selected()).is_none());
    publish(
        &mut model,
        applied,
        APPLIED_DM_COMMAND_OPD_UM_V1,
        1,
        [4.0; 3],
    );
    apply_intents(&mut mirrors, &mut model, true);
    assert_eq!(mirrors.sample(mirrors.selected()).unwrap().values, [4.0; 3]);
    publish(
        &mut model,
        applied,
        APPLIED_DM_COMMAND_OPD_UM_V1,
        2,
        [f32::NAN; 3],
    );
    apply_intents(&mut mirrors, &mut model, true);
    assert!(mirrors.sample(mirrors.selected()).is_none());
    assert_eq!(mirrors.status(mirrors.selected()), "Incompatible data");

    assert!(matches!(
        apply_intents(&mut mirrors, &mut model, false).as_slice(),
        [AdapterRequest::StopObservation { .. }]
    ));
    mirrors.reset();
    assert!(mirrors.sample(mirrors.selected()).is_none());
}

#[test]
fn small_mirror_uses_one_row_each_for_rms_and_range() {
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
    let mut terminal = Terminal::new(TestBackend::new(56, 23)).unwrap();
    let result = terminal
        .draw(|frame| {
            crate::mirror_view::draw_panel(
                frame,
                frame.area(),
                &mirrors,
                mirrors.selected(),
                Default::default(),
            );
        })
        .unwrap();
    let rows: Vec<String> = result
        .buffer
        .content
        .chunks(56)
        .map(|row| row.iter().map(|cell| cell.symbol()).collect())
        .collect();
    let row = |label: &str| rows.iter().find(|line| line.contains(label)).unwrap();
    assert!(row("RMS").contains("1.29099 █████████"));
    assert!(row("Minimum").contains("-2.00000 ████│████"));
    assert!(row("Maximum").contains("1.00000"));
    assert!(!row("Maximum").contains('█'));
    assert!(row("Actuator").contains("1 / 3"));
}

#[test]
fn terminal_draws_command_order_units_and_measurements() {
    let mut mirrors = mirrors();
    mirrors.displays[0].scale = crate::view::MapScale::Compact;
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
            crate::mirror_view::draw_panel(
                frame,
                frame.area(),
                &mirrors,
                mirrors.selected(),
                Default::default(),
            );
        })
        .unwrap();
    let rows: Vec<String> = frame
        .buffer
        .content
        .chunks(110)
        .map(|row| row.iter().map(|cell| cell.symbol()).collect())
        .collect();
    let field = |label: &str| {
        let (row, end) = rows
            .iter()
            .find_map(|row| row.find(label).map(|start| (row, start + label.len())))
            .unwrap();
        let value = row[end..].trim_start();
        let column = row[..end].chars().count() + row[end..].len() - value.len();
        (column, value.split_whitespace().next().unwrap())
    };
    let (value_column, _) = field("Actuator");
    assert_eq!(field("column"), (value_column, "2"));
    assert_eq!(field("row"), (value_column, "2"));
    assert_eq!(field("Value"), (value_column, "-2.00000"));
    assert_eq!(field("Units"), (value_column, "µm"));
    let (measurements_column, rms) = field("RMS");
    assert_eq!(rms, "1.29099");
    assert_eq!(field("Minimum"), (measurements_column - 1, "-2.00000"));
    assert_eq!(field("Maximum"), (measurements_column, "1.00000"));
    assert!(
        rows.iter()
            .any(|row| row.contains("µm OPD") && row.contains("Units"))
    );
    assert!(
        rows.iter()
            .any(|row| row.contains("-2.000 █████████████████████████ +2.000"))
    );
    let track = |label: &str| {
        let row = rows.iter().position(|row| row.contains(label)).unwrap();
        let cells = &frame.buffer.content[row * 110..][..110];
        let start = cells.iter().position(|cell| cell.symbol() == "█").unwrap();
        &cells[start..]
    };
    let rms = track("RMS");
    assert_eq!(
        rms[..32].iter().filter(|cell| cell.symbol() == "█").count(),
        32
    );
    // The minimum is at the negative limit and the maximum is at half scale.
    let range = &track("Minimum")[..31];
    assert_eq!(range[15].symbol(), "│");
    let components = |color| match color {
        Color::Rgb(r, g, b) => [r, g, b],
        _ => panic!("expected an RGB meter"),
    };
    let low = components(range[0].fg);
    let center = components(range[14].fg);
    let high = components(range[30].fg);
    assert!(low[0] > low[2] && center[2] > center[0]);
    assert!(high[0] < low[0] / 2);
    assert!(components(range[22].fg)[1] > components(range[24].fg)[1] * 2);
    assert!(components(rms[0].fg)[2] > 190 && components(rms[31].fg)[0] < 80);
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
    assert_eq!(mirrors.actuator(mirrors.selected()), 1);
    mirrors.select_actuator(false);
    mirrors.select_actuator(false);
    assert_eq!(mirrors.actuator(mirrors.selected()), 0);
    mirrors.switch_panel(false);
    assert_eq!(mirrors.selected(), 1);
}

#[test]
fn terminal_displays_metre_opd_mirror_in_metric_units_and_edits_in_native_metres() {
    for (value, display, units, custom_limit) in
        [(8e-7, 0.8, "µm OPD", 3e-6), (3e-9, 3.0, "nm OPD", 3e-9)]
    {
        let mut mirrors = mirror_fixture_with_demanded(
            2,
            2,
            "[[2, 2], [2, 1], [1, 1]]",
            "",
            ("m OPD", ACTUATOR_COMMAND_OPD_M_V1),
        );
        let (mut model, [demanded, _]) = model();
        apply_intents(&mut mirrors, &mut model, true);
        let values = [value; 3];
        publish(&mut model, demanded, ACTUATOR_COMMAND_OPD_M_V1, 1, values);
        apply_intents(&mut mirrors, &mut model, true);
        assert_eq!(mirrors.sample(0).unwrap().values, values);

        let mut terminal = Terminal::new(TestBackend::new(110, 28)).unwrap();
        let frame = terminal
            .draw(|frame| {
                crate::mirror_view::draw_panel(
                    frame,
                    frame.area(),
                    &mirrors,
                    0,
                    Default::default(),
                );
            })
            .unwrap();
        let rendered: String = frame
            .buffer
            .content
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        for label in [
            units.to_owned(),
            format!(" {display:.5}"),
            format!("+{display:.3}"),
            format!("-{display:.3}"),
        ] {
            assert!(rendered.contains(&label), "missing {label}");
        }
        mirrors.toggle_settings();
        choose_option(&mut mirrors, "Range", "Custom");
        use_setting(&mut mirrors, &format!("Display limit ({units})"));
        setting_keys(
            &mut mirrors,
            [
                crossterm::event::KeyCode::Char('3'),
                crossterm::event::KeyCode::Enter,
            ],
        );
        assert_eq!(
            mirrors.display(0).presentation.symmetric_limit,
            Some(custom_limit)
        );
        assert_eq!(mirrors.sample(0).unwrap().values, values);
    }
}

#[test]
fn terminal_editable_mirror_limit_preserves_native_value() {
    use crossterm::event::KeyCode;

    let mut mirrors = mirror_fixture_with_demanded(
        2,
        2,
        "[[2, 2], [2, 1], [1, 1]]",
        "",
        ("m OPD", ACTUATOR_COMMAND_OPD_M_V1),
    );
    let (mut model, [demanded, _]) = model();
    let native_limit = 1.234567e-6_f32;
    apply_intents(&mut mirrors, &mut model, true);
    publish(
        &mut model,
        demanded,
        ACTUATOR_COMMAND_OPD_M_V1,
        1,
        [native_limit; 3],
    );
    apply_intents(&mut mirrors, &mut model, true);
    mirrors.toggle_settings();
    choose_option(&mut mirrors, "Range", "Custom");
    assert_eq!(
        mirrors.display(0).presentation.symmetric_limit,
        Some(native_limit)
    );

    use_setting(&mut mirrors, "Display limit (µm OPD)");
    // A trailing zero changes the input text without changing its numeric value.
    setting_keys(
        &mut mirrors,
        [KeyCode::End, KeyCode::Char('0'), KeyCode::Enter],
    );
    assert!(mirrors.settings.as_ref().unwrap().input_mode().is_none());
    assert_eq!(
        mirrors.display(0).presentation.symmetric_limit,
        Some(native_limit)
    );
}

fn setting_keys(mirrors: &mut Mirrors, keys: impl IntoIterator<Item = crossterm::event::KeyCode>) {
    let (settings, view, display) = mirrors.settings_parts().unwrap();
    let rtc = pipewireao_gui::rtc::RtcSnapshot::default();
    for key in keys {
        settings.key(key, view, &rtc, false, display);
    }
}

fn choose_option(mirrors: &mut Mirrors, label: &str, value: &str) {
    use crossterm::event::KeyCode;
    use_setting(mirrors, label);
    setting_keys(
        mirrors,
        value.chars().map(KeyCode::Char).chain([KeyCode::Enter]),
    );
}

fn use_setting(mirrors: &mut Mirrors, label: &str) {
    use crossterm::event::KeyCode;
    setting_keys(mirrors, [KeyCode::Char('/')]);
    setting_keys(mirrors, std::iter::repeat_n(KeyCode::Backspace, 32));
    setting_keys(mirrors, label.chars().map(KeyCode::Char));
    setting_keys(mirrors, [KeyCode::Enter, KeyCode::Enter]);
}

#[test]
fn settings_distinguish_observed_offset_metadata_from_the_configured_source() {
    use pipewireao_gui::{rtc::RtcSnapshot, schemas::PDM_ENGINEERING_OFFSET_V1};

    let (mut mirrors, mut model, source) = shape_fixture();
    mirrors.select_panel(mirrors.panel_count() - 1);
    apply_intents(&mut mirrors, &mut model, true);
    publish_array(
        &mut model,
        source,
        PDM_ENGINEERING_OFFSET_V1,
        1,
        Some(SampleHeader {
            sequence: 42,
            timestamp_nanoseconds: Some(9_007_199_254_740_993),
            flags: 0,
            offset: 0,
            discontinuity: false,
            corrupted: false,
        }),
        NdArrayElementType::F32Le,
        [0.0_f32; 3]
            .into_iter()
            .flat_map(f32::to_le_bytes)
            .collect(),
    );
    apply_intents(&mut mirrors, &mut model, true);
    let mut terminal = Terminal::new(TestBackend::new(36, 28)).unwrap();
    let mut screen = |mirrors: &mut Mirrors| {
        let (settings, view, display) = mirrors.settings_parts().unwrap();
        terminal
            .draw(|frame| {
                settings.draw(
                    frame,
                    frame.area(),
                    view,
                    &RtcSnapshot::default(),
                    false,
                    display,
                );
            })
            .unwrap()
            .buffer
            .content
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>()
    };
    let collapsed = screen(&mut mirrors);
    assert!(collapsed.contains("▶ Metadata · Observed offset"));
    assert!(collapsed.contains("▶ Details"));
    assert!(!collapsed.contains("Timestamp (ns)"));
    use_setting(&mut mirrors, "Metadata");
    let metadata = screen(&mut mirrors);
    assert!(metadata.contains("Timestamp (ns)"));
    assert!(metadata.contains("9007199254740993"));
    let (schema_start, schema_end) = PDM_ENGINEERING_OFFSET_V1.split_at(30);
    assert!(metadata.contains(schema_start) && metadata.contains(schema_end));
    assert!(!metadata.contains("dm.offset"));
    assert!(mirrors.settings.as_ref().unwrap().input_mode().is_none());
    assert!(!mirrors.views[0].dm_control_needs_update());

    apply_intents(&mut mirrors, &mut model, false);
    assert!(screen(&mut mirrors).contains("Data unavailable"));
    use_setting(&mut mirrors, "Details");
    let details = screen(&mut mirrors);
    assert!(details.contains("Node name"));
    assert!(details.contains("dm.offset"));
    assert!(details.contains("Media name"));
    assert!(!details.contains("Timestamp (ns)"));
}

#[test]
fn display_filters_affect_only_the_focused_map() {
    let mut mirrors = mirrors();
    let (mut model, [demanded, _]) = model();
    apply_intents(&mut mirrors, &mut model, true);
    let raw = [-2.0, 1.0, 0.0];
    publish(&mut model, demanded, DEMANDED_PDM_COMMAND_V1, 1, raw);
    apply_intents(&mut mirrors, &mut model, true);
    mirrors.toggle_settings();
    use_setting(&mut mirrors, "Remove piston");
    let sample = mirrors.sample(0).unwrap();
    let (values, _) = sample.displayed_values(&mirrors.display(0).presentation);
    assert_ne!(values.as_ref(), raw);
    assert!(values.iter().sum::<f32>().abs() < 1.0e-6);
    use_setting(&mut mirrors, "Remove tip/tilt");
    use_setting(&mut mirrors, "Correction roles");
    let sample = mirrors.sample(0).unwrap();
    let (values, fitted) = sample.displayed_values(&mirrors.display(0).presentation);
    assert!(fitted);
    assert!(values.iter().all(|value| value.abs() < 1.0e-6));
    assert_eq!(sample.values, raw);

    mirrors.switch_panel(true);
    assert!(!mirrors.display(1).presentation.remove_piston);
    assert!(!mirrors.display(1).presentation.remove_tip_tilt);
    assert!(!mirrors.show_correction_roles());
    mirrors.switch_panel(false);
    assert!(mirrors.display(0).presentation.remove_piston);
    assert!(mirrors.show_correction_roles());
    mirrors.reset();
    assert!(mirrors.display(0).presentation.remove_tip_tilt);
}

#[test]
fn choosing_a_colour_range_preserves_the_custom_display_limit() {
    use crossterm::event::KeyCode;
    use pipewireao_gui::{
        schemas::PDM_ENGINEERING_OFFSET_V1, view_panel::DeformableMirrorColourRange as Range,
    };

    let (mut mirrors, mut model, source) = shape_fixture();
    let panel = mirrors.panel_count() - 1;
    mirrors.select_panel(panel);
    apply_intents(&mut mirrors, &mut model, true);
    publish(&mut model, source, PDM_ENGINEERING_OFFSET_V1, 1, [0.25; 3]);
    apply_intents(&mut mirrors, &mut model, true);
    let range = |mirrors: &Mirrors| mirrors.display(panel).presentation.colour_range();
    let limit = |mirrors: &Mirrors| {
        mirrors
            .sample(panel)
            .unwrap()
            .display_limit(&mirrors.display(panel).presentation)
    };
    assert_eq!(range(&mirrors), Range::MirrorLimits);
    assert_eq!(limit(&mirrors), 1.0);
    choose_option(&mut mirrors, "Range", "Custom");
    assert_eq!(range(&mirrors), Range::Custom);
    let seeded = limit(&mirrors);
    use_setting(&mut mirrors, "Display limit");
    setting_keys(&mut mirrors, [KeyCode::Char('0'), KeyCode::Enter]);
    assert_eq!(limit(&mirrors), seeded);
    assert!(mirrors.settings.as_ref().unwrap().input_mode().is_some());
    setting_keys(
        &mut mirrors,
        [KeyCode::Backspace, KeyCode::Char('3'), KeyCode::Enter],
    );
    assert_eq!(limit(&mirrors), 3.0);
    choose_option(&mut mirrors, "Range", "Auto");
    assert_eq!(range(&mirrors), Range::Auto);
    choose_option(&mut mirrors, "Range", "Mirror limits");
    assert_eq!(range(&mirrors), Range::MirrorLimits);
    choose_option(&mut mirrors, "Range", "Custom");
    assert_eq!(limit(&mirrors), 3.0);
    assert!(!mirrors.views[0].dm_control_needs_update());
}

#[test]
fn side_colorbar_preserves_grid_size_and_falls_back_in_a_narrow_pane() {
    let mut mirrors = mirrors_with_grid(24, 10);
    mirrors.displays[0].scale = crate::view::MapScale::Compact;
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

    for (width, beside) in [(110, true), (33, false)] {
        let mut terminal = Terminal::new(TestBackend::new(width, 28)).unwrap();
        let mut grid = None;
        let frame = terminal
            .draw(|frame| {
                grid = crate::mirror_view::draw_panel(
                    frame,
                    frame.area(),
                    &mirrors,
                    0,
                    Default::default(),
                )
            })
            .unwrap();
        let grid = grid.unwrap().area;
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
    app.mirrors.displays[0].scale = crate::view::MapScale::Compact;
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
            mouse = crate::view::draw(frame, &mut app);
        })
        .unwrap();
    let grid = mouse.panels[0].2.as_ref().unwrap().area;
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
    assert_eq!(app.mirrors.actuator(app.mirrors.selected()), 1);
    assert_eq!(app.mirrors.actuator(1), 1);
    assert!(click(&mut app, grid.x + 1, grid.y));
    assert_eq!(app.mirrors.actuator(app.mirrors.selected()), 0);
    assert!(click(&mut app, grid.x, grid.y));
    assert_eq!(app.mirrors.actuator(app.mirrors.selected()), 2);

    app.mirrors.toggle_settings();
    choose_option(&mut app.mirrors, "Map scale", "Fit");
    app.mirrors.close_settings();
    terminal
        .draw(|frame| mouse = crate::view::draw(frame, &mut app))
        .unwrap();
    let scaled = mouse.panels[0].2.as_ref().unwrap().area;
    assert!(scaled.width > grid.width);
    assert_eq!(scaled.width / grid.width, scaled.height / grid.height);
    assert!(mouse.handle(
        &mut app,
        MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: scaled.right() - 1,
            row: scaled.bottom() - 1,
            modifiers: KeyModifiers::empty(),
        }
    ));
    assert_eq!(app.mirrors.actuator(app.mirrors.selected()), 0);
}

#[test]
fn checked_mirror_products_observe_together_and_survive_a_narrow_layout() {
    let mut app = crate::app::App::new(None, None);
    app.mirrors = mirrors();
    app.show_page(crate::app::Page::Mirrors);
    let visible = |app: &crate::app::App, slots| {
        crate::workspace::visible_panels(app, slots)
            .into_iter()
            .map(|panel| {
                let crate::workspace::Panel::Mirror(index) = panel else {
                    unreachable!()
                };
                index
            })
            .collect()
    };
    let (mut model, [demanded, applied]) = model();
    crate::workspace::apply(
        &mut app,
        pipewireao_gui::workspace_navigation::Action::Reveal(crate::workspace::Panel::Mirror(0)),
    );
    app.mirrors.switch_panel(true);
    assert_eq!(
        {
            let panels = visible(&app, 2);
            observe_panels(&mut app.mirrors, &mut model, panels)
        }
        .len(),
        2
    );
    publish(&mut model, demanded, DEMANDED_PDM_COMMAND_V1, 1, [1.0; 3]);
    publish(
        &mut model,
        applied,
        APPLIED_DM_COMMAND_OPD_UM_V1,
        1,
        [2.0; 3],
    );
    {
        let panels = visible(&app, 2);
        observe_panels(&mut app.mirrors, &mut model, panels)
    };

    let mut terminal = Terminal::new(TestBackend::new(132, 38)).unwrap();
    let mut mouse = crate::mouse::MouseTargets::default();
    terminal
        .draw(|frame| mouse = crate::view::draw(frame, &mut app))
        .unwrap();
    assert_eq!(mouse.panels.len(), 2);
    assert_eq!(app.mirrors.sample(0).unwrap().values, [1.0; 3]);
    assert_eq!(app.mirrors.sample(1).unwrap().values, [2.0; 3]);
    let first_map = mouse.panels[0].2.as_ref().unwrap().area;
    let second_map = mouse.panels[1].2.as_ref().unwrap().area;
    assert!(first_map.right() <= second_map.x);

    app.mirrors.select_actuator(true);
    let frame = terminal
        .draw(|frame| mouse = crate::view::draw(frame, &mut app))
        .unwrap();
    for map in [first_map, second_map] {
        assert_eq!(
            frame.buffer[(map.x + map.width / 2, map.y)].fg,
            Color::Rgb(255, 255, 0)
        );
    }
    let panels = visible(&app, 1);
    assert_eq!(
        observe_panels(&mut app.mirrors, &mut model, panels).len(),
        1
    );
    assert!(app.mirrors.sample(0).is_none());
    assert_eq!(app.mirrors.sample(1).unwrap().values, [2.0; 3]);
    assert_eq!(visible(&app, 2), [0, 1]);
    assert_eq!(app.mirrors.actuator(0), 1);
    assert!(matches!(
        { let panels = visible(&app, 2); observe_panels(&mut app.mirrors, &mut model, panels) }.as_slice(),
        [AdapterRequest::RequestObservation { source, .. }] if *source == demanded
    ));
}

#[test]
fn shape_settings_share_selection_with_sibling_products_only() {
    use crossterm::event::KeyCode;

    let (mut mirrors, _, _) = shape_fixture();
    let shape_panel = mirrors.panel_count() - 1;
    let mut second = mirrors.document.as_ref().unwrap().views()[0].clone();
    let OperatorViewSpec::DeformableMirrorActuatorMap(spec) = &mut second else {
        unreachable!();
    };
    spec.id = "second-mirror".into();
    mirrors.views.push(ViewPanel::new(second));
    mirrors.panels = mirror_panels(&mirrors.views);
    mirrors.displays.extend(
        mirrors.panels[shape_panel + 1..]
            .iter()
            .map(|&(v, role)| MapSettings::new(mirror_product(&mirrors.views[v], role))),
    );

    mirrors.set_actuator(0, 1);
    mirrors.select_panel(shape_panel);
    assert_eq!(mirrors.actuator(shape_panel), 1);
    use_setting(&mut mirrors, "Actuator");
    setting_keys(&mut mirrors, [KeyCode::Char('3'), KeyCode::Enter]);
    assert!(!mirrors.views[0].dm_control_needs_update());
    for panel in 0..=shape_panel {
        assert_eq!(mirrors.actuator(panel), 2);
    }
    assert_eq!(mirrors.actuator(shape_panel + 1), 0);
}

pub(crate) fn shape_fixture() -> (Mirrors, ClientModel, NodeIdentity) {
    shape_fixture_in_units(
        "µm OPD",
        pipewireao_gui::schemas::PDM_ENGINEERING_OFFSET_V1,
        1.0,
        0.5,
    )
}

fn shape_fixture_in_units(
    units: &str,
    offset_schema: &str,
    actuator_limit: f32,
    coefficient_limit: f32,
) -> (Mirrors, ClientModel, NodeIdentity) {
    use pipewireao_gui::{
        artifact::{ArrayLayout, ParameterBinding},
        dm_control::{
            Basis, BasisDefinition, FourierControlBinding, ShapeControlBinding, ShapeMode,
        },
        operator_view::NativeDeformableMirrorLimiter,
    };
    let mut mirrors = mirrors();
    let mut spec = mirrors.document.as_ref().unwrap().views()[0].clone();
    let OperatorViewSpec::DeformableMirrorActuatorMap(dm) = &mut spec else {
        unreachable!();
    };
    dm.native_demanded.as_mut().unwrap().units = units.into();
    dm.native_applied.as_mut().unwrap().units = units.into();
    let mut offset = dm.native_demanded.clone().unwrap();
    offset.source.node_name = "dm.offset".into();
    offset.source.media_name = "offset".into();
    offset.expected_schema = offset_schema.into();
    offset.limiter = Some(NativeDeformableMirrorLimiter::Amplitude {
        lower: vec![-actuator_limit; 3],
        upper: vec![actuator_limit; 3],
    });
    dm.native_engineering_offset = Some(offset);
    dm.native_shape_control = Some(Box::new(ShapeControlBinding {
        parameter: ParameterBinding {
            graph: "fixture-graph".into(),
            parameter: "offset".into(),
            title: "Offset".into(),
            shape: vec![3],
            layout: ArrayLayout::RowMajor,
            schema: offset_schema.into(),
            units: Some(units.into()),
        },
        controlled_actuators: None,
        bases: vec![
            Basis {
                id: "sampled".into(),
                name: "Sampled".into(),
                units: units.into(),
                coefficient_limit,
                normalization: "supplied".into(),
                definition: BasisDefinition::Sampled {
                    artifact_sha256: "a".repeat(64),
                    modes: vec![ShapeMode {
                        name: "Piston".into(),
                        values: vec![1.0; 3],
                    }],
                },
            },
            Basis {
                id: "fourier".into(),
                name: "Fourier".into(),
                units: units.into(),
                coefficient_limit,
                normalization: "sampled_rms".into(),
                definition: BasisDefinition::Fourier(FourierControlBinding {
                    axis_units: "cycles".into(),
                    positions: vec![[-0.2, 0.0], [0.0, 0.2], [0.2, 0.0]],
                    frequencies: vec![[1, 0], [0, 1], [0, 2]],
                }),
            },
        ],
    }));
    mirrors.views[0] = ViewPanel::new(spec);
    mirrors.panels = mirror_panels(&mirrors.views);
    mirrors.displays = mirrors
        .panels
        .iter()
        .map(|&(v, role)| MapSettings::new(mirror_product(&mirrors.views[v], role)))
        .collect();
    let (model, [offset]) = model_with_sources([("dm.offset", "offset")]);
    (mirrors, model, offset)
}

#[test]
fn shape_editors_display_metric_values_and_submit_native_metres() {
    use crossterm::event::KeyCode;
    use pipewireao_gui::{
        rtc::RtcSnapshot, schemas::REQUESTED_PDM_COMMAND_V1, view_panel::RtcPanelAction,
    };

    let rtc = RtcSnapshot {
        connected: true,
        fresh_status: true,
        generation: 1,
        session_id: Some("fixture".into()),
        ..Default::default()
    };
    let original = [8e-7, 0.0, 0.0];
    for (label, unchanged, invalid, replacement, error) in [
        (
            "Offset (µm OPD)",
            "0.8",
            "3",
            "1.2",
            "Offset is outside the actuator limits",
        ),
        (
            "Piston (nm OPD)",
            "0",
            "51",
            "5",
            "Enter a value from -50 to 50 nm OPD",
        ),
        (
            "Amplitude (nm OPD)",
            "0",
            "51",
            "5",
            "Enter a value from -50 to 50 nm OPD",
        ),
    ] {
        let (mut mirrors, mut model, source) =
            shape_fixture_in_units("m OPD", REQUESTED_PDM_COMMAND_V1, 2e-6, 5e-8);
        mirrors.select_panel(mirrors.panel_count() - 1);
        apply_intents(&mut mirrors, &mut model, true);
        publish(&mut model, source, REQUESTED_PDM_COMMAND_V1, 1, original);
        apply_intents(&mut mirrors, &mut model, true);
        mirrors.views[0].update_dm_control_at(&rtc, 0.0);

        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        let mut render = |mirrors: &mut Mirrors| {
            let (settings, view, display) = mirrors.settings_parts().unwrap();
            terminal
                .draw(|frame| {
                    settings.draw(frame, frame.area(), view, &rtc, true, display);
                })
                .unwrap()
                .buffer
                .content
                .iter()
                .map(|cell| cell.symbol())
                .collect::<String>()
        };
        let screen = render(&mut mirrors);
        for text in [
            "Sampled (nm OPD)",
            "Piston ",
            "Fourier",
            "X cycles",
            "Y cycles",
            "Phase (°)",
            "Amplitude (nm OPD)",
        ] {
            assert!(screen.contains(text), "Missing {text}");
        }
        assert!(!screen.contains("Piston ("));
        assert!(!screen.contains("Fourier ("));

        let send = |mirrors: &mut Mirrors, keys: Vec<KeyCode>| {
            let (settings, view, display) = mirrors.settings_parts().unwrap();
            for key in keys {
                settings.key(key, view, &rtc, true, display);
            }
        };
        let mut edit = |mirrors: &mut Mirrors, value: &str| {
            send(
                mirrors,
                std::iter::once(KeyCode::Char('/'))
                    .chain(std::iter::repeat_n(KeyCode::Backspace, 32))
                    .chain(label.chars().map(KeyCode::Char))
                    .chain([KeyCode::Enter, KeyCode::Enter])
                    .collect(),
            );
            assert!(render(mirrors).contains(&format!("{label}  {unchanged}")));
            send(
                mirrors,
                value
                    .chars()
                    .map(KeyCode::Char)
                    .chain([KeyCode::Enter])
                    .collect(),
            );
            render(mirrors)
        };
        edit(&mut mirrors, unchanged);
        assert_eq!(
            mirrors.views[0].dm_control_state().unwrap().draft(),
            original
        );
        assert!(
            mirrors.views[0]
                .take_dm_control_action(&rtc, true, 0.1)
                .is_none()
        );
        assert!(edit(&mut mirrors, invalid).contains(error));
        assert!(
            mirrors.views[0]
                .take_dm_control_action(&rtc, true, 0.2)
                .is_none()
        );
        send(&mut mirrors, vec![KeyCode::Esc]);
        edit(&mut mirrors, replacement);
        let control = mirrors.views[0].dm_control_state().unwrap();
        let expected = match label {
            "Offset (µm OPD)" => [1.2e-6, 0.0, 0.0],
            "Piston (nm OPD)" => {
                assert_eq!(control.coefficients(), &[5e-9]);
                [original[0] + 5e-9, 5e-9, 5e-9]
            }
            _ => {
                assert_eq!(control.fourier_contribution(1).unwrap().amplitude, 5e-9);
                assert_ne!(control.draft(), original);
                control.draft().try_into().unwrap()
            }
        };
        let Some(RtcPanelAction::ApplyDmOffset {
            binding, values, ..
        }) = mirrors.views[0].take_dm_control_action(&rtc, true, 1.0)
        else {
            panic!("Expected an edit for {label}");
        };
        assert_eq!(binding.units.as_deref(), Some("m OPD"));
        assert_eq!(binding.schema, REQUESTED_PDM_COMMAND_V1);
        assert_eq!(values, expected);
    }
}

#[test]
fn settings_search_and_explicit_shape_submission_keep_hidden_readback() {
    use crossterm::event::KeyCode;
    use pipewireao_gui::rtc::{RtcCommand, RtcRequest, RtcSnapshot};
    use pipewireao_gui::{schemas::PDM_ENGINEERING_OFFSET_V1, view_panel::RtcPanelAction};

    let (mut mirrors, mut model, source) = shape_fixture();
    mirrors.select_panel(mirrors.panel_count() - 1);
    assert!(matches!(
        apply_intents(&mut mirrors, &mut model, true).as_slice(),
        [AdapterRequest::RequestObservation { source: observed, .. }] if *observed == source
    ));
    publish(&mut model, source, PDM_ENGINEERING_OFFSET_V1, 1, [0.0; 3]);
    apply_intents(&mut mirrors, &mut model, true);
    let rtc = RtcSnapshot {
        connected: true,
        fresh_status: true,
        generation: 1,
        session_id: Some("fixture".into()),
        ..Default::default()
    };
    mirrors.views[0].update_dm_control_at(&rtc, 0.0);
    let mut send = |mirrors: &mut Mirrors, keys: &[KeyCode]| {
        for &key in keys {
            let (settings, view, display) = mirrors.settings_parts().unwrap();
            settings.key(key, view, &rtc, true, display);
        }
    };
    let edit = |mirrors: &mut Mirrors,
                send: &mut dyn FnMut(&mut Mirrors, &[KeyCode]),
                query: &str,
                value: &str| {
        send(mirrors, &[KeyCode::Char('/')]);
        for _ in 0..30 {
            send(mirrors, &[KeyCode::Backspace]);
        }
        send(
            mirrors,
            &query.chars().map(KeyCode::Char).collect::<Vec<_>>(),
        );
        send(mirrors, &[KeyCode::Enter, KeyCode::Enter]);
        send(
            mirrors,
            &value.chars().map(KeyCode::Char).collect::<Vec<_>>(),
        );
    };

    edit(&mut mirrors, &mut send, "FOURIER X CYC", "0");
    send(&mut mirrors, &[KeyCode::Enter]);
    assert_eq!(
        mirrors.views[0]
            .dm_control_state()
            .unwrap()
            .fourier_contribution(1)
            .unwrap()
            .frequency,
        [0, 1]
    );
    assert!(!mirrors.views[0].dm_control_needs_update());
    edit(&mut mirrors, &mut send, "Y cycles", "2");
    send(&mut mirrors, &[KeyCode::Enter]);
    assert_eq!(
        mirrors.views[0]
            .dm_control_state()
            .unwrap()
            .fourier_contribution(1)
            .unwrap()
            .frequency,
        [0, 2]
    );

    edit(&mut mirrors, &mut send, "Phase", "-181");
    send(&mut mirrors, &[KeyCode::Enter]);
    assert!(mirrors.settings.as_ref().unwrap().input_mode().is_some());
    send(&mut mirrors, &[KeyCode::Esc]);
    edit(&mut mirrors, &mut send, "Phase", "-90");
    send(&mut mirrors, &[KeyCode::Enter]);
    assert_eq!(
        mirrors.views[0]
            .dm_control_state()
            .unwrap()
            .fourier_contribution(1)
            .unwrap()
            .phase_degrees,
        -90.
    );
    assert!(!mirrors.views[0].dm_control_needs_update());

    edit(&mut mirrors, &mut send, "piston", "0.75");
    send(&mut mirrors, &[KeyCode::Enter]);
    assert!(!mirrors.views[0].dm_control_needs_update());
    send(&mut mirrors, &[KeyCode::Esc]);

    edit(&mut mirrors, &mut send, "piston", "0.25");
    assert!(!mirrors.views[0].dm_control_needs_update());
    send(&mut mirrors, &[KeyCode::Enter]);
    let Some(RtcPanelAction::ApplyDmOffset { values, .. }) =
        mirrors.views[0].take_dm_control_action(&rtc, true, 1.0)
    else {
        panic!("Expected an explicit offset action")
    };
    assert_eq!(values, [0.25; 3]);
    mirrors.views[0].set_dm_control_request(RtcRequest {
        id: "fixture-request".into(),
        generation: 1,
        session_id: rtc.session_id.clone(),
        command: RtcCommand::Parameter {
            graph: "fixture-graph".into(),
            parameter: "offset".into(),
            element_type: "F32_LE".into(),
            dimensions: vec![3],
            schema: PDM_ENGINEERING_OFFSET_V1.into(),
            path: "/fixture".into(),
        },
    });
    mirrors.close_settings();
    assert!(apply_intents(&mut mirrors, &mut model, false).is_empty());
    assert!(mirrors.views[0].dm_control_awaiting_observation());
    mirrors.views[0].update_dm_control_at(&rtc, 32.0);
    assert!(matches!(
        apply_intents(&mut mirrors, &mut model, false).as_slice(),
        [AdapterRequest::StopObservation { .. }]
    ));
}

#[test]
fn duplicate_mirror_shares_selection_without_duplicating_controls_or_observations() {
    let (mut maps, model, _) = shape_fixture();
    maps.select_panel(maps.panel_count() - 1);
    assert!(!maps.can_add_view(maps.selected));
    assert_eq!(maps.add_view(maps.selected), None);
    maps.select_panel(0);
    let original = maps.observe(model.snapshot(), vec![0]);
    let copy = maps.add_view(maps.selected).unwrap();
    assert_eq!(
        maps.observe(model.snapshot(), vec![0, copy]).len(),
        original.len()
    );
    assert_eq!(
        maps.observe(model.snapshot(), vec![copy]).len(),
        original.len()
    );
    maps.select_panel(copy);
    maps.toggle_correction_roles();
    assert_ne!(
        maps.display(copy).presentation.show_correction_roles,
        maps.display(0).presentation.show_correction_roles
    );
    maps.set_actuator(copy, 1);
    assert_eq!(maps.actuator(0), 1);
    let saved = maps.saved_views();
    let (mut restored, _, _) = shape_fixture();
    restored.restore_views(&saved);
    restored.reset();
    assert_eq!(restored.saved_views(), saved);
    assert_eq!(restored.title(copy), maps.title(copy));
}

#[test]
fn deleting_an_active_mirror_copy_preserves_settings_on_later_maps() {
    let (mut maps, model, _) = shape_fixture();
    assert!(maps.remove_view(0).is_none());
    let first = maps.add_view(0).unwrap();
    let second = maps.add_view(0).unwrap();
    maps.select_panel(second);
    maps.toggle_correction_roles();
    let roles = maps.display(second).presentation.show_correction_roles;
    maps.observe(model.snapshot(), vec![first, second]);
    maps.remove_view(first).unwrap();
    assert_eq!(maps.active, [first]);
    assert_eq!(maps.selected(), first);
    assert_eq!(
        maps.display(first).presentation.show_correction_roles,
        roles
    );
    maps.remove_view(first).unwrap();
    assert_eq!(maps.selected(), 0);
    assert!(maps.active.is_empty());
}
