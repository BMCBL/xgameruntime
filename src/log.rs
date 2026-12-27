// SPDX-License-Identifier: GPL-3.0-only
//! Minimal, credential-free diagnostic logging for the runtime DLL.

pub fn info(message: &str) {
    log_line("info", message);
}

pub fn warn(message: &str) {
    log_line("warn", message);
}

fn log_line(level: &str, message: &str) {
    #[cfg(windows)]
    {
        let line = format!("[xgameruntime-rs] {level}: {message}\0");
        unsafe extern "system" {
            fn OutputDebugStringA(text: *const u8);
        }
        unsafe { OutputDebugStringA(line.as_ptr()) };
    }
    #[cfg(not(windows))]
    {
        let _ = (level, message);
    }
}




