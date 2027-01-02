// SPDX-License-Identifier: GPL-3.0-only
//! IXAppCaptureImpl family and IXAppCaptureMetadataImpl: Game Bar capture and
//! broadcast capability stubs. Capture/broadcast is unavailable under Wine, so
//! status reports disabled and screenshot/recording requests return empty results.

use core::ffi::{c_char, c_void};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;

use crate::abi::{
    E_NOINTERFACE, E_POINTER, Guid, HResult, IID_IUNKNOWN, S_OK, XTaskQueueRegistrationToken,
};

const IID_IXAPP_CAPTURE_IMPL: Guid = Guid::new(
    0xa4f1_aee2,
    0x4bf1,
    0x4485,
    [0xb0, 0x08, 0xa7, 0xc2, 0x6d, 0x52, 0xac, 0x27],
);
const IID_IXAPP_CAPTURE_IMPL2: Guid = Guid::new(
    0x3a94_9778,
    0x772e,
    0x4799,
    [0xbd, 0xea, 0x0a, 0x66, 0x39, 0xe9, 0x6b, 0xaa],
);
const IID_IXAPP_CAPTURE_IMPL3: Guid = Guid::new(
    0x2bbc_a60a,
    0x619c,
    0x4fe1,
    [0x81, 0x2e, 0xfb, 0x5c, 0x1d, 0xbd, 0xcf, 0x51],
);
const IID_IXAPP_CAPTURE_IMPL4: Guid = Guid::new(
    0x22e6_72d7,
    0xb4e3,
    0x406c,
    [0xbd, 0x50, 0x8f, 0x0d, 0x25, 0x23, 0x6f, 0x9e],
);
const IID_IXAPP_CAPTURE_METADATA_IMPL: Guid = Guid::new(
    0x186d_5592,
    0xa72d,
    0x45fb,
    [0x95, 0x60, 0x11, 0xae, 0xd0, 0xe6, 0x64, 0x7a],
);

#[repr(C)]
struct SystemTime {
    year: u16,
    month: u16,
    day_of_week: u16,
    day: u16,
    hour: u16,
    minute: u16,
    second: u16,
    milliseconds: u16,
}

#[repr(C)]
struct BroadcastStatus {
    flags: [u8; 9],
}

#[repr(C)]
struct ScreenshotFile {
    path: [c_char; 260],
    file_size: usize,
    width: u32,
    height: u32,
}

#[repr(C)]
struct DiagnosticScreenshotResult {
    file_count: usize,
    files: [ScreenshotFile; 10],
}

#[repr(C)]
struct RecordClipResult {
    path: [c_char; 260],
    file_size: usize,
    start_time: i64,
    duration_in_ms: u32,
    width: u32,
    height: u32,
    encoding: u8,
}

#[repr(C)]
struct LocalResult {
    clip_handle: *mut c_void,
    file_size: usize,
    clip_start_timestamp: SystemTime,
    duration_in_milliseconds: u64,
    width: u32,
    height: u32,
    encoding: u8,
    color_format: u8,
}

#[repr(C)]
struct TakeScreenshotResult {
    local_id: [c_char; 250],
    available_screenshot_formats: u16,
}

#[repr(C)]
struct UserRecordingResult {
    file_size: usize,
    clip_start_timestamp: SystemTime,
    duration_in_milliseconds: u64,
    width: u32,
    height: u32,
    encoding: u8,
    color_format: u8,
}

#[repr(C)]
struct VideoCaptureSettings {
    width: u32,
    height: u32,
    max_record_timespan_duration_in_ms: u64,
    encoding: u8,
    color_format: u8,
    is_capture_by_games_allowed: u8,
}

unsafe fn zero_struct<T>(out: *mut T) -> HResult {
    if out.is_null() {
        return E_POINTER;
    }
    unsafe { core::ptr::write_bytes(out.cast::<u8>(), 0, core::mem::size_of::<T>()) };
    S_OK
}

static TOKEN: AtomicU64 = AtomicU64::new(1);
static CAPTURE_VTABLE: OnceLock<CaptureVtable> = OnceLock::new();
static CAPTURE_OBJECT: OnceLock<CaptureObject> = OnceLock::new();
static METADATA_VTABLE: OnceLock<MetadataVtable> = OnceLock::new();
static METADATA_OBJECT: OnceLock<MetadataObject> = OnceLock::new();

#[repr(C)]
struct CaptureVtable {
    slots: [usize; 18],
}

#[repr(C)]
struct CaptureObject {
    vtable: *const CaptureVtable,
}

#[repr(C)]
struct MetadataVtable {
    slots: [usize; 19],
}

#[repr(C)]
struct MetadataObject {
    vtable: *const MetadataVtable,
}

unsafe impl Send for CaptureObject {}
unsafe impl Sync for CaptureObject {}
unsafe impl Send for MetadataObject {}
unsafe impl Sync for MetadataObject {}

fn capture_object() -> *mut c_void {
    let object = CAPTURE_OBJECT.get_or_init(|| CaptureObject {
        vtable: CAPTURE_VTABLE.get_or_init(|| CaptureVtable {
            slots: [
                capture_query_interface as *const () as usize,
                add_ref as *const () as usize,
                release as *const () as usize,
                take_diagnostic_screenshot as *const () as usize,
                record_diagnostic_clip as *const () as usize,
                take_screenshot as *const () as usize,
                open_screenshot_stream as *const () as usize,
                read_screenshot_stream as *const () as usize,
                close_screenshot_stream as *const () as usize,
                enable_record as *const () as usize,
                disable_record as *const () as usize,
                get_video_capture_settings as *const () as usize,
                record_timespan as *const () as usize,
                read_local_stream as *const () as usize,
                close_local_stream as *const () as usize,
                start_user_record as *const () as usize,
                stop_user_record as *const () as usize,
                cancel_user_record as *const () as usize,
            ],
        }),
    });
    (object as *const CaptureObject).cast_mut().cast()
}

fn metadata_object() -> *mut c_void {
    let object = METADATA_OBJECT.get_or_init(|| MetadataObject {
        vtable: METADATA_VTABLE.get_or_init(|| MetadataVtable {
            slots: [
                metadata_query_interface as *const () as usize,
                add_ref as *const () as usize,
                release as *const () as usize,
                broadcast_is_app_broadcasting as *const () as usize,
                broadcast_show_ui as *const () as usize,
                broadcast_get_status as *const () as usize,
                broadcast_register_changed as *const () as usize,
                broadcast_unregister_changed as *const () as usize,
                metadata_add_string_event as *const () as usize,
                metadata_add_int32_event as *const () as usize,
                metadata_add_double_event as *const () as usize,
                metadata_start_string_state as *const () as usize,
                metadata_start_int32_state as *const () as usize,
                metadata_start_double_state as *const () as usize,
                metadata_stop_state as *const () as usize,
                metadata_stop_all_states as *const () as usize,
                remaining_storage_bytes_available as *const () as usize,
                register_metadata_purged as *const () as usize,
                unregister_metadata_purged as *const () as usize,
            ],
        }),
    });
    (object as *const MetadataObject).cast_mut().cast()
}

pub unsafe fn query_capture_interface(iid: *const Guid, out: *mut *mut c_void) -> HResult {
    if iid.is_null() || out.is_null() {
        return E_POINTER;
    }
    let iid = unsafe { &*iid };
    if [
        IID_IUNKNOWN,
        IID_IXAPP_CAPTURE_IMPL,
        IID_IXAPP_CAPTURE_IMPL2,
        IID_IXAPP_CAPTURE_IMPL3,
        IID_IXAPP_CAPTURE_IMPL4,
    ]
    .contains(iid)
    {
        unsafe { out.write(capture_object()) };
        S_OK
    } else {
        unsafe { out.write(core::ptr::null_mut()) };
        E_NOINTERFACE
    }
}

pub unsafe fn query_metadata_interface(iid: *const Guid, out: *mut *mut c_void) -> HResult {
    if iid.is_null() || out.is_null() {
        return E_POINTER;
    }
    let iid = unsafe { &*iid };
    if *iid == IID_IUNKNOWN || *iid == IID_IXAPP_CAPTURE_METADATA_IMPL {
        unsafe { out.write(metadata_object()) };
        S_OK
    } else {
        unsafe { out.write(core::ptr::null_mut()) };
        E_NOINTERFACE
    }
}

unsafe extern "system" fn capture_query_interface(
    _this: *mut c_void,
    iid: *const Guid,
    out: *mut *mut c_void,
) -> HResult {
    unsafe { crate::services::xappcapture::query_capture_interface(iid, out) }
}

unsafe extern "system" fn metadata_query_interface(
    _this: *mut c_void,
    iid: *const Guid,
    out: *mut *mut c_void,
) -> HResult {
    unsafe { crate::services::xappcapture::query_metadata_interface(iid, out) }
}

unsafe extern "system" fn add_ref(_this: *mut c_void) -> u32 {
    2
}

unsafe extern "system" fn release(_this: *mut c_void) -> u32 {
    1
}

unsafe extern "system" fn take_diagnostic_screenshot(
    _this: *mut c_void,
    _gamescreen_only: u8,
    _capture_flags: u16,
    _filename_prefix: *const c_char,
    result: *mut DiagnosticScreenshotResult,
) -> HResult {
    unsafe { zero_struct(result) }
}

unsafe extern "system" fn record_diagnostic_clip(
    _this: *mut c_void,
    _start_time: i64,
    _duration_in_ms: u32,
    _filename_prefix: *const c_char,
    result: *mut RecordClipResult,
) -> HResult {
    unsafe { zero_struct(result) }
}

unsafe extern "system" fn take_screenshot(
    _this: *mut c_void,
    _requesting_user: *mut c_void,
    result: *mut TakeScreenshotResult,
) -> HResult {
    unsafe { zero_struct(result) }
}

unsafe extern "system" fn open_screenshot_stream(
    _this: *mut c_void,
    _local_id: *const c_char,
    _screenshot_format: u16,
    handle: *mut *mut c_void,
    total_bytes: *mut u64,
) -> HResult {
    if !handle.is_null() {
        unsafe { handle.write(core::ptr::null_mut()) };
    }
    if !total_bytes.is_null() {
        unsafe { total_bytes.write(0) };
    }
    S_OK
}

unsafe extern "system" fn read_screenshot_stream(
    _this: *mut c_void,
    _handle: *mut c_void,
    _start_position: u64,
    _bytes_to_read: u32,
    _buffer: *mut u8,
    bytes_written: *mut u32,
) -> HResult {
    if !bytes_written.is_null() {
        unsafe { bytes_written.write(0) };
    }
    S_OK
}

unsafe extern "system" fn close_screenshot_stream(
    _this: *mut c_void,
    _handle: *mut c_void,
) -> HResult {
    S_OK
}

unsafe extern "system" fn enable_record(_this: *mut c_void) -> HResult {
    S_OK
}

unsafe extern "system" fn disable_record(_this: *mut c_void) -> HResult {
    S_OK
}

unsafe extern "system" fn get_video_capture_settings(
    _this: *mut c_void,
    settings: *mut VideoCaptureSettings,
) -> HResult {
    unsafe { zero_struct(settings) }
}

unsafe extern "system" fn record_timespan(
    _this: *mut c_void,
    _start_timestamp: *const c_void,
    _duration_in_milliseconds: u64,
    result: *mut LocalResult,
) -> HResult {
    unsafe { zero_struct(result) }
}

unsafe extern "system" fn read_local_stream(
    _this: *mut c_void,
    _handle: *mut c_void,
    _start_position: usize,
    _bytes_to_read: u32,
    _buffer: *mut u8,
    bytes_written: *mut u32,
) -> HResult {
    if !bytes_written.is_null() {
        unsafe { bytes_written.write(0) };
    }
    S_OK
}

unsafe extern "system" fn close_local_stream(
    _this: *mut c_void,
    _handle: *mut c_void,
) -> HResult {
    S_OK
}

unsafe extern "system" fn start_user_record(
    _this: *mut c_void,
    _requesting_user: *mut c_void,
    local_id_buffer_length: u32,
    local_id_buffer: *mut c_char,
) -> HResult {
    if !local_id_buffer.is_null() && local_id_buffer_length > 0 {
        unsafe { local_id_buffer.write(0) };
    }
    S_OK
}

unsafe extern "system" fn stop_user_record(
    _this: *mut c_void,
    _local_id: *const c_char,
    result: *mut UserRecordingResult,
) -> HResult {
    unsafe { zero_struct(result) }
}

unsafe extern "system" fn cancel_user_record(
    _this: *mut c_void,
    _local_id: *const c_char,
) -> HResult {
    S_OK
}

unsafe extern "system" fn broadcast_is_app_broadcasting(_this: *mut c_void) -> u8 {
    0
}

unsafe extern "system" fn broadcast_show_ui(
    _this: *mut c_void,
    _requesting_user: *mut c_void,
) -> HResult {
    S_OK
}

unsafe extern "system" fn broadcast_get_status(
    _this: *mut c_void,
    _requesting_user: *mut c_void,
    status: *mut BroadcastStatus,
) -> HResult {
    unsafe { zero_struct(status) }
}

unsafe extern "system" fn broadcast_register_changed(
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

unsafe extern "system" fn broadcast_unregister_changed(
    _this: *mut c_void,
    _token: XTaskQueueRegistrationToken,
    _wait: u8,
) -> u8 {
    1
}

unsafe extern "system" fn metadata_add_string_event(
    _this: *mut c_void,
    _name: *const c_char,
    _value: *const c_char,
    _priority: u8,
) -> HResult {
    S_OK
}

unsafe extern "system" fn metadata_add_int32_event(
    _this: *mut c_void,
    _name: *const c_char,
    _value: i32,
    _priority: u8,
) -> HResult {
    S_OK
}

unsafe extern "system" fn metadata_add_double_event(
    _this: *mut c_void,
    _name: *const c_char,
    _value: f64,
    _priority: u8,
) -> HResult {
    S_OK
}

unsafe extern "system" fn metadata_start_string_state(
    _this: *mut c_void,
    _name: *const c_char,
    _value: *const c_char,
    _priority: u8,
) -> HResult {
    S_OK
}

unsafe extern "system" fn metadata_start_int32_state(
    _this: *mut c_void,
    _name: *const c_char,
    _value: i32,
    _priority: u8,
) -> HResult {
    S_OK
}

unsafe extern "system" fn metadata_start_double_state(
    _this: *mut c_void,
    _name: *const c_char,
    _value: f64,
    _priority: u8,
) -> HResult {
    S_OK
}

unsafe extern "system" fn metadata_stop_state(
    _this: *mut c_void,
    _name: *const c_char,
) -> HResult {
    S_OK
}

unsafe extern "system" fn metadata_stop_all_states(_this: *mut c_void) -> HResult {
    S_OK
}

unsafe extern "system" fn remaining_storage_bytes_available(
    _this: *mut c_void,
    value: *mut u64,
) -> HResult {
    if value.is_null() {
        return E_POINTER;
    }
    unsafe { value.write(0) };
    S_OK
}

unsafe extern "system" fn register_metadata_purged(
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

unsafe extern "system" fn unregister_metadata_purged(
    _this: *mut c_void,
    _token: XTaskQueueRegistrationToken,
    _wait: u8,
) -> u8 {
    1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_every_capture_and_metadata_interface() {
        for iid in [
            IID_IUNKNOWN,
            IID_IXAPP_CAPTURE_IMPL,
            IID_IXAPP_CAPTURE_IMPL2,
            IID_IXAPP_CAPTURE_IMPL3,
            IID_IXAPP_CAPTURE_IMPL4,
        ] {
            let mut out = core::ptr::null_mut();
            assert_eq!(
                unsafe { query_capture_interface(&iid, &mut out) },
                S_OK
            );
            assert!(!out.is_null());
        }
        let mut out = core::ptr::null_mut();
        assert_eq!(
            unsafe { query_metadata_interface(&IID_IXAPP_CAPTURE_METADATA_IMPL, &mut out) },
            S_OK
        );
        assert!(!out.is_null());
    }

    #[test]
    fn screenshot_result_is_zeroed_and_broadcast_disabled() {
        let mut capture = core::ptr::null_mut();
        assert_eq!(
            unsafe { query_capture_interface(&IID_IXAPP_CAPTURE_IMPL4, &mut capture) },
            S_OK
        );
        let mut result = TakeScreenshotResult {
            local_id: [1; 250],
            available_screenshot_formats: 3,
        };
        assert_eq!(unsafe { take_screenshot(capture, core::ptr::null_mut(), &mut result) }, S_OK);
        assert_eq!(result.local_id[0], 0);
        assert_eq!(result.available_screenshot_formats, 0);

        let mut metadata = core::ptr::null_mut();
        assert_eq!(
            unsafe { query_metadata_interface(&IID_IXAPP_CAPTURE_METADATA_IMPL, &mut metadata) },
            S_OK
        );
        assert_eq!(unsafe { broadcast_is_app_broadcasting(metadata) }, 0);
    }

    #[test]
    fn vtable_sizes_match_idl() {
        let capture = CAPTURE_VTABLE.get_or_init(|| CaptureVtable { slots: [0; 18] });
        let metadata = METADATA_VTABLE.get_or_init(|| MetadataVtable { slots: [0; 19] });
        assert_eq!(core::mem::size_of_val(capture), 18 * 8);
        assert_eq!(core::mem::size_of_val(metadata), 19 * 8);
    }
}
