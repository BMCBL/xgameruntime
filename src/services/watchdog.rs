// SPDX-License-Identifier: GPL-3.0-only
//! Shuts a hidden title down after its main window is closed.
//!
//! Wine/Proton GDK titles can keep their render loop and network session alive
//! after the X11/Wayland window is destroyed. Without this watchdog closing the
//! window leaves the process running (and the Xbox presence record online)
//! until the runner is killed externally.

#[cfg(windows)]
pub fn ensure_started() {
    use std::sync::atomic::{AtomicBool, Ordering};
    static STARTED: AtomicBool = AtomicBool::new(false);
    if STARTED.swap(true, Ordering::AcqRel) {
        return;
    }
    if let Err(error) = std::thread::Builder::new()
        .name("xgameruntime-window-watch".to_string())
        .spawn(watch_loop)
    {
        STARTED.store(false, Ordering::Release);
        crate::log::warn(&format!(
            "unable to start game window lifecycle watchdog | reason={error}"
        ));
    }
}

#[cfg(not(windows))]
pub fn ensure_started() {}

#[cfg(windows)]
fn watch_loop() {
    use core::ffi::c_void;
    use std::time::{Duration, Instant};
    use crate::log;

    const GW_OWNER: u32 = 4;

    #[repr(C)]
    #[derive(Default)]
    struct Rect {
        left: i32,
        top: i32,
        right: i32,
        bottom: i32,
    }

    type EnumWindowsProc = unsafe extern "system" fn(*mut c_void, isize) -> i32;

    #[link(name = "user32")]
    unsafe extern "system" {
        fn EnumWindows(callback: EnumWindowsProc, lparam: isize) -> i32;
        fn IsWindowVisible(window: *mut c_void) -> i32;
        fn GetWindow(window: *mut c_void, command: u32) -> *mut c_void;
        fn GetWindowThreadProcessId(window: *mut c_void, process_id: *mut u32) -> u32;
        fn GetWindowTextLengthW(window: *mut c_void) -> i32;
        fn GetWindowTextW(window: *mut c_void, buffer: *mut u16, length: i32) -> i32;
        fn GetWindowRect(window: *mut c_void, rect: *mut Rect) -> i32;
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentProcessId() -> u32;
        fn ExitProcess(exit_code: u32) -> !;
    }

    struct Search {
        process_id: u32,
        found: bool,
    }

    unsafe extern "system" fn inspect_window(window: *mut c_void, lparam: isize) -> i32 {
        let search = unsafe { &mut *(lparam as *mut Search) };
        let mut process_id = 0u32;
        unsafe { GetWindowThreadProcessId(window, &mut process_id) };
        if process_id != search.process_id {
            return 1;
        }
        if unsafe { IsWindowVisible(window) } == 0 {
            return 1;
        }
        if !unsafe { GetWindow(window, GW_OWNER) }.is_null() {
            return 1;
        }
        let length = unsafe { GetWindowTextLengthW(window) };
        if length <= 0 {
            return 1;
        }
        let capacity = (length as usize).saturating_add(1).min(256);
        let mut buffer = vec![0u16; capacity];
        let written = unsafe { GetWindowTextW(window, buffer.as_mut_ptr(), capacity as i32) };
        if written <= 0 {
            return 1;
        }
        let title = String::from_utf16_lossy(&buffer[..written as usize]).to_ascii_lowercase();
        if title.contains("default ime") || title.contains("msctfime") {
            return 1;
        }
        let mut rect = Rect::default();
        if unsafe { GetWindowRect(window, &mut rect) } != 0 {
            let width = rect.right.saturating_sub(rect.left);
            let height = rect.bottom.saturating_sub(rect.top);
            if width < 200 || height < 100 {
                return 1;
            }
        }
        search.found = true;
        0
    }

    fn has_main_window(process_id: u32) -> bool {
        let mut search = Search {
            process_id,
            found: false,
        };
        unsafe {
            EnumWindows(
                inspect_window,
                (&mut search as *mut Search).cast::<c_void>() as isize,
            );
        }
        search.found
    }

    let process_id = unsafe { GetCurrentProcessId() };
    let started_at = Instant::now();
    let mut ever_had_window = false;
    let mut missing_since: Option<Instant> = None;
    loop {
        std::thread::sleep(Duration::from_millis(500));
        if has_main_window(process_id) {
            ever_had_window = true;
            missing_since = None;
            continue;
        }
        if ever_had_window {
            let since = *missing_since.get_or_insert_with(Instant::now);
            if since.elapsed() >= Duration::from_millis(1_800) {
                log::info("game window closed; clearing Xbox presence and exiting");
                crate::session::lifecycle::mark_signed_out_for_process_exit();
                unsafe { ExitProcess(0) };
            }
        } else if started_at.elapsed() >= Duration::from_secs(180) {
            log::warn("game did not create a window within 180 seconds; exiting");
            crate::session::lifecycle::mark_signed_out_for_process_exit();
            unsafe { ExitProcess(0) };
        }
    }
}
