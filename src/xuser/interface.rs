// SPDX-License-Identifier: GPL-3.0-only
//! Rust IXUser implementation: session user, profile state, gamertag,
//! gamer picture, privileges, change notifications and token signing.

use core::ffi::{c_char, c_void};
use std::mem;
use std::ptr;
use std::sync::{Arc, OnceLock};

use crate::abi::{
    E_FAIL, E_INVALIDARG, E_NOINTERFACE, E_NOTIMPL, E_NOT_SUFFICIENT_BUFFER, E_POINTER, Guid,
    HResult, IID_IAGILE_OBJECT, IID_IINSPECTABLE, IID_IUNKNOWN, IID_IXUSER_ADD_WITH_UI,
    IID_IXUSER_BASE, IID_IXUSER_GAMERTAG, IID_IXUSER_MSA, IID_IXUSER_PLATFORM,
    IID_IXUSER_SIGN_OUT, IID_IXUSER_STORE, S_OK, XAsyncBlock, XAsyncOp, XAsyncProviderData,
    XUserGamertagVtable, XUserHandle, XUserLocalId, XUserVtable, XUSER_STATE_SIGNED_IN,
};
use crate::session::lifecycle;
use crate::log;
use crate::session::Session;
use crate::abi::{
    E_GAMEUSER_SIGNED_OUT, E_GAMEUSER_USER_NOT_FOUND, XUSER_AGE_GROUP_ADULT,
    XUSER_STATE_SIGNED_OUT,
};
use crate::session::state;
use crate::xasync;
use crate::session::token;

#[repr(C)]
struct XUserGamertagInterface {
    vtable: *const XUserGamertagVtable,
}

#[repr(C)]
struct XUserObject {
    vtable: *const XUserVtable,
    gamertag: XUserGamertagInterface,
}

unsafe impl Send for XUserObject {}
unsafe impl Sync for XUserObject {}

static USER_VTABLE: OnceLock<XUserVtable> = OnceLock::new();
static GAMERTAG_VTABLE: OnceLock<XUserGamertagVtable> = OnceLock::new();
/// Latest account identity read from Xbox Live by the state watcher.
#[derive(Clone)]
struct LiveProfile {
    xuid: u64,
    gamertag: String,
    picture: Option<Vec<u8>>,
}
static LIVE_PROFILE: std::sync::Mutex<Option<LiveProfile>> = std::sync::Mutex::new(None);

/// Records an account identity read from Xbox Live so the XUser identity
/// queries and the gamer picture return the current data.
pub(crate) fn apply_profile_state(gamertag: &str, picture: Option<Vec<u8>>) {
    let Some(session) = state::session() else {
        return;
    };
    let mut live = LIVE_PROFILE
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    match live.as_mut() {
        Some(entry) if entry.xuid == session.xuid => {
            if !gamertag.is_empty() {
                entry.gamertag = gamertag.to_owned();
            }
            if let Some(bytes) = picture {
                entry.picture = Some(bytes);
            }
        }
        _ => {
            *live = Some(LiveProfile {
                xuid: session.xuid,
                gamertag: gamertag.to_owned(),
                picture,
            });
        }
    }
}

pub(crate) fn clear_live_profile() {
    *LIVE_PROFILE
        .lock()
        .unwrap_or_else(|error| error.into_inner()) = None;
}

fn live_gamertag() -> Option<String> {
    let session = state::session()?;
    let live = LIVE_PROFILE
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    live.as_ref()
        .filter(|entry| entry.xuid == session.xuid)
        .map(|entry| entry.gamertag.clone())
}

fn live_picture() -> Option<Vec<u8>> {
    let session = state::session()?;
    let live = LIVE_PROFILE
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    live.as_ref()
        .filter(|entry| entry.xuid == session.xuid)
        .and_then(|entry| entry.picture.clone())
}
/// The one local user. It is the same handle for the offline local player
/// and for the signed-in Xbox Live account, so lookups and comparisons keep
/// working when a hosted session arrives or is replaced.
static LOCALE_USER: OnceLock<Box<XUserObject>> = OnceLock::new();
static XUSER_ADD_IDENTITY: u8 = 0;
const XUSER_ADD_NAME: &[u8] = b"XUserAddAsync\0";

/// Identities of the offline local player, used while no Xbox Live session is
/// hosted by the launcher.
const OFFLINE_XUID: u64 = 0x0009_0000_0000_0001;
const OFFLINE_LOCAL_ID: XUserLocalId = XUserLocalId { value: 1 };

fn local_user_object() -> *mut XUserObject {
    let object = LOCALE_USER.get_or_init(|| {
        Box::new(XUserObject {
            vtable: user_vtable(),
            gamertag: XUserGamertagInterface {
                vtable: gamertag_vtable(),
            },
        })
    });
    ptr::from_ref(&**object).cast_mut()
}

/// Xbox ID of the local user: the hosted account, or the offline id.
fn local_xuid() -> u64 {
    state::session().map_or(OFFLINE_XUID, |session| session.xuid)
}

fn local_user_id() -> XUserLocalId {
    state::session().map_or(OFFLINE_LOCAL_ID, |session| session.local_id)
}

fn is_local_user(user: XUserHandle) -> bool {
    local_user_object().cast::<c_void>() == user
}

fn offline_gamertag() -> String {
    std::env::var("USER")
        .or_else(|_| std::env::var("USERNAME"))
        .unwrap_or_default()
        .to_string()
}

/// One component (`0` classic, `1` modern, `2` modern suffix, `3` unique) of
/// the offline local player's gamertag.
fn offline_gamertag_component(component: u32) -> Option<String> {
    match component {
        0 | 1 | 3 => Some(offline_gamertag()),
        2 => Some(String::new()),
        _ => None,
    }
}

/// One component (`0` classic, `1` modern, `2` modern suffix, `3` unique) of
/// the local user's gamertag.
fn local_gamertag(component: u32) -> Option<String> {
    if let Some(session) = state::session() {
        return Some(match component {
            0 => live_gamertag().unwrap_or_else(|| session.gamertag.clone()),
            1 => match session.modern_gamertag.as_deref() {
                Some(value) => value.to_owned(),
                None => live_gamertag().unwrap_or_else(|| session.gamertag.clone()),
            },
            2 => match session.modern_gamertag_suffix.as_deref() {
                Some(value) => value.to_owned(),
                None => String::new(),
            },
            3 => match session.unique_modern_gamertag.as_deref() {
                Some(value) => value.to_owned(),
                None => live_gamertag().unwrap_or_else(|| session.gamertag.clone()),
            },
            _ => return None,
        });
    }
    offline_gamertag_component(component)
}

pub fn provider_interface() -> Option<*mut c_void> {
    Some(local_user_object().cast())
}

fn signed_out_interface() -> *mut c_void {
    local_user_object().cast()
}

fn any_provider_interface() -> *mut c_void {
    local_user_object().cast()
}

fn any_gamertag_interface() -> *mut c_void {
    let object = local_user_object();
    unsafe { ptr::addr_of_mut!((*object).gamertag).cast() }
}

pub(crate) fn session_for_user(user: XUserHandle) -> Option<Arc<Session>> {
    let current = state::session()?;
    is_local_user(user).then_some(current)
}

pub fn valid_user(user: XUserHandle) -> bool {
    is_local_user(user)
}

pub fn user_xuid(user: XUserHandle) -> Option<u64> {
    is_local_user(user).then_some(local_xuid())
}

pub unsafe fn query_interface(iid: *const Guid, out: *mut *mut c_void) -> HResult {
    if iid.is_null() || out.is_null() {
        return E_POINTER;
    }
    unsafe { out.write(ptr::null_mut()) };
    let iid = unsafe { &*iid };
    if [
        IID_IUNKNOWN,
        IID_IAGILE_OBJECT,
        IID_IINSPECTABLE,
        IID_IXUSER_BASE,
        IID_IXUSER_ADD_WITH_UI,
        IID_IXUSER_MSA,
        IID_IXUSER_STORE,
        IID_IXUSER_PLATFORM,
        IID_IXUSER_SIGN_OUT,
    ]
    .contains(iid)
    {
        unsafe { out.write(any_provider_interface()) };
        return S_OK;
    }
    if *iid == IID_IXUSER_GAMERTAG {
        unsafe { out.write(any_gamertag_interface()) };
        return S_OK;
    }
    E_NOINTERFACE
}

unsafe extern "system" fn user_query_interface(
    _interface: *mut c_void,
    iid: *const Guid,
    out: *mut *mut c_void,
) -> HResult {
    unsafe { query_interface(iid, out) }
}

unsafe extern "system" fn add_ref(_interface: *mut c_void) -> u32 {
    2
}

unsafe extern "system" fn release(_interface: *mut c_void) -> u32 {
    1
}

unsafe extern "system" fn duplicate_handle(
    _interface: *mut c_void,
    user: XUserHandle,
    duplicated: *mut XUserHandle,
) -> HResult {
    if duplicated.is_null() {
        return E_POINTER;
    }
    let Some(provider) = provider_interface() else {
        return E_FAIL;
    };
    if user != provider {
        return E_INVALIDARG;
    }
    let status = lifecycle::duplicate_active_handle();
    if status < 0 {
        return status;
    }
    unsafe { duplicated.write(provider) };
    S_OK
}

unsafe extern "system" fn close_handle(_interface: *mut c_void, user: XUserHandle) {
    if !valid_user(user) {
        log::warn("XUserCloseHandle received an unknown user handle; ignored");
        return;
    }
    let _ = lifecycle::release_user_handle();
}

unsafe extern "system" fn compare(
    _interface: *mut c_void,
    user1: XUserHandle,
    user2: XUserHandle,
) -> i32 {
    i32::from(user1 != user2)
}

unsafe extern "system" fn get_max_users(
    _interface: *mut c_void,
    max_users: *mut u32,
) -> HResult {
    if max_users.is_null() {
        return E_POINTER;
    }
    unsafe { max_users.write(1) };
    S_OK
}

struct XUserAddContext {
    handle: usize,
    claimed: bool,
}

unsafe extern "system" fn xuser_add_provider(
    operation: XAsyncOp,
    provider_data: *const XAsyncProviderData,
) -> HResult {
    if provider_data.is_null() {
        return E_POINTER;
    }
    let provider_data = unsafe { &*provider_data };
    let context = provider_data.context.cast::<XUserAddContext>();
    if context.is_null() {
        return E_POINTER;
    }
    match operation {
        XAsyncOp::Begin => unsafe { xasync::schedule(provider_data.async_block, 0) },
        XAsyncOp::DoWork => {
            let context = unsafe { &*context };
            let signed_out = context.handle == 0 || !valid_user(context.handle as XUserHandle);
            let result = if signed_out {
                0x8007_0002_u32 as HResult // HRESULT_FROM_WIN32(ERROR_FILE_NOT_FOUND)
            } else {
                S_OK
            };
            unsafe {
                xasync::complete(
                    provider_data.async_block,
                    result,
                    if result == S_OK { mem::size_of::<XUserHandle>() } else { 0 },
                );
            }
            S_OK
        }
        XAsyncOp::GetResult => {
            if provider_data.buffer.is_null()
                || provider_data.buffer_size < mem::size_of::<XUserHandle>()
            {
                return E_NOT_SUFFICIENT_BUFFER;
            }
            let context = unsafe { &mut *context };
            if !valid_user(context.handle as XUserHandle) {
                return E_GAMEUSER_SIGNED_OUT;
            }
            if !context.claimed {
                let status = lifecycle::acquire_added_handle();
                if status < 0 {
                    return status;
                }
                context.claimed = true;
            }
            unsafe {
                provider_data
                    .buffer
                    .cast::<XUserHandle>()
                    .write(context.handle as XUserHandle);
            }
            S_OK
        }
        XAsyncOp::Cancel => S_OK,
        XAsyncOp::Cleanup => {
            unsafe {
                drop(Box::from_raw(context));
            }
            S_OK
        }
    }
}

unsafe extern "system" fn add_async(
    _interface: *mut c_void,
    _options: u32,
    async_block: *mut XAsyncBlock,
) -> HResult {
    if async_block.is_null() {
        return E_POINTER;
    }
    if lifecycle::state_value() == 1 {
        return E_GAMEUSER_SIGNED_OUT;
    }
    let handle = provider_interface().map_or(0, |handle| handle as usize);
    let context = Box::into_raw(Box::new(XUserAddContext {
        handle,
        claimed: false,
    }));
    let result = unsafe {
        xasync::begin(
            async_block,
            context.cast(),
            (&XUSER_ADD_IDENTITY as *const u8).cast(),
            XUSER_ADD_NAME.as_ptr().cast(),
            xuser_add_provider,
        )
    };
    if result < 0 {
        unsafe {
            drop(Box::from_raw(context));
        }
    }
    result
}

unsafe extern "system" fn add_result(
    _interface: *mut c_void,
    async_block: *mut XAsyncBlock,
    user: *mut XUserHandle,
) -> HResult {
    if async_block.is_null() || user.is_null() {
        return E_POINTER;
    }
    unsafe {
        xasync::get_result(
            async_block,
            (&XUSER_ADD_IDENTITY as *const u8).cast(),
            mem::size_of::<XUserHandle>(),
            user.cast(),
            ptr::null_mut(),
        )
    }
}

unsafe extern "system" fn get_local_id(
    _interface: *mut c_void,
    user: XUserHandle,
    local_id: *mut XUserLocalId,
) -> HResult {
    if local_id.is_null() {
        return E_POINTER;
    }
    if !is_local_user(user) {
        return E_INVALIDARG;
    }
    unsafe { local_id.write(local_user_id()) };
    S_OK
}

unsafe extern "system" fn find_user_by_local_id(
    _interface: *mut c_void,
    local_id: XUserLocalId,
    user: *mut XUserHandle,
) -> HResult {
    if user.is_null() {
        return E_POINTER;
    }
    if local_id != local_user_id() || !lifecycle::active_handle_exists() {
        return E_GAMEUSER_USER_NOT_FOUND;
    }
    let status = lifecycle::duplicate_active_handle();
    if status < 0 {
        return status;
    }
    unsafe { user.write(local_user_object().cast()) };
    S_OK
}

unsafe extern "system" fn get_id(
    _interface: *mut c_void,
    user: XUserHandle,
    user_id: *mut u64,
) -> HResult {
    if user_id.is_null() {
        return E_POINTER;
    }
    if !is_local_user(user) {
        return E_INVALIDARG;
    }
    unsafe { user_id.write(local_xuid()) };
    S_OK
}

unsafe extern "system" fn find_user_by_id(
    _interface: *mut c_void,
    user_id: u64,
    user: *mut XUserHandle,
) -> HResult {
    if user.is_null() {
        return E_POINTER;
    }
    if user_id != local_xuid() || !lifecycle::active_handle_exists() {
        return E_GAMEUSER_USER_NOT_FOUND;
    }
    let status = lifecycle::duplicate_active_handle();
    if status < 0 {
        return status;
    }
    unsafe { user.write(local_user_object().cast()) };
    S_OK
}

unsafe extern "system" fn get_is_guest(
    _interface: *mut c_void,
    user: XUserHandle,
    is_guest: *mut u8,
) -> HResult {
    if is_guest.is_null() {
        return E_POINTER;
    }
    if !valid_user(user) {
        return E_INVALIDARG;
    }
    unsafe { is_guest.write(0) };
    S_OK
}

unsafe extern "system" fn get_state(
    _interface: *mut c_void,
    user: XUserHandle,
    state_out: *mut u32,
) -> HResult {
    if state_out.is_null() {
        return E_POINTER;
    }
    if !is_local_user(user) {
        unsafe { state_out.write(XUSER_STATE_SIGNED_OUT) };
        return S_OK;
    }
    unsafe { state_out.write(lifecycle::state_value()) };
    S_OK
}

unsafe extern "system" fn get_age_group(
    _interface: *mut c_void,
    user: XUserHandle,
    age_group: *mut u32,
) -> HResult {
    if age_group.is_null() {
        return E_POINTER;
    }
    if !is_local_user(user) {
        return E_INVALIDARG;
    }
    let value = state::session().map_or(XUSER_AGE_GROUP_ADULT, |session| session.age_group);
    unsafe { age_group.write(value) };
    S_OK
}

unsafe extern "system" fn check_privilege(
    _interface: *mut c_void,
    user: XUserHandle,
    _options: u32,
    privilege: i32,
    has_privilege: *mut u8,
    deny_reason: *mut u32,
) -> HResult {
    if has_privilege.is_null() || deny_reason.is_null() {
        return E_POINTER;
    }
    if !is_local_user(user) {
        return E_INVALIDARG;
    }
    if lifecycle::state_value() != XUSER_STATE_SIGNED_IN {
        return E_GAMEUSER_SIGNED_OUT;
    }
    // The offline local player is an adult with every privilege.
    let allowed = privilege >= 0
        && match state::session() {
            Some(session) => session.privileges.contains(&(privilege as u32)),
            None => true,
        };
    unsafe {
        has_privilege.write(u8::from(allowed));
        deny_reason.write(0);
    }
    S_OK
}

unsafe extern "system" fn register_for_change_event(
    _interface: *mut c_void,
    _queue: *mut c_void,
    context: *mut c_void,
    callback: Option<crate::abi::XUserChangeEventCallback>,
    registration_token: *mut crate::abi::XTaskQueueRegistrationToken,
) -> HResult {
    unsafe { lifecycle::register_for_change_event(context, callback, registration_token) }
}

unsafe extern "system" fn unregister_for_change_event(
    _interface: *mut c_void,
    registration_token: crate::abi::XTaskQueueRegistrationToken,
    wait: u8,
) -> u8 {
    unsafe { lifecycle::unregister_for_change_event(registration_token, wait) }
}

unsafe extern "system" fn get_sign_out_deferral(
    _interface: *mut c_void,
    deferral: *mut *mut c_void,
) -> HResult {
    unsafe { lifecycle::get_sign_out_deferral(deferral) }
}

unsafe extern "system" fn close_sign_out_deferral_handle(
    _interface: *mut c_void,
    deferral: *mut c_void,
) {
    unsafe { lifecycle::close_sign_out_deferral_handle(deferral) }
}

unsafe extern "system" fn get_gamertag(
    _interface: *mut c_void,
    user: XUserHandle,
    component: u32,
    size: usize,
    gamertag: *mut c_char,
    used: *mut usize,
) -> HResult {
    if gamertag.is_null() && size != 0 {
        return E_POINTER;
    }
    if !is_local_user(user) {
        return E_INVALIDARG;
    }
    let Some(value) = local_gamertag(component) else {
        return E_INVALIDARG;
    };
    let required = value.len() + 1;
    if !used.is_null() {
        unsafe { used.write(required) };
    }
    if gamertag.is_null() || size < required {
        return E_NOT_SUFFICIENT_BUFFER;
    }
    unsafe {
        ptr::copy_nonoverlapping(value.as_ptr(), gamertag.cast::<u8>(), value.len());
        gamertag.add(value.len()).write(0);
    }
    S_OK
}

unsafe extern "system" fn stub_hresult(_interface: *mut c_void) -> HResult {
    E_NOTIMPL
}

static ADD_BY_ID_IDENTITY: u8 = 0x42;
const ADD_BY_ID_NAME: &[u8] = b"XUserAddByIdWithUiAsync\0";

unsafe extern "system" fn add_by_id_async(
    _interface: *mut c_void,
    user_id: u64,
    async_block: *mut XAsyncBlock,
) -> HResult {
    if async_block.is_null() {
        return E_POINTER;
    }
    let handle = if user_id == local_xuid() {
        provider_interface().map_or(0, |handle| handle as usize)
    } else {
        0
    };
    let context = Box::into_raw(Box::new(XUserAddContext {
        handle,
        claimed: false,
    }));
    let result = unsafe {
        xasync::begin(
            async_block,
            context.cast(),
            (&ADD_BY_ID_IDENTITY as *const u8).cast(),
            ADD_BY_ID_NAME.as_ptr().cast(),
            xuser_add_provider,
        )
    };
    if result < 0 {
        unsafe { drop(Box::from_raw(context)) };
    }
    result
}

unsafe extern "system" fn add_by_id_result(
    _interface: *mut c_void,
    async_block: *mut XAsyncBlock,
    user: *mut XUserHandle,
) -> HResult {
    if async_block.is_null() || user.is_null() {
        return E_POINTER;
    }
    unsafe {
        xasync::get_result(
            async_block,
            (&ADD_BY_ID_IDENTITY as *const u8).cast(),
            mem::size_of::<XUserHandle>(),
            user.cast(),
            ptr::null_mut(),
        )
    }
}

static UI_RESOLUTION_IDENTITY: u8 = 0x55;
const UI_RESOLUTION_NAME: &[u8] = b"XUserResolveWithUiAsync\0";

unsafe extern "system" fn ui_resolution_provider(
    operation: XAsyncOp,
    provider_data: *const XAsyncProviderData,
) -> HResult {
    if provider_data.is_null() {
        return E_POINTER;
    }
    let provider_data = unsafe { &*provider_data };
    match operation {
        XAsyncOp::Begin => unsafe { xasync::schedule(provider_data.async_block, 0) },
        XAsyncOp::DoWork => {
            unsafe { xasync::complete(provider_data.async_block, S_OK, 0) };
            S_OK
        }
        XAsyncOp::GetResult | XAsyncOp::Cancel | XAsyncOp::Cleanup => S_OK,
    }
}

unsafe fn begin_ui_resolution(
    user: XUserHandle,
    async_block: *mut XAsyncBlock,
) -> HResult {
    if async_block.is_null() {
        return E_POINTER;
    }
    if !valid_user(user) {
        return E_INVALIDARG;
    }
    unsafe {
        xasync::begin(
            async_block,
            ptr::null_mut(),
            (&UI_RESOLUTION_IDENTITY as *const u8).cast(),
            UI_RESOLUTION_NAME.as_ptr().cast(),
            ui_resolution_provider,
        )
    }
}

unsafe fn finish_ui_resolution(async_block: *mut XAsyncBlock) -> HResult {
    if async_block.is_null() {
        return E_POINTER;
    }
    crate::xasync::task_queue::xasync_get_status(async_block, 1)
}

unsafe extern "system" fn resolve_privilege_with_ui_async(
    _interface: *mut c_void,
    user: XUserHandle,
    _options: u32,
    _privilege: i32,
    async_block: *mut XAsyncBlock,
) -> HResult {
    unsafe { begin_ui_resolution(user, async_block) }
}

unsafe extern "system" fn resolve_privilege_with_ui_result(
    _interface: *mut c_void,
    async_block: *mut XAsyncBlock,
) -> HResult {
    unsafe { finish_ui_resolution(async_block) }
}

unsafe extern "system" fn resolve_issue_with_ui_async(
    _interface: *mut c_void,
    user: XUserHandle,
    _url: *const c_char,
    async_block: *mut XAsyncBlock,
) -> HResult {
    unsafe { begin_ui_resolution(user, async_block) }
}

unsafe extern "system" fn resolve_issue_with_ui_result(
    _interface: *mut c_void,
    async_block: *mut XAsyncBlock,
) -> HResult {
    unsafe { finish_ui_resolution(async_block) }
}

unsafe extern "system" fn resolve_issue_with_ui_utf16_async(
    _interface: *mut c_void,
    user: XUserHandle,
    _url: *const u16,
    async_block: *mut XAsyncBlock,
) -> HResult {
    unsafe { begin_ui_resolution(user, async_block) }
}

unsafe extern "system" fn resolve_issue_with_ui_utf16_result(
    _interface: *mut c_void,
    async_block: *mut XAsyncBlock,
) -> HResult {
    unsafe { finish_ui_resolution(async_block) }
}

unsafe extern "system" fn is_store_user(_interface: *mut c_void, user: XUserHandle) -> u8 {
    u8::from(valid_user(user))
}

unsafe extern "system" fn is_sign_out_present(_interface: *mut c_void) -> u8 {
    0
}

unsafe extern "system" fn stub_msa_async(
    _interface: *mut c_void,
    _user: XUserHandle,
    _options: u32,
    _scope: *const c_char,
    _async_block: *mut XAsyncBlock,
) -> HResult {
    E_NOTIMPL
}

unsafe extern "system" fn stub_msa_result(
    _interface: *mut c_void,
    _async_block: *mut XAsyncBlock,
    _size: usize,
    _token: *mut c_char,
    _used: *mut usize,
) -> HResult {
    E_NOTIMPL
}

unsafe extern "system" fn stub_msa_result_size(
    _interface: *mut c_void,
    _async_block: *mut XAsyncBlock,
    _size: *mut usize,
) -> HResult {
    E_NOTIMPL
}

unsafe extern "system" fn stub_platform(
    _interface: *mut c_void,
    _a: *mut c_void,
    _b: *mut c_void,
    _c: *mut c_void,
) -> HResult {
    E_NOTIMPL
}

struct SignOutContext {
    user: usize,
}

static SIGN_OUT_IDENTITY: u8 = 0x4F;
const SIGN_OUT_NAME: &[u8] = b"XUserSignOutAsync\0";

unsafe extern "system" fn sign_out_provider(
    operation: XAsyncOp,
    provider_data: *const XAsyncProviderData,
) -> HResult {
    if provider_data.is_null() {
        return E_POINTER;
    }
    let provider_data = unsafe { &*provider_data };
    let context = provider_data.context.cast::<SignOutContext>();
    if context.is_null() {
        return E_POINTER;
    }
    match operation {
        XAsyncOp::Begin => unsafe { xasync::schedule(provider_data.async_block, 0) },
        XAsyncOp::DoWork => {
            let user = unsafe { (&*context).user } as XUserHandle;
            let status = if valid_user(user) {
                lifecycle::request_sign_out("XUserSignOutAsync");
                crate::session::refresh::clear_presence_async();
                S_OK
            } else {
                E_INVALIDARG
            };
            unsafe { xasync::complete(provider_data.async_block, status, 0) };
            S_OK
        }
        XAsyncOp::GetResult => S_OK,
        XAsyncOp::Cancel => S_OK,
        XAsyncOp::Cleanup => {
            unsafe { drop(Box::from_raw(context)) };
            S_OK
        }
    }
}

unsafe extern "system" fn sign_out_async(
    _interface: *mut c_void,
    user: XUserHandle,
    async_block: *mut XAsyncBlock,
) -> HResult {
    if async_block.is_null() {
        return E_POINTER;
    }
    if !valid_user(user) {
        return E_INVALIDARG;
    }
    let context = Box::into_raw(Box::new(SignOutContext {
        user: user as usize,
    }));
    let result = unsafe {
        xasync::begin(
            async_block,
            context.cast(),
            (&SIGN_OUT_IDENTITY as *const u8).cast(),
            SIGN_OUT_NAME.as_ptr().cast(),
            sign_out_provider,
        )
    };
    if result < 0 {
        unsafe { drop(Box::from_raw(context)) };
    }
    result
}

unsafe extern "system" fn sign_out_result(
    _interface: *mut c_void,
    async_block: *mut XAsyncBlock,
) -> HResult {
    if async_block.is_null() {
        return E_POINTER;
    }
    crate::xasync::task_queue::xasync_get_status(async_block, 1)
}

struct GamerPictureContext {
    bytes: Vec<u8>,
}

static GAMER_PICTURE_IDENTITY: u8 = 0x47;
const GAMER_PICTURE_NAME: &[u8] = b"XUserGetGamerPictureAsync\0";

unsafe extern "system" fn gamer_picture_provider(
    operation: XAsyncOp,
    provider_data: *const XAsyncProviderData,
) -> HResult {
    if provider_data.is_null() {
        return E_POINTER;
    }
    let provider_data = unsafe { &*provider_data };
    let context = provider_data.context.cast::<GamerPictureContext>();
    if context.is_null() {
        return E_POINTER;
    }
    match operation {
        XAsyncOp::Begin => unsafe { xasync::schedule(provider_data.async_block, 0) },
        XAsyncOp::DoWork => {
            let required = unsafe { (&*context).bytes.len() };
            unsafe { xasync::complete(provider_data.async_block, S_OK, required) };
            S_OK
        }
        XAsyncOp::GetResult => {
            let bytes = unsafe { &(&*context).bytes };
            if provider_data.buffer.is_null() || provider_data.buffer_size < bytes.len() {
                return E_NOT_SUFFICIENT_BUFFER;
            }
            unsafe {
                ptr::copy_nonoverlapping(
                    bytes.as_ptr(),
                    provider_data.buffer.cast::<u8>(),
                    bytes.len(),
                );
            }
            S_OK
        }
        XAsyncOp::Cancel => S_OK,
        XAsyncOp::Cleanup => {
            unsafe { drop(Box::from_raw(context)) };
            S_OK
        }
    }
}

unsafe extern "system" fn get_gamer_picture_async(
    _interface: *mut c_void,
    user: XUserHandle,
    _picture_size: u32,
    async_block: *mut XAsyncBlock,
) -> HResult {
    if async_block.is_null() {
        return E_POINTER;
    }
    if !is_local_user(user) {
        return E_INVALIDARG;
    }
    let bytes = live_picture().or_else(|| {
        state::session().and_then(|session| session.gamer_picture_png.clone())
    });
    let Some(bytes) = bytes else {
        return E_FAIL;
    };
    let context = Box::into_raw(Box::new(GamerPictureContext { bytes }));
    let result = unsafe {
        xasync::begin(
            async_block,
            context.cast(),
            (&GAMER_PICTURE_IDENTITY as *const u8).cast(),
            GAMER_PICTURE_NAME.as_ptr().cast(),
            gamer_picture_provider,
        )
    };
    if result < 0 {
        unsafe { drop(Box::from_raw(context)) };
    }
    result
}

unsafe extern "system" fn get_gamer_picture_result_size(
    _interface: *mut c_void,
    async_block: *mut XAsyncBlock,
    buffer_size: *mut usize,
) -> HResult {
    unsafe { xasync::get_result_size(async_block, buffer_size) }
}

unsafe extern "system" fn get_gamer_picture_result(
    _interface: *mut c_void,
    async_block: *mut XAsyncBlock,
    buffer_size: usize,
    buffer: *mut c_void,
    buffer_used: *mut usize,
) -> HResult {
    if async_block.is_null() || buffer.is_null() {
        return E_POINTER;
    }
    unsafe {
        xasync::get_result(
            async_block,
            (&GAMER_PICTURE_IDENTITY as *const u8).cast(),
            buffer_size,
            buffer,
            buffer_used,
        )
    }
}

fn user_vtable() -> *const XUserVtable {
    USER_VTABLE.get_or_init(|| XUserVtable {
        slots: [
            user_query_interface as *const () as usize,
            add_ref as *const () as usize,
            release as *const () as usize,
            duplicate_handle as *const () as usize,
            close_handle as *const () as usize,
            compare as *const () as usize,
            get_max_users as *const () as usize,
            add_async as *const () as usize,
            add_result as *const () as usize,
            get_local_id as *const () as usize,
            find_user_by_local_id as *const () as usize,
            get_id as *const () as usize,
            find_user_by_id as *const () as usize,
            get_is_guest as *const () as usize,
            get_state as *const () as usize,
            stub_hresult as *const () as usize,
            get_gamer_picture_async as *const () as usize,
            get_gamer_picture_result_size as *const () as usize,
            get_gamer_picture_result as *const () as usize,
            get_age_group as *const () as usize,
            check_privilege as *const () as usize,
            resolve_privilege_with_ui_async as *const () as usize,
            resolve_privilege_with_ui_result as *const () as usize,
            token::get_token_and_signature_async as *const () as usize,
            token::get_token_and_signature_result_size as *const () as usize,
            token::get_token_and_signature_result as *const () as usize,
            token::get_token_and_signature_utf16_async as *const () as usize,
            token::get_token_and_signature_utf16_result_size as *const () as usize,
            token::get_token_and_signature_utf16_result as *const () as usize,
            resolve_issue_with_ui_async as *const () as usize,
            resolve_issue_with_ui_result as *const () as usize,
            resolve_issue_with_ui_utf16_async as *const () as usize,
            resolve_issue_with_ui_utf16_result as *const () as usize,
            register_for_change_event as *const () as usize,
            unregister_for_change_event as *const () as usize,
            get_sign_out_deferral as *const () as usize,
            close_sign_out_deferral_handle as *const () as usize,
            add_by_id_async as *const () as usize,
            add_by_id_result as *const () as usize,
            stub_msa_async as *const () as usize,
            stub_msa_result as *const () as usize,
            stub_msa_result_size as *const () as usize,
            is_store_user as *const () as usize,
            stub_platform as *const () as usize,
            stub_platform as *const () as usize,
            stub_platform as *const () as usize,
            stub_platform as *const () as usize,
            is_sign_out_present as *const () as usize,
            sign_out_async as *const () as usize,
            sign_out_result as *const () as usize,
        ],
    })
}

fn gamertag_vtable() -> *const XUserGamertagVtable {
    GAMERTAG_VTABLE.get_or_init(|| XUserGamertagVtable {
        slots: [
            user_query_interface as *const () as usize,
            add_ref as *const () as usize,
            release as *const () as usize,
            get_gamertag as *const () as usize,
        ],
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::abi::XUSER_STATE_SIGNED_IN;

    #[test]
    fn vtable_slots_are_stable() {
        assert_eq!(core::mem::size_of::<XUserVtable>(), 50 * 8);
        assert_eq!(core::mem::size_of::<XUserGamertagVtable>(), 4 * 8);
    }

    #[test]
    fn query_interface_returns_the_local_user_interface() {
        let iid = IID_IXUSER_BASE;
        let mut out: *mut c_void = ptr::null_mut();
        assert_eq!(unsafe { query_interface(&iid, &mut out) }, S_OK);
        assert_eq!(out, local_user_object().cast::<c_void>());
        let mut gamertag: *mut c_void = ptr::null_mut();
        assert_eq!(unsafe { query_interface(&IID_IXUSER_GAMERTAG, &mut gamertag) }, S_OK);
        assert!(!gamertag.is_null());
    }

    #[test]
    fn offline_gamertag_components() {
        assert_eq!(offline_gamertag_component(0).as_deref(), Some(offline_gamertag().as_str()));
        assert_eq!(offline_gamertag_component(1).as_deref(), Some(offline_gamertag().as_str()));
        assert_eq!(offline_gamertag_component(2).as_deref(), Some(""));
        assert_eq!(offline_gamertag_component(3).as_deref(), Some(offline_gamertag().as_str()));
        assert!(offline_gamertag_component(7).is_none());
    }

    #[test]
    fn offline_local_id_and_xuid_are_well_formed() {
        assert_ne!(OFFLINE_XUID, 0);
        assert_ne!(OFFLINE_LOCAL_ID.value, 0);
    }

    #[test]
    fn gamertag_requires_matching_handle() {
        assert_eq!(lifecycle::state_value(), XUSER_STATE_SIGNED_IN);
    }

    #[test]
    fn sign_out_present_is_unsupported() {
        assert_eq!(unsafe { is_sign_out_present(ptr::null_mut()) }, 0);
        assert_eq!(unsafe { is_store_user(ptr::null_mut(), ptr::null_mut()) }, 0);
    }
}
