use super::*;
use crate::client::{ConnectionGeneration, NodeSnapshot, ObservationSnapshot, SampleBytes};
use crate::operator_view::{
    OverlaySpec, PyramidLayoutKind, PyramidWavefrontSensorOverlay, SourceBinding,
};
use crate::test_ui::HeadlessContext as _;

fn source(id: u64) -> NodeIdentity {
    NodeIdentity::with_object_serial(ConnectionGeneration(1), id, Some(id + 100))
}
fn layout() -> NativePyramidLayout {
    NativePyramidLayout {
        kind: PyramidLayoutKind::Pyramid,
        expected_schema: "pixels".into(),
        detector_shape: [4, 4],
        pupil_shape: [2, 2],
        pupil_origins: [[0, 0], [0, 2], [2, 0], [2, 2]],
    }
}
fn binding() -> NativePyramidFlux {
    NativePyramidFlux {
        source: SourceBinding {
            optical_classification: None,
            trigger_state: None,
            node_name: "flux".into(),
            media_name: "pyramid-pupil-flux".into(),
        },
        expected_schema: crate::schemas::PYRAMID_PUPIL_FLUX_ADU_F64_V1.into(),
        units: "ADC counts".into(),
    }
}
fn snapshot(sequence: u64) -> ClientSnapshot {
    let header = SampleHeader {
        sequence,
        flags: 0,
        offset: 0,
        timestamp_nanoseconds: Some(sequence as i64 * 100),
        discontinuity: false,
        corrupted: false,
    };
    let pixels = NdArrayFrameSnapshot {
        metadata_records: Vec::new(),
        trigger_classification: None,
        optical_classification: None,
        acquisition: None,
        source: source(1),
        sample_revision: sequence,
        header: Some(header),
        native_shape: vec![4, 4],
        native_rank: 2,
        rows: 4,
        columns: 4,
        element_type: NdArrayElementType::U16Le,
        layout: NdArrayLayout::RowMajor,
        schema: "pixels".into(),
        bytes: Arc::new(SampleBytes::new(vec![1; 32])),
    };
    let flux = NdArrayFrameSnapshot {
        metadata_records: Vec::new(),
        trigger_classification: None,
        optical_classification: None,
        acquisition: None,
        source: source(2),
        sample_revision: sequence + 100,
        header: Some(header),
        native_shape: vec![4],
        native_rank: 1,
        rows: 1,
        columns: 4,
        element_type: NdArrayElementType::F64Le,
        layout: NdArrayLayout::RowMajor,
        schema: crate::schemas::PYRAMID_PUPIL_FLUX_ADU_F64_V1.into(),
        bytes: Arc::new(SampleBytes::new(
            [16_777_217.0_f64, 0., 41., 700.]
                .into_iter()
                .flat_map(f64::to_le_bytes)
                .collect(),
        )),
    };
    ClientSnapshot {
        connection_generation: Some(ConnectionGeneration(1)),
        connection_status: ConnectionStatus::Connected,
        nodes: vec![
            NodeSnapshot {
                identity: Some(source(1)),
                name: "raw".into(),
                media_name: "pixels".into(),
                media_class: "Data/Source".into(),
                ..Default::default()
            },
            NodeSnapshot {
                identity: Some(source(2)),
                name: "flux".into(),
                media_name: "pyramid-pupil-flux".into(),
                media_class: "Data/Source".into(),
                ..Default::default()
            },
        ],
        observations: [
            (ViewBinding::Source, source(1)),
            (ViewBinding::Flux, source(2)),
        ]
        .into_iter()
        .map(|(role, source)| ObservationSnapshot {
            id: ObservationId::new("pwfs", role),
            kind: ObservationKind::NdArray,
            source,
            state: ObservationState::Established,
        })
        .collect(),
        ndarray_frames: [(source(1), pixels.clone()), (source(2), flux.clone())].into(),
        ndarray_observation_groups: [(
            "pwfs".into(),
            NdArrayObservationGroup {
                frames: vec![pixels, flux],
            },
        )]
        .into(),
        ndarray_observation_group_views: ["pwfs".into()].into(),
        ..Default::default()
    }
}
fn pixels(snapshot: &ClientSnapshot) -> &NdArrayFrameSnapshot {
    snapshot.ndarray_frame(source(1)).unwrap()
}

#[test]
fn native_pyramid_flux_requires_exact_group_and_preserves_owner_f64_values() {
    let now = Instant::now();
    let mut data = NativePyramidData::new(layout(), binding());
    let original = snapshot(7);
    data.update_at(&original, "pwfs", Some(source(1)), now);
    assert_eq!(
        data.values_at(pixels(&original), now),
        Some([16_777_217., 0., 41., 700.])
    );
    assert!(
        data.admitted_group_frame(original.ndarray_observation_group("pwfs").unwrap())
            .is_some()
    );
    let mut latest = pixels(&original).clone();
    latest.sample_revision += 1;
    latest.header.as_mut().unwrap().sequence += 1;
    assert!(data.values_at(&latest, now).is_none());
    assert_eq!(
        data.retained_frame(&latest, now).unwrap().sample_revision,
        7
    );
    // DISCONT describes a preceding gap, not corruption of this complete pair.
    let mut next = snapshot(8);
    for frame in &mut next
        .ndarray_observation_groups
        .get_mut("pwfs")
        .unwrap()
        .frames
    {
        frame.header.as_mut().unwrap().discontinuity = true;
    }
    next.ndarray_frames.clear();
    data.update_at(&next, "pwfs", Some(source(1)), now);
    assert!(data.pair.is_some());
}

#[test]
fn missing_partial_mismatched_or_corrupt_pyramid_products_clear_all_values() {
    let now = Instant::now();
    for failure in 0..20 {
        let mut data = NativePyramidData::new(layout(), binding());
        let original = snapshot(7);
        data.update_at(&original, "pwfs", Some(source(1)), now);
        let mut broken = snapshot(8);
        let group = broken.ndarray_observation_groups.get_mut("pwfs").unwrap();
        match failure {
            0 => {
                group.frames.pop();
            }
            1 => group.frames[1].header.as_mut().unwrap().sequence += 1,
            2 => {
                group.frames[1]
                    .header
                    .as_mut()
                    .unwrap()
                    .timestamp_nanoseconds = Some(999)
            }
            3 => group.frames[1].header.as_mut().unwrap().corrupted = true,
            4 => group.frames[1].header = None,
            5 => {
                group.frames[1]
                    .header
                    .as_mut()
                    .unwrap()
                    .timestamp_nanoseconds = None
            }
            6 => group.frames[1].schema = "mean-flux".into(),
            7 => group.frames[1].columns = 1,
            8 => group.frames[1].element_type = NdArrayElementType::F32Le,
            9 => group.frames[1].native_rank = 2,
            10 => group.frames[1].layout = NdArrayLayout::ColumnMajor,
            11 => {
                group.frames[1].bytes = Arc::new(SampleBytes::new(
                    [1., 2., f64::NAN, 4.]
                        .into_iter()
                        .flat_map(f64::to_le_bytes)
                        .collect(),
                ))
            }
            12 => {
                group.frames[1].bytes = Arc::new(SampleBytes::new(
                    [1., 2., -1., 4.]
                        .into_iter()
                        .flat_map(f64::to_le_bytes)
                        .collect(),
                ))
            }
            13 => {
                group.frames[1].bytes = Arc::new(SampleBytes::new(
                    [1., 2., 3.5, 4.]
                        .into_iter()
                        .flat_map(f64::to_le_bytes)
                        .collect(),
                ))
            }
            14 => group.frames[1].bytes = Arc::new(SampleBytes::new(vec![0; 31])),
            15 => group.frames[0].element_type = NdArrayElementType::F32Le,
            16 => group.frames[0].layout = NdArrayLayout::ColumnMajor,
            17 => group.frames[0].schema = "other-pixels".into(),
            18 => broken.ndarray_observation_groups.clear(),
            _ => broken.ndarray_observation_group_views.clear(),
        }
        data.update_at(&broken, "pwfs", Some(source(1)), now);
        assert!(
            data.values_at(pixels(&broken), now).is_none(),
            "failure {failure}"
        );
        assert!(data.retained_frame(pixels(&broken), now).is_none());
        assert!(pixels(&broken).validate().is_ok()); // independent raw pixels remain owned
    }
}

#[test]
fn native_pyramid_retains_coherent_pairs_between_ten_hz_acquisitions() {
    let now = Instant::now();
    let original = snapshot(7);
    let mut data = NativePyramidData::new(layout(), binding());
    data.update_at(&original, "pwfs", Some(source(1)), now);
    for millis in [33, 66, 67, 99, 100, 1000] {
        let at = now + Duration::from_millis(millis);
        data.update_at(&original, "pwfs", Some(source(1)), at);
        assert_eq!(
            data.values_at(pixels(&original), at),
            Some([16_777_217., 0., 41., 700.])
        );
        assert!(
            data.admitted_group_frame(original.ndarray_observation_group("pwfs").unwrap())
                .is_some()
        );
    }
    let next = snapshot(8);
    let at = now + Duration::from_millis(1100);
    data.update_at(&next, "pwfs", Some(source(1)), at);
    assert_eq!(data.pair.as_ref().unwrap().pixels.sample_revision, 8);
    assert!(data.values_at(pixels(&original), at).is_none());
    assert!(
        data.values_at(pixels(&next), at + Duration::from_millis(99))
            .is_some()
    );
}

#[test]
fn native_pyramid_unmatched_detector_progress_expires_without_renewal_or_revival() {
    let now = Instant::now();
    let original = snapshot(7);
    let mut data = NativePyramidData::new(layout(), binding());
    data.update_at(&original, "pwfs", Some(source(1)), now);
    let mut pending = original.clone();
    pending
        .ndarray_frames
        .insert(source(1), pixels(&snapshot(8)).clone());
    let first_progress = now + Duration::from_millis(500);
    data.update_at(&pending, "pwfs", Some(source(1)), first_progress);
    assert!(data.values_at(pixels(&original), first_progress).is_some());
    assert!(data.values_at(pixels(&pending), first_progress).is_none());
    assert_eq!(
        data.retained_frame(pixels(&pending), first_progress)
            .unwrap()
            .sample_revision,
        7
    );
    let grace = Duration::from_millis(66);
    // A newer unmatched acquisition and repaints cannot renew the first grace.
    pending
        .ndarray_frames
        .insert(source(1), pixels(&snapshot(9)).clone());
    for millis in [33, 66] {
        let at = first_progress + Duration::from_millis(millis);
        data.update_at(&pending, "pwfs", Some(source(1)), at);
        assert!(data.values_at(pixels(&original), at).is_some());
    }
    let expired = first_progress + grace + Duration::from_nanos(1);
    assert!(data.values_at(pixels(&original), expired).is_none());
    data.update_at(&pending, "pwfs", Some(source(1)), expired);
    assert!(data.pair.is_none());
    data.update_at(&original, "pwfs", Some(source(1)), expired);
    assert!(data.pair.is_none());
    data.update_at(&snapshot(9), "pwfs", Some(source(1)), expired);
    assert!(data.pair.is_some());
}

#[test]
fn native_pyramid_complete_replacement_starts_a_new_unmatched_progress_grace() {
    let now = Instant::now();
    let original = snapshot(7);
    let mut data = NativePyramidData::new(layout(), binding());
    data.update_at(&original, "pwfs", Some(source(1)), now);
    let mut pending = original.clone();
    pending
        .ndarray_frames
        .insert(source(1), pixels(&snapshot(8)).clone());
    data.update_at(
        &pending,
        "pwfs",
        Some(source(1)),
        now + Duration::from_millis(100),
    );
    let next = snapshot(8);
    data.update_at(
        &next,
        "pwfs",
        Some(source(1)),
        now + Duration::from_millis(140),
    );
    let mut pending = next.clone();
    pending
        .ndarray_frames
        .insert(source(1), pixels(&snapshot(9)).clone());
    data.update_at(
        &pending,
        "pwfs",
        Some(source(1)),
        now + Duration::from_millis(200),
    );
    assert!(
        data.values_at(pixels(&next), now + Duration::from_millis(266))
            .is_some()
    );
    assert!(
        data.values_at(pixels(&next), now + Duration::from_millis(267))
            .is_none()
    );
}

#[test]
fn native_pyramid_invalidations_replacement_and_hide_do_not_revive_old_pairs() {
    let now = Instant::now();
    let original = snapshot(7);
    for boundary in 0..6 {
        let mut data = NativePyramidData::new(layout(), binding());
        data.update_at(&original, "pwfs", Some(source(1)), now);
        let mut changed = snapshot(8);
        match boundary {
            0 => changed.nodes[1].identity.as_mut().unwrap().object_serial = Some(999),
            1 => changed.observations[1].state = ObservationState::Stale,
            2 => changed.connection_status = ConnectionStatus::Disconnected,
            3 => {
                changed
                    .ndarray_frames
                    .get_mut(&source(2))
                    .unwrap()
                    .header
                    .as_mut()
                    .unwrap()
                    .corrupted = true
            }
            4 => {
                changed
                    .ndarray_frames
                    .get_mut(&source(1))
                    .unwrap()
                    .header
                    .as_mut()
                    .unwrap()
                    .sequence = 0
            }
            _ => changed.connection_generation = Some(ConnectionGeneration(2)),
        }
        data.update_at(&changed, "pwfs", Some(source(1)), now);
        assert!(data.pair.is_none(), "boundary {boundary}");
    }
    let mut data = NativePyramidData::new(layout(), binding());
    data.update_at(&original, "pwfs", Some(source(1)), now);
    let mut intents = Vec::new();
    data.request_observations("pwfs", &mut intents);
    data.hide("pwfs", &mut intents);
    assert_eq!(intents.len(), 2);
    assert!(
        matches!(&intents[0],ClientIntent::RequestObservation { observation,kind:ObservationKind::NdArray,.. } if observation.binding==ViewBinding::Flux)
    );
    assert!(
        matches!(&intents[1],ClientIntent::StopObservation { observation,kind:ObservationKind::NdArray } if observation.binding==ViewBinding::Flux)
    );
    assert!(data.pair.is_none());
    data.update_at(&original, "pwfs", Some(source(1)), now);
    assert!(data.pair.is_none());
    data.update_at(&snapshot(8), "pwfs", Some(source(1)), now);
    assert!(data.pair.is_some());
    data.update_at(&original, "pwfs", Some(source(1)), now);
    assert!(data.pair.is_none());
}

#[test]
fn native_pyramid_summary_uses_valid_flux_without_a_matching_exposure() {
    let now = Instant::now();
    let mut data = NativePyramidData::new(layout(), binding());
    let mut snapshot = snapshot(7);
    snapshot.ndarray_observation_groups.clear();
    snapshot
        .ndarray_frames
        .get_mut(&source(2))
        .unwrap()
        .header
        .as_mut()
        .unwrap()
        .sequence += 1;
    data.update_at(&snapshot, "pwfs", Some(source(1)), now);
    assert_eq!(
        data.summary_values(pixels(&snapshot)),
        Some([16_777_217., 0., 41., 700.])
    );
    assert!(data.values_at(pixels(&snapshot), now).is_none());

    snapshot.observations[1].state = ObservationState::Stale;
    data.update_at(&snapshot, "pwfs", Some(source(1)), now);
    assert!(data.summary_values(pixels(&snapshot)).is_none());
}

#[test]
fn native_pyramid_readout_cards_are_bound_optional_and_never_measure_raw_pixels() {
    let context = egui::Context::default();
    let spec = OverlaySpec::PyramidWavefrontSensor(PyramidWavefrontSensorOverlay {
        instrument: None,
        id: "pyramid".into(),
        native_layout: Some(layout()),
        native_flux: Some(binding()),
        regions: None,
        flux: None,
        egui: None,
    });
    let mut overlay = crate::view_panel::wfs_overlay::WfsOverlay::new(
        spec,
        std::rc::Rc::new(std::cell::OnceCell::new()),
    );
    let snapshot = snapshot(7);
    overlay.update(&snapshot, "pwfs", Some(source(1)));
    fn texts(output: &egui::FullOutput) -> Vec<String> {
        output
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Text(text) => Some(text.galley.text().to_owned()),
                _ => None,
            })
            .collect()
    }
    let output = context.run_test_ui(egui::RawInput::default(), |ui| {
        overlay.show_measurement_settings(ui);
        overlay.show_summary(ui, pixels(&snapshot), None);
    });
    let labels = texts(&output);
    for label in [
        "Pupil 1 flux",
        "Pupil 2 flux",
        "Pupil 3 flux",
        "Pupil 4 flux",
        "16777217",
        "700",
    ] {
        assert!(
            labels.iter().any(|text| text.contains(label)),
            "missing {label}"
        );
    }
    let mut stale = snapshot.clone();
    stale.observations[1].state = ObservationState::Stale;
    overlay.update(&stale, "pwfs", Some(source(1)));
    let output = context.run_test_ui(egui::RawInput::default(), |ui| {
        overlay.show_summary(ui, pixels(&snapshot), None)
    });
    assert_eq!(
        texts(&output)
            .iter()
            .filter(|text| text.as_str() == "—")
            .count(),
        4
    );
    let OverlaySpec::PyramidWavefrontSensor(spec) = &mut overlay.spec else {
        unreachable!()
    };
    spec.native_flux = None;
    overlay.native_pyramid = None;
    let output = context.run_test_ui(egui::RawInput::default(), |ui| {
        overlay.show_measurement_settings(ui);
        assert_eq!(overlay.summary_size(ui, ui.available_width()).0, 0.);
    });
    assert!(texts(&output).iter().any(|text| text == "Unavailable"));
}

#[test]
fn native_pupil_hover_uses_published_flux_and_keeps_pixel_coordinates() {
    let context = egui::Context::default();
    context.global_style_mut(|style| style.interaction.tooltip_delay = 0.);
    let flux = NativePyramidData::new(layout(), binding());
    let snapshot = snapshot(7);
    let mut pointer = None;
    let mut text = String::new();
    fn collect(shape: &egui::Shape, text: &mut String) {
        match shape {
            egui::Shape::Text(value) => text.push_str(value.galley.text()),
            egui::Shape::Vec(values) => {
                for value in values {
                    collect(value, text);
                }
            }
            _ => {}
        }
    }
    for step in 0..3 {
        let output = context.run_test_ui(
            egui::RawInput {
                time: Some(step as f64),
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(900., 600.),
                )),
                events: pointer.map(egui::Event::PointerMoved).into_iter().collect(),
                ..Default::default()
            },
            |ui| {
                let response = ui.allocate_response(egui::vec2(224., 224.), egui::Sense::hover());
                pointer = Some(response.rect.min + egui::vec2(28., 28.));
                let hovered = super::super::paint_native(
                    ui,
                    &response,
                    crate::array_display::Viewport::FULL,
                    &layout(),
                    &super::super::PyramidPresentation::new(None),
                    pixels(&snapshot),
                    Some(([16_777_217., 0., 41., 700.], flux.units())),
                );
                if step > 0 {
                    assert!(hovered);
                }
            },
        );
        text.clear();
        for shape in &output.shapes {
            collect(&shape.shape, &mut text);
        }
    }
    assert!(text.contains("Pupil 1"), "{text}");
    assert!(text.contains("Flux"), "{text}");
    assert!(text.contains("16777217"), "{text}");
    assert!(text.contains("ADU per exposure"), "{text}");
    assert!(text.contains("(0, 0)"), "{text}");
}

#[test]
fn invalid_native_flux_keeps_the_latest_raw_image_displayed() {
    use crate::operator_view::{NdArrayView, OperatorViewSpec};
    use crate::view_panel::ViewPanel;
    let mut panel = ViewPanel::new(OperatorViewSpec::NdArray(NdArrayView {
        detector_max_adu: None,
        plane_name: None,
        expected_schema: None,
        id: "pwfs".into(),
        title: "Raw pyramid".into(),
        group: None,
        overlay: Some("pyramid".into()),
        source: SourceBinding {
            optical_classification: None,
            trigger_state: None,
            node_name: "raw".into(),
            media_name: "pixels".into(),
        },
        egui: None,
        ratatui: None,
    }));
    panel.set_overlay(crate::view_panel::wfs_overlay::WfsOverlay::new(
        OverlaySpec::PyramidWavefrontSensor(PyramidWavefrontSensorOverlay {
            instrument: None,
            id: "pyramid".into(),
            native_layout: Some(layout()),
            native_flux: Some(binding()),
            regions: None,
            flux: None,
            egui: None,
        }),
        std::rc::Rc::new(std::cell::OnceCell::new()),
    ));
    panel.ndarray_mut().configured_source_locked = true;
    let context = egui::Context::default();
    for invalid in [false, true] {
        let mut snapshot = snapshot(if invalid { 8 } else { 7 });
        if invalid {
            snapshot
                .ndarray_observation_groups
                .get_mut("pwfs")
                .unwrap()
                .frames[1]
                .header
                .as_mut()
                .unwrap()
                .corrupted = true;
        }
        panel.update(&snapshot);
        let mut intents = Vec::new();
        context.run_test_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(800., 600.),
                )),
                ..Default::default()
            },
            |ui| panel.show(ui, &snapshot, false, false, &mut intents),
        );
        assert_eq!(
            panel.displayed_ndarray_sample(),
            Some((source(1), pixels(&snapshot).header.unwrap()))
        );
        assert_eq!(
            panel
                .overlay()
                .unwrap()
                .native_pyramid
                .as_ref()
                .unwrap()
                .pair
                .is_none(),
            invalid
        );
    }
}

#[test]
fn live_pupil_summary_fits_reserved_height_at_narrow_width() {
    let spec = OverlaySpec::PyramidWavefrontSensor(PyramidWavefrontSensorOverlay {
        instrument: None,
        id: "pyramid".into(),
        native_layout: Some(layout()),
        native_flux: Some(binding()),
        regions: None,
        flux: None,
        egui: None,
    });
    let mut overlay = crate::view_panel::wfs_overlay::WfsOverlay::new(
        spec,
        std::rc::Rc::new(std::cell::OnceCell::new()),
    );
    let mut snapshot = snapshot(7);
    snapshot.ndarray_frames.get_mut(&source(2)).unwrap().bytes = Arc::new(SampleBytes::new(
        [4_511_000_f64; 4]
            .into_iter()
            .flat_map(f64::to_le_bytes)
            .collect(),
    ));
    overlay.update(&snapshot, "pwfs", Some(source(1)));
    let panel = crate::view_panel::ViewPanel::new(crate::operator_view::OperatorViewSpec::NdArray(
        crate::operator_view::NdArrayView {
            detector_max_adu: None,
            plane_name: None,
            expected_schema: None,
            id: "pwfs".into(),
            title: "Raw pyramid".into(),
            group: None,
            overlay: Some("pyramid".into()),
            source: SourceBinding {
                optical_classification: None,
                trigger_state: None,
                node_name: "raw".into(),
                media_name: "pixels".into(),
            },
            egui: None,
            ratatui: None,
        },
    ));
    let details = panel.details();
    let image_context = crate::view_panel::PixelPanelContext {
        panel_id: egui::Id::unique("live-pyramid-summary"),
        details: &details,
    };
    for width in [118.0, 248.0, 480.0] {
        for font_scale in [1.0, 1.4] {
            let context = egui::Context::default();
            context.global_style_mut(|style| {
                for font in style.text_styles.values_mut() {
                    font.size *= font_scale;
                }
            });
            let mut display = crate::array_display::ArrayDisplay::new(
                crate::operator_view::ScalarColormap::Grayscale,
            );
            let mut reserved = egui::Rect::NOTHING;
            let output = context.run_test_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(width, 1000.),
                    )),
                    ..Default::default()
                },
                |ui| {
                    reserved = ui.available_rect_before_wrap();
                    image_context
                        .show_display(ui, &mut display, Some(&overlay), pixels(&snapshot), false)
                        .unwrap()
                        .expect("detector image");
                },
            );
            let shares: Vec<_> = output
                .shapes
                .iter()
                .filter_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) if text.galley.text() == "25.0% total" => {
                        Some(egui::Rect::from_min_size(text.pos, text.galley.size()))
                    }
                    _ => None,
                })
                .collect();
            assert_eq!(shares.len(), 4, "missing percentages at width {width}");
            for share in shares {
                assert!(
                    share.bottom() <= reserved.bottom() + 0.1,
                    "percentage below reserved summary at width {width}, font scale {font_scale}: {share:?} vs {reserved:?}"
                );
                // At enlarged fonts a card may exceed a panel narrower than its minimum width.
                if width >= 248.0 || font_scale == 1.0 {
                    assert!(
                        share.right() <= reserved.right() + 0.1,
                        "percentage outside panel at width {width}: {share:?} vs {reserved:?}"
                    );
                }
            }
            assert_eq!(output.shapes.iter().filter(|shape| matches!(&shape.shape, egui::Shape::Text(text) if text.galley.text() == "4511000")).count(), 4);
        }
    }
}
