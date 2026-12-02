use super::*;
use crate::view_panel::deformable_mirror::input::{Actuator, MapBoundary};

fn grid(side: usize) -> ActuatorMapLayout {
    let mut layout = ActuatorMapLayout {
        rows: side,
        columns: side,
        actuators: (0..side)
            .flat_map(|row| {
                (0..side).map(move |column| Actuator {
                    index: row * side + column,
                    row,
                    column,
                    position: [column as f32, row as f32],
                    correction_role: None,
                    health: None,
                })
            })
            .collect(),
        display_radius: side as f32,
        boundary: MapBoundary::DefaultPupil,
        cartesian: true,
        clear_aperture_radius: None,
        pupil_center: [0.0; 2],
        map_radii: Vec::new(),
    };
    layout.prepare_map_radii();
    layout
}

fn lookup(layout: &ActuatorMapLayout) -> HashMap<(i32, i32), u32> {
    layout
        .actuators
        .iter()
        .map(|a| ((a.column as i32, a.row as i32), a.index as u32))
        .collect()
}

#[test]
fn basis_has_known_nonnegative_weights_and_partition_of_unity() {
    for (t, expected) in [
        (0.0, [1.0 / 6.0, 2.0 / 3.0, 1.0 / 6.0, 0.0]),
        (0.5, [1.0 / 48.0, 23.0 / 48.0, 23.0 / 48.0, 1.0 / 48.0]),
    ] {
        for (actual, expected) in cubic_weights(t).iter().zip(expected) {
            assert!((actual - expected).abs() < 1e-7);
        }
    }
    for step in 0..=1000 {
        let weights = cubic_weights(step as f64 / 1000.0);
        assert!(weights.iter().all(|w| *w >= 0.0));
        assert!((weights.iter().sum::<f32>() - 1.0).abs() < 2e-7);
    }
}

#[test]
fn filter_preserves_constants_smooths_spikes_and_has_no_overshoot() {
    let layout = grid(5);
    let lookup = lookup(&layout);
    let constant = vec![-7.0; 25];
    let mut spike = vec![0.0; 25];
    spike[12] = 1.0;
    let spike_input = ActuatorMapInput::new(&layout, &spike).unwrap();
    assert!((stencil_at(&lookup, 2.0, 2.0).value(spike_input).unwrap() - 4.0 / 9.0).abs() < 1e-7);
    for y in 0..=48 {
        for x in 0..=48 {
            let stencil = stencil_at(&lookup, x as f64 / 10.0 - 0.4, y as f64 / 10.0 - 0.4);
            assert_eq!(
                stencil.value(ActuatorMapInput::new(&layout, &constant).unwrap()),
                Some(-7.0)
            );
            let value = stencil.value(spike_input).unwrap();
            assert!((0.0..=1.0).contains(&value));
        }
    }
    assert_eq!(spike[12], 1.0);
    for scale in [-f32::MAX, f32::MAX] {
        let values = vec![scale; 25];
        assert_eq!(
            stencil_at(&lookup, 1.4, 2.1).value(ActuatorMapInput::new(&layout, &values).unwrap()),
            Some(scale)
        );
    }
}

#[test]
fn filter_is_continuous_across_integer_grid_lines() {
    let layout = grid(5);
    let values: Vec<_> = (0..25)
        .map(|i| ((i * 17 % 23) as f32 - 11.0) / 7.0)
        .collect();
    let input = ActuatorMapInput::new(&layout, &values).unwrap();
    let grid = lookup(&layout);
    for x in [1.0, 2.0, 3.0] {
        let value = |x| stencil_at(&grid, x, 2.3).value(input).unwrap();
        let delta = 1e-3;
        let center = value(x);
        assert!((value(x - delta) - value(x + delta)).abs() < 0.005);
        assert!(
            ((center - value(x - delta)) / delta as f32
                - (value(x + delta) - center) / delta as f32)
                .abs()
                < 0.004
        );
    }
}

#[test]
fn holes_and_nonfinite_samples_are_not_zero_values_or_physical_masks() {
    let mut layout = grid(5);
    layout.actuators.remove(12);
    for (index, a) in layout.actuators.iter_mut().enumerate() {
        a.index = index;
    }
    let values = vec![3.0; 24];
    let input = ActuatorMapInput::new(&layout, &values).unwrap();
    let grid = lookup(&layout);
    assert_eq!(stencil_at(&grid, 2.0, 2.0).value(input), None);
    assert_eq!(stencil_at(&grid, 1.4, 2.0).value(input), Some(3.0));
    let mut values = values;
    values[0] = f32::NAN;
    values[1] = f32::INFINITY;
    values[5] = f32::NEG_INFINITY;
    let before: Vec<_> = values.iter().map(|v| v.to_bits()).collect();
    assert_eq!(
        stencil_at(&grid, 0.0, 0.0).value(ActuatorMapInput::new(&layout, &values).unwrap()),
        Some(3.0)
    );
    assert_eq!(
        values.iter().map(|v| v.to_bits()).collect::<Vec<_>>(),
        before
    );
    values.fill(f32::NAN);
    assert_eq!(
        stencil_at(&grid, 1.0, 1.0).value(ActuatorMapInput::new(&layout, &values).unwrap()),
        None
    );
    // With a supplied clear aperture, pupil outlines do not change display support.
    layout.clear_aperture_radius = Some(1.3);
    let before = build_geometry(&layout).unwrap();
    layout.boundary = MapBoundary::Pupil {
        outer_radius: 0.2,
        inner_radius: 0.1,
    };
    layout.pupil_center = [1.4, -0.6];
    let after = build_geometry(&layout).unwrap();
    assert_eq!(before.corners, after.corners);
    assert!(
        before
            .stencils
            .iter()
            .zip(after.stencils)
            .all(|(a, b)| a.indices == b.indices && a.weights == b.weights)
    );
}

#[test]
fn affine_positions_and_source_order_are_preserved_and_warped_maps_are_unavailable() {
    let mut layout = grid(5);
    for a in &mut layout.actuators {
        let [x, y] = a.position;
        a.position = [2.0 + 0.3 * x - 0.2 * y, -1.0 + 0.1 * x + 0.4 * y];
    }
    layout.boundary = MapBoundary::IllustrativeFaceSheet;
    layout.actuators.reverse();
    for (index, a) in layout.actuators.iter_mut().enumerate() {
        a.index = index;
    }
    let values: Vec<_> = layout
        .actuators
        .iter()
        .map(|a| (a.row * 5 + a.column) as f32)
        .collect();
    let input = ActuatorMapInput::new(&layout, &values).unwrap();
    assert_eq!(
        stencil_at(&lookup(&layout), 2.0, 2.0).value(input),
        Some(12.0)
    );
    let geometry = build_geometry(&layout).unwrap();
    let expected = [1.95 / layout.display_radius, -1.25 / layout.display_radius];
    assert!(
        geometry.corners[0]
            .iter()
            .zip(expected)
            .all(|(a, b)| (*a - b).abs() < 1e-6)
    );
    layout.actuators[0].position[0] += 0.01;
    assert!(build_geometry(&layout).is_err());
    let mut layout = grid(3);
    layout.actuators[0].column = 1;
    assert!(build_geometry(&layout).is_err());
    let mut layout = grid(3);
    for a in &mut layout.actuators {
        a.position[1] = 0.0;
    }
    assert!(build_geometry(&layout).is_err());
}

#[test]
fn smooth_fill_keeps_outer_actuators_independently_of_pupil_and_aperture() {
    let mut layout = grid(5);
    for actuator in &mut layout.actuators {
        actuator.position = actuator.position.map(|value| (value - 2.0) * 0.5);
    }
    layout.display_radius = 1.0;
    layout.boundary = MapBoundary::Pupil {
        outer_radius: 0.8,
        inner_radius: 0.3,
    };
    layout.clear_aperture_radius = Some(1.0);
    layout.prepare_map_radii();
    let values = vec![3.0; 25];
    let input = ActuatorMapInput::new(&layout, &values).unwrap();
    let geometry = build_geometry(&layout).unwrap();
    let [width, height] = geometry.size;
    let [left, top] = geometry.corners[0];
    let right = geometry.corners[1][0];
    let bottom = geometry.corners[3][1];
    for actuator in &layout.actuators {
        let [x, y] = actuator.position.map(|value| value / layout.display_radius);
        let column = (((x - left) / (right - left) * width as f32) as usize).min(width - 1);
        let row = (((y - top) / (bottom - top) * height as f32) as usize).min(height - 1);
        assert_eq!(
            geometry.stencils[row * width + column].value(input),
            Some(3.0),
            "actuator {} was cropped",
            actuator.index
        );
    }
    assert_eq!(
        geometry.stencils[(height / 2) * width + width / 2].value(input),
        Some(3.0),
        "central obstruction remains an outline"
    );
    let before = geometry.stencils;
    layout.boundary = MapBoundary::Pupil {
        outer_radius: 0.5,
        inner_radius: 0.2,
    };
    layout.clear_aperture_radius = Some(0.75);
    let after = build_geometry(&layout).unwrap();
    assert!(
        before
            .iter()
            .zip(after.stencils)
            .all(|(a, b)| a.indices == b.indices && a.weights == b.weights)
    );
    assert_eq!(values, vec![3.0; 25]);
}

#[test]
fn resources_are_bounded_and_invalid_grid_spans_fail_without_dense_allocation() {
    for side in [3, 48] {
        let geometry = build_geometry(&grid(side)).unwrap();
        assert_eq!(geometry.stencils.len(), MAX_TEXTURE_SIDE * MAX_TEXTURE_SIDE);
        assert!(geometry.stencils.len() * std::mem::size_of::<Stencil>() <= 8 * 1024 * 1024);
    }
    let mut layout = grid(3);
    layout.actuators[0].column = usize::MAX - 1;
    assert!(build_geometry(&layout).is_err());
    let mut layout = grid(3);
    layout.actuators.truncate(2);
    assert!(build_geometry(&layout).is_err());
    let mut layout = grid(3);
    layout.display_radius = 1e30;
    let geometry = build_geometry(&layout).unwrap();
    assert!(
        geometry
            .stencils
            .iter()
            .any(|stencil| stencil.indices.iter().any(|index| *index != ABSENT))
    );
}

#[test]
fn sheared_and_large_extent_maps_retain_every_actuators_local_support() {
    for large_extent in [false, true] {
        let mut layout = grid(3);
        if large_extent {
            layout.display_radius = 1e30;
        } else {
            for actuator in &mut layout.actuators {
                let [column, row] = actuator.position;
                actuator.position = [column + row - 2.0, (row - 1.0) * 1e-5];
            }
            layout.display_radius = 1.0;
            layout.prepare_map_radii();
        }
        let geometry = build_geometry(&layout).unwrap();
        let mut covered = vec![false; layout.actuators.len()];
        for stencil in &geometry.stencils {
            for (&index, &weight) in stencil.indices.iter().zip(&stencil.weights) {
                if index != ABSENT && weight > 0.0 {
                    covered[index as usize] = true;
                }
            }
        }
        assert!(
            covered.into_iter().all(|covered| covered),
            "affine layouts retain every actuator's local support"
        );
    }
}

#[test]
fn cache_reuses_weights_and_uploads_only_for_changed_display_inputs() {
    let context = egui::Context::default();
    let mut cache = SmoothedMap::default();
    let mut layout = grid(3);
    let mut values = vec![0.0; 9];
    let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::Vec2::splat(300.0));
    let paint = |cache: &mut SmoothedMap,
                 layout: &ActuatorMapLayout,
                 values: &[f32],
                 limit,
                 palette: &ScalarColormap| {
        let mut output = context.run_ui(egui::RawInput::default(), |ui| {
            assert!(cache.paint(
                ui.painter(),
                rect,
                ActuatorMapInput::new(layout, values).unwrap(),
                limit,
                palette
            ));
        });
        let texture_id = cache.texture.as_ref().unwrap().id();
        assert!(
            output
                .textures_delta
                .set
                .iter()
                .filter(|(id, _)| **id == texture_id)
                .all(|(_, deltas)| deltas
                    .iter()
                    .all(|delta| delta.options == egui::TextureOptions::LINEAR))
        );
        let updates: Vec<_> = output.textures_delta.set.keys().copied().collect();
        output.textures_delta.clear();
        updates
    };
    let palette = ScalarColormap::Grayscale;
    paint(&mut cache, &layout, &values, 1.0, &palette);
    let id = cache.texture.as_ref().unwrap().id();
    let stencils = cache.geometry.as_ref().unwrap().stencils.as_ptr();
    let output = paint(&mut cache, &layout, &values, 1.0, &palette);
    assert!(!output.contains(&id));
    values[4] = 1.0;
    assert!(paint(&mut cache, &layout, &values, 1.0, &palette).contains(&id));
    assert_eq!(cache.geometry.as_ref().unwrap().stencils.as_ptr(), stencils);
    assert!(paint(&mut cache, &layout, &values, 2.0, &palette).contains(&id));
    assert!(paint(&mut cache, &layout, &values, 2.0, &ScalarColormap::Viridis).contains(&id));
    layout.actuators[0].position[0] += 0.5;
    assert!(cache.unavailable_reason(&layout).is_some());
    assert!(cache.texture.is_none() && cache.geometry.is_none());
}

#[test]
fn known_dead_actuators_do_not_contaminate_filtered_values_or_change_raw_data() {
    let mut layout = grid(5);
    layout.actuators[12].health = Some(ActuatorHealth::Dead);
    let mut values = vec![2.0; 25];
    values[12] = 1000.0;
    let input = ActuatorMapInput::new(&layout, &values).unwrap();
    assert_eq!(
        stencil_at(&lookup(&layout), 2.0, 2.0).value(input),
        Some(2.0)
    );
    assert_eq!(values[12], 1000.0);
    assert_eq!(layout.actuators[12].health, Some(ActuatorHealth::Dead));
}

#[test]
fn native_smoothing_follows_occupied_cells_without_circular_padding() {
    let mut layout = grid(5);
    layout
        .actuators
        .retain(|a| !matches!((a.column, a.row), (0, 0) | (2, 2)));
    for (index, actuator) in layout.actuators.iter_mut().enumerate() {
        actuator.index = index;
    }
    let values = vec![3.0; layout.actuators.len()];
    let input = ActuatorMapInput::new(&layout, &values).unwrap();
    let geometry = build_geometry(&layout).unwrap();
    let [width, height] = geometry.size;
    let [left, top] = geometry.corners[0];
    let right = geometry.corners[1][0];
    let bottom = geometry.corners[3][1];
    let sample = |x: f32, y: f32| {
        let x = x / layout.display_radius;
        let y = y / layout.display_radius;
        if x < left || x >= right || y < top || y >= bottom {
            return None;
        }
        let column = ((x - left) / (right - left) * width as f32) as usize;
        let row = ((y - top) / (bottom - top) * height as f32) as usize;
        geometry.stencils[row * width + column].value(input)
    };
    assert_eq!(sample(0.0, 0.0), None, "missing corner is not filled");
    assert_eq!(sample(2.0, 2.0), None, "missing cell remains transparent");
    assert_eq!(sample(4.8, 2.0), None, "no extra outer band");
    assert_eq!(sample(4.0, 2.0), Some(3.0), "outer actuator is retained");
    assert_eq!(sample(1.0, 0.0), Some(3.0));
}
