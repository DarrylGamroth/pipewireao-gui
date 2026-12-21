use super::*;
use crate::client::{
    ConnectionGeneration, NdArrayElementType, NdArrayFrameSnapshot, NdArrayLayout, NodeIdentity,
    SampleBytes, VideoFrameSnapshot, VideoPixelFormat,
};
use crate::test_ui::HeadlessContext as _;
use std::sync::Arc;

#[path = "settings_tests.rs"]
mod settings;

#[test]
fn image_help_reports_actual_query_and_reset_gestures() {
    for query in [false, true] {
        let context = egui::Context::default();
        let mut display = ArrayDisplay::new(ScalarColormap::Grayscale);
        display.query_enabled = query;
        let output = context.run_test_ui(egui::RawInput::default(), |ui| {
            display.show_controls_help(ui)
        });
        for label in [
            "Pan",
            "Zoom",
            "Reset levels",
            "Double-click colour bar",
            "Panel settings",
        ] {
            assert!(
                rendered_text_position(&output, label).is_some(),
                "missing {label}"
            );
        }
        assert_eq!(
            rendered_text_position(&output, "Query region").is_some(),
            query
        );
        assert_eq!(
            rendered_text_position(&output, "Reset view").is_some(),
            !query
        );
    }
}

fn source(object: u64) -> NodeIdentity {
    NodeIdentity::new(ConnectionGeneration(1), object)
}

fn gray8(width: u32, height: u32, pixels: Vec<u8>) -> VideoFrameSnapshot {
    VideoFrameSnapshot {
        metadata_records: Vec::new(),
        trigger_classification: None,
        optical_classification: None,
        acquisition: None,
        source: source(10),
        sample_revision: 1,
        header: None,
        width,
        height,
        format: VideoPixelFormat::Gray8,
        pixels: Arc::new(SampleBytes::new(pixels)),
    }
}

fn gray16(width: u32, height: u32, pixels: Vec<u16>) -> VideoFrameSnapshot {
    VideoFrameSnapshot {
        metadata_records: Vec::new(),
        trigger_classification: None,
        optical_classification: None,
        acquisition: None,
        source: source(10),
        sample_revision: 1,
        header: None,
        width,
        height,
        format: VideoPixelFormat::Gray16Le,
        pixels: Arc::new(SampleBytes::new(
            pixels.into_iter().flat_map(u16::to_le_bytes).collect(),
        )),
    }
}

fn rendered_text_position(output: &egui::FullOutput, label: &str) -> Option<egui::Pos2> {
    fn position(shape: &egui::Shape, label: &str) -> Option<egui::Pos2> {
        match shape {
            egui::Shape::Text(text) if text.galley.text() == label => {
                Some(text.pos + text.galley.rect.center().to_vec2())
            }
            egui::Shape::Vec(shapes) => shapes.iter().find_map(|shape| position(shape, label)),
            _ => None,
        }
    }
    output
        .shapes
        .iter()
        .find_map(|shape| position(&shape.shape, label))
}

fn rendered_text_left(output: &egui::FullOutput, label: &str) -> Option<f32> {
    fn left(shape: &egui::Shape, label: &str) -> Option<f32> {
        match shape {
            egui::Shape::Text(text) if text.galley.text() == label => {
                Some(text.pos.x + text.galley.rect.left())
            }
            egui::Shape::Vec(shapes) => shapes.iter().find_map(|shape| left(shape, label)),
            _ => None,
        }
    }
    output
        .shapes
        .iter()
        .find_map(|shape| left(&shape.shape, label))
}

fn rendered_text_positions(output: &egui::FullOutput, label: &str) -> Vec<egui::Pos2> {
    fn collect(shape: &egui::Shape, label: &str, positions: &mut Vec<egui::Pos2>) {
        match shape {
            egui::Shape::Text(text) if text.galley.text() == label => {
                positions.push(text.pos + text.galley.rect.center().to_vec2());
            }
            egui::Shape::Vec(shapes) => {
                for shape in shapes {
                    collect(shape, label, positions);
                }
            }
            _ => {}
        }
    }
    let mut positions = Vec::new();
    for shape in &output.shapes {
        collect(&shape.shape, label, &mut positions);
    }
    positions
}

fn settings_frame(
    context: &egui::Context,
    display: &mut ArrayDisplay,
    frame: Option<&dyn ScalarFrame>,
    size: egui::Vec2,
    click: Option<egui::Pos2>,
) -> egui::FullOutput {
    let mut events = Vec::new();
    if let Some(pos) = click {
        events.push(egui::Event::PointerMoved(pos));
        for pressed in [true, false] {
            events.push(egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            });
        }
    }
    settings_input(context, display, frame, size, events)
}

fn settings_input(
    context: &egui::Context,
    display: &mut ArrayDisplay,
    frame: Option<&dyn ScalarFrame>,
    size: egui::Vec2,
    events: Vec<egui::Event>,
) -> egui::FullOutput {
    context.run_test_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
            events,
            ..Default::default()
        },
        |ui| {
            display.show_display_settings(ui, frame);
            display.show_measurements(ui, false, |_| {});
            display.show_export_settings(ui, frame);
            display.show_metadata(ui, frame, None);
        },
    )
}

fn pointer_click(position: egui::Pos2, button: egui::PointerButton) -> Vec<egui::Event> {
    let mut events = vec![egui::Event::PointerMoved(position)];
    for pressed in [true, false] {
        events.push(egui::Event::PointerButton {
            pos: position,
            button,
            pressed,
            modifiers: egui::Modifiers::NONE,
        });
    }
    events
}

fn number_input(value: &str) -> Vec<egui::Event> {
    vec![
        egui::Event::Text(value.into()),
        egui::Event::Key {
            key: egui::Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        },
    ]
}

fn image_frame(
    context: &egui::Context,
    display: &mut ArrayDisplay,
    frame: &dyn ScalarFrame,
    events: Vec<egui::Event>,
) -> (egui::FullOutput, egui::Rect) {
    image_frame_at_size(context, display, frame, events, egui::vec2(900.0, 700.0))
}

#[test]
fn matching_live_tiles_share_texture_until_the_last_view_releases_it() {
    let context = egui::Context::default();
    let frame = gray8(2, 2, vec![0, 1, 2, 3]);
    let mut left = ArrayDisplay::new(ScalarColormap::Viridis);
    let mut right = ArrayDisplay::new(ScalarColormap::Viridis);
    // The ordinary headless paint helper clears texture deltas.
    let paint = |display: &mut ArrayDisplay| {
        context.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(900.0, 700.0),
                )),
                ..Default::default()
            },
            |ui| {
                display.show(ui, &frame, true).unwrap();
            },
        )
    };
    paint(&mut left).textures_delta.clear();
    let id = left.texture.as_ref().unwrap().id();
    let mut output = paint(&mut right);
    assert!(Arc::ptr_eq(
        left.texture.as_ref().unwrap(),
        right.texture.as_ref().unwrap()
    ));
    assert!(
        !output
            .textures_delta
            .set
            .iter()
            .any(|(updated, _)| *updated == id)
    );

    output.textures_delta.clear();
    left.invalidate_source_frame();
    let mut output = paint(&mut right);
    assert!(!output.textures_delta.free.contains(&id));
    output.textures_delta.clear();
    right.invalidate_source_frame();
    let mut output = context.run_ui(egui::RawInput::default(), |_| {});
    assert!(output.textures_delta.free.contains(&id));
    output.textures_delta.clear();
}

#[test]
fn reusing_an_unshared_texture_invalidates_its_old_frame_entry() {
    let context = egui::Context::default();
    let old = gray8(2, 2, vec![0, 1, 2, 3]);
    let mut current = gray8(2, 2, vec![3, 2, 1, 0]);
    current.sample_revision = old.sample_revision + 1;
    let mut live = ArrayDisplay::new(ScalarColormap::Grayscale);
    image_frame(&context, &mut live, &old, vec![]);
    let id = live.texture.as_ref().unwrap().id();
    image_frame(&context, &mut live, &current, vec![]);
    assert_eq!(live.texture.as_ref().unwrap().id(), id);
    let mut delayed = ArrayDisplay::new(ScalarColormap::Grayscale);
    image_frame(&context, &mut delayed, &old, vec![]);
    assert_ne!(delayed.texture.as_ref().unwrap().id(), id);
}

#[test]
fn changing_levels_or_plane_keeps_other_tiles_pixels_unchanged() {
    let context = egui::Context::default();
    let mut frame = ndarray_f32(
        2,
        2,
        NdArrayLayout::RowMajor,
        vec![0., 1., 2., 3., 3., 2., 1., 0.],
    );
    frame.native_rank = 3;
    frame.native_shape = vec![2, 2, 2];
    let a = NdArrayPlane::new(&frame, 0, None).unwrap();
    let b = NdArrayPlane::new(&frame, 1, None).unwrap();
    let mut left = ArrayDisplay::new(ScalarColormap::Viridis);
    let mut right = ArrayDisplay::new(ScalarColormap::Viridis);
    image_frame(&context, &mut left, &a, vec![]);
    image_frame(&context, &mut right, &a, vec![]);
    let original = right.texture.as_ref().unwrap().id();
    assert_eq!(left.texture.as_ref().unwrap().id(), original);

    left.white = 5.;
    let mut output = context.run_ui(egui::RawInput::default(), |ui| {
        left.show(ui, &a, true).unwrap();
    });
    assert_ne!(left.texture.as_ref().unwrap().id(), original);
    assert!(
        !output
            .textures_delta
            .set
            .iter()
            .any(|(updated, _)| *updated == original)
    );
    output.textures_delta.clear();
    left.white = right.white;
    left.invalidate_source_frame();
    image_frame(&context, &mut left, &b, vec![]);
    assert_ne!(left.texture.as_ref().unwrap().id(), original);
    assert_eq!(right.texture.as_ref().unwrap().id(), original);
}

fn image_frame_at_size(
    context: &egui::Context,
    display: &mut ArrayDisplay,
    frame: &dyn ScalarFrame,
    events: Vec<egui::Event>,
    size: egui::Vec2,
) -> (egui::FullOutput, egui::Rect) {
    let mut image = egui::Rect::NOTHING;
    let output = context.run_test_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
            events,
            ..Default::default()
        },
        |ui| {
            image = display
                .show(ui, frame, true)
                .unwrap()
                .unwrap()
                .response
                .rect
        },
    );
    (output, image)
}

#[test]
fn query_statistics_fit_a_narrow_display_with_room_for_wrapped_cards() {
    for (size, font_scale) in [
        (egui::vec2(320.0, 300.0), 1.0),
        (egui::vec2(320.0, 300.0), 1.4),
        (egui::vec2(320.0, 400.0), 1.4),
        (egui::vec2(240.0, 600.0), 1.4),
    ] {
        let context = egui::Context::default();
        context.global_style_mut(|style| {
            for font in style.text_styles.values_mut() {
                font.size *= font_scale;
            }
        });
        let frame = gray8(64, 64, (0..4096).map(|value| value as u8).collect());
        let mut display = ArrayDisplay::new(ScalarColormap::Grayscale);
        display.set_query_enabled(true, frame.width, frame.height);
        display.measurements = Measurements::legacy_query_statistics();
        let mut content_bottom = 0.0;
        let mut image = egui::Rect::NOTHING;
        let output = context.run_test_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                ..Default::default()
            },
            |ui| {
                image = display
                    .show(ui, &frame, true)
                    .unwrap()
                    .unwrap()
                    .response
                    .rect;
                content_bottom = ui.min_rect().bottom();
            },
        );
        assert!(image.height() > 0.0);
        if size.x >= 320.0 && (size.y >= 400.0 || font_scale == 1.0) {
            assert!(
                image.height() > size.y * 0.3,
                "query readout displaced the image at font scale {font_scale}: {image:?}"
            );
        }
        assert!(
            content_bottom <= size.y,
            "query readout extends below the available display at font scale {font_scale}: {content_bottom}"
        );
        for statistic in &display.measurements.selected {
            assert!(rendered_text_position(&output, statistic.label()).is_some());
        }
        for shape in &output.shapes {
            if let egui::Shape::Text(text) = &shape.shape {
                assert!(
                    shape
                        .clip_rect
                        .contains_rect(text.galley.rect.translate(text.pos.to_vec2()))
                );
            }
        }
        assert!(!output.shapes.iter().any(|shape| matches!(&shape.shape, egui::Shape::Text(text) if text.galley.text().starts_with("Query region ·"))));
    }
}

#[test]
fn image_context_menu_exposes_colormap_and_viewport_choices() {
    let context = egui::Context::default();
    context.global_style_mut(|style| style.animation_time = 0.0);
    let frame = gray8(10, 10, (0..100).collect());
    let mut display = ArrayDisplay::new(ScalarColormap::Grayscale);
    display.set_query_enabled(true, 10, 10);
    let (_, image) = image_frame(&context, &mut display, &frame, vec![]);
    image_frame(
        &context,
        &mut display,
        &frame,
        pointer_click(image.center(), egui::PointerButton::Secondary),
    );
    let (menu, _) = image_frame(&context, &mut display, &frame, vec![]);
    let colour = rendered_text_position(&menu, "Colormap").unwrap();
    image_frame(
        &context,
        &mut display,
        &frame,
        pointer_click(colour, egui::PointerButton::Primary),
    );
    let (choices, _) = image_frame(&context, &mut display, &frame, vec![]);
    let viridis = rendered_text_position(&choices, "Viridis")
        .expect("Colormap submenu must expose choices without another popup");
    image_frame(
        &context,
        &mut display,
        &frame,
        pointer_click(viridis, egui::PointerButton::Primary),
    );
    assert_eq!(display.colormap, ScalarColormap::Viridis);
    let (closed, image) = image_frame(&context, &mut display, &frame, vec![]);
    assert!(rendered_text_position(&closed, "Colormap").is_none());

    image_frame(
        &context,
        &mut display,
        &frame,
        pointer_click(image.center(), egui::PointerButton::Secondary),
    );
    let (menu, _) = image_frame(&context, &mut display, &frame, vec![]);
    let view = rendered_text_position(&menu, "Viewport").unwrap();
    image_frame(
        &context,
        &mut display,
        &frame,
        pointer_click(view, egui::PointerButton::Primary),
    );
    let (choices, _) = image_frame(&context, &mut display, &frame, vec![]);
    assert!(rendered_text_position(&choices, "Whole image").is_some());
    let query = rendered_text_positions(&choices, "Query region")
        .into_iter()
        .max_by(|first, second| first.x.total_cmp(&second.x))
        .unwrap();
    image_frame(
        &context,
        &mut display,
        &frame,
        pointer_click(query, egui::PointerButton::Primary),
    );
    assert_eq!(
        display.viewport,
        viewport_for_region(display.query_region.unwrap(), 10, 10),
    );
}

#[test]
fn image_context_menu_updates_levels_on_percentile_edit() {
    let context = egui::Context::default();
    context.global_style_mut(|style| style.animation_time = 0.0);
    let frame = ndarray_f32(
        1,
        10,
        NdArrayLayout::RowMajor,
        (0..10).map(|value| value as f32).collect(),
    );
    let mut display = ArrayDisplay::new(ScalarColormap::Grayscale);
    let (_, image) = image_frame(&context, &mut display, &frame, vec![]);
    let before = (display.black, display.white);
    image_frame(
        &context,
        &mut display,
        &frame,
        pointer_click(image.center(), egui::PointerButton::Secondary),
    );
    let (menu, _) = image_frame(&context, &mut display, &frame, vec![]);
    let scale = rendered_text_position(&menu, "Colour scale").unwrap();
    image_frame(
        &context,
        &mut display,
        &frame,
        pointer_click(scale, egui::PointerButton::Primary),
    );
    let (controls, _) = image_frame(&context, &mut display, &frame, vec![]);
    let entry = rendered_text_position(&controls, "99.99").unwrap();
    image_frame(
        &context,
        &mut display,
        &frame,
        pointer_click(entry, egui::PointerButton::Primary),
    );
    image_frame(&context, &mut display, &frame, number_input("93.25"));
    assert_eq!(display.scale_percentile, 93.25);
    let scaled = scale_range(&frame, 93.25);
    assert_ne!(scaled, before);
    assert_eq!((display.black, display.white), scaled);
    let (controls, _) = image_frame(&context, &mut display, &frame, vec![]);
    assert!(rendered_text_position(&controls, "Apply").is_none());
    assert!(rendered_text_position(&controls, "Percentile").is_some());
    assert_eq!(display.rendered.clone().unwrap().white, scaled.1.to_bits());
    image_frame(
        &context,
        &mut display,
        &frame,
        pointer_click(egui::pos2(1.0, 1.0), egui::PointerButton::Primary),
    );
    let (closed, _) = image_frame(&context, &mut display, &frame, vec![]);
    assert!(rendered_text_position(&closed, "Colour scale").is_none());
    let mut next = ndarray_f32(
        1,
        10,
        NdArrayLayout::RowMajor,
        (100..110).map(|value| value as f32).collect(),
    );
    next.sample_revision += 1;
    image_frame(&context, &mut display, &next, vec![]);
    assert_eq!((display.black, display.white), scaled);
}

#[test]
fn settings_remain_usable_while_waiting_without_resetting_presentation() {
    let cases = [egui::vec2(320.0, 500.0), egui::vec2(900.0, 600.0)]
        .into_iter()
        .flat_map(|size| {
            [false, true].into_iter().flat_map(move |dark| {
                [1.0, 1.4]
                    .into_iter()
                    .map(move |font_scale| (size, dark, font_scale))
            })
        });
    for (size, dark, font_scale) in cases {
        let context = egui::Context::default();
        context.set_visuals(if dark {
            egui::Visuals::dark()
        } else {
            egui::Visuals::light()
        });
        context.global_style_mut(|style| {
            style.animation_time = 0.0;
            for font in style.text_styles.values_mut() {
                font.size *= font_scale;
            }
        });
        let mut display = ArrayDisplay::new(ScalarColormap::Grayscale);
        display.levels_initialized = true;
        display.black = -2.0;
        display.white = 5.0;
        display.set_query_enabled(true, 20, 10);
        let before = display.presentation();
        let output = settings_frame(&context, &mut display, None, size, None);
        for category in ["Viewport", "Colour scale", "Colormap", "Query region"] {
            assert!(rendered_text_position(&output, category).is_some());
        }
        let colour = rendered_text_position(&output, "Colormap").unwrap();
        settings_frame(&context, &mut display, None, size, Some(colour));
        let expanded = settings_frame(&context, &mut display, None, size, None);
        let grayscale = rendered_text_position(&expanded, "Greys").unwrap();
        settings_frame(&context, &mut display, None, size, Some(grayscale));
        let choices = settings_frame(&context, &mut display, None, size, None);
        let viridis = rendered_text_position(&choices, "Viridis").unwrap();
        settings_frame(&context, &mut display, None, size, Some(viridis));
        let mut expected = before;
        expected.colormap = ScalarColormap::Viridis;
        assert_eq!(display.presentation(), expected);

        let output = context.run_test_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                ..Default::default()
            },
            |ui| display.show_waiting(ui, crate::view_panel::DATA_UNAVAILABLE),
        );
        assert_eq!(
            rendered_text_positions(&output, "Data unavailable").len(),
            1
        );
        assert!(rendered_text_positions(&output, "Waiting for a negotiated ndarray…").is_empty());
        for category in ["Viewport", "Colour scale", "Colormap", "Query region"] {
            assert!(rendered_text_position(&output, category).is_none());
        }
        assert_eq!(display.presentation(), expected);
    }
}

#[test]
fn settings_scale_and_query_actions_work_before_first_image_render() {
    let context = egui::Context::default();
    context.global_style_mut(|style| style.animation_time = 0.0);
    let frame = ndarray_f32(
        2,
        3,
        NdArrayLayout::ColumnMajor,
        vec![-3.0, 4.0, 0.0, 2.0, 1.0, 8.0],
    );
    let mut display = ArrayDisplay::new(ScalarColormap::Grayscale);
    let size = egui::vec2(320.0, 700.0);
    let output = settings_frame(&context, &mut display, Some(&frame), size, None);
    let scale = rendered_text_position(&output, "Colour scale").unwrap();
    settings_frame(&context, &mut display, Some(&frame), size, Some(scale));
    let expanded = settings_frame(&context, &mut display, Some(&frame), size, None);
    assert!(rendered_text_position(&expanded, "Display levels").is_none());
    let entry = rendered_text_position(&expanded, "99.99").unwrap();
    settings_frame(&context, &mut display, Some(&frame), size, Some(entry));
    settings_input(
        &context,
        &mut display,
        Some(&frame),
        size,
        number_input("100"),
    );
    assert_eq!(display.scale_percentile, 100.0);
    assert_eq!((display.black, display.white), (-3.0, 8.0));
    let output = settings_frame(&context, &mut display, Some(&frame), size, None);
    assert!(rendered_text_position(&output, "Apply").is_none());
    let query = rendered_text_position(&output, "Query region").unwrap();
    settings_frame(&context, &mut display, Some(&frame), size, Some(query));
    let expanded = settings_frame(&context, &mut display, Some(&frame), size, None);
    let show_region = rendered_text_position(&expanded, "Show region").unwrap();
    settings_frame(
        &context,
        &mut display,
        Some(&frame),
        size,
        Some(show_region),
    );
    assert_eq!((display.black, display.white), (-3.0, 8.0));
    assert_eq!(display.query_region, Some(centered_query_region(3, 2)));
    let output = context.run_test_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
            ..Default::default()
        },
        |ui| {
            display.show(ui, &frame, true).unwrap();
        },
    );
    assert_eq!((display.black, display.white), (-3.0, 8.0));
    assert_eq!(display.query_region, Some(centered_query_region(3, 2)));
    assert!(display.texture.is_some());
    assert!(rendered_text_position(&output, "Colour scale").is_none());
    assert!(rendered_text_position(&output, "snapshot revision").is_none());
    assert!(rendered_text_position(&output, "node 20").is_none());

    let details = rendered_text_position(
        &settings_frame(
            &context,
            &mut display,
            Some(&frame),
            egui::vec2(420.0, 760.0),
            None,
        ),
        "Metadata",
    )
    .unwrap();
    settings_frame(
        &context,
        &mut display,
        Some(&frame),
        egui::vec2(420.0, 760.0),
        Some(details),
    );
    let details_open = settings_frame(
        &context,
        &mut display,
        Some(&frame),
        egui::vec2(420.0, 760.0),
        None,
    );
    for detail in [
        "Dimensions",
        "3 × 2",
        "Type",
        "F32Le · ColumnMajor",
        "Array schema",
        "org.pipewireao.test/matrix/1",
        "Node ID",
        "20",
    ] {
        assert!(
            rendered_text_position(&details_open, detail).is_some(),
            "{detail}"
        );
    }
}

#[test]
fn view_and_colour_combo_boxes_change_presentation() {
    let context = egui::Context::default();
    context.global_style_mut(|style| style.animation_time = 0.0);
    let frame = ndarray_f32(
        4,
        6,
        NdArrayLayout::RowMajor,
        (0..24).map(|value| value as f32).collect(),
    );
    let mut display = ArrayDisplay::new(ScalarColormap::Grayscale);
    display.set_query_enabled(true, frame.columns(), frame.rows());
    let query_region = display.query_region.unwrap();
    let size = egui::vec2(420.0, 760.0);

    let output = settings_frame(&context, &mut display, Some(&frame), size, None);
    let view_header = rendered_text_position(&output, "Viewport").unwrap();
    settings_frame(
        &context,
        &mut display,
        Some(&frame),
        size,
        Some(view_header),
    );
    let view_open = settings_frame(&context, &mut display, Some(&frame), size, None);
    let full_view = rendered_text_position(&view_open, "Whole image").unwrap();
    settings_frame(&context, &mut display, Some(&frame), size, Some(full_view));
    let choices = settings_frame(&context, &mut display, Some(&frame), size, None);
    let query_choice = rendered_text_positions(&choices, "Query region")
        .into_iter()
        .min_by(|first, second| first.y.total_cmp(&second.y))
        .unwrap();
    settings_frame(
        &context,
        &mut display,
        Some(&frame),
        size,
        Some(query_choice),
    );
    assert_eq!(display.viewport, viewport_for_region(query_region, 6, 4));

    let output = settings_frame(&context, &mut display, Some(&frame), size, None);
    let colour_header = rendered_text_position(&output, "Colormap").unwrap();
    settings_frame(
        &context,
        &mut display,
        Some(&frame),
        size,
        Some(colour_header),
    );
    let colour_open = settings_frame(&context, &mut display, Some(&frame), size, None);
    let grayscale = rendered_text_position(&colour_open, "Greys").unwrap();
    settings_frame(&context, &mut display, Some(&frame), size, Some(grayscale));
    let colour_choices = settings_frame(&context, &mut display, Some(&frame), size, None);
    let viridis = rendered_text_position(&colour_choices, "Viridis").unwrap();
    settings_frame(&context, &mut display, Some(&frame), size, Some(viridis));
    assert_eq!(display.colormap, ScalarColormap::Viridis);
}

pub(super) fn ndarray_f32(
    rows: u32,
    columns: u32,
    layout: NdArrayLayout,
    values: Vec<f32>,
) -> NdArrayFrameSnapshot {
    NdArrayFrameSnapshot {
        metadata_records: Vec::new(),
        trigger_classification: None,
        optical_classification: None,
        acquisition: None,
        source: source(20),
        sample_revision: 7,
        header: None,
        native_shape: vec![rows, columns],
        native_rank: 2,
        rows,
        columns,
        element_type: NdArrayElementType::F32Le,
        layout,
        schema: "org.pipewireao.test/matrix/1".into(),
        bytes: Arc::new(SampleBytes::new(
            values.into_iter().flat_map(f32::to_le_bytes).collect(),
        )),
    }
}

#[test]
fn ndarray_retains_native_bytes_and_maps_column_major_values() {
    let frame = ndarray_f32(
        2,
        3,
        NdArrayLayout::ColumnMajor,
        vec![1.0, 4.0, 2.0, 5.0, 3.0, 6.0],
    );
    assert_eq!(frame.validate().unwrap(), 6);
    assert_eq!(
        (0..6).map(|index| frame.value(index)).collect::<Vec<_>>(),
        vec![1.0, 2.0, 3.0, 4.0, 5.0, 6.0]
    );
    assert_eq!(frame.bytes.len(), 6 * size_of::<f32>());
}

#[test]
fn pixel_hover_uses_displayed_viewport_and_logical_array_coordinates() {
    for (layout, values) in [
        (NdArrayLayout::RowMajor, vec![1.0, 2.0, 3.0, 4.0, 5.0, 6.0]),
        (
            NdArrayLayout::ColumnMajor,
            vec![1.0, 4.0, 2.0, 5.0, 3.0, 6.0],
        ),
    ] {
        let frame = ndarray_f32(2, 3, layout, values);
        let mut display = ArrayDisplay::new(ScalarColormap::Grayscale);
        let context = egui::Context::default();
        context.global_style_mut(|style| style.interaction.tooltip_delay = 0.0);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(640.0, 480.0));
        // Zoom into columns 1..3, row 1; sample inside logical [2, 1],
        // away from the floating-point boundary between columns.
        display.prepare_viewport(3, 2);
        display.viewport = Viewport {
            min_x: 1.0 / 3.0,
            min_y: 0.5,
            max_x: 1.0,
            max_y: 1.0,
        };
        let mut image_rect = egui::Rect::NOTHING;
        let _ = context.run_test_ui(
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ui| {
                image_rect = display
                    .show(ui, &frame, true)
                    .unwrap()
                    .unwrap()
                    .response
                    .rect;
            },
        );
        let mut render = || {
            context.run_test_ui(
                egui::RawInput {
                    screen_rect: Some(screen),
                    events: vec![egui::Event::PointerMoved(egui::pos2(
                        egui::lerp(image_rect.left()..=image_rect.right(), 0.75),
                        image_rect.center().y,
                    ))],
                    ..Default::default()
                },
                |ui| {
                    let image = display.show(ui, &frame, true).unwrap().unwrap();
                    display.show_image_hover(&image, &frame);
                },
            )
        };
        let _ = render();
        let output = render();
        assert!(
            rendered_text_position(&output, "(2, 1)").is_some()
                && rendered_text_position(&output, " 6.00000").is_some(),
            "missing compact pixel readout for {layout:?}"
        );
        for label in ["Column", "Row"] {
            assert!(rendered_text_position(&output, label).is_none());
        }
        assert!(rendered_text_position(&output, "Pan").is_none());
    }
}

#[test]
fn shared_hover_rows_keep_width_columns_and_single_line_values_stable() {
    let mut baseline_width = None;
    let mut baseline_positions = None;
    let mut baseline_value_lefts = None;
    for value in ["0", "-0.596875", "1e-100"] {
        let context = egui::Context::default();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(500.0, 300.0));
        let mut content_width = 0.0;
        let output = context.run_test_ui(
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ui| {
                let response = ui.allocate_ui(egui::vec2(320.0, 120.0), |ui| {
                    crate::view_panel::hover::show_title(ui, "Sample");
                    crate::view_panel::hover::show_row(
                        ui,
                        "Value",
                        egui::RichText::new(value).monospace(),
                    );
                    crate::view_panel::hover::show_row(ui, "Status", "Ready");
                    content_width = ui.min_rect().width();
                });
                let _ = response;
            },
        );
        let positions = ["Sample", "Value", "Status"]
            .map(|text| rendered_text_position(&output, text).unwrap());
        let value_position = rendered_text_position(&output, value).unwrap();
        let ready_position = rendered_text_position(&output, "Ready").unwrap();
        let value_lefts = [
            rendered_text_left(&output, value).unwrap(),
            rendered_text_left(&output, "Ready").unwrap(),
        ];
        assert!(positions[1].y > positions[0].y);
        assert!(positions[2].y > positions[1].y);
        assert_eq!(value_position.y, positions[1].y);
        assert_eq!(ready_position.y, positions[2].y);
        if let Some(width) = baseline_width {
            assert_eq!(content_width, width);
            assert_eq!(positions, baseline_positions.unwrap());
            assert_eq!(value_lefts, baseline_value_lefts.unwrap());
        } else {
            baseline_width = Some(content_width);
            baseline_positions = Some(positions);
            baseline_value_lefts = Some(value_lefts);
        }
        assert_eq!(content_width, 288.0);
    }
}

#[test]
fn ndarray_scale_ignores_nonfinite_values_and_retains_negative_range() {
    let frame = ndarray_f32(
        2,
        2,
        NdArrayLayout::RowMajor,
        vec![-4.0, -1.0, f32::NAN, 3.0],
    );
    assert_eq!(scale_range(&frame, 100.0), (-4.0, 3.0));
}

#[test]
fn resize_never_returns_non_finite_or_non_positive_extents() {
    for available in [
        egui::vec2(0.0, 0.0),
        egui::vec2(-10.0, -20.0),
        egui::vec2(f32::NAN, f32::NAN),
        egui::vec2(f32::INFINITY, f32::INFINITY),
    ] {
        for square_pixels in [false, true] {
            let size = fitted_size(egui::vec2(640.0, 480.0), available, square_pixels);
            assert!(size.x.is_finite() && size.x >= 1.0, "{size:?}");
            assert!(size.y.is_finite() && size.y >= 1.0, "{size:?}");
        }
    }
}

#[test]
fn renderer_survives_intermediate_window_resize_extents() {
    let context = egui::Context::default();
    let frame = gray8(640, 480, vec![0; 640 * 480]);
    let mut display = ArrayDisplay::new(ScalarColormap::Grayscale);
    display.prepare_viewport(frame.width, frame.height);
    display.viewport = Viewport::FULL.zoom(
        0.25,
        egui::pos2(0.6, 0.4),
        egui::vec2(1.0 / frame.width as f32, 1.0 / frame.height as f32),
    );
    for size in [
        egui::vec2(1200.0, 900.0),
        egui::vec2(320.0, 200.0),
        egui::vec2(80.0, 40.0),
        egui::vec2(1.0, 1.0),
        egui::vec2(900.0, 700.0),
    ] {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
            ..Default::default()
        };
        let output = context.run_test_ui(input, |ui| {
            display.show(ui, &frame, true).unwrap();
        });
        assert!(output.platform_output.num_completed_passes > 0);
    }
}

#[test]
fn frames_are_fitted_inside_the_existing_canvas() {
    let available = egui::vec2(800.0, 600.0);
    for native in [egui::vec2(64.0, 64.0), egui::vec2(4096.0, 256.0)] {
        for square_pixels in [false, true] {
            let size = fitted_size(native, available, square_pixels);
            assert!(size.x <= available.x);
            assert!(size.y <= available.y);
        }
    }
}

#[test]
fn viewport_zoom_keeps_the_pointer_pixel_anchored() {
    let viewport = Viewport::FULL.zoom(0.5, egui::pos2(0.25, 0.75), egui::vec2(0.001, 0.001));

    assert_eq!(
        viewport,
        Viewport {
            min_x: 0.125,
            min_y: 0.375,
            max_x: 0.625,
            max_y: 0.875,
        }
    );
}

#[test]
fn zooming_a_wide_image_uses_spare_panel_height() {
    let context = egui::Context::default();
    let frame = ndarray_f32(110, 831, NdArrayLayout::RowMajor, vec![1.0; 110 * 831]);
    let mut display = ArrayDisplay::new(ScalarColormap::Grayscale);
    let (_, full) = image_frame(&context, &mut display, &frame, vec![]);
    let pointer = egui::Event::PointerMoved(full.center());
    image_frame(
        &context,
        &mut display,
        &frame,
        vec![pointer.clone(), egui::Event::Zoom(2.0)],
    );
    let (_, zoomed) = image_frame(&context, &mut display, &frame, vec![]);
    assert!(display.viewport.width() < 0.75);
    assert_eq!(display.viewport.height(), 1.0);
    assert!(zoomed.height() > full.height() * 1.5);
    assert!(
        (zoomed.width() / (831.0 * display.viewport.width()) - zoomed.height() / 110.0).abs()
            < 0.001
    );
    image_frame(
        &context,
        &mut display,
        &frame,
        vec![pointer, egui::Event::Zoom(10.0)],
    );
    assert!(display.viewport.height() < 1.0);
}

#[test]
fn zooming_out_reaches_full_view_and_consumes_further_wheel_input() {
    let context = egui::Context::default();
    let frame = ndarray_f32(100, 100, NdArrayLayout::RowMajor, vec![1.0; 10000]);
    let mut display = ArrayDisplay::new(ScalarColormap::Grayscale);
    display.prepare_viewport(100, 100);
    let crop = Viewport {
        min_x: 0.01,
        min_y: 0.01,
        max_x: 0.11,
        max_y: 0.11,
    };
    assert_eq!(
        crop.zoom(10.0, egui::pos2(0.02, 0.02), egui::vec2(0.01, 0.01)),
        Viewport::FULL
    );
    display.viewport = crop;
    let (_, image) = image_frame(&context, &mut display, &frame, vec![]);
    let pointer = image.min + image.size() * 0.1;
    for _ in 0..2 {
        image_frame(
            &context,
            &mut display,
            &frame,
            vec![
                egui::Event::PointerMoved(pointer),
                egui::Event::MouseWheel {
                    source: egui::MouseWheelSource::Wheel,
                    unit: egui::MouseWheelUnit::Point,
                    phase: egui::TouchPhase::Move,
                    delta: egui::vec2(0.0, -100_000.0),
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
        assert_eq!(display.viewport, Viewport::FULL);
        assert_eq!(context.input(|input| input.smooth_scroll_delta().y), 0.0);
    }
}

#[test]
fn viewport_pan_stays_inside_the_source_frame() {
    let viewport = Viewport {
        min_x: 0.25,
        min_y: 0.25,
        max_x: 0.75,
        max_y: 0.75,
    };

    let panned = viewport.pan(egui::vec2(100.0, -100.0), egui::vec2(100.0, 100.0));

    assert_eq!(
        panned,
        Viewport {
            min_x: 0.0,
            min_y: 0.5,
            max_x: 0.5,
            max_y: 1.0,
        }
    );
}

#[test]
fn image_coordinates_include_the_current_viewport() {
    let viewport = Viewport {
        min_x: 0.25,
        min_y: 0.25,
        max_x: 0.75,
        max_y: 0.75,
    };
    let canvas = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(200.0, 100.0));

    assert_eq!(
        image_point(canvas, canvas.center(), viewport, 100, 50),
        [50, 25]
    );
}

#[test]
fn query_region_can_become_the_viewport() {
    let region = QueryRegion {
        min_x: 25,
        min_y: 10,
        max_x: 75,
        max_y: 40,
    };

    assert_eq!(
        viewport_for_region(region, 100, 50),
        Viewport {
            min_x: 0.25,
            min_y: 0.2,
            max_x: 0.75,
            max_y: 0.8,
        }
    );
}

#[test]
fn negotiated_dimension_change_resets_the_viewport() {
    let mut display = ArrayDisplay::new(ScalarColormap::Grayscale);
    display.prepare_viewport(640, 480);
    display.viewport = Viewport::FULL.zoom(
        0.5,
        egui::pos2(0.5, 0.5),
        egui::vec2(1.0 / 640.0, 1.0 / 480.0),
    );
    let zoomed = display.viewport;

    display.prepare_viewport(640, 480);
    assert_eq!(display.viewport, zoomed);

    display.prepare_viewport(320, 240);
    assert_eq!(display.viewport, Viewport::FULL);
}

#[test]
fn contrast_levels_clip_and_scale_raw_values() {
    let frame = gray8(3, 1, vec![10, 20, 30]);

    let image = scalar_image(
        &frame,
        &ScalarColormap::Grayscale,
        Normalization::new(Scale::Linear, 15.0, 25.0, None, 0.5),
    )
    .unwrap();

    assert_eq!(image.pixels()[0], egui::Color32::BLACK);
    assert_eq!(image.pixels()[1], egui::Color32::from_gray(128));
    assert_eq!(image.pixels()[2], egui::Color32::WHITE);
}

#[test]
fn wide_f64_images_keep_their_contrast_and_saved_levels() {
    for limit in [1.0e307, 1.0e308, f64::MAX] {
        let frame = crate::fits_inspection::InspectionArray::new(
            crate::fits_inspection::InspectionDataset {
                index: 0,
                name: "Image".into(),
                shape: vec![3],
                units: None,
                source_type: "F64".into(),
                attributes: Default::default(),
                header: vec![],
            },
            vec![-limit, 0.0, limit],
        )
        .unwrap();
        for (scale, midpoint) in [(Scale::Linear, 128), (Scale::Power, 64)] {
            let mut display = ArrayDisplay::new(ScalarColormap::Grayscale);
            let mut saved = display.presentation();
            saved.scale = scale;
            saved.power_exponent = 2.0;
            saved.levels = Some(DisplayLevels {
                black: -limit,
                white: limit,
            });
            display.restore_presentation(&saved);
            assert_eq!(display.presentation().levels, saved.levels);
            let normalization =
                Normalization::new(scale, display.black, display.white, None, 2.0).unwrap();
            assert_eq!((normalization.black, normalization.white), (-limit, limit));
            assert_eq!(
                normalization.inverse(normalization.transformed_white),
                limit
            );
            let image = scalar_image(&frame, &display.colormap, Some(normalization)).unwrap();
            assert_eq!(
                image.pixels(),
                [
                    egui::Color32::BLACK,
                    egui::Color32::from_gray(midpoint),
                    egui::Color32::WHITE
                ]
            );
        }
    }
}

#[test]
fn palette_lookup_matches_direct_sampling_at_every_level() {
    let levels: Vec<u8> = (0..=u8::MAX).collect();
    let frame = gray8(256, 1, levels.clone());
    let catalog = crate::operator_view::ColormapCatalog::default();
    let normalization = Normalization::new(Scale::Linear, 0.0, 255.0, None, 0.5);
    for colormap in [
        ScalarColormap::Grayscale,
        ScalarColormap::Viridis,
        catalog.resolve("blue-white-red").unwrap(),
    ] {
        let image = scalar_image(&frame, &colormap, normalization).unwrap();
        let expected: Vec<_> = levels
            .iter()
            .map(|&level| crate::colormap::sample(level, &colormap))
            .collect();
        assert_eq!(image.pixels(), expected);
    }
}

#[test]
fn numeric_scale_selects_expected_symmetric_quantiles() {
    let frame = gray8(10, 1, (0..10).collect());

    assert_eq!(scale_range(&frame, 100.0), (0.0, 9.0));
    assert_eq!(scale_range(&frame, 60.0), (4.0, 5.0));
    let scalar = ndarray_f32(
        1,
        10,
        NdArrayLayout::RowMajor,
        (0..10).map(|value| value as f32).collect(),
    );
    let (black, white) = scale_range(&scalar, 93.25);
    assert!((black - 0.6075).abs() < 1.0e-12);
    assert!((white - 8.3925).abs() < 1.0e-12);
    for invalid in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        assert_eq!(
            scale_range(&scalar, invalid),
            scale_range(&scalar, DEFAULT_SCALE_PERCENTILE),
        );
    }
    assert_eq!(scale_range(&scalar, -10.0), scale_range(&scalar, 50.01));
    assert_eq!(scale_range(&scalar, 110.0), scale_range(&scalar, 100.0));
}

#[test]
fn selected_levels_match_sorted_percentiles_bit_for_bit() {
    fn sorted_levels(frame: &dyn ScalarFrame, percentile: f64) -> (u64, u64) {
        let mut values: Vec<_> = (0..frame.validate().unwrap())
            .map(|index| frame.value(index))
            .filter(|value| value.is_finite())
            .collect();
        if values.is_empty() {
            return (0.0_f64.to_bits(), 1.0_f64.to_bits());
        }
        values.sort_by(f64::total_cmp);
        let percentile = if percentile.is_finite() {
            percentile.clamp(50.01, 100.0)
        } else {
            DEFAULT_SCALE_PERCENTILE
        };
        let interpolate = |probability: f64| {
            let position = probability * (values.len() - 1) as f64;
            let lower = position.floor() as usize;
            let upper = position.ceil() as usize;
            let fraction = position - lower as f64;
            let value = values[lower] * (1.0 - fraction) + values[upper] * fraction;
            if frame.integer_values() {
                value.round()
            } else {
                value
            }
        };
        let black = interpolate((100.0 - percentile) / 100.0);
        let white = interpolate(percentile / 100.0);
        let white = if black < white {
            white
        } else {
            black + minimum_level_span(black)
        };
        (black.to_bits(), white.to_bits())
    }

    let compare = |frame: &dyn ScalarFrame| {
        for percentile in [
            49.0,
            50.01,
            51.0,
            60.0,
            75.0,
            87.123,
            95.0,
            99.99,
            100.0,
            101.0,
            f64::NAN,
            f64::INFINITY,
        ] {
            let (black, white) = scale_range(frame, percentile);
            assert_eq!(
                (black.to_bits(), white.to_bits()),
                sorted_levels(frame, percentile),
                "length {}, percentile {percentile}",
                frame.columns()
            );
        }
    };

    for count in [1, 2, 3, 4, 7, 32, 127, 128, 511] {
        let mut data: Vec<_> = (0..count)
            .map(|i| ((i * 97 + 41) % 211) as f32 / 8.0 - 11.0)
            .collect();
        for i in (0..data.len()).step_by(13) {
            data[i] = -0.0;
        }
        for i in (4..data.len()).step_by(19) {
            data[i] = f32::NAN;
        }
        compare(&ndarray_f32(
            1,
            count,
            NdArrayLayout::RowMajor,
            data.clone(),
        ));
        data.sort_by(f32::total_cmp);
        compare(&ndarray_f32(
            1,
            count,
            NdArrayLayout::RowMajor,
            data.clone(),
        ));
        data.reverse();
        compare(&ndarray_f32(1, count, NdArrayLayout::RowMajor, data));
        compare(&gray8(
            count,
            1,
            (0..count).map(|i| (i * 97 % 23) as u8).collect(),
        ));
    }
    for values in [
        vec![f32::NAN, f32::INFINITY, f32::NEG_INFINITY],
        vec![f32::NAN, -0.0, f32::INFINITY],
        vec![-0.0, 0.0, -0.0, 0.0],
        vec![f32::MIN, -0.0, f32::from_bits(1), f32::MAX],
        vec![42.0; 256],
    ] {
        compare(&ndarray_f32(
            1,
            values.len() as u32,
            NdArrayLayout::RowMajor,
            values,
        ));
    }
    let fits = crate::fits_inspection::InspectionArray::new(
        crate::fits_inspection::InspectionDataset {
            index: 0,
            name: "Primary HDU".into(),
            shape: vec![4],
            units: None,
            source_type: "F64".into(),
            attributes: Default::default(),
            header: Vec::new(),
        },
        vec![-f64::MAX, -0.0, f64::from_bits(1), f64::MAX],
    )
    .unwrap();
    compare(&fits);
}

#[test]
fn colorbar_vertical_drag_changes_brightness() {
    let levels = dragged_levels(100.0, 200.0, egui::vec2(0.0, 10.0), 100.0);

    assert_eq!(levels, (120.0, 220.0));
}

#[test]
fn colorbar_brightness_can_move_a_full_format_range() {
    let levels = dragged_levels(0.0, 255.0, egui::vec2(0.0, 10.0), 100.0);

    assert_eq!(levels, (51.0, 306.0));
}

#[test]
fn colorbar_drag_retains_subpixel_level_changes() {
    let levels = dragged_levels(0.0, 255.0, egui::vec2(0.0, 0.1), 100.0);

    assert!((levels.0 - 0.51).abs() < 1.0e-5);
    assert!((levels.1 - 255.51).abs() < 1.0e-5);
}

#[test]
fn colorbar_horizontal_drag_changes_contrast() {
    let levels = dragged_levels(100.0, 200.0, egui::vec2(10.0, 0.0), 100.0);

    assert_eq!(levels, (110.0, 190.0));
}

#[test]
fn reset_levels_restores_the_selected_percentile_range() {
    let frame = gray8(10, 1, (0..10).collect());
    let mut display = ArrayDisplay::new(ScalarColormap::Grayscale);
    display.scale_percentile = 60.0;
    display.black = 100.0;
    display.white = 200.0;
    display.colorbar_drag_start = Some((100.0, 200.0));

    display.reset_levels(&frame);

    assert_eq!((display.black, display.white), (4.0, 5.0));
    assert!(display.levels_initialized);
    assert_eq!(display.colorbar_drag_start, None);
}

#[test]
fn display_adjustments_are_owned_by_each_panel() {
    let mut first = ArrayDisplay::new(ScalarColormap::Grayscale);
    let second = ArrayDisplay::new(ScalarColormap::Grayscale);

    first.colormap = ScalarColormap::Viridis;
    first.black = 100.0;
    first.white = 200.0;
    first.query_region = Some(QueryRegion {
        min_x: 1,
        min_y: 2,
        max_x: 3,
        max_y: 4,
    });
    first.viewport = Viewport::FULL.zoom(0.5, egui::pos2(0.5, 0.5), egui::vec2(0.001, 0.001));

    assert_eq!(second.colormap, ScalarColormap::Grayscale);
    assert_eq!((second.black, second.white), (0.0, 1.0));
    assert_eq!(second.query_region, None);
    assert_eq!(second.viewport, Viewport::FULL);
}

#[test]
fn initialized_levels_stay_fixed_across_new_frames() {
    let mut display = ArrayDisplay::new(ScalarColormap::Grayscale);
    let first = gray8(4, 1, vec![0, 10, 20, 30]);
    let mut second = gray8(4, 1, vec![100, 110, 120, 130]);
    second.sample_revision = 2;

    display.initialize_levels(&first);
    display.black = 8.0;
    display.white = 24.0;
    display.initialize_levels(&second);

    assert_eq!((display.black, display.white), (8.0, 24.0));
}

#[test]
fn display_adjustments_survive_source_refresh() {
    let mut display = ArrayDisplay::new(ScalarColormap::Grayscale);
    let first = gray8(4, 1, vec![0, 10, 20, 30]);
    let second = gray8(4, 1, vec![100, 110, 120, 130]);

    display.initialize_levels(&first);
    display.black = 8.25;
    display.white = 24.75;
    display.viewport_dimensions = Some([4, 1]);
    display.viewport = Viewport {
        min_x: 0.25,
        min_y: 0.0,
        max_x: 0.75,
        max_y: 1.0,
    };
    display.invalidate_source_frame();
    display.initialize_levels(&second);

    assert_eq!((display.black, display.white), (8.25, 24.75));
    assert_eq!(
        display.viewport,
        Viewport {
            min_x: 0.25,
            min_y: 0.0,
            max_x: 0.75,
            max_y: 1.0,
        }
    );
}

#[test]
fn binding_a_different_source_resets_source_scoped_display_state() {
    let mut display = ArrayDisplay::new(ScalarColormap::Grayscale);
    display.black = 8.25;
    display.white = 24.75;
    display.levels_initialized = true;
    display.query_region = Some(QueryRegion {
        min_x: 0,
        min_y: 0,
        max_x: 2,
        max_y: 2,
    });
    display.query_enabled = true;
    display.measurements = Measurements::legacy_query_statistics();
    display.viewport_dimensions = Some([4, 4]);
    display.viewport = Viewport {
        min_x: 0.25,
        min_y: 0.25,
        max_x: 0.75,
        max_y: 0.75,
    };

    display.reset_for_source_change();

    assert!(!display.levels_initialized);
    assert_eq!((display.black, display.white), (0.0, 1.0));
    assert_eq!(display.query_region, None);
    assert!(!display.query_enabled);
    assert!(!display.presentation().show_query_statistics);
    assert_eq!(display.viewport, Viewport::FULL);
    assert_eq!(display.viewport_dimensions, None);
}

#[test]
fn presentation_round_trip_preserves_only_panel_owned_display_state() {
    let presentation = ArrayPresentation {
        scale: crate::array_display::Scale::Linear,
        range: crate::array_display::DisplayRange::Hold,
        percentile: crate::array_display::DEFAULT_SCALE_PERCENTILE,
        linear_threshold: None,
        power_exponent: 0.5,
        show_overview: true,
        spot_layers: Default::default(),
        colormap: ScalarColormap::Viridis,
        levels: Some(DisplayLevels {
            black: -2.5,
            white: 7.25,
        }),
        query_region: Some(QueryRegion {
            min_x: 2,
            min_y: 3,
            max_x: 8,
            max_y: 9,
        }),
        show_query_statistics: true,
        measurements: Measurements::legacy_query_statistics(),
        histogram_scope: Some(MeasurementScope::QueryRegion),
        histogram_log_scale: true,
        histogram_bins: Some(128),
        viewport: Viewport {
            min_x: 0.2,
            min_y: 0.3,
            max_x: 0.8,
            max_y: 0.9,
        },
        viewport_dimensions: Some([10, 10]),
    };
    let mut display = ArrayDisplay::new(ScalarColormap::Grayscale);

    display.restore_presentation(&presentation);

    assert_eq!(display.presentation(), presentation);
    let mut encoded = serde_json::to_value(&presentation).unwrap();
    assert_eq!(
        serde_json::from_value::<ArrayPresentation>(encoded.clone()).unwrap(),
        presentation
    );
    encoded.as_object_mut().unwrap().remove("histogram_scope");
    encoded
        .as_object_mut()
        .unwrap()
        .remove("histogram_log_scale");
    encoded.as_object_mut().unwrap().remove("histogram_bins");
    let legacy = serde_json::from_value::<ArrayPresentation>(encoded).unwrap();
    assert_eq!(legacy.histogram_scope, None);
    assert!(!legacy.histogram_log_scale);
    assert_eq!(legacy.histogram_bins, None);
    assert!(display.rendered.is_none());
    assert!(display.texture.is_none());
    assert!(display.query_anchor.is_none());
    assert!(display.colorbar_drag_start.is_none());
}

#[test]
fn invalid_persisted_presentation_uses_safe_source_defaults() {
    let mut display = ArrayDisplay::new(ScalarColormap::Grayscale);
    display.restore_presentation(&ArrayPresentation {
        scale: crate::array_display::Scale::Linear,
        range: crate::array_display::DisplayRange::Hold,
        percentile: crate::array_display::DEFAULT_SCALE_PERCENTILE,
        linear_threshold: None,
        power_exponent: 0.5,
        show_overview: true,
        spot_layers: Default::default(),
        colormap: ScalarColormap::Viridis,
        levels: Some(DisplayLevels {
            black: f64::NAN,
            white: 1.0,
        }),
        query_region: Some(QueryRegion {
            min_x: 4,
            min_y: 4,
            max_x: 2,
            max_y: 2,
        }),
        show_query_statistics: true,
        measurements: Measurements::legacy_query_statistics(),
        histogram_scope: None,
        histogram_log_scale: false,
        histogram_bins: Some(0),
        viewport: Viewport {
            min_x: f32::NAN,
            min_y: 0.0,
            max_x: 1.0,
            max_y: 1.0,
        },
        viewport_dimensions: Some([0, 10]),
    });

    assert_eq!(display.histogram_bins, histogram::DEFAULT_BINS);
    assert_eq!(display.colormap, ScalarColormap::Viridis);
    assert!(!display.levels_initialized);
    assert_eq!((display.black, display.white), (0.0, 1.0));
    assert_eq!(display.query_region, None);
    assert!(!display.query_enabled);
    assert!(!display.presentation().show_query_statistics);
    assert_eq!(display.viewport, Viewport::FULL);
    assert_eq!(display.viewport_dimensions, None);
}

#[test]
fn query_region_starts_in_the_image_center() {
    assert_eq!(
        centered_query_region(100, 50),
        QueryRegion {
            min_x: 40,
            min_y: 20,
            max_x: 60,
            max_y: 30,
        }
    );
}

#[test]
fn gray16_little_endian_values_use_the_selected_contrast_levels() {
    let frame = gray16(2, 1, vec![0x0100, 0x0900]);

    let image = scalar_image(
        &frame,
        &ScalarColormap::Grayscale,
        Normalization::new(Scale::Linear, 0x0100 as f64, 0x0900 as f64, None, 0.5),
    )
    .unwrap();

    assert_eq!(image.resolution(), [2, 1]);
    assert_eq!(image.pixels()[0], egui::Color32::BLACK);
    assert_eq!(image.pixels()[1], egui::Color32::WHITE);
}

#[test]
fn query_region_uses_raw_pixel_statistics() {
    let frame = gray8(3, 2, vec![1, 2, 3, 4, 5, 6]);
    let region = QueryRegion {
        min_x: 1,
        min_y: 0,
        max_x: 3,
        max_y: 2,
    };

    let statistics = region_statistics(&frame, region, &RegionStatistic::ALL)
        .unwrap()
        .unwrap();

    assert_eq!(statistics.count, 4);
    assert_eq!(statistics.minimum, 2.0);
    assert_eq!(statistics.maximum, 6.0);
    assert!((statistics.mean - 4.0).abs() < f64::EPSILON);
    assert!((statistics.standard_deviation - 1.581_138_830_084_189_8).abs() < 1e-12);
}

#[test]
fn invalid_video_byte_count_is_rejected() {
    let frame = gray8(2, 2, vec![0; 3]);

    assert!(
        scalar_image(
            &frame,
            &ScalarColormap::Grayscale,
            Normalization::new(Scale::Linear, 0.0, 255.0, None, 0.5)
        )
        .is_err()
    );
}

#[test]
fn zero_sized_video_frame_is_rejected_before_texture_upload() {
    let frame = gray8(0, 0, Vec::new());

    assert!(
        scalar_image(
            &frame,
            &ScalarColormap::Grayscale,
            Normalization::new(Scale::Linear, 0.0, 255.0, None, 0.5)
        )
        .is_err()
    );
}

#[test]
fn scale_choices_and_threshold_can_be_set_before_data_arrives() {
    let context = egui::Context::default();
    context.global_style_mut(|style| style.animation_time = 0.0);
    let mut display = ArrayDisplay::new(ScalarColormap::Grayscale);
    let size = egui::vec2(500.0, 700.0);
    let output = settings_frame(&context, &mut display, None, size, None);
    let header = rendered_text_position(&output, "Colour scale").unwrap();
    settings_frame(&context, &mut display, None, size, Some(header));
    let output = settings_frame(&context, &mut display, None, size, None);
    let choice = rendered_text_position(&output, "Linear").unwrap();
    settings_frame(&context, &mut display, None, size, Some(choice));
    let output = settings_frame(&context, &mut display, None, size, None);
    for label in ["Linear", "Log", "Symmetric log"] {
        assert!(rendered_text_position(&output, label).is_some());
    }
    let choice = rendered_text_position(&output, "Symmetric log").unwrap();
    settings_frame(&context, &mut display, None, size, Some(choice));
    let output = settings_frame(&context, &mut display, None, size, None);
    assert_eq!(display.scale, Scale::SymmetricLog);
    assert!(rendered_text_position(&output, "Linear threshold").is_some());
}

#[test]
fn logarithmic_rendering_keeps_pixels_and_levels_in_source_units() {
    let frame = ndarray_f32(
        1,
        6,
        NdArrayLayout::RowMajor,
        vec![-10.0, 0.0, 1.0, 10.0, 100.0, 1000.0],
    );
    let bytes = frame.bytes.clone();
    let mut display = ArrayDisplay::new(ScalarColormap::Grayscale);
    display.scale = Scale::Log;
    display.scale_percentile = 100.0;
    display.initialize_levels(&frame);
    assert_eq!((display.black, display.white), (1.0, 1000.0));
    let normalization = Normalization::new(display.scale, display.black, display.white, None, 0.5);
    let image = scalar_image(&frame, &display.colormap, normalization).unwrap();
    let expected = [0, 0, 0, 85, 170, 255].map(egui::Color32::from_gray);
    assert_eq!(image.pixels(), expected);
    assert!(std::sync::Arc::ptr_eq(&frame.bytes, &bytes));
    assert_eq!(frame.value(0), -10.0);
    assert_eq!(
        region_statistics(
            &frame,
            QueryRegion {
                min_x: 0,
                min_y: 0,
                max_x: 6,
                max_y: 1
            },
            &[RegionStatistic::Minimum],
        )
        .unwrap()
        .unwrap()
        .minimum,
        -10.0
    );
    let mut newer = frame.clone();
    newer.sample_revision += 1;
    display.initialize_levels(&newer);
    assert_eq!((display.black, display.white), (1.0, 1000.0));
}

#[test]
fn scale_and_threshold_invalidate_the_texture_and_survive_saved_state() {
    let context = egui::Context::default();
    let frame = ndarray_f32(
        1,
        5,
        NdArrayLayout::RowMajor,
        vec![-100.0, -1.0, 0.0, 1.0, 100.0],
    );
    let mut display = ArrayDisplay::new(ScalarColormap::Grayscale);
    let _ = context.run_test_ui(egui::RawInput::default(), |ui| {
        display.show(ui, &frame, true).unwrap();
    });
    let original = display.rendered.clone().unwrap();
    display.scale = Scale::SymmetricLog;
    display.linear_threshold = Some(1.0);
    let _ = context.run_test_ui(egui::RawInput::default(), |ui| {
        display.show(ui, &frame, true).unwrap();
    });
    let symmetric = display.rendered.clone().unwrap();
    assert_ne!(original, symmetric);
    display.linear_threshold = Some(0.1);
    let _ = context.run_test_ui(egui::RawInput::default(), |ui| {
        display.show(ui, &frame, true).unwrap();
    });
    assert_ne!(display.rendered.clone().unwrap(), symmetric);
    let state = display.presentation();
    let encoded = serde_json::to_string(&state).unwrap();
    let mut restored = ArrayDisplay::new(ScalarColormap::Grayscale);
    restored.restore_presentation(&serde_json::from_str(&encoded).unwrap());
    assert_eq!(restored.presentation(), state);
    let mut legacy = serde_json::to_value(state).unwrap();
    legacy.as_object_mut().unwrap().remove("scale");
    legacy.as_object_mut().unwrap().remove("linear_threshold");
    let legacy: ArrayPresentation = serde_json::from_value(legacy).unwrap();
    assert_eq!(legacy.scale, Scale::Linear);
    assert_eq!(legacy.linear_threshold, None);
}

#[test]
fn ordinary_log_handles_a_frame_without_positive_values() {
    let frame = ndarray_f32(1, 3, NdArrayLayout::RowMajor, vec![-10.0, -1.0, 0.0]);
    let mut display = ArrayDisplay::new(ScalarColormap::Grayscale);
    display.scale = Scale::Log;
    display.initialize_levels(&frame);
    let normalization = Normalization::new(display.scale, display.black, display.white, None, 0.5);
    assert!(normalization.is_none());
    let image = scalar_image(&frame, &display.colormap, normalization).unwrap();
    assert!(
        image
            .pixels()
            .iter()
            .all(|pixel| *pixel == egui::Color32::BLACK)
    );
}

#[test]
fn runtime_palette_menu_selection_and_saved_identity_use_the_current_catalog() {
    use crate::operator_view::ColormapCatalog;
    use std::sync::Arc;
    const YAML: &str = "schema_version: 1\ncolormap:\n- id: owner-palette\n  name: Owner palette\n  colors: [[0,0,255], [255,255,255], [255,0,0]]\n";
    let mut catalog = ColormapCatalog::default();
    catalog.append_yaml(YAML).unwrap();
    let context = egui::Context::default();
    context.global_style_mut(|style| style.animation_time = 0.0);
    let frame = gray8(10, 10, (0..100).collect());
    let mut display = ArrayDisplay::new(ScalarColormap::Grayscale);
    display.set_colormaps(Arc::new(catalog));
    let (_, image) = image_frame(&context, &mut display, &frame, vec![]);
    image_frame(
        &context,
        &mut display,
        &frame,
        pointer_click(image.center(), egui::PointerButton::Secondary),
    );
    let (menu, _) = image_frame(&context, &mut display, &frame, vec![]);
    let colormap = rendered_text_position(&menu, "Colormap").unwrap();
    image_frame(
        &context,
        &mut display,
        &frame,
        pointer_click(colormap, egui::PointerButton::Primary),
    );
    let (choices, _) = image_frame(&context, &mut display, &frame, vec![]);
    let palette = rendered_text_position(&choices, "Owner palette").unwrap();
    image_frame(
        &context,
        &mut display,
        &frame,
        pointer_click(palette, egui::PointerButton::Primary),
    );
    assert_eq!(display.colormap.id(), "owner-palette");
    assert_eq!(
        crate::colormap::sample(255, &display.colormap),
        egui::Color32::RED
    );
    let encoded = serde_json::to_string(&display.presentation()).unwrap();
    assert!(encoded.contains("\"colormap\":\"owner-palette\""));
    assert!(!encoded.contains("colors"));
    let saved: ArrayPresentation = serde_json::from_str(&encoded).unwrap();
    let mut updated = ColormapCatalog::default();
    updated
        .append_yaml(&YAML.replace("[255,0,0]", "[0,255,0]"))
        .unwrap();
    let mut restored = ArrayDisplay::new(ScalarColormap::Grayscale);
    restored.set_colormaps(Arc::new(updated));
    restored.restore_presentation(&saved);
    assert_eq!(restored.colormap.id(), "owner-palette");
    assert_eq!(
        crate::colormap::sample(255, &restored.colormap),
        egui::Color32::GREEN
    );
    assert_eq!(
        crate::colormap::sample(255, &display.colormap),
        egui::Color32::RED
    );
    restored.set_colormaps(Default::default());
    restored.restore_presentation(&saved);
    assert_eq!(restored.colormap, ScalarColormap::Grayscale);
    let mut absent = ArrayDisplay::new(ScalarColormap::Viridis);
    absent.restore_presentation(&saved);
    assert_eq!(absent.colormap, ScalarColormap::Viridis);
    #[cfg(not(target_arch = "wasm32"))]
    {
        #[derive(Default)]
        struct Storage(std::collections::BTreeMap<String, String>);
        impl eframe::Storage for Storage {
            fn get_string(&self, key: &str) -> Option<String> {
                self.0.get(key).cloned()
            }
            fn set_string(&mut self, key: &str, value: String) {
                self.0.insert(key.into(), value);
            }
            fn remove_string(&mut self, key: &str) {
                self.0.remove(key);
            }
            fn flush(&mut self) {}
        }
        let mut storage = Storage::default();
        eframe::set_value(&mut storage, "display", &saved);
        let persisted: ArrayPresentation = eframe::get_value(&storage, "display").unwrap();
        assert_eq!(persisted.colormap.id(), "owner-palette");
        absent.set_colormaps(display.catalog.clone());
        absent.restore_presentation(&persisted);
        assert_eq!(
            crate::colormap::sample(255, &absent.colormap),
            egui::Color32::RED
        );
    }
}

#[test]
fn data_palettes_use_the_existing_scalar_interpolation_for_every_level() {
    let mut catalog = crate::operator_view::ColormapCatalog::default();
    catalog.append_yaml("schema_version: 1\ncolormap:\n- id: same-viridis\n  name: Same Viridis\n  colors: [[68,1,84], [59,82,139], [33,145,140], [94,201,98], [253,231,37]]\n- id: same-grayscale\n  name: Same Grayscale\n  colors: [[0,0,0], [255,255,255]]\n").unwrap();
    for level in 0..=255 {
        assert_eq!(
            crate::colormap::sample(level, &catalog.resolve("same-viridis").unwrap()),
            crate::colormap::sample(level, &ScalarColormap::Viridis)
        );
        assert_eq!(
            crate::colormap::sample(level, &catalog.resolve("same-grayscale").unwrap()),
            crate::colormap::sample(level, &ScalarColormap::Grayscale)
        );
    }
}

#[test]
fn external_colorbar_keeps_drag_and_double_click_reset() {
    let context = egui::Context::default();
    let frame = gray8(2, 2, vec![20, 80, 140, 200]);
    let mut display = ArrayDisplay::new(ScalarColormap::Grayscale);
    let (output, image) = image_frame(&context, &mut display, &frame, vec![]);
    let bar = output
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Mesh(mesh) if mesh.vertices.len() == 512 => Some(mesh.calc_bounds()),
            _ => None,
        })
        .expect("external color scale");
    assert!((bar.left() - image.right() - 8.0).abs() < 0.01);
    assert_eq!(bar.width(), 24.0);
    let initial = (display.black, display.white);
    let start = bar.center();
    for delta in [egui::vec2(0.0, 30.0), egui::vec2(30.0, 0.0)] {
        let before = (display.black, display.white);
        image_frame(
            &context,
            &mut display,
            &frame,
            vec![
                egui::Event::PointerMoved(start),
                egui::Event::PointerButton {
                    pos: start,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
        image_frame(
            &context,
            &mut display,
            &frame,
            vec![egui::Event::PointerMoved(start + delta)],
        );
        image_frame(
            &context,
            &mut display,
            &frame,
            vec![egui::Event::PointerButton {
                pos: start + delta,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
        );
        let after = (display.black, display.white);
        assert_ne!(after, before);
        if delta.x == 0.0 {
            assert!(((after.1 - after.0) - (before.1 - before.0)).abs() < 1e-8);
        } else {
            assert_ne!(after.1 - after.0, before.1 - before.0);
        }
    }
    for _ in 0..2 {
        image_frame(
            &context,
            &mut display,
            &frame,
            pointer_click(start, egui::PointerButton::Primary),
        );
    }
    assert_eq!((display.black, display.white), initial);
}

#[test]
fn secondary_colorbar_uses_the_same_mouse_rules_independently() {
    let context = egui::Context::default();
    let frame = gray8(2, 2, vec![20, 80, 140, 200]);
    let mut display = ArrayDisplay::new(ScalarColormap::Grayscale);
    let automatic = DisplayLevels {
        black: 100.0,
        white: 200.0,
    };
    let flux_settings = ScaleSettings::flux();
    let flux_levels = &flux_settings.levels;
    let drag_start = Cell::new(None);
    let show = |display: &mut ArrayDisplay, events| {
        context.run_test_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(900.0, 700.0),
                )),
                events,
                ..Default::default()
            },
            |ui| {
                display
                    .show_with_readouts(
                        ui,
                        &frame,
                        true,
                        |_, _| (0.0, 0),
                        Some(AdditionalScale {
                            automatic_levels: Some(automatic),
                            settings: &flux_settings,
                            drag_start: &drag_start,
                            gradient: |_| [0, 0, 255],
                            title: "Subaperture flux",
                            units: Some("ADU"),
                        }),
                        |_, _| {},
                    )
                    .unwrap();
            },
        )
    };
    let painted = show(&mut display, vec![]);
    let detector_levels = (display.black, display.white);
    let mut bars: Vec<_> = painted
        .shapes
        .iter()
        .filter_map(|shape| match &shape.shape {
            egui::Shape::Mesh(mesh) if mesh.vertices.len() == 512 => Some(mesh.calc_bounds()),
            _ => None,
        })
        .collect();
    bars.sort_by(|first, second| first.left().total_cmp(&second.left()));
    assert_eq!(bars.len(), 2);
    assert!((0.0..=4.0).contains(&(bars[1].left() - bars[0].right())));

    let start = bars[1].center();
    let mouse = egui::PointerButton::Primary;
    let at = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: mouse,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    let span = |levels: DisplayLevels| levels.white - levels.black;
    for delta in [egui::vec2(0.0, 30.0), egui::vec2(30.0, 0.0)] {
        let before = flux_levels.get().unwrap_or(automatic);
        show(
            &mut display,
            vec![egui::Event::PointerMoved(start), at(start, true)],
        );
        show(&mut display, vec![egui::Event::PointerMoved(start + delta)]);
        show(&mut display, vec![at(start + delta, false)]);
        let after = flux_levels.get().expect("manual flux levels");
        if delta.y > 0.0 {
            assert!(after.black > before.black);
            assert!((span(after) - span(before)).abs() < 1e-8);
        } else {
            assert!(span(after) < span(before));
            assert!(
                (after.black.midpoint(after.white) - before.black.midpoint(before.white)).abs()
                    < 1e-8
            );
        }
        assert_eq!((display.black, display.white), detector_levels);
    }
    for _ in 0..2 {
        show(&mut display, pointer_click(start, mouse));
    }
    assert!(flux_levels.get().is_none());
    assert!(drag_start.get().is_none());
    assert_eq!((display.black, display.white), detector_levels);
}

#[test]
fn wide_image_retains_reserved_space_before_measurement_footer() {
    let context = egui::Context::default();
    let frame = gray8(8, 1, vec![10; 8]);
    let mut display = ArrayDisplay::new(ScalarColormap::Grayscale);
    let mut footer_top = 0.0;
    context.run_test_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(900.0, 700.0),
            )),
            ..Default::default()
        },
        |ui| {
            ui.set_max_size(egui::vec2(900.0, 700.0));
            display.show(ui, &frame, true).unwrap();
            footer_top = ui.cursor().top();
        },
    );
    assert!(
        footer_top >= 700.0,
        "image placement consumed the reserved canvas only up to {footer_top}"
    );
}

#[test]
fn vector_zoom_keeps_the_row_height_and_sample_indices() {
    let context = egui::Context::default();
    let mut frame = ndarray_f32(1, 277, NdArrayLayout::RowMajor, vec![1.0; 277]);
    frame.native_rank = 1;
    frame.native_shape = vec![277];
    let mut display = ArrayDisplay::new(ScalarColormap::Viridis);
    display.measurements.selected.clear();
    let draw = |display: &mut ArrayDisplay, size| {
        let mut image = None;
        let output = context.run_test_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                ..Default::default()
            },
            |ui| image = display.show(ui, &frame, true).unwrap(),
        );
        let image = image.unwrap();
        let painted_height = output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Rect(rect)
                    if rect.fill_texture_id() == display.texture.as_ref().unwrap().id() =>
                {
                    Some(rect.rect.height())
                }
                _ => None,
            })
            .expect("painted vector texture");
        assert!((painted_height - image.response.rect.height()).abs() < 0.1);
        image
    };
    let size = egui::vec2(1200.0, 700.0);
    let fitted = draw(&mut display, size);
    assert!((fitted.response.rect.height() - 64.0).abs() < 0.1);
    display.viewport = Viewport::FULL.zoom(0.5, egui::pos2(0.5, 0.5), egui::vec2(1.0 / 277.0, 1.0));
    let zoomed = draw(&mut display, size);
    assert_eq!(zoomed.response.rect, fitted.response.rect);
    assert_eq!(zoomed.dimensions, [277, 1]);
    for y in [
        zoomed.response.rect.top() + 1.0,
        zoomed.response.rect.bottom() - 1.0,
    ] {
        assert_eq!(
            image_point(
                zoomed.response.rect,
                egui::pos2(zoomed.response.rect.center().x, y),
                zoomed.viewport,
                277,
                1
            ),
            [138, 0]
        );
    }
    display.viewport =
        Viewport::FULL.zoom(0.001, egui::pos2(0.5, 0.5), egui::vec2(1.0 / 277.0, 1.0));
    let limited = draw(&mut display, egui::vec2(350.0, 140.0));
    assert_eq!(limited.response.rect.height(), 64.0);
    display.viewport = Viewport::FULL;
    assert!((draw(&mut display, size).response.rect.height() - 64.0).abs() < 0.1);
    let mut camera_height = 0.0;
    let camera = gray8(277, 1, vec![7; 277]);
    context.run_test_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
            ..Default::default()
        },
        |ui| {
            camera_height = display
                .show(ui, &camera, true)
                .unwrap()
                .unwrap()
                .response
                .rect
                .height()
        },
    );
    assert!(
        camera_height < 10.0,
        "a one-row camera image retains its pixel aspect"
    );
    assert_eq!(frame.fits_export().unwrap().array.shape, [277]);
}

#[test]
fn clicking_the_image_overview_recenters_without_changing_zoom() {
    let context = egui::Context::default();
    let frame = ndarray_f32(10, 10, NdArrayLayout::RowMajor, vec![1.0; 100]);
    let mut display = ArrayDisplay::new(ScalarColormap::Grayscale);
    display.prepare_viewport(10, 10);
    display.viewport = Viewport {
        min_x: 0.25,
        min_y: 0.375,
        max_x: 0.75,
        max_y: 0.625,
    };
    let (output, image) = image_frame(&context, &mut display, &frame, vec![]);
    let texture = display.texture.as_ref().unwrap().id();
    assert!(output.shapes.iter().any(|shape| {
        matches!(&shape.shape, egui::Shape::Rect(rect)
            if rect.fill_texture_id() == texture
                && rect.rect.min.distance(image.min) < 0.1
                && rect.rect.max.distance(image.max) < 0.1)
    }));
    let overview = overview_bounds(&output, &display).unwrap();
    let shading: Vec<_> = output
        .shapes
        .iter()
        .filter_map(|shape| match &shape.shape {
            egui::Shape::Rect(rect) if rect.fill == egui::Color32::from_black_alpha(180) => {
                Some(rect.rect)
            }
            _ => None,
        })
        .collect();
    assert_eq!(shading.len(), 4);
    assert!(
        shading
            .iter()
            .all(|mask| overview.contains_rect(*mask) && !mask.contains(overview.center()))
    );
    let overview_click = overview.left_bottom() + egui::vec2(4.0, -4.0);
    image_frame(
        &context,
        &mut display,
        &frame,
        pointer_click(overview_click, egui::PointerButton::Primary),
    );
    let bounds = display.viewport.uv_rect();
    assert!(bounds.min.distance(egui::pos2(0.0, 0.75)) < 1.0e-6);
    assert!(bounds.max.distance(egui::pos2(0.5, 1.0)) < 1.0e-6);
}

fn overview_bounds(output: &egui::FullOutput, display: &ArrayDisplay) -> Option<egui::Rect> {
    let texture = display.texture.as_ref()?.id();
    output.shapes.iter().find_map(|shape| match &shape.shape {
        egui::Shape::Mesh(mesh) if mesh.texture_id == texture && mesh.vertices.len() == 4 => {
            Some(mesh.calc_bounds())
        }
        _ => None,
    })
}

#[test]
fn zoom_limits_keep_measurements_in_the_same_place() {
    let frame = ndarray_f32(10, 10, NdArrayLayout::RowMajor, vec![1.0; 100]);
    for (width, beside) in [(900.0, false), (1040.0, true)] {
        let context = egui::Context::default();
        let mut display = ArrayDisplay::new(ScalarColormap::Grayscale);
        display.measurements.selected = vec![RegionStatistic::Minimum];
        let size = egui::vec2(width, 700.0);
        let (full, image) = image_frame_at_size(&context, &mut display, &frame, vec![], size);
        let minimum = rendered_text_position(&full, "Minimum").unwrap();
        if beside {
            assert!(minimum.x > image.right());
        } else {
            assert!(minimum.y > image.bottom());
        }
        assert!(overview_bounds(&full, &display).is_none());
        display.viewport.max_x = 0.8;
        let (zoomed, image) = image_frame_at_size(&context, &mut display, &frame, vec![], size);
        assert_eq!(rendered_text_position(&zoomed, "Minimum"), Some(minimum));
        let overview = overview_bounds(&zoomed, &display).expect("visible image overview");
        if beside {
            assert!(overview.left() > image.right());
            assert_eq!(overview.top(), image.top());
            assert!(overview.bottom() < minimum.y);
        } else {
            assert!(image.contains_rect(overview));
        }
    }
}

#[test]
fn wide_image_overview_uses_headroom_and_preserves_aspect() {
    // Dimensions of the IUE large-aperture spectrum swp05569slg.fits.
    let frame = ndarray_f32(110, 831, NdArrayLayout::RowMajor, vec![1.0; 110 * 831]);
    let context = egui::Context::default();
    let mut display = ArrayDisplay::new(ScalarColormap::Grayscale);
    let size = egui::vec2(420.0, 500.0);
    let (full, full_image) = image_frame_at_size(&context, &mut display, &frame, vec![], size);
    assert!(overview_bounds(&full, &display).is_none());

    display.viewport = Viewport {
        min_x: 0.25,
        min_y: 0.25,
        max_x: 0.75,
        max_y: 0.75,
    };
    let (zoomed, image) = image_frame_at_size(&context, &mut display, &frame, vec![], size);
    let overview = overview_bounds(&zoomed, &display).expect("overview of a wide image");
    assert_eq!(image, full_image);
    assert_eq!(overview.bottom(), image.top() - OVERVIEW_GAP);
    assert_eq!(overview.right(), image.right());
    assert!((overview.aspect_ratio() - 831.0 / 110.0).abs() < 1.0e-4);
    assert!(overview.height() >= 20.0);
    let click = egui::pos2(overview.right() - 5.0, overview.center().y);
    image_frame_at_size(
        &context,
        &mut display,
        &frame,
        pointer_click(click, egui::PointerButton::Primary),
        size,
    );
    assert_eq!(display.viewport.max_x, 1.0);
    assert!((display.viewport.uv_rect().width() - 0.5).abs() < 1.0e-6);

    let compact_size = egui::vec2(420.0, 80.0);
    let (compact, image) =
        image_frame_at_size(&context, &mut display, &frame, vec![], compact_size);
    let overview = overview_bounds(&compact, &display).expect("overview in a short panel");
    assert!(
        image.contains_rect(overview),
        "{overview:?} outside {image:?}"
    );
    assert!(overview.height() >= MIN_OVERVIEW_SIDE);
}

#[test]
fn dragging_the_side_overview_pans_and_the_overview_can_be_hidden() {
    let context = egui::Context::default();
    let frame = ndarray_f32(10, 10, NdArrayLayout::RowMajor, vec![1.0; 100]);
    let mut display = ArrayDisplay::new(ScalarColormap::Grayscale);
    let size = egui::vec2(1000.0, 600.0);
    let (_, full_image) = image_frame_at_size(&context, &mut display, &frame, vec![], size);
    display.viewport = Viewport {
        min_x: 0.25,
        min_y: 0.375,
        max_x: 0.75,
        max_y: 0.625,
    };
    let original = display.viewport;
    let (output, image) = image_frame_at_size(&context, &mut display, &frame, vec![], size);
    assert!((image.center().x - full_image.center().x).abs() <= 1.0);
    let overview = overview_bounds(&output, &display).expect("side overview without readouts");
    assert!(overview.left() > image.right());
    assert_eq!(overview.top(), image.top());

    let start = overview.center() - egui::vec2(8.0, 8.0);
    let delta = egui::vec2(16.0, 12.0);
    for events in [
        vec![
            egui::Event::PointerMoved(start),
            egui::Event::PointerButton {
                pos: start,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
        ],
        vec![egui::Event::PointerMoved(start + delta)],
        vec![egui::Event::PointerButton {
            pos: start + delta,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        }],
    ] {
        image_frame_at_size(&context, &mut display, &frame, events, size);
    }

    let viewport = display.viewport.uv_rect();
    let expected = original.uv_rect().translate(delta / overview.size());
    assert!(viewport.min.distance(expected.min) < 1.0e-6);
    assert!(viewport.max.distance(expected.max) < 1.0e-6);
    display.show_overview = false;
    let (hidden, _) = image_frame_at_size(&context, &mut display, &frame, vec![], size);
    assert!(overview_bounds(&hidden, &display).is_none());
    assert_eq!(display.viewport.uv_rect(), viewport);
}

#[test]
fn vector_overview_pans_horizontally_and_stays_visible_at_high_zoom() {
    let context = egui::Context::default();
    let mut frame = ndarray_f32(1, 277, NdArrayLayout::RowMajor, vec![1.0; 277]);
    frame.native_rank = 1;
    frame.native_shape = vec![277];
    let mut display = ArrayDisplay::new(ScalarColormap::Viridis);

    let (full, _) = image_frame(&context, &mut display, &frame, vec![]);
    assert!(overview_bounds(&full, &display).is_none());
    display.viewport.min_x = 0.25;
    display.viewport.max_x = 0.75;
    let (zoomed, image) = image_frame(&context, &mut display, &frame, vec![]);
    let overview = overview_bounds(&zoomed, &display).expect("visible vector overview");
    assert_eq!(overview.height(), 24.0);
    assert!(overview.bottom() < image.top());
    let shading: Vec<_> = zoomed
        .shapes
        .iter()
        .filter_map(|shape| match &shape.shape {
            egui::Shape::Rect(rect) if rect.fill == egui::Color32::from_black_alpha(180) => {
                Some(rect.rect)
            }
            _ => None,
        })
        .collect();
    let quarter = overview.width() * 0.25;
    assert_eq!(
        shading,
        [
            egui::Rect::from_min_size(overview.min, egui::vec2(quarter, overview.height())),
            egui::Rect::from_min_size(
                egui::pos2(overview.right() - quarter, overview.top()),
                egui::vec2(quarter, overview.height()),
            ),
        ]
    );
    let target = egui::pos2(
        overview.left() + overview.width() * 0.75,
        overview.center().y,
    );
    image_frame(
        &context,
        &mut display,
        &frame,
        pointer_click(target, egui::PointerButton::Primary),
    );
    assert_eq!(
        display.viewport.uv_rect(),
        egui::Rect::from_min_max(egui::pos2(0.5, 0.0), egui::pos2(1.0, 1.0))
    );

    display.viewport.min_x = 1.0 - 1.0 / 277.0;
    let (close, image) = image_frame(&context, &mut display, &frame, vec![]);
    let close_overview = overview_bounds(&close, &display).expect("visible overview at high zoom");
    assert_eq!(close_overview, overview);
    assert!(close_overview.bottom() < image.top());
    assert!(
        close.shapes.iter().any(|shape| {
            matches!(&shape.shape, egui::Shape::Rect(rect)
            if rect.stroke.color == egui::Color32::WHITE
                && rect.rect.right() == overview.right()
                && rect.rect.height() == overview.height()
                && (1.5..=3.0).contains(&rect.rect.width()))
        }),
        "a one-sample range retains a visible outline at the edge"
    );
    display.show_overview = false;
    let (hidden, _) = image_frame(&context, &mut display, &frame, vec![]);
    assert!(overview_bounds(&hidden, &display).is_none());
}

#[test]
fn texture_limits_apply_to_live_and_inspected_images_before_upload() {
    use crate::fits_inspection::{InspectionArray, InspectionDataset};

    let live = ndarray_f32(2, 1025, NdArrayLayout::RowMajor, vec![1.0; 2050]);
    let fits = InspectionArray::new(
        InspectionDataset {
            index: 0,
            name: "Primary HDU".into(),
            shape: vec![2, 1025],
            units: None,
            source_type: "F64".into(),
            attributes: Default::default(),
            header: Vec::new(),
        },
        vec![1.0; 2050],
    )
    .unwrap();
    for frame in [&live as &dyn ScalarFrame, &fits] {
        let context = egui::Context::default();
        let mut display = ArrayDisplay::new(ScalarColormap::Grayscale);
        let _ = context.run_test_ui(
            egui::RawInput {
                max_texture_side: Some(1024),
                ..Default::default()
            },
            |ui| {
                let Err(error) = display.show(ui, frame, true) else {
                    panic!("oversized image should be rejected");
                };
                assert!(error.contains("1024-pixel texture side limit"));
                assert!(display.texture.is_none());
            },
        );
    }
}
