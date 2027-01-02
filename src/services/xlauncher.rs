// SPDX-License-Identifier: GPL-3.0-only
//! IXLauncherImpl: browser/URI launch and display-timeout deferrals.

use core::ffi::c_void;
use std::sync::OnceLock;

use crate::abi::{E_FAIL, E_INVALIDARG, E_NOINTERFACE, E_POINTER, Guid, HResult, IID_IUNKNOWN, S_OK};

const IID_IXLAUNCHER_IMPL: Guid = Guid::new(
    0x1b33_9674,
    0x328d,
    0x4283,
    [0xa2, 0x00, 0x31, 0x71, 0xf1, 0x8d, 0x36, 0x39],
);

static DEFERRAL_TOKEN: u8 = 1;
static VTABLE: OnceLock<LauncherVtable> = OnceLock::new();
static OBJECT: OnceLock<LauncherObject> = OnceLock::new();

#[repr(C)]
struct LauncherVtable {
    slots: [usize; 6],
}

#[repr(C)]
struct LauncherObject {
    vtable: *const LauncherVtable,
}

unsafe impl Send for LauncherObject {}
unsafe impl Sync for LauncherObject {}

fn object() -> *mut c_void {
    let object = OBJECT.get_or_init(|| LauncherObject {
        vtable: VTABLE.get_or_init(|| LauncherVtable {
            slots: [
                object_query_interface as *const () as usize,
                add_ref as *const () as usize,
                release as *const () as usize,
                launch_uri as *const () as usize,
                acquire_timeout_deferral as *const () as usize,
                close_timeout_deferral as *const () as usize,
            ],
        }),
    });
    (object as *const LauncherObject).cast_mut().cast()
}

pub unsafe fn query_interface(iid: *const Guid, out: *mut *mut c_void) -> HResult {
    if iid.is_null() || out.is_null() {
        return E_POINTER;
    }
    let iid = unsafe { &*iid };
    if *iid == IID_IUNKNOWN || *iid == IID_IXLAUNCHER_IMPL {
        unsafe { out.write(object()) };
        S_OK
    } else {
        unsafe { out.write(core::ptr::null_mut()) };
        E_NOINTERFACE
    }
}

unsafe extern "system" fn object_query_interface(
    _this: *mut c_void,
    iid: *const Guid,
    out: *mut *mut c_void,
) -> HResult {
    unsafe { crate::services::xlauncher::query_interface(iid, out) }
}

unsafe extern "system" fn add_ref(_this: *mut c_void) -> u32 {
    2
}

unsafe extern "system" fn release(_this: *mut c_void) -> u32 {
    1
}

#[cfg(windows)]
fn launch_in_shell(uri: String) {
    use core::ffi::c_void;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn LoadLibraryW(name: *const u16) -> *mut c_void;
        fn GetProcAddress(module: *mut c_void, name: *const u8) -> *mut c_void;
    }
    type ShellExecuteWFn = unsafe extern "system" fn(
        *mut c_void,
        *const u16,
        *const u16,
        *const u16,
        *const u16,
        i32,
    ) -> isize;

    let wide = |value: &str| -> Vec<u16> {
        value.encode_utf16().chain(core::iter::once(0)).collect()
    };
    let module_name = wide("shell32.dll");
    let module = unsafe { LoadLibraryW(module_name.as_ptr()) };
    if module.is_null() {
        crate::log::warn("XLaunchUri could not load shell32.dll");
        return;
    }
    let symbol = unsafe { GetProcAddress(module, b"ShellExecuteW\0".as_ptr()) };
    if symbol.is_null() {
        crate::log::warn("XLaunchUri could not resolve ShellExecuteW");
        return;
    }
    let execute: ShellExecuteWFn = unsafe { core::mem::transmute(symbol) };
    let operation = wide("open");
    let target = wide(&uri);
    let result = unsafe {
        execute(
            core::ptr::null_mut(),
            operation.as_ptr(),
            target.as_ptr(),
            core::ptr::null(),
            core::ptr::null(),
            1,
        )
    };
    if result <= 32 {
        crate::log::warn(&format!(
            "XLaunchUri ShellExecuteW failed | result={result}"
        ));
    }
}

#[cfg(not(windows))]
fn launch_in_shell(_uri: String) {}

unsafe extern "system" fn launch_uri(
    _this: *mut c_void,
    _user: *mut c_void,
    uri: *const core::ffi::c_char,
) -> HResult {
    if uri.is_null() {
        return E_POINTER;
    }
    let value = unsafe { core::ffi::CStr::from_ptr(uri) }
        .to_string_lossy()
        .into_owned();
    if value.trim().is_empty() {
        return E_INVALIDARG;
    }
    // Shell launch can block while Wine waits for xdg-open; keep the game
    // thread responsive by dispatching it off-thread.
    match std::thread::Builder::new()
        .name("xgameruntime-launch".to_string())
        .spawn(move || launch_in_shell(value))
    {
        Ok(_) => S_OK,
        Err(_) => E_FAIL,
    }
}

unsafe extern "system" fn acquire_timeout_deferral(
    _this: *mut c_void,
    handle: *mut *mut c_void,
) -> HResult {
    if handle.is_null() {
        return E_POINTER;
    }
    unsafe { handle.write((&DEFERRAL_TOKEN as *const u8).cast_mut().cast()) };
    S_OK
}

unsafe extern "system" fn close_timeout_deferral(_this: *mut c_void, _handle: *mut c_void) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timeout_deferral_round_trips() {
        let mut out: *mut c_void = core::ptr::null_mut();
        assert_eq!(unsafe { query_interface(&IID_IXLAUNCHER_IMPL, &mut out) }, S_OK);
        let mut handle: *mut c_void = core::ptr::null_mut();
        assert_eq!(unsafe { acquire_timeout_deferral(out, &mut handle) }, S_OK);
        assert!(!handle.is_null());
        unsafe { close_timeout_deferral(out, handle) };
        assert_eq!(unsafe { acquire_timeout_deferral(out, core::ptr::null_mut()) }, E_POINTER);
    }
}
