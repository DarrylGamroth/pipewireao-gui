//! Convert ELK's cubic spline controls to one shared paint and pointer path.

use egui::{Pos2, epaint::CubicBezierShape};

/// ELK SPLINES sections contain cubic Bezier controls, not polyline waypoints.
/// See https://eclipse.dev/elk/reference/options/org-eclipse-elk-edgeRouting.html
/// and https://github.com/kieler/elkjs/issues/23.
pub(super) fn flatten_spline(controls: &[Pos2]) -> Result<Vec<Pos2>, String> {
    if controls.len() == 2 {
        return Ok(controls.to_vec());
    }
    if controls.len() < 4 || !(controls.len() - 1).is_multiple_of(3) {
        return Err(format!(
            "invalid cubic spline control count {}",
            controls.len()
        ));
    }
    let mut points = vec![controls[0]];
    for offset in (0..controls.len() - 1).step_by(3) {
        let curve = CubicBezierShape::from_points_stroke(
            [
                controls[offset],
                controls[offset + 1],
                controls[offset + 2],
                controls[offset + 3],
            ],
            false,
            egui::Color32::TRANSPARENT,
            egui::Stroke::NONE,
        )
        .flatten(Some(0.5));
        points.extend(curve.into_iter().skip(1));
    }
    Ok(points)
}

pub(super) fn path_distance(point: Pos2, path: &[Pos2]) -> f32 {
    path.windows(2)
        .map(|segment| {
            let delta = segment[1] - segment[0];
            let t = ((point - segment[0]).dot(delta) / delta.length_sq().max(f32::EPSILON))
                .clamp(0.0, 1.0);
            point.distance(segment[0] + delta * t)
        })
        .fold(f32::INFINITY, f32::min)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cubic_controls_are_not_drawn_as_bends_and_share_exact_hit_geometry() {
        let controls = [
            egui::pos2(0.0, 0.0),
            egui::pos2(0.0, 100.0),
            egui::pos2(100.0, 100.0),
            egui::pos2(100.0, 0.0),
            egui::pos2(100.0, -100.0),
            egui::pos2(200.0, -100.0),
            egui::pos2(200.0, 0.0),
        ];
        let path = flatten_spline(&controls).unwrap();
        assert_eq!(path[0], controls[0]);
        assert_eq!(*path.last().unwrap(), controls[6]);
        assert!(path.contains(&controls[3]));
        assert!(path_distance(controls[1], &path) > 10.0);
        for segment in path.windows(2) {
            assert!(path_distance(segment[0].lerp(segment[1], 0.5), &path) < 0.001);
        }
        assert!(flatten_spline(&controls[..5]).is_err());
    }
}
