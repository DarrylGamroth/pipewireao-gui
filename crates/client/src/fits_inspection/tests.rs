use super::*;
use crate::array_display::ScalarFrame;
use crate::test_ui::HeadlessContext as _;

fn dataset(shape: &[usize]) -> InspectionDataset {
    InspectionDataset {
        index: 0,
        name: "Primary HDU".into(),
        shape: shape.to_vec(),
        units: Some("rad".into()),
        source_type: "F64".into(),
        attributes: Default::default(),
        header: Vec::new(),
    }
}

#[test]
fn file_inspection_resolves_saved_palette_from_the_current_configuration() {
    use crate::operator_view::ColormapCatalog;
    use std::sync::Arc;

    const YAML: &str = "schema_version: 1\ncolormap:\n- id: file-palette\n  name: File palette\n  colors: [[0,0,0], [255,0,0]]\n";
    let mut catalog = ColormapCatalog::default();
    catalog.append_yaml(YAML).unwrap();
    let mut panel = FitsInspectionPanel::new();
    panel.set_colormaps(Arc::new(catalog.clone()));
    panel.set_datasets("local.fits".into(), vec![dataset(&[2])]);
    panel
        .adopt_array(InspectionArray::new(dataset(&[2]), vec![1., 2.]).unwrap())
        .unwrap();
    let mut saved = panel.presentation();
    saved.colormap = catalog.resolve("file-palette").unwrap();
    panel.restore_presentation(&saved);
    assert_eq!(panel.presentation().colormap.id(), "file-palette");
    assert_eq!(
        crate::colormap::sample(255, &panel.presentation().colormap),
        egui::Color32::RED
    );

    let mut replacement = ColormapCatalog::default();
    replacement
        .append_yaml(&YAML.replace("[255,0,0]", "[0,255,0]"))
        .unwrap();
    panel.set_colormaps(Arc::new(replacement));
    assert_eq!(panel.presentation().colormap.id(), "file-palette");
    assert_eq!(
        crate::colormap::sample(255, &panel.presentation().colormap),
        egui::Color32::GREEN
    );
    assert_eq!(panel.array.as_ref().unwrap().value(1), 2.);
    panel.set_colormaps(Default::default());
    assert_eq!(panel.presentation().colormap, ScalarColormap::Grayscale);
}

#[test]
fn owned_fits_plane_preserves_axes_and_nonfinite_samples() {
    let array = InspectionArray::new(
        dataset(&[2, 3]),
        vec![11., 21., 12., 22., f64::NAN, f64::INFINITY],
    )
    .unwrap();
    assert_eq!((array.columns(), array.rows()), (2, 3));
    assert_eq!(array.validate().unwrap(), 6);
    assert_eq!(
        (
            array.value(0),
            array.value(1),
            array.value(2),
            array.value(3)
        ),
        (11., 21., 12., 22.)
    );
    assert!(array.value(4).is_nan());
    assert!(array.value(5).is_infinite());
    assert!(array.node_identity().is_none());
    assert!(array.sample_header().is_none());
    assert!(array.ndarray_schema().is_none());
    let vector = InspectionArray::new(dataset(&[3]), vec![1., 2., 3.]).unwrap();
    assert!(vector.is_vector());
    assert_eq!(vector.fits_export().unwrap().array.shape, [3]);
    let row_image = InspectionArray::new(dataset(&[3, 1]), vec![1., 2., 3.]).unwrap();
    assert!(!row_image.is_vector());
    assert_eq!(row_image.fits_export().unwrap().array.shape, [1, 3]);
    assert_eq!((vector.columns(), vector.rows()), (3, 1));
}

#[test]
fn higher_axis_selection_preserves_first_axis_fast_planes_and_revision() {
    let mut array =
        InspectionArray::new(dataset(&[2, 3, 2, 2]), (0..24).map(f64::from).collect()).unwrap();
    let initial = array.sample_revision();
    array.set_coordinate(2, 1).unwrap();
    array.set_coordinate(3, 1).unwrap();
    assert_eq!(array.coordinates(), [1, 1]);
    assert_eq!((array.value(0), array.value(5)), (18., 23.));
    assert_eq!(array.validate().unwrap(), 6);
    assert_ne!(array.sample_revision(), initial);
    let revision = array.sample_revision();
    array.set_coordinate(2, 1).unwrap();
    assert_eq!(revision, array.sample_revision());
    assert!(array.set_coordinate(2, 2).is_err());
    assert!(array.set_coordinate(1, 0).is_err());
    assert_eq!(array.value(0), 18.);
}

#[test]
fn inconsistent_empty_and_oversized_owned_arrays_are_rejected() {
    for shape in [vec![], vec![0], vec![usize::MAX, 2], vec![33_554_433]] {
        assert!(InspectionArray::new(dataset(&shape), Vec::new()).is_err());
    }
    assert!(InspectionArray::new(dataset(&[2, 3]), vec![0.; 5]).is_err());
    assert!(InspectionArray::new(dataset(&[1; 9]), vec![0.]).is_err());
}

#[test]
fn local_panel_presentation_and_read_actions_never_create_rtc_bindings() {
    let mut panel = FitsInspectionPanel::new();
    let saved = panel.presentation();
    assert_eq!(
        saved.measurements.scope,
        crate::array_display::MeasurementScope::WholeImage
    );
    assert_eq!(saved.measurements.selected.len(), 5);
    panel.set_datasets("local matrix.fits".into(), vec![dataset(&[2, 3])]);
    panel.begin_loading(0);
    panel
        .adopt_array(InspectionArray::new(dataset(&[2, 3]), vec![1., 2., 3., 4., 5., 6.]).unwrap())
        .unwrap();
    let context = egui::Context::default();
    let output = context.run_test_ui(egui::RawInput::default(), |ui| {
        assert!(panel.show_content(ui, PanelContent::Settings).is_empty());
    });
    let text = output
        .shapes
        .iter()
        .filter_map(|shape| match &shape.shape {
            egui::Shape::Text(text) => Some(text.galley.text().to_owned()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert!(text.contains("Local file"));
    assert!(text.contains("local matrix.fits"));
    assert!(text.contains("Histogram"));
    for absent in [
        "RTC",
        "Node ID",
        "Header sequence",
        "Timestamp",
        "Array schema",
    ] {
        assert!(!text.contains(absent), "{text}");
    }
    panel.begin_open();
    assert!(panel.array.is_none());
    assert!(panel.filename.is_none());
    assert!(panel.datasets.is_empty());
    let mut restored = FitsInspectionPanel::new();
    assert!(restored.restore_presentation(&saved));
    assert!(restored.array.is_none());
    assert!(restored.filename.is_none());
    assert_eq!(restored.presentation(), saved);
}

#[test]
fn file_action_requires_interaction_and_busy_controls_do_not_emit_actions() {
    let context = egui::Context::default();
    let mut panel = FitsInspectionPanel::new();
    let output = context.run_test_ui(egui::RawInput::default(), |ui| {
        assert!(panel.show_content(ui, PanelContent::Display).is_empty());
    });
    assert!(!output.shapes.iter().any(|shape| matches!(&shape.shape,
        egui::Shape::Text(text) if text.galley.text() == "Open FITS…")));
    let output = context.run_test_ui(egui::RawInput::default(), |ui| {
        assert!(panel.show_content(ui, PanelContent::Settings).is_empty());
    });
    let button = output
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.text() == "Open FITS…" => {
                Some(text.pos + text.galley.rect.center().to_vec2())
            }
            _ => None,
        })
        .unwrap();
    let mut actions = Vec::new();
    let events = vec![
        egui::Event::PointerMoved(button),
        egui::Event::PointerButton {
            pos: button,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: Default::default(),
        },
        egui::Event::PointerButton {
            pos: button,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: Default::default(),
        },
    ];
    let _ = context.run_test_ui(
        egui::RawInput {
            events: events.clone(),
            ..Default::default()
        },
        |ui| actions = panel.show_content(ui, PanelContent::Settings),
    );
    assert_eq!(actions, [InspectionAction::OpenFile]);
    panel.begin_open();
    let _ = context.run_test_ui(
        egui::RawInput {
            events,
            ..Default::default()
        },
        |ui| actions = panel.show_content(ui, PanelContent::Settings),
    );
    assert!(actions.is_empty());
}

#[test]
fn adopted_read_refreshes_metadata_and_resets_geometry_before_settings_render() {
    let mut panel = FitsInspectionPanel::new();
    panel.set_datasets("changed.fits".into(), vec![dataset(&[100, 100])]);
    let mut saved = panel.presentation();
    saved.viewport_dimensions = Some([100, 100]);
    saved.viewport = crate::array_display::Viewport {
        min_x: 0.5,
        min_y: 0.5,
        max_x: 1.,
        max_y: 1.,
    };
    saved.query_region = Some(crate::array_display::QueryRegion {
        min_x: 80,
        min_y: 80,
        max_x: 90,
        max_y: 90,
    });
    panel.restore_presentation(&saved);
    panel.begin_loading(0);
    let mut fresh = dataset(&[2, 3]);
    fresh.units = Some("nm".into());
    panel
        .adopt_array(InspectionArray::new(fresh, vec![0.; 6]).unwrap())
        .unwrap();
    assert_eq!(panel.datasets[0].shape, [2, 3]);
    assert_eq!(panel.datasets[0].units.as_deref(), Some("nm"));
    let presentation = panel.presentation();
    assert_eq!(presentation.viewport, crate::array_display::Viewport::FULL);
    assert_eq!(presentation.viewport_dimensions, Some([2, 3]));
    assert!(presentation.query_region.is_none());
}

#[test]
fn fits_open_button_fills_the_same_settings_column_as_hdu() {
    for width in [240.0, 600.0] {
        let context = egui::Context::default();
        let mut panel = FitsInspectionPanel::new();
        panel.set_datasets("matrix.fits".into(), vec![dataset(&[2, 3])]);
        panel.begin_loading(0);
        panel
            .adopt_array(InspectionArray::new(dataset(&[2, 3]), vec![0.; 6]).unwrap())
            .unwrap();
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(width, 900.),
            )),
            ..Default::default()
        };
        let _ = context.run_test_ui(input.clone(), |ui| {
            panel.show_content(ui, PanelContent::Settings);
        });
        let output = context.run_test_ui(input, |ui| {
            panel.show_content(ui, PanelContent::Settings);
        });
        let control_rect = |label: &str| {
            let center = output
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) if text.galley.text() == label => {
                        Some(text.pos + text.galley.rect.center().to_vec2())
                    }
                    _ => None,
                })
                .unwrap_or_else(|| panic!("missing {label}"));
            output
                .shapes
                .iter()
                .filter_map(|shape| match &shape.shape {
                    egui::Shape::Rect(rect) if rect.rect.contains(center) => Some(rect.rect),
                    _ => None,
                })
                .min_by(|a, b| a.area().total_cmp(&b.area()))
                .unwrap()
        };
        let text_left = |label: &str| {
            output
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) if text.galley.text() == label => Some(text.pos.x),
                    _ => None,
                })
                .unwrap()
        };
        assert!(
            (text_left("Open FITS…") - text_left("Primary HDU")).abs() < 1.,
            "button text must align with HDU at width {width}"
        );
        let button = control_rect("Open FITS…");
        let hdu = control_rect("Primary HDU");
        assert!(
            (button.left() - hdu.left()).abs() < 1.,
            "{width}: {button:?} != {hdu:?}"
        );
        assert!(
            (button.right() - hdu.right()).abs() < 1.,
            "{width}: {button:?} != {hdu:?}"
        );
    }
}

#[test]
fn short_fits_settings_scroll_to_the_measurement_checklist() {
    let context = egui::Context::default();
    context.global_style_mut(|style| style.animation_time = 0.0);
    let mut panel = FitsInspectionPanel::new();
    panel.set_datasets("matrix.fits".into(), vec![dataset(&[2, 3])]);
    panel.begin_loading(0);
    panel
        .adopt_array(InspectionArray::new(dataset(&[2, 3]), vec![0.; 6]).unwrap())
        .unwrap();
    let mut render = |events| {
        context.run_test_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(320., 260.),
                )),
                events,
                ..Default::default()
            },
            |ui| {
                panel.show_content(ui, PanelContent::Settings);
            },
        )
    };
    let visible_center = |output: &egui::FullOutput, label: &str| {
        output.shapes.iter().find_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.text() == label => {
                let center = text.pos + text.galley.rect.center().to_vec2();
                shape.clip_rect.contains(center).then_some(center)
            }
            _ => None,
        })
    };
    let scroll_down = || {
        vec![
            egui::Event::PointerMoved(egui::pos2(160., 200.)),
            egui::Event::MouseWheel {
                source: egui::MouseWheelSource::Wheel,
                unit: egui::MouseWheelUnit::Point,
                phase: egui::TouchPhase::Move,
                delta: egui::vec2(0., -600.),
                modifiers: Default::default(),
            },
        ]
    };
    let _ = render(vec![]);
    render(scroll_down());
    let output = render(vec![]);
    let header =
        visible_center(&output, "Measurements").expect("wheel scrolling reaches Measurements");
    let mut events = vec![egui::Event::PointerMoved(header)];
    for pressed in [true, false] {
        events.push(egui::Event::PointerButton {
            pos: header,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        });
    }
    render(events);
    render(vec![]);
    render(scroll_down());
    let output = render(vec![]);
    assert!(
        visible_center(&output, "RMS").is_some(),
        "wheel scrolling must reach the checklist"
    );
}

#[test]
fn empty_image_uses_one_generic_message_and_preserves_read_errors() {
    let mut panel = FitsInspectionPanel::new();
    let context = egui::Context::default();
    for error in [false, true] {
        if error {
            panel.set_error("FITS decode failed".into());
        }
        let output = context.run_test_ui(egui::RawInput::default(), |ui| {
            panel.show_content(ui, PanelContent::Display);
        });
        let text: Vec<_> = output
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Text(text) => Some(text.galley.text()),
                _ => None,
            })
            .collect();
        assert_eq!(
            text.iter()
                .filter(|text| **text == "Data unavailable")
                .count(),
            1
        );
        assert!(!text.contains(&"Awaiting data"));
        assert_eq!(text.contains(&"FITS decode failed"), error);
    }
}

#[test]
fn cube_axis_orders_map_view_and_export_to_physical_samples() {
    let mut array =
        InspectionArray::new(dataset(&[2, 3, 4]), (0..24).map(f64::from).collect()).unwrap();
    for axes @ [x, y, slice] in [
        [0, 1, 2],
        [0, 2, 1],
        [1, 0, 2],
        [1, 2, 0],
        [2, 0, 1],
        [2, 1, 0],
    ] {
        array.set_axes(axes).unwrap();
        assert_eq!(array.coordinates(), [0]);
        array.set_coordinate(2, 1).unwrap();
        let columns = [2, 3, 4][x];
        let rows = [2, 3, 4][y];
        assert_eq!(array.columns() as usize, columns);
        assert_eq!(array.rows() as usize, rows);
        let strides = [1, 2, 6];
        let expected: Vec<_> = (0..columns * rows)
            .map(|index| {
                (strides[slice] + (index % columns) * strides[x] + (index / columns) * strides[y])
                    as f64
            })
            .collect();
        assert_eq!(
            (0..array.validate().unwrap())
                .map(|index| array.value(index))
                .collect::<Vec<_>>(),
            expected
        );
        let export = array.fits_export().unwrap();
        assert_eq!(export.array.shape, [rows, columns]);
        assert_eq!(
            export.properties["axis_order"],
            serde_json::json!(axes.map(|axis| axis + 1))
        );
        assert_eq!(
            &export.array.bytes[..],
            expected
                .iter()
                .flat_map(|value| value.to_le_bytes())
                .collect::<Vec<_>>()
        );
    }
    assert!(array.set_axes([0, 0, 2]).is_err());
    assert_eq!(array.axes(), [2, 1, 0]);
}
