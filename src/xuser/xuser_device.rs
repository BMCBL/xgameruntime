// SPDX-License-Identifier: GPL-3.0-only
//! IXUserDeviceImpl / IXUserDeviceImpl2: device association and audio endpoints.

use core::ffi::c_void;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;

use crate::abi::{
    E_GAMEUSER_USER_NOT_FOUND, E_INVALIDARG, E_NOINTERFACE, E_POINTER, Guid, HResult,
    IID_IUNKNOWN, S_OK, XAsyncBlock, XTaskQueueRegistrationToken, XUserLocalId,
};

type AssociationCallback = unsafe extern "system" fn(*mut c_void, *const c_void);
type AudioEndpointCallback =
    unsafe extern "system" fn(*mut c_void, XUserLocalId, u32, *const u16);

const IID_IXUSER_DEVICE_IMPL: Guid = Guid::new(
    0x7d82_4997,
    0x10dc,
    0x45ab,
    [0x86, 0xb7, 0x27, 0x37, 0x76, 0x7c, 0x0b, 0xf1],
);
const IID_IXUSER_DEVICE_IMPL2: Guid = Guid::new(
    0x0cc6_a956,
    0xe7e1,
    0x4fdf,
    [0x93, 0x41, 0x9d, 0x5d, 0xa6, 0x49, 0xeb, 0xc8],
);

static VTABLE: OnceLock<DeviceVtable> = OnceLock::new();
static OBJECT: OnceLock<DeviceObject> = OnceLock::new();
static TOKEN: AtomicU64 = AtomicU64::new(1);

#[repr(C)]
struct DeviceVtable {
    slots: [usize; 11],
}

#[repr(C)]
struct DeviceObject {
    vtable: *const DeviceVtable,
}

unsafe impl Send for DeviceObject {}
unsafe impl Sync for DeviceObject {}

fn object() -> *mut c_void {
    let object = OBJECT.get_or_init(|| DeviceObject {
        vtable: VTABLE.get_or_init(|| DeviceVtable {
            slots: [
                object_query_interface as *const () as usize,
                add_ref as *const () as usize,
                release as *const () as usize,
                find_for_device as *const () as usize,
                register_for_device_association_changed as *const () as usize,
                unregister_for_device_association_changed as *const () as usize,
                get_default_audio_endpoint_utf16 as *const () as usize,
                register_for_default_audio_endpoint_changed as *const () as usize,
                unregister_for_default_audio_endpoint_changed as *const () as usize,
                find_controller_for_user_with_ui_async as *const () as usize,
                find_controller_for_user_with_ui_result as *const () as usize,
            ],
        }),
    });
    (object as *const DeviceObject).cast_mut().cast()
}

pub unsafe fn query_interface(iid: *const Guid, out: *mut *mut c_void) -> HResult {
    if iid.is_null() || out.is_null() {
        return E_POINTER;
    }
    let iid = unsafe { &*iid };
    if *iid == IID_IUNKNOWN
        || *iid == IID_IXUSER_DEVICE_IMPL
        || *iid == IID_IXUSER_DEVICE_IMPL2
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
    unsafe { crate::xuser::xuser_device::query_interface(iid, out) }
}

unsafe extern "system" fn add_ref(_this: *mut c_void) -> u32 {
    2
}

unsafe extern "system" fn release(_this: *mut c_void) -> u32 {
    1
}

unsafe extern "system" fn find_for_device(
    _this: *mut c_void,
    device_id: *const c_void,
    handle: *mut *mut c_void,
) -> HResult {
    if device_id.is_null() || handle.is_null() {
        return E_INVALIDARG;
    }
    // The Wine runtime has no system-managed controller/device-to-user
    // association, matching WineGDK/xodus behaviour: report no user rather
    // than handing out a synthetic device-bound handle.
    unsafe { handle.write(core::ptr::null_mut()) };
    E_GAMEUSER_USER_NOT_FOUND
}

unsafe extern "system" fn register_for_device_association_changed(
    _this: *mut c_void,
    _queue: *mut c_void,
    _context: *mut c_void,
    _callback: Option<AssociationCallback>,
    token: *mut XTaskQueueRegistrationToken,
) -> HResult {
    register_token(token)
}

unsafe extern "system" fn unregister_for_device_association_changed(
    _this: *mut c_void,
    _token: XTaskQueueRegistrationToken,
    _wait: u8,
) -> u8 {
    1
}

unsafe extern "system" fn get_default_audio_endpoint_utf16(
    _this: *mut c_void,
    _user: XUserLocalId,
    _kind: u32,
    count: usize,
    endpoint_id: *mut u16,
    used: *mut usize,
) -> HResult {
    if endpoint_id.is_null() && count != 0 {
        return E_POINTER;
    }
    if !used.is_null() {
        unsafe { used.write(1) };
    }
    if count == 0 {
        return E_INVALIDARG;
    }
    unsafe { endpoint_id.write(0) };
    S_OK
}

unsafe extern "system" fn register_for_default_audio_endpoint_changed(
    _this: *mut c_void,
    _queue: *mut c_void,
    _context: *mut c_void,
    _callback: Option<AudioEndpointCallback>,
    token: *mut XTaskQueueRegistrationToken,
) -> HResult {
    register_token(token)
}

unsafe extern "system" fn unregister_for_default_audio_endpoint_changed(
    _this: *mut c_void,
    _token: XTaskQueueRegistrationToken,
    _wait: u8,
) -> u8 {
    1
}

unsafe extern "system" fn find_controller_for_user_with_ui_async(
    _this: *mut c_void,
    _user: *mut c_void,
    async_block: *mut XAsyncBlock,
) -> HResult {
    if async_block.is_null() { return E_POINTER; }
    let _ = _user;
    unsafe { crate::xasync::begin_generic(async_block) }
}

unsafe extern "system" fn find_controller_for_user_with_ui_result(
    _this: *mut c_void,
    async_block: *mut XAsyncBlock,
    device_id: *mut c_void,
) -> HResult {
    if device_id.is_null() {
        return E_POINTER;
    }
    let status = unsafe { crate::xasync::finish_generic(async_block) };
    if status < 0 {
        return status;
    }
    unsafe { core::ptr::write_bytes(device_id.cast::<u8>(), 0, 32) };
    S_OK
}

fn register_token(token: *mut XTaskQueueRegistrationToken) -> HResult {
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
