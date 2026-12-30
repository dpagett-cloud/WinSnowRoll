//! Finds the surfaces snow can land on: the visible top edges of application windows, the
//! taskbars, and a fallback ground.
//!
//! EnumWindows walks top-level windows in z-order (front first), which is what makes the
//! "visible part of an edge" calculation below possible. Everything here works in physical
//! pixels; the process is per-monitor DPI aware.

use crate::engine::{Surface, GROUND_ID};
use crate::ffi::{self, RECT, GWL_EXSTYLE, WS_EX_TOOLWINDOW};

#[derive(Clone, Debug)]
pub struct RawWindow {
    pub handle: usize,
    pub class: String,
    pub ex_style: i32,
    pub visible: bool,
    pub iconic: bool,
    pub cloaked: bool,
    pub rect: RECT,
}

struct EnumContext {
    windows: Vec<RawWindow>,
}

/// Every top-level window, front to back.
pub fn enumerate() -> Vec<RawWindow> {
    let mut context = EnumContext { windows: Vec::new() };
    unsafe {
        ffi::EnumWindows(Some(enum_proc), &mut context as *mut EnumContext as isize);
    }
    context.windows
}

unsafe extern "system" fn enum_proc(hwnd: ffi::HWND, lparam: isize) -> ffi::BOOL {
    let context = &mut *(lparam as *mut EnumContext);

    let mut class = [0u16; 128];
    let length = ffi::GetClassNameW(hwnd, class.as_mut_ptr(), class.len() as i32).max(0) as usize;
    let class = String::from_utf16_lossy(&class[..length]);
    let visible = ffi::IsWindowVisible(hwnd) != 0;
    let iconic = ffi::IsIconic(hwnd) != 0;

    // The two DWM queries below are by far the most expensive thing in this pass: each crosses
    // into the compositor. A desktop has hundreds of top-level windows, nearly all hidden or
    // minimised, and only the rest can ever matter, so only those are asked.
    let (cloaked, rect) = if visible && !iconic {
        // Cloaked: composed out of view, as a UWP app's window is while suspended.
        let mut cloaked = 0i32;
        let cloaked = ffi::dwm_int_attribute(hwnd, ffi::DWMWA_CLOAKED, &mut cloaked) && cloaked != 0;
        (cloaked, window_rect(hwnd))
    } else {
        let mut rect = RECT::default();
        ffi::GetWindowRect(hwnd, &mut rect);
        (false, rect)
    };

    context.windows.push(RawWindow {
        handle: hwnd as usize,
        class,
        ex_style: ffi::GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as i32,
        visible,
        iconic,
        cloaked,
        rect,
    });
    1 // keep enumerating
}

/// The window's frame as DWM shows it, without the invisible resize borders; a plain
/// GetWindowRect if DWM will not say.
unsafe fn window_rect(hwnd: ffi::HWND) -> RECT {
    let mut rect = RECT::default();
    if !ffi::dwm_rect_attribute(hwnd, ffi::DWMWA_EXTENDED_FRAME_BOUNDS, &mut rect)
        || rect.right - rect.left <= 0
        || rect.bottom - rect.top <= 0
    {
        rect = RECT::default();
        ffi::GetWindowRect(hwnd, &mut rect);
    }
    rect
}

/// Below this a window is a tooltip or a drag image, not something to pile snow on.
pub const MIN_WIDTH: i32 = 64;
pub const MIN_HEIGHT: i32 = 48;

pub fn is_taskbar_class(class: &str) -> bool {
    class == "Shell_TrayWnd" || class == "Shell_SecondaryTray"
}

/// The desktop background: always at the bottom of the z-order, never in front of anything.
fn is_desktop_shell(class: &str) -> bool {
    class == "Progman" || class == "WorkerW"
}

/// What the snowfall meets: the landing surfaces and the walls.
#[derive(Clone, Debug, Default)]
pub struct Desktop {
    pub surfaces: Vec<Surface>,
    /// The application windows as (left, top, right, bottom). Snow lands on a window's top edge;
    /// its sides are walls, which stop a flake that the wind drifts into them below that edge
    /// from going on falling in front of the window.
    pub walls: Vec<(f32, f32, f32, f32)>,
}

/// Turns the raw window list into landing surfaces, in z-order, plus the windows' walls.
///
/// `exclude` lists our own windows; `screen` is the virtual screen size, used for the fallback
/// ground when no taskbar was found.
pub fn build(windows: &[RawWindow], exclude: &[usize], screen: (f32, f32)) -> Desktop {
    let mut desktop = Desktop::default();
    let Desktop { surfaces, walls } = &mut desktop;
    let mut have_taskbar = false;

    for (i, w) in windows.iter().enumerate() {
        if exclude.contains(&w.handle) || !w.visible || w.iconic || w.cloaked {
            continue;
        }
        let (left, top, right, bottom) = (w.rect.left, w.rect.top, w.rect.right, w.rect.bottom);
        let (width, height) = (right - left, bottom - top);
        if width <= 0 || height <= 0 {
            continue;
        }

        if is_taskbar_class(&w.class) {
            have_taskbar = true;
            surfaces.push(Surface { id: w.handle, top: top as f32, spans: vec![(left as f32, right as f32)] });
            continue;
        }
        if is_desktop_shell(&w.class) {
            continue; // the desktop shell; the ground covers the bottom of the screen
        }
        if (w.ex_style as u32 & WS_EX_TOOLWINDOW) != 0 {
            continue; // tooltips, status bubbles, invisible helper windows
        }
        if width < MIN_WIDTH || height < MIN_HEIGHT {
            continue;
        }

        walls.push((left as f32, top as f32, right as f32, bottom as f32));

        // Only the part of the top edge not covered by a window in front of it gets snow.
        let mut spans = vec![(left as f32, right as f32)];
        for higher in &windows[..i] {
            // Our own overlay is in front of everything and covers nothing; nor is the desktop
            // shell, which is listed last in practice.
            if exclude.contains(&higher.handle) || !higher.visible || higher.iconic || higher.cloaked || is_desktop_shell(&higher.class) {
                continue;
            }
            if higher.rect.top <= top && higher.rect.bottom > top {
                subtract(&mut spans, higher.rect.left as f32, higher.rect.right as f32);
            }
        }
        // The surface stays even when nothing of its edge is visible: snow already on it is kept
        // out of sight rather than thrown off in front of the window that covers it.
        surfaces.push(Surface { id: w.handle, top: top as f32, spans });
    }

    if !have_taskbar {
        surfaces.push(Surface { id: GROUND_ID, top: screen.1 - 40.0, spans: vec![(0.0, screen.0)] });
    }
    desktop
}

fn subtract(spans: &mut Vec<(f32, f32)>, cut_left: f32, cut_right: f32) {
    let mut result = Vec::with_capacity(spans.len() + 1);
    for (left, right) in spans.drain(..) {
        if cut_right <= left || cut_left >= right {
            result.push((left, right)); // untouched
            continue;
        }
        if cut_left > left {
            result.push((left, cut_left)); // what remains on the left
        }
        if cut_right < right {
            result.push((cut_right, right)); // what remains on the right
        }
    }
    *spans = result;
}

/// Convenience for the app: enumerate and build in one go.
pub fn refresh(exclude: &[usize], screen: (f32, f32)) -> Desktop {
    build(&enumerate(), exclude, screen)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ffi::{RECT, WS_EX_TOOLWINDOW};

    fn raw(handle: usize, class: &str, rect: (i32, i32, i32, i32)) -> RawWindow {
        RawWindow {
            handle,
            class: class.to_string(),
            ex_style: 0,
            visible: true,
            iconic: false,
            cloaked: false,
            rect: RECT { left: rect.0, top: rect.1, right: rect.2, bottom: rect.3 },
        }
    }

    #[test]
    fn keeps_application_windows_and_the_taskbar() {
        let windows = vec![
            raw(1, "Chrome_WidgetWin_1", (0, 100, 800, 900)),
            raw(2, "Shell_TrayWnd", (0, 1032, 1920, 1080)),
        ];
        let surfaces = build(&windows, &[], (1920.0, 1080.0)).surfaces;
        assert_eq!(surfaces.len(), 2);
        assert_eq!(surfaces[0].spans, vec![(0.0, 800.0)]);
        assert_eq!(surfaces[1].id, 2);
    }

    #[test]
    fn skips_tool_windows_the_desktop_shell_and_tiny_windows() {
        let windows = vec![
            raw(1, "tooltips_class32", (100, 100, 200, 130)),
            raw(2, "Progman", (0, 0, 1920, 1080)),
            raw(3, "Tao Thread Event Target", (0, 0, 16, 16)),
            raw(4, "Chrome_WidgetWin_1", (0, 100, 800, 900)),
            raw(5, "CabinetWClass", (0, 0, 60, 400)), // too narrow
        ];
        let surfaces = build(&windows, &[], (1920.0, 1080.0)).surfaces;
        assert_eq!(surfaces.iter().map(|s| s.id).collect::<Vec<_>>(), vec![4, GROUND_ID]);
    }

    #[test]
    fn a_tool_window_with_a_special_class_still_counts() {
        let mut secondary = raw(2, "Shell_SecondaryTray", (1920, 1032, 3840, 1080));
        secondary.ex_style = WS_EX_TOOLWINDOW as i32;
        let mut tool = raw(3, "SomeToolWindow", (0, 0, 300, 300));
        tool.ex_style = WS_EX_TOOLWINDOW as i32;
        let surfaces = build(&[secondary, tool], &[], (3840.0, 1080.0)).surfaces;
        assert_eq!(surfaces.iter().map(|s| s.id).collect::<Vec<_>>(), vec![2]); // no fallback ground: a taskbar was found
    }

    #[test]
    fn covered_parts_of_an_edge_get_no_snow() {
        // A window in front reaches down over the left half of the top edge of the one behind it.
        let windows = vec![
            raw(1, "Front", (0, 50, 500, 1000)),
            raw(2, "Behind", (0, 100, 800, 700)),
        ];
        let surfaces = build(&windows, &[], (1920.0, 1080.0)).surfaces;
        let behind = surfaces.iter().find(|s| s.id == 2).unwrap();
        assert_eq!(behind.spans, vec![(500.0, 800.0)]);
    }

    #[test]
    fn a_wholly_covered_edge_stays_a_surface_with_nothing_visible() {
        // A window in front reaches down over the whole top edge of the one behind it.
        let windows = vec![
            raw(1, "Front", (0, 50, 1000, 1000)),
            raw(2, "Behind", (0, 100, 800, 700)),
        ];
        let surfaces = build(&windows, &[], (1920.0, 1080.0)).surfaces;
        assert_eq!(surfaces.iter().map(|s| s.id).collect::<Vec<_>>(), vec![1, 2, GROUND_ID]);
        let behind = surfaces.iter().find(|s| s.id == 2).unwrap();
        assert!(behind.spans.is_empty(), "nothing of that edge can be seen");
        assert!(!behind.contains(400.0), "so nothing lands on it");
    }

    #[test]
    fn a_window_in_front_that_does_not_reach_the_edge_covers_nothing() {
        let windows = vec![
            raw(1, "Front", (0, 500, 500, 1000)), // starts far below the other's top edge
            raw(2, "Behind", (0, 100, 800, 700)),
        ];
        let surfaces = build(&windows, &[], (1920.0, 1080.0)).surfaces;
        let behind = surfaces.iter().find(|s| s.id == 2).unwrap();
        assert_eq!(behind.spans, vec![(0.0, 800.0)]);
    }

    #[test]
    fn subtract_splits_and_removes() {
        let mut spans = vec![(0.0, 100.0)];
        subtract(&mut spans, 40.0, 60.0);
        assert_eq!(spans, vec![(0.0, 40.0), (60.0, 100.0)]);
        subtract(&mut spans, -10.0, 200.0);
        assert!(spans.is_empty());
    }

    #[test]
    fn application_windows_are_walls_and_nothing_else_is() {
        let mut tool = raw(3, "SomeToolWindow", (900, 100, 1200, 400));
        tool.ex_style = WS_EX_TOOLWINDOW as i32;
        let windows = vec![
            raw(1, "Chrome_WidgetWin_1", (0, 100, 800, 900)),
            raw(2, "Shell_TrayWnd", (0, 1032, 1920, 1080)),
            tool,
            raw(4, "WinSnowRollOverlay", (0, 0, 1920, 1080)),
        ];
        let desktop = build(&windows, &[4], (1920.0, 1080.0));
        assert_eq!(desktop.walls, vec![(0.0, 100.0, 800.0, 900.0)]);
    }

    #[test]
    fn excluded_and_invisible_windows_are_ignored() {
        let mut hidden = raw(1, "Chrome_WidgetWin_1", (0, 100, 800, 900));
        hidden.visible = false;
        let mut cloaked = raw(2, "Chrome_WidgetWin_1", (0, 100, 800, 900));
        cloaked.cloaked = true;
        let mine = raw(3, "Chrome_WidgetWin_1", (0, 100, 800, 900));
        let surfaces = build(&[hidden, cloaked, mine], &[3], (1920.0, 1080.0)).surfaces;
        assert_eq!(surfaces.iter().map(|s| s.id).collect::<Vec<_>>(), vec![GROUND_ID]);
    }

    #[test]
    fn our_own_overlay_in_front_of_everything_covers_nothing() {
        // The overlay is topmost and full-screen. Skipped as a surface, it must also not count as
        // a window in front, or no application window would have an edge left to land on.
        let overlay = raw(1, "WinSnowRollOverlay", (0, 0, 1920, 1080));
        let tray = raw(2, "WinSnowRollTray", (1800, 1040, 1920, 1080));
        let window = raw(3, "Chrome_WidgetWin_1", (20, 94, 1220, 895));
        let taskbar = raw(4, "Shell_TrayWnd", (0, 1032, 1920, 1080));
        let surfaces = build(&[overlay, tray, window, taskbar], &[1, 2], (1920.0, 1080.0)).surfaces;
        assert_eq!(surfaces.iter().map(|s| s.id).collect::<Vec<_>>(), vec![3, 4]);
        assert_eq!(surfaces[0].spans, vec![(20.0, 1220.0)]);
    }
}
