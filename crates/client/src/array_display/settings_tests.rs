use super::*;

#[test]
fn image_metadata_contains_sample_fields_without_gui_display_state() {
    let context = egui::Context::default();
    context.global_style_mut(|style| style.animation_time = 0.0);
    let mut frame = ndarray_f32(2, 2, NdArrayLayout::RowMajor, vec![0.0, 1.0, 2.0, 3.0]);
    frame.header = Some(crate::client::SampleHeader {
        sequence: 1234,
        timestamp_nanoseconds: Some(9876),
        flags: 0,
        offset: 0,
        discontinuity: false,
        corrupted: false,
    });
    let mut display = ArrayDisplay::new(ScalarColormap::Grayscale);
    let size = egui::vec2(700.0, 800.0);
    let output = settings_frame(&context, &mut display, Some(&frame), size, None);
    let header = rendered_text_position(&output, "Metadata").unwrap();
    settings_frame(&context, &mut display, Some(&frame), size, Some(header));
    let output = settings_frame(&context, &mut display, Some(&frame), size, None);
    for label in [
        "Dimensions",
        "Type",
        "Array schema",
        "Node ID",
        "Sequence",
        "1234",
        "Timestamp (ns)",
        "9876",
    ] {
        assert!(
            rendered_text_position(&output, label).is_some(),
            "missing {label}"
        );
    }
    for label in [
        "Snapshot revision",
        "Display range",
        "Native rank",
        "Acquisition sequence",
    ] {
        assert!(
            rendered_text_position(&output, label).is_none(),
            "unexpected {label}"
        );
    }
}

#[test]
fn percentile_label_and_entry_share_a_compact_settings_row() {
    let context = egui::Context::default();
    let mut display = ArrayDisplay::new(ScalarColormap::Grayscale);
    let frame = gray8(2, 2, vec![0, 1, 2, 3]);
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(320.0, 400.0),
        )),
        ..Default::default()
    };
    let _ = context.run_test_ui(input.clone(), |ui| {
        display.show_scale_settings(ui, Some(&frame))
    });
    let output = context.run_test_ui(input, |ui| display.show_scale_settings(ui, Some(&frame)));
    let label = rendered_text_position(&output, "Percentile").unwrap();
    let entry = rendered_text_position(&output, "99.99").unwrap();
    assert!(rendered_text_position(&output, "Apply").is_none());
    assert!(
        (label.y - entry.y).abs() < 1.0 && entry.x > label.x,
        "percentile entry must be beside its label: {label:?}, {entry:?}"
    );
}

#[test]
fn percentile_typing_commits_on_enter_or_focus_loss_and_escape_cancels() {
    for key in [Some(egui::Key::Enter), None, Some(egui::Key::Escape)] {
        let context = egui::Context::default();
        context.global_style_mut(|style| style.animation_time = 0.0);
        let frame = ndarray_f32(
            1,
            10,
            NdArrayLayout::RowMajor,
            (0..10).map(|value| value as f32).collect(),
        );
        let mut display = ArrayDisplay::new(ScalarColormap::Grayscale);
        let size = egui::vec2(320.0, 400.0);
        let output = settings_frame(&context, &mut display, Some(&frame), size, None);
        let header = rendered_text_position(&output, "Colour scale").unwrap();
        settings_frame(&context, &mut display, Some(&frame), size, Some(header));
        let output = settings_frame(&context, &mut display, Some(&frame), size, None);
        let entry = rendered_text_position(&output, "99.99").unwrap();
        settings_frame(&context, &mut display, Some(&frame), size, Some(entry));
        let before = (display.black, display.white);
        settings_input(
            &context,
            &mut display,
            Some(&frame),
            size,
            vec![egui::Event::Text("95".into())],
        );
        assert_eq!(display.scale_percentile, DEFAULT_SCALE_PERCENTILE);
        assert_eq!((display.black, display.white), before);
        let events = key.map_or_else(
            || pointer_click(egui::pos2(310.0, 390.0), egui::PointerButton::Primary),
            |key| {
                vec![egui::Event::Key {
                    key,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                }]
            },
        );
        settings_input(&context, &mut display, Some(&frame), size, events);
        settings_frame(&context, &mut display, Some(&frame), size, None);
        if key == Some(egui::Key::Escape) {
            for _ in 0..3 {
                settings_frame(&context, &mut display, Some(&frame), size, None);
                assert_eq!(display.scale_percentile, DEFAULT_SCALE_PERCENTILE);
                assert_eq!((display.black, display.white), before);
            }
        } else {
            assert_eq!(display.scale_percentile, 95.0);
            assert_eq!((display.black, display.white), scale_range(&frame, 95.0));
        }
    }
}

#[test]
fn percentile_drag_updates_levels_without_confirmation() {
    let context = egui::Context::default();
    let frame = ndarray_f32(
        1,
        10,
        NdArrayLayout::RowMajor,
        (0..10).map(|value| value as f32).collect(),
    );
    let mut display = ArrayDisplay::new(ScalarColormap::Grayscale);
    let mut render = |events| {
        context.run_test_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(320.0, 400.0),
                )),
                events,
                ..Default::default()
            },
            |ui| display.show_scale_settings(ui, Some(&frame)),
        )
    };
    render(vec![]);
    let output = render(vec![]);
    let entry = rendered_text_position(&output, "99.99").unwrap();
    render(vec![
        egui::Event::PointerMoved(entry),
        egui::Event::PointerButton {
            pos: entry,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        },
    ]);
    let moved = entry - egui::vec2(40.0, 0.0);
    render(vec![egui::Event::PointerMoved(moved)]);
    assert!(display.scale_percentile < DEFAULT_SCALE_PERCENTILE);
    assert_eq!(
        (display.black, display.white),
        scale_range(&frame, display.scale_percentile)
    );
}

fn text_rects(output: &egui::FullOutput, label: &str) -> Vec<egui::Rect> {
    fn collect(shape: &egui::Shape, label: &str, result: &mut Vec<egui::Rect>) {
        match shape {
            egui::Shape::Text(text) if text.galley.text() == label => {
                result.push(text.galley.rect.translate(text.pos.to_vec2()));
            }
            egui::Shape::Vec(shapes) => {
                for shape in shapes {
                    collect(shape, label, result);
                }
            }
            _ => {}
        }
    }
    let mut result = Vec::new();
    for shape in &output.shapes {
        collect(&shape.shape, label, &mut result);
    }
    result
}

fn text_rect(output: &egui::FullOutput, label: &str) -> egui::Rect {
    text_rects(output, label)
        .pop()
        .unwrap_or_else(|| panic!("missing text {label}"))
}

#[test]
fn image_settings_use_aligned_striped_rows_at_supported_widths_and_fonts() {
    for width in [240.0, 320.0, 480.0] {
        for dark in [false, true] {
            for font_scale in [1.0, 1.4] {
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
                display.measurements.selected = vec![RegionStatistic::Mean];
                let frame = gray8(2, 2, vec![0, 1, 2, 3]);
                let size = egui::vec2(width, 1800.0);
                for category in [
                    "Viewport",
                    "Colour scale",
                    "Colormap",
                    "Query region",
                    "Measurements",
                    "Metadata",
                ] {
                    let output = settings_frame(&context, &mut display, Some(&frame), size, None);
                    let header = rendered_text_position(&output, category).unwrap();
                    settings_frame(&context, &mut display, Some(&frame), size, Some(header));
                }
                settings_frame(&context, &mut display, Some(&frame), size, None);
                let output = settings_frame(&context, &mut display, Some(&frame), size, None);
                let labels = [
                    "Viewport",
                    "Percentile",
                    "Colormap",
                    "Show region",
                    "Scope",
                    "Dimensions",
                    "Type",
                ];
                let left = text_rect(&output, labels[0]).left();
                for label in labels {
                    let rect = text_rect(&output, label);
                    assert!(
                        (rect.left() - left).abs() < 1.0,
                        "unaligned {label}: {rect:?}"
                    );
                }
                for (label, value) in [
                    ("Viewport", "Whole image"),
                    ("Percentile", "99.99"),
                    ("Colormap", "Greys"),
                ] {
                    let label = text_rect(&output, label);
                    let value = text_rects(&output, value)
                        .into_iter()
                        .min_by(|a, b| {
                            (a.center().y - label.center().y)
                                .abs()
                                .total_cmp(&(b.center().y - label.center().y).abs())
                        })
                        .unwrap_or_else(|| panic!("missing value {value}"));
                    // ComboBox paints text inside a padded button frame. At enlarged
                    // fonts its text baseline can differ without leaving the grid row.
                    let tolerance = label.height().min(value.height()) * 0.25;
                    assert!(
                        (label.center().y - value.center().y).abs() <= tolerance,
                        "row differs at width {width}, scale {font_scale}: {label:?}, {value:?}"
                    );
                    assert!(
                        value.left() > label.right() && value.right() <= width,
                        "control exceeds row at width {width}, scale {font_scale}: {value:?}"
                    );
                }
                let stripes = output
                    .shapes
                    .iter()
                    .filter(|shape| {
                        matches!(&shape.shape, egui::Shape::Rect(rect)
                        if rect.fill == context.global_style().visuals.faint_bg_color)
                    })
                    .count();
                // Measurements includes all seven checkbox rows; Metadata has two.
                assert!(stripes >= 3, "settings row striping is missing");
            }
        }
    }
}

#[test]
fn measurement_checklist_keeps_all_choices_and_selection_order() {
    let context = egui::Context::default();
    context.global_style_mut(|style| style.animation_time = 0.0);
    let mut display = ArrayDisplay::new(ScalarColormap::Grayscale);
    let image = gray8(2, 2, vec![0, 1, 2, 3]);
    let size = egui::vec2(320.0, 1000.0);
    let output = settings_frame(&context, &mut display, Some(&image), size, None);
    let header = rendered_text_position(&output, "Measurements").unwrap();
    settings_frame(&context, &mut display, Some(&image), size, Some(header));
    let mut expected = Vec::new();
    for statistic in RegionStatistic::ALL.into_iter().rev() {
        let output = settings_frame(&context, &mut display, Some(&image), size, None);
        assert!(rendered_text_position(&output, "Scope").is_some());
        assert!(rendered_text_position(&output, "+ Add measurement").is_none());
        for choice in RegionStatistic::ALL {
            assert!(rendered_text_position(&output, choice.label()).is_some());
        }
        let checkbox = rendered_text_position(&output, statistic.label()).unwrap();
        settings_frame(&context, &mut display, Some(&image), size, Some(checkbox));
        expected.push(statistic);
        assert_eq!(display.measurements.selected, expected);
    }
    assert!(!display.query_enabled);
    for statistic in RegionStatistic::ALL {
        let output = settings_frame(&context, &mut display, Some(&image), size, None);
        let checkbox = rendered_text_position(&output, statistic.label()).unwrap();
        settings_frame(&context, &mut display, Some(&image), size, Some(checkbox));
        expected.retain(|selected| *selected != statistic);
        assert_eq!(display.measurements.selected, expected);
    }
    assert!(display.measurements.selected.is_empty());
    let output = settings_frame(&context, &mut display, Some(&image), size, None);
    for statistic in RegionStatistic::ALL {
        assert!(rendered_text_position(&output, statistic.label()).is_some());
    }
}

#[test]
fn component_measurements_share_the_image_header_and_grid() {
    let context = egui::Context::default();
    context.global_style_mut(|style| style.animation_time = 0.0);
    let mut display = ArrayDisplay::new(ScalarColormap::Grayscale);
    let mut component_selected = vec![true];
    let mut render = |events| {
        context.run_test_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(320.0, 1000.0),
                )),
                events,
                ..Default::default()
            },
            |ui| {
                display.show_display_settings(ui, None);
                display.show_measurements(ui, false, |ui| {
                    measurement_checkboxes(
                        ui,
                        &mut component_selected,
                        [(true, "Mean flux", "Mean flux over valid subapertures.")],
                    );
                });
            },
        )
    };
    let output = render(Vec::new());
    let header = rendered_text_position(&output, "Measurements").unwrap();
    render(pointer_click(header, egui::PointerButton::Primary));
    let output = render(Vec::new());
    assert_eq!(rendered_text_positions(&output, "Measurements").len(), 1);
    let generic = text_rect(&output, "RMS");
    let component = text_rect(&output, "Mean flux");
    assert!((generic.left() - component.left()).abs() < 1.0);
    assert!(component.top() > generic.bottom());
}

#[test]
fn image_inspection_keeps_opaque_optional_status_without_rendering_raw_bytes() {
    let context = egui::Context::default();
    context.global_style_mut(|style| style.animation_time = 0.0);
    let mut frame = gray8(1, 1, vec![7]);
    frame
        .metadata_records
        .push(crate::client::SampleMetadataRecord {
            timing: None,
            type_id: 0x3fe,
            name: "Unknown optional record".into(),
            validity: None,
            fields: vec![],
            bytes: vec![0x12, 0xfe],
        });
    let mut display = ArrayDisplay::new(ScalarColormap::Grayscale);
    let size = egui::vec2(700.0, 900.0);
    let output = settings_frame(&context, &mut display, Some(&frame), size, None);
    let header = rendered_text_position(&output, "Metadata").unwrap();
    settings_frame(&context, &mut display, Some(&frame), size, Some(header));
    let output = settings_frame(&context, &mut display, Some(&frame), size, None);
    assert!(rendered_text_position(&output, "Opaque optional record").is_none());
    let record = rendered_text_position(&output, "Details").unwrap();
    settings_frame(&context, &mut display, Some(&frame), size, Some(record));
    let output = settings_frame(&context, &mut display, Some(&frame), size, None);
    for label in ["Opaque optional record", "Unknown optional record"] {
        assert!(
            rendered_text_position(&output, label).is_some(),
            "missing {label}"
        );
    }
    assert!(rendered_text_position(&output, "Raw bytes: 12fe").is_none());
}

#[test]
fn image_export_click_freezes_raw_wide_integers_independent_of_levels() {
    let context = egui::Context::default();
    context.global_style_mut(|style| style.animation_time = 0.0);
    crate::export::set_available(&context);
    let mut source = ndarray_f32(2, 2, NdArrayLayout::RowMajor, vec![0.0; 4]);
    source.element_type = NdArrayElementType::U64Le;
    let raw: Vec<u8> = [0_u64, 9_007_199_254_740_993, 1_u64 << 63, u64::MAX]
        .into_iter()
        .flat_map(u64::to_le_bytes)
        .collect();
    source.bytes = std::sync::Arc::new(crate::client::SampleBytes::new(raw.clone()));
    let mut display = ArrayDisplay::new(ScalarColormap::Viridis);
    display.black = 42.0;
    display.white = 43.0;
    display.levels_initialized = true;
    let size = egui::vec2(700.0, 800.0);
    let output = settings_frame(&context, &mut display, Some(&source), size, None);
    let header = rendered_text_position(&output, "Export").unwrap();
    settings_frame(&context, &mut display, Some(&source), size, Some(header));
    let output = settings_frame(&context, &mut display, Some(&source), size, None);
    let button = rendered_text_position(&output, "Export FITS…").unwrap();
    settings_frame(&context, &mut display, Some(&source), size, Some(button));
    let export = crate::export::take(&context).unwrap();
    source.bytes = std::sync::Arc::new(crate::client::SampleBytes::new(vec![0; raw.len()]));
    assert_eq!(&export.request.array.bytes[..], raw.as_slice());
    assert_eq!(export.request.properties["presentation"]["black"], 42.0);
    assert_eq!(export.request.properties["presentation"]["white"], 43.0);
    assert!(crate::fits_export::encode_fits(&export.request).is_ok());
    assert!(crate::export::take(&context).is_none());
}

#[test]
fn populated_metadata_renders_once_with_exact_unsigned_timestamp() {
    use crate::client::SampleMetadataRecord;
    let context = egui::Context::default();
    context.global_style_mut(|style| style.animation_time = 0.0);
    let mut frame = gray8(1, 1, vec![7]);
    frame.header = Some(crate::client::SampleHeader {
        sequence: 23,
        timestamp_nanoseconds: Some(456),
        flags: 0,
        offset: 0,
        discontinuity: false,
        corrupted: false,
    });
    frame.metadata_records = [
        (
            1,
            vec![
                ("Publication sequence", "23"),
                ("Presentation timestamp (ns)", "456"),
            ],
        ),
        (
            0x300,
            vec![
                ("Acquisition sequence", "22"),
                ("Domain", "0123456789abcdef"),
            ],
        ),
        (
            0x305,
            vec![("Timestamp (ns)", "18446744073709551614"), ("Clock", "TAI")],
        ),
        (0x301, vec![("Duration (ns)", "9007199254740993")]),
        (0x303, vec![("Optical classification", "fringed")]),
        (0x304, vec![("Electrical classification", "absent")]),
    ]
    .into_iter()
    .map(|(type_id, fields)| SampleMetadataRecord {
        timing: match type_id {
            0x301 => Some(crate::client::SampleTiming::Exposure {
                clock: crate::client::SampleClock::Unavailable,
                start_nanoseconds: None,
                duration_nanoseconds: Some("9007199254740993".into()),
            }),
            0x305 => Some(crate::client::SampleTiming::Reference {
                clock: crate::client::SampleClock::Tai,
                timestamp_nanoseconds: "18446744073709551614".into(),
                duration_nanoseconds: None,
            }),
            _ => None,
        },
        type_id,
        name: "Fixture record".into(),
        validity: Some(true),
        fields: fields
            .into_iter()
            .map(|(name, value)| (name.into(), value.into()))
            .collect(),
        bytes: vec![],
    })
    .collect();
    let mut display = ArrayDisplay::new(ScalarColormap::Grayscale);
    let size = egui::vec2(350.0, 1000.0);
    let output = settings_frame(&context, &mut display, Some(&frame), size, None);
    let header = rendered_text_position(&output, "Metadata").unwrap();
    settings_frame(&context, &mut display, Some(&frame), size, Some(header));
    let output = settings_frame(&context, &mut display, Some(&frame), size, None);
    for label in [
        "Header sequence",
        "Source sequence",
        "Timestamp (ns)",
        "Clock",
        "18446744073709551614",
        "TAI",
        "Exposure duration (ns)",
        "9007199254740993",
        "Chopping",
        "fringed",
        "Details",
    ] {
        assert_eq!(
            rendered_text_positions(&output, label).len(),
            1,
            "expected one {label}"
        );
    }
    let timestamp_label = text_rect(&output, "Timestamp (ns)");
    let timestamp_value = text_rect(&output, "18446744073709551614");
    assert!(timestamp_value.left() > timestamp_label.left());
    for label in [
        "Publication sequence",
        "Presentation timestamp (ns)",
        "456",
        "Domain",
        "0123456789abcdef",
        "Trigger",
        "absent",
        "Allocated; unavailable",
        "Event 1",
    ] {
        assert!(
            rendered_text_position(&output, label).is_none(),
            "unexpected {label}"
        );
    }
    let details = rendered_text_position(&output, "Details").unwrap();
    settings_frame(&context, &mut display, Some(&frame), size, Some(details));
    let output = settings_frame(&context, &mut display, Some(&frame), size, None);
    for label in ["Publication sequence", "Acquisition sequence"] {
        assert_eq!(rendered_text_positions(&output, label).len(), 1);
    }
    let acquisition_label = text_rect(&output, "Acquisition sequence");
    let acquisition_value = rendered_text_positions(&output, "22")
        .into_iter()
        .find(|position| (position.y - acquisition_label.center().y).abs() < 2.0)
        .expect("acquisition row value");
    let publication_value = rendered_text_positions(&output, "23")
        .into_iter()
        .find(|position| position.y > details.y)
        .expect("publication row value");
    assert!(
        (publication_value.x - acquisition_value.x).abs() < 1.0,
        "record value columns should align despite long labels"
    );
    assert!(
        acquisition_value.x > acquisition_label.left(),
        "acquisition value should occupy the grid value column"
    );
}

#[test]
fn settings_search_finds_configured_colormaps_and_measurement_labels() {
    let context = egui::Context::default();
    context.global_style_mut(|style| style.animation_time = 0.0);
    let mut display = ArrayDisplay::new(ScalarColormap::Grayscale);
    let mut catalog = crate::operator_view::ColormapCatalog::default();
    catalog
        .append_yaml("schema_version: 1\ncolormap:\n- id: basalt\n  name: Basalt stone\n  colors: [[0,0,0],[255,255,255]]\n")
        .unwrap();
    display.set_colormaps(Arc::new(catalog));
    for (query, label) in [
        ("STONE bas", "Colormap"),
        ("sym log", "Colour scale"),
        ("std dev", "Std deviation"),
        ("sum", "Sum"),
    ] {
        let output = context.run_test_ui(egui::RawInput::default(), |ui| {
            let id = ui.make_persistent_id(("settings-search", "image"));
            ui.data_mut(|data| data.insert_temp(id, query.to_owned()));
            crate::settings_search::show(ui, "image", |ui| {
                display.show_display_settings(ui, None);
                display.show_measurements(ui, false, |_| {});
            });
        });
        assert!(
            rendered_text_position(&output, label).is_some(),
            "missing {label} for {query}"
        );
        assert!(rendered_text_position(&output, "No matching settings").is_none());
    }
}

#[test]
fn histogram_comboboxes_work_in_drawer_and_popup() {
    for popup in [false, true] {
        let context = egui::Context::default();
        context.global_style_mut(|style| style.animation_time = 0.0);
        let mut display = ArrayDisplay::new(ScalarColormap::Grayscale);
        let parent = egui::LayerId::new(
            egui::Order::Foreground,
            egui::Id::unique("histogram-scope-settings-test"),
        );
        let paint = |display: &mut ArrayDisplay, click: Option<egui::Pos2>| {
            context.run_test_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(600.0, 400.0),
                    )),
                    events: click.map_or_else(Vec::new, |pos| {
                        pointer_click(pos, egui::PointerButton::Primary)
                    }),
                    ..Default::default()
                },
                |ui| {
                    if popup {
                        egui::Area::new(parent.id)
                            .order(parent.order)
                            .fixed_pos(egui::pos2(20.0, 20.0))
                            .show(&context, |ui| {
                                ui.set_width(360.0);
                                display.show_histogram_settings(ui, None);
                                // The dropdown opens over the rest of Settings.
                                ui.add_space(180.0);
                            });
                        context.move_to_top(parent);
                    } else {
                        display.show_histogram_settings(ui, None);
                    }
                },
            )
        };

        paint(&mut display, None);
        let output = paint(&mut display, None);
        let header = rendered_text_position(&output, "Histogram").unwrap();
        paint(&mut display, Some(header));
        let output = paint(&mut display, None);
        assert!(rendered_text_position(&output, "Scope").is_some());
        assert!(rendered_text_position(&output, "Whole image").is_none());
        let combo = rendered_text_position(&output, "Off").unwrap();
        paint(&mut display, Some(combo));
        let output = paint(&mut display, None);
        assert!(rendered_text_position(&output, "Whole image").is_some());
        let region = rendered_text_position(&output, "Query region").unwrap();
        if popup {
            let menu = context.layer_id_at(region).unwrap();
            assert_eq!(menu.order, parent.order);
            assert_ne!(menu, parent);
        }
        paint(&mut display, Some(region));
        assert_eq!(display.histogram_scope, Some(MeasurementScope::QueryRegion));

        let output = paint(&mut display, None);
        let bins = rendered_text_position(&output, "64").unwrap();
        paint(&mut display, Some(bins));
        let output = paint(&mut display, None);
        for label in ["32", "128", "256"] {
            assert!(rendered_text_position(&output, label).is_some());
        }
        paint(
            &mut display,
            Some(rendered_text_position(&output, "256").unwrap()),
        );
        assert_eq!(display.histogram_bins, 256);
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn switching_range_in_image_settings_holds_the_current_bounds_and_resets() {
    use egui_kittest::{Harness, kittest::Queryable as _};
    let image = gray8(2, 1, vec![10, 40]);
    let mut display = ArrayDisplay::new(ScalarColormap::Grayscale);
    display.initialize_levels(&image);
    let mut harness = Harness::builder()
        .with_size(egui::vec2(380., 420.))
        .build_ui_state(
            |ui, display: &mut ArrayDisplay| display.show_scale_settings(ui, Some(&image)),
            display,
        );
    for mode in [
        DisplayRange::Auto,
        DisplayRange::Hold,
        DisplayRange::Custom,
        DisplayRange::Symmetric,
    ] {
        harness
            .get_by_role_and_label(egui::Role::ComboBox, "Range")
            .click();
        harness.run_steps(3);
        harness.get_by_label(mode.label()).click();
        harness.run_steps(3);
        assert_eq!(harness.state().range, mode);
        let bounds = harness.state().presentation().levels;
        if mode == DisplayRange::Auto {
            assert_eq!(bounds, None);
        } else {
            let black = if mode == DisplayRange::Symmetric {
                -40.
            } else {
                10.
            };
            assert_eq!(bounds, Some(DisplayLevels { black, white: 40. }));
        }
    }
    harness.get_by_label("Limit ±");
    harness.get_by_label("Reset levels").click();
    harness.run_steps(3);
    assert_eq!(harness.state().range, DisplayRange::Hold);
    assert_eq!(harness.state().black, 10.);
}

#[test]
fn auto_levels_follow_revisions_and_saved_percentiles_without_saving_live_bounds() {
    let mut display = ArrayDisplay::new(ScalarColormap::Grayscale);
    display.range = DisplayRange::Auto;
    display.scale_percentile = 75.;
    let first = gray8(3, 1, vec![0, 10, 20]);
    let mut next = gray8(3, 1, vec![20, 30, 40]);
    display.initialize_levels(&first);
    assert_eq!((display.black, display.white), (5., 15.));
    display.initialize_levels(&next); // Identical revision reuses the computed bounds.
    assert_eq!(display.black, 5.);
    next.sample_revision += 1;
    display.initialize_levels(&next);
    assert_eq!((display.black, display.white), (25., 35.));
    let json = serde_json::to_string(&display.presentation()).unwrap();
    let saved: ArrayPresentation = serde_json::from_str(&json).unwrap();
    assert_eq!(saved.levels, None);
    let mut copy = display.copy_with_settings(&saved);
    copy.initialize_levels(&first);
    assert_eq!(
        (copy.range, copy.black, copy.white),
        (DisplayRange::Auto, 5., 15.)
    );
    let mut legacy = serde_json::to_value(saved).unwrap();
    legacy.as_object_mut().unwrap().remove("range");
    legacy.as_object_mut().unwrap().remove("percentile");
    let old: ArrayPresentation = serde_json::from_value(legacy).unwrap();
    assert_eq!(
        (old.range, old.percentile),
        (DisplayRange::Hold, DEFAULT_SCALE_PERCENTILE)
    );
}

#[test]
fn image_range_keyboard_edits_commit_cancel_and_validate() {
    let context = egui::Context::default();
    context.global_style_mut(|style| style.animation_time = 0.);
    let image = gray8(2, 1, vec![10, 40]);
    let mut display = ArrayDisplay::new(ScalarColormap::Grayscale);
    let size = egui::vec2(380., 700.);
    let output = settings_frame(&context, &mut display, Some(&image), size, None);
    let header = rendered_text_position(&output, "Colour scale").unwrap();
    settings_frame(&context, &mut display, Some(&image), size, Some(header));
    for (mode, label, input, key, expected) in [
        (
            DisplayRange::Hold,
            "Black",
            "2",
            egui::Key::Escape,
            (10., 40.),
        ),
        (
            DisplayRange::Hold,
            "Black",
            "2",
            egui::Key::Enter,
            (2., 40.),
        ),
        (
            DisplayRange::Custom,
            "White",
            "1",
            egui::Key::Enter,
            (2., 40.),
        ),
        (
            DisplayRange::Symmetric,
            "Limit ±",
            "30",
            egui::Key::Enter,
            (-30., 30.),
        ),
    ] {
        if mode == DisplayRange::Symmetric {
            display.range = mode;
            display.black = -display.white;
        }
        assert_eq!(display.range, mode);
        let output = settings_frame(&context, &mut display, Some(&image), size, None);
        let y = rendered_text_position(&output, label).unwrap().y;
        let x = rendered_text_position(&output, "99.99").unwrap().x;
        settings_frame(
            &context,
            &mut display,
            Some(&image),
            size,
            Some(egui::pos2(x, y)),
        );
        settings_input(
            &context,
            &mut display,
            Some(&image),
            size,
            vec![egui::Event::Text(input.into())],
        );
        settings_input(
            &context,
            &mut display,
            Some(&image),
            size,
            vec![egui::Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
        );
        settings_frame(&context, &mut display, Some(&image), size, None);
        assert_eq!((display.black, display.white), expected, "{label} {key:?}");
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn detector_range_tracks_digitizer_codes_not_the_brightest_pixel() {
    use egui_kittest::{Harness, kittest::Queryable as _};
    let mut image = ndarray_f32(2, 2, NdArrayLayout::RowMajor, vec![]);
    image.element_type = NdArrayElementType::U16Le;
    image.bytes = Arc::new(SampleBytes::new(
        [0u16, 10, 4094, 4095]
            .into_iter()
            .flat_map(u16::to_le_bytes)
            .collect(),
    ));
    let mut display = ArrayDisplay::new(ScalarColormap::Grayscale);
    display.detector = DetectorScale::Presets;
    display.initialize_levels(&image);
    let mut harness = Harness::builder()
        .with_size(egui::vec2(380., 480.))
        .build_ui_state(
            |ui, display: &mut ArrayDisplay| display.show_scale_settings(ui, Some(&image)),
            display,
        );
    harness
        .get_by_role_and_label(egui::Role::ComboBox, "Range")
        .click();
    harness.run_steps(3);
    harness.get_by_label("Detector 12-bit (0–4095 ADU)").click();
    harness.run_steps(3);
    let saved = harness.state().presentation();
    drop(harness);
    let ctx = egui::Context::default();
    let mut display = ArrayDisplay::new(ScalarColormap::Grayscale);
    display.detector = DetectorScale::Presets;
    display.restore_presentation(&saved);
    let paint =
        |d: &mut ArrayDisplay, frame: &dyn ScalarFrame| image_frame(&ctx, d, frame, vec![]).0;
    assert!(
        rendered_text_position(&paint(&mut display, &image), "1 saturated ≥ 4095 ADU").is_some()
    );
    image.bytes = Arc::new(SampleBytes::new(vec![0; 8]));
    image.sample_revision += 1;
    assert!(
        rendered_text_position(&paint(&mut display, &image), "1 saturated ≥ 4095 ADU").is_none()
    );
    assert_eq!((display.black, display.white), (0., 4095.));
    display.detector = DetectorScale::Declared(1023.try_into().unwrap());
    display.restore_presentation(&saved);
    assert_eq!((display.black, display.white), (0., 1023.));
    assert!(
        display
            .detector
            .choices(Scale::Log)
            .all(|m| !matches!(m, DisplayRange::Detector(_)))
    );
    display.detector = DetectorScale::None;
    display.restore_presentation(&saved);
    assert_eq!(display.range, DisplayRange::Hold);
    assert!(!display.levels_initialized);
}

#[test]
fn published_limit_rebinds_detector_levels_only() {
    let mut display = ArrayDisplay::new(ScalarColormap::Grayscale);
    let max = std::num::NonZeroU16::new(4095).unwrap();
    let other = std::num::NonZeroU16::new(1023).unwrap();
    display.detector = DetectorScale::Declared(other);
    display.range = DisplayRange::Detector(other);
    display.set_detector(display.detector.with_source(Some(max)));
    assert_eq!(display.range, DisplayRange::Detector(max));
    assert_eq!((display.black, display.white), (0., 4095.));
    assert!(display.levels_initialized);
    display.set_detector(DetectorScale::Presets);
    assert_eq!(display.range, DisplayRange::Hold);
    assert!(!display.levels_initialized);
    display.range = DisplayRange::Custom;
    display.white = 32.;
    display.set_detector(DetectorScale::Published(other));
    assert_eq!(display.range, DisplayRange::Custom);
    assert_eq!(display.white, 32.);
    assert_eq!(display.detector.limit(display.range), Some(other));
}
