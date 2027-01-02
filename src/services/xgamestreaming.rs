// SPDX-License-Identifier: GPL-3.0-only
//! IXGameStreamingImpl .. IXGameStreamingImpl3: cloud streaming capability
//! queries. Streaming is never active under Wine/Proton, so the object reports
//! zero clients and disconnected state while accepting every versioned interface.

use core::ffi::{c_char, c_void};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;

use crate::abi::{
    E_NOINTERFACE, E_NOT_SUFFICIENT_BUFFER, E_POINTER, Guid, HResult, IID_IUNKNOWN, S_OK,
    XTaskQueueRegistrationToken, XVersion,
};

const IID_IXGAME_STREAMING_IMPL: Guid = Guid::new(
    0x8aff_07f5,
    0xa1bf,
    0x4db8,
    [0x80, 0xa5, 0x31, 0xcc, 0xa0, 0xde, 0x51, 0xb7],
);
const IID_IXGAME_STREAMING_IMPL2: Guid = Guid::new(
    0x5f5e_5169,
    0x746c,
    0x4001,
    [0xad, 0x1c, 0xda, 0x72, 0x8d, 0x01, 0xc9, 0xeb],
);
const IID_IXGAME_STREAMING_IMPL3: Guid = Guid::new(
    0x5778_6622,
    0x6605,
    0x46d0,
    [0xb9, 0x17, 0x0f, 0x22, 0xbb, 0xcd, 0x9c, 0x52],
);

#[repr(C)]
#[derive(Clone, Copy)]
struct Rect {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct DisplayDetails {
    preferred_width: u32,
    preferred_height: u32,
    safe_area: Rect,
    max_pixels: u32,
    max_width: u32,
    max_height: u32,
    flags: u32,
}

static TOKEN: AtomicU64 = AtomicU64::new(1);
static VTABLE: OnceLock<StreamingVtable> = OnceLock::new();
static OBJECT: OnceLock<StreamingObject> = OnceLock::new();

#[repr(C)]
struct StreamingVtable {
    slots: [usize; 35],
}

#[repr(C)]
struct StreamingObject {
    vtable: *const StreamingVtable,
}

unsafe impl Send for StreamingObject {}
unsafe impl Sync for StreamingObject {}

fn object() -> *mut c_void {
    let object = OBJECT.get_or_init(|| StreamingObject {
        vtable: VTABLE.get_or_init(|| StreamingVtable {
            slots: [
                object_query_interface as *const () as usize,
                add_ref as *const () as usize,
                release as *const () as usize,
                initialize as *const () as usize,
                uninitialize as *const () as usize,
                is_streaming as *const () as usize,
                register_client_properties_changed as *const () as usize,
                unregister_callback as *const () as usize,
                get_stream_physical_dimensions as *const () as usize,
                get_client_count as *const () as usize,
                get_clients as *const () as usize,
                get_connection_state as *const () as usize,
                register_connection_state_changed as *const () as usize,
                unregister_callback as *const () as usize,
                get_stream_added_latency as *const () as usize,
                get_server_location_name_size as *const () as usize,
                get_server_location_name as *const () as usize,
                noop_void as *const () as usize,
                noop_void_arg as *const () as usize,
                noop_void_arg as *const () as usize,
                noop_void_arg as *const () as usize,
                is_touch_input_enabled as *const () as usize,
                get_frame_pipeline_token as *const () as usize,
                get_frame_pipeline_token as *const () as usize,
                get_gamepad_physicality as *const () as usize,
                noop_hresult_ptr as *const () as usize,
                noop_hresult_ptr as *const () as usize,
                noop_hresult_ptr as *const () as usize,
                noop_hresult_ptr as *const () as usize,
                get_touch_bundle_version_name_size as *const () as usize,
                get_touch_bundle_version as *const () as usize,
                get_client_ip_address as *const () as usize,
                get_session_id as *const () as usize,
                get_display_details as *const () as usize,
                set_resolution as *const () as usize,
            ],
        }),
    });
    (object as *const StreamingObject).cast_mut().cast()
}

pub unsafe fn query_interface(iid: *const Guid, out: *mut *mut c_void) -> HResult {
    if iid.is_null() || out.is_null() {
        return E_POINTER;
    }
    let iid = unsafe { &*iid };
    if [
        IID_IUNKNOWN,
        IID_IXGAME_STREAMING_IMPL,
        IID_IXGAME_STREAMING_IMPL2,
        IID_IXGAME_STREAMING_IMPL3,
    ]
    .contains(iid)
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
    unsafe { crate::services::xgamestreaming::query_interface(iid, out) }
}

unsafe extern "system" fn add_ref(_this: *mut c_void) -> u32 {
    2
}

unsafe extern "system" fn release(_this: *mut c_void) -> u32 {
    1
}

unsafe extern "system" fn initialize(_this: *mut c_void) -> HResult {
    S_OK
}

unsafe extern "system" fn uninitialize(_this: *mut c_void) {}

unsafe extern "system" fn is_streaming(_this: *mut c_void) -> u8 {
    0
}

unsafe extern "system" fn register_client_properties_changed(
    _this: *mut c_void,
    _client: u32,
    _queue: *mut c_void,
    _context: *mut c_void,
    callback: *const c_void,
    token: *mut XTaskQueueRegistrationToken,
) -> HResult {
    if callback.is_null() || token.is_null() {
        return E_POINTER;
    }
    let value = TOKEN.fetch_add(1, Ordering::Relaxed);
    unsafe { token.write(XTaskQueueRegistrationToken { token: value }) };
    S_OK
}

unsafe extern "system" fn register_connection_state_changed(
    _this: *mut c_void,
    _queue: *mut c_void,
    _context: *mut c_void,
    callback: *const c_void,
    token: *mut XTaskQueueRegistrationToken,
) -> HResult {
    if callback.is_null() || token.is_null() {
        return E_POINTER;
    }
    let value = TOKEN.fetch_add(1, Ordering::Relaxed);
    unsafe { token.write(XTaskQueueRegistrationToken { token: value }) };
    S_OK
}

unsafe extern "system" fn unregister_callback(
    _this: *mut c_void,
    _token: XTaskQueueRegistrationToken,
    _wait: u8,
) -> u8 {
    1
}

unsafe extern "system" fn get_stream_physical_dimensions(
    _this: *mut c_void,
    _client: u32,
    horizontal_mm: *mut u32,
    vertical_mm: *mut u32,
) -> HResult {
    if horizontal_mm.is_null() || vertical_mm.is_null() {
        return E_POINTER;
    }
    unsafe {
        horizontal_mm.write(0);
        vertical_mm.write(0);
    }
    S_OK
}

unsafe extern "system" fn get_client_count(_this: *mut c_void) -> u32 {
    0
}

unsafe extern "system" fn get_clients(
    _this: *mut c_void,
    _client_count: u32,
    _clients: *mut u32,
    clients_used: *mut u32,
) -> HResult {
    if !clients_used.is_null() {
        unsafe { clients_used.write(0) };
    }
    S_OK
}

unsafe extern "system" fn get_connection_state(_this: *mut c_void, _client: u32) -> u32 {
    // XGameStreamingConnectionState::Disconnected
    0
}

unsafe extern "system" fn get_stream_added_latency(
    _this: *mut c_void,
    _client: u32,
    average_input_latency_us: *mut u32,
    average_output_latency_us: *mut u32,
    standard_deviation_us: *mut u32,
) -> HResult {
    if average_input_latency_us.is_null()
        || average_output_latency_us.is_null()
        || standard_deviation_us.is_null()
    {
        return E_POINTER;
    }
    unsafe {
        average_input_latency_us.write(0);
        average_output_latency_us.write(0);
        standard_deviation_us.write(0);
    }
    S_OK
}

unsafe extern "system" fn get_server_location_name_size(_this: *mut c_void) -> usize {
    1
}

unsafe extern "system" fn get_server_location_name(
    _this: *mut c_void,
    server_location_name_size: usize,
    server_location_name: *mut c_char,
) -> HResult {
    if server_location_name.is_null() || server_location_name_size < 1 {
        return E_NOT_SUFFICIENT_BUFFER;
    }
    unsafe { server_location_name.write(0) };
    S_OK
}

unsafe extern "system" fn noop_void(_this: *mut c_void) {}

unsafe extern "system" fn noop_void_arg(_this: *mut c_void, _arg: *mut c_void) {}

unsafe extern "system" fn noop_hresult_ptr(_this: *mut c_void, _arg: *mut c_void) -> HResult {
    S_OK
}

unsafe extern "system" fn is_touch_input_enabled(
    _this: *mut c_void,
    _client: u32,
    touch_input_enabled: *mut u8,
) -> HResult {
    if touch_input_enabled.is_null() {
        return E_POINTER;
    }
    unsafe { touch_input_enabled.write(0) };
    S_OK
}

unsafe extern "system" fn get_frame_pipeline_token(
    _this: *mut c_void,
    _input: *mut c_void,
    frame_pipeline_token: *mut u64,
) -> HResult {
    if frame_pipeline_token.is_null() {
        return E_POINTER;
    }
    unsafe { frame_pipeline_token.write(0) };
    S_OK
}

unsafe extern "system" fn get_gamepad_physicality(
    _this: *mut c_void,
    _reading: *mut c_void,
    gamepad_physicality: *mut u64,
) -> HResult {
    if gamepad_physicality.is_null() {
        return E_POINTER;
    }
    unsafe { gamepad_physicality.write(0) };
    S_OK
}

unsafe extern "system" fn get_touch_bundle_version_name_size(
    _this: *mut c_void,
    _client: u32,
) -> usize {
    1
}

unsafe extern "system" fn get_touch_bundle_version(
    _this: *mut c_void,
    _client: u32,
    version: *mut XVersion,
    version_name_size: usize,
    version_name: *mut c_char,
) -> HResult {
    if !version.is_null() {
        unsafe { version.write(XVersion::new(0, 0, 0, 0)) };
    }
    if version_name_size < 1 || version_name.is_null() {
        return E_NOT_SUFFICIENT_BUFFER;
    }
    unsafe { version_name.write(0) };
    S_OK
}

unsafe extern "system" fn get_client_ip_address(
    _this: *mut c_void,
    _client: u32,
    ip_address_size: usize,
    ip_address: *mut c_char,
) -> HResult {
    if ip_address.is_null() || ip_address_size < 1 {
        return E_NOT_SUFFICIENT_BUFFER;
    }
    unsafe { ip_address.write(0) };
    S_OK
}

unsafe extern "system" fn get_session_id(
    _this: *mut c_void,
    _client: u32,
    session_id_size: usize,
    session_id: *mut c_char,
    session_id_used: *mut usize,
) -> HResult {
    if session_id.is_null() || session_id_size < 1 {
        return E_NOT_SUFFICIENT_BUFFER;
    }
    unsafe { session_id.write(0) };
    if !session_id_used.is_null() {
        unsafe { session_id_used.write(1) };
    }
    S_OK
}

unsafe extern "system" fn get_display_details(
    _this: *mut c_void,
    _client: u32,
    _max_supported_pixels: u32,
    _widest_supported_aspect_ratio: f32,
    _tallest_supported_aspect_ratio: f32,
    display_details: *mut DisplayDetails,
) -> HResult {
    if display_details.is_null() {
        return E_POINTER;
    }
    unsafe {
        display_details.write(DisplayDetails {
            preferred_width: 0,
            preferred_height: 0,
            safe_area: Rect {
                left: 0,
                top: 0,
                right: 0,
                bottom: 0,
            },
            max_pixels: 0,
            max_width: 0,
            max_height: 0,
            flags: 0,
        });
    }
    S_OK
}

unsafe extern "system" fn set_resolution(
    _this: *mut c_void,
    _width: u32,
    _height: u32,
) -> HResult {
    S_OK
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_every_documented_interface_revision() {
        for iid in [
            IID_IUNKNOWN,
            IID_IXGAME_STREAMING_IMPL,
            IID_IXGAME_STREAMING_IMPL2,
            IID_IXGAME_STREAMING_IMPL3,
        ] {
            let mut out = core::ptr::null_mut();
            assert_eq!(unsafe { query_interface(&iid, &mut out) }, S_OK);
            assert!(!out.is_null());
        }
        let unknown = Guid::new(1, 2, 3, [4; 8]);
        let mut out = 1usize as *mut c_void;
        assert_eq!(unsafe { query_interface(&unknown, &mut out) }, E_NOINTERFACE);
        assert!(out.is_null());
    }

    #[test]
    fn reports_not_streaming() {
        let mut out = core::ptr::null_mut();
        assert_eq!(
            unsafe { query_interface(&IID_IXGAME_STREAMING_IMPL3, &mut out) },
            S_OK
        );
        assert_eq!(unsafe { is_streaming(out) }, 0);
        assert_eq!(unsafe { get_client_count(out) }, 0);
        assert_eq!(unsafe { get_connection_state(out, 0) }, 0);
        let mut details = DisplayDetails {
            preferred_width: 1,
            preferred_height: 1,
            safe_area: Rect {
                left: 1,
                top: 1,
                right: 1,
                bottom: 1,
            },
            max_pixels: 1,
            max_width: 1,
            max_height: 1,
            flags: 1,
        };
        assert_eq!(
            unsafe { get_display_details(out, 0, 0, 0.0, 0.0, &mut details) },
            S_OK
        );
        assert_eq!(details.preferred_width, 0);
    }

    #[test]
    fn vtable_has_35_slots() {
        let vtable = VTABLE.get_or_init(|| StreamingVtable { slots: [0; 35] });
        assert_eq!(core::mem::size_of_val(vtable), 35 * 8);
    }
}
