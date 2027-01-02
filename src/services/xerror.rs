// SPDX-License-Identifier: GPL-3.0-only
//! IXErrorImpl: runtime error callback and option configuration.

use core::ffi::{c_char, c_void};
use std::sync::{LazyLock, Mutex, OnceLock};

use crate::abi::{
    E_NOINTERFACE, E_NOTIMPL, E_POINTER, Guid, HResult, IID_IUNKNOWN, S_OK,
};

#[derive(Clone, Copy)]
struct ErrorCallback {
    callback: Option<unsafe extern "system" fn(HResult, *const c_char, *mut c_void)>,
    context: *mut c_void,
}

unsafe impl Send for ErrorCallback {}

struct ErrorState {
    callback: Option<ErrorCallback>,
    debugger_present_options: u32,
    debugger_not_present_options: u32,
}

impl Default for ErrorState {
    fn default() -> Self {
        Self {
            callback: None,
            debugger_present_options: 1,
            debugger_not_present_options: 1,
        }
    }
}

static STATE: LazyLock<Mutex<ErrorState>> = LazyLock::new(|| Mutex::new(ErrorState::default()));
static VTABLE: OnceLock<ErrorVtable> = OnceLock::new();
static OBJECT: OnceLock<ErrorObject> = OnceLock::new();

const IID_IXERROR_IMPL: Guid = Guid::new(
    0x8ca4_67f7,
    0x22e8,
    0x4096,
    [0x84, 0x56, 0xbb, 0x8a, 0xa1, 0x3f, 0x79, 0xd8],
);

#[repr(C)]
struct ErrorVtable {
    slots: [usize; 6],
}

#[repr(C)]
struct ErrorObject {
    vtable: *const ErrorVtable,
}

unsafe impl Send for ErrorObject {}
unsafe impl Sync for ErrorObject {}

fn object() -> *mut c_void {
    let object = OBJECT.get_or_init(|| ErrorObject {
        vtable: VTABLE.get_or_init(|| ErrorVtable {
            slots: [
                object_query_interface as *const () as usize,
                add_ref as *const () as usize,
                release as *const () as usize,
                padding as *const () as usize,
                set_callback as *const () as usize,
                set_options as *const () as usize,
            ],
        }),
    });
    (object as *const ErrorObject).cast_mut().cast()
}

pub unsafe fn query_interface(iid: *const Guid, out: *mut *mut c_void) -> HResult {
    if iid.is_null() || out.is_null() {
        return E_POINTER;
    }
    let iid = unsafe { &*iid };
    if *iid == IID_IUNKNOWN || *iid == IID_IXERROR_IMPL {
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
    unsafe { crate::services::xerror::query_interface(iid, out) }
}

unsafe extern "system" fn add_ref(_this: *mut c_void) -> u32 {
    2
}

unsafe extern "system" fn release(_this: *mut c_void) -> u32 {
    1
}

unsafe extern "system" fn padding(_this: *mut c_void) -> HResult {
    E_NOTIMPL
}

unsafe extern "system" fn set_callback(
    _this: *mut c_void,
    callback: Option<unsafe extern "system" fn(HResult, *const c_char, *mut c_void)>,
    context: *mut c_void,
) {
    STATE
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .callback = callback.map(|callback| ErrorCallback { callback: Some(callback), context });
}

unsafe extern "system" fn set_options(
    _this: *mut c_void,
    debugger_present_options: u32,
    debugger_not_present_options: u32,
) {
    let mut state = STATE.lock().unwrap_or_else(|error| error.into_inner());
    state.debugger_present_options = debugger_present_options;
    state.debugger_not_present_options = debugger_not_present_options;
}

/// Reports a runtime error to the registered GDK error callback, if any.
pub fn report(status: HResult, message: *const c_char) {
    let callback = STATE
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .callback;
    if let Some(ErrorCallback {
        callback: Some(callback),
        context,
    }) = callback
    {
        unsafe { callback(status, message, context) };
    }
}
