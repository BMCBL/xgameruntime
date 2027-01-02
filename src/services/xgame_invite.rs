// SPDX-License-Identifier: GPL-3.0-only
//! IXGameInviteImpl / IXGameInviteImpl2: invitation event subscription.

use core::ffi::{c_char, c_void};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;

use crate::abi::{
    E_NOINTERFACE, E_POINTER, Guid, HResult, IID_IUNKNOWN, S_OK, XTaskQueueRegistrationToken,
};

type InviteCallback = unsafe extern "system" fn(*mut c_void, *const c_char);

const IID_IXGAME_INVITE_IMPL: Guid = Guid::new(
    0x0651_aae2,
    0x4012,
    0x4077,
    [0xbf, 0x84, 0x8b, 0x90, 0x97, 0x09, 0x0e, 0x2c],
);
const IID_IXGAME_INVITE_IMPL2: Guid = Guid::new(
    0x014d_1cc3,
    0xbcfe,
    0x41ff,
    [0xb2, 0xf0, 0xe1, 0xef, 0x07, 0x15, 0x58, 0x28],
);

static VTABLE: OnceLock<InviteVtable> = OnceLock::new();
static OBJECT: OnceLock<InviteObject> = OnceLock::new();
static TOKEN: AtomicU64 = AtomicU64::new(1);

#[repr(C)]
struct InviteVtable {
    slots: [usize; 8],
}

#[repr(C)]
struct InviteObject {
    vtable: *const InviteVtable,
}

unsafe impl Send for InviteObject {}
unsafe impl Sync for InviteObject {}

fn object() -> *mut c_void {
    let object = OBJECT.get_or_init(|| InviteObject {
        vtable: VTABLE.get_or_init(|| InviteVtable {
            slots: [
                object_query_interface as *const () as usize,
                add_ref as *const () as usize,
                release as *const () as usize,
                register_for_event as *const () as usize,
                unregister_for_event as *const () as usize,
                register_for_pending_event as *const () as usize,
                unregister_for_pending_event as *const () as usize,
                accept_pending_invite as *const () as usize,
            ],
        }),
    });
    (object as *const InviteObject).cast_mut().cast()
}

pub unsafe fn query_interface(iid: *const Guid, out: *mut *mut c_void) -> HResult {
    if iid.is_null() || out.is_null() {
        return E_POINTER;
    }
    let iid = unsafe { &*iid };
    if *iid == IID_IUNKNOWN
        || *iid == IID_IXGAME_INVITE_IMPL
        || *iid == IID_IXGAME_INVITE_IMPL2
    {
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
    unsafe { crate::services::xgame_invite::query_interface(iid, out) }
}

unsafe extern "system" fn add_ref(_this: *mut c_void) -> u32 {
    2
}

unsafe extern "system" fn release(_this: *mut c_void) -> u32 {
    1
}

unsafe extern "system" fn register_for_event(
    _this: *mut c_void,
    _queue: *mut c_void,
    _context: *mut c_void,
    _callback: Option<InviteCallback>,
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

unsafe extern "system" fn unregister_for_event(
    _this: *mut c_void,
    _token: XTaskQueueRegistrationToken,
    _wait: u8,
) -> u8 {
    1
}

unsafe extern "system" fn register_for_pending_event(
    this: *mut c_void,
    queue: *mut c_void,
    context: *mut c_void,
    callback: Option<InviteCallback>,
    token: *mut XTaskQueueRegistrationToken,
) -> HResult {
    unsafe { register_for_event(this, queue, context, callback, token) }
}

unsafe extern "system" fn unregister_for_pending_event(
    _this: *mut c_void,
    _token: XTaskQueueRegistrationToken,
    _wait: u8,
) -> u8 {
    1
}

unsafe extern "system" fn accept_pending_invite(_this: *mut c_void, _invite_uri: *const c_char) -> HResult {
    S_OK
}
