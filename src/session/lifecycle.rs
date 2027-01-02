// SPDX-License-Identifier: GPL-3.0-only
//! XUser lifecycle state, change-event registration and sign-out deferrals.

use core::ffi::c_void;
use std::cell::Cell;
use std::collections::HashMap;
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

pub use crate::abi::XUserChangeEventCallback;
use crate::abi::{
    E_FAIL, E_POINTER, E_GAMEUSER_DEFERRAL_NOT_AVAILABLE, E_GAMEUSER_SIGNED_OUT, HResult, S_OK,
    XTaskQueueRegistrationToken, XUSER_CHANGE_EVENT_SIGNED_IN_AGAIN,
    XUSER_CHANGE_EVENT_SIGNED_OUT, XUSER_CHANGE_EVENT_SIGNING_OUT, XUSER_STATE_SIGNED_IN,
    XUSER_STATE_SIGNED_OUT, XUSER_STATE_SIGNING_OUT,
};
use crate::log;
use crate::session::state;

struct ChangeRegistration {
    token: u64,
    context: usize,
    callback: XUserChangeEventCallback,
    active: AtomicBool,
    in_flight: Mutex<usize>,
    idle: Condvar,
}

impl ChangeRegistration {
    fn begin_callback(&self) -> bool {
        if !self.active.load(Ordering::Acquire) {
            return false;
        }
        let mut in_flight = self
            .in_flight
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if !self.active.load(Ordering::Acquire) {
            return false;
        }
        *in_flight = in_flight.saturating_add(1);
        true
    }

    fn finish_callback(self: &Arc<Self>) {
        let idle = {
            let mut in_flight = self
                .in_flight
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            *in_flight = in_flight.saturating_sub(1);
            let idle = *in_flight == 0;
            if idle {
                self.idle.notify_all();
            }
            idle
        };
        if idle && !self.active.load(Ordering::Acquire) {
            remove_registration_if_same(self.token, self);
        }
    }
}

#[repr(C)]
struct SignOutDeferral {
    marker: u64,
}

const DEFERRAL_MARKER: u64 = 0x424c_4f41_4445_5255;

static USER_STATE: AtomicU32 = AtomicU32::new(XUSER_STATE_SIGNED_IN);
static USER_HANDLE_COUNT: AtomicUsize = AtomicUsize::new(0);
static USER_WAS_ADDED: AtomicBool = AtomicBool::new(false);
static SIGNOUT_CALLBACKS_COMPLETE: AtomicBool = AtomicBool::new(true);
static SIGNOUT_DEFERRALS: AtomicUsize = AtomicUsize::new(0);
static NEXT_REGISTRATION_TOKEN: AtomicU64 = AtomicU64::new(1);
static CHANGE_REGISTRATIONS: OnceLock<Mutex<HashMap<u64, Arc<ChangeRegistration>>>> =
    OnceLock::new();
static SIGNOUT_WAIT: OnceLock<(Mutex<()>, Condvar)> = OnceLock::new();
static REPLACING_USER: AtomicBool = AtomicBool::new(false);
static PROCESS_SHUTDOWN_STARTED: AtomicBool = AtomicBool::new(false);
#[cfg(windows)]
static PROCESS_EXIT_HOOK: OnceLock<Result<(), String>> = OnceLock::new();
#[cfg(windows)]
static CRASH_HOOKS: OnceLock<Result<(), String>> = OnceLock::new();

thread_local! {
    static CURRENT_CALLBACK_TOKEN: Cell<u64> = const { Cell::new(0) };
}

fn registrations() -> &'static Mutex<HashMap<u64, Arc<ChangeRegistration>>> {
    CHANGE_REGISTRATIONS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn signout_wait() -> &'static (Mutex<()>, Condvar) {
    SIGNOUT_WAIT.get_or_init(|| (Mutex::new(()), Condvar::new()))
}

fn next_registration_token() -> u64 {
    loop {
        let token = NEXT_REGISTRATION_TOKEN.fetch_add(1, Ordering::Relaxed);
        if token != 0 {
            return token;
        }
    }
}

fn remove_registration_if_same(token: u64, registration: &Arc<ChangeRegistration>) {
    let mut entries = registrations()
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    if entries
        .get(&token)
        .is_some_and(|current| Arc::ptr_eq(current, registration))
    {
        entries.remove(&token);
    }
}

pub(crate) fn dispatch_change_event(event: u32) {
    let local_id = match state::session() {
        Some(session) => session.local_id,
        None => return,
    };
    let callbacks = {
        let entries = registrations()
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        entries
            .values()
            .filter(|entry| entry.active.load(Ordering::Acquire))
            .cloned()
            .collect::<Vec<_>>()
    };
    for registration in callbacks {
        if !registration.begin_callback() {
            continue;
        }
        let previous = CURRENT_CALLBACK_TOKEN.with(|current| current.replace(registration.token));
        unsafe {
            (registration.callback)(
                registration.context as *mut c_void,
                local_id,
                event,
            );
        }
        CURRENT_CALLBACK_TOKEN.with(|current| current.set(previous));
        registration.finish_callback();
    }
}

pub fn state_value() -> u32 {
    USER_STATE.load(Ordering::Acquire)
}

pub fn process_shutdown_started() -> bool {
    PROCESS_SHUTDOWN_STARTED.load(Ordering::Acquire)
}

/// Marks the process as exiting for crash cleanup without running title
/// sign-out callbacks (the crashing thread may hold game locks).
pub fn begin_crash_cleanup() -> bool {
    if PROCESS_SHUTDOWN_STARTED.swap(true, Ordering::AcqRel) {
        return false;
    }
    USER_STATE.store(XUSER_STATE_SIGNED_OUT, Ordering::Release);
    notify_shutdown_waiters();
    true
}

pub fn active_handle_exists() -> bool {
    state_value() == XUSER_STATE_SIGNED_IN
}

pub fn acquire_added_handle() -> HResult {
    if REPLACING_USER.load(Ordering::Acquire) {
        return E_GAMEUSER_SIGNED_OUT;
    }
    match state_value() {
        XUSER_STATE_SIGNED_IN => {
            // The offline local player has a valid handle too.
            USER_WAS_ADDED.store(true, Ordering::Release);
            USER_HANDLE_COUNT.fetch_add(1, Ordering::AcqRel);
            S_OK
        }
        XUSER_STATE_SIGNED_OUT => {
            if state::has_session() {
                USER_STATE.store(XUSER_STATE_SIGNED_IN, Ordering::Release);
                USER_WAS_ADDED.store(true, Ordering::Release);
                USER_HANDLE_COUNT.store(1, Ordering::Release);
                SIGNOUT_DEFERRALS.store(0, Ordering::Release);
                SIGNOUT_CALLBACKS_COMPLETE.store(true, Ordering::Release);
                dispatch_change_event(XUSER_CHANGE_EVENT_SIGNED_IN_AGAIN);
                S_OK
            } else {
                E_GAMEUSER_SIGNED_OUT
            }
        }
        XUSER_STATE_SIGNING_OUT => E_GAMEUSER_SIGNED_OUT,
        _ => E_FAIL,
    }
}

pub fn duplicate_active_handle() -> HResult {
    if state_value() != XUSER_STATE_SIGNED_IN {
        return E_GAMEUSER_SIGNED_OUT;
    }
    USER_HANDLE_COUNT.fetch_add(1, Ordering::AcqRel);
    S_OK
}

pub fn release_user_handle() -> Option<usize> {
    let mut current = USER_HANDLE_COUNT.load(Ordering::Acquire);
    loop {
        if current == 0 {
            return None;
        }
        match USER_HANDLE_COUNT.compare_exchange(
            current,
            current - 1,
            Ordering::AcqRel,
            Ordering::Acquire,
        ) {
            Ok(_) => return Some(current - 1),
            Err(observed) => current = observed,
        }
    }
}

fn begin_sign_out(trigger: &str) -> bool {
    if !USER_WAS_ADDED.load(Ordering::Acquire) {
        return false;
    }
    if USER_STATE
        .compare_exchange(
            XUSER_STATE_SIGNED_IN,
            XUSER_STATE_SIGNING_OUT,
            Ordering::AcqRel,
            Ordering::Acquire,
        )
        .is_err()
    {
        return false;
    }
    SIGNOUT_CALLBACKS_COMPLETE.store(false, Ordering::Release);
    log::info(&format!("XUser state entering SigningOut | trigger={trigger}"));
    dispatch_change_event(XUSER_CHANGE_EVENT_SIGNING_OUT);
    SIGNOUT_CALLBACKS_COMPLETE.store(true, Ordering::Release);
    try_complete_sign_out();
    true
}

fn try_complete_sign_out() {
    if !SIGNOUT_CALLBACKS_COMPLETE.load(Ordering::Acquire)
        || SIGNOUT_DEFERRALS.load(Ordering::Acquire) != 0
    {
        return;
    }
    if USER_STATE
        .compare_exchange(
            XUSER_STATE_SIGNING_OUT,
            XUSER_STATE_SIGNED_OUT,
            Ordering::AcqRel,
            Ordering::Acquire,
        )
        .is_ok()
    {
        dispatch_change_event(XUSER_CHANGE_EVENT_SIGNED_OUT);
        let wait = signout_wait();
        if let Ok(guard) = wait.0.lock() {
            drop(guard);
            wait.1.notify_all();
        }
    }
}

#[allow(dead_code)]
fn wait_for_signed_out(timeout: Duration) -> bool {
    if state_value() == XUSER_STATE_SIGNED_OUT {
        return true;
    }
    let (lock, idle) = signout_wait();
    let mut guard = lock.lock().unwrap_or_else(|error| error.into_inner());
    let deadline = Instant::now() + timeout;
    loop {
        if state_value() == XUSER_STATE_SIGNED_OUT {
            return true;
        }
        let now = Instant::now();
        if now >= deadline {
            return false;
        }
        let remaining = deadline.saturating_duration_since(now);
        let (next, result) = idle
            .wait_timeout(guard, remaining)
            .unwrap_or_else(|error| error.into_inner());
        guard = next;
        if result.timed_out() && state_value() != XUSER_STATE_SIGNED_OUT {
            return false;
        }
    }
}

#[allow(dead_code)]
pub(crate) fn replace_session(next: crate::session::Session) {
    let changed = state::session().is_some_and(|current| current.xuid != next.xuid);
    if changed {
        REPLACING_USER.store(true, Ordering::Release);
        if USER_WAS_ADDED.load(Ordering::Acquire) {
            begin_sign_out("account-switch");
            if !wait_for_signed_out(Duration::from_secs(15)) {
                REPLACING_USER.store(false, Ordering::Release);
                log::warn("old account is still saving data; cancelling account replacement");
                return;
            }
        }
        // Take the old account offline before its session goes away.
        crate::session::refresh::clear_presence_blocking();
        crate::xuser::interface::clear_live_profile();
        crate::session::profile_watch::reset();
    }
    state::replace_session(Arc::new(next));
    if changed {
        // The old account's presence record must not be republished for the
        // new account by the heartbeat.
        crate::session::refresh::reset_presence_state();
        USER_HANDLE_COUNT.store(0, Ordering::Release);
        USER_WAS_ADDED.store(false, Ordering::Release);
        USER_STATE.store(XUSER_STATE_SIGNED_IN, Ordering::Release);
        REPLACING_USER.store(false, Ordering::Release);
    }
    crate::session::profile_watch::refresh_after_sign_in();
    // Publish the official default active presence for this session (before
    // the title starts publishing its own record) and keep it heartbeating.
    crate::session::refresh::start_presence_session();
    dispatch_change_event(XUSER_CHANGE_EVENT_SIGNED_IN_AGAIN);
}

pub unsafe fn register_for_change_event(
    context: *mut c_void,
    callback: Option<XUserChangeEventCallback>,
    token: *mut XTaskQueueRegistrationToken,
) -> HResult {
    if token.is_null() || callback.is_none() {
        return E_POINTER;
    }
    ensure_process_exit_hook();
    ensure_crash_hooks();
    let restored = if state_value() == XUSER_STATE_SIGNED_OUT
        && !PROCESS_SHUTDOWN_STARTED.load(Ordering::Acquire)
        && state::has_session()
    {
        USER_STATE.store(XUSER_STATE_SIGNED_IN, Ordering::Release);
        SIGNOUT_DEFERRALS.store(0, Ordering::Release);
        SIGNOUT_CALLBACKS_COMPLETE.store(true, Ordering::Release);
        log::info("XUser change subscription restored lifecycle state to SignedIn");
        true
    } else {
        false
    };
    let token_value = next_registration_token();
    let registration = Arc::new(ChangeRegistration {
        token: token_value,
        context: context as usize,
        callback: callback.expect("callback validated above"),
        active: AtomicBool::new(true),
        in_flight: Mutex::new(0),
        idle: Condvar::new(),
    });
    let count = {
        let mut entries = registrations()
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        entries.insert(token_value, registration);
        entries.len()
    };
    log::info(&format!(
        "XUser change event registered | token={token_value} | callbacks={count}"
    ));
    unsafe {
        token.write(XTaskQueueRegistrationToken { token: token_value });
    }
    if restored {
        dispatch_change_event(XUSER_CHANGE_EVENT_SIGNED_IN_AGAIN);
    }
    S_OK
}

pub unsafe fn unregister_for_change_event(
    token: XTaskQueueRegistrationToken,
    wait: u8,
) -> u8 {
    if token.token == 0 {
        return 1;
    }
    let (registration, active_count) = {
        let entries = registrations()
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        (
            entries.get(&token.token).cloned(),
            entries
                .values()
                .filter(|entry| entry.active.load(Ordering::Acquire))
                .count(),
        )
    };
    let Some(registration) = registration else {
        return 1;
    };
    if active_count == 1
        && state_value() == XUSER_STATE_SIGNED_IN
        && USER_WAS_ADDED.load(Ordering::Acquire)
    {
        begin_sign_out("last-change-registration-unregister");
    }
    registration.active.store(false, Ordering::Release);
    let called_from_same_callback =
        CURRENT_CALLBACK_TOKEN.with(|current| current.get() == token.token);
    let mut in_flight = registration
        .in_flight
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    if *in_flight == 0 {
        drop(in_flight);
        remove_registration_if_same(token.token, &registration);
        return 1;
    }
    if wait == 0 || called_from_same_callback {
        return 0;
    }
    while *in_flight != 0 {
        in_flight = registration
            .idle
            .wait(in_flight)
            .unwrap_or_else(|error| error.into_inner());
    }
    drop(in_flight);
    remove_registration_if_same(token.token, &registration);
    1
}

pub unsafe fn get_sign_out_deferral(deferral: *mut *mut c_void) -> HResult {
    if deferral.is_null() {
        return E_POINTER;
    }
    unsafe {
        deferral.write(ptr::null_mut());
    }
    if state_value() != XUSER_STATE_SIGNING_OUT {
        return E_GAMEUSER_DEFERRAL_NOT_AVAILABLE;
    }
    SIGNOUT_DEFERRALS.fetch_add(1, Ordering::AcqRel);
    if state_value() != XUSER_STATE_SIGNING_OUT {
        SIGNOUT_DEFERRALS.fetch_sub(1, Ordering::AcqRel);
        return E_GAMEUSER_DEFERRAL_NOT_AVAILABLE;
    }
    let handle = Box::into_raw(Box::new(SignOutDeferral {
        marker: DEFERRAL_MARKER,
    }));
    unsafe {
        deferral.write(handle.cast());
    }
    S_OK
}

pub unsafe fn close_sign_out_deferral_handle(deferral: *mut c_void) {
    if deferral.is_null() {
        return;
    }
    let deferral = unsafe { Box::from_raw(deferral.cast::<SignOutDeferral>()) };
    if deferral.marker != DEFERRAL_MARKER {
        log::warn("XUserCloseSignOutDeferralHandle received an invalid handle");
        return;
    }
    drop(deferral);
    let mut current = SIGNOUT_DEFERRALS.load(Ordering::Acquire);
    let mut completed = false;
    while current != 0 {
        match SIGNOUT_DEFERRALS.compare_exchange(
            current,
            current - 1,
            Ordering::AcqRel,
            Ordering::Acquire,
        ) {
            Ok(_) => {
                completed = current == 1;
                break;
            }
            Err(observed) => current = observed,
        }
    }
    if completed {
        try_complete_sign_out();
    }
}

#[cfg_attr(not(windows), allow(dead_code))]
fn force_complete_sign_out() {
    if USER_STATE
        .compare_exchange(
            XUSER_STATE_SIGNING_OUT,
            XUSER_STATE_SIGNED_OUT,
            Ordering::AcqRel,
            Ordering::Acquire,
        )
        .is_ok()
    {
        log::warn(&format!(
            "XUser sign-out wait timed out before exit | remaining_deferrals={}",
            SIGNOUT_DEFERRALS.load(Ordering::Acquire)
        ));
        dispatch_change_event(XUSER_CHANGE_EVENT_SIGNED_OUT);
        let wait = signout_wait();
        if let Ok(guard) = wait.0.lock() {
            drop(guard);
            wait.1.notify_all();
        }
    }
}

#[cfg_attr(not(windows), allow(dead_code))]
fn notify_shutdown_waiters() {
    let wait = signout_wait();
    if let Ok(guard) = wait.0.lock() {
        drop(guard);
        wait.1.notify_all();
    }
}

#[cfg_attr(not(windows), allow(dead_code))]
pub fn mark_signed_out_for_process_exit() {
    if PROCESS_SHUTDOWN_STARTED
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return;
    }
    log::info("process exit detected; dispatching XUser sign-out lifecycle");
    if USER_WAS_ADDED.load(Ordering::Acquire) {
        begin_sign_out("process-exit");
        if !wait_for_signed_out(Duration::from_millis(1_200)) {
            force_complete_sign_out();
        }
    } else {
        USER_STATE.store(XUSER_STATE_SIGNED_OUT, Ordering::Release);
        notify_shutdown_waiters();
    }
    // The title may have unregistered its callbacks before normal exit; always
    // clear the Xbox title presence entry so the account goes offline promptly.
    crate::session::refresh::clear_presence_blocking();
}

/// Called by XUserSignOutAsync: starts the standard sign-out lifecycle, allowing
/// title callbacks to obtain sign-out deferrals while saving data.
pub fn request_sign_out(trigger: &str) -> bool {
    if PROCESS_SHUTDOWN_STARTED.load(Ordering::Acquire) {
        return false;
    }
    begin_sign_out(trigger)
}

#[cfg(windows)]
mod process_hooks {
    use super::mark_signed_out_for_process_exit;
    use core::ffi::c_void;
    use core::mem;
    use minhook::MinHook;
    use std::sync::atomic::{AtomicUsize, Ordering};

    type RtlExitUserProcessFn = unsafe extern "system" fn(i32);
    type UnhandledExceptionFilterFn = unsafe extern "system" fn(*const c_void) -> i32;
    type RaiseFailFastExceptionFn = unsafe extern "system" fn(*const c_void, *const c_void, u32);

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetModuleHandleW(module_name: *const u16) -> *mut c_void;
        fn GetProcAddress(module: *mut c_void, name: *const u8) -> *mut c_void;
        fn VirtualAlloc(
            address: *mut c_void,
            size: usize,
            alloc_type: u32,
            protect: u32,
        ) -> *mut c_void;
        fn VirtualFree(address: *mut c_void, size: usize, free_type: u32) -> i32;
        fn VirtualProtect(
            address: *mut c_void,
            size: usize,
            new_protect: u32,
            old_protect: *mut u32,
        ) -> i32;
        fn FlushInstructionCache(process: *mut c_void, base: *const c_void, size: usize) -> i32;
        fn GetCurrentProcess() -> *mut c_void;
    }

    static ORIGINAL_RTL_EXIT_USER_PROCESS: AtomicUsize = AtomicUsize::new(0);
    static ORIGINAL_UNHANDLED_EXCEPTION_FILTER: AtomicUsize = AtomicUsize::new(0);
    static ORIGINAL_RAISE_FAIL_FAST: AtomicUsize = AtomicUsize::new(0);

    fn wide(value: &str) -> Vec<u16> {
        value.encode_utf16().chain(core::iter::once(0)).collect()
    }

    /// Installs a MinHook trampoline and a direct near-relay jump without
    /// enabling MinHook's global thread-suspending patch path.
    fn install_relay_hook(
        module_name: &str,
        export_name: &str,
        hook: *const c_void,
    ) -> Result<usize, String> {
        let module_name_wide = wide(module_name);
        let module = unsafe { GetModuleHandleW(module_name_wide.as_ptr()) };
        if module.is_null() {
            return Err(format!("{module_name} is not loaded"));
        }
        let mut export_bytes = export_name.as_bytes().to_vec();
        export_bytes.push(0);
        let target = unsafe { GetProcAddress(module, export_bytes.as_ptr()) };
        if target.is_null() {
            return Err(format!("{module_name} does not export {export_name}"));
        }
        let trampoline = unsafe {
            MinHook::create_hook(target, hook as *mut c_void)
        }
        .map_err(|status| format!("MinHook create {export_name} failed: {status:?}"))?;

        let target_address = target as usize;
        if target_address & 0xFFF < 5 {
            return Err(format!("{export_name} is too close to a page boundary"));
        }
        let mut relay: *mut u8 = core::ptr::null_mut();
        let step = 0x10000usize;
        let max_delta = 0x7000_0000usize;
        let mut delta = step;
        while delta < max_delta && relay.is_null() {
            for candidate in [
                target_address.wrapping_sub(delta),
                target_address.wrapping_add(delta),
            ] {
                let page = candidate & !0xFFF;
                if page == 0 {
                    continue;
                }
                let memory = unsafe {
                    VirtualAlloc(page as *mut c_void, 0x1000, 0x3000, 0x40)
                } as *mut u8;
                if memory.is_null() {
                    continue;
                }
                let relative = (memory as isize).wrapping_sub((target_address + 5) as isize);
                if relative >= i32::MIN as isize && relative <= i32::MAX as isize {
                    relay = memory;
                    break;
                }
                unsafe {
                    VirtualFree(memory as *mut c_void, 0, 0x8000);
                }
            }
            delta = delta.saturating_add(step);
        }
        if relay.is_null() {
            return Err(format!("unable to allocate relay near {export_name}"));
        }

        let hook_address = hook as usize;
        let mut relay_code = [0u8; 14];
        relay_code[0] = 0xFF;
        relay_code[1] = 0x25; // jmp qword ptr [rip+0]
        relay_code[6..14].copy_from_slice(&(hook_address as u64).to_le_bytes());
        unsafe {
            core::ptr::copy_nonoverlapping(relay_code.as_ptr(), relay, relay_code.len());
        }

        let mut old_protect = 0u32;
        if unsafe { VirtualProtect(target, 5, 0x40, &mut old_protect) } == 0 {
            return Err(format!("VirtualProtect failed for {export_name}"));
        }
        let relative = (relay as isize).wrapping_sub((target_address + 5) as isize) as i32;
        let mut patch = [0u8; 5];
        patch[0] = 0xE9;
        patch[1..5].copy_from_slice(&relative.to_le_bytes());
        unsafe {
            core::ptr::copy_nonoverlapping(patch.as_ptr(), target as *mut u8, patch.len());
            FlushInstructionCache(GetCurrentProcess(), target, patch.len());
            let mut restored = 0u32;
            let _ = VirtualProtect(target, 5, old_protect, &mut restored);
        }
        Ok(trampoline as usize)
    }

    unsafe extern "system" fn rtl_exit_user_process_hook(exit_status: i32) {
        mark_signed_out_for_process_exit();
        let original_address = ORIGINAL_RTL_EXIT_USER_PROCESS.load(Ordering::Acquire);
        if original_address == 0 {
            crate::log::warn("RtlExitUserProcess trampoline unavailable; forwarding skipped");
            return;
        }
        let original: RtlExitUserProcessFn = unsafe { mem::transmute(original_address) };
        unsafe { original(exit_status) };
    }

    unsafe extern "system" fn unhandled_exception_filter_hook(info: *const c_void) -> i32 {
        crate::session::refresh::clear_presence_after_crash("unhandled-exception");
        let original_address = ORIGINAL_UNHANDLED_EXCEPTION_FILTER.load(Ordering::Acquire);
        if original_address == 0 {
            return 0;
        }
        let original: UnhandledExceptionFilterFn = unsafe { mem::transmute(original_address) };
        unsafe { original(info) }
    }

    unsafe extern "system" fn raise_fail_fast_hook(
        exception: *const c_void,
        context: *const c_void,
        flags: u32,
    ) {
        crate::session::refresh::clear_presence_after_crash("fail-fast");
        let original_address = ORIGINAL_RAISE_FAIL_FAST.load(Ordering::Acquire);
        if original_address == 0 {
            return;
        }
        let original: RaiseFailFastExceptionFn = unsafe { mem::transmute(original_address) };
        unsafe { original(exception, context, flags) };
    }

    pub fn install() -> Result<(), String> {
        let trampoline = install_relay_hook(
            "ntdll.dll",
            "RtlExitUserProcess",
            rtl_exit_user_process_hook as *const () as *const c_void,
        )?;
        ORIGINAL_RTL_EXIT_USER_PROCESS.store(trampoline, Ordering::Release);
        crate::log::info(
            "installed process exit lifecycle hook | target=ntdll!RtlExitUserProcess (relay patch)",
        );
        Ok(())
    }

    pub fn install_crash_hooks() -> Result<(), String> {
        let mut crash_targets = Vec::new();
        match install_relay_hook(
            "kernelbase.dll",
            "UnhandledExceptionFilter",
            unhandled_exception_filter_hook as *const () as *const c_void,
        ) {
            Ok(trampoline) => {
                ORIGINAL_UNHANDLED_EXCEPTION_FILTER.store(trampoline, Ordering::Release);
                crash_targets.push("kernelbase!UnhandledExceptionFilter");
            }
            Err(error) => {
                crate::log::warn(&format!(
                    "unable to install crash presence cleanup hook for UnhandledExceptionFilter | reason={error}"
                ));
            }
        }
        match install_relay_hook(
            "kernelbase.dll",
            "RaiseFailFastException",
            raise_fail_fast_hook as *const () as *const c_void,
        ) {
            Ok(trampoline) => {
                ORIGINAL_RAISE_FAIL_FAST.store(trampoline, Ordering::Release);
                crash_targets.push("kernelbase!RaiseFailFastException");
            }
            Err(error) => {
                crate::log::warn(&format!(
                    "unable to install crash presence cleanup hook for RaiseFailFastException | reason={error}"
                ));
            }
        }
        if !crash_targets.is_empty() {
            crate::log::info(&format!(
                "installed process crash presence cleanup hooks | targets={}",
                crash_targets.join("、")
            ));
        }
        Ok(())
    }
}

#[cfg(windows)]
fn install_process_exit_hook() -> Result<(), String> {
    process_hooks::install()
}

#[cfg(windows)]
fn ensure_process_exit_hook() {
    if let Err(error) = PROCESS_EXIT_HOOK.get_or_init(install_process_exit_hook) {
        log::warn(&format!(
            "unable to install process exit lifecycle hook; exit-time presence cleanup may be unavailable | reason={error}"
        ));
    }
}

#[cfg(not(windows))]
fn ensure_process_exit_hook() {}

/// Installs crash-time presence cleanup hooks lazily after the game's early
/// startup so hook patching cannot perturb loader/network initialization.
pub fn ensure_crash_hooks() {
    #[cfg(windows)]
    if let Err(error) = CRASH_HOOKS.get_or_init(process_hooks::install_crash_hooks) {
        log::warn(&format!(
            "unable to install crash-time presence cleanup hooks | reason={error}"
        ));
    }
}

/// Installs exit-time presence cleanup before game code starts dispatching
/// user lifecycle events, avoiding first-use hook setup on a game thread.
pub fn preload() {
    ensure_process_exit_hook();
}
