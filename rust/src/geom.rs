//! Integer rectangles and the dirty-rectangle merging used by the renderer.

/// Inclusive-exclusive pixel rectangle, the same convention as Win32's RECT.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RectI {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl RectI {
    pub const fn new(left: i32, top: i32, right: i32, bottom: i32) -> RectI {
        RectI { left, top, right, bottom }
    }

    /// Bounding box of an ellipse with the given centre and radii, padded by a pixel for anti-aliasing.
    pub fn around_ellipse(cx: f32, cy: f32, rx: f32, ry: f32) -> RectI {
        let rx = rx.max(0.5);
        let ry = ry.max(0.5);
        RectI {
            left: (cx - rx - 1.0).floor() as i32,
            top: (cy - ry - 1.0).floor() as i32,
            right: (cx + rx + 1.0).ceil() as i32,
            bottom: (cy + ry + 1.0).ceil() as i32,
        }
    }

    pub fn union(self, other: RectI) -> RectI {
        RectI {
            left: self.left.min(other.left),
            top: self.top.min(other.top),
            right: self.right.max(other.right),
            bottom: self.bottom.max(other.bottom),
        }
    }

    pub fn intersects(self, other: RectI) -> bool {
        self.left < other.right && other.left < self.right && self.top < other.bottom && other.top < self.bottom
    }

    // Only the tests read a rectangle's size back.
    #[cfg(test)]
    pub fn width(self) -> i32 {
        (self.right - self.left).max(0)
    }

    #[cfg(test)]
    pub fn height(self) -> i32 {
        (self.bottom - self.top).max(0)
    }

    pub fn is_empty(self) -> bool {
        self.right <= self.left || self.bottom <= self.top
    }
}

/// Merges rectangles that lie within `pad` pixels of each other, so that a frame with hundreds of
/// small sprites turns into far fewer update regions.
pub fn merge_rects(rects: Vec<RectI>, pad: i32) -> Vec<RectI> {
    let mut merged: Vec<RectI> = rects.into_iter().filter(|r| !r.is_empty()).collect();
    if merged.len() < 2 {
        return merged;
    }

    // Top-to-bottom order keeps nearby sprites next to each other, which makes the passes below cheap.
    merged.sort_by_key(|r| (r.top, r.left));

    loop {
        let mut merged_any = false;
        let mut i = 0;
        while i < merged.len() {
            let mut j = i + 1;
            while j < merged.len() {
                let a = merged[i];
                let candidate = merged[j];
                // Sorted by top edge: once a rectangle starts more than `pad` below the bottom of
                // `a`, so do all that follow. (A union keeps `a`'s top, so the order survives.)
                if candidate.top > a.bottom + pad {
                    break;
                }
                if within(a, candidate, pad) {
                    merged[i] = a.union(candidate);
                    merged.remove(j);
                    merged_any = true;
                    // `merged[i]` grew: start over against the remaining candidates.
                    continue;
                }
                j += 1;
            }
            i += 1;
        }
        if !merged_any {
            break;
        }
    }
    merged
}

/// Whether the rectangles are at most `pad` pixels apart along both axes.
fn within(a: RectI, b: RectI, pad: i32) -> bool {
    a.left <= b.right + pad && b.left <= a.right + pad && a.top <= b.bottom + pad && b.top <= a.bottom + pad
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn union_and_intersection() {
        let a = RectI::new(0, 0, 10, 10);
        let b = RectI::new(5, 5, 15, 15);
        assert_eq!(a.union(b), RectI::new(0, 0, 15, 15));
        assert!(!a.intersects(RectI::new(10, 0, 20, 10))); // touching edges do not overlap
    }

    #[test]
    fn merge_joins_neighbours_but_keeps_distant_rects() {
        let rects = vec![
            RectI::new(0, 0, 4, 4),
            RectI::new(6, 0, 10, 4), // a gap of exactly `pad`: joins
            RectI::new(500, 500, 504, 504),
        ];
        let merged = merge_rects(rects, 2);
        assert_eq!(merged.len(), 2);
        assert!(merged.contains(&RectI::new(0, 0, 10, 4)));
    }

    #[test]
    fn a_gap_of_one_more_pixel_keeps_rects_apart() {
        let rects = vec![RectI::new(0, 0, 4, 4), RectI::new(7, 0, 11, 4)];
        assert_eq!(merge_rects(rects, 2).len(), 2);
    }

    #[test]
    fn merge_is_transitive() {
        let rects: Vec<RectI> = (0..50).map(|i| RectI::new(i * 3, 0, i * 3 + 4, 4)).collect();
        assert_eq!(merge_rects(rects, 2).len(), 1);
    }

    #[test]
    fn merge_stays_correct_with_rects_in_any_vertical_order() {
        // Rows of sprites 2 px apart: each row merges into one strip, the rows stay apart.
        let mut rects = Vec::new();
        for row in 0..40 {
            for column in 0..40 {
                let (x, y) = (column * 8, row * 30);
                rects.push(RectI::new(x, y, x + 6, y + 6));
            }
        }
        let merged = merge_rects(rects, 2);
        assert_eq!(merged.len(), 40);
        assert!(merged.iter().all(|r| r.width() == 39 * 8 + 6 && r.height() == 6));
    }

    #[test]
    fn a_rectangle_that_grows_reaches_an_earlier_one() {
        // Neither of the lower two is within reach of the first one; merged together they are.
        let rects = vec![
            RectI::new(0, 0, 10, 10),
            RectI::new(5, 20, 15, 30),  // too far below the first
            RectI::new(13, 11, 23, 30), // too far right of the first
        ];
        let merged = merge_rects(rects, 2);
        assert_eq!(merged, vec![RectI::new(0, 0, 23, 30)]);
    }
}
