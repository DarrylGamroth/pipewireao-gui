use super::*;
use crate::test_ui::HeadlessContext as _;

#[test]
fn image_measurement_defaults_apply_and_workspace_choices_are_independent() {
    let source = r#"
schema_version: 11
view:
- kind: "ndarray"
  id: "focal"
  title: "Focal image"
  source: { node_name: "science", media_name: "image" }
  egui: { open_on_start: true, colormap: "viridis", preserve_square_elements: true, measurements: { selected: ["mean", "sum"] } }
- kind: "video_source"
  id: "camera"
  title: "Camera"
  source: { node_name: "camera", media_name: "image" }
  egui: { open_on_start: true, colormap: "grayscale", preserve_square_pixels: true, measurements: { selected: ["minimum"] } }
"#;
    let document = crate::operator_view::parse_and_validate(
        source,
        crate::operator_view::ConfigLimits {
            max_views: std::num::NonZeroUsize::new(8).unwrap(),
            max_identifier_bytes: std::num::NonZeroUsize::new(96).unwrap(),
            max_title_bytes: std::num::NonZeroUsize::new(160).unwrap(),
        },
    )
    .unwrap();
    let mut views = ViewPanel::from_document(&document);
    let ViewPresentation::NdArray { display, .. } = views[0].presentation().unwrap() else {
        panic!("ndarray")
    };
    assert_eq!(
        display.measurements.selected,
        vec![
            crate::array_display::RegionStatistic::Mean,
            crate::array_display::RegionStatistic::Sum
        ]
    );
    let mut saved = views[0].presentation().unwrap();
    if let ViewPresentation::NdArray { display, .. } = &mut saved {
        display.measurements.selected.clear();
    }
    assert!(views[0].restore_presentation(&saved));
    assert_eq!(views[0].presentation(), Some(saved));
    let ViewPresentation::VideoSource { display, .. } = views[1].presentation().unwrap() else {
        panic!("video")
    };
    assert_eq!(
        display.measurements.selected,
        vec![crate::array_display::RegionStatistic::Minimum]
    );
}
use crate::array_display::{DisplayLevels, QueryRegion, Viewport};
use crate::client::{ConnectionGeneration, LinkSnapshot};
use crate::client::{ConnectionStatus, ObservationSnapshot, ObservationState};
use crate::operator_view::{
    DeformableMirrorActuatorMapView, DeformableMirrorEguiPresentation, NdArrayView,
    VideoEguiPresentation, VideoSourceView,
};

fn source(id: u64) -> NodeIdentity {
    NodeIdentity::new(ConnectionGeneration(1), id)
}

fn source_at(generation: u64, id: u64) -> NodeIdentity {
    NodeIdentity::new(ConnectionGeneration(generation), id)
}

fn native_shwfs_fixture() -> (ViewPanel, ClientSnapshot) {
    use crate::client::{
        NdArrayElementType, NdArrayFrameSnapshot, NdArrayLayout, SampleBytes, SampleHeader,
    };
    use crate::operator_view::{
        NativeFrameAssociation, NativeShackHartmannLayout, NativeShackHartmannProduct,
        NativeShackHartmannProducts, ShackHartmannWavefrontSensorOverlay,
    };
    use std::sync::Arc;

    let binding = |name: &str| SourceBinding {
        optical_classification: None,
        trigger_state: None,
        node_name: name.into(),
        media_name: name.into(),
    };
    let product = |name: &str| NativeShackHartmannProduct {
        source: binding(name),
        expected_schema: name.into(),
    };
    let mut panel = ViewPanel::new(OperatorViewSpec::NdArray(NdArrayView {
        detector_max_adu: None,
        plane_name: None,
        expected_schema: None,
        id: "wfs".into(),
        title: "WFS".into(),
        group: None,
        overlay: Some("overlay".into()),
        source: binding("detector-a"),
        egui: None,
        ratatui: None,
    }));
    panel.set_overlay(wfs_overlay::WfsOverlay::new(
        OverlaySpec::ShackHartmannWavefrontSensor(ShackHartmannWavefrontSensorOverlay {
            instrument: None,
            id: "overlay".into(),
            layout: None,
            slopes: None,
            flux: None,
            validity: None,
            egui: None,
            native_layout: Some(NativeShackHartmannLayout {
                expected_schema: "pixels".into(),
                detector_shape: [4, 4],
                subaperture_shape: [2, 2],
                subaperture_origins: vec![[0, 0]],
            }),
            native_products: Some(Box::new(NativeShackHartmannProducts {
                source_group: "sensor".into(),
                frame_association: NativeFrameAssociation::SpaHeaderSequence,
                slope_to_image: [0.25, 0.25],
                slope_units: "pixel".into(),
                flux_display_scale: 0.001,
                flux_units: "ADU".into(),
                slopes: product("slopes"),
                flux: product("flux"),
                validity: product("validity"),
                summary: None,
            })),
        }),
        Rc::new(OnceCell::new()),
    ));
    let mut presentation = panel.presentation().unwrap();
    let ViewPresentation::NdArray {
        overlay: Some(overlay),
        ..
    } = &mut presentation
    else {
        unreachable!()
    };
    let WfsOverlayPresentation::ShackHartmannWavefrontSensor(layers) = &mut overlay.presentation
    else {
        unreachable!()
    };
    layers.show_flux = true;
    assert!(panel.restore_presentation(&presentation));

    let mut snapshot = ClientSnapshot {
        connection_generation: Some(ConnectionGeneration(1)),
        connection_status: ConnectionStatus::Connected,
        ..Default::default()
    };
    let header = Some(SampleHeader {
        sequence: 7,
        flags: 0,
        offset: 0,
        timestamp_nanoseconds: Some(700),
        discontinuity: false,
        corrupted: false,
    });
    // Both detector images have identical scientific format and Header facts;
    // only the native identity distinguishes the declared detector from B.
    for (index, name) in ["detector-a", "detector-b", "slopes", "flux", "validity"]
        .into_iter()
        .enumerate()
    {
        let identity = source(index as u64 + 1);
        snapshot.nodes.push(NodeSnapshot {
            identity: Some(identity),
            name: name.into(),
            media_name: name.into(),
            media_class: "Data/Source".into(),
            ..Default::default()
        });
        let (rank, rows, columns, element_type, schema, bytes) = match index {
            0 | 1 => (2, 4, 4, NdArrayElementType::U16Le, "pixels", vec![0; 32]),
            2 => (
                2,
                1,
                2,
                NdArrayElementType::F32Le,
                "slopes",
                [2.0_f32, -3.0]
                    .into_iter()
                    .flat_map(f32::to_le_bytes)
                    .collect(),
            ),
            3 => (
                1,
                1,
                1,
                NdArrayElementType::F32Le,
                "flux",
                2000.0_f32.to_le_bytes().to_vec(),
            ),
            _ => (1, 1, 1, NdArrayElementType::Bool8, "validity", vec![1]),
        };
        snapshot.ndarray_frames.insert(
            identity,
            NdArrayFrameSnapshot {
                metadata_records: Vec::new(),
                trigger_classification: None,
                optical_classification: None,
                acquisition: None,
                source: identity,
                sample_revision: 7,
                header,
                native_shape: if rank == 1 {
                    vec![columns]
                } else {
                    vec![rows, columns]
                },
                native_rank: rank,
                rows,
                columns,
                element_type,
                layout: NdArrayLayout::RowMajor,
                schema: schema.into(),
                bytes: Arc::new(SampleBytes::new(bytes)),
            },
        );
    }
    let frames = [1, 3, 4, 5].map(|id| snapshot.ndarray_frame(source(id)).unwrap().clone());
    snapshot
        .ndarray_observation_group_views
        .insert("wfs".into());
    snapshot.ndarray_observation_groups.insert(
        "wfs".into(),
        crate::client::NdArrayObservationGroup {
            frames: frames.to_vec(),
        },
    );
    (panel, snapshot)
}

fn establish_shwfs_observations(snapshot: &mut ClientSnapshot) {
    snapshot.observations = snapshot
        .ndarray_observation_group("wfs")
        .unwrap()
        .frames
        .iter()
        .zip(crate::client::NDARRAY_OBSERVATION_GROUP_ROLES)
        .map(|(frame, role)| ObservationSnapshot {
            id: ObservationId::new("wfs", role),
            source: frame.source,
            kind: ObservationKind::NdArray,
            state: ObservationState::Established,
        })
        .collect();
}

fn native_shwfs_output(
    context: &egui::Context,
    panel: &mut ViewPanel,
    snapshot: &ClientSnapshot,
) -> egui::FullOutput {
    panel.update(snapshot);
    panel_output(context, panel, snapshot, egui::vec2(800.0, 600.0), vec![])
}

fn native_shwfs_flux_layers(output: &egui::FullOutput) -> usize {
    let [red, green, blue] = ShackHartmannFluxScale::gradient(0.5);
    let flux_color = egui::Color32::from_rgba_unmultiplied(red, green, blue, 217);
    output
        .shapes
        .iter()
        .filter(|shape| matches!(&shape.shape, egui::Shape::Rect(rect) if rect.fill == flux_color))
        .count()
}

#[test]
fn shwfs_maps_expire_and_recover_with_the_detector_hidden() {
    use crate::workspace::WfsDisplay;
    let (mut panel, mut snapshot) = native_shwfs_fixture();
    establish_shwfs_observations(&mut snapshot);
    snapshot
        .observations
        .retain(|o| o.id.binding != ViewBinding::Source);
    snapshot
        .ndarray_observation_groups
        .get_mut("wfs")
        .unwrap()
        .frames
        .remove(0);
    let now = web_time::Instant::now();
    panel.update_sources_at(&snapshot, now - std::time::Duration::from_secs(6));
    let context = egui::Context::default();
    for frozen in [true, false] {
        if !frozen {
            for frame in &mut snapshot
                .ndarray_observation_groups
                .get_mut("wfs")
                .unwrap()
                .frames
            {
                frame.header.as_mut().unwrap().sequence += 1;
                frame.sample_revision += 1;
            }
        }
        panel.update_sources_at(&snapshot, now);
        for product in [WfsDisplay::Flux, WfsDisplay::Slopes] {
            let output = context.run_test_ui(Default::default(), |ui| {
                panel.show_wfs_product(ui, product, &snapshot, PanelContent::Display)
            });
            let stale = output
                .shapes
                .iter()
                .any(|shape| shape_position(&shape.shape, layout::DATA_STALE).is_some());
            assert_eq!(stale, frozen);
        }
    }
}

#[test]
fn shwfs_maps_preserve_geometry_and_selection_controls_without_a_frame_group() {
    use crate::workspace::WfsDisplay;
    let (mut panel, mut snapshot) = native_shwfs_fixture();
    let context = egui::Context::default();
    assert_eq!(panel.wfs_status(&snapshot), layout::DATA_AVAILABLE);
    snapshot.ndarray_observation_groups.clear();
    assert_eq!(panel.wfs_status(&snapshot), AWAITING_DATA);
    for product in [WfsDisplay::Flux, WfsDisplay::Slopes] {
        for content in [PanelContent::Display, PanelContent::Settings] {
            let output = context.run_test_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(760., 510.),
                    )),
                    ..Default::default()
                },
                |ui| panel.show_wfs_product(ui, product, &snapshot, content),
            );
            let has = |label| {
                output
                    .shapes
                    .iter()
                    .any(|shape| shape_position(&shape.shape, label).is_some())
            };
            assert!(has("Subaperture"));
            if content == PanelContent::Display {
                let label = output
                    .shapes
                    .iter()
                    .find_map(|shape| shape_position(&shape.shape, "Subaperture"))
                    .unwrap();
                assert!(
                    label.x > 240. && label.x < 380.,
                    "selection should sit below the map: {label:?}"
                );
            }
            assert_eq!(
                has("Display scale"),
                content == PanelContent::Settings && product == WfsDisplay::Slopes
            );
            if content == PanelContent::Display {
                assert!(has("Awaiting data · Geometry only"));
                assert!(has("1 / 1") && has("—"));
                assert_eq!(native_shwfs_flux_layers(&output), 0);
            }
        }
    }
    snapshot.nodes.clear();
    assert_eq!(panel.wfs_status(&snapshot), DATA_UNAVAILABLE);
    panel.overlay_mut().unwrap().readout = None;
    for content in [PanelContent::Display, PanelContent::Settings] {
        let output = context.run_test_ui(Default::default(), |ui| {
            panel.show_wfs_product(ui, WfsDisplay::Slopes, &snapshot, content)
        });
        assert_eq!(
            output
                .shapes
                .iter()
                .filter(|s| shape_position(&s.shape, DATA_UNAVAILABLE).is_some())
                .count(),
            1
        );
    }
}

#[test]
fn flux_inspection_preserves_calibrated_units_and_drops_unmatched_samples() {
    use crate::{array_display::FluxNormalization, workspace::WfsDisplay};
    let (mut panel, mut snapshot) = native_shwfs_fixture();
    establish_shwfs_observations(&mut snapshot);
    panel.update(&snapshot);
    let WfsOverlayPresentation::ShackHartmannWavefrontSensor(layers) =
        &mut panel.overlay_mut().unwrap().presentation
    else {
        unreachable!()
    };
    layers
        .flux
        .set_flux_normalization(FluxNormalization::RelativeToMedian);
    let context = egui::Context::default();
    context.global_style_mut(|style| style.interaction.tooltip_delay = 0.0);
    let mut draw = |snapshot: &ClientSnapshot, events| {
        context.run_test_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(520., 420.),
                )),
                events,
                ..Default::default()
            },
            |ui| panel.show_wfs_product(ui, WfsDisplay::Flux, snapshot, PanelContent::Display),
        )
    };
    let locate = |out: &egui::FullOutput, label| {
        out.shapes
            .iter()
            .find_map(|s| shape_position(&s.shape, label))
    };
    let initial = draw(&snapshot, vec![]);
    let selection = locate(&initial, "1 / 1").unwrap();
    let inspect = |position| vec![egui::Event::PointerMoved(position)];
    draw(&snapshot, inspect(selection));
    let tooltip = draw(&snapshot, inspect(selection));
    for text in [
        "Selected subaperture 1",
        " 2000.00000 ADU",
        " 100.00000 % of median",
    ] {
        assert!(locate(&tooltip, text).is_some(), "missing {text}");
    }

    snapshot.ndarray_observation_groups.clear();
    let geometry = draw(&snapshot, vec![egui::Event::PointerGone]);
    let lenslet = geometry
        .shapes
        .iter()
        .find_map(|s| match &s.shape {
            egui::Shape::Rect(r) if r.stroke.color == egui::Color32::YELLOW => {
                Some(r.rect.center())
            }
            _ => None,
        })
        .unwrap();
    draw(&snapshot, inspect(lenslet));
    let empty = draw(&snapshot, inspect(lenslet));
    for text in ["Subaperture 1", "Origin", "(0, 0)", "Flux", "—"] {
        assert!(locate(&empty, text).is_some(), "missing {text}");
    }
    for stale in [" 2000.00000 ADU", "Relative flux", "Valid"] {
        assert!(locate(&empty, stale).is_none());
    }
}

#[test]
fn shwfs_maps_share_detector_selection_and_match_the_published_readout() {
    use crate::workspace::{PanelTab, WfsDisplay, release_undisplayed_observations, view_tabs};
    let (mut panel, mut snapshot) = native_shwfs_fixture();
    let detector = PanelTab::View("wfs".into());
    assert_eq!(
        view_tabs(&panel).collect::<Vec<_>>(),
        std::slice::from_ref(&detector)
    );
    let flux = PanelTab::Instance("wfs".into(), 1);
    let slopes = PanelTab::Instance("wfs".into(), 2);
    let mut spec = panel.overlay_spec().unwrap().clone();
    let OverlaySpec::ShackHartmannWavefrontSensor(sh) = &mut spec else {
        unreachable!()
    };
    sh.native_layout
        .as_mut()
        .unwrap()
        .subaperture_origins
        .push([2, 2]);
    panel.set_overlay(wfs_overlay::WfsOverlay::new(spec, Default::default()));
    for (mode, tab) in [(WfsDisplay::Flux, &flux), (WfsDisplay::Slopes, &slopes)] {
        let index = panel.copy_count();
        let role = if index == 0 {
            crate::workspace::panel_routing::ViewRole::Primary
        } else {
            crate::workspace::panel_routing::ViewRole::Instance(index)
        };
        assert_eq!(panel.add_view(role).as_ref(), Some(tab));
        assert_eq!(panel.wfs_display(index + 1), Some(mode));
    }
    assert_eq!(
        view_tabs(&panel).collect::<Vec<_>>(),
        [detector.clone(), flux.clone(), slopes.clone()]
    );
    for (tab, title) in [
        (&detector, "WFS · Detector"),
        (&flux, "WFS 2 · Flux"),
        (&slopes, "WFS 3 · Slopes"),
    ] {
        assert_eq!(tab.title(std::slice::from_ref(&panel)), title);
    }
    let group = snapshot.ndarray_observation_groups.get_mut("wfs").unwrap();
    let values = |values: &[f32]| {
        values
            .iter()
            .flat_map(|x| x.to_le_bytes())
            .collect::<Vec<_>>()
    };
    for (i, bytes) in [
        (1, values(&[0.25, -0.5, -0.75, 0.125])),
        (2, values(&[2000., 3200.])),
        (3, vec![1, 1]),
    ] {
        let frame = &mut group.frames[i];
        frame.native_shape[0] = 2;
        if i == 1 {
            frame.rows = 2;
        } else {
            frame.columns = 2;
        }
        frame.bytes = std::sync::Arc::new(crate::client::SampleBytes::new(bytes));
    }
    establish_shwfs_observations(&mut snapshot);
    panel.update(&snapshot);
    let context = egui::Context::default();
    let draw = |panel: &mut ViewPanel, product, events| {
        context.run_test_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(880., 630.),
                )),
                events,
                ..Default::default()
            },
            |ui| {
                panel.show_instance(
                    ui,
                    crate::workspace::panel_routing::ViewRole::Instance(product),
                    &snapshot,
                    ViewPanelOptions {
                        show_tooltips: false,
                        direct_engineering_access: false,
                        content: PanelContent::Display,
                    },
                    &mut Vec::new(),
                )
            },
        )
    };
    let contains = |out: &egui::FullOutput, text| {
        out.shapes
            .iter()
            .any(|shape| shape_position(&shape.shape, text).is_some())
    };
    let outline = |out: &egui::FullOutput| {
        out.shapes
            .iter()
            .find_map(|s| match &s.shape {
                egui::Shape::Rect(r) if r.stroke.color == egui::Color32::YELLOW => Some(r.rect),
                _ => None,
            })
            .unwrap()
    };
    context.global_style_mut(|style| style.interaction.tooltip_delay = 0.0);
    let initial = draw(&mut panel, 1, vec![]);
    assert!(contains(&initial, "1 / 2"));
    let first = outline(&initial);
    let lenslet = first.center() + first.size();
    // Inspect a neighbour without moving the selection or implying a pixel sample.
    let inspect = |panel: &mut ViewPanel| draw(panel, 1, vec![egui::Event::PointerMoved(lenslet)]);
    inspect(&mut panel);
    let hover = inspect(&mut panel);
    for text in [
        "Subaperture 2",
        "(2, 2)",
        "-0.75000 px",
        " 3200.00000 ADU",
        "Flux",
        "Valid",
        "1 / 2",
    ] {
        assert!(contains(&hover, text), "missing hover text {text}");
    }
    assert!(!contains(&hover, "Grid"));
    assert_eq!(outline(&hover), first);
    draw(&mut panel, 1, primary_click(lenslet));
    let other = draw(&mut panel, 2, vec![egui::Event::PointerGone]);
    assert!(contains(&other, "2 / 2"));
    for label in ["Origin", "Slope X", "Slope Y", "Flux", "Validity"] {
        assert!(
            !contains(&other, label),
            "unexpected persistent card {label}"
        );
    }
    let detector_output = native_shwfs_output(&context, &mut panel, &snapshot);
    assert!(contains(&detector_output, "2 / 2"));
    let second = outline(&detector_output);
    panel_output(
        &context,
        &mut panel,
        &snapshot,
        egui::vec2(800., 600.),
        primary_click(second.center() - second.size()),
    );
    assert!(contains(&draw(&mut panel, 2, vec![]), "1 / 2"));

    // Maps share the three products when the image is hidden. Releasing
    // either map alone must not cancel the surviving map's subscriptions.
    for visible in [
        vec![flux.clone(), slopes.clone()],
        vec![slopes],
        vec![flux],
        vec![],
    ] {
        let mut intents = Vec::new();
        let tabs = visible
            .into_iter()
            .collect::<std::collections::HashSet<_>>();
        release_undisplayed_observations(
            |tab| tabs.contains(tab),
            &tabs,
            &snapshot,
            std::slice::from_mut(&mut panel),
            &mut intents,
        );
        let mut requested = Vec::new();
        for intent in intents {
            match intent {
                ClientIntent::RequestObservation { observation, .. } => {
                    requested.push(observation.binding)
                }
                ClientIntent::StopObservation { observation, .. } => assert!(
                    tabs.is_empty()
                        || !crate::client::SHACK_HARTMANN_PRODUCT_ROLES
                            .contains(&observation.binding)
                ),
                _ => panic!("unexpected intent"),
            }
        }
        if tabs.is_empty() {
            assert!(requested.is_empty());
        } else {
            assert_eq!(requested, crate::client::SHACK_HARTMANN_PRODUCT_ROLES);
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn flux_settings_use_the_shared_palette_and_restore_independently_of_pixels() {
    use crate::{array_display::Scale, operator_view::ScalarColormap, workspace::WfsDisplay};
    use egui_kittest::{Harness, kittest::Queryable as _};
    let (mut panel, mut snapshot) = native_shwfs_fixture();
    establish_shwfs_observations(&mut snapshot);
    panel.update(&snapshot);
    let ViewPresentation::NdArray {
        display: detector, ..
    } = panel.presentation().unwrap()
    else {
        panic!()
    };
    let mut harness = Harness::builder()
        .with_size(egui::vec2(650., 650.))
        .build_ui_state(
            |ui, panel: &mut ViewPanel| {
                panel.show_wfs_product(ui, WfsDisplay::Flux, &snapshot, PanelContent::Settings)
            },
            panel,
        );
    harness.get_by_label("Flux colour scale").click();
    harness.run_steps(4);
    for (field, choice) in [
        ("Colormap", "Viridis"),
        ("Scale", "Power"),
        ("Normalization", "Relative to median"),
        ("Range", "Hold"),
    ] {
        harness
            .get_by_role_and_label(egui::Role::ComboBox, field)
            .click();
        harness.run_steps(3);
        harness.get_by_label(choice).click();
        harness.run_steps(3);
    }
    harness.get_by_label("Exponent");
    harness.get_by_label("Black");
    harness.get_by_label("White");
    let saved = harness.state().presentation().unwrap();
    let ViewPresentation::NdArray { display, .. } = &saved else {
        panic!()
    };
    assert_eq!(display, &detector);
    let (mut restored, _) = native_shwfs_fixture();
    assert!(restored.restore_presentation(&saved));
    let WfsOverlayPresentation::ShackHartmannWavefrontSensor(layers) =
        restored.overlay().unwrap().presentation()
    else {
        panic!()
    };
    assert_eq!(layers.flux.colormap, Some(ScalarColormap::Viridis));
    assert_eq!(layers.flux.scale, Scale::Power);
    use crate::array_display::{DisplayRange, FluxNormalization};
    assert_eq!(
        layers.flux.flux_normalization,
        FluxNormalization::RelativeToMedian
    );
    assert_eq!(layers.flux.range(DisplayRange::Auto), DisplayRange::Hold);
    assert_eq!(layers.flux.levels.get().unwrap().white, 150.);
}

#[test]
fn native_shwfs_draws_the_declared_detector_and_explicit_group() {
    let (mut panel, mut snapshot) = native_shwfs_fixture();
    let header = snapshot.ndarray_observation_group("wfs").unwrap().frames[0].header;
    // A generic observer can advance every independent source without replacing
    // the group held by this view.
    for sequence in 20..25 {
        for frame in snapshot.ndarray_frames.values_mut() {
            frame.sample_revision = sequence;
            frame.header.as_mut().unwrap().sequence = sequence;
            frame.header.as_mut().unwrap().timestamp_nanoseconds = Some(sequence as i64 * 100);
        }
        panel.update(&snapshot);
    }
    let output = native_shwfs_output(&egui::Context::default(), &mut panel, &snapshot);
    assert!(
        output
            .shapes
            .iter()
            .any(|shape| image_rect(&shape.shape).is_some())
    );
    assert_eq!(native_shwfs_flux_layers(&output), 1);
    assert_eq!(
        panel.displayed_ndarray_sample(),
        header.map(|header| (source(1), header))
    );
}

#[test]
fn native_shwfs_summary_fits_beside_or_below_the_image() {
    let (mut panel, snapshot) = native_shwfs_fixture();
    let context = egui::Context::default();
    panel.update(&snapshot);
    for size in [egui::vec2(1100.0, 750.0), egui::vec2(800.0, 600.0)] {
        let output = panel_output(&context, &mut panel, &snapshot, size, vec![]);
        let image = output
            .shapes
            .iter()
            .find_map(|shape| image_rect(&shape.shape))
            .unwrap();
        for label in ["Slope RMS X", "Slope RMS Y", "RMS magnitude"] {
            let position = output
                .shapes
                .iter()
                .find_map(|shape| shape_position(&shape.shape, label))
                .unwrap();
            assert!(
                (position.x > image.right() || position.y > image.bottom())
                    && position.y < size.y - 20.0
                    && position.x < size.x,
                "native summary is clipped: {label} at {position:?}"
            );
        }
    }
}

#[test]
fn native_shwfs_source_preferences_cannot_redirect_the_declared_detector() {
    let (mut panel, snapshot) = native_shwfs_fixture();
    panel.ndarray_mut().selected_source = Some(source(2));
    panel.update(&snapshot);
    assert_eq!(panel.ndarray().selected_source, Some(source(1)));

    for node in &snapshot.nodes[..2] {
        let mut saved = panel.presentation().unwrap();
        let ViewPresentation::NdArray {
            selected_source, ..
        } = &mut saved
        else {
            unreachable!()
        };
        *selected_source = Some(SourceMatchCriteria::from_node(node));
        assert!(panel.restore_presentation(&saved));
        panel.update(&snapshot);
        assert_eq!(panel.ndarray().selected_source, Some(source(1)));
        assert!(panel.ndarray().source_match_criteria.is_none());
    }
}

#[test]
fn native_shwfs_missing_group_draws_only_independent_pixels() {
    let (mut panel, mut snapshot) = native_shwfs_fixture();
    let context = egui::Context::default();
    panel.update(&snapshot);
    snapshot.ndarray_observation_groups.clear();
    let detector = snapshot.ndarray_frames.get_mut(&source(1)).unwrap();
    detector.sample_revision = 8;
    let header = detector.header.as_mut().unwrap();
    header.sequence = 8;
    header.timestamp_nanoseconds = Some(800);
    let output = native_shwfs_output(&context, &mut panel, &snapshot);
    assert!(
        output
            .shapes
            .iter()
            .any(|shape| image_rect(&shape.shape).is_some())
    );
    assert_eq!(native_shwfs_flux_layers(&output), 0);
    assert_eq!(
        panel.displayed_ndarray_sample(),
        snapshot
            .ndarray_frame(source(1))
            .unwrap()
            .header
            .map(|header| (source(1), header))
    );
}

#[test]
fn native_shwfs_malformed_group_cannot_supply_pixels() {
    let (mut panel, mut snapshot) = native_shwfs_fixture();
    panel.update(&snapshot);
    let group = snapshot.ndarray_observation_groups.get_mut("wfs").unwrap();
    for frame in &mut group.frames {
        frame.sample_revision += 1;
    }
    group.frames[2].schema = "wrong-flux-schema".into();
    let output = native_shwfs_output(&egui::Context::default(), &mut panel, &snapshot);
    assert!(
        output
            .shapes
            .iter()
            .all(|shape| image_rect(&shape.shape).is_none())
    );
    assert_eq!(panel.displayed_ndarray_sample(), None);
}

#[test]
fn native_shwfs_all_false_validity_keeps_group_pixels() {
    use crate::client::SampleBytes;
    use std::sync::Arc;

    let (mut panel, mut snapshot) = native_shwfs_fixture();
    let group = snapshot.ndarray_observation_groups.get_mut("wfs").unwrap();
    group.frames[3].bytes = Arc::new(SampleBytes::new(vec![0]));
    let header = group.frames[0].header;
    let output = native_shwfs_output(&egui::Context::default(), &mut panel, &snapshot);
    assert!(
        output
            .shapes
            .iter()
            .any(|shape| image_rect(&shape.shape).is_some())
    );
    assert_eq!(native_shwfs_flux_layers(&output), 0);
    assert_eq!(
        panel.displayed_ndarray_sample(),
        header.map(|header| (source(1), header))
    );
}

#[test]
fn native_shwfs_group_is_invalidated_when_declared_detector_identity_changes() {
    let (mut panel, mut snapshot) = native_shwfs_fixture();
    panel.update(&snapshot);
    snapshot.nodes[0].identity = Some(source(99));
    let output = native_shwfs_output(&egui::Context::default(), &mut panel, &snapshot);
    assert!(
        output
            .shapes
            .iter()
            .all(|shape| image_rect(&shape.shape).is_none())
    );
    assert_eq!(panel.displayed_ndarray_sample(), None);
}

fn video_panel_for(node_name: &str) -> ViewPanel {
    ViewPanel::new(OperatorViewSpec::VideoSource(VideoSourceView {
        overlay: None,
        id: "video".into(),
        title: "Video".into(),
        group: None,
        source: SourceBinding {
            optical_classification: None,
            trigger_state: None,
            node_name: node_name.into(),
            media_name: "raw-pixels".into(),
        },
        egui: None,
        ratatui: None,
    }))
}

fn preview_binding(component: &str, product: &str) -> PreviewBinding {
    PreviewBinding {
        component: component.into(),
        product: product.into(),
    }
}

fn panel_output(
    context: &egui::Context,
    panel: &mut ViewPanel,
    snapshot: &ClientSnapshot,
    size: egui::Vec2,
    events: Vec<egui::Event>,
) -> egui::FullOutput {
    let mut intents = Vec::new();
    let output = context.run_test_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
            events,
            ..Default::default()
        },
        |ui| panel.show(ui, snapshot, true, true, &mut intents),
    );
    assert!(intents.iter().all(|intent| matches!(
        intent,
        ClientIntent::RequestObservation { .. } | ClientIntent::StopObservation { .. }
    )));
    output
}

fn primary_click(pos: egui::Pos2) -> Vec<egui::Event> {
    let mut events = vec![egui::Event::PointerMoved(pos)];
    events.extend(
        [true, false]
            .into_iter()
            .map(|pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            })
            .collect::<Vec<_>>(),
    );
    events
}

fn shape_position(shape: &egui::Shape, label: &str) -> Option<egui::Pos2> {
    match shape {
        egui::Shape::Text(text) if text.galley.text() == label => {
            Some(text.pos + text.galley.rect.center().to_vec2())
        }
        egui::Shape::Vec(shapes) => shapes.iter().find_map(|shape| shape_position(shape, label)),
        _ => None,
    }
}

fn image_rect(shape: &egui::Shape) -> Option<egui::Rect> {
    match shape {
        egui::Shape::Rect(rect) if rect.brush.is_some() => Some(rect.rect),
        egui::Shape::Mesh(mesh) if mesh.texture_id != egui::TextureId::Managed(0) => {
            Some(mesh.calc_bounds())
        }
        egui::Shape::Vec(shapes) => shapes.iter().find_map(image_rect),
        _ => None,
    }
}

#[test]
fn expanded_array_settings_leave_a_visible_image_in_short_panels() {
    use crate::client::{
        EnumerationChoice, NdArrayElementType, NdArrayFrameSnapshot, NdArrayLayout,
        ObservedPropertyValue, PropInfoSnapshot, PropertyKey, PropertyRole, PropertyShape,
        PropertySnapshot, PropertyValue, SampleBytes, SourceControlSnapshot, VideoFrameSnapshot,
        VideoPixelFormat,
    };
    use std::sync::Arc;

    let mut measurements = Vec::new();
    for video in [false, true] {
        let mut panel = if video {
            video_panel_for("source")
        } else {
            ViewPanel::new(OperatorViewSpec::NdArray(NdArrayView {
                detector_max_adu: None,
                plane_name: None,
                expected_schema: None,
                overlay: None,
                id: "matrix".into(),
                title: "Matrix".into(),
                group: None,
                source: SourceBinding {
                    optical_classification: None,
                    trigger_state: None,
                    node_name: "source".into(),
                    media_name: "raw-pixels".into(),
                },
                egui: None,
                ratatui: None,
            }))
        };
        let mut snapshot = ClientSnapshot {
            connection_status: ConnectionStatus::Connected,
            nodes: vec![NodeSnapshot {
                identity: Some(source(10)),
                name: "source".into(),
                media_name: "raw-pixels".into(),
                media_class: if video { "Video/Source" } else { "Data/Source" }.into(),
                has_controls: video,
                ..Default::default()
            }],
            ..Default::default()
        };
        if video {
            snapshot.controls.insert(
                source(10),
                SourceControlSnapshot {
                    source: source(10),
                    prop_info_revision: 1,
                    props_revision: 1,
                    diagnostic: None,
                    properties: vec![PropertySnapshot {
                        info: PropInfoSnapshot {
                            key: PropertyKey::Name("gain-enabled".into()),
                            name: "Gain enabled".into(),
                            display_name: None,
                            description: None,
                            group: None,
                            visibility: None,
                            shape: PropertyShape::Enumeration {
                                default: 17,
                                choices: vec![
                                    EnumerationChoice {
                                        value: 17,
                                        label: "Enabled".into(),
                                    },
                                    EnumerationChoice {
                                        value: 42,
                                        label: "Disabled".into(),
                                    },
                                ],
                            },
                            writable: true,
                            role: PropertyRole::Value,
                        },
                        observed: ObservedPropertyValue::Value(PropertyValue::Enumeration(17)),
                        draft: None,
                        in_flight: None,
                        last_result: None,
                    }],
                },
            );
            snapshot.video_frames.insert(
                source(10),
                VideoFrameSnapshot {
                    metadata_records: Vec::new(),
                    trigger_classification: None,
                    optical_classification: None,
                    acquisition: None,
                    source: source(10),
                    sample_revision: 1,
                    header: None,
                    width: 16,
                    height: 12,
                    format: VideoPixelFormat::Gray8,
                    pixels: Arc::new(SampleBytes::new(vec![1; 16 * 12])),
                },
            );
        } else {
            snapshot.ndarray_frames.insert(
                source(10),
                NdArrayFrameSnapshot {
                    metadata_records: Vec::new(),
                    trigger_classification: None,
                    optical_classification: None,
                    acquisition: None,
                    source: source(10),
                    sample_revision: 1,
                    header: None,
                    native_shape: vec![12, 16],
                    native_rank: 2,
                    columns: 16,
                    rows: 12,
                    element_type: NdArrayElementType::U8,
                    layout: NdArrayLayout::RowMajor,
                    schema: "org.pipewireao.test/matrix/1".into(),
                    bytes: Arc::new(SampleBytes::new(vec![1; 16 * 12])),
                },
            );
        }
        panel.update(&snapshot);
        let context = egui::Context::default();
        context.global_style_mut(|style| style.animation_time = 0.0);
        let tall = egui::vec2(900.0, 1000.0);
        let mut categories = vec!["Viewport", "Colour scale", "Colormap", "Query region"];
        if video {
            categories.push("General");
        }
        for category in categories {
            let output = panel_output(&context, &mut panel, &snapshot, tall, vec![]);
            let pos = output
                .shapes
                .iter()
                .find_map(|shape| shape_position(&shape.shape, category))
                .unwrap();
            panel_output(&context, &mut panel, &snapshot, tall, primary_click(pos));
        }
        let expanded = panel_output(&context, &mut panel, &snapshot, tall, vec![]);
        for label in ["Whole image", "Percentile", "Greys", "Show region"] {
            assert!(
                expanded
                    .shapes
                    .iter()
                    .any(|shape| shape_position(&shape.shape, label).is_some()),
                "settings category did not expand: {label}"
            );
        }
        if video {
            assert!(
                expanded
                    .shapes
                    .iter()
                    .any(|shape| shape_position(&shape.shape, "Gain enabled").is_some())
            );
        }
        let output = panel_output(
            &context,
            &mut panel,
            &snapshot,
            egui::vec2(320.0, 300.0),
            vec![],
        );
        let rect = output
            .shapes
            .iter()
            .find_map(|shape| image_rect(&shape.shape));
        measurements.push(rect);
        if video {
            let mut scrolled = output;
            for _ in 0..8 {
                scrolled = panel_output(
                    &context,
                    &mut panel,
                    &snapshot,
                    egui::vec2(320.0, 300.0),
                    vec![
                        egui::Event::PointerMoved(egui::pos2(100.0, 260.0)),
                        egui::Event::MouseWheel {
                            source: egui::MouseWheelSource::Wheel,
                            unit: egui::MouseWheelUnit::Point,
                            phase: egui::TouchPhase::Move,
                            delta: egui::vec2(0.0, -200.0),
                            modifiers: egui::Modifiers::NONE,
                        },
                    ],
                );
            }
            let label = scrolled.shapes.iter().find_map(|shape| {
                let pos = shape_position(&shape.shape, "Gain enabled")?;
                Some((pos, shape.clip_rect))
            });
            assert!(
                label.is_some_and(|(pos, clip)| clip.contains(pos) && clip.height() > 15.0),
                "advertised property has no usable viewport: {label:?}"
            );
            let enabled = scrolled
                .shapes
                .iter()
                .find_map(|shape| shape_position(&shape.shape, "Enabled"))
                .unwrap();
            panel_output(
                &context,
                &mut panel,
                &snapshot,
                egui::vec2(320.0, 300.0),
                primary_click(enabled),
            );
            let menu = panel_output(
                &context,
                &mut panel,
                &snapshot,
                egui::vec2(320.0, 300.0),
                vec![],
            );
            let disabled = menu
                .shapes
                .iter()
                .find_map(|shape| shape_position(&shape.shape, "Disabled"))
                .unwrap();
            let mut intents = Vec::new();
            let _ = context.run_test_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(320.0, 300.0),
                    )),
                    events: primary_click(disabled),
                    ..Default::default()
                },
                |ui| panel.show(ui, &snapshot, true, true, &mut intents),
            );
            let updates = intents
                .iter()
                .filter(|intent| {
                    !matches!(
                        intent,
                        ClientIntent::RequestObservation { .. }
                            | ClientIntent::StopObservation { .. }
                    )
                })
                .collect::<Vec<_>>();
            assert!(
                matches!(updates.as_slice(), [ClientIntent::UpdatePropertyDraft {
                source: selected, prop_info_revision: 1, base_props_revision: 1, key, value: PropertyValue::Enumeration(42),
            }] if *selected == source(10) && *key == PropertyKey::Name("gain-enabled".into())),
                "{intents:?}"
            );
        }
    }
    assert!(
        measurements.iter().all(|rect| rect.is_some_and(|rect| {
            rect.height() > 20.0 && rect.min.y < 280.0 && rect.max.y <= 300.0
        })),
        "image displaced by expanded settings: {measurements:?}"
    );
}

fn shack_hartmann_panel(id: &str) -> ViewPanel {
    let input = format!(
        r#"schema_version: 11
overlay:
- id: "sensor-overlay"
  kind: "shack_hartmann_wavefront_sensor"
  layout: {{ component: "sensor", product: "layout" }}
  slopes: {{ component: "sensor", product: "slopes" }}
  flux: {{ component: "sensor", product: "flux" }}
  validity: {{ component: "sensor", product: "validity" }}
view:
- id: "{id}"
  kind: "video_source"
  title: "Detector image"
  overlay: "sensor-overlay"
  source: {{ node_name: "sensor", media_name: "raw-pixels" }}
"#
    );
    let document = crate::operator_view::parse_and_validate(
        &input,
        crate::operator_view::ConfigLimits {
            max_views: std::num::NonZeroUsize::new(64).unwrap(),
            max_identifier_bytes: std::num::NonZeroUsize::new(96).unwrap(),
            max_title_bytes: std::num::NonZeroUsize::new(160).unwrap(),
        },
    )
    .unwrap();
    ViewPanel::from_document(&document).remove(0)
}

pub(super) fn deformable_mirror_panel(id: &str) -> ViewPanel {
    ViewPanel::new(OperatorViewSpec::DeformableMirrorActuatorMap(
        deformable_mirror_spec(id),
    ))
}

fn deformable_mirror_spec(id: &str) -> DeformableMirrorActuatorMapView {
    DeformableMirrorActuatorMapView {
        instrument: None,
        instrument_bindings: None,
        id: id.into(),
        native_demanded: None,
        native_applied: None,
        native_engineering_offset: None,
        native_residual: None,
        native_feedback: None,
        native_shape_control: None,
        title: "Deformable Mirror".into(),
        group: None,
        layout: Some(preview_binding("mirror", "layout")),
        demanded: Some(preview_binding("mirror", "demanded")),
        applied: Some(preview_binding("mirror", "applied")),
        engineering_offset: Some(preview_binding("mirror", "engineering-offset")),
        egui: Some(DeformableMirrorEguiPresentation {
            colormap: ScalarColormap::blue_white_red(),
            open_on_start: true,
        }),
    }
}

#[test]
fn ndarray_panel_resolves_only_its_data_source_binding() {
    let mut panel = ViewPanel::new(OperatorViewSpec::NdArray(NdArrayView {
        detector_max_adu: None,
        plane_name: None,
        expected_schema: None,
        overlay: None,
        id: "matrix".into(),
        title: "Matrix".into(),
        group: None,
        source: SourceBinding {
            optical_classification: None,
            trigger_state: None,
            node_name: "matrix-source".into(),
            media_name: "interaction-matrix".into(),
        },
        egui: None,
        ratatui: None,
    }));
    let snapshot = ClientSnapshot {
        nodes: vec![
            NodeSnapshot {
                identity: Some(source(10)),
                name: "matrix-source".into(),
                media_name: "interaction-matrix".into(),
                media_class: "Video/Source".into(),
                ..NodeSnapshot::default()
            },
            NodeSnapshot {
                identity: Some(source(11)),
                name: "matrix-source".into(),
                media_name: "interaction-matrix".into(),
                media_class: "Data/Source".into(),
                ..NodeSnapshot::default()
            },
        ],
        ..ClientSnapshot::default()
    };
    panel.update(&snapshot);
    assert_eq!(panel.ndarray().selected_source, Some(source(11)));
}

#[test]
fn video_panel_honors_open_on_start() {
    let panel = ViewPanel::new(OperatorViewSpec::VideoSource(VideoSourceView {
        overlay: None,
        id: "video".into(),
        title: "Video".into(),
        group: None,
        source: SourceBinding {
            optical_classification: None,
            trigger_state: None,
            node_name: "video-source".into(),
            media_name: "raw-pixels".into(),
        },
        egui: Some(VideoEguiPresentation {
            open_on_start: false,
            colormap: ScalarColormap::Grayscale,
            preserve_square_pixels: true,
            measurements: Default::default(),
        }),
        ratatui: None,
    }));
    assert!(!panel.open_on_start());
}

#[test]
fn configured_status_uses_observation_facts_not_pipewire_node_state() {
    let mut panel = video_panel_for("video-source");
    let mut snapshot = ClientSnapshot {
        nodes: vec![NodeSnapshot {
            identity: Some(source(10)),
            name: "video-source".into(),
            state: "running".into(),
            media_class: "Video/Source".into(),
            ..Default::default()
        }],
        ..Default::default()
    };
    assert_eq!(panel.status(&snapshot), "PipeWire disconnected");
    snapshot.connection_status = ConnectionStatus::Connecting;
    assert_eq!(panel.status(&snapshot), "PipeWire connecting");
    snapshot.connection_status = ConnectionStatus::Connected;
    assert_eq!(
        panel.status(&snapshot),
        crate::view_panel::layout::AWAITING_DATA
    );
    for (state, label) in [
        (
            ObservationState::Requested,
            crate::view_panel::layout::AWAITING_DATA,
        ),
        (
            ObservationState::Established,
            crate::view_panel::layout::DATA_AVAILABLE,
        ),
        (
            ObservationState::Stale,
            crate::view_panel::layout::DATA_STALE,
        ),
    ] {
        snapshot.observations = vec![ObservationSnapshot {
            id: ObservationId::new("video", ViewBinding::Source),
            kind: ObservationKind::Video,
            source: source(10),
            state,
        }];
        assert_eq!(panel.status(&snapshot), label);
    }
    panel.set_panel_preview(true);
    assert_eq!(
        panel.status(&snapshot),
        "native observation unavailable in preview"
    );
    let mut ao = shack_hartmann_panel("shwfs");
    assert_eq!(
        ao.status(&snapshot),
        crate::view_panel::layout::AWAITING_DATA
    );
    ao.set_panel_preview(true);
    assert_eq!(ao.status(&snapshot), "Preview data");
}

#[test]
fn video_settings_show_advertised_controls_without_acquisition_commands() {
    use crate::client::{
        ObservedPropertyValue, PropInfoSnapshot, PropertyKey, PropertyRole, PropertyShape,
        PropertySnapshot, PropertyValue, SourceControlSnapshot,
    };

    let mut panel = video_panel_for("video-source");
    let mut snapshot = ClientSnapshot {
        connection_status: ConnectionStatus::Connected,
        nodes: vec![NodeSnapshot {
            identity: Some(source(10)),
            name: "video-source".into(),
            media_name: "raw-pixels".into(),
            media_class: "Video/Source".into(),
            state: "running".into(),
            has_controls: true,
            ..Default::default()
        }],
        ..Default::default()
    };
    snapshot.controls.insert(
        source(10),
        SourceControlSnapshot {
            source: source(10),
            prop_info_revision: 1,
            props_revision: 1,
            diagnostic: None,
            properties: vec![PropertySnapshot {
                info: PropInfoSnapshot {
                    key: PropertyKey::Name("gain".into()),
                    name: "Gain".into(),
                    display_name: None,
                    description: None,
                    group: None,
                    visibility: None,
                    shape: PropertyShape::Boolean { default: true },
                    writable: true,
                    role: PropertyRole::Value,
                },
                observed: ObservedPropertyValue::Value(PropertyValue::Boolean(true)),
                draft: None,
                in_flight: None,
                last_result: None,
            }],
        },
    );
    panel.update(&snapshot);

    let mut intents = Vec::new();
    let context = egui::Context::default();
    let output = context.run_test_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(800.0, 600.0),
            )),
            ..Default::default()
        },
        |ui| {
            panel.show_content(
                ui,
                &snapshot,
                ViewPanelOptions {
                    show_tooltips: true,
                    direct_engineering_access: true,
                    content: PanelContent::Settings,
                },
                &mut intents,
            )
        },
    );
    let labels = output
        .shapes
        .iter()
        .filter_map(|shape| match &shape.shape {
            egui::Shape::Text(text) => Some(text.galley.text()),
            _ => None,
        })
        .collect::<Vec<_>>();

    // Advertised controls remain available in their initially collapsed category.
    assert!(labels.contains(&"General"));
    assert!(labels.iter().all(|label| {
        !label.contains("PipeWire node state")
            && !label.contains("Submit start-acquisition request")
            && !label.contains("Submit pause-acquisition request")
    }));
    assert!(
        intents
            .iter()
            .all(|intent| !matches!(intent, ClientIntent::InvokeSourceCommand { .. }))
    );
}

#[test]
fn pixel_empty_states_render_one_shared_awaiting_data_label() {
    fn count_text(shape: &egui::Shape, label: &str) -> usize {
        match shape {
            egui::Shape::Text(text) => usize::from(text.galley.text() == label),
            egui::Shape::Vec(shapes) => shapes.iter().map(|shape| count_text(shape, label)).sum(),
            _ => 0,
        }
    }

    let mut snapshot = ClientSnapshot {
        connection_status: ConnectionStatus::Connected,
        ..Default::default()
    };
    let mut ndarray = ViewPanel::new(OperatorViewSpec::NdArray(NdArrayView {
        detector_max_adu: None,
        plane_name: None,
        expected_schema: None,
        id: "ndarray".into(),
        title: "Ndarray".into(),
        group: None,
        overlay: None,
        source: SourceBinding {
            optical_classification: None,
            trigger_state: None,
            node_name: "array-source".into(),
            media_name: "values".into(),
        },
        egui: None,
        ratatui: None,
    }));
    let mut video = video_panel_for("video-source");

    for panel in [&mut ndarray, &mut video] {
        for status in [
            ConnectionStatus::Connected,
            ConnectionStatus::Disconnected,
            ConnectionStatus::Connecting,
        ] {
            snapshot.connection_status = status;
            let output = panel_output(
                &egui::Context::default(),
                panel,
                &snapshot,
                egui::vec2(800.0, 600.0),
                vec![],
            );
            let count: usize = output
                .shapes
                .iter()
                .map(|shape| count_text(&shape.shape, crate::view_panel::layout::DATA_UNAVAILABLE))
                .sum();
            assert_eq!(count, 1);
            assert_eq!(
                output
                    .shapes
                    .iter()
                    .map(|shape| count_text(&shape.shape, "Waiting for a negotiated ndarray…"))
                    .sum::<usize>(),
                0
            );
            assert_eq!(
                output
                    .shapes
                    .iter()
                    .map(|shape| count_text(&shape.shape, "Waiting for a negotiated video frame…"))
                    .sum::<usize>(),
                0
            );
        }
    }
}

#[test]
fn compact_header_keeps_status_and_authority_visible_without_binding_rows() {
    for dark in [false, true] {
        for width in [220.0, 900.0] {
            let context = egui::Context::default();
            context.set_visuals(if dark {
                egui::Visuals::dark()
            } else {
                egui::Visuals::light()
            });
            context.global_style_mut(|style| {
                style
                    .text_styles
                    .insert(egui::TextStyle::Body, egui::FontId::proportional(22.0));
            });
            let panel = video_panel_for("video-source");
            let output = context.run_test_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(width, 400.0),
                    )),
                    ..Default::default()
                },
                |ui| {
                    panel.show_header(ui, crate::view_panel::layout::DATA_STALE, true);
                },
            );
            let labels = output
                .shapes
                .iter()
                .filter_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) => Some(text),
                    _ => None,
                })
                .collect::<Vec<_>>();
            assert!(labels.iter().any(|text| text.galley.text()
                == crate::view_panel::layout::DATA_STALE
                && text.galley.job.sections[0].format.color
                    == context.global_style().visuals.warn_fg_color));
            assert!(labels.iter().any(|text| text.galley.text() == "Direct engineering access · not RTC control"));
            assert!(
                !labels
                    .iter()
                    .any(|text| text.galley.text() == "Configured view")
            );
            assert!(
                labels
                    .iter()
                    .filter(|text| text.galley.text() != "Details")
                    .all(|text| {
                        text.galley
                            .job
                            .sections
                            .iter()
                            .all(|section| section.format.font_id.size == 22.0)
                    })
            );
        }
    }
}

#[test]
fn hiding_a_panel_stops_its_stable_source_binding() {
    let mut panel = video_panel_for("video-source");
    let mut intents = Vec::new();

    panel.hide(&mut intents);

    assert!(matches!(
        intents.as_slice(),
        [ClientIntent::StopObservation {
            observation,
            kind: ObservationKind::Video,
        }] if observation == &ObservationId::new("video", ViewBinding::Source)
    ));
}

#[test]
fn hiding_and_pausing_release_live_image_texture_without_resetting_settings() {
    use crate::client::{SampleBytes, VideoFrameSnapshot, VideoPixelFormat};
    use std::sync::Arc;

    let mut panel = video_panel_for("video-source");
    let frame = VideoFrameSnapshot {
        metadata_records: Vec::new(),
        trigger_classification: None,
        optical_classification: None,
        acquisition: None,
        source: source(10),
        sample_revision: 1,
        header: None,
        width: 16,
        height: 12,
        format: VideoPixelFormat::Gray8,
        pixels: Arc::new(SampleBytes::new(vec![1; 16 * 12])),
    };
    let context = egui::Context::default();
    let render = |panel: &mut ViewPanel| {
        let mut output = context.run_ui(egui::RawInput::default(), |ui| {
            panel
                .video_source_mut()
                .display
                .show(ui, &frame, true)
                .unwrap();
        });
        let texture = output
            .textures_delta
            .set
            .iter()
            .find_map(|(id, updates)| {
                updates
                    .iter()
                    .any(|update| update.image.resolution() == [16, 12])
                    .then_some(*id)
            })
            .expect("fresh live image texture");
        output.textures_delta.clear();
        texture
    };
    let mut texture = render(&mut panel);
    let saved = panel.presentation();
    for stop in [ViewPanel::hide, ViewPanel::pause_observations] {
        stop(&mut panel, &mut Vec::new());
        let mut output = context.run_ui(egui::RawInput::default(), |_| {});
        assert!(output.textures_delta.free.contains(&texture));
        output.textures_delta.clear();
        assert_eq!(panel.presentation(), saved);
        let replacement = render(&mut panel);
        assert_ne!(texture, replacement);
        texture = replacement;
    }
}

#[test]
fn panels_select_sources_independently_and_may_share_one() {
    let snapshot = ClientSnapshot {
        nodes: vec![NodeSnapshot {
            identity: Some(source(10)),
            name: "video-source".into(),
            media_class: "Video/Source".into(),
            media_name: "raw-pixels".into(),
            ..NodeSnapshot::default()
        }],
        ..ClientSnapshot::default()
    };
    let mut first = video_panel_for("video-source");
    let mut second = video_panel_for("video-source");
    first.update(&snapshot);
    second.update(&snapshot);
    assert_eq!(first.video_source().selected_source, Some(source(10)));
    assert_eq!(second.video_source().selected_source, Some(source(10)));
}

#[test]
fn queue_output_and_upstream_controls_are_selected_separately() {
    let mut panel = video_panel_for("video-queue-output");
    let snapshot = ClientSnapshot {
        nodes: vec![
            NodeSnapshot {
                identity: Some(source(10)),
                name: "video-source".into(),
                media_class: "Video/Source".into(),
                has_controls: true,
                ..NodeSnapshot::default()
            },
            NodeSnapshot {
                identity: Some(source(11)),
                client_id: Some(100),
                name: "video-queue-output".into(),
                media_class: "Video/Source".into(),
                media_name: "raw-pixels".into(),
                queue_id: "queue-a".into(),
                ..NodeSnapshot::default()
            },
            NodeSnapshot {
                identity: Some(source(12)),
                client_id: Some(100),
                name: "video-queue-input".into(),
                media_class: "Video/Sink".into(),
                queue_id: "queue-a".into(),
                ..NodeSnapshot::default()
            },
        ],
        links: vec![LinkSnapshot {
            id: 20,
            object_serial: None,
            output_node_id: 10,
            output_port_id: 0,
            input_node_id: 12,
            input_port_id: 0,
            state: "active".into(),
        }],
        ..ClientSnapshot::default()
    };
    panel.update(&snapshot);
    let video = panel.video_source();
    assert_eq!(video.selected_source, Some(source(11)));
    assert_eq!(video.control_source, Some(source(10)));
}

#[test]
fn explicit_source_and_display_presentation_survive_reconnection() {
    let mut panel = video_panel_for("configured-source");
    let configured_source = SourceBinding {
        optical_classification: None,
        trigger_state: None,
        node_name: "configured-source".into(),
        media_name: "raw-pixels".into(),
    };
    let selected_source = SourceMatchCriteria {
        name: "alternate-source".into(),
        media_class: "Video/Source".into(),
        media_name: "alternate-pixels".into(),
    };
    let selected_controls_source = SourceMatchCriteria {
        name: "alternate-controls".into(),
        media_class: "Video/Source".into(),
        media_name: String::new(),
    };
    let display = ArrayPresentation {
        measurements: crate::array_display::Measurements {
            scope: crate::array_display::MeasurementScope::QueryRegion,
            selected: vec![crate::array_display::RegionStatistic::Minimum],
        },
        scale: crate::array_display::Scale::Linear,
        range: crate::array_display::DisplayRange::Hold,
        percentile: crate::array_display::DEFAULT_SCALE_PERCENTILE,
        linear_threshold: None,
        power_exponent: 0.5,
        show_overview: true,
        spot_layers: Default::default(),
        colormap: ScalarColormap::Viridis,
        levels: Some(DisplayLevels {
            black: 12.5,
            white: 48.0,
        }),
        query_region: Some(QueryRegion {
            min_x: 2,
            min_y: 3,
            max_x: 8,
            max_y: 9,
        }),
        show_query_statistics: true,
        histogram_scope: None,
        histogram_log_scale: false,
        histogram_bins: None,
        viewport: Viewport {
            min_x: 0.2,
            min_y: 0.3,
            max_x: 0.8,
            max_y: 0.9,
        },
        viewport_dimensions: Some([10, 10]),
    };
    let presentation = ViewPresentation::VideoSource {
        overlay: None,
        configured_source,
        selected_source: Some(selected_source.clone()),
        selected_controls_source: Some(selected_controls_source.clone()),
        display,
    };
    assert!(panel.restore_presentation(&presentation));

    let first = ClientSnapshot {
        nodes: vec![
            NodeSnapshot {
                identity: Some(source_at(1, 10)),
                name: "configured-source".into(),
                media_class: "Video/Source".into(),
                media_name: "raw-pixels".into(),
                ..NodeSnapshot::default()
            },
            NodeSnapshot {
                identity: Some(source_at(1, 11)),
                name: selected_source.name.clone(),
                media_class: selected_source.media_class.clone(),
                media_name: selected_source.media_name.clone(),
                ..NodeSnapshot::default()
            },
            NodeSnapshot {
                identity: Some(source_at(1, 12)),
                name: selected_controls_source.name.clone(),
                media_class: selected_controls_source.media_class.clone(),
                media_name: selected_controls_source.media_name.clone(),
                has_controls: true,
                ..NodeSnapshot::default()
            },
        ],
        ..ClientSnapshot::default()
    };
    panel.update(&first);
    assert_eq!(panel.video_source().selected_source, Some(source_at(1, 11)));
    assert_eq!(panel.video_source().control_source, Some(source_at(1, 12)));

    let replacement = ClientSnapshot {
        nodes: vec![
            NodeSnapshot {
                identity: Some(source_at(2, 21)),
                name: selected_source.name,
                media_class: selected_source.media_class,
                media_name: selected_source.media_name,
                ..NodeSnapshot::default()
            },
            NodeSnapshot {
                identity: Some(source_at(2, 22)),
                name: selected_controls_source.name,
                media_class: selected_controls_source.media_class,
                media_name: selected_controls_source.media_name,
                has_controls: true,
                ..NodeSnapshot::default()
            },
        ],
        ..ClientSnapshot::default()
    };
    panel.update(&replacement);
    let mut intents = Vec::new();
    panel.request_observations(&mut intents);

    assert!(matches!(
        intents.as_slice(),
        [ClientIntent::RequestObservation {
            kind: ObservationKind::Video,
            source: selected,
            ..
        }] if *selected == source_at(2, 21)
    ));
    assert_eq!(panel.presentation(), Some(presentation));
}

#[test]
fn choosing_a_different_source_records_a_match_and_resets_source_scoped_presentation() {
    let mut panel = video_panel_for("configured-source");
    let snapshot = ClientSnapshot {
        nodes: vec![
            NodeSnapshot {
                identity: Some(source(10)),
                name: "configured-source".into(),
                media_class: "Video/Source".into(),
                media_name: "raw-pixels".into(),
                ..NodeSnapshot::default()
            },
            NodeSnapshot {
                identity: Some(source(11)),
                name: "alternate-source".into(),
                media_class: "Video/Source".into(),
                media_name: "alternate-pixels".into(),
                ..NodeSnapshot::default()
            },
        ],
        ..ClientSnapshot::default()
    };
    panel.update(&snapshot);
    let video = panel.video_source_mut();
    video.display.restore_presentation(&ArrayPresentation {
        measurements: crate::array_display::Measurements {
            scope: crate::array_display::MeasurementScope::QueryRegion,
            selected: vec![crate::array_display::RegionStatistic::Minimum],
        },
        scale: crate::array_display::Scale::Linear,
        range: crate::array_display::DisplayRange::Hold,
        percentile: crate::array_display::DEFAULT_SCALE_PERCENTILE,
        linear_threshold: None,
        power_exponent: 0.5,
        show_overview: true,
        spot_layers: Default::default(),
        colormap: ScalarColormap::Viridis,
        levels: Some(DisplayLevels {
            black: 10.0,
            white: 20.0,
        }),
        query_region: Some(QueryRegion {
            min_x: 1,
            min_y: 1,
            max_x: 2,
            max_y: 2,
        }),
        show_query_statistics: true,
        histogram_scope: None,
        histogram_log_scale: false,
        histogram_bins: None,
        viewport: Viewport {
            min_x: 0.25,
            min_y: 0.25,
            max_x: 0.75,
            max_y: 0.75,
        },
        viewport_dimensions: Some([4, 4]),
    });

    video.select_source(Some(source(11)), &snapshot);

    let ViewPresentation::VideoSource {
        selected_source,
        display,
        ..
    } = panel.presentation().unwrap()
    else {
        unreachable!();
    };
    assert_eq!(
        selected_source,
        Some(SourceMatchCriteria {
            name: "alternate-source".into(),
            media_class: "Video/Source".into(),
            media_name: "alternate-pixels".into(),
        })
    );
    assert_eq!(display.colormap, ScalarColormap::Viridis);
    assert_eq!(display.levels, None);
    assert_eq!(display.query_region, None);
    assert_eq!(display.viewport, Viewport::FULL);
    assert_eq!(display.viewport_dimensions, None);
}

#[test]
fn presentation_from_a_different_configured_binding_is_rejected() {
    let mut panel = video_panel_for("configured-source");
    let ViewPresentation::VideoSource { display, .. } = panel.presentation().unwrap() else {
        unreachable!();
    };
    let incompatible = ViewPresentation::VideoSource {
        overlay: None,
        configured_source: SourceBinding {
            optical_classification: None,
            trigger_state: None,
            node_name: "different-source".into(),
            media_name: "raw-pixels".into(),
        },
        selected_source: None,
        selected_controls_source: None,
        display,
    };

    assert!(!panel.restore_presentation(&incompatible));
}

#[test]
fn ao_panels_do_not_invent_native_observation_requests() {
    for mut panel in [
        shack_hartmann_panel("sensor"),
        deformable_mirror_panel("mirror"),
    ] {
        panel.set_panel_preview(true);
        let mut intents = Vec::new();

        panel.request_observations(&mut intents);
        panel.hide(&mut intents);

        assert!(intents.is_empty());
    }
}

#[test]
fn pixel_overlay_presentation_is_independent_and_binding_checked() {
    let mut first = shack_hartmann_panel("sensor-a");
    let second = shack_hartmann_panel("sensor-b");
    let mut saved = first.presentation().unwrap();
    let ViewPresentation::VideoSource {
        overlay: Some(overlay),
        ..
    } = &mut saved
    else {
        unreachable!()
    };
    let WfsOverlayPresentation::ShackHartmannWavefrontSensor(layers) = &mut overlay.presentation
    else {
        unreachable!()
    };
    layers.show_flux = true;
    assert!(first.restore_presentation(&saved));
    assert_ne!(first.overlay_presentation(), second.overlay_presentation());
    let ViewPresentation::VideoSource {
        overlay: Some(overlay),
        ..
    } = &mut saved
    else {
        unreachable!()
    };
    let crate::operator_view::OverlaySpec::ShackHartmannWavefrontSensor(spec) = &mut overlay.spec
    else {
        unreachable!()
    };
    spec.layout = Some(preview_binding("different-sensor", "layout"));
    let WfsOverlayPresentation::ShackHartmannWavefrontSensor(layers) = &mut overlay.presentation
    else {
        unreachable!()
    };
    layers.show_flux = false;
    // The pixel transform is independent; incompatible layers are not restored.
    assert!(first.restore_presentation(&saved));
    assert!(matches!(first.overlay_presentation().unwrap().presentation,
        WfsOverlayPresentation::ShackHartmannWavefrontSensor(layers) if layers.show_flux));
}

#[test]
fn science_camera_template_does_not_synthesize_preview_pixels_or_requests() {
    let document = crate::operator_view::parse_and_validate(
        include_str!("../../../../config/science-camera.example.yaml"),
        crate::operator_view::ConfigLimits {
            max_views: std::num::NonZeroUsize::new(8).unwrap(),
            max_identifier_bytes: std::num::NonZeroUsize::new(96).unwrap(),
            max_title_bytes: std::num::NonZeroUsize::new(160).unwrap(),
        },
    )
    .unwrap();
    let snapshot = ClientSnapshot::default();
    for mut panel in ViewPanel::from_document(&document) {
        panel.set_panel_preview(true);
        panel.update(&snapshot);
        assert_eq!(
            panel.status(&snapshot),
            "native observation unavailable in preview"
        );
        assert!(panel.overlay_spec().is_none());
        let mut intents = Vec::new();
        let _ = egui::Context::default().run_test_ui(egui::RawInput::default(), |ui| {
            panel.show(ui, &snapshot, true, false, &mut intents);
        });
        assert!(intents.is_empty());
        let display = match panel.presentation().unwrap() {
            ViewPresentation::VideoSource { display, .. }
            | ViewPresentation::NdArray { display, .. } => display,
            _ => panic!("science template must use generic pixel viewers"),
        };
        assert!(display.levels.is_none());
    }
}

#[test]
fn configured_pixel_panels_share_preview_data_not_layer_or_viewport_state() {
    let document = crate::operator_view::parse_and_validate(
        include_str!("../../../../config/operator-views.example.yaml"),
        crate::operator_view::ConfigLimits {
            max_views: std::num::NonZeroUsize::new(64).unwrap(),
            max_identifier_bytes: std::num::NonZeroUsize::new(96).unwrap(),
            max_title_bytes: std::num::NonZeroUsize::new(160).unwrap(),
        },
    )
    .unwrap();
    let mut panels = ViewPanel::from_document(&document);
    for panel in &mut panels {
        panel.set_panel_preview(true);
    }
    let (first, rest) = panels.split_at_mut(1);
    let raw = &mut first[0];
    let calibrated = &rest[0];
    let calibrated_before = calibrated.presentation();
    assert!(std::ptr::eq(
        raw.overlay().unwrap().frame(false).unwrap(),
        calibrated.overlay().unwrap().frame(false).unwrap(),
    ));
    assert!(
        raw.overlay()
            .unwrap()
            .frame(false)
            .unwrap()
            .integer_values()
    );
    assert!(
        !calibrated
            .overlay()
            .unwrap()
            .frame(true)
            .unwrap()
            .integer_values()
    );
    let mut presentation = raw.presentation().unwrap();
    let ViewPresentation::VideoSource {
        display,
        overlay: Some(overlay),
        ..
    } = &mut presentation
    else {
        unreachable!()
    };
    display.colormap = ScalarColormap::Viridis;
    display.viewport = Viewport {
        min_x: 0.1,
        min_y: 0.2,
        max_x: 0.8,
        max_y: 0.9,
    };
    let frame = raw.overlay().unwrap().frame(false).unwrap();
    display.viewport_dimensions = Some([frame.columns(), frame.rows()]);
    let WfsOverlayPresentation::ShackHartmannWavefrontSensor(layers) = &mut overlay.presentation
    else {
        unreachable!()
    };
    layers.show_flux = true;
    assert!(raw.restore_presentation(&presentation));
    assert!(
        matches!(calibrated.overlay_presentation().unwrap().presentation,
        WfsOverlayPresentation::ShackHartmannWavefrontSensor(layers) if !layers.show_flux)
    );
    assert_eq!(calibrated.presentation(), calibrated_before);
    raw.set_panel_preview(false);
    assert!(raw.overlay().unwrap().frame(false).is_none());
    assert!(calibrated.overlay().unwrap().frame(true).is_some());
    let mut fresh = ViewPanel::from_document(&document);
    assert!(fresh[0].restore_presentation(&presentation));
    assert_eq!(fresh[0].presentation(), Some(presentation));
    assert!(fresh[0].overlay().unwrap().frame(false).is_none());
}

#[test]
fn pyramid_pixel_products_share_fixture_but_keep_independent_layers_and_bindings() {
    use crate::operator_view::{ConfigLimits, OverlaySpec, parse_and_validate};
    let document = parse_and_validate(
        include_str!("../../../../config/operator-views.example.yaml"),
        ConfigLimits {
            max_views: std::num::NonZeroUsize::new(64).unwrap(),
            max_identifier_bytes: std::num::NonZeroUsize::new(96).unwrap(),
            max_title_bytes: std::num::NonZeroUsize::new(160).unwrap(),
        },
    )
    .unwrap();
    let mut panels = ViewPanel::from_document(&document);
    let index = panels
        .iter()
        .position(|panel| panel.id() == "pyramid-detector-image")
        .unwrap();
    let (raw, rest) = panels[index..].split_at_mut(1);
    let raw = &mut raw[0];
    let calibrated = &mut rest[0];
    raw.set_panel_preview(true);
    calibrated.set_panel_preview(true);
    let raw_frame = raw.overlay().unwrap().frame(false).unwrap();
    let shared = calibrated.overlay().unwrap().frame(false).unwrap();
    assert!(std::ptr::eq(raw_frame, shared));
    assert_eq!([raw_frame.columns(), raw_frame.rows()], [224, 224]);
    assert!(raw_frame.integer_values());
    assert!(
        !calibrated
            .overlay()
            .unwrap()
            .frame(true)
            .unwrap()
            .integer_values()
    );
    let before = calibrated.presentation();
    let mut saved = raw.presentation().unwrap();
    let ViewPresentation::VideoSource {
        overlay: Some(overlay),
        display,
        ..
    } = &mut saved
    else {
        unreachable!()
    };
    let WfsOverlayPresentation::PyramidWavefrontSensor(layers) = &mut overlay.presentation else {
        unreachable!()
    };
    layers.show_regions = false;
    layers.show_region_centers = false;
    display.colormap = ScalarColormap::Viridis;
    assert!(raw.restore_presentation(&saved));
    assert_eq!(raw.presentation(), Some(saved.clone()));
    assert_eq!(calibrated.presentation(), before);
    // A replaced flux binding cannot inherit the old panel's layer choices.
    let ViewPresentation::VideoSource {
        overlay: Some(overlay),
        ..
    } = &mut saved
    else {
        unreachable!()
    };
    let OverlaySpec::PyramidWavefrontSensor(spec) = &mut overlay.spec else {
        unreachable!()
    };
    spec.flux = Some(preview_binding("another-pwfs", "flux"));
    let WfsOverlayPresentation::PyramidWavefrontSensor(layers) = &mut overlay.presentation else {
        unreachable!()
    };
    layers.show_regions = true;
    assert!(raw.restore_presentation(&saved));
    assert!(matches!(raw.overlay_presentation().unwrap().presentation,
        WfsOverlayPresentation::PyramidWavefrontSensor(layers) if !layers.show_regions));
    let mut intents = Vec::new();
    raw.request_observations(&mut intents);
    calibrated.request_observations(&mut intents);
    assert!(intents.is_empty());
    raw.set_panel_preview(false);
    assert!(raw.overlay().unwrap().frame(false).is_none());
    assert!(calibrated.overlay().unwrap().frame(true).is_some());
}

#[test]
fn pixel_layers_and_details_are_beside_or_below_the_image() {
    for size in [egui::vec2(1100.0, 750.0), egui::vec2(320.0, 600.0)] {
        let mut panel = shack_hartmann_panel("sensor");
        panel.set_panel_preview(true);
        let context = egui::Context::default();
        let output = panel_output(&context, &mut panel, &Default::default(), size, vec![]);
        let canvas = output
            .shapes
            .iter()
            .find_map(|shape| image_rect(&shape.shape))
            .unwrap();
        let layers = output
            .shapes
            .iter()
            .find_map(|shape| shape_position(&shape.shape, "Layers"))
            .unwrap();
        assert!(layers.x >= canvas.right() || layers.y >= canvas.bottom());
        assert!(
            !output
                .shapes
                .iter()
                .any(|shape| shape_position(&shape.shape, "Settings").is_some())
        );
        for label in ["Mean flux", "Slope RMS X", "Slope RMS Y", "RMS magnitude"] {
            let position = output
                .shapes
                .iter()
                .find_map(|shape| shape_position(&shape.shape, label))
                .unwrap();
            assert!(
                position.y > canvas.bottom() && position.y < layers.y.max(canvas.bottom() + 140.0)
            );
            assert!(position.y < size.y);
        }
    }
}

#[test]
fn deformable_mirror_display_state_round_trips_without_fixture_commands() {
    let mut panel = deformable_mirror_panel("mirror");
    let ViewPresentation::DeformableMirrorActuatorMap {
        configured_instrument: _,
        configured_native_demanded: _,
        configured_native_applied: _,
        configured_native_residual: _,
        configured_native_engineering_offset: _,
        configured_native_shape_control: _,
        configured_native_feedback: _,
        configured_layout,
        configured_demanded,
        configured_applied,
        configured_engineering_offset,
        mut presentation,
        mut applied_presentation,
        offset_presentation,
        residual_presentation,
        control_presentation,
    } = panel.presentation().unwrap()
    else {
        unreachable!();
    };
    presentation.smooth = true;
    presentation.remove_piston = true;
    presentation.symmetric_limit = Some(0.1);
    applied_presentation.as_mut().unwrap().smooth = false;
    let expected = ViewPresentation::DeformableMirrorActuatorMap {
        configured_instrument: None,
        configured_native_demanded: None,
        configured_native_applied: None,
        configured_native_residual: None,
        configured_native_engineering_offset: None,
        configured_native_shape_control: None,
        configured_native_feedback: None,
        configured_layout,
        configured_demanded,
        configured_applied,
        configured_engineering_offset,
        presentation,
        applied_presentation,
        offset_presentation,
        residual_presentation,
        control_presentation,
    };

    assert!(panel.restore_presentation(&expected));
    assert_eq!(panel.presentation(), Some(expected));
}

pub(super) fn native_dm_panel(id: &str) -> ViewPanel {
    ViewPanel::new(OperatorViewSpec::DeformableMirrorActuatorMap(
        native_dm_spec(id),
    ))
}

#[test]
fn mirror_titles_use_instrument_layout_for_generic_names_and_keep_named_roles() {
    let title = |name: &str, instrument: Option<&str>| {
        let mut spec = native_dm_spec("command");
        spec.title = name.into();
        spec.instrument = instrument.map(String::from);
        let panel = ViewPanel::new(OperatorViewSpec::DeformableMirrorActuatorMap(spec));
        assert_eq!(panel.id(), "command");
        panel.title().to_owned()
    };
    assert_eq!(
        title("Classic DM · µm OPD", Some("hsdm277")),
        "Explicit owner layout"
    );
    assert_eq!(title("Tweeter · nm OPD", Some("tweeter")), "Tweeter");
    assert_eq!(title("Classic DM · µm OPD", None), "Classic DM");
}

fn native_dm_spec(id: &str) -> DeformableMirrorActuatorMapView {
    let binding = |product: &str, schema: &str| {
        Box::new(crate::operator_view::NativeDeformableMirrorDemand {
            pupil_registration: None,
            source: SourceBinding {
                optical_classification: None,
                trigger_state: None,
                node_name: format!("{product}-owner"),
                media_name: format!("{product}-vector"),
            },
            expected_schema: schema.into(),
            units: "µm OPD".into(),
            layout: crate::actuator_layout::ActuatorLayout::parse(
                r#"schema_version: 1
name: "Explicit owner layout"
command_order: "Owner order"
axis_labels: ["column", "row"]
grid_shape: [5, 3]
command_positions: [[5, 1], [1, 3], [2, 1]]
"#,
            )
            .unwrap(),
            pupil_coordinates: None,
            pupil: None,
            clear_aperture: None,
            limiter: None,
        })
    };
    DeformableMirrorActuatorMapView {
        instrument: None,
        instrument_bindings: None,
        id: id.into(),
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
        native_feedback: None,
        native_shape_control: None,
        layout: None,
        demanded: None,
        applied: None,
        engineering_offset: None,
        egui: None,
    }
}

#[test]
fn live_shape_and_applied_views_reserve_the_same_canvas() {
    let mut spec = OperatorViewSpec::DeformableMirrorActuatorMap(native_dm_spec("aligned"));
    let OperatorViewSpec::DeformableMirrorActuatorMap(view) = &mut spec else {
        unreachable!()
    };
    view.native_shape_control = Some(Box::new(crate::dm_control::ShapeControlBinding {
        controlled_actuators: None,
        parameter: crate::artifact::ParameterBinding {
            title: "Offset".into(),
            graph: "dm".into(),
            parameter: "offset".into(),
            shape: vec![3],
            layout: crate::artifact::ArrayLayout::RowMajor,
            schema: crate::schemas::PDM_ENGINEERING_OFFSET_V1.into(),
            units: Some("µm OPD".into()),
        },
        bases: vec![crate::dm_control::Basis {
            id: "sampled".into(),
            name: "Sampled".into(),
            units: "µm OPD".into(),
            coefficient_limit: 0.05,
            normalization: "supplied".into(),
            definition: crate::dm_control::BasisDefinition::Sampled {
                artifact_sha256: "a".repeat(64),
                modes: vec![crate::dm_control::ShapeMode {
                    name: "Piston".into(),
                    values: vec![1.0; 3],
                }],
            },
        }],
    }));
    let mut panel = ViewPanel::new(spec);
    for size in [egui::vec2(900.0, 700.0), egui::vec2(420.0, 650.0)] {
        let context = egui::Context::default();
        let mut bounds = Vec::new();
        for shape_control in [false, true] {
            let output = context.run_test_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                    ..Default::default()
                },
                |ui| {
                    if shape_control {
                        panel.show_live_dm_control_content(
                            ui,
                            PanelContent::Display,
                            &crate::rtc::RtcSnapshot::default(),
                            false,
                        );
                    } else {
                        panel.show_dm_values_content(
                            ui,
                            DeformableMirrorValues::Applied,
                            PanelContent::Display,
                        );
                    }
                },
            );
            bounds.push(
                output
                    .shapes
                    .iter()
                    .find_map(|shape| match &shape.shape {
                        egui::Shape::Rect(rect)
                            if rect.corner_radius == egui::CornerRadius::same(4)
                                && rect.rect.width() > 100.0 =>
                        {
                            Some(rect.rect)
                        }
                        _ => None,
                    })
                    .expect("DM canvas"),
            );
        }
        assert_eq!(
            bounds[0], bounds[1],
            "shape control must not shift the DM canvas"
        );
    }
}

#[test]
fn native_dm_products_request_and_release_only_the_selected_panel_observation() {
    let mut panel = native_dm_panel("dm");
    panel.set_panel_preview(true);
    assert!(!panel.supports_preview());
    assert_eq!(
        panel.native_dm_status(DeformableMirrorValues::Applied),
        Some(crate::view_panel::DATA_UNAVAILABLE)
    );
    let snapshot = ClientSnapshot {
        connection_status: ConnectionStatus::Connected,
        nodes: ["demanded", "applied", "offset", "residual"]
            .into_iter()
            .enumerate()
            .map(|(index, product)| NodeSnapshot {
                identity: Some(source(10 + index as u64)),
                name: format!("{product}-owner"),
                media_name: format!("{product}-vector"),
                media_class: "Data/Source".into(),
                ..Default::default()
            })
            .collect(),
        ..Default::default()
    };
    panel.update(&snapshot);
    for (index, product) in [
        DeformableMirrorValues::Demanded,
        DeformableMirrorValues::Applied,
        DeformableMirrorValues::EngineeringOffset,
        DeformableMirrorValues::Residual,
    ]
    .into_iter()
    .enumerate()
    {
        let mut intents = Vec::new();
        panel.request_dm_observation(product, &mut intents);
        assert_eq!(intents.len(), 1);
        assert!(
            matches!(&intents[0], ClientIntent::RequestObservation { observation, kind: ObservationKind::NdArray, source: observed_source } if observation == &ObservationId::new("dm", product.binding()) && *observed_source == source(10 + index as u64))
        );
        intents.clear();
        panel.hide_dm_values(product, &mut intents);
        assert!(
            matches!(&intents[..], [ClientIntent::StopObservation { observation, kind: ObservationKind::NdArray }] if observation == &ObservationId::new("dm", product.binding()))
        );
    }
}

#[test]
fn native_dm_presentation_identity_rejects_changed_applied_and_offset_owner_declarations() {
    let panel = native_dm_panel("dm");
    let saved = panel.presentation().unwrap();
    let mut restored = native_dm_panel("dm");
    assert!(restored.restore_presentation(&saved));
    let mut spec = native_dm_spec("dm");
    spec.native_applied.as_mut().unwrap().source.node_name = "replacement-applied-owner".into();
    assert!(
        !ViewPanel::new(OperatorViewSpec::DeformableMirrorActuatorMap(spec))
            .restore_presentation(&saved)
    );

    let mut spec = native_dm_spec("dm");
    spec.native_engineering_offset
        .as_mut()
        .unwrap()
        .expected_schema = "replacement-offset-schema".into();
    assert!(
        !ViewPanel::new(OperatorViewSpec::DeformableMirrorActuatorMap(spec))
            .restore_presentation(&saved)
    );

    let mut spec = native_dm_spec("dm");
    spec.native_residual.as_mut().unwrap().units = "other-owner-units".into();
    assert!(
        !ViewPanel::new(OperatorViewSpec::DeformableMirrorActuatorMap(spec))
            .restore_presentation(&saved)
    );
}

#[test]
fn residual_display_settings_round_trip_and_old_workspace_fields_remain_optional() {
    let mut panel = native_dm_panel("dm");
    let mut saved = panel.presentation().unwrap();
    if let ViewPresentation::DeformableMirrorActuatorMap {
        residual_presentation,
        ..
    } = &mut saved
    {
        let residual = residual_presentation.as_mut().unwrap();
        residual.smooth = true;
        residual.remove_piston = true;
        residual.symmetric_limit = Some(0.2);
    }
    assert!(panel.restore_presentation(&saved));
    assert_eq!(panel.presentation(), Some(saved));

    let mut preview = deformable_mirror_panel("old-workspace");
    let mut encoded: serde_yaml_ng::Mapping = serde_yaml_ng::from_str(
        &serde_yaml_ng::to_string(&preview.presentation().unwrap()).unwrap(),
    )
    .unwrap();
    encoded.remove(serde_yaml_ng::Value::String(
        "configured_native_residual".into(),
    ));
    encoded.remove(serde_yaml_ng::Value::String("residual_presentation".into()));
    let old: ViewPresentation =
        serde_yaml_ng::from_str(&serde_yaml_ng::to_string(&encoded).unwrap()).unwrap();
    assert!(preview.restore_presentation(&old));
}

#[test]
fn native_feedback_observations_belong_to_demanded_and_change_presentation_identity() {
    use crate::operator_view::{
        NativeDeformableMirrorFeedback, NativeDeformableMirrorFeedbackProduct,
        NativeDeformableMirrorLimiter, NativeFrameAssociation,
    };
    let original = native_dm_panel("dm");
    let saved = original.presentation().unwrap();
    let mut spec = OperatorViewSpec::DeformableMirrorActuatorMap(native_dm_spec("dm"));
    let OperatorViewSpec::DeformableMirrorActuatorMap(view) = &mut spec else {
        unreachable!()
    };
    let product = |name: &str| NativeDeformableMirrorFeedbackProduct {
        source: SourceBinding {
            optical_classification: None,
            trigger_state: None,
            node_name: name.into(),
            media_name: name.into(),
        },
        expected_schema: name.into(),
    };
    view.native_feedback = Some(Box::new(NativeDeformableMirrorFeedback {
        frame_association: NativeFrameAssociation::SpaHeaderSequence,
        units: "µm OPD".into(),
        correction_role: product("roles"),
        constraint_feedback: product("feedback"),
        limiter: NativeDeformableMirrorLimiter::Amplitude {
            lower: vec![-0.25; 3],
            upper: vec![0.25; 3],
        },
    }));
    let mut panel = ViewPanel::new(spec);
    assert!(!panel.restore_presentation(&saved));
    let snapshot = ClientSnapshot {
        connection_status: ConnectionStatus::Connected,
        nodes: ["demanded-owner", "roles", "feedback"]
            .into_iter()
            .enumerate()
            .map(|(index, name)| NodeSnapshot {
                identity: Some(source(10 + index as u64)),
                name: name.into(),
                media_name: if index == 0 {
                    "demanded-vector".into()
                } else {
                    name.into()
                },
                media_class: "Data/Source".into(),
                ..Default::default()
            })
            .collect(),
        ..Default::default()
    };
    panel.update(&snapshot);
    let mut intents = Vec::new();
    panel.request_dm_observation(DeformableMirrorValues::Demanded, &mut intents);
    let roles = intents
        .iter()
        .map(|intent| match intent {
            ClientIntent::RequestObservation { observation, .. } => observation.binding,
            _ => panic!("expected optional observation requests"),
        })
        .collect::<Vec<_>>();
    assert_eq!(
        roles,
        vec![
            ViewBinding::CorrectionRole,
            ViewBinding::ConstraintFeedback,
            ViewBinding::Demanded
        ]
    );
    intents.clear();
    panel.hide_dm_values(DeformableMirrorValues::Applied, &mut intents);
    assert_eq!(intents.len(), 1);
    intents.clear();
    panel.hide_dm_values(DeformableMirrorValues::Demanded, &mut intents);
    assert_eq!(intents.len(), 3);
    assert!(
        intents
            .iter()
            .all(|intent| matches!(intent, ClientIntent::StopObservation { .. }))
    );
}

#[test]
fn port_observation_viewer_invalidates_replaced_port_without_rebinding() {
    use crate::client::{PortDirection, PortObservation, PortSnapshot};
    let identity = NodeIdentity::with_object_serial(ConnectionGeneration(1), 10, Some(1010));
    let mut snapshot = ClientSnapshot {
        connection_generation: Some(ConnectionGeneration(1)),
        connection_status: ConnectionStatus::Connected,
        nodes: vec![NodeSnapshot {
            identity: Some(identity),
            name: "queue-output".into(),
            media_name: "pixels".into(),
            media_class: "Data/Source".into(),
            device_api: "pipewireao.queue".into(),
            queue_id: "queue".into(),
            info_properties: std::sync::Arc::new(std::collections::BTreeMap::from([
                ("queue.storage".into(), "copy".into()),
                ("queue.overflow".into(), "drop-oldest".into()),
                ("queue.max-buffers".into(), "1".into()),
            ])),
            ..NodeSnapshot::default()
        }],
        ports: vec![PortSnapshot {
            id: 20,
            object_serial: Some(2020),
            node_id: 10,
            name: "output".into(),
            direction: PortDirection::Output,
        }],
        ..ClientSnapshot::default()
    };
    let port = PortObservation::resolve(&snapshot, identity, 20).unwrap();
    let mut view = ViewPanel::new(OperatorViewSpec::NdArray(NdArrayView {
        detector_max_adu: None,
        plane_name: None,
        expected_schema: None,
        id: "port".into(),
        title: "Port".into(),
        group: None,
        overlay: None,
        source: SourceBinding {
            optical_classification: None,
            trigger_state: None,
            node_name: "queue-output".into(),
            media_name: "pixels".into(),
        },
        egui: None,
        ratatui: None,
    }));
    view.ndarray_mut().configured_source_locked = true;
    assert!(!view.set_port_observation(port.clone(), &snapshot));
    assert!(view.port_observation().is_none());
    view.ndarray_mut().configured_source_locked = false;
    assert!(view.set_port_observation(port.clone(), &snapshot));
    let mut intents = Vec::new();
    view.request_observations(&mut intents);
    assert!(
        matches!(&intents[..], [ClientIntent::RequestPortObservation { port: requested, .. }] if **requested == port)
    );
    snapshot.ports[0].object_serial = Some(9999);
    view.update(&snapshot);
    intents.clear();
    view.request_observations(&mut intents);
    assert!(matches!(
        &intents[..],
        [ClientIntent::StopObservation { .. }]
    ));
    snapshot.nodes[0].identity.as_mut().unwrap().object_serial = Some(9999);
    view.update(&snapshot);
    assert!(view.ndarray().selected_source.is_none());
    assert_eq!(view.port_observation(), Some(&port));
}

#[test]
fn unavailable_dm_products_and_control_show_one_centered_generic_message() {
    use crate::view_panel::layout::DATA_UNAVAILABLE;
    for mut panel in [
        deformable_mirror_panel("undeclared"),
        native_dm_panel("awaiting"),
    ] {
        for content in [PanelContent::Display, PanelContent::Combined] {
            for product in [
                None,
                Some(DeformableMirrorValues::Demanded),
                Some(DeformableMirrorValues::Applied),
                Some(DeformableMirrorValues::EngineeringOffset),
                Some(DeformableMirrorValues::Residual),
            ] {
                let context = egui::Context::default();
                let output = context.run_test_ui(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(1100.0, 900.0),
                        )),
                        ..Default::default()
                    },
                    |ui| {
                        if let Some(product) = product {
                            panel.show_dm_values_content(ui, product, content);
                        } else {
                            panel.show_dm_control_content(ui, content);
                        }
                    },
                );
                let text: Vec<_> = output
                    .shapes
                    .iter()
                    .filter_map(|shape| match &shape.shape {
                        egui::Shape::Text(text) => Some(text),
                        _ => None,
                    })
                    .collect();
                let generic: Vec<_> = text
                    .iter()
                    .filter(|text| text.galley.text() == DATA_UNAVAILABLE)
                    .collect();
                assert_eq!(generic.len(), 1, "{product:?} {content:?}");
                for obsolete in [
                    "Live view unimplemented",
                    "No native applied command source is declared.",
                    "No native engineering-offset source is declared.",
                    "No native residual source is declared.",
                    "Deformable-mirror value observation unavailable",
                    "Offset control is not configured.",
                    "This DM product or control is not published by the configured live source.",
                    "Awaiting data",
                ] {
                    assert!(
                        text.iter().all(|text| text.galley.text() != obsolete),
                        "{obsolete}"
                    );
                }
                let center = generic[0].pos + generic[0].galley.rect.center().to_vec2();
                assert!(
                    output.shapes.iter().any(|shape| match &shape.shape {
                        egui::Shape::Rect(rect) =>
                            rect.fill == context.global_style().visuals.extreme_bg_color
                                && rect.rect.center().distance(center) <= 1.0,
                        _ => false,
                    }),
                    "missing-data label must be centered in its canvas"
                );
            }
        }
    }
}

#[test]
fn dm_configured_palette_initializes_every_product_and_shape_preview() {
    let mut spec = OperatorViewSpec::DeformableMirrorActuatorMap(deformable_mirror_spec("colors"));
    let OperatorViewSpec::DeformableMirrorActuatorMap(view) = &mut spec else {
        panic!("mirror")
    };
    view.egui.as_mut().unwrap().colormap = ScalarColormap::Viridis;
    let panel = ViewPanel::new(spec);
    let dm = panel.dm().unwrap();
    for product in [
        DeformableMirrorValues::Demanded,
        DeformableMirrorValues::Applied,
        DeformableMirrorValues::EngineeringOffset,
        DeformableMirrorValues::Residual,
    ] {
        assert_eq!(
            dm.values_presentation(product).colormap,
            ScalarColormap::Viridis
        );
    }
    assert_eq!(dm.control_presentation().colormap, ScalarColormap::Viridis);
}

#[test]
fn shwfs_view_instances_restore_independent_presentations_and_one_stream_group() {
    use crate::workspace::{PanelTab, WfsDisplay, release_undisplayed_observations};
    let (mut panel, snapshot) = native_shwfs_fixture();
    panel.overlay_mut().unwrap().mode = WfsDisplay::Slopes;
    let copy = panel
        .add_view(crate::workspace::panel_routing::ViewRole::Primary)
        .unwrap();
    let original = PanelTab::View("wfs".into());
    let mut saved = panel.presentation().unwrap();
    let ViewPresentation::NdArray {
        overlay: Some(ref mut config),
        ..
    } = saved
    else {
        panic!()
    };
    config.mode = WfsDisplay::Slopes;
    let saved = serde_json::from_str(&serde_json::to_string(&saved).unwrap()).unwrap();
    let (mut restored, _) = native_shwfs_fixture();
    assert!(restored.restore_presentation(&saved));
    restored.restore_displays(&panel.saved_displays());
    assert_eq!(restored.wfs_display(0), Some(WfsDisplay::Slopes));
    assert_eq!(restored.wfs_display(1), Some(WfsDisplay::Detector));
    assert_eq!(restored.wfs_display(2), None);
    for tabs in [vec![copy.clone()], vec![original.clone(), copy]] {
        let mut intents = Vec::new();
        release_undisplayed_observations(
            |_| true,
            &tabs.into_iter().collect(),
            &snapshot,
            std::slice::from_mut(&mut restored),
            &mut intents,
        );
        let mut expected = Vec::new();
        restored.request_primary_observations(&mut expected);
        assert!(!expected.is_empty());
        assert_eq!(intents.len(), expected.len());
    }
}

#[test]
fn ordinary_camera_copy_restores_without_creating_another_source() {
    use crate::workspace::{panel_routing::ViewRole, release_undisplayed_observations, view_tabs};
    let mut camera = video_panel_for("camera");
    let copy = camera.add_view(ViewRole::Primary).unwrap();
    assert_eq!(copy.title(std::slice::from_ref(&camera)), "Video 2");
    let mut restored = video_panel_for("camera");
    restored.restore_from(&camera);
    assert_eq!(restored.copy_count(), 1);
    let mut other = video_panel_for("another camera");
    other.restore_from(&camera);
    assert_eq!(other.copy_count(), 0);
    let mut intents = Vec::new();
    let mut expected = Vec::new();
    camera.request_primary_observations(&mut expected);
    for active in [vec![copy], view_tabs(&camera).collect()] {
        intents.clear();
        release_undisplayed_observations(
            |_| true,
            &active.into_iter().collect(),
            &Default::default(),
            std::slice::from_mut(&mut restored),
            &mut intents,
        );
        assert_eq!(intents.len(), expected.len());
    }
}
