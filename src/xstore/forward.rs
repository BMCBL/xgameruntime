// SPDX-License-Identifier: GPL-3.0-only
//! In-process XStore license forwarder registered by BLoader.
//!
//! XStore license queries leave the game process through the loader that
//! already validated the launcher's one-time handshake — the same loader
//! handoff pattern as XGameRuntimeSetHostSession. BLoader registers a
//! forwarder function right after handing over the host session; this module
//! stores that pointer and exposes the two exports the loader calls:
//!
//! - `XGameRuntimeSetLicenseForwarder` registers the "send a request up"
//!   function (once; a second registration is refused).
//! - `XGameRuntimeDeliverLicenseAnswer` delivers the launcher's answer for a
//!   previously submitted request id, from the loader's reader thread.
//!
//! Nothing here stores credentials: the forwarder receives request documents
//! the title itself produced, and answers are held only while a query is
//! pending. Without a registered forwarder every license query fails at once,
//! exactly like a store that cannot be reached.

use core::ffi::c_void;
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::abi::HResult;
use crate::log;

pub const S_OK: HResult = 0;

/// Sends one request document upstream. Returns S_OK once the loader accepted
/// the request; the answer arrives later through `deliver_answer`.
pub type LicenseForwarderFn =
    unsafe extern "system" fn(request_id: u64, payload: *const u8, payload_len: usize) -> HResult;

static FORWARDER: AtomicUsize = AtomicUsize::new(0);

/// Registers the loader's forwarder. Returns S_OK, or E_FAIL when a forwarder
/// is already installed (the loader registers exactly once per process).
pub unsafe fn set_forwarder(forwarder: Option<LicenseForwarderFn>) -> HResult {
    let address = match forwarder {
        Some(function) => function as usize,
        None => 0,
    };
    if address == 0 {
        return crate::abi::E_INVALIDARG;
    }
    if FORWARDER
        .compare_exchange(0, address, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        log::warn("license forwarder was already registered; refusing the second registration");
        return crate::abi::E_FAIL;
    }
    crate::xstore::license::set_channel_available();
    S_OK
}

/// Submits one request through the registered forwarder.
pub fn submit_license_request(request_id: u64, payload: &[u8]) -> Result<(), HResult> {
    let address = FORWARDER.load(Ordering::Acquire);
    if address == 0 {
        return Err(crate::abi::E_FAIL);
    }
    // SAFETY: the pointer was registered by the loader through
    // XGameRuntimeSetLicenseForwarder and stays valid for the process
    // lifetime; the payload slice is read-only for the duration of the call.
    let function: LicenseForwarderFn = unsafe { core::mem::transmute(address) };
    let status = unsafe { function(request_id, payload.as_ptr(), payload.len()) };
    if status < 0 {
        return Err(status);
    }
    Ok(())
}

/// Export body for `XGameRuntimeDeliverLicenseAnswer`.
pub unsafe fn deliver_answer(
    request_id: u64,
    status: HResult,
    payload: *const u8,
    payload_len: usize,
) -> HResult {
    if payload.is_null() && payload_len != 0 {
        return crate::abi::E_POINTER;
    }
    if payload_len > crate::xstore::license::MAX_ANSWER_BYTES {
        return crate::abi::E_INVALIDARG;
    }
    let bytes = if payload.is_null() {
        &[][..]
    } else {
        // SAFETY: the caller promises `payload_len` readable bytes.
        unsafe { core::slice::from_raw_parts(payload, payload_len) }
    };
    crate::xstore::license::receive_answer(request_id, status, bytes);
    S_OK
}

/// Export body for `XGameRuntimeSetLicenseForwarder`.
///
/// # Safety
/// `forwarder` must be a function pointer with the `LicenseForwarderFn`
/// signature that remains valid for the process lifetime.
pub unsafe extern "system" fn XGameRuntimeSetLicenseForwarder(
    forwarder: Option<LicenseForwarderFn>,
) -> HResult {
    // SAFETY: the caller passes a plain function pointer; no memory is
    // dereferenced here.
    unsafe { set_forwarder(forwarder) }
}

/// Export body for `XGameRuntimeDeliverLicenseAnswer`.
///
/// # Safety
/// `payload` must point to `payload_len` readable bytes, or be null when the
/// answer carries no body.
pub unsafe extern "system" fn XGameRuntimeDeliverLicenseAnswer(
    request_id: u64,
    status: HResult,
    payload: *const u8,
    payload_len: usize,
) -> HResult {
    unsafe { deliver_answer(request_id, status, payload, payload_len) }
}

/// True when the loader installed a forwarder.
#[cfg(test)]
fn forwarder_installed() -> bool {
    FORWARDER.load(Ordering::Acquire) != 0
}

#[cfg(test)]
mod tests {
    use super::*;

    static LAST: AtomicUsize = AtomicUsize::new(0);

    unsafe extern "system" fn fake_forwarder(
        request_id: u64,
        _payload: *const u8,
        payload_len: usize,
    ) -> HResult {
        LAST.store(request_id as usize + payload_len, Ordering::SeqCst);
        S_OK
    }

    #[test]
    fn forwarder_registration_is_single_shot_and_routes_requests() {
        assert!(!forwarder_installed());
        // SAFETY: the fake forwarder is a plain function pointer.
        assert_eq!(unsafe { set_forwarder(Some(fake_forwarder)) }, S_OK);
        assert!(forwarder_installed());
        // A second registration is refused and does not overwrite the first.
        assert_ne!(unsafe { set_forwarder(Some(fake_forwarder)) }, S_OK);
        // SAFETY: test-local payload with a valid length.
        assert_eq!(
            unsafe { submit_license_request(7, &[1u8; 5]) },
            Ok(())
        );
        assert_eq!(LAST.load(Ordering::SeqCst), 12);
        assert_eq!(submit_license_request(8, &[1u8; 5]), Ok(()));
    }

    #[test]
    fn deliver_answer_rejects_null_payloads_with_length() {
        assert_eq!(
            unsafe { deliver_answer(1, S_OK, core::ptr::null(), 5) },
            crate::abi::E_POINTER
        );
        assert_eq!(
            unsafe { deliver_answer(1, S_OK, core::ptr::null(), 0) },
            S_OK
        );
    }
}
