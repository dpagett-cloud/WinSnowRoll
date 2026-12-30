//! Glue: the overlay window, the tray window, the settings window, and the frame loop.
//!
//! Window procedures reach the app through a raw pointer stored in the window. Nothing holds a
//! borrow into the app across a call that can run window code of our own (creating a window, the
//! tray menu's nested message loop, destroying a window), so a re-entrant message always finds
//! consistent state.

use std::ffi::c_void;
use std::mem::size_of;
use std::path::PathBuf;
use std::ptr::{null, null_mut};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use crate::engine::{CursorKind, Engine, Rng};
use crate::ffi::{self, wide, HBRUSH, HCURSOR, HICON, HINSTANCE, HWND, LPARAM, LRESULT, MSG, POINT, RECT, WPARAM};
use crate::frame_timer::{FrameTimer, WM_FRAME};
use crate::geom::RectI;
use crate::raster::BACKGROUND;
use crate::renderer::Renderer;
use crate::settings::{Settings, Setting};
use crate::settings_ui::{self, Command, SettingsUi};
use crate::surfaces;
use crate::tray::{self, Tray, TrayCommand, WM_TRAY};

const OVERLAY_CLASS: &str = "WinSnowRollOverlay";
const TRAY_CLASS: &str = "WinSnowRollTray";

const OVERLAY_EX_STYLE: u32 =
    ffi::WS_EX_LAYERED | ffi::WS_EX_TRANSPARENT | ffi::WS_EX_NOACTIVATE | ffi::WS_EX_TOOLWINDOW | ffi::WS_EX_TOPMOST;
const SETTINGS_STYLE: u32 = ffi::WS_OVERLAPPED | ffi::WS_CAPTION | ffi::WS_SYSMENU | ffi::WS_MINIMIZEBOX | ffi::WS_CLIPCHILDREN;
const SETTINGS_EX_STYLE: u32 = ffi::WS_EX_APPWINDOW | ffi::WS_EX_TOPMOST | ffi::WS_EX_CONTROLPARENT;
const CW_USEDEFAULT: i32 = i32::MIN;

/// The C# version holds a mutex of the same name, so the two cannot run at once.
const MUTEX_NAME: &str = "Local\\WinSnowRoll_Overlay";
const SHOW_SETTINGS_MESSAGE: &str = "WinSnowRoll.ShowSettings";

/// Window timers: saving is debounced, and the frame clock has a plain-timer fallback.
const TIMER_SAVE: usize = 1;
const TIMER_FRAME: usize = 2;
const SAVE_DELAY_MS: u32 = 500;
const SURFACE_REFRESH_SECONDS: f64 = 0.3;

/// Up to this many changed rectangles a frame is repainted incrementally; beyond it the buffer
/// is cleared and redrawn whole. With the flakes in x order the per-rectangle work is small, so
/// this only guards against pathological cases.
const MAX_INCREMENTAL_RECTS: usize = 2000;

const ALREADY_RUNNING: &str = "WinSnowRoll is already running. Look for the snowflake icon in the \
     notification area.";
const START_FAILED: &str = "WinSnowRoll failed to start";

pub struct App {
    hinstance: HINSTANCE,
    settings: Settings,
    settings_path: PathBuf,
    engine: Engine,
    overlay: HWND,
    tray_window: HWND,
    settings_window: HWND,
    tray: Option<Tray>,
    icon: HICON,
    small_icon: HICON,
    /// Indexed by `CursorKind`: none, pile, snowball.
    cursors: [HCURSOR; 3],
    renderer: Renderer,
    frame_timer: Option<FrameTimer>,
    settings_ui: Option<SettingsUi>,
    mutex: ffi::HANDLE,
    show_settings_msg: u32,
    taskbar_created_msg: u32,
    /// True while the overlay lets clicks through to the windows below.
    click_through: bool,
    cursor_kind: CursorKind,
    was_visible: bool,
    /// The buffer has not been drawn whole since the window was created or resized; the frame
    /// loop must start over from a complete picture before repainting rectangles in it.
    needs_full_present: bool,
    start: Instant,
    last_frame: f64,
    last_surface_refresh: f64,
    origin: (i32, i32),
    size: (i32, i32),
}

/// Starts the program; returns the process exit code.
pub fn run(args: &[String]) -> i32 {
    unsafe { ffi::SetProcessDpiAwarenessContext(-4isize as ffi::HANDLE) };

    let hinstance = unsafe { ffi::GetModuleHandleW(null()) };
    if hinstance.is_null() {
        return 1;
    }
    let show_settings_msg = unsafe { ffi::RegisterWindowMessageW(wide(SHOW_SETTINGS_MESSAGE).as_ptr()) };
    let wants_settings = args.iter().any(|arg| arg.eq_ignore_ascii_case("--settings") || arg.eq_ignore_ascii_case("/settings"));

    let mutex = unsafe { ffi::CreateMutexW(null(), 1, wide(MUTEX_NAME).as_ptr()) };
    if !mutex.is_null() && unsafe { ffi::GetLastError() } == ffi::ERROR_ALREADY_EXISTS {
        unsafe { ffi::CloseHandle(mutex) };
        if wants_settings {
            unsafe { ffi::PostMessageW(ffi::HWND_BROADCAST, show_settings_msg, 0, 0) };
        } else {
            unsafe {
                ffi::MessageBoxW(
                    null_mut(),
                    wide(ALREADY_RUNNING).as_ptr(),
                    wide("WinSnowRoll").as_ptr(),
                    ffi::MB_OK | ffi::MB_ICONINFORMATION,
                )
            };
        }
        return 0;
    }

    let controls = ffi::INITCOMMONCONTROLSEX { dwSize: size_of::<ffi::INITCOMMONCONTROLSEX>() as u32, dwICC: ffi::ICC_BAR_CLASSES };
    unsafe { ffi::InitCommonControlsEx(&controls) };

    let settings_path = settings_path();
    let mut settings = Settings::load_or_migrate(&settings_path).unwrap_or_default();
    settings.clamp();

    let created = unsafe { App::create(hinstance, mutex, settings, settings_path, show_settings_msg) };
    let mut app = match created {
        Ok(app) => Box::new(app),
        Err(error) => {
            report(&format!("{START_FAILED}: {error}"));
            return 1;
        }
    };
    let pointer: *mut App = &mut *app;
    unsafe { (*pointer).start() };
    // Asked for the settings window on a first start rather than by a second launch.
    if wants_settings {
        unsafe { open_settings(pointer) };
    }
    let exit_code = message_loop(pointer);
    drop(app); // stops the clock, removes the tray icon, frees the GDI objects
    exit_code
}

fn message_loop(pointer: *mut App) -> i32 {
    let mut msg = MSG::default();
    unsafe {
        loop {
            let result = ffi::GetMessageW(&mut msg, null_mut(), 0, 0);
            if result == 0 {
                return 0; // WM_QUIT
            }
            if result < 0 {
                return 1;
            }
            // The settings window handles Tab, Enter and the arrow keys itself.
            let dialog = (*pointer).settings_ui.as_ref().map(|ui| ui.hwnd);
            if let Some(dialog) = dialog {
                if ffi::IsDialogMessageW(dialog, &mut msg) != 0 {
                    continue;
                }
            }
            ffi::TranslateMessage(&msg);
            ffi::DispatchMessageW(&msg);
        }
    }
}

impl App {
    unsafe fn create(
        hinstance: HINSTANCE,
        mutex: ffi::HANDLE,
        settings: Settings,
        settings_path: PathBuf,
        show_settings_msg: u32,
    ) -> Result<App, String> {
        let taskbar_created_msg = ffi::RegisterWindowMessageW(wide("TaskbarCreated").as_ptr());
        let icon = crate::icon::create(32).ok_or("could not draw the snowflake icon")?;
        let small_icon = crate::icon::create(ffi::GetSystemMetrics(ffi::SM_CXSMICON).max(16))
            .ok_or("could not draw the small snowflake icon")?;
        register_classes(hinstance, icon)?;

        let (origin, size) = virtual_screen();
        let overlay = create_window(
            hinstance,
            OVERLAY_CLASS,
            "",
            ffi::WS_POPUP,
            OVERLAY_EX_STYLE,
            origin.0,
            origin.1,
            size.0,
            size.1,
            null(),
        )?;
        let tray_window = create_window(hinstance, TRAY_CLASS, "", ffi::WS_POPUP, 0, 0, 0, 0, 0, null())?;
        let tray = Tray::add(tray_window, small_icon)?;

        let cursors = [
            ffi::LoadCursorW(null_mut(), ffi::IDC_ARROW),
            ffi::LoadCursorW(null_mut(), ffi::IDC_SIZEALL),
            ffi::LoadCursorW(null_mut(), ffi::IDC_HAND),
        ];
        let renderer = Renderer::new(size.0, size.1)?;
        let seed = fresh_seed();
        let mut engine = Engine::new(settings, seed);
        engine.set_screen(size.0 as f32, size.1 as f32);

        Ok(App {
            hinstance,
            settings,
            settings_path,
            engine,
            overlay,
            tray_window,
            settings_window: null_mut(),
            tray: Some(tray),
            icon,
            small_icon,
            cursors,
            renderer,
            frame_timer: None,
            settings_ui: None,
            mutex,
            show_settings_msg,
            taskbar_created_msg,
            click_through: true,
            cursor_kind: CursorKind::None,
            was_visible: false,
            needs_full_present: true,
            start: Instant::now(),
            last_frame: 0.0,
            last_surface_refresh: 0.0,
            origin,
            size,
        })
    }

    /// Shows the overlay and starts the frame clock. Called once the app sits at its final address.
    unsafe fn start(&mut self) {
        let pointer: *mut App = self;
        ffi::SetWindowLongPtrW(self.overlay, ffi::GWLP_USERDATA, pointer as isize);
        ffi::SetWindowLongPtrW(self.tray_window, ffi::GWLP_USERDATA, pointer as isize);
        ffi::ShowWindow(self.overlay, ffi::SW_SHOWNOACTIVATE);
        self.refresh_surfaces(self.now());
        match FrameTimer::start(self.overlay) {
            Ok(timer) => self.frame_timer = Some(timer),
            Err(error) => {
                // Windows older than 10 1803 has no high-resolution waitable timer.
                report(&format!("{error}; falling back to a standard timer"));
                ffi::SetTimer(self.overlay, TIMER_FRAME, 16, null());
            }
        }
    }

    fn now(&self) -> f64 {
        self.start.elapsed().as_secs_f64()
    }

    // ------------------------------------------------------------ frame loop

    fn frame(&mut self) {
        let now = self.now();
        let delta = (now - self.last_frame).min(0.1);
        self.last_frame = now;
        self.engine.update(delta, now);
        self.poll_pointer();

        let visible = self.engine.has_visible_snow();
        if visible && now - self.last_surface_refresh >= SURFACE_REFRESH_SECONDS {
            self.refresh_surfaces(now);
        }
        if visible {
            self.present();
        } else if self.was_visible {
            // The last of the snow went away: clear the screen once.
            self.redraw_all();
            self.engine.take_dirty_rects();
        }
        if visible != self.was_visible {
            self.was_visible = visible;
            if let Some(timer) = &self.frame_timer {
                timer.set_idle(!visible);
            }
        }
    }

    /// Repaints what changed since the last frame in the persistent buffer, then pushes the
    /// buffer to the window (whole, as every push has to be: see renderer.rs).
    fn present(&mut self) {
        let rects = self.engine.take_dirty_rects();
        if self.needs_full_present || rects.len() > MAX_INCREMENTAL_RECTS {
            // After a resize nothing in the buffer can be trusted.
            self.redraw_all();
            return;
        }
        for rect in rects {
            self.renderer.fill(rect, BACKGROUND);
            let (buffer, stride) = self.renderer.pixels_mut();
            self.engine.draw_region(buffer, stride, rect);
        }
        self.renderer.present(self.overlay);
    }

    fn redraw_all(&mut self) {
        self.needs_full_present = false;
        let all = RectI::new(0, 0, self.renderer.width, self.renderer.height);
        self.renderer.fill(all, BACKGROUND);
        let (buffer, stride) = self.renderer.pixels_mut();
        self.engine.draw_region(buffer, stride, all);
        self.renderer.present(self.overlay);
    }

    /// Follows the pointer: a snowball or pile under it is grabbed (hover), so the overlay stops
    /// letting clicks through. Runs every frame, also while click-through.
    fn poll_pointer(&mut self) {
        let mut point = POINT::default();
        if unsafe { ffi::GetCursorPos(&mut point) } == 0 {
            return;
        }
        unsafe { ffi::ScreenToClient(self.overlay, &mut point) };
        let kind = self.engine.pointer((point.x as f32, point.y as f32), self.now());
        let wants_mouse = self.engine.wants_mouse();
        if wants_mouse == self.click_through {
            self.set_click_through(!wants_mouse);
        }
        self.cursor_kind = kind;
    }

    fn set_click_through(&mut self, click_through: bool) {
        self.click_through = click_through;
        unsafe {
            let style = ffi::GetWindowLongPtrW(self.overlay, ffi::GWL_EXSTYLE);
            let bit = ffi::WS_EX_TRANSPARENT as isize;
            let style = if click_through { style | bit } else { style & !bit };
            ffi::SetWindowLongPtrW(self.overlay, ffi::GWL_EXSTYLE, style);
        }
    }

    fn refresh_surfaces(&mut self, now: f64) {
        self.last_surface_refresh = now;
        let exclude = [self.overlay as usize, self.tray_window as usize, self.settings_window as usize];
        let surfaces::Desktop { surfaces: found, walls } = surfaces::refresh(&exclude, (self.size.0 as f32, self.size.1 as f32));
        // The engine works in overlay coordinates; shift for a virtual screen not rooted at 0,0.
        let (shift_x, shift_y) = (self.origin.0 as f32, self.origin.1 as f32);
        let shifted = found
            .into_iter()
            .map(|mut surface| {
                surface.top -= shift_y;
                surface.spans = surface.spans.iter().map(|(left, right)| (left - shift_x, right - shift_x)).collect();
                surface
            })
            .collect();
        self.engine.set_walls(walls.into_iter().map(|(left, top, right, bottom)| (left - shift_x, top - shift_y, right - shift_x, bottom - shift_y)).collect());
        self.engine.set_surfaces(shifted, now);
    }

    /// Resolution or taskbar settings changed: follow the virtual screen, re-measure the surfaces.
    fn display_changed(&mut self) {
        let (origin, size) = virtual_screen();
        if origin != self.origin || size != self.size {
            self.origin = origin;
            self.size = size;
            unsafe {
                ffi::SetWindowPos(self.overlay, null_mut(), origin.0, origin.1, size.0, size.1, ffi::SWP_NOZORDER | ffi::SWP_NOACTIVATE);
            }
            if self.renderer.resize(size.0, size.1).is_ok() {
                self.engine.set_screen(size.0 as f32, size.1 as f32);
                self.needs_full_present = true;
            }
        }
        self.last_surface_refresh = 0.0;
    }

    // ------------------------------------------------------------ settings window

    /// Builds the controls of a freshly created settings window.
    fn init_settings_window(&mut self, hwnd: HWND) {
        let ui = SettingsUi::create(self.hinstance, hwnd, self.icon, &self.settings);
        self.settings_ui = Some(ui);
    }

    fn settings_dpi_changed(&mut self, lparam: LPARAM) {
        let suggested: &RECT = unsafe { &*(lparam as *const RECT) };
        let position = (suggested.left, suggested.top);
        let settings = self.settings;
        if let Some(ui) = self.settings_ui.as_mut() {
            ui.rebuild_at_dpi(self.hinstance, &settings, position);
        }
    }

    fn settings_scrolled(&mut self, slider: HWND) {
        let changed = match self.settings_ui.as_mut() {
            Some(ui) => ui.on_scroll(slider, &mut self.settings),
            None => false,
        };
        if changed {
            self.settings_changed();
        }
    }

    fn settings_command(&mut self, id: i32) {
        let Some(ui) = self.settings_ui.as_mut() else { return };
        let command = ui.on_command(id, &mut self.settings);
        match command {
            Command::Nothing => {}
            Command::Changed => self.settings_changed(),
            Command::Fill => self.engine.fill_now(self.now()),
            Command::Clear => self.engine.clear_snow(),
            Command::Randomize => self.randomize(),
        }
    }

    fn settings_changed(&mut self) {
        self.engine.set_settings(self.settings);
        unsafe { ffi::SetTimer(self.overlay, TIMER_SAVE, SAVE_DELAY_MS, null()) };
    }

    fn randomize(&mut self) {
        let mut rng = Rng::new(fresh_seed() | 1);
        let mut settings = Settings::default();
        for setting in Setting::ALL {
            let (min, max) = setting.range();
            setting.set(&mut settings, rng.between(min, max));
        }
        settings.wind_enabled = rng.unit() < 0.8;
        self.settings = settings;
        if let Some(ui) = self.settings_ui.as_mut() {
            ui.sync(&self.settings);
        }
        self.settings_changed();
    }

    fn close_settings(&mut self) {
        self.destroy_settings_window();
        self.save_settings();
    }

    fn destroy_settings_window(&mut self) {
        let Some(ui) = self.settings_ui.take() else { return };
        self.settings_window = null_mut();
        unsafe {
            if ffi::IsWindow(ui.hwnd) != 0 {
                ffi::SetWindowLongPtrW(ui.hwnd, ffi::GWLP_USERDATA, 0);
                ffi::DestroyWindow(ui.hwnd);
            }
        }
        ui.dispose();
    }

    // ------------------------------------------------------------ tray and lifetime

    fn run_tray_command(&mut self, command: TrayCommand) {
        match command {
            TrayCommand::Settings => unsafe { open_settings(self) },
            TrayCommand::ToggleSnow => self.toggle_snow(),
            TrayCommand::ClearSnow => self.engine.clear_snow(),
            TrayCommand::Exit => self.shutdown(),
        }
    }

    fn toggle_snow(&mut self) {
        self.engine.toggle();
        self.redraw_all();
    }

    fn save_settings(&mut self) {
        self.settings.save(&self.settings_path);
    }

    fn shutdown(&mut self) {
        self.save_settings();
        self.destroy_settings_window();
        // The clock stops posting before the overlay goes away, and nothing else reads the app
        // through the windows once they are torn down.
        self.frame_timer.take();
        if let Some(tray) = self.tray.take() {
            tray.remove();
        }
        unsafe {
            ffi::SetWindowLongPtrW(self.tray_window, ffi::GWLP_USERDATA, 0);
            ffi::DestroyWindow(self.tray_window);
            ffi::SetWindowLongPtrW(self.overlay, ffi::GWLP_USERDATA, 0);
            ffi::DestroyWindow(self.overlay); // its WM_DESTROY quits the message loop
        }
    }
}

impl Drop for App {
    fn drop(&mut self) {
        self.frame_timer.take();
        if let Some(tray) = self.tray.take() {
            tray.remove();
        }
        self.destroy_settings_window();
        unsafe {
            for hwnd in [self.tray_window, self.overlay] {
                if ffi::IsWindow(hwnd) != 0 {
                    ffi::SetWindowLongPtrW(hwnd, ffi::GWLP_USERDATA, 0);
                    ffi::DestroyWindow(hwnd);
                }
            }
            ffi::DestroyIcon(self.icon);
            ffi::DestroyIcon(self.small_icon);
            ffi::CloseHandle(self.mutex);
        }
    }
}

/// Opens the settings window, or brings the existing one to the front. A free function on a raw
/// pointer: creating the window runs its window procedure, which reads the app back.
unsafe fn open_settings(app: *mut App) {
    let existing = (*app).settings_window;
    if ffi::IsWindow(existing) != 0 {
        ffi::ShowWindow(existing, ffi::SW_RESTORE);
        bring_to_front(existing);
        return;
    }
    let created = create_window(
        (*app).hinstance,
        settings_ui::CLASS_NAME,
        "WinSnowRoll settings",
        SETTINGS_STYLE,
        SETTINGS_EX_STYLE,
        CW_USEDEFAULT,
        CW_USEDEFAULT,
        430,
        640,
        app.cast(),
    );
    match created {
        Ok(hwnd) => {
            (*app).settings_window = hwnd;
            (*app).init_settings_window(hwnd);
            ffi::ShowWindow(hwnd, ffi::SW_SHOW);
            bring_to_front(hwnd);
        }
        Err(error) => report(&error),
    }
}

/// Makes the window the foreground one. Windows refuses `SetForegroundWindow` to a process that
/// does not have the foreground (which this is when a second launch asks for the window), so the
/// switch Alt+Tab performs is the fallback. The window is topmost either way.
unsafe fn bring_to_front(hwnd: HWND) {
    if ffi::SetForegroundWindow(hwnd) == 0 {
        ffi::SwitchToThisWindow(hwnd, 1);
    }
}

// ---------------------------------------------------------------- window procedures

fn app_of(hwnd: HWND) -> *mut App {
    unsafe { ffi::GetWindowLongPtrW(hwnd, ffi::GWLP_USERDATA) as *mut App }
}

/// The coordinates packed into an LPARAM (client or screen, 16 bits each, signed).
fn packed_point(lparam: LPARAM) -> (i32, i32) {
    ((lparam & 0xFFFF) as u16 as i16 as i32, ((lparam >> 16) & 0xFFFF) as u16 as i16 as i32)
}

unsafe extern "system" fn overlay_wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let app = app_of(hwnd);
    match msg {
        WM_FRAME => {
            if !app.is_null() {
                (*app).frame();
            }
            0
        }
        ffi::WM_TIMER => {
            if !app.is_null() {
                if wparam == TIMER_SAVE {
                    ffi::KillTimer(hwnd, TIMER_SAVE);
                    (*app).save_settings();
                } else if wparam == TIMER_FRAME {
                    (*app).frame();
                }
            }
            0
        }
        // Only a pile or a snowball is something to click; everywhere else the overlay tells
        // Windows there is nothing here, and the window below gets the click.
        ffi::WM_NCHITTEST => {
            let (x, y) = packed_point(lparam);
            let mut point = POINT { x, y };
            let on_snow = !app.is_null() && ffi::ScreenToClient(hwnd, &mut point) != 0 && (*app).engine.hits((point.x as f32, point.y as f32));
            if on_snow {
                ffi::HTCLIENT
            } else {
                ffi::HTTRANSPARENT
            }
        }
        ffi::WM_MOUSEACTIVATE => ffi::MA_NOACTIVATE,
        ffi::WM_SETCURSOR => {
            let hit = (lparam & 0xFFFF) as u32;
            if !app.is_null() && hit == ffi::HTCLIENT as u32 {
                ffi::SetCursor((*app).cursors[(*app).cursor_kind as usize]);
                1
            } else {
                ffi::DefWindowProcW(hwnd, msg, wparam, lparam)
            }
        }
        ffi::WM_MOUSEMOVE => {
            if !app.is_null() {
                let (x, y) = packed_point(lparam);
                let now = (*app).now();
                (*app).engine.mouse_move((x as f32, y as f32), now);
            }
            0
        }
        ffi::WM_LBUTTONDOWN => {
            if !app.is_null() {
                let (x, y) = packed_point(lparam);
                let now = (*app).now();
                if (*app).engine.mouse_down((x as f32, y as f32), now) {
                    ffi::SetCapture(hwnd);
                }
            }
            0
        }
        ffi::WM_LBUTTONUP => {
            if !app.is_null() {
                let (x, y) = packed_point(lparam);
                let now = (*app).now();
                let released = (*app).engine.mouse_up((x as f32, y as f32), now);
                if released {
                    // Sends WM_CAPTURECHANGED, which the engine ignores now that nothing is held.
                    ffi::ReleaseCapture();
                }
            }
            0
        }
        ffi::WM_CAPTURECHANGED => {
            if !app.is_null() {
                (*app).engine.capture_lost((*app).now());
            }
            0
        }
        ffi::WM_DISPLAYCHANGE | ffi::WM_SETTINGCHANGE => {
            if !app.is_null() {
                (*app).display_changed();
            }
            0
        }
        ffi::WM_CLOSE => {
            if !app.is_null() {
                (*app).shutdown();
            }
            0
        }
        ffi::WM_DESTROY => {
            ffi::PostQuitMessage(0);
            0
        }
        _ => {
            if msg != 0 && !app.is_null() && msg == (*app).show_settings_msg {
                open_settings(app);
                return 0;
            }
            ffi::DefWindowProcW(hwnd, msg, wparam, lparam)
        }
    }
}

unsafe extern "system" fn tray_wndproc(hwnd: HWND, msg: u32, _wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let app = app_of(hwnd);
    if msg == WM_TRAY {
        let event = lparam as u32;
        if event == ffi::WM_RBUTTONUP || event == ffi::WM_CONTEXTMENU {
            if app.is_null() {
                return 0;
            }
            let mut point = POINT::default();
            ffi::GetCursorPos(&mut point);
            let enabled = (*app).engine.enabled();
            // The menu runs its own message loop: nothing is borrowed from the app across it.
            let command = tray::show_menu(hwnd, point.x, point.y, enabled);
            if let Some(command) = command {
                (*app).run_tray_command(command);
            }
        } else if event == ffi::WM_LBUTTONDBLCLK && !app.is_null() {
            open_settings(app);
        }
        return 0;
    }
    if !app.is_null() && msg == (*app).taskbar_created_msg {
        if let Some(tray) = (*app).tray.as_mut() {
            tray.re_add();
        }
        return 0;
    }
    ffi::DefWindowProcW(hwnd, msg, _wparam, lparam)
}

unsafe extern "system" fn settings_wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if msg == ffi::WM_CREATE {
        let create = &*(lparam as *const ffi::CREATESTRUCTW);
        ffi::SetWindowLongPtrW(hwnd, ffi::GWLP_USERDATA, create.lpCreateParams as isize);
        return 0;
    }
    let app = app_of(hwnd);
    match msg {
        ffi::WM_DPICHANGED => {
            if !app.is_null() {
                (*app).settings_dpi_changed(lparam);
            }
            0
        }
        ffi::WM_HSCROLL => {
            if !app.is_null() {
                (*app).settings_scrolled(lparam as HWND);
            }
            0
        }
        ffi::WM_COMMAND => {
            if !app.is_null() && lparam != 0 {
                (*app).settings_command((wparam & 0xFFFF) as u16 as i32);
            }
            0
        }
        ffi::WM_CLOSE => {
            if !app.is_null() {
                (*app).close_settings();
            }
            0
        }
        _ => ffi::DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

// ---------------------------------------------------------------- helpers

unsafe fn register_classes(hinstance: HINSTANCE, icon: HICON) -> Result<(), String> {
    let arrow = ffi::LoadCursorW(null_mut(), ffi::IDC_ARROW);
    let face = ffi::GetSysColorBrush(ffi::COLOR_BTNFACE);
    let names = [wide(OVERLAY_CLASS), wide(TRAY_CLASS), wide(settings_ui::CLASS_NAME)];

    let class = |procedure: ffi::WNDPROC, style: u32, cursor: HCURSOR, background: HBRUSH, name: &Vec<u16>| ffi::WNDCLASSEXW {
        cbSize: size_of::<ffi::WNDCLASSEXW>() as u32,
        style,
        lpfnWndProc: procedure,
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: hinstance,
        hIcon: icon,
        hCursor: cursor,
        hbrBackground: background,
        lpszMenuName: null(),
        lpszClassName: name.as_ptr(),
        hIconSm: null_mut(),
    };
    let registered = [
        ("overlay", ffi::RegisterClassExW(&class(Some(overlay_wndproc), 0, null_mut(), null_mut(), &names[0]))),
        ("tray", ffi::RegisterClassExW(&class(Some(tray_wndproc), ffi::CS_DBLCLKS, null_mut(), null_mut(), &names[1]))),
        ("settings", ffi::RegisterClassExW(&class(Some(settings_wndproc), 0, arrow, face, &names[2]))),
    ];
    for (name, atom) in registered {
        if atom == 0 {
            return Err(format!("RegisterClassExW failed for the {name} window (error {})", ffi::GetLastError()));
        }
    }
    Ok(())
}

fn create_window(
    hinstance: HINSTANCE,
    class: &str,
    title: &str,
    style: u32,
    ex_style: u32,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    parameter: *const c_void,
) -> Result<HWND, String> {
    let (class_w, title_w) = (wide(class), wide(title));
    let hwnd = unsafe {
        ffi::CreateWindowExW(ex_style, class_w.as_ptr(), title_w.as_ptr(), style, x, y, width, height, null_mut(), null_mut(), hinstance, parameter)
    };
    if hwnd.is_null() {
        Err(format!("CreateWindowExW failed for the {class} window (error {})", unsafe { ffi::GetLastError() }))
    } else {
        Ok(hwnd)
    }
}

fn virtual_screen() -> ((i32, i32), (i32, i32)) {
    let (x, y, width, height) = ffi::virtual_screen();
    ((x, y), (width, height))
}

/// A seed that differs between runs.
fn fresh_seed() -> u64 {
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(1);
    nanos ^ ((std::process::id() as u64) << 32)
}

fn settings_path() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .or_else(|| std::env::current_exe().ok().and_then(|exe| exe.parent().map(PathBuf::from)))
        .unwrap_or_else(std::env::temp_dir);
    base.join("WinSnowRoll").join("settings.txt")
}

fn report(message: &str) {
    unsafe { ffi::MessageBoxW(null_mut(), wide(message).as_ptr(), wide("WinSnowRoll").as_ptr(), ffi::MB_OK | ffi::MB_ICONERROR) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packed_points_decode_signed_coordinates() {
        let encode = |x: i16, y: i16| ((y as u16 as isize) << 16) | (x as u16 as isize);
        assert_eq!(packed_point(encode(10, 20)), (10, 20));
        assert_eq!(packed_point(encode(-5, -300)), (-5, -300));
    }

    #[test]
    fn settings_live_next_to_each_other_in_local_app_data() {
        let path = settings_path();
        assert!(path.ends_with(r"WinSnowRoll\settings.txt"), "{}", path.display());
    }
}
