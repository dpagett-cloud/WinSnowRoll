//! The settings window: ordinary Win32 controls (trackbars, a check box, buttons) laid out in
//! code for the monitor's DPI. The window procedure lives in app.rs; this module builds the
//! controls and reads them.

use std::ffi::c_void;
use std::mem::size_of;
use std::ptr::{null, null_mut};

use crate::ffi::{self, wide, HFONT, HICON, HINSTANCE, HWND, LOGFONTW, POINT, RECT};
use crate::settings::{format_value, Setting, Settings};

pub const CLASS_NAME: &str = "WinSnowRollSettings";

const MARGIN: i32 = 16;
const CLIENT_WIDTH: i32 = 430;
const HEADING_HEIGHT: i32 = 28;
const CAPTION_HEIGHT: i32 = 20;
const SLIDER_HEIGHT: i32 = 30;
const CHECK_HEIGHT: i32 = 24;
const BUTTON_HEIGHT: i32 = 34;
const DIVIDER_PAD: i32 = 12;
const VALUE_WIDTH: i32 = 56;

const ID_SLIDER_BASE: i32 = 100;
const ID_WIND_CHECK: i32 = 200;
const ID_FILL: i32 = 300;
const ID_CLEAR: i32 = 301;
const ID_RANDOM: i32 = 302;

/// The sliders in display order. Wind on/off is a check box that precedes the wind strength.
const SLIDERS: [Setting; 8] = [
    Setting::FlakeAmount,
    Setting::FallSpeed,
    Setting::FlakeSize,
    Setting::WindStrength,
    Setting::MaxPileHeight,
    Setting::BuildUpSpeed,
    Setting::SnowballGrowthRate,
    Setting::MaxSnowballSize,
];
const WIND_STRENGTH: usize = 3;

/// What the user did in the window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    Nothing,
    Changed,
    Fill,
    Clear,
    Randomize,
}

pub struct SettingsUi {
    pub hwnd: HWND,
    dpi: u32,
    scale: f32,
    content_height: i32,
    font: HFONT,
    bold_font: HFONT,
    sliders: Vec<HWND>,
    value_labels: Vec<HWND>,
    wind_check: HWND,
    controls: Vec<HWND>,
}

impl SettingsUi {
    /// Builds the controls inside the freshly created `hwnd` (called from its WM_CREATE).
    pub fn create(hinstance: HINSTANCE, hwnd: HWND, icon: HICON, settings: &Settings) -> SettingsUi {
        let mut ui = SettingsUi {
            hwnd,
            dpi: 96,
            scale: 1.0,
            content_height: 0,
            font: null_mut(),
            bold_font: null_mut(),
            sliders: Vec::new(),
            value_labels: Vec::new(),
            wind_check: null_mut(),
            controls: Vec::new(),
        };
        unsafe {
            ffi::SendMessageW(hwnd, ffi::WM_SETICON, ffi::ICON_BIG as usize, icon as isize);
            ffi::SendMessageW(hwnd, ffi::WM_SETICON, ffi::ICON_SMALL as usize, icon as isize);
        }
        ui.build(hinstance, settings);
        ui.fit_to_content(None);
        ui
    }

    pub fn dispose(mut self) {
        self.destroy_controls();
    }

    /// The window moved to a monitor with another DPI: rebuild everything at the new scale.
    pub fn rebuild_at_dpi(&mut self, hinstance: HINSTANCE, settings: &Settings, position: (i32, i32)) {
        self.destroy_controls();
        self.build(hinstance, settings);
        self.fit_to_content(Some(position));
    }

    fn scaled(&self, value: i32) -> i32 {
        (value as f32 * self.scale).round() as i32
    }

    fn build(&mut self, hinstance: HINSTANCE, settings: &Settings) {
        self.dpi = unsafe { ffi::GetDpiForWindow(self.hwnd) }.max(96);
        self.scale = self.dpi as f32 / 96.0;
        let (font, bold_font) = create_fonts(self.dpi);
        self.font = font;
        self.bold_font = bold_font;

        let mut layout = Layout::new(hinstance, self.hwnd, self.scale, font, bold_font);
        let x = layout.s(MARGIN);
        let width = layout.s(CLIENT_WIDTH) - 2 * x;
        let mut y = layout.s(MARGIN);

        layout.heading("Falling snow", x, y, width);
        y += layout.s(HEADING_HEIGHT);

        for (index, setting) in SLIDERS.iter().enumerate() {
            if *setting == Setting::WindStrength {
                y = layout.divider(x, y, width);
                layout.heading("Wind", x, y, width);
                y += layout.s(HEADING_HEIGHT);
                self.wind_check = layout.add(
                    "BUTTON",
                    "Random wind gusts",
                    ffi::BS_AUTOCHECKBOX | ffi::WS_TABSTOP,
                    ID_WIND_CHECK,
                    x,
                    y,
                    width,
                    layout.s(CHECK_HEIGHT),
                    layout.font,
                );
                y += layout.s(CHECK_HEIGHT) + layout.s(6);
            }
            y = layout.slider(*setting, index, x, y, width);
        }

        y = layout.divider(x, y, width);
        let gap = layout.s(10);
        let buttons: [(i32, &str); 3] = [(ID_FILL, "Fill now"), (ID_CLEAR, "Clear all"), (ID_RANDOM, "Randomize")];
        let button_width = (width - gap * (buttons.len() as i32 - 1)) / buttons.len() as i32;
        for (i, (id, text)) in buttons.iter().enumerate() {
            let button_x = x + i as i32 * (button_width + gap);
            layout.add(
                "BUTTON",
                text,
                ffi::BS_PUSHBUTTON | ffi::WS_TABSTOP,
                *id,
                button_x,
                y,
                button_width,
                layout.s(BUTTON_HEIGHT),
                layout.font,
            );
        }
        self.content_height = y + layout.s(BUTTON_HEIGHT) + layout.s(MARGIN);

        self.controls = layout.controls;
        self.sliders = layout.sliders;
        self.value_labels = layout.values;
        self.sync(settings);
    }

    fn destroy_controls(&mut self) {
        for hwnd in self.controls.drain(..) {
            // Destroying the parent takes its children along; skip any that are already gone.
            if unsafe { ffi::IsWindow(hwnd) } != 0 {
                unsafe { ffi::DestroyWindow(hwnd) };
            }
        }
        self.sliders.clear();
        self.value_labels.clear();
        self.wind_check = null_mut();
        unsafe {
            if !self.font.is_null() {
                ffi::DeleteObject(self.font);
            }
            if !self.bold_font.is_null() {
                ffi::DeleteObject(self.bold_font);
            }
        }
        self.font = null_mut();
        self.bold_font = null_mut();
    }

    /// Sizes the window to its content, centred on the pointer (or at `position`), kept on screen.
    pub fn fit_to_content(&self, position: Option<(i32, i32)>) {
        unsafe {
            let style = ffi::GetWindowLongPtrW(self.hwnd, ffi::GWL_STYLE) as u32;
            let ex_style = ffi::GetWindowLongPtrW(self.hwnd, ffi::GWL_EXSTYLE) as u32;
            let mut frame = RECT { left: 0, top: 0, right: self.scaled(CLIENT_WIDTH), bottom: self.content_height };
            if ffi::AdjustWindowRectExForDpi(&mut frame, style, 0, ex_style, self.dpi) == 0 {
                // Title bar and borders, roughly, if the API would not say.
                frame = RECT { left: -self.scaled(8), top: -self.scaled(23), right: frame.right + self.scaled(8), bottom: frame.bottom + self.scaled(8) };
            }
            let (width, height) = (frame.right - frame.left, frame.bottom - frame.top);

            let (mut x, mut y) = match position {
                Some(point) => point,
                None => {
                    let mut cursor = POINT::default();
                    ffi::GetCursorPos(&mut cursor);
                    (cursor.x - width / 2, cursor.y - height / 2)
                }
            };
            let (left, top, screen_width, screen_height) = ffi::virtual_screen();
            x = x.clamp(left, (left + screen_width - width).max(left));
            y = y.clamp(top, (top + screen_height - height).max(top));
            ffi::SetWindowPos(self.hwnd, null_mut(), x, y, width, height, ffi::SWP_NOZORDER | ffi::SWP_NOACTIVATE);
        }
    }

    /// Shows `settings` on the controls.
    pub fn sync(&mut self, settings: &Settings) {
        unsafe {
            for (index, setting) in SLIDERS.iter().enumerate() {
                let value = setting.get(settings);
                ffi::SendMessageW(self.sliders[index], ffi::TBM_SETPOS, 1, position_of(*setting, value) as isize);
                let text = format_value(value, setting.decimals());
                ffi::SetWindowTextW(self.value_labels[index], wide(&text).as_ptr());
            }
            ffi::SendMessageW(self.wind_check, ffi::BM_SETCHECK, settings.wind_enabled as usize, 0);
            ffi::EnableWindow(self.sliders[WIND_STRENGTH], settings.wind_enabled as i32);
        }
    }

    /// Applies a moved trackbar; true if a value changed.
    pub fn on_scroll(&mut self, slider: HWND, settings: &mut Settings) -> bool {
        let Some(index) = self.sliders.iter().position(|handle| *handle == slider) else {
            return false;
        };
        let setting = SLIDERS[index];
        let position = unsafe { ffi::SendMessageW(slider, ffi::TBM_GETPOS, 0, 0) } as i32;
        let value = value_at(setting, position.clamp(0, positions(setting)));
        if (setting.get(settings) - value).abs() < 0.001 {
            return false;
        }
        setting.set(settings, value);
        let text = format_value(value, setting.decimals());
        unsafe { ffi::SetWindowTextW(self.value_labels[index], wide(&text).as_ptr()) };
        true
    }

    /// Handles a click on a check box or button.
    pub fn on_command(&mut self, id: i32, settings: &mut Settings) -> Command {
        match id {
            ID_WIND_CHECK => {
                let checked = unsafe { ffi::SendMessageW(self.wind_check, ffi::BM_GETCHECK, 0, 0) } == ffi::BST_CHECKED;
                settings.wind_enabled = checked;
                self.sync(settings);
                Command::Changed
            }
            ID_FILL => Command::Fill,
            ID_CLEAR => Command::Clear,
            ID_RANDOM => Command::Randomize,
            _ => Command::Nothing,
        }
    }
}

fn caption(setting: Setting) -> &'static str {
    match setting {
        Setting::FlakeAmount => "Snowfall amount",
        Setting::FallSpeed => "Fall speed",
        Setting::FlakeSize => "Flake size",
        Setting::WindStrength => "Wind strength",
        Setting::MaxPileHeight => "Maximum snow depth",
        Setting::BuildUpSpeed => "Snow build-up speed",
        Setting::SnowballGrowthRate => "Snowball growth rate",
        Setting::MaxSnowballSize => "Maximum snowball size",
        Setting::WindEnabled => "Wind",
    }
}

/// Places the controls at one scale. A separate helper so that `build` reads as the layout it
/// describes, and so the child windows are created without touching the half-built UI.
struct Layout {
    hinstance: HINSTANCE,
    parent: HWND,
    scale: f32,
    font: HFONT,
    bold_font: HFONT,
    controls: Vec<HWND>,
    sliders: Vec<HWND>,
    values: Vec<HWND>,
}

impl Layout {
    fn new(hinstance: HINSTANCE, parent: HWND, scale: f32, font: HFONT, bold_font: HFONT) -> Layout {
        Layout { hinstance, parent, scale, font, bold_font, controls: Vec::new(), sliders: Vec::new(), values: Vec::new() }
    }

    /// A distance in 96-dpi pixels, at this scale.
    fn s(&self, value: i32) -> i32 {
        (value as f32 * self.scale).round() as i32
    }

    #[allow(clippy::too_many_arguments)]
    fn add(
        &mut self,
        class: &str,
        text: &str,
        style: u32,
        id: i32,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
        font: HFONT,
    ) -> HWND {
        let (class_w, text_w) = (wide(class), wide(text));
        let hwnd = unsafe {
            ffi::CreateWindowExW(
                0,
                class_w.as_ptr(),
                text_w.as_ptr(),
                ffi::WS_CHILD | ffi::WS_VISIBLE | style,
                x,
                y,
                width,
                height,
                self.parent,
                id as usize as ffi::HMENU,
                self.hinstance,
                null(),
            )
        };
        if !hwnd.is_null() {
            unsafe { ffi::SendMessageW(hwnd, ffi::WM_SETFONT, font as usize, 1) };
            self.controls.push(hwnd);
        }
        hwnd
    }

    fn heading(&mut self, text: &str, x: i32, y: i32, width: i32) {
        self.add("STATIC", text, ffi::SS_LEFT, 0, x, y, width, self.s(HEADING_HEIGHT), self.bold_font);
    }

    /// An etched line with air around it; returns the next y.
    fn divider(&mut self, x: i32, y: i32, width: i32) -> i32 {
        let line_y = y + self.s(DIVIDER_PAD);
        self.add("STATIC", "", ffi::SS_ETCHEDHORZ, 0, x, line_y, width, 1, self.font);
        line_y + 1 + self.s(DIVIDER_PAD)
    }

    /// A caption with its current value on the right, and the trackbar below; returns the next y.
    fn slider(&mut self, setting: Setting, index: usize, x: i32, y: i32, width: i32) -> i32 {
        let caption_height = self.s(CAPTION_HEIGHT);
        self.add("STATIC", caption(setting), ffi::SS_LEFT, 0, x, y, width - self.s(VALUE_WIDTH), caption_height, self.font);
        let label = self.add(
            "STATIC",
            "",
            ffi::SS_RIGHT,
            0,
            x + width - self.s(VALUE_WIDTH),
            y,
            self.s(VALUE_WIDTH),
            caption_height,
            self.font,
        );
        // A trackbar always reports drags, clicks and keys to its parent; no style is needed
        // for that. TBS_NOTICKS (0x0010) leaves a bare channel with a thumb: 0x0080, which looks
        // like the same thing, is TBS_NOTHUMB, and draws no thumb at all.
        let style = ffi::TBS_HORZ | ffi::TBS_NOTICKS | ffi::TBS_BOTH | ffi::WS_TABSTOP;
        let track = self.add(
            "msctls_trackbar32",
            "",
            style,
            ID_SLIDER_BASE + index as i32,
            x,
            y + caption_height,
            width,
            self.s(SLIDER_HEIGHT),
            self.font,
        );
        let steps = positions(setting);
        unsafe {
            // Slider positions are integers; the value is `min + position * step`.
            ffi::SendMessageW(track, ffi::TBM_SETRANGEMIN, 0, 0);
            ffi::SendMessageW(track, ffi::TBM_SETRANGEMAX, 0, steps as isize);
            ffi::SendMessageW(track, ffi::TBM_SETLINESIZE, 0, 1);
            ffi::SendMessageW(track, ffi::TBM_SETPAGESIZE, 0, (steps / 10).max(1) as isize);
        }
        self.sliders.push(track);
        self.values.push(label);
        y + caption_height + self.s(SLIDER_HEIGHT)
    }
}

/// The smallest step a slider can express for this setting.
fn step(setting: Setting) -> f32 {
    if setting.decimals() == 0 {
        1.0
    } else {
        0.1
    }
}

fn positions(setting: Setting) -> i32 {
    let (min, max) = setting.range();
    ((max - min) / step(setting)).round() as i32
}

fn value_at(setting: Setting, position: i32) -> f32 {
    setting.range().0 + position as f32 * step(setting)
}

fn position_of(setting: Setting, value: f32) -> i32 {
    ((value - setting.range().0) / step(setting)).round() as i32
}

/// The system's message font at 10 points: the regular and the bold variant.
fn create_fonts(dpi: u32) -> (HFONT, HFONT) {
    unsafe {
        let mut metrics: ffi::NONCLIENTMETRICSW = std::mem::zeroed();
        metrics.cbSize = size_of::<ffi::NONCLIENTMETRICSW>() as u32;
        let got_metrics = ffi::SystemParametersInfoForDpi(ffi::SPI_GETNONCLIENTMETRICS, metrics.cbSize, &mut metrics as *mut _ as *mut c_void, 0, dpi) != 0
            || ffi::SystemParametersInfoW(ffi::SPI_GETNONCLIENTMETRICS, metrics.cbSize, &mut metrics as *mut _ as *mut c_void, 0) != 0;
        let mut regular: LOGFONTW = if got_metrics { metrics.lfMessageFont } else { default_font() };
        // 10 points: a notch larger than the 9 point message font, for a window read at a glance.
        regular.lfHeight = -((10 * dpi as i32 + 36) / 72);
        regular.lfWeight = 400;
        let mut bold = regular;
        bold.lfWeight = 700;
        (ffi::CreateFontIndirectW(&regular), ffi::CreateFontIndirectW(&bold))
    }
}

fn default_font() -> LOGFONTW {
    let mut font: LOGFONTW = unsafe { std::mem::zeroed() };
    let face: Vec<u16> = "Segoe UI".encode_utf16().collect();
    font.lfFaceName[..face.len()].copy_from_slice(&face);
    font.lfCharSet = 1; // DEFAULT_CHARSET
    font
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_slider_round_trips_its_default_value() {
        let mut settings = Settings::default();
        settings.clamp();
        for setting in SLIDERS {
            let value = setting.get(&settings);
            let round_tripped = value_at(setting, position_of(setting, value));
            assert!((value - round_tripped).abs() < step(setting) / 2.0 + 0.001, "{setting:?}: {value} -> {round_tripped}");
        }
    }

    #[test]
    fn slider_ends_are_the_range_ends() {
        for setting in SLIDERS {
            let (min, max) = setting.range();
            assert!((value_at(setting, 0) - min).abs() < 0.001, "{setting:?}");
            assert!((value_at(setting, positions(setting)) - max).abs() < 0.001, "{setting:?}");
        }
    }

    #[test]
    fn decimal_settings_move_in_tenths() {
        assert_eq!(step(Setting::BuildUpSpeed), 0.1);
        assert_eq!(value_at(Setting::BuildUpSpeed, 11), 1.2); // the default
        assert_eq!(position_of(Setting::BuildUpSpeed, 1.2), 11);
        assert_eq!(step(Setting::FlakeSize), 1.0);
    }

    #[test]
    fn every_setting_has_a_slider_except_the_wind_switch() {
        let sliders: Vec<Setting> = SLIDERS.to_vec();
        for setting in Setting::ALL {
            if setting == Setting::WindEnabled {
                assert!(!sliders.contains(&setting));
            } else {
                assert!(sliders.contains(&setting), "{setting:?} missing");
            }
        }
        assert_eq!(SLIDERS[WIND_STRENGTH], Setting::WindStrength);
    }
}
