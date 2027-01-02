// SPDX-License-Identifier: GPL-3.0-only
//! IXGameProtocolImpl: protocol activation event subscription.

use core::ffi::{c_char, c_void};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;

use crate::abi::{
    E_NOINTERFACE, E_POINTER, Guid, HResult, IID_IUNKNOWN, S_OK, XTaskQueueRegistrationToken,
};

type ProtocolCallback = unsafe extern "system" fn(*mut c_void, *const c_char);

const IID_IXGAME_PROTOCOL_IMPL: Guid = Guid::new(
    0x026b_010c,
    0x06c3,
    0x4cdd,
    [0xbb, 0xcb, 0x43, 0xf2, 0x29, 0xdb, 0x1c, 0xff],
);

static VTABLE: OnceLock<ProtocolVtable> = OnceLock::new();
static OBJECT: OnceLock<ProtocolObject> = OnceLock::new();
static TOKEN: AtomicU64 = AtomicU64::new(1);

#[repr(C)]
struct ProtocolVtable {
    slots: [usize; 5],
}

#[repr(C)]
struct ProtocolObject {
    vtable: *const ProtocolVtable,
}

unsafe impl Send for ProtocolObject {}
unsafe impl Sync for ProtocolObject {}

fn object() -> *mut c_void {
    let object = OBJECT.get_or_init(|| ProtocolObject {
        vtable: VTABLE.get_or_init(|| ProtocolVtable {
            slots: [
                object_query_interface as *const () as usize,
                add_ref as *const () as usize,
                release as *const () as usize,
                register_for_activation as *const () as usize,
                unregister_for_activation as *const () as usize,
            ],
        }),
    });
    (object as *const ProtocolObject).cast_mut().cast()
}

pub unsafe fn query_interface(iid: *const Guid, out: *mut *mut c_void) -> HResult {
    if iid.is_null() || out.is_null() {
        return E_POINTER;
    }
    let iid = unsafe { &*iid };
    if *iid == IID_IUNKNOWN || *iid == IID_IXGAME_PROTOCOL_IMPL {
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
    unsafe { crate::services::xgame_protocol::query_interface(iid, out) }
}

unsafe extern "system" fn add_ref(_this: *mut c_void) -> u32 {
    2
}

unsafe extern "system" fn release(_this: *mut c_void) -> u32 {
    1
}

unsafe extern "system" fn register_for_activation(
    _this: *mut c_void,
    _queue: *mut c_void,
    _context: *mut c_void,
    _callback: Option<ProtocolCallback>,
    token: *mut XTaskQueueRegistrationToken,
) -> HResult {
    if token.is_null() {
        return E_POINTER;
    }
    unsafe {
        token.write(XTaskQueueRegistrationToken {
            token: TOKEN.fetch_add(1, Ordering::Relaxed),
        })
    };
    S_OK
}

unsafe extern "system" fn unregister_for_activation(
    _this: *mut c_void,
    _token: XTaskQueueRegistrationToken,
    _wait: u8,
) -> u8 {
    1
}
