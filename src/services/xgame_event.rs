// SPDX-License-Identifier: GPL-3.0-only
//! IXGameEventImpl: title telemetry event submission.

use core::ffi::{c_char, c_void};
use std::sync::OnceLock;

use crate::abi::{E_NOINTERFACE, E_POINTER, Guid, HResult, IID_IUNKNOWN, S_OK};

const IID_IXGAME_EVENT_IMPL: Guid = Guid::new(
    0xbbfb_dcc7,
    0xbfe7,
    0x409b,
    [0xa5, 0xca, 0xed, 0xf0, 0x54, 0x96, 0x0b, 0x4d],
);

static VTABLE: OnceLock<GameEventVtable> = OnceLock::new();
static OBJECT: OnceLock<GameEventObject> = OnceLock::new();

#[repr(C)]
struct GameEventVtable {
    slots: [usize; 4],
}

#[repr(C)]
struct GameEventObject {
    vtable: *const GameEventVtable,
}

unsafe impl Send for GameEventObject {}
unsafe impl Sync for GameEventObject {}

fn object() -> *mut c_void {
    let object = OBJECT.get_or_init(|| GameEventObject {
        vtable: VTABLE.get_or_init(|| GameEventVtable {
            slots: [
                object_query_interface as *const () as usize,
                add_ref as *const () as usize,
                release as *const () as usize,
                write as *const () as usize,
            ],
        }),
    });
    (object as *const GameEventObject).cast_mut().cast()
}

pub unsafe fn query_interface(iid: *const Guid, out: *mut *mut c_void) -> HResult {
    if iid.is_null() || out.is_null() {
        return E_POINTER;
    }
    let iid = unsafe { &*iid };
    if *iid == IID_IUNKNOWN || *iid == IID_IXGAME_EVENT_IMPL {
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
    unsafe { crate::services::xgame_event::query_interface(iid, out) }
}

unsafe extern "system" fn add_ref(_this: *mut c_void) -> u32 {
    2
}

unsafe extern "system" fn release(_this: *mut c_void) -> u32 {
    1
}

unsafe extern "system" fn write(
    _this: *mut c_void,
    _user: *mut c_void,
    _service_config_id: *const c_char,
    _play_session_id: *const c_char,
    event_name: *const c_char,
    _dimensions_json: *const c_char,
    _measurements_json: *const c_char,
) -> HResult {
    if event_name.is_null() {
        return E_POINTER;
    }
    // Telemetry upload is intentionally disabled under Wine/Proton; the game
    // treats accepted events as best-effort fire-and-forget.
    S_OK
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::CString;

    #[test]
    fn accepts_interface_and_validates_event_name() {
        let mut out = core::ptr::null_mut();
        assert_eq!(
            unsafe { query_interface(&IID_IXGAME_EVENT_IMPL, &mut out) },
            S_OK
        );
        assert!(!out.is_null());
        assert_eq!(unsafe { write(out, out, core::ptr::null(), core::ptr::null(), core::ptr::null(), core::ptr::null(), core::ptr::null()) }, E_POINTER);
        let name = CString::new("test.event").unwrap();
        assert_eq!(
            unsafe {
                write(
                    out,
                    out,
                    core::ptr::null(),
                    core::ptr::null(),
                    name.as_ptr(),
                    core::ptr::null(),
                    core::ptr::null(),
                )
            },
            S_OK
        );
    }
}
