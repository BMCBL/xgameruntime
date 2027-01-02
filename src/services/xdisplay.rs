// SPDX-License-Identifier: GPL-3.0-only
//! IXDisplayImpl: display capability queries.

use core::ffi::c_void;
use std::sync::OnceLock;

use crate::abi::{E_NOINTERFACE, E_POINTER, Guid, HResult, IID_IUNKNOWN, S_OK};

const IID_IXDISPLAY_IMPL: Guid = Guid::new(
    0x35f0_7670,
    0x706e,
    0x4bfb,
    [0x94, 0x76, 0x09, 0x07, 0x98, 0xc5, 0xeb, 0xf3],
);

#[repr(C)]
struct DisplayHdrModeInfo {
    min_tone_map_luminance: f32,
    max_tone_map_luminance: f32,
    max_full_frame_tone_map_luminance: f32,
}

static VTABLE: OnceLock<DisplayVtable> = OnceLock::new();
static OBJECT: OnceLock<DisplayObject> = OnceLock::new();

#[repr(C)]
struct DisplayVtable {
    slots: [usize; 5],
}

#[repr(C)]
struct DisplayObject {
    vtable: *const DisplayVtable,
}

unsafe impl Send for DisplayObject {}
unsafe impl Sync for DisplayObject {}

fn object() -> *mut c_void {
    let object = OBJECT.get_or_init(|| DisplayObject {
        vtable: VTABLE.get_or_init(|| DisplayVtable {
            slots: [
                object_query_interface as *const () as usize,
                add_ref as *const () as usize,
                release as *const () as usize,
                padding as *const () as usize,
                try_enable_hdr_mode as *const () as usize,
            ],
        }),
    });
    (object as *const DisplayObject).cast_mut().cast()
}

pub unsafe fn query_interface(iid: *const Guid, out: *mut *mut c_void) -> HResult {
    if iid.is_null() || out.is_null() {
        return E_POINTER;
    }
    let iid = unsafe { &*iid };
    if *iid == IID_IUNKNOWN || *iid == IID_IXDISPLAY_IMPL {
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
    unsafe { crate::services::xdisplay::query_interface(iid, out) }
}

unsafe extern "system" fn add_ref(_this: *mut c_void) -> u32 {
    2
}

unsafe extern "system" fn release(_this: *mut c_void) -> u32 {
    1
}

unsafe extern "system" fn padding(_this: *mut c_void) -> HResult {
    crate::abi::E_NOTIMPL
}

unsafe extern "system" fn try_enable_hdr_mode(
    _this: *mut c_void,
    _preference: u32,
    info: *mut DisplayHdrModeInfo,
) -> u32 {
    if !info.is_null() {
        unsafe {
            info.write(DisplayHdrModeInfo {
                min_tone_map_luminance: 0.0,
                max_tone_map_luminance: 0.0,
                max_full_frame_tone_map_luminance: 0.0,
            });
        }
    }
    // XDisplayHdrModeResult::Disabled
    2
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_hdr_disabled() {
        let mut out: *mut c_void = core::ptr::null_mut();
        assert_eq!(unsafe { query_interface(&IID_IXDISPLAY_IMPL, &mut out) }, S_OK);
        let mut info = DisplayHdrModeInfo {
            min_tone_map_luminance: 1.0,
            max_tone_map_luminance: 1.0,
            max_full_frame_tone_map_luminance: 1.0,
        };
        assert_eq!(unsafe { try_enable_hdr_mode(out, 0, &mut info) }, 2);
        assert_eq!(info.max_tone_map_luminance, 0.0);
    }
}
