//! Canvas projection and hit testing for rectangular image regions.

use egui::{Pos2, Rect};

/// A half-open rectangular region in image-normalized coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct ImageRegion {
    minimum: [f32; 2],
    maximum: [f32; 2],
}

impl ImageRegion {
    /// Creates a normalized region from its center and half extent.
    pub(super) fn from_center_and_half_extent(
        center: [f32; 2],
        half_extent: [f32; 2],
    ) -> Option<Self> {
        Self::from_normalized_edges(
            [center[0] - half_extent[0], center[1] - half_extent[1]],
            [center[0] + half_extent[0], center[1] + half_extent[1]],
        )
    }

    /// Creates a normalized region from exact integer image coordinates.
    pub(super) fn from_pixels(
        origin: [usize; 2],
        dimensions: [usize; 2],
        image_dimensions: [usize; 2],
    ) -> Option<Self> {
        if dimensions.contains(&0) || image_dimensions.contains(&0) {
            return None;
        }
        let end = [
            origin[0].checked_add(dimensions[0])?,
            origin[1].checked_add(dimensions[1])?,
        ];
        if end[0] > image_dimensions[0] || end[1] > image_dimensions[1] {
            return None;
        }
        Self::from_normalized_edges(
            [
                origin[0] as f32 / image_dimensions[0] as f32,
                origin[1] as f32 / image_dimensions[1] as f32,
            ],
            [
                end[0] as f32 / image_dimensions[0] as f32,
                end[1] as f32 / image_dimensions[1] as f32,
            ],
        )
    }

    fn from_normalized_edges(minimum: [f32; 2], maximum: [f32; 2]) -> Option<Self> {
        let finite = minimum
            .iter()
            .chain(&maximum)
            .all(|coordinate| coordinate.is_finite());
        (finite
            && minimum[0] >= 0.0
            && minimum[1] >= 0.0
            && maximum[0] <= 1.0
            && maximum[1] <= 1.0
            && minimum[0] < maximum[0]
            && minimum[1] < maximum[1])
            .then_some(Self { minimum, maximum })
    }

    /// Projects the image region onto a display canvas.
    pub(super) fn canvas_rect(self, canvas: Rect) -> Rect {
        Rect::from_min_max(
            Pos2::new(
                egui::lerp(canvas.left()..=canvas.right(), self.minimum[0]),
                egui::lerp(canvas.top()..=canvas.bottom(), self.minimum[1]),
            ),
            Pos2::new(
                egui::lerp(canvas.left()..=canvas.right(), self.maximum[0]),
                egui::lerp(canvas.top()..=canvas.bottom(), self.maximum[1]),
            ),
        )
    }

    fn contains(self, canvas: Rect, position: Pos2) -> bool {
        let Some([x, y]) = normalized_position(canvas, position) else {
            return false;
        };
        contains_coordinate(x, self.minimum[0], self.maximum[0])
            && contains_coordinate(y, self.minimum[1], self.maximum[1])
    }
}

/// Returns the index of the first image region under a pointer.
pub(super) fn region_at(
    canvas: Rect,
    position: Pos2,
    regions: impl IntoIterator<Item = (usize, ImageRegion)>,
) -> Option<usize> {
    regions
        .into_iter()
        .find_map(|(index, region)| region.contains(canvas, position).then_some(index))
}

/// Maps a canvas position to an image column and row.
pub(super) fn image_coordinate_at(
    canvas: Rect,
    position: Pos2,
    image_dimensions: [usize; 2],
) -> Option<[usize; 2]> {
    if image_dimensions.contains(&0) {
        return None;
    }
    let [x, y] = normalized_position(canvas, position)?;
    Some([
        ((x * image_dimensions[0] as f32).floor() as usize)
            .min(image_dimensions[0].saturating_sub(1)),
        ((y * image_dimensions[1] as f32).floor() as usize)
            .min(image_dimensions[1].saturating_sub(1)),
    ])
}

fn normalized_position(canvas: Rect, position: Pos2) -> Option<[f32; 2]> {
    if !canvas.contains(position) || canvas.width() <= 0.0 || canvas.height() <= 0.0 {
        return None;
    }
    Some([
        (position.x - canvas.left()) / canvas.width(),
        (position.y - canvas.top()) / canvas.height(),
    ])
}

fn contains_coordinate(coordinate: f32, minimum: f32, maximum: f32) -> bool {
    coordinate >= minimum && (coordinate < maximum || (maximum == 1.0 && coordinate <= maximum))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalized_region_maps_to_canvas() {
        let region = ImageRegion::from_center_and_half_extent([0.5, 0.25], [0.2, 0.1])
            .expect("valid normalized region");
        let canvas = Rect::from_min_size(Pos2::new(10.0, 20.0), egui::vec2(200.0, 100.0));

        assert_eq!(
            region.canvas_rect(canvas),
            Rect::from_min_max(Pos2::new(70.0, 35.0), Pos2::new(150.0, 55.0))
        );
    }

    #[test]
    fn pixel_region_uses_exact_image_edges() {
        let region =
            ImageRegion::from_pixels([35, 35], [64, 64], [224, 224]).expect("valid pixel region");
        let canvas = Rect::from_min_size(Pos2::ZERO, egui::vec2(448.0, 224.0));

        assert_eq!(
            region.canvas_rect(canvas),
            Rect::from_min_max(Pos2::new(70.0, 35.0), Pos2::new(198.0, 99.0))
        );
    }

    #[test]
    fn adjacent_regions_have_unambiguous_hit_testing() {
        let left = ImageRegion::from_pixels([0, 0], [1, 1], [2, 1]).unwrap();
        let right = ImageRegion::from_pixels([1, 0], [1, 1], [2, 1]).unwrap();
        let canvas = Rect::from_min_size(Pos2::ZERO, egui::vec2(100.0, 50.0));
        let boundary = Pos2::new(50.0, 25.0);

        assert_eq!(
            region_at(canvas, boundary, [(0, left), (1, right)]),
            Some(1)
        );
        assert_eq!(
            region_at(canvas, canvas.right_bottom(), [(0, left), (1, right)]),
            Some(1)
        );
    }

    #[test]
    fn image_coordinate_includes_canvas_edge() {
        let canvas = Rect::from_min_size(Pos2::ZERO, egui::vec2(100.0, 100.0));

        assert_eq!(
            image_coordinate_at(canvas, canvas.right_bottom(), [4, 3]),
            Some([3, 2])
        );
        assert_eq!(
            image_coordinate_at(canvas, Pos2::new(100.1, 50.0), [4, 3]),
            None
        );
    }
}
