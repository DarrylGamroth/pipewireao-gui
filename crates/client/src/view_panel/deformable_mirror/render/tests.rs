use super::*;
use crate::test_ui::HeadlessContext as _;
use crate::view_panel::deformable_mirror::fixture::DeformableMirrorFixture;

fn annular_grid(rows: usize, columns: usize) -> super::super::input::ActuatorMapLayout {
    use super::super::input::{Actuator, ActuatorMapLayout, MapBoundary};
    let pitch = 2.2 / (rows.max(columns) - 1) as f32;
    let mut layout = ActuatorMapLayout {
        rows,
        columns,
        actuators: (0..rows)
            .flat_map(|row| {
                (0..columns).map(move |column| Actuator {
                    index: row * columns + column,
                    row: row + 1,
                    column: column + 1,
                    position: [
                        (column as f32 - (columns - 1) as f32 * 0.5) * pitch,
                        (row as f32 - (rows - 1) as f32 * 0.5) * pitch,
                    ],
                    correction_role: None,
                    health: None,
                })
            })
            .collect(),
        display_radius: 1.1,
        boundary: MapBoundary::Pupil {
            outer_radius: 1.0,
            inner_radius: 0.15,
        },
        cartesian: true,
        clear_aperture_radius: None,
        pupil_center: [0.0; 2],
        map_radii: Vec::new(),
    };
    layout.prepare_map_radii();
    layout
}

#[test]
fn dm_map_pupil_outline_is_above_fills_and_below_clipping() {
    let layout = annular_grid(48, 48);
    let values = vec![0.5; layout.actuators.len()];
    let mut clipping = vec![0.0; values.len()];
    clipping[0] = 1.0;
    let output = egui::Context::default().run_test_ui(egui::RawInput::default(), |ui| {
        paint_actuator_map(
            ui.painter(),
            Rect::from_min_size(Pos2::ZERO, egui::vec2(650.0, 650.0)),
            ActuatorMapInput::new(&layout, &values).unwrap(),
            1.0,
            &crate::operator_view::ScalarColormap::blue_white_red(),
            ActuatorHighlights {
                clipping: &clipping,
                ..Default::default()
            },
            MapRenderOptions {
                show_correction_roles: false,
                smoothing: None,
            },
        );
    });
    let circles: Vec<_> = output
        .shapes
        .iter()
        .enumerate()
        .filter_map(|(index, shape)| match &shape.shape {
            egui::Shape::Circle(circle) => Some((index, circle)),
            _ => None,
        })
        .collect();
    let last_fill = circles
        .iter()
        .filter(|(_, circle)| circle.fill != Color32::TRANSPARENT)
        .map(|(index, _)| *index)
        .max()
        .unwrap();
    let boundaries: Vec<_> = circles
        .iter()
        .filter(|(_, circle)| circle.radius > 20.0)
        .map(|(index, _)| *index)
        .collect();
    assert!(!boundaries.is_empty());
    assert!(
        boundaries.iter().all(|index| *index > last_fill),
        "actuator fills cover the pupil outline"
    );
    let clip = circles
        .iter()
        .find(|(_, circle)| circle.stroke.color == clipping_color(1.0))
        .unwrap()
        .0;
    assert!(
        boundaries.iter().all(|index| *index < clip),
        "pupil outline covers clipping feedback"
    );
}

#[test]
fn automatic_scale_is_symmetric_and_finite() {
    assert_eq!(automatic_symmetric_limit(&[-2.0, 1.0]), 2.0);
    assert_eq!(automatic_symmetric_limit(&[f32::NAN]), 1.0e-6);
    assert_eq!(automatic_symmetric_limit(&[]), 1.0e-6);
    assert_eq!(automatic_symmetric_limit(&[3e-9, -1e-9]), 3e-9);
    assert_eq!(
        value_color(
            3e-9,
            3e-9,
            &crate::operator_view::ScalarColormap::blue_white_red()
        ),
        value_color(
            3.,
            3.,
            &crate::operator_view::ScalarColormap::blue_white_red()
        )
    );
    assert_eq!(
        value_color(
            -3e-9,
            3e-9,
            &crate::operator_view::ScalarColormap::blue_white_red()
        ),
        value_color(
            -3.,
            3.,
            &crate::operator_view::ScalarColormap::blue_white_red()
        )
    );
}

#[test]
fn scientific_colour_labels_stay_inside_a_narrow_canvas() {
    let context = egui::Context::default();
    let mut canvas = Rect::NOTHING;
    let output = context.run_test_ui(egui::RawInput::default(), |ui| {
        canvas = ui
            .allocate_response(egui::vec2(160., 180.), egui::Sense::hover())
            .rect;
        crate::scalar_viewport::paint_colorbar(
            ui,
            canvas,
            &crate::operator_view::ScalarColormap::blue_white_red(),
            Some((-3e-9, 3e-9)),
        );
    });
    let labels = output
        .shapes
        .iter()
        .filter_map(|shape| match &shape.shape {
            egui::Shape::Text(text) => {
                Some((text.galley.text(), shape.shape.visual_bounding_rect()))
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(labels.len(), 2);
    assert_eq!(labels[0].0, "3.000e-9");
    assert_eq!(labels[1].0, "-3.000e-9");
    assert!(
        labels
            .iter()
            .all(|(_, bounds)| canvas.contains_rect(*bounds))
    );
}

#[test]
fn legend_words_use_theme_text_color_in_both_themes() {
    for visuals in [egui::Visuals::light(), egui::Visuals::dark()] {
        let context = egui::Context::default();
        context.set_visuals(visuals);
        let expected = context.global_style().visuals.text_color();
        let output = context.run_test_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(900.0, 300.0))),
                ..Default::default()
            },
            show_actuator_legends,
        );
        let marker_backdrops = output
            .shapes
            .iter()
            .filter(|shape| {
                matches!(
                    &shape.shape,
                    egui::Shape::Rect(rect) if rect.fill == Color32::from_gray(28)
                )
            })
            .count();
        assert_eq!(
            marker_backdrops, 9,
            "every legend marker needs map contrast"
        );
        for label in [
            "Directly controlled",
            "Extrapolated",
            "No correction",
            "Unavailable",
            "Healthy",
            "Degraded",
            "Dead",
            "Unknown",
            "Clipping",
        ] {
            let text = output
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) if text.galley.text() == label => Some(text),
                    _ => None,
                })
                .unwrap_or_else(|| panic!("missing legend label {label}"));
            for section in &text.galley.job.sections {
                let color = text.override_text_color.unwrap_or_else(|| {
                    if section.format.color == Color32::PLACEHOLDER {
                        text.fallback_color
                    } else {
                        section.format.color
                    }
                });
                assert_eq!(color, expected, "legend label {label} is hard to read");
            }
        }
    }
}

#[test]
fn map_selection_uses_declared_actuator_positions() {
    let fixture = DeformableMirrorFixture::new();
    let rect = Rect::from_min_size(Pos2::ZERO, egui::vec2(500.0, 500.0));
    let actuator = fixture.layout.actuators[fixture.layout.actuators.len() / 2];
    let pointer = map_position(
        layout_viewport(rect, &fixture.layout),
        actuator.position,
        fixture.layout.display_radius,
    );

    assert_eq!(
        nearest_map_actuator(
            rect,
            ActuatorMapInput::new(&fixture.layout, &fixture.demanded).unwrap(),
            pointer
        ),
        Some(actuator.index)
    );
}

#[test]
fn tiny_map_viewports_have_finite_nonnegative_extent() {
    let fixture = DeformableMirrorFixture::new();
    let context = egui::Context::default();
    for size in [
        egui::vec2(1.0, 1.0),
        egui::vec2(80.0, 40.0),
        egui::vec2(500.0, 300.0),
    ] {
        let rect = Rect::from_min_size(Pos2::ZERO, size);
        let pupil = layout_viewport(rect, &fixture.layout);
        assert!(pupil.is_finite() && pupil.width() >= 0.0 && pupil.height() >= 0.0);
        let input = ActuatorMapInput::new(&fixture.layout, &fixture.demanded).unwrap();
        let output = context.run_test_ui(egui::RawInput::default(), |ui| {
            paint_actuator_map(
                ui.painter(),
                rect,
                input,
                1.0,
                &crate::operator_view::ScalarColormap::blue_white_red(),
                ActuatorHighlights::default(),
                MapRenderOptions {
                    show_correction_roles: true,
                    smoothing: None,
                },
            );
        });
        assert!(
            output
                .shapes
                .iter()
                .all(|shape| shape.shape.visual_bounding_rect().is_finite())
        );
    }
}

#[test]
fn csv_retains_actuator_order() {
    assert_eq!(
        values_as_csv(&[0.25, -0.5]),
        "actuator_index,value\n0,0.250000000\n1,-0.500000000\n"
    );
}

#[test]
fn selection_and_hover_rings_follow_the_displayed_actuator_size() {
    for radius in [1.5, 2.0, 4.0, 12.0] {
        let output = egui::Context::default().run_test_ui(egui::RawInput::default(), |ui| {
            paint_actuator_marker(
                ui.painter(),
                egui::pos2(30.0, 30.0),
                radius,
                (None, None),
                0.0,
                true,
                true,
            );
        });
        let rings = output
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Circle(circle)
                    if circle.stroke.color == Color32::WHITE
                        || circle.stroke.color == Color32::from_rgb(255, 235, 115) =>
                {
                    Some(circle)
                }
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(rings.len(), 2);
        for ring in rings {
            assert!(
                ring.radius <= radius * 1.5,
                "ring eclipses neighboring actuators: {ring:?}"
            );
            assert!(ring.stroke.width <= radius.max(0.75));
        }
    }
}

#[test]
fn clipping_ring_opacity_follows_the_attack_hold_and_fade() {
    use crate::view_panel::deformable_mirror::{
        clipping::ClippingEnvelope,
        fixture::{ActuatorClipping, ClipSide},
    };
    let context = egui::Context::default();
    let mut meter = ClippingEnvelope::default();
    for step in 0..=174 {
        let time = f64::from(step) * 0.01;
        let side = (1..=8).contains(&step).then_some(ClipSide::Upper);
        meter.update(
            time,
            &[ActuatorClipping {
                side,
                last_sequence: u64::from(step > 0),
            }],
        );
        let level = meter.actuator_levels()[0];
        let output = context.run_test_ui(egui::RawInput::default(), |ui| {
            paint_clipping_marker(ui.painter(), egui::pos2(30.0, 30.0), 6.0, level);
        });
        let rings = output
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Circle(circle) => Some(circle),
                _ => None,
            })
            .collect::<Vec<_>>();
        if level <= 1.0e-3 {
            assert!(rings.is_empty());
        } else {
            assert_eq!(rings.len(), 1);
            assert_eq!(
                rings[0].stroke.color,
                Color32::from_rgba_unmultiplied(255, 55, 45, (255.0 * level).round() as u8)
            );
            if step == 4 {
                assert_eq!(rings[0].stroke.color.a(), 128);
            }
            if (8..32).contains(&step) {
                assert_eq!(rings[0].stroke.color.a(), 255);
            }
        }
        if step == 174 {
            assert!(rings.is_empty());
        }
    }
}

#[test]
fn owner_and_default_pupil_rings_preserve_registered_positions_and_hits() {
    use crate::view_panel::deformable_mirror::live_data::{NativeDmData, tests::binding};
    for (registered, declared) in [(false, false), (true, false), (true, true)] {
        let mut binding = binding();
        if registered {
            binding.pupil_coordinates = Some(vec![[0.5, 0.7], [-0.2, -0.3], [1.25, 0.1]]);
        }
        if declared {
            binding.pupil = Some(crate::operator_view::NativeDeformableMirrorPupil {
                outer_radius: 1.0,
                inner_radius: 0.3,
            });
        }
        let data = NativeDmData::new(binding);
        let input = ActuatorMapInput::new(&data.surface_layout, &[1.0, 2.0, 3.0]).unwrap();
        let context = egui::Context::default();
        let rect = Rect::from_min_size(Pos2::ZERO, egui::vec2(500.0, 400.0));
        let output = context.run_test_ui(egui::RawInput::default(), |ui| {
            paint_actuator_map(
                ui.painter(),
                rect,
                input,
                3.0,
                &crate::operator_view::ScalarColormap::blue_white_red(),
                ActuatorHighlights::default(),
                MapRenderOptions {
                    show_correction_roles: true,
                    smoothing: None,
                },
            );
        });
        let rings: Vec<_> = output
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Circle(circle) if circle.stroke.color == Color32::from_gray(170) => {
                    Some(circle.radius)
                }
                _ => None,
            })
            .collect();
        if declared {
            assert_eq!(rings.len(), 2);
            assert!((rings[1] / rings[0] - 0.3).abs() < 1e-6);
        } else {
            assert_eq!(
                rings.len(),
                1,
                "default pupil is an unobstructed unit circle"
            );
        }
        let expected_radius = layout_viewport(rect, &data.surface_layout).width() * 0.46
            / data.surface_layout.display_radius;
        assert!((rings[0] - expected_radius).abs() <= 4.0 * f32::EPSILON * expected_radius);
        for actuator in &data.surface_layout.actuators {
            let pointer = map_position(
                layout_viewport(rect, &data.surface_layout),
                actuator.position,
                data.surface_layout.display_radius,
            );
            assert_eq!(
                nearest_map_actuator(rect, input, pointer),
                Some(actuator.index)
            );
            if registered && actuator.index == 0 {
                assert!(pointer.y < layout_viewport(rect, &data.surface_layout).center().y);
            }
        }
    }
}

#[test]
fn offset_pupil_rings_bounds_and_hits_share_the_smoothed_and_raw_viewport() {
    for smooth in [false, true] {
        let mut layout = annular_grid(3, 3);
        layout.pupil_center = [1.4, -0.6];
        let values = vec![0.5; layout.actuators.len()];
        let input = ActuatorMapInput::new(&layout, &values).unwrap();
        let rect = Rect::from_min_size(Pos2::ZERO, egui::vec2(360.0, 220.0));
        let viewport = layout_viewport(rect, &layout);
        let center = map_position(viewport, layout.pupil_center, layout.display_radius);
        let bounds = map_bounds(&layout);
        assert!(bounds.contains(Pos2::new(
            2.4 / layout.display_radius,
            -0.6 / layout.display_radius
        )));
        assert_ne!(center, viewport.center());
        let mut smoothing = SmoothedMap::default();
        assert!(smoothing.unavailable_reason(&layout).is_none());
        let context = egui::Context::default();
        let output = context.run_test_ui(egui::RawInput::default(), |ui| {
            paint_actuator_map(
                ui.painter(),
                rect,
                input,
                1.0,
                &crate::operator_view::ScalarColormap::blue_white_red(),
                ActuatorHighlights::default(),
                MapRenderOptions {
                    show_correction_roles: false,
                    smoothing: smooth.then_some(&mut smoothing),
                },
            );
        });
        let rings: Vec<_> = output
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Circle(circle) if circle.stroke.color == Color32::from_gray(170) => {
                    Some(circle)
                }
                _ => None,
            })
            .collect();
        assert_eq!(rings.len(), 2);
        assert!((rings[1].radius / rings[0].radius - 0.15).abs() < 1e-6);
        for ring in rings {
            assert_eq!(ring.center, center);
            assert!(rect.contains_rect(Rect::from_center_size(
                center,
                egui::Vec2::splat(2.0 * ring.radius)
            )));
        }
        for actuator in &layout.actuators {
            let position = map_position(viewport, actuator.position, layout.display_radius);
            assert_eq!(
                nearest_map_actuator(rect, input, position),
                Some(actuator.index)
            );
        }
    }
}

#[test]
fn accepted_large_pupil_radii_produce_finite_map_shapes() {
    use crate::view_panel::deformable_mirror::live_data::{NativeDmData, tests::binding};
    let radius = f64::from(f32::MAX / 8.0);
    let mut binding = binding();
    binding.pupil_coordinates = Some(vec![
        [radius / 2.0, 0.0],
        [0.0, radius / 2.0],
        [-radius / 2.0, 0.0],
    ]);
    binding.pupil = Some(crate::operator_view::NativeDeformableMirrorPupil {
        outer_radius: radius,
        inner_radius: radius * 0.3,
    });
    let data = NativeDmData::new(binding);
    let input = ActuatorMapInput::new(&data.surface_layout, &[1.0, 2.0, 3.0]).unwrap();
    let context = egui::Context::default();
    let output = context.run_test_ui(egui::RawInput::default(), |ui| {
        paint_actuator_map(
            ui.painter(),
            Rect::from_min_size(Pos2::ZERO, egui::vec2(400.0, 400.0)),
            input,
            3.0,
            &crate::operator_view::ScalarColormap::blue_white_red(),
            ActuatorHighlights::default(),
            MapRenderOptions {
                show_correction_roles: true,
                smoothing: None,
            },
        );
    });
    assert!(
        output
            .shapes
            .iter()
            .all(|shape| shape.shape.visual_bounding_rect().is_finite())
    );
}

#[test]
fn map_and_colorbar_share_the_selected_palette() {
    let fixture = DeformableMirrorFixture::new();
    let rect = Rect::from_min_size(Pos2::ZERO, egui::vec2(500.0, 500.0));
    let values = vec![0.0; fixture.layout.actuators.len()];
    for colormap in [
        crate::operator_view::ScalarColormap::Grayscale,
        crate::operator_view::ScalarColormap::blue_white_red(),
    ] {
        let context = egui::Context::default();
        let expected = crate::colormap::sample(128, &colormap);
        let map = context.run_test_ui(egui::RawInput::default(), |ui| {
            paint_actuator_map(
                ui.painter(),
                rect,
                ActuatorMapInput::new(&fixture.layout, &values).unwrap(),
                1.0,
                &colormap,
                ActuatorHighlights::default(),
                MapRenderOptions {
                    show_correction_roles: true,
                    smoothing: None,
                },
            );
        });
        assert!(map.shapes.iter().any(
            |shape| matches!(&shape.shape, egui::Shape::Circle(circle) if circle.fill == expected)
        ));
        let scale = context.run_test_ui(egui::RawInput::default(), |ui| {
            crate::scalar_viewport::paint_colorbar(ui, rect, &colormap, Some((-1.0, 1.0)));
        });
        for level in [0, 255] {
            assert!(scale.shapes.iter().any(|shape| matches!(&shape.shape, egui::Shape::Mesh(mesh) if mesh.vertices.iter().any(|vertex| vertex.color == crate::colormap::sample(level, &colormap)))));
        }
    }
}

#[test]
fn optional_roles_leave_owner_values_and_genuine_clipping_visible() {
    use crate::view_panel::deformable_mirror::live_data::{NativeDmData, tests::binding};
    let mut data = NativeDmData::new(binding());
    for actuator in &mut data.surface_layout.actuators {
        actuator.correction_role = Some(ActuatorCorrectionRole::DirectlyControlled);
    }
    let before = data.surface_layout.clone();
    let rect = Rect::from_min_size(Pos2::ZERO, egui::vec2(500.0, 500.0));
    let palette = crate::operator_view::ScalarColormap::blue_white_red();
    for show_roles in [false, true] {
        let context = egui::Context::default();
        let output = context.run_test_ui(egui::RawInput::default(), |ui| {
            paint_actuator_map(
                ui.painter(),
                rect,
                ActuatorMapInput::new(&data.surface_layout, &[0.0; 3]).unwrap(),
                1.0,
                &palette,
                ActuatorHighlights {
                    clipping: &[1.0, 0.0, 0.0],
                    ..Default::default()
                },
                MapRenderOptions {
                    show_correction_roles: show_roles,
                    smoothing: None,
                },
            );
        });
        assert_eq!(output.shapes.iter().any(|shape| matches!(&shape.shape,egui::Shape::Circle(circle) if circle.stroke.color == role_color(ActuatorCorrectionRole::DirectlyControlled))),show_roles);
        assert!(output.shapes.iter().any(|shape| matches!(&shape.shape,egui::Shape::Circle(circle) if circle.stroke.color == clipping_color(1.0))));
        assert_eq!(data.surface_layout, before);
    }
}

#[test]
fn sparse_map_circles_and_emphasis_fit_rectangular_canvas() {
    use crate::view_panel::deformable_mirror::live_data::{NativeDmData, tests::binding};
    let mut binding = binding();
    binding.pupil_coordinates = Some(vec![[-1.0, 0.0], [0.0, 0.0], [1.0, 0.0]]);
    binding.pupil = Some(crate::operator_view::NativeDeformableMirrorPupil {
        outer_radius: 1.0,
        inner_radius: 0.2,
    });
    let data = NativeDmData::new(binding);
    let rect = Rect::from_min_size(Pos2::ZERO, egui::vec2(600.0, 900.0));
    let context = egui::Context::default();
    let output = context.run_test_ui(egui::RawInput::default(), |ui| {
        paint_actuator_map(
            ui.painter(),
            rect,
            ActuatorMapInput::new(&data.surface_layout, &[0.0; 3]).unwrap(),
            1.0,
            &crate::operator_view::ScalarColormap::blue_white_red(),
            ActuatorHighlights {
                selected: Some(0),
                hovered: Some(2),
                clipping: &[1.0; 3],
            },
            MapRenderOptions {
                show_correction_roles: true,
                smoothing: None,
            },
        );
    });
    for shape in &output.shapes {
        if let egui::Shape::Circle(_) = &shape.shape {
            assert!(
                rect.contains_rect(shape.shape.visual_bounding_rect()),
                "{:?}",
                shape.shape.visual_bounding_rect()
            );
        }
    }
}

#[test]
fn smooth_map_preserves_pupil_hit_identity_and_marker_layering() {
    let layout = annular_grid(9, 13);
    let values = vec![0.5; layout.actuators.len()];
    let input = ActuatorMapInput::new(&layout, &values).unwrap();
    let rect = Rect::from_min_size(Pos2::ZERO, egui::vec2(420.0, 780.0));
    let palette = crate::operator_view::ScalarColormap::blue_white_red();
    let mut cache = SmoothedMap::default();
    let highlights = ActuatorHighlights {
        selected: Some(0),
        hovered: Some(1),
        clipping: &[1.0],
    };
    let context = egui::Context::default();
    let raw = context.run_test_ui(egui::RawInput::default(), |ui| {
        paint_actuator_map(
            ui.painter(),
            rect,
            input,
            1.0,
            &palette,
            highlights,
            MapRenderOptions {
                show_correction_roles: true,
                smoothing: None,
            },
        );
    });
    let smooth = context.run_test_ui(egui::RawInput::default(), |ui| {
        paint_actuator_map(
            ui.painter(),
            rect,
            input,
            1.0,
            &palette,
            highlights,
            MapRenderOptions {
                show_correction_roles: true,
                smoothing: Some(&mut cache),
            },
        );
    });
    let markers = |output: &egui::FullOutput| {
        output
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Circle(circle) if circle.fill == Color32::TRANSPARENT => Some(*circle),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(markers(&raw), markers(&smooth));
    let mesh = smooth
        .shapes
        .iter()
        .position(|shape| matches!(shape.shape, egui::Shape::Mesh(_)))
        .unwrap();
    let pupil = smooth.shapes.iter().position(|shape|matches!(&shape.shape,egui::Shape::Circle(circle) if circle.stroke.color == Color32::from_gray(170))).unwrap();
    let clipping = smooth.shapes.iter().position(|shape|matches!(&shape.shape,egui::Shape::Circle(circle) if circle.stroke.color == clipping_color(1.0))).unwrap();
    assert!(mesh < pupil && pupil < clipping);
    // Corner actuators outside the registered pupil remain displayed and hittable.
    for index in [0, 1, layout.actuators.len() - 1] {
        let actuator = &layout.actuators[index];
        let position = map_position(
            layout_viewport(rect, &layout),
            actuator.position,
            layout.display_radius,
        );
        assert_eq!(nearest_map_actuator(rect, input, position), Some(index));
    }
}

#[test]
fn unsupported_smooth_geometry_uses_the_original_map() {
    let mut layout = annular_grid(3, 3);
    layout.actuators[0].position[0] += 0.2;
    let values = vec![0.5; layout.actuators.len()];
    let input = ActuatorMapInput::new(&layout, &values).unwrap();
    let rect = Rect::from_min_size(Pos2::ZERO, egui::Vec2::splat(500.0));
    let palette = crate::operator_view::ScalarColormap::Grayscale;
    let context = egui::Context::default();
    let mut cache = SmoothedMap::default();
    let raw = context.run_test_ui(egui::RawInput::default(), |ui| {
        paint_actuator_map(
            ui.painter(),
            rect,
            input,
            1.0,
            &palette,
            ActuatorHighlights::default(),
            MapRenderOptions::default(),
        )
    });
    let smooth = context.run_test_ui(egui::RawInput::default(), |ui| {
        paint_actuator_map(
            ui.painter(),
            rect,
            input,
            1.0,
            &palette,
            ActuatorHighlights::default(),
            MapRenderOptions {
                smoothing: Some(&mut cache),
                ..Default::default()
            },
        )
    });
    assert!(cache.unavailable_reason(&layout).is_some());
    assert_eq!(raw.shapes, smooth.shapes);
}
