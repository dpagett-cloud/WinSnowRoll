//! The overlay's pixel buffer and its path to the screen: a top-down 32-bit DIB section that is
//! pushed to the layered window with UpdateLayeredWindow.
//!
//! Each push replaces the whole window. That is not a shortcut but the platform's limit: Windows
//! has no way to refresh part of a GDI layered window. A sub-rectangle aimed at the documented
//! call moves and resizes the window to it, and the undocumented `UpdateLayeredWindowIndirect`
//! only takes a DirectDraw source. So the buffer is kept from frame to frame and only the changed
//! rectangles are repainted before each push; what remains is the one copy of the window.

use std::ffi::c_void;
use std::mem::size_of;
use std::ptr::null_mut;

use crate::ffi::{
    BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION, CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, HBITMAP, HDC,
    HGDIOBJ, POINT, RGBQUAD, SelectObject, SIZE, HWND, UpdateLayeredWindow, AC_SRC_ALPHA, AC_SRC_OVER, BI_RGB, DIB_RGB_COLORS,
    ULW_ALPHA,
};
use crate::geom::RectI;
use crate::raster::BACKGROUND;

pub struct Renderer {
    hdc: HDC,
    bitmap: HBITMAP,
    pixels: *mut u32,
    previous_object: HGDIOBJ,
    pub width: i32,
    pub height: i32,
}

impl Renderer {
    /// A buffer of the given size.
    pub fn new(width: i32, height: i32) -> Result<Renderer, String> {
        let (width, height) = (width.max(1), height.max(1));
        unsafe {
            let hdc = CreateCompatibleDC(null_mut());
            if hdc.is_null() {
                return Err("CreateCompatibleDC failed".into());
            }
            let info = bitmap_info(width, height);
            let mut bits: *mut c_void = null_mut();
            let bitmap = CreateDIBSection(hdc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
            if bitmap.is_null() || bits.is_null() {
                DeleteDC(hdc);
                return Err("CreateDIBSection failed".into());
            }
            let previous_object = SelectObject(hdc, bitmap);
            let mut renderer = Renderer { hdc, bitmap, pixels: bits as *mut u32, previous_object, width, height };
            renderer.fill(RectI::new(0, 0, width, height), BACKGROUND);
            Ok(renderer)
        }
    }

    /// Re-creates the buffer for a new size.
    pub fn resize(&mut self, width: i32, height: i32) -> Result<(), String> {
        if width == self.width && height == self.height {
            return Ok(());
        }
        *self = Renderer::new(width, height)?;
        Ok(())
    }

    /// The pixels as a flat slice (row by row), and the stride.
    pub fn pixels_mut(&mut self) -> (&mut [u32], usize) {
        unsafe {
            let len = (self.width as usize) * (self.height as usize);
            (std::slice::from_raw_parts_mut(self.pixels, len), self.width as usize)
        }
    }

    pub fn fill(&mut self, rect: RectI, color: u32) {
        let left = rect.left.max(0);
        let top = rect.top.max(0);
        let right = rect.right.min(self.width);
        let bottom = rect.bottom.min(self.height);
        if left >= right || top >= bottom {
            return;
        }
        let stride = self.width as usize;
        unsafe {
            for y in top..bottom {
                let row = self.pixels.add(y as usize * stride);
                for x in left..right {
                    *row.add(x as usize) = color;
                }
            }
        }
    }

    /// Pushes the buffer to the window, whole.
    pub fn present(&self, hwnd: HWND) -> bool {
        unsafe {
            let mut size = SIZE { cx: self.width, cy: self.height };
            let mut source = POINT::default();
            let mut blend = blend();
            UpdateLayeredWindow(hwnd, null_mut(), null_mut(), &mut size, self.hdc, &mut source, 0, &mut blend, ULW_ALPHA) != 0
        }
    }
}

impl Drop for Renderer {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.hdc, self.previous_object);
            DeleteObject(self.bitmap);
            DeleteDC(self.hdc);
        }
    }
}

fn bitmap_info(width: i32, height: i32) -> BITMAPINFO {
    BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            biHeight: -height, // negative: top-down rows, the natural order for a pixel buffer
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
    }
}

fn blend() -> BLENDFUNCTION {
    BLENDFUNCTION { BlendOp: AC_SRC_OVER, BlendFlags: 0, SourceConstantAlpha: 255, AlphaFormat: AC_SRC_ALPHA }
}
