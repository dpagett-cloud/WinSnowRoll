//! A steady ~60 Hz frame clock for the overlay.
//!
//! USER timers (SetTimer) and `timeBeginPeriod` proved unreliable for a background process on
//! Windows 11: a 16 ms timer there fired only 40 times a second. A high-resolution waitable
//! timer (Windows 10 1803+) has no such limit. Its thread posts a message per tick, so the frame
//! itself runs on the UI thread.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

use crate::ffi;
use std::ptr::null;

/// Posted to the overlay once per frame.
pub const WM_FRAME: u32 = ffi::WM_APP + 1;

const ACTIVE_PERIOD: Duration = Duration::from_nanos(16_666_667);
const IDLE_PERIOD: Duration = Duration::from_millis(100);

pub struct FrameTimer {
    stop: Arc<AtomicBool>,
    idle: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl FrameTimer {
    pub fn start(hwnd: ffi::HWND) -> Result<FrameTimer, String> {
        let timer = unsafe {
            ffi::CreateWaitableTimerExW(
                null(),
                null(),
                ffi::CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
                ffi::TIMER_ALL_ACCESS,
            )
        };
        if timer.is_null() {
            return Err("CreateWaitableTimerExW failed".into());
        }

        let stop = Arc::new(AtomicBool::new(false));
        let idle = Arc::new(AtomicBool::new(false));
        let (stop_in_thread, idle_in_thread) = (stop.clone(), idle.clone());
        let clock = Clock { timer, overlay: hwnd };
        let thread = std::thread::Builder::new()
            .name("frame-clock".into())
            .spawn(move || run(clock, stop_in_thread, idle_in_thread))
            .map_err(|error| error.to_string())?;
        Ok(FrameTimer { stop, idle, thread: Some(thread) })
    }

    /// While idle the clock slows to 10 Hz; the overlay then has nothing to animate.
    pub fn set_idle(&self, idle: bool) {
        self.idle.store(idle, Ordering::Relaxed);
    }
}

impl Drop for FrameTimer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            // The thread wakes at least every idle period, so this takes at most that long.
            let _ = thread.join();
        }
    }
}

/// The handles the clock thread works with. Raw pointers are not `Send` by default; these are
/// only ever passed back to Win32 (to wait on, to post to, to notice the window is gone), never
/// dereferenced, so carrying them across is sound.
struct Clock {
    timer: ffi::HANDLE,
    overlay: ffi::HWND,
}
unsafe impl Send for Clock {}

fn run(clock: Clock, stop: Arc<AtomicBool>, idle: Arc<AtomicBool>) {
    let Clock { timer, overlay } = clock;
    unsafe {
        let mut frequency = 0i64;
        ffi::QueryPerformanceFrequency(&mut frequency);
        let ticks_per_second = (frequency as i128).max(1);
        let mut next: i128 = {
            let mut now = 0i64;
            ffi::QueryPerformanceCounter(&mut now);
            now as i128
        };

        while !stop.load(Ordering::Relaxed) {
            let period = if idle.load(Ordering::Relaxed) { IDLE_PERIOD } else { ACTIVE_PERIOD };
            let period_ticks = period.as_nanos() as i128 * ticks_per_second / 1_000_000_000;
            next += period_ticks;

            let mut now = 0i64;
            ffi::QueryPerformanceCounter(&mut now);
            // Never queue up a burst of frames after a stall: skip ahead instead.
            while next < now as i128 {
                next += period_ticks;
            }

            // Negative due time: relative to now, in 100 ns units.
            let due = -(next - now as i128);
            if ffi::SetWaitableTimer(timer, &(due as i64), 0, null(), null(), 0) == 0 {
                break;
            }
            if ffi::WaitForSingleObject(timer, ffi::INFINITE) != ffi::WAIT_OBJECT_0 {
                break;
            }
            if ffi::IsWindow(overlay) == 0 {
                break; // the overlay is gone
            }
            ffi::PostMessageW(overlay, WM_FRAME, 0, 0);
        }
        ffi::CloseHandle(timer);
    }
}
