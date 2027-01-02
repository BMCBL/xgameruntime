// SPDX-License-Identifier: GPL-3.0-only
//! IXAccessibilityImpl / IXAccessibilityImpl2: captions, high contrast and speech.

use core::ffi::{c_char, c_void};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;

use crate::abi::{E_NOINTERFACE, E_POINTER, Guid, HResult, IID_IUNKNOWN, S_OK};

type VoicesCallback = unsafe extern "system" fn(*mut c_void, *const c_char, *const c_char);

const IID_IXACCESSIBILITY_IMPL: Guid = Guid::new(
    0x3e24_1977,
    0x6237,
    0x41e9,
    [0x85, 0x59, 0x10, 0x2c, 0x2d, 0x99, 0x83, 0xf1],
);
const IID_IXACCESSIBILITY_IMPL2: Guid = Guid::new(
    0xd722_b373,
    0x8c4d,
    0x4692,
    [0x9e, 0x51, 0xd6, 0xad, 0x9b, 0x37, 0xaa, 0x7d],
);

#[repr(C)]
#[derive(Clone, Copy)]
struct XColor {
    a: u8,
    r: u8,
    g: u8,
    b: u8,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct ClosedCaptionProperties {
    background_color: XColor,
    font_color: XColor,
    window_color: XColor,
    font_edge_attribute: u32,
    font_style: u32,
    font_scale: f32,
    enabled: u8,
}

static CAPTIONS_ENABLED: AtomicBool = AtomicBool::new(false);
static VTABLE: OnceLock<AccessibilityVtable> = OnceLock::new();
static OBJECT: OnceLock<AccessibilityObject> = OnceLock::new();
static DUMMY_HANDLE: u8 = 1;

#[repr(C)]
struct AccessibilityVtable {
    slots: [usize; 22],
}

#[repr(C)]
struct AccessibilityObject {
    vtable: *const AccessibilityVtable,
}

unsafe impl Send for AccessibilityObject {}
unsafe impl Sync for AccessibilityObject {}

fn object() -> *mut c_void {
    let object = OBJECT.get_or_init(|| AccessibilityObject {
        vtable: VTABLE.get_or_init(|| AccessibilityVtable {
            slots: [
                object_query_interface as *const () as usize,
                add_ref as *const () as usize,
                release as *const () as usize,
                closed_caption_get_properties as *const () as usize,
                closed_caption_set_enabled as *const () as usize,
                high_contrast_get_mode as *const () as usize,
                speech_to_text_set_position_hint as *const () as usize,
                speech_to_text_send_string as *const () as usize,
                speech_synth_enumerate_voices as *const () as usize,
                speech_synth_create as *const () as usize,
                speech_synth_close_handle as *const () as usize,
                speech_synth_set_default_voice as *const () as usize,
                speech_synth_set_custom_voice as *const () as usize,
                speech_synth_create_stream_from_text as *const () as usize,
                speech_synth_close_stream_handle as *const () as usize,
                speech_synth_get_stream_data_size as *const () as usize,
                speech_synth_get_stream_data as *const () as usize,
                speech_to_text_begin_hypothesis as *const () as usize,
                speech_to_text_update_hypothesis as *const () as usize,
                speech_to_text_finalize_hypothesis as *const () as usize,
                speech_to_text_cancel_hypothesis as *const () as usize,
                speech_synth_create_stream_from_ssml as *const () as usize,
            ],
        }),
    });
    (object as *const AccessibilityObject).cast_mut().cast()
}

pub unsafe fn query_interface(iid: *const Guid, out: *mut *mut c_void) -> HResult {
    if iid.is_null() || out.is_null() {
        return E_POINTER;
    }
    let iid = unsafe { &*iid };
    if *iid == IID_IUNKNOWN
        || *iid == IID_IXACCESSIBILITY_IMPL
        || *iid == IID_IXACCESSIBILITY_IMPL2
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
    unsafe { crate::services::xaccessibility::query_interface(iid, out) }
}

unsafe extern "system" fn add_ref(_this: *mut c_void) -> u32 {
    2
}

unsafe extern "system" fn release(_this: *mut c_void) -> u32 {
    1
}

unsafe extern "system" fn closed_caption_get_properties(
    _this: *mut c_void,
    props: *mut ClosedCaptionProperties,
) -> HResult {
    if props.is_null() {
        return E_POINTER;
    }
    let color = XColor {
        a: 0xff,
        r: 0xff,
        g: 0xff,
        b: 0xff,
    };
    unsafe {
        props.write(ClosedCaptionProperties {
            background_color: XColor { a: 0, r: 0, g: 0, b: 0 },
            font_color: color,
            window_color: XColor { a: 0, r: 0, g: 0, b: 0 },
            font_edge_attribute: 0,
            font_style: 0,
            font_scale: 1.0,
            enabled: u8::from(CAPTIONS_ENABLED.load(Ordering::Relaxed)),
        })
    };
    S_OK
}

unsafe extern "system" fn closed_caption_set_enabled(
    _this: *mut c_void,
    enabled: u8,
) -> HResult {
    CAPTIONS_ENABLED.store(enabled != 0, Ordering::Relaxed);
    S_OK
}

unsafe extern "system" fn high_contrast_get_mode(
    _this: *mut c_void,
    mode: *mut u32,
) -> HResult {
    if mode.is_null() {
        return E_POINTER;
    }
    unsafe { mode.write(0) };
    S_OK
}

unsafe extern "system" fn speech_to_text_set_position_hint(_this: *mut c_void, _position: u32) -> HResult {
    S_OK
}

unsafe extern "system" fn speech_to_text_send_string(
    _this: *mut c_void,
    _speaker_name: *const c_char,
    _content: *const c_char,
    _kind: u32,
) -> HResult {
    S_OK
}

unsafe extern "system" fn speech_synth_enumerate_voices(
    _this: *mut c_void,
    _context: *mut c_void,
    _callback: Option<VoicesCallback>,
) -> HResult {
    S_OK
}

unsafe extern "system" fn speech_synth_create(
    _this: *mut c_void,
    handle: *mut *mut c_void,
) -> HResult {
    if handle.is_null() {
        return E_POINTER;
    }
    unsafe { handle.write((&DUMMY_HANDLE as *const u8).cast_mut().cast()) };
    S_OK
}

unsafe extern "system" fn speech_synth_close_handle(_this: *mut c_void, _handle: *mut c_void) {}

unsafe extern "system" fn speech_synth_set_default_voice(_this: *mut c_void, _handle: *mut c_void) -> HResult {
    S_OK
}

unsafe extern "system" fn speech_synth_set_custom_voice(
    _this: *mut c_void,
    _handle: *mut c_void,
    _voice_id: *const c_char,
) -> HResult {
    S_OK
}

unsafe extern "system" fn speech_synth_create_stream_from_text(
    _this: *mut c_void,
    _handle: *mut c_void,
    _text: *const c_char,
    stream: *mut *mut c_void,
) -> HResult {
    if stream.is_null() {
        return E_POINTER;
    }
    unsafe { stream.write(core::ptr::null_mut()) };
    S_OK
}

unsafe extern "system" fn speech_synth_close_stream_handle(_this: *mut c_void, _stream: *mut c_void) {}

unsafe extern "system" fn speech_synth_get_stream_data_size(
    _this: *mut c_void,
    _stream: *mut c_void,
    size: *mut usize,
) -> HResult {
    if size.is_null() {
        return E_POINTER;
    }
    unsafe { size.write(0) };
    S_OK
}

unsafe extern "system" fn speech_synth_get_stream_data(
    _this: *mut c_void,
    _stream: *mut c_void,
    _size: usize,
    _buffer: *mut c_void,
    used: *mut usize,
) -> HResult {
    if !used.is_null() {
        unsafe { used.write(0) };
    }
    S_OK
}

unsafe extern "system" fn speech_to_text_begin_hypothesis(
    _this: *mut c_void,
    _speaker_name: *const c_char,
    _content: *const c_char,
    _kind: u32,
    id: *mut u32,
) -> HResult {
    if id.is_null() {
        return E_POINTER;
    }
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1);
    unsafe { id.write(NEXT.fetch_add(1, Ordering::Relaxed)) };
    S_OK
}

unsafe extern "system" fn speech_to_text_update_hypothesis(
    _this: *mut c_void,
    _id: u32,
    _content: *const c_char,
) -> HResult {
    S_OK
}

unsafe extern "system" fn speech_to_text_finalize_hypothesis(
    _this: *mut c_void,
    _id: u32,
    _content: *const c_char,
) -> HResult {
    S_OK
}

unsafe extern "system" fn speech_to_text_cancel_hypothesis(_this: *mut c_void, _id: u32) -> HResult {
    S_OK
}

unsafe extern "system" fn speech_synth_create_stream_from_ssml(
    _this: *mut c_void,
    _handle: *mut c_void,
    _ssml: *const c_char,
    stream: *mut *mut c_void,
) -> HResult {
    if stream.is_null() {
        return E_POINTER;
    }
    unsafe { stream.write(core::ptr::null_mut()) };
    S_OK
}
