use super::*;
use crate::{
    client::{
        ConnectionGeneration, NdArrayLayout, NodeSnapshot, SampleAcquisition, SampleBytes,
        SampleHeader,
    },
    operator_view::{ConfigLimits, OpticalClassification, parse_and_validate},
    test_ui::HeadlessContext as _,
    view_panel::{PanelContent, ViewPanel, ViewPanelOptions},
};
use std::sync::Arc;

const EXAMPLE: &str = include_str!("../../../../../config/focal-plane.example.yaml");

fn id(n: u32) -> NodeIdentity {
    NodeIdentity::new(ConnectionGeneration(7), u64::from(n))
}

fn packet_frame(n: u32, schema: &str, data: &[f64]) -> Frame {
    Frame {
        source: id(n),
        sample_revision: 1,
        schema: schema.into(),
        native_rank: 1,
        native_shape: vec![data.len() as u32],
        columns: data.len() as u32,
        rows: 1,
        layout: NdArrayLayout::RowMajor,
        element_type: NdArrayElementType::F64Le,
        acquisition: Some(SampleAcquisition {
            domain: [7; 16],
            generation: 11,
            sequence: 29,
        }),
        header: Some(SampleHeader {
            sequence: u64::from(n),
            timestamp_nanoseconds: Some(50),
            flags: 0,
            offset: 0,
            discontinuity: false,
            corrupted: false,
        }),
        bytes: Arc::new(SampleBytes::new(
            data.iter().flat_map(|v| v.to_le_bytes()).collect(),
        )),
        metadata_records: vec![],
        trigger_classification: None,
        optical_classification: None,
    }
}

fn detector(scc: bool) -> (ViewPanel, ClientSnapshot) {
    let doc = parse_and_validate(EXAMPLE, ConfigLimits::DEFAULT).unwrap();
    let mut view = ViewPanel::from_document(&doc).remove(usize::from(!scc));
    let mut snapshot = ClientSnapshot {
        connection_generation: Some(ConnectionGeneration(7)),
        connection_status: ConnectionStatus::Connected,
        ..Default::default()
    };
    let overlay = &view.ndarray().focal_plane.as_ref().unwrap().spec;
    let mut values = vec![];
    for [x, y] in &overlay.predicted_xy {
        values.extend([0., *x, *y, 42., 1., 2., 1.]);
        if scc {
            values.extend([0., 0., -0.5]);
        }
    }
    let bindings = [
        &view.ndarray().binding,
        &overlay.spots,
        overlay.registration.as_ref().unwrap(),
    ];
    for (index, source) in bindings.into_iter().enumerate() {
        snapshot.nodes.push(NodeSnapshot {
            identity: Some(id(index as u32 + 1)),
            name: source.node_name.clone(),
            media_name: source.media_name.clone(),
            media_class: "Data/Source".into(),
            ..Default::default()
        });
    }
    let mut image = packet_frame(1, &overlay.detector_schema, &vec![0.; 64 * 96]);
    image.native_shape = vec![64, 96];
    image.rows = 64;
    image.columns = 96;
    image.native_rank = 2;
    if scc {
        image.optical_classification = Some(OpticalClassification::Unfringed);
        snapshot
            .ndarray_optical_frames
            .insert((id(1), OpticalClassification::Unfringed), image.clone());
    }
    snapshot.ndarray_frames.insert(id(1), image);
    snapshot.ndarray_frames.insert(
        id(2),
        packet_frame(2, if scc { ORDERS } else { APERTURES }, &values),
    );
    snapshot.ndarray_frames.insert(
        id(3),
        packet_frame(
            3,
            if scc { GRID } else { REGISTRATION },
            &[0., 48.5, 32.5, 2., 0., 0., 42., 0., 0.],
        ),
    );
    view.update(&snapshot);
    (view, snapshot)
}

#[test]
fn rejects_ambiguous_or_unregistered_geometry() {
    for (from, to) in [
        (
            "scc-grid, media_name: grid",
            "scc-orders, media_name: orders",
        ),
        ("aperture_px: 4.5", "aperture_px: .nan"),
        ("[68.5, 32.5]", "[97, 1]"),
        ("[48.5, 12.5]", "[1, 0]"),
        ("[64, 96]", "[0, 96]"),
        ("[68.5, 32.5], ", ""),
        (
            "scc-orders, media_name: orders",
            "scc-camera, media_name: pixels",
        ),
        (
            "media_name: orders",
            "media_name: orders, trigger_state: low",
        ),
    ] {
        let config = EXAMPLE.replace(from, to);
        assert!(
            parse_and_validate(&config, ConfigLimits::DEFAULT).is_err(),
            "{from}"
        );
    }
}

#[test]
fn observation_lifetime_and_matching() {
    for scc in [true, false] {
        let (mut view, mut snapshot) = detector(scc);
        let mut intents = vec![];
        view.request_observations(&mut intents);
        assert_eq!(intents.len(), 3);
        for (n, role) in [(2, ViewBinding::Spots), (3, ViewBinding::Registration)] {
            assert!(intents.iter().any(|v| matches!(
                v, ClientIntent::RequestObservation { observation, source, .. }
                    if observation.binding == role && *source == id(n)
            )));
        }
        let overlay = view.ndarray().focal_plane.as_ref().unwrap();
        let image = snapshot.ndarray_frame(id(1)).unwrap().clone();
        assert!(overlay.detector(&snapshot, &image));
        let m = overlay.matched(&snapshot, &image).unwrap();
        assert!(m.registration.is_some());
        assert_eq!(m.count, if scc { 4 } else { 3 });
        for i in 0..m.count {
            assert_eq!(
                m.position(&overlay.spec, i),
                Some(overlay.spec.predicted_xy[i])
            );
        }
        let data = snapshot.ndarray_frame(id(2)).unwrap().clone();
        for case in 0..10 {
            let mut bad = data.clone();
            match case {
                0 => bad.acquisition.as_mut().unwrap().sequence += 1,
                1 => bad.acquisition.as_mut().unwrap().generation += 1,
                2 => bad.acquisition.as_mut().unwrap().domain[0] += 1,
                3 => bad.header.as_mut().unwrap().corrupted = true,
                4 => bad.schema = "unregistered".into(),
                5 => bad.native_rank = 2,
                6 => bad.element_type = NdArrayElementType::U64Le,
                7 => bad.bytes = Arc::new(SampleBytes::new(vec![])),
                8 => bad.source.connection_generation = ConnectionGeneration(99),
                _ => bad = packet_frame(2, &data.schema, &[0.; 14]),
            }
            snapshot.ndarray_frames.insert(id(2), bad);
            assert!(overlay.matched(&snapshot, &image).is_none());
        }
        snapshot.ndarray_frames.insert(id(2), data);
        snapshot.ndarray_frames.get_mut(&id(3)).unwrap().acquisition = None;
        assert!(
            overlay
                .matched(&snapshot, &image)
                .unwrap()
                .registration
                .is_none()
        );
        snapshot.connection_status = ConnectionStatus::Disconnected;
        assert!(!overlay.detector(&snapshot, &image));
        intents.clear();
        view.hide(&mut intents);
        assert_eq!(intents.len(), 3);
        assert!(
            intents
                .iter()
                .all(|i| matches!(i, ClientIntent::StopObservation { .. }))
        );
    }
}

#[test]
fn calibrated_labels_and_invalid_measurements() {
    let (view, mut snapshot) = detector(true);
    let overlay = view.ndarray().focal_plane.as_ref().unwrap();
    let mut data = vec![0., 20., 30., 42., 0., 2., 1., 0., 0., -0.5];
    data.extend([0., 10., 10., 42., 0., 2., 1., 8., 0., 0.]);
    data.extend([2., 20., 30., 42., 0., 2., 1., 0., 0., 0.]);
    data.extend([0., f64::NAN, 30., 42., 0., 2., 1., 0., 0., 0.]);
    snapshot
        .ndarray_frames
        .insert(id(2), packet_frame(2, ORDERS, &data));
    let image = snapshot.ndarray_frame(id(1)).unwrap();
    let matched = overlay.matched(&snapshot, image).unwrap();
    let table = overlay.table(&snapshot, Some(image)).unwrap();
    assert_eq!(
        table.rows[0],
        [
            "1", "20.00", "30.00", "4.200e1", "2.00", "1.00", "0.500", "-1.571", "OK"
        ]
    );
    assert_eq!(table.rows[1][8], "Unpaired");
    assert_eq!(table.rows[2][8], "Saturated");
    assert_eq!(matched.position(&overlay.spec, 2), None);
    assert_eq!(matched.position(&overlay.spec, 3), None);
}

fn draw(
    view: &mut ViewPanel,
    snapshot: &ClientSnapshot,
    content: PanelContent,
) -> egui::FullOutput {
    let ctx = egui::Context::default();

    ctx.run_test_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(1200., 1000.))),
            ..Default::default()
        },
        |ui| {
            view.show_content(
                ui,
                snapshot,
                ViewPanelOptions {
                    show_tooltips: false,
                    direct_engineering_access: false,
                    content,
                },
                &mut vec![],
            );
        },
    )
}

#[test]
fn detector_paints_registered_pixels_and_retains_layer_choices() {
    for scc in [true, false] {
        let (mut view, snapshot) = detector(scc);
        let layers = SpotLayers {
            apertures: true,
            ..Default::default()
        };
        view.ndarray_mut().display.spot_layers = layers;
        let saved = ron::to_string(&view.presentation().unwrap()).unwrap();
        let mut restored = detector(scc).0;
        assert!(restored.restore_presentation(&ron::from_str(&saved).unwrap()));
        assert_eq!(restored.ndarray().display.spot_layers, layers);
        let output = draw(&mut view, &snapshot, PanelContent::Display);
        let positions = output
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::Shape::Circle(c) if c.radius == 5. && c.stroke.width == 1.5 => Some(c.center),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(positions.len(), if scc { 4 } else { 3 });
        if scc {
            assert_eq!(positions[0].y, positions[2].y);
            assert!(positions[0].x > positions[2].x);
            assert!(positions[1].y > positions[3].y);
            assert!(
                positions[0]
                    .lerp(positions[2], 0.5)
                    .distance(positions[1].lerp(positions[3], 0.5))
                    < 0.01
            );
        } else {
            assert!(positions[0].x < positions[1].x);
            assert!(positions[0].y > positions[2].y);
        }
        let text = draw(&mut view, &snapshot, PanelContent::Settings)
            .shapes
            .into_iter()
            .filter_map(|s| match s.shape {
                egui::Shape::Text(t) => Some(t.galley.text().to_owned()),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert!(text.iter().any(|s| s == "Measured centroids"), "{text:?}");
        assert!(!text.iter().any(|s| s == "Fringe phase"));
    }
}

#[test]
fn missing_products_remove_only_the_affected_markers() {
    let (mut view, mut snapshot) = detector(false);
    let mut values = vec![0., 20., 30., 42., 0., 2., 1.];
    values.extend([1., 10., 10., 42., 0., 2., 1.]);
    values.extend([0., 30., 30., 42., 0., 2., 1.]);
    snapshot
        .ndarray_frames
        .insert(id(2), packet_frame(2, APERTURES, &values));
    for (missing, message, circles) in [
        (3, "No registration for this exposure", 2),
        (2, "No spot measurements for this exposure", 0),
    ] {
        snapshot.ndarray_frames.remove(&id(missing));
        view.update(&snapshot);
        let settings = draw(&mut view, &snapshot, PanelContent::Settings);
        assert!(
            settings
                .shapes
                .iter()
                .any(|s| matches!(&s.shape, egui::Shape::Text(t) if t.galley.text() == message))
        );
        let display = draw(&mut view, &snapshot, PanelContent::Display);
        assert_eq!(display.shapes.iter().filter(|s| matches!(&s.shape, egui::Shape::Circle(c) if c.radius == 5. && c.stroke.width == 1.5)).count(), circles);
    }
    let overlay = view.ndarray_mut().focal_plane.as_mut().unwrap();
    overlay.spec.registration = None;
    let mut intents = vec![];
    overlay.request("science", &mut intents, true);
    assert_eq!(intents.len(), 1);
}

#[test]
fn measurements_move_to_an_independent_analysis_panel() {
    let doc = parse_and_validate(EXAMPLE, ConfigLimits::DEFAULT).unwrap();
    let mut panels = ViewPanel::from_document(&doc);
    assert_eq!(panels.len(), 4);
    for (i, scc) in [true, false].into_iter().enumerate() {
        let (mut detector, mut snapshot) = detector(scc);
        let table = &mut panels[i + 2];
        assert_ne!(table.id(), detector.id());
        table.update(&snapshot);
        let labels = |view: &mut ViewPanel, snapshot: &ClientSnapshot| {
            draw(view, snapshot, PanelContent::Display)
                .shapes
                .into_iter()
                .filter_map(|s| match s.shape {
                    egui::Shape::Text(t) => Some(t.galley.text().to_owned()),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        let cells = labels(table, &snapshot);
        assert!(cells.iter().any(|s| s == "Flux"), "{cells:?}");
        assert_eq!(cells.iter().any(|s| s == "-1.571"), scc);
        assert!(
            labels(&mut detector, &snapshot)
                .iter()
                .all(|s| !s.contains(" · "))
        );
        snapshot.ndarray_frames.get_mut(&id(2)).unwrap().acquisition = None;
        assert!(
            labels(table, &snapshot)
                .iter()
                .any(|s| s == "No spot measurements for this exposure")
        );
    }
}
