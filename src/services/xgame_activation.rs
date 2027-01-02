// SPDX-License-Identifier: GPL-3.0-only
//! IXGameActivationImpl: activation event subscription and pending invites.

use core::ffi::{c_char, c_void};
use std::collections::HashMap;
use std::ffi::CStr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex, OnceLock};

use crate::abi::{
    E_INVALIDARG, E_NOINTERFACE, E_POINTER, Guid, HResult, IID_IUNKNOWN, S_OK,
    XTaskQueueRegistrationToken,
};

type ActivationCallback = unsafe extern "system" fn(*mut c_void, *const c_void);

const IID_IXGAME_ACTIVATION_IMPL: Guid = Guid::new(
    0x2e4f_76fe,
    0x0fc7,
    0x461e,
    [0xab, 0x4d, 0xa4, 0x49, 0x94, 0x34, 0xc3, 0xcf],
);

static VTABLE: OnceLock<ActivationVtable> = OnceLock::new();
static OBJECT: OnceLock<ActivationObject> = OnceLock::new();
static TOKEN: AtomicU64 = AtomicU64::new(1);

#[allow(dead_code)]
struct ActivationRegistration {
    context: usize,
    callback: ActivationCallback,
}

static REGISTRATIONS: LazyLock<Mutex<HashMap<u64, ActivationRegistration>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

#[repr(C)]
struct ActivationVtable {
    slots: [usize; 6],
}

#[repr(C)]
struct ActivationObject {
    vtable: *const ActivationVtable,
}

unsafe impl Send for ActivationObject {}
unsafe impl Sync for ActivationObject {}

fn object() -> *mut c_void {
    let object = OBJECT.get_or_init(|| ActivationObject {
        vtable: VTABLE.get_or_init(|| ActivationVtable {
            slots: [
                object_query_interface as *const () as usize,
                add_ref as *const () as usize,
                release as *const () as usize,
                register_for_event as *const () as usize,
                unregister_for_event as *const () as usize,
                accept_pending_invite as *const () as usize,
            ],
        }),
    });
    (object as *const ActivationObject).cast_mut().cast()
}

pub unsafe fn query_interface(iid: *const Guid, out: *mut *mut c_void) -> HResult {
    if iid.is_null() || out.is_null() {
        return E_POINTER;
    }
    let iid = unsafe { &*iid };
    if *iid == IID_IUNKNOWN || *iid == IID_IXGAME_ACTIVATION_IMPL {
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
    unsafe { crate::services::xgame_activation::query_interface(iid, out) }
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
    context: *mut c_void,
    callback: Option<ActivationCallback>,
    token: *mut XTaskQueueRegistrationToken,
) -> HResult {
    if token.is_null() || callback.is_none() {
        return E_POINTER;
    }
    let token_value = TOKEN.fetch_add(1, Ordering::Relaxed);
    REGISTRATIONS
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .insert(
            token_value,
            ActivationRegistration {
                context: context as usize,
                callback: callback.expect("callback validated above"),
            },
        );
    unsafe {
        token.write(XTaskQueueRegistrationToken { token: token_value });
    }
    S_OK
}

unsafe extern "system" fn unregister_for_event(
    _this: *mut c_void,
    token: XTaskQueueRegistrationToken,
    _wait: u8,
) -> u8 {
    if token.token != 0 {
        REGISTRATIONS
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .remove(&token.token);
    }
    1
}

unsafe extern "system" fn accept_pending_invite(
    _this: *mut c_void,
    invite_uri: *const c_char,
) -> HResult {
    if invite_uri.is_null() {
        return E_POINTER;
    }
    let uri = unsafe { CStr::from_ptr(invite_uri) };
    if uri.to_bytes().is_empty() {
        return E_INVALIDARG;
    }
    // No platform activation service is available under Wine/Proton; the
    // invitation is already handled by the title's own invite pipeline.
    S_OK
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::CString;

    #[test]
    fn registers_and_unregisters_activation_events() {
        let mut out: *mut c_void = core::ptr::null_mut();
        assert_eq!(unsafe { query_interface(&IID_IXGAME_ACTIVATION_IMPL, &mut out) }, S_OK);
        assert!(!out.is_null());

        unsafe extern "system" fn callback(_context: *mut c_void, _info: *const c_void) {}
        let mut token = XTaskQueueRegistrationToken::default();
        assert_eq!(
            unsafe {
                register_for_event(
                    out,
                    core::ptr::null_mut(),
                    7 as *mut c_void,
                    Some(callback),
                    &mut token,
                )
            },
            S_OK
        );
        assert!(token.token != 0);
        assert_eq!(unsafe { unregister_for_event(out, token, 1) }, 1);
        assert_eq!(unsafe { unregister_for_event(out, token, 1) }, 1);
    }

    #[test]
    fn accepts_pending_invite_uri() {
        let mut out: *mut c_void = core::ptr::null_mut();
        assert_eq!(unsafe { query_interface(&IID_IXGAME_ACTIVATION_IMPL, &mut out) }, S_OK);
        let uri = CString::new("minecraft://invite/example").unwrap();
        assert_eq!(unsafe { accept_pending_invite(out, uri.as_ptr()) }, S_OK);
        assert_eq!(unsafe { accept_pending_invite(out, core::ptr::null()) }, E_POINTER);
    }

    #[test]
    fn rejects_unknown_interface() {
        let iid = Guid::new(1, 2, 3, [4; 8]);
        let mut out = 1usize as *mut c_void;
        assert_eq!(unsafe { query_interface(&iid, &mut out) }, E_NOINTERFACE);
        assert!(out.is_null());
    }
}
