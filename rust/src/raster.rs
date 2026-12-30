//! Software rasteriser for the layered window: anti-aliased ellipses blended into a
//! premultiplied 32-bit ARGB buffer (0xAARRGGBB).

use crate::geom::RectI;

/// Opaque sprite colours, as 0..1 components.
pub const WHITE: [f32; 3] = [1.0, 1.0, 1.0];
pub const LIGHT_GRAY: [f32; 3] = [211.0 / 255.0, 211.0 / 255.0, 211.0 / 255.0];
pub const DARK_SLATE_GRAY: [f32; 3] = [47.0 / 255.0, 79.0 / 255.0, 79.0 / 255.0];
pub const DARK_ORANGE: [f32; 3] = [1.0, 140.0 / 255.0, 0.0];

/// The backdrop: black with alpha 1. Invisible, but a layered window only receives mouse input
/// where it is not fully transparent, and this keeps the whole overlay hit-testable while
/// `WS_EX_TRANSPARENT` decides whether it actually takes the input.
pub const BACKGROUND: u32 = 0x0100_0000;

/// Fills an ellipse of an opaque colour over the buffer, clipped to `clip`.
///
/// `stride` is the buffer width; `clip` the only region that may be touched.
pub fn fill_ellipse(buf: &mut [u32], stride: usize, clip: RectI, cx: f32, cy: f32, rx: f32, ry: f32, color: [f32; 3]) {
    let rx = rx.max(0.3);
    let ry = ry.max(0.3);
    let aa = rx.min(ry);

    // Coverage is (1 - d) * aa + 0.5 for a pixel centre at the relative distance d from the
    // rim, so every pixel with d <= 1 - 0.5 / aa is fully covered: no square root, no blend.
    let solid = 1.0 - 0.5 / aa;
    let solid_squared = if solid > 0.0 { solid * solid } else { -1.0 };

    let left = ((cx - rx - 1.0).floor() as i32).max(clip.left).max(0);
    let right = ((cx + rx + 1.0).ceil() as i32).min(clip.right).min(stride as i32);
    let top = ((cy - ry - 1.0).floor() as i32).max(clip.top).max(0);
    let bottom = ((cy + ry + 1.0).ceil() as i32).min(clip.bottom).min((buf.len() / stride.max(1)) as i32);
    if left >= right || top >= bottom {
        return;
    }

    let opaque = to_pixel(color);
    for py in top..bottom {
        let dy = (py as f32 + 0.5 - cy) / ry;
        let dy_squared = dy * dy;
        let row = (py as usize) * stride;
        for px in left..right {
            let dx = (px as f32 + 0.5 - cx) / rx;
            let distance_squared = dx * dx + dy_squared;
            let index = row + px as usize;
            if distance_squared <= solid_squared {
                buf[index] = opaque;
                continue;
            }
            // Approximate signed distance to the rim, turned into coverage over one pixel.
            let coverage = ((1.0 - distance_squared.sqrt()) * aa + 0.5).clamp(0.0, 1.0);
            if coverage <= 0.0 {
                continue;
            }
            buf[index] = blend_over(buf[index], opaque, (coverage * 256.0) as u32);
        }
    }
}

/// An opaque colour as a premultiplied pixel.
fn to_pixel(color: [f32; 3]) -> u32 {
    let channel = |value: f32| (value * 255.0).round().clamp(0.0, 255.0) as u32;
    0xFF00_0000 | (channel(color[0]) << 16) | (channel(color[1]) << 8) | channel(color[2])
}

/// `src` over `dst`, with `coverage` in 0..=256, a channel at a time in fixed point.
#[inline]
fn blend_over(dst: u32, src: u32, coverage: u32) -> u32 {
    let mix = |d: u32, s: u32| {
        let step = ((s as i32 - d as i32) * coverage as i32 + 128) >> 8; // rounded towards the nearer value
        (d as i32 + step) as u32
    };
    (mix(dst >> 24, src >> 24) << 24)
        | (mix((dst >> 16) & 0xFF, (src >> 16) & 0xFF) << 16)
        | (mix((dst >> 8) & 0xFF, (src >> 8) & 0xFF) << 8)
        | mix(dst & 0xFF, src & 0xFF)
}

/// Snow that has settled along a horizontal edge, drawn column by column: from the edge (row
/// `base_y`, the first row *below* the snow) up to `depth(x)` pixels above it.
///
/// Only columns of `columns` that lie within `clip` are drawn, and only within `clip`. The crest
/// is anti-aliased, and a layer shades from white towards a cool grey at its base, which is what
/// gives it the look of a blanket with some thickness rather than of a flat white shape.
pub fn fill_snow_layer(buf: &mut [u32], stride: usize, clip: RectI, base_y: i32, columns: std::ops::Range<i32>, depth: impl Fn(i32) -> f32) {
    let first = columns.start.max(clip.left).max(0);
    let last = columns.end.min(clip.right).min(stride as i32);
    if first >= last {
        return;
    }
    let rows = buf.len() / stride.max(1);
    let edge = base_y as f32;
    let last_row = (base_y - 1).min(clip.bottom - 1).min(rows as i32 - 1);
    for px in first..last {
        let h = depth(px);
        if h < 0.02 {
            continue;
        }
        let crest = edge - h;
        let mut py = crest.floor() as i32;
        if py < clip.top || py < 0 {
            py = clip.top.max(0);
        }
        while py <= last_row {
            let index = py as usize * stride + px as usize;
            // The row the crest falls into is only partly covered; the rows below it fully.
            let row_top = py as f32;
            let coverage = if row_top < crest { (row_top + 1.0 - crest).clamp(0.0, 1.0) } else { 1.0 };
            // 0 at the crest of the layer, 1 at the edge it lies on.
            let t = ((row_top + 0.5 - crest) / h).clamp(0.0, 1.0);
            buf[index] = blend_over(buf[index], snow_colour(t, h), (coverage * 256.0) as u32);
            py += 1;
        }
    }
}

/// The colour of settled snow. `t` runs from 0 at the crest of the layer to 1 at the edge it lies
/// on: white above, shading towards a light cool grey at the base. A thin dusting has no body to
/// shade and stays white.
#[inline]
fn snow_colour(t: f32, depth: f32) -> u32 {
    let body = ((depth - 1.5) / 6.5).clamp(0.0, 1.0);
    let s = ((t - 0.25) / 0.75).clamp(0.0, 1.0);
    let shade = (s * s * (3.0 - 2.0 * s) * body * 256.0) as u32;
    let mix = |white: u32, grey: u32| {
        let step = ((grey as i32 - white as i32) * shade as i32 + 128) >> 8;
        (white as i32 + step) as u32
    };
    0xFF00_0000 | (mix(255, 205) << 16) | (mix(255, 212) << 8) | mix(255, 220)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn centre_is_opaque_and_outside_is_untouched() {
        let mut buf = vec![BACKGROUND; 16 * 16];
        fill_ellipse(&mut buf, 16, RectI::new(0, 0, 16, 16), 8.0, 8.0, 4.0, 4.0, WHITE);
        assert_eq!(buf[8 * 16 + 8], 0xFFFF_FFFF);
        assert_eq!(buf[0], BACKGROUND);
        assert_eq!(buf[15 * 16 + 15], BACKGROUND);
    }

    #[test]
    fn clip_limits_drawing() {
        let mut buf = vec![BACKGROUND; 16 * 16];
        fill_ellipse(&mut buf, 16, RectI::new(8, 0, 16, 16), 8.0, 8.0, 6.0, 6.0, WHITE);
        assert_eq!(buf[8 * 16 + 10], 0xFFFF_FFFF); // inside the clip
        assert_eq!(buf[8 * 16 + 5], BACKGROUND); // outside the clip, although inside the ellipse
    }

    #[test]
    fn blending_keeps_premultiplied_alpha() {
        let mut buf = vec![0xFFFF_FFFF; 8 * 8];
        fill_ellipse(&mut buf, 8, RectI::new(0, 0, 8, 8), 4.0, 4.0, 3.0, 3.0, DARK_SLATE_GRAY);
        let px = buf[4 * 8 + 4];
        assert_eq!(px >> 24, 0xFF);
        let (r, g, b) = ((px >> 16) & 0xFF, (px >> 8) & 0xFF, px & 0xFF);
        assert_eq!((r, g, b), (47, 79, 79));
    }

    #[test]
    fn edges_are_partially_covered() {
        // A white ellipse over the backdrop: the rim pixels have alpha between the two.
        let mut buf = vec![BACKGROUND; 20 * 20];
        fill_ellipse(&mut buf, 20, RectI::new(0, 0, 20, 20), 10.0, 10.0, 5.0, 5.0, WHITE);
        let alphas: Vec<u32> = buf.iter().map(|p| p >> 24).collect();
        assert!(alphas.iter().any(|&a| a > 1 && a < 255), "there are anti-aliased pixels");
        // Symmetric about the centre: a pixel and its mirror differ by at most rounding.
        for y in 0..20usize {
            for x in 0..20usize {
                let (a, b) = (alphas[y * 20 + x], alphas[y * 20 + 19 - x]);
                assert!(a.abs_diff(b) <= 1, "({x}, {y}): {a} vs {b}");
            }
        }
    }

    #[test]
    fn a_clip_off_the_buffer_draws_nothing() {
        let mut buf = vec![BACKGROUND; 8 * 8];
        fill_ellipse(&mut buf, 8, RectI::new(-30, -30, -10, -10), -20.0, -20.0, 5.0, 5.0, WHITE);
        fill_ellipse(&mut buf, 8, RectI::new(100, 100, 120, 120), 110.0, 110.0, 5.0, 5.0, WHITE);
        fill_ellipse(&mut buf, 8, RectI::new(0, 0, 8, 8), -20.0, -20.0, 5.0, 5.0, WHITE);
        assert!(buf.iter().all(|&p| p == BACKGROUND));
    }

    #[test]
    fn a_layer_is_white_at_the_crest_and_shaded_at_its_base() {
        let mut buf = vec![BACKGROUND; 64 * 64];
        fill_snow_layer(&mut buf, 64, RectI::new(0, 0, 64, 64), 40, 10..30, |_| 12.0);
        let at = |x: usize, y: usize| buf[y * 64 + x];
        assert_eq!(at(20, 27), BACKGROUND, "above the crest");
        assert_eq!(at(20, 40), BACKGROUND, "the edge row itself is not snow");
        assert_eq!(at(20, 29), 0xFFFF_FFFF, "white just below the crest");
        let base = at(20, 39);
        assert_eq!(base >> 24, 255);
        assert!((219..=222).contains(&(base & 0xFF)), "cool grey at the base: {base:#x}");
        assert!(at(20, 29) > at(20, 34) && at(20, 34) > base, "shading increases towards the base");
        assert_eq!(at(5, 35), BACKGROUND, "left of the column range");
        assert_eq!(at(35, 35), BACKGROUND, "right of the column range");
    }

    #[test]
    fn a_fractional_crest_is_partly_covered() {
        let mut buf = vec![BACKGROUND; 32 * 32];
        fill_snow_layer(&mut buf, 32, RectI::new(0, 0, 32, 32), 20, 5..6, |_| 2.5);
        // The crest is at y = 17.5: row 17 half covered, rows 18 and 19 fully.
        let alpha = |y: usize| buf[y * 32 + 5] >> 24;
        assert!((126..=130).contains(&alpha(17)), "half: {}", alpha(17));
        assert_eq!(alpha(18), 255);
        assert_eq!(alpha(19), 255);
        assert_eq!(alpha(16), 1, "untouched backdrop");
    }

    #[test]
    fn the_clip_limits_a_layer() {
        let mut buf = vec![BACKGROUND; 32 * 32];
        fill_snow_layer(&mut buf, 32, RectI::new(8, 0, 12, 32), 20, 0..32, |_| 6.0);
        for y in 0..32 {
            for x in 0..32 {
                let inside = (8..12).contains(&x) && (14..20).contains(&y);
                assert_eq!(buf[y * 32 + x] != BACKGROUND, inside, "({x}, {y})");
            }
        }
    }

    #[test]
    fn a_thin_dusting_stays_white() {
        let (thin, thick) = (snow_colour(1.0, 1.0), snow_colour(1.0, 30.0));
        assert_eq!(thin, 0xFFFF_FFFF);
        assert!(thick < 0xFFFF_0000 | 230, "a thick layer has a shaded base: {thick:#x}");
    }

    #[test]
    fn full_coverage_returns_the_source_and_half_mixes() {
        assert_eq!(blend_over(0x0100_0000, 0xFFFF_FFFF, 256), 0xFFFF_FFFF);
        assert_eq!(blend_over(0x1020_3040, 0x1020_3040, 77), 0x1020_3040);
        assert_eq!(blend_over(0x0000_0000, 0x0101_0101, 128), 0x0101_0101); // rounds up to the nearer value
        // White at half coverage over black gives mid grey in every channel.
        let half = blend_over(0x0100_0000, 0xFFFF_FFFF, 128);
        assert_eq!(half & 0xFF, 128);
        assert_eq!((half >> 8) & 0xFF, 128);
        assert_eq!((half >> 16) & 0xFF, 128);
        assert_eq!(half >> 24, 128);
    }
}
