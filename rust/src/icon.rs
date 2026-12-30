//! Draws the snowflake icon at run time, so no icon resource has to be compiled into the binary.

use std::f32::consts::PI;
use std::ffi::c_void;
use std::mem::size_of;
use std::ptr::{null, null_mut};

use crate::ffi::{
    BITMAPINFO, BITMAPINFOHEADER, CreateBitmap, CreateCompatibleDC, CreateDIBSection, CreateIconIndirect, DeleteDC,
    DeleteObject, HICON, ICONINFO, RGBQUAD, BI_RGB, DIB_RGB_COLORS,
};

/// A snowflake icon of the given pixel size, or None if GDI refused.
pub fn create(size: i32) -> Option<HICON> {
    let size = size.max(8);
    unsafe {
        let hdc = CreateCompatibleDC(null_mut());
        if hdc.is_null() {
            return None;
        }
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: size,
                biHeight: -size,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                biSizeImage: 0,
                biXPelsPerMeter: 0,
                biYPelsPerMeter: 0,
                biClrUsed: 0,
                biClrImportant: 0,
            },
            bmiColors: [RGBQUAD { rgbBlue: 0, rgbGreen: 0, rgbRed: 0, rgbReserved: 0 }; 1],
        };
        let mut bits: *mut c_void = null_mut();
        let colour = CreateDIBSection(hdc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        if colour.is_null() || bits.is_null() {
            DeleteDC(hdc);
            return None;
        }

        let pixels = std::slice::from_raw_parts_mut(bits as *mut u32, (size * size) as usize);
        draw(pixels, size);

        // The mask is ignored for 32-bit icons, but must exist.
        let mask = CreateBitmap(size, size, 1, 1, null());
        let mut icon_info = ICONINFO { fIcon: 1, xHotspot: 0, yHotspot: 0, hbmMask: mask, hbmColor: colour };
        let icon = CreateIconIndirect(&mut icon_info);
        DeleteObject(mask);
        DeleteObject(colour);
        DeleteDC(hdc);
        if icon.is_null() {
            None
        } else {
            Some(icon)
        }
    }
}

/// Six arms with a pair of branches each, anti-aliased by distance to the strokes.
fn draw(pixels: &mut [u32], size: i32) {
    let s = size as f32;
    let centre = s / 2.0;
    let arm_length = s * 0.42;
    let branch_length = arm_length * 0.40;
    let arm_width = (s * 0.085).max(1.0);
    let branch_width = (s * 0.06).max(0.8);

    for py in 0..size {
        for px in 0..size {
            let (x, y) = (px as f32 + 0.5 - centre, py as f32 + 0.5 - centre);
            let (mut arm, mut branch) = (f32::MAX, f32::MAX);
            for k in 0..6 {
                let angle = k as f32 * PI / 3.0 - PI / 2.0;
                let (ux, uy) = (angle.cos(), angle.sin());
                arm = arm.min(distance_to_segment(x, y, 0.0, 0.0, ux * arm_length, uy * arm_length));
                let (jx, jy) = (ux * arm_length * 0.60, uy * arm_length * 0.60);
                for side in [-1.0, 1.0] {
                    let fork = angle + side * PI / 3.0;
                    branch = branch.min(distance_to_segment(
                        x,
                        y,
                        jx,
                        jy,
                        jx + fork.cos() * branch_length,
                        jy + fork.sin() * branch_length,
                    ));
                }
            }

            let arm_alpha = coverage(arm, arm_width);
            let branch_alpha = coverage(branch, branch_width);
            let (alpha, tint) = if arm_alpha >= branch_alpha {
                (arm_alpha, [1.0f32, 1.0, 1.0])
            } else {
                (branch_alpha, [0.86, 0.93, 1.0])
            };
            let index = py as usize * size as usize + px as usize;
            if alpha <= 0.0 {
                pixels[index] = 0;
                continue;
            }
            // Premultiplied, as 32-bit icons expect.
            let a = (alpha * 255.0 + 0.5) as u32;
            let r = (alpha * tint[0] * 255.0 + 0.5) as u32;
            let g = (alpha * tint[1] * 255.0 + 0.5) as u32;
            let b = (alpha * tint[2] * 255.0 + 0.5) as u32;
            pixels[index] = (a << 24) | (r << 16) | (g << 8) | b;
        }
    }
}

fn coverage(distance: f32, width: f32) -> f32 {
    ((width * 0.5 - distance) + 0.5).clamp(0.0, 1.0)
}

fn distance_to_segment(px: f32, py: f32, ax: f32, ay: f32, bx: f32, by: f32) -> f32 {
    let (dx, dy) = (bx - ax, by - ay);
    let length_squared = dx * dx + dy * dy;
    let t = if length_squared > 0.0 { ((px - ax) * dx + (py - ay) * dy / length_squared).clamp(0.0, 1.0) } else { 0.0 };
    let (cx, cy) = (ax + t * dx, ay + t * dy);
    ((px - cx).powi(2) + (py - cy).powi(2)).sqrt()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icon_is_opaque_in_the_middle_and_clear_at_the_corners() {
        let size = 32;
        let mut pixels = vec![0u32; (size * size) as usize];
        draw(&mut pixels, size);
        assert_eq!(pixels[16 * size as usize + 16] >> 24, 0xFF); // centre of the arms
        assert_eq!(pixels[0], 0); // corner
        assert_eq!(pixels[(size * size - 1) as usize], 0);
    }

    #[test]
    fn the_flake_is_mirror_symmetric() {
        // Six arms 60 degrees apart with one pointing up: the shape mirrors about the vertical axis.
        let size = 32;
        let mut pixels = vec![0u32; (size * size) as usize];
        draw(&mut pixels, size);
        let alpha = |x: usize, y: usize| (pixels[y * size as usize + x] >> 24) as i32;
        for y in 0..size as usize {
            for x in 0..size as usize {
                // The angles of mirrored arms are not bit-identical, so allow one level of alpha.
                assert!((alpha(x, y) - alpha(size as usize - 1 - x, y)).abs() <= 1, "({x}, {y})");
            }
        }
        assert!(alpha(16, 6) > 200); // on the top arm
        assert!(alpha(16, 26) > 200); // on the bottom arm
        assert_eq!(alpha(4, 4), 0); // far from every stroke
        assert_eq!(alpha(27, 27), 0);
    }
}
