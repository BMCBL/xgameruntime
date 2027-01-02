// SPDX-License-Identifier: GPL-3.0-only
//! IXGameUiImpl .. IXGameUiImpl4: system UI dialogs, pickers and text entry.

use core::ffi::{c_char, c_void, CStr};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex, OnceLock};

use crate::abi::{
    E_INVALIDARG, E_NOT_SUFFICIENT_BUFFER, E_NOINTERFACE, E_NOTIMPL, E_POINTER, Guid, HResult,
    IID_IUNKNOWN, S_OK, XAsyncBlock,
};

const IID_IXGAME_UI_IMPL: Guid = Guid::new(
    0x6eea_a73e,
    0x9669,
    0x43ad,
    [0xa2, 0xc7, 0xd0, 0xda, 0x4e, 0x1f, 0x50, 0xa1],
);
const IID_IXGAME_UI_IMPL2: Guid = Guid::new(
    0x36a0_3122,
    0x9ea3,
    0x4a3a,
    [0xa8, 0xa4, 0x89, 0x9c, 0xfd, 0x85, 0xd7, 0xdb],
);
const IID_IXGAME_UI_IMPL3: Guid = Guid::new(
    0xade7_eba1,
    0x2093,
    0x42ce,
    [0xa5, 0x44, 0xa5, 0x23, 0xa6, 0x67, 0x90, 0xe0],
);
const IID_IXGAME_UI_IMPL4: Guid = Guid::new(
    0xeaf6_69df,
    0x5542,
    0x4590,
    [0x99, 0xa3, 0x8d, 0xc0, 0x61, 0xf8, 0x37, 0xcc],
);

#[repr(C)]
#[derive(Clone, Copy)]
struct TextEntryOptions {
    input_scope: u32,
    position_hint: u32,
    visibility_flags: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct TextEntryExtents {
    left: f32,
    top: f32,
    right: f32,
    bottom: f32,
}

#[repr(C)]
struct WebAuthenticationResultData {
    response_status: HResult,
    response_completion_uri_size: usize,
    response_completion_uri: *const c_char,
}

const WEB_AUTH_RESULT_SIZE: usize =
    core::mem::size_of::<WebAuthenticationResultData>() + 1;

struct TextEntry {
    text: String,
    cursor: u32,
}

static TEXT_ENTRIES: LazyLock<Mutex<HashMap<u64, TextEntry>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));
static NEXT_TEXT_ENTRY: AtomicU64 = AtomicU64::new(1);

static VTABLE: OnceLock<GameUiVtable> = OnceLock::new();
static OBJECT: OnceLock<GameUiObject> = OnceLock::new();

#[repr(C)]
struct GameUiVtable {
    slots: [usize; 51],
}

#[repr(C)]
struct GameUiObject {
    vtable: *const GameUiVtable,
}

unsafe impl Send for GameUiObject {}
unsafe impl Sync for GameUiObject {}

fn object() -> *mut c_void {
    let object = OBJECT.get_or_init(|| GameUiObject {
        vtable: VTABLE.get_or_init(|| GameUiVtable {
            slots: [
                object_query_interface as *const () as usize,
                add_ref as *const () as usize,
                release as *const () as usize,
                show_message_dialog_async as *const () as usize,
                show_message_dialog_result as *const () as usize,
                show_send_game_invite_async as *const () as usize,
                show_send_game_invite_result as *const () as usize,
                show_player_profile_card_async as *const () as usize,
                show_player_profile_card_result as *const () as usize,
                show_achievements_async as *const () as usize,
                show_achievements_result as *const () as usize,
                show_player_picker_async as *const () as usize,
                show_player_picker_result_count as *const () as usize,
                show_player_picker_result_data as *const () as usize,
                show_error_dialog_async as *const () as usize,
                show_error_dialog_result as *const () as usize,
                set_notification_position_hint as *const () as usize,
                show_text_entry_async as *const () as usize,
                show_text_entry_result_size as *const () as usize,
                show_text_entry_result_buffer as *const () as usize,
                padding as *const () as usize,
                padding as *const () as usize,
                padding as *const () as usize,
                padding as *const () as usize,
                show_web_authentication_async as *const () as usize,
                show_web_authentication_result_size as *const () as usize,
                show_web_authentication_result_data as *const () as usize,
                show_web_authentication_async as *const () as usize,
                padding as *const () as usize,
                padding as *const () as usize,
                show_multiplayer_activity_game_invite_async as *const () as usize,
                show_multiplayer_activity_game_invite_result as *const () as usize,
                padding as *const () as usize,
                padding as *const () as usize,
                text_entry_open as *const () as usize,
                text_entry_close as *const () as usize,
                text_entry_get_state as *const () as usize,
                text_entry_get_extents as *const () as usize,
                text_entry_update_position_hint as *const () as usize,
                text_entry_update_visibility as *const () as usize,
                show_state_share_async as *const () as usize,
                show_state_share_result as *const () as usize,
                set_ui_callbacks as *const () as usize,
                set_ui_response as *const () as usize,
                set_ui_response as *const () as usize,
                set_ui_response as *const () as usize,
                set_ui_response as *const () as usize,
                set_ui_response as *const () as usize,
                set_ui_response as *const () as usize,
                set_ui_response as *const () as usize,
                set_ui_response as *const () as usize,
            ],
        }),
    });
    (object as *const GameUiObject).cast_mut().cast()
}

pub unsafe fn query_interface(iid: *const Guid, out: *mut *mut c_void) -> HResult {
    if iid.is_null() || out.is_null() {
        return E_POINTER;
    }
    let iid = unsafe { &*iid };
    if [
        IID_IUNKNOWN,
        IID_IXGAME_UI_IMPL,
        IID_IXGAME_UI_IMPL2,
        IID_IXGAME_UI_IMPL3,
        IID_IXGAME_UI_IMPL4,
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
    unsafe { crate::services::xgame_ui::query_interface(iid, out) }
}

unsafe extern "system" fn add_ref(_this: *mut c_void) -> u32 {
    2
}

unsafe extern "system" fn release(_this: *mut c_void) -> u32 {
    1
}

unsafe extern "system" fn padding(_this: *mut c_void) -> HResult {
    E_NOTIMPL
}

unsafe extern "system" fn set_ui_response(_this: *mut c_void) -> HResult {
    S_OK
}

unsafe extern "system" fn set_ui_callbacks(
    _this: *mut c_void,
    _callbacks: *const c_void,
    _use_system_ui_if_available: u8,
) -> HResult {
    S_OK
}

unsafe extern "system" fn begin_show(
    _this: *mut c_void,
    async_block: *mut XAsyncBlock,
) -> HResult {
    if async_block.is_null() {
        return E_POINTER;
    }
    unsafe { crate::xasync::begin_generic(async_block) }
}

unsafe extern "system" fn finish_show(
    _this: *mut c_void,
    async_block: *mut XAsyncBlock,
) -> HResult {
    if async_block.is_null() {
        return E_POINTER;
    }
    unsafe { crate::xasync::finish_generic(async_block) }
}

macro_rules! async_show {
    ($begin:ident, $result:ident) => {
        unsafe extern "system" fn $begin(
            _this: *mut c_void,
            async_block: *mut XAsyncBlock,
        ) -> HResult {
            unsafe { begin_show(core::ptr::null_mut(), async_block) }
        }

        unsafe extern "system" fn $result(
            _this: *mut c_void,
            async_block: *mut XAsyncBlock,
        ) -> HResult {
            unsafe { finish_show(core::ptr::null_mut(), async_block) }
        }
    };
}

async_show!(show_message_dialog_async, show_message_dialog_result);
async_show!(show_send_game_invite_async, show_send_game_invite_result);
async_show!(
    show_player_profile_card_async,
    show_player_profile_card_result
);
async_show!(show_achievements_async, show_achievements_result);
async_show!(show_error_dialog_async, show_error_dialog_result);
async_show!(
    show_multiplayer_activity_game_invite_async,
    show_multiplayer_activity_game_invite_result
);
async_show!(show_state_share_async, show_state_share_result);

unsafe extern "system" fn show_player_picker_async(
    _this: *mut c_void,
    async_block: *mut XAsyncBlock,
) -> HResult {
    unsafe { begin_show(core::ptr::null_mut(), async_block) }
}

unsafe extern "system" fn show_text_entry_async(
    _this: *mut c_void,
    async_block: *mut XAsyncBlock,
) -> HResult {
    unsafe { begin_show(core::ptr::null_mut(), async_block) }
}

unsafe extern "system" fn show_web_authentication_async(
    _this: *mut c_void,
    async_block: *mut XAsyncBlock,
) -> HResult {
    unsafe { begin_show(core::ptr::null_mut(), async_block) }
}

unsafe extern "system" fn show_player_picker_result_count(
    _this: *mut c_void,
    async_block: *mut XAsyncBlock,
    result_players_count: *mut u32,
) -> HResult {
    if async_block.is_null() || result_players_count.is_null() {
        return E_POINTER;
    }
    let status = unsafe { crate::xasync::finish_generic(async_block) };
    if status < 0 {
        return status;
    }
    unsafe { result_players_count.write(0) };
    S_OK
}

unsafe extern "system" fn show_player_picker_result_data(
    _this: *mut c_void,
    async_block: *mut XAsyncBlock,
    _result_players_count: u32,
    _result_players: *mut u64,
    result_players_used: *mut u32,
) -> HResult {
    if async_block.is_null() {
        return E_POINTER;
    }
    let status = unsafe { crate::xasync::finish_generic(async_block) };
    if status < 0 {
        return status;
    }
    if !result_players_used.is_null() {
        unsafe { result_players_used.write(0) };
    }
    S_OK
}

unsafe extern "system" fn show_text_entry_result_size(
    _this: *mut c_void,
    async_block: *mut XAsyncBlock,
    result_text_buffer_size: *mut u32,
) -> HResult {
    if async_block.is_null() || result_text_buffer_size.is_null() {
        return E_POINTER;
    }
    let status = unsafe { crate::xasync::finish_generic(async_block) };
    if status < 0 {
        return status;
    }
    unsafe { result_text_buffer_size.write(1) };
    S_OK
}

unsafe extern "system" fn show_text_entry_result_buffer(
    _this: *mut c_void,
    async_block: *mut XAsyncBlock,
    result_text_buffer_size: u32,
    result_text_buffer: *mut c_char,
    result_text_buffer_used: *mut u32,
) -> HResult {
    if async_block.is_null() {
        return E_POINTER;
    }
    let status = unsafe { crate::xasync::finish_generic(async_block) };
    if status < 0 {
        return status;
    }
    if result_text_buffer.is_null() || result_text_buffer_size < 1 {
        return E_NOT_SUFFICIENT_BUFFER;
    }
    unsafe { result_text_buffer.write(0) };
    if !result_text_buffer_used.is_null() {
        unsafe { result_text_buffer_used.write(1) };
    }
    S_OK
}

unsafe extern "system" fn show_web_authentication_result_size(
    _this: *mut c_void,
    async_block: *mut XAsyncBlock,
    buffer_size: *mut usize,
) -> HResult {
    if async_block.is_null() || buffer_size.is_null() {
        return E_POINTER;
    }
    let status = unsafe { crate::xasync::finish_generic(async_block) };
    if status < 0 {
        return status;
    }
    unsafe { buffer_size.write(WEB_AUTH_RESULT_SIZE) };
    S_OK
}

unsafe extern "system" fn show_web_authentication_result_data(
    _this: *mut c_void,
    async_block: *mut XAsyncBlock,
    buffer_size: usize,
    buffer: *mut c_void,
    ptr_to_buffer: *mut *mut WebAuthenticationResultData,
    buffer_used: *mut usize,
) -> HResult {
    if async_block.is_null() {
        return E_POINTER;
    }
    let status = unsafe { crate::xasync::finish_generic(async_block) };
    if status < 0 {
        return status;
    }
    if buffer.is_null() || buffer_size < WEB_AUTH_RESULT_SIZE {
        return E_NOT_SUFFICIENT_BUFFER;
    }
    let uri_ptr = unsafe { buffer.cast::<u8>().add(core::mem::size_of::<WebAuthenticationResultData>()) };
    unsafe {
        uri_ptr.write(0);
        buffer.cast::<WebAuthenticationResultData>().write(WebAuthenticationResultData {
            response_status: crate::abi::E_ABORT,
            response_completion_uri_size: 1,
            response_completion_uri: uri_ptr.cast::<c_char>(),
        });
    }
    if !ptr_to_buffer.is_null() {
        unsafe { ptr_to_buffer.write(buffer.cast::<WebAuthenticationResultData>()) };
    }
    if !buffer_used.is_null() {
        unsafe { buffer_used.write(WEB_AUTH_RESULT_SIZE) };
    }
    S_OK
}

unsafe extern "system" fn set_notification_position_hint(
    _this: *mut c_void,
    position: u32,
) -> HResult {
    if position > 5 { E_INVALIDARG } else { S_OK }
}

unsafe extern "system" fn text_entry_open(
    _this: *mut c_void,
    options: *const TextEntryOptions,
    max_length: u32,
    initial_text: *const c_char,
    initial_cursor_index: u32,
    handle: *mut *mut c_void,
) -> HResult {
    if options.is_null() || handle.is_null() {
        return E_POINTER;
    }
    let mut text = if initial_text.is_null() {
        String::new()
    } else {
        match unsafe { CStr::from_ptr(initial_text) }.to_str() {
            Ok(value) => value.to_string(),
            Err(_) => return E_INVALIDARG,
        }
    };
    if max_length > 0 && text.chars().count() > max_length as usize {
        text = text.chars().take(max_length as usize).collect();
    }
    let cursor = initial_cursor_index.min(text.chars().count() as u32);
    let token = NEXT_TEXT_ENTRY.fetch_add(1, Ordering::Relaxed);
    TEXT_ENTRIES
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .insert(token, TextEntry { text, cursor });
    unsafe { handle.write(token as usize as *mut c_void) };
    S_OK
}

unsafe extern "system" fn text_entry_close(_this: *mut c_void, handle: *mut c_void) -> HResult {
    let token = handle as usize as u64;
    let removed = TEXT_ENTRIES
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .remove(&token)
        .is_some();
    if removed { S_OK } else { E_INVALIDARG }
}

unsafe extern "system" fn text_entry_get_state(
    _this: *mut c_void,
    handle: *mut c_void,
    change_type: *mut u32,
    cursor_index: *mut u32,
    ime_clause_start_index: *mut u32,
    ime_clause_end_index: *mut u32,
    buffer_size: u32,
    buffer: *mut c_char,
) -> HResult {
    if change_type.is_null() {
        return E_POINTER;
    }
    let token = handle as usize as u64;
    let entries = TEXT_ENTRIES.lock().unwrap_or_else(|error| error.into_inner());
    let Some(entry) = entries.get(&token) else {
        return E_INVALIDARG;
    };
    let required = entry.text.len() + 1;
    if buffer.is_null() || (buffer_size as usize) < required {
        return E_NOT_SUFFICIENT_BUFFER;
    }
    unsafe {
        change_type.write(0);
        ptr::copy_nonoverlapping(entry.text.as_ptr(), buffer.cast::<u8>(), entry.text.len());
        buffer.add(entry.text.len()).write(0);
    }
    if !cursor_index.is_null() {
        unsafe { cursor_index.write(entry.cursor) };
    }
    if !ime_clause_start_index.is_null() {
        unsafe { ime_clause_start_index.write(0) };
    }
    if !ime_clause_end_index.is_null() {
        unsafe { ime_clause_end_index.write(0) };
    }
    S_OK
}

use core::ptr;

unsafe extern "system" fn text_entry_get_extents(
    _this: *mut c_void,
    handle: *mut c_void,
    extents: *mut TextEntryExtents,
) -> HResult {
    if extents.is_null() {
        return E_POINTER;
    }
    let token = handle as usize as u64;
    if !TEXT_ENTRIES
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .contains_key(&token)
    {
        return E_INVALIDARG;
    }
    unsafe {
        extents.write(TextEntryExtents {
            left: 0.0,
            top: 0.0,
            right: 0.0,
            bottom: 0.0,
        });
    }
    S_OK
}

unsafe extern "system" fn text_entry_update_position_hint(
    _this: *mut c_void,
    handle: *mut c_void,
    _position_hint: u32,
) -> HResult {
    let token = handle as usize as u64;
    if TEXT_ENTRIES
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .contains_key(&token)
    {
        S_OK
    } else {
        E_INVALIDARG
    }
}

unsafe extern "system" fn text_entry_update_visibility(
    _this: *mut c_void,
    handle: *mut c_void,
    _visibility_flags: u32,
) -> HResult {
    let token = handle as usize as u64;
    if TEXT_ENTRIES
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .contains_key(&token)
    {
        S_OK
    } else {
        E_INVALIDARG
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::CString;

    #[test]
    fn accepts_every_documented_interface_revision() {
        for iid in [
            IID_IUNKNOWN,
            IID_IXGAME_UI_IMPL,
            IID_IXGAME_UI_IMPL2,
            IID_IXGAME_UI_IMPL3,
            IID_IXGAME_UI_IMPL4,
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
    fn text_entry_round_trips_and_reports_buffer_size() {
        let options = TextEntryOptions {
            input_scope: 0,
            position_hint: 0,
            visibility_flags: 0,
        };
        let initial = CString::new("hello").unwrap();
        let mut handle = core::ptr::null_mut();
        assert_eq!(
            unsafe {
                text_entry_open(
                    core::ptr::null_mut(),
                    &options,
                    16,
                    initial.as_ptr(),
                    2,
                    &mut handle,
                )
            },
            S_OK
        );
        assert!(!handle.is_null());

        let mut change_type = 9;
        let mut cursor = 9;
        let mut buffer = [0i8; 16];
        assert_eq!(
            unsafe {
                text_entry_get_state(
                    core::ptr::null_mut(),
                    handle,
                    &mut change_type,
                    &mut cursor,
                    core::ptr::null_mut(),
                    core::ptr::null_mut(),
                    buffer.len() as u32,
                    buffer.as_mut_ptr(),
                )
            },
            S_OK
        );
        assert_eq!(change_type, 0);
        assert_eq!(cursor, 2);
        assert_eq!(
            unsafe { CStr::from_ptr(buffer.as_ptr()) }.to_str().unwrap(),
            "hello"
        );
        assert_eq!(
            unsafe { text_entry_close(core::ptr::null_mut(), handle) },
            S_OK
        );
    }

    #[test]
    fn vtable_size_matches_ixgameuiimpl4() {
        let vtable = VTABLE.get_or_init(|| GameUiVtable { slots: [0; 51] });
        assert_eq!(core::mem::size_of_val(vtable), 51 * 8);
    }
}
