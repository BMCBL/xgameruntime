// SPDX-License-Identifier: GPL-3.0-only
//! Non-XUser xgameruntime classes and the DLL export surface.

use core::ffi::{c_char, c_void};
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::ffi::CStr;
use std::ptr;
use std::sync::OnceLock;
use sha2::{Digest, Sha256};

use crate::abi::{
    CLSID_XGAME_IMPL, CLSID_XGAMERUNTIME_FEATURE_IMPL, CLSID_XGAMESAVE_IMPL,
    CLSID_XNETWORKING_IMPL, CLSID_XSYSTEM_ANALYTICS_IMPL, CLSID_XSYSTEM_IMPL, CLSID_XTHREADING_IMPL,
    CLSID_XUSER_IMPL, E_INVALIDARG, E_NOINTERFACE, E_NOTIMPL, E_NOT_SUFFICIENT_BUFFER,
    E_POINTER, Guid, HResult, IID_IAGILE_OBJECT, IID_IINSPECTABLE, IID_IUNKNOWN, IID_IXGAME_IMPL,
    IID_IXGAME_IMPL2, IID_IXGAME_IMPL3, IID_IXGAMERUNTIME_FEATURE_IMPL, IID_IXNETWORKING_IMPL,
    IID_IXNETWORKING_IMPL2, IID_IXSYSTEM_ANALYTICS_IMPL, IID_IXSYSTEM_IMPL, IID_IXSYSTEM_IMPL2,
    IID_IXSYSTEM_IMPL3, IID_IXSYSTEM_IMPL4, IID_IXSYSTEM_IMPL5, QueryApiImplFn, S_OK,
    XAsyncBlock, XAsyncOp, XAsyncProviderData, XGameRuntimeFeatureVtable, XGameVtable,
    XNetworkingConnectivityHint, XNetworkingSecurityInformation, XNetworkingStatisticsBuffer,
    XNetworkingVtable, XSystemAnalyticsInfo, XSystemAnalyticsVtable, XSystemVtable, XVersion,
};
use crate::log;
use crate::session::Session;
use crate::session::state;
use crate::xasync::task_queue;
use crate::xasync;
use crate::xuser;

// ---------------------------------------------------------------------------
// Initialization and MicrosoftGame.config discovery
// ---------------------------------------------------------------------------

#[repr(C)]
struct InitializeOptions {
    unknown: u32,
    is_inline_config: u8,
    // Padding before the pointer matches the Windows x64 ABI.
    game_config: *const c_char,
}

static INITIALIZED: AtomicBool = AtomicBool::new(false);
static STARTED_AT: OnceLock<std::time::Instant> = OnceLock::new();
static TITLE_ID: AtomicU32 = AtomicU32::new(0);
static MSA_APP_ID: OnceLock<String> = OnceLock::new();
static FULL_TRUST: AtomicBool = AtomicBool::new(true);
static DOWNLOAD_BANDWIDTH_UNRESTRICTED: AtomicBool = AtomicBool::new(false);

#[cfg(windows)]
fn current_executable_path() -> Option<String> {
    unsafe extern "system" {
        fn GetModuleFileNameW(module: *mut c_void, buffer: *mut u16, size: u32) -> u32;
    }
    let mut buffer = vec![0u16; 32_768];
    let written = unsafe { GetModuleFileNameW(ptr::null_mut(), buffer.as_mut_ptr(), buffer.len() as u32) };
    if written == 0 || written as usize >= buffer.len() {
        return None;
    }
    buffer.truncate(written as usize);
    Some(String::from_utf16_lossy(&buffer))
}

#[cfg(not(windows))]
fn current_executable_path() -> Option<String> {
    std::env::var("BMCBL_EXE_PATH").ok()
}

fn discover_game_config_path() -> Option<String> {
    let exe = current_executable_path()?;
    let normalized = exe.replace('\\', "/");
    let mut directory = normalized.rfind('/').map(|index| &normalized[..index]);
    while let Some(current) = directory {
        let candidate = format!("{current}/MicrosoftGame.config");
        if std::path::Path::new(&candidate).is_file() {
            return Some(candidate);
        }
        directory = current.rfind('/').map(|index| &current[..index]);
    }
    None
}

fn apply_game_config(config: &str) {
    if let Some(title_id) = xml_tag_value(config, "TitleId")
        && let Ok(parsed) = title_id.trim().parse::<u32>()
    {
        TITLE_ID.store(parsed, Ordering::Release);
    }
    if let Some(app_id) = xml_tag_value(config, "MSAAppId") {
        let trimmed = app_id.trim();
        if !trimmed.is_empty() {
            let _ = MSA_APP_ID.set(trimmed.to_string());
        }
    }
    if let Some(full_trust) = xml_tag_value(config, "MSAFullTrust") {
        FULL_TRUST.store(full_trust.trim().eq_ignore_ascii_case("true"), Ordering::Release);
    }
}

/// Milliseconds since the game initialized the runtime, for startup timing
/// logs. `None` before initialization.
pub(crate) fn startup_elapsed_ms() -> Option<u128> {
    STARTED_AT.get().map(|started| started.elapsed().as_millis())
}

/// Title id from `MicrosoftGame.config`; used for presence records that must
/// name their title explicitly.
pub(crate) fn title_id() -> u32 {
    TITLE_ID.load(Ordering::Acquire)
}

fn xml_tag_value(xml: &str, tag: &str) -> Option<String> {
    let lower = xml.to_ascii_lowercase();
    let tag_lower = tag.to_ascii_lowercase();
    let open = format!("<{tag_lower}");
    let close = format!("</{tag_lower}>");
    let start_tag = lower.find(&open)?;
    let after_name = start_tag + open.len();
    let tag_end = lower[after_name..].find('>')? + after_name + 1;
    // Self-closing tags have no content.
    if lower.as_bytes().get(tag_end.wrapping_sub(2)) == Some(&b'/') {
        return None;
    }
    let close_start = lower[tag_end..].find(&close)? + tag_end;
    let content = &xml[tag_end..close_start];
    Some(content.trim().to_string())
}

fn load_initial_game_config() {
    if TITLE_ID.load(Ordering::Acquire) != 0 {
        return;
    }
    if let Some(path) = discover_game_config_path()
        && let Ok(contents) = std::fs::read_to_string(path)
    {
        apply_game_config(&contents);
    }
}

pub fn initialize_api_ex2(
    _gdk_version: u32,
    _gs_version: u32,
    _mode: u8,
    options: *const c_void,
) -> HResult {
    STARTED_AT.get_or_init(std::time::Instant::now);
    if !options.is_null() {
        // SAFETY: options points to INITIALIZE_OPTIONS when non-null.
        let options = unsafe { &*options.cast::<InitializeOptions>() };
        if !options.game_config.is_null() {
            let value = unsafe { CStr::from_ptr(options.game_config) }
                .to_string_lossy()
                .into_owned();
            if value.trim_start().starts_with('#') || value.trim_start().starts_with('<') {
                if options.is_inline_config != 0 || value.trim_start().starts_with('<') {
                    apply_game_config(&value);
                }
            } else if let Ok(contents) = std::fs::read_to_string(&value) {
                apply_game_config(&contents);
            }
        }
    }
    if !INITIALIZED.swap(true, Ordering::AcqRel) {
        log::info(&format!(
            "xgameruntime initialized | {} | commit={} | target={} | profile={} | rustc={}",
            crate::build_info::VERSION_MARKER,
            crate::build_info::GIT_COMMIT,
            crate::build_info::BUILD_TARGET,
            crate::build_info::BUILD_PROFILE,
            crate::build_info::RUSTC_VERSION,
        ));
        preload_runtime();
    }
    crate::services::watchdog::ensure_started();
    load_initial_game_config();
    S_OK
}

/// Warms up the expensive runtime pieces after the game has passed OEP (so
/// BLoader's WinHTTP hooks are already installed): the process exit hook,
/// WinHTTP exports for token refresh/shutdown presence, and the default task
/// queue thread pools. Failures keep the lazy fallback paths available.
fn preload_runtime() {
    crate::session::lifecycle::preload();
    if let Err(error) = crate::services::xnetworking::preload() {
        log::warn(&format!(
            "WinHTTP preload failed; will retry on demand | reason={error}"
        ));
    }
    crate::xasync::task_queue::preload();
}

fn take_session() -> Option<std::sync::Arc<Session>> {
    state::session()
}

// ---------------------------------------------------------------------------
// XGame
// ---------------------------------------------------------------------------

#[repr(C)]
struct XGameInterface {
    vtable: usize,
}

static XGAME_INTERFACE: OnceLock<XGameInterface> = OnceLock::new();

fn game_interface() -> &'static XGameInterface {
    XGAME_INTERFACE.get_or_init(|| XGameInterface {
        vtable: Box::leak(Box::new(XGameVtable {
            slots: [
                game_query_interface as *const () as usize,
                static_add_ref as *const () as usize,
                static_release as *const () as usize,
                game_get_xbox_title_id as *const () as usize,
                game_launch_new_game as *const () as usize,
                game_restart_on_crash as *const () as usize,
            ],
        })) as *const XGameVtable as usize,
    })
}

unsafe extern "system" fn static_add_ref(_this: *mut c_void) -> u32 {
    0x7FFF_FFFF
}

unsafe extern "system" fn static_release(_this: *mut c_void) -> u32 {
    0x7FFF_FFFF
}

unsafe extern "system" fn game_query_interface(
    _this: *mut c_void,
    iid: *const Guid,
    out: *mut *mut c_void,
) -> HResult {
    if iid.is_null() || out.is_null() {
        return E_POINTER;
    }
    unsafe { out.write(ptr::null_mut()) };
    let iid = unsafe { &*iid };
    if [IID_IUNKNOWN, IID_IAGILE_OBJECT, IID_IINSPECTABLE, IID_IXGAME_IMPL, IID_IXGAME_IMPL2, IID_IXGAME_IMPL3]
        .contains(iid)
    {
        unsafe { out.write((game_interface() as *const XGameInterface).cast_mut().cast()) };
        S_OK
    } else {
        E_NOINTERFACE
    }
}

unsafe extern "system" fn game_get_xbox_title_id(
    _this: *mut c_void,
    title_id: *mut u32,
) -> HResult {
    if title_id.is_null() {
        return E_POINTER;
    }
    load_initial_game_config();
    let value = TITLE_ID.load(Ordering::Acquire);
    if value == 0 {
        // Minecraft Bedrock's title id is the fallback when the manifest is absent.
        TITLE_ID.store(896_928_775, Ordering::Release);
        unsafe { title_id.write(896_928_775) };
    } else {
        unsafe { title_id.write(value) };
    }
    S_OK
}

unsafe extern "system" fn game_launch_new_game(
    _this: *mut c_void,
    exe_path: *const c_char,
    args: *const c_char,
    _default_user: *mut c_void,
) {
    if exe_path.is_null() {
        return;
    }
    let path = unsafe { CStr::from_ptr(exe_path) }.to_string_lossy();
    let args = if args.is_null() {
        String::new()
    } else {
        unsafe { CStr::from_ptr(args) }.to_string_lossy().into_owned()
    };
    log::info(&format!("XLaunchNewGame requested for {path}"));
    #[cfg(not(windows))]
    let _ = args;
    #[cfg(windows)]
    {
        let command_line = if args.is_empty() {
            format!("\"{}\"", path)
        } else {
            format!("\"{}\" {}", path, args)
        };
        let mut wide: Vec<u16> = command_line.encode_utf16().chain(Some(0)).collect();
        #[repr(C)]
        struct StartupInfo {
            cb: u32,
            reserved: *mut u16,
            desktop: *mut u16,
            title: *mut u16,
            x: u32,
            y: u32,
            x_size: u32,
            y_size: u32,
            x_chars: u32,
            y_chars: u32,
            fill_attribute: u32,
            flags: u32,
            show_window: u16,
            cb_reserved2: u16,
            reserved2: *mut u8,
            stdin: *mut c_void,
            stdout: *mut c_void,
            stderr: *mut c_void,
        }
        #[repr(C)]
        struct ProcessInformation {
            process: *mut c_void,
            thread: *mut c_void,
            process_id: u32,
            thread_id: u32,
        }
        unsafe extern "system" {
            fn CreateProcessW(
                application: *const u16,
                command_line: *mut u16,
                process_attributes: *mut c_void,
                thread_attributes: *mut c_void,
                inherit_handles: i32,
                creation_flags: u32,
                environment: *mut c_void,
                current_directory: *const u16,
                startup_info: *mut StartupInfo,
                process_information: *mut ProcessInformation,
            ) -> i32;
        }
        let mut info: StartupInfo = unsafe { core::mem::zeroed() };
        info.cb = core::mem::size_of::<StartupInfo>() as u32;
        let mut process: ProcessInformation = unsafe { core::mem::zeroed() };
        let _ = unsafe {
            CreateProcessW(
                ptr::null(),
                wide.as_mut_ptr(),
                ptr::null_mut(),
                ptr::null_mut(),
                0,
                0,
                ptr::null_mut(),
                ptr::null(),
                &mut info,
                &mut process,
            )
        };
    }
}

unsafe extern "system" fn game_restart_on_crash(
    _this: *mut c_void,
    _args: *const c_char,
    _reserved: u32,
) -> HResult {
    E_NOTIMPL
}

// ---------------------------------------------------------------------------
// XSystem + XSystemAnalytics
// ---------------------------------------------------------------------------

#[repr(C)]
struct XSystemInterface {
    vtable: usize,
}

static XSYSTEM_INTERFACE: OnceLock<XSystemInterface> = OnceLock::new();

fn system_interface() -> &'static XSystemInterface {
    XSYSTEM_INTERFACE.get_or_init(|| XSystemInterface {
        vtable: Box::leak(Box::new(XSystemVtable {
            slots: [
                system_query_interface as *const () as usize,
                static_add_ref as *const () as usize,
                static_release as *const () as usize,
                system_get_console_id as *const () as usize,
                system_get_sandbox_id as *const () as usize,
                system_get_device_id as *const () as usize,
                system_handle_track as *const () as usize,
                system_is_handle_valid as *const () as usize,
                system_allow_full_download_bandwidth as *const () as usize,
            ],
        })) as *const XSystemVtable as usize,
    })
}

static HANDLE_TRACK_CALLBACK: OnceLock<std::sync::Mutex<Option<(usize, usize)>>> = OnceLock::new();

unsafe extern "system" fn system_query_interface(
    _this: *mut c_void,
    iid: *const Guid,
    out: *mut *mut c_void,
) -> HResult {
    if iid.is_null() || out.is_null() {
        return E_POINTER;
    }
    unsafe { out.write(ptr::null_mut()) };
    let iid = unsafe { &*iid };
    if [
        IID_IUNKNOWN,
        IID_IAGILE_OBJECT,
        IID_IINSPECTABLE,
        IID_IXSYSTEM_IMPL,
        IID_IXSYSTEM_IMPL2,
        IID_IXSYSTEM_IMPL3,
        IID_IXSYSTEM_IMPL4,
        IID_IXSYSTEM_IMPL5,
    ]
    .contains(iid)
    {
        unsafe { out.write((system_interface() as *const XSystemInterface).cast_mut().cast()) };
        S_OK
    } else {
        E_NOINTERFACE
    }
}

fn write_ascii_with_size(
    value: &str,
    size: i32,
    output: *mut c_char,
    used: *mut usize,
) -> HResult {
    if size < 0 {
        return E_INVALIDARG;
    }
    let bytes = value.as_bytes();
    let required = bytes.len() + 1;
    if !used.is_null() {
        unsafe { used.write(required) };
    }
    if output.is_null() || (size as usize) < required {
        return E_NOT_SUFFICIENT_BUFFER;
    }
    unsafe {
        ptr::copy_nonoverlapping(bytes.as_ptr(), output.cast::<u8>(), bytes.len());
        output.add(bytes.len()).write(0);
    }
    S_OK
}

unsafe extern "system" fn system_get_console_id(
    _this: *mut c_void,
    size: i32,
    output: *mut c_char,
    used: *mut usize,
) -> HResult {
    write_ascii_with_size("00000000.00000000.00000000.00000000.00", size, output, used)
}

unsafe extern "system" fn system_get_sandbox_id(
    _this: *mut c_void,
    size: i32,
    output: *mut c_char,
    used: *mut usize,
) -> HResult {
    write_ascii_with_size("RETAIL", size, output, used)
}

fn device_fingerprint() -> String {
    let mut hasher = Sha256::new();
    if let Some(session) = take_session() {
        hasher.update(session.xuid.to_le_bytes());
    }
    let exe = current_executable_path().unwrap_or_default();
    hasher.update(exe.as_bytes());
    let digest = hasher.finalize();
    let mut output = String::with_capacity(44);
    for byte in digest.iter().take(22) {
        output.push_str(&format!("{byte:02x}"));
    }
    output
}

unsafe extern "system" fn system_get_device_id(
    _this: *mut c_void,
    size: i32,
    output: *mut c_char,
    used: *mut usize,
) -> HResult {
    let value = device_fingerprint();
    write_ascii_with_size(&value, size, output, used)
}

type SystemHandleCallback =
    unsafe extern "system" fn(*mut c_void, u32, u32, *mut c_void);

unsafe extern "system" fn system_handle_track(
    _this: *mut c_void,
    callback: Option<SystemHandleCallback>,
    context: *mut c_void,
) -> HResult {
    if callback.is_none() {
        return E_POINTER;
    }
    let slot = HANDLE_TRACK_CALLBACK.get_or_init(|| std::sync::Mutex::new(None));
    *slot.lock().unwrap_or_else(|error| error.into_inner()) =
        Some((callback.unwrap() as usize, context as usize));
    S_OK
}

unsafe extern "system" fn system_is_handle_valid(
    _this: *mut c_void,
    handle: *mut c_void,
) -> u8 {
    u8::from(!handle.is_null())
}

unsafe extern "system" fn system_allow_full_download_bandwidth(
    _this: *mut c_void,
    enable: u8,
) {
    DOWNLOAD_BANDWIDTH_UNRESTRICTED.store(enable != 0, Ordering::Release);
}

#[repr(C)]
struct XSystemAnalyticsInterface {
    vtable: usize,
}

static XSYSTEM_ANALYTICS_INTERFACE: OnceLock<XSystemAnalyticsInterface> = OnceLock::new();

fn analytics_interface() -> &'static XSystemAnalyticsInterface {
    XSYSTEM_ANALYTICS_INTERFACE.get_or_init(|| XSystemAnalyticsInterface {
        vtable: Box::leak(Box::new(XSystemAnalyticsVtable {
            slots: [
                analytics_query_interface as *const () as usize,
                static_add_ref as *const () as usize,
                static_release as *const () as usize,
                analytics_get_info as *const () as usize,
            ],
        })) as *const XSystemAnalyticsVtable as usize,
    })
}

unsafe extern "system" fn analytics_query_interface(
    _this: *mut c_void,
    iid: *const Guid,
    out: *mut *mut c_void,
) -> HResult {
    if iid.is_null() || out.is_null() {
        return E_POINTER;
    }
    unsafe { out.write(ptr::null_mut()) };
    let iid = unsafe { &*iid };
    if [
        IID_IUNKNOWN,
        IID_IAGILE_OBJECT,
        IID_IINSPECTABLE,
        IID_IXSYSTEM_ANALYTICS_IMPL,
    ]
    .contains(iid)
    {
        unsafe { out.write((analytics_interface() as *const XSystemAnalyticsInterface).cast_mut().cast()) };
        S_OK
    } else {
        E_NOINTERFACE
    }
}

fn fill_ascii_field(target: &mut [u8; 64], value: &str) {
    let bytes = value.as_bytes();
    let length = bytes.len().min(target.len().saturating_sub(1));
    target[..length].copy_from_slice(&bytes[..length]);
    target[length] = 0;
}

unsafe extern "system" fn analytics_get_info(
    _this: *mut c_void,
    output: *mut XSystemAnalyticsInfo,
) -> *mut XSystemAnalyticsInfo {
    let mut info = XSystemAnalyticsInfo {
        os_version: XVersion::new(10, 0, 19045, 0),
        hosting_os_version: XVersion::new(10, 0, 19045, 0),
        family: [0; 64],
        form: [0; 64],
    };
    fill_ascii_field(&mut info.family, "Windows");
    fill_ascii_field(&mut info.form, "Desktop");
    if !output.is_null() {
        unsafe { output.write(info) };
    }
    output
}

// ---------------------------------------------------------------------------
// XGameRuntimeFeature
// ---------------------------------------------------------------------------

#[repr(C)]
struct FeatureInterface {
    vtable: usize,
}

static FEATURE_INTERFACE: OnceLock<FeatureInterface> = OnceLock::new();

fn feature_interface() -> &'static FeatureInterface {
    FEATURE_INTERFACE.get_or_init(|| FeatureInterface {
        vtable: Box::leak(Box::new(XGameRuntimeFeatureVtable {
            slots: [
                feature_query_interface as *const () as usize,
                static_add_ref as *const () as usize,
                static_release as *const () as usize,
                feature_available as *const () as usize,
            ],
        })) as *const XGameRuntimeFeatureVtable as usize,
    })
}

unsafe extern "system" fn feature_query_interface(
    _this: *mut c_void,
    iid: *const Guid,
    out: *mut *mut c_void,
) -> HResult {
    if iid.is_null() || out.is_null() {
        return E_POINTER;
    }
    unsafe { out.write(ptr::null_mut()) };
    let iid = unsafe { &*iid };
    if [
        IID_IUNKNOWN,
        IID_IAGILE_OBJECT,
        IID_IINSPECTABLE,
        IID_IXGAMERUNTIME_FEATURE_IMPL,
    ]
    .contains(iid)
    {
        unsafe { out.write((feature_interface() as *const FeatureInterface).cast_mut().cast()) };
        S_OK
    } else {
        E_NOINTERFACE
    }
}

unsafe extern "system" fn feature_available(_this: *mut c_void, _feature: u32) -> u8 {
    1
}

// ---------------------------------------------------------------------------
// XNetworking
// ---------------------------------------------------------------------------

#[repr(C)]
struct NetworkingInterface {
    vtable: usize,
}

static NETWORKING_INTERFACE: OnceLock<NetworkingInterface> = OnceLock::new();

fn networking_interface() -> &'static NetworkingInterface {
    NETWORKING_INTERFACE.get_or_init(|| NetworkingInterface {
        vtable: Box::leak(Box::new(XNetworkingVtable {
            slots: [
                networking_query_interface as *const () as usize,
                static_add_ref as *const () as usize,
                static_release as *const () as usize,
                networking_query_preferred_udp_port as *const () as usize,
                networking_query_preferred_udp_port_async as *const () as usize,
                networking_query_preferred_udp_port_result as *const () as usize,
                networking_register_udp_port_changed as *const () as usize,
                networking_unregister_udp_port_changed as *const () as usize,
                networking_query_security_info_async as *const () as usize,
                networking_query_security_info_result_size as *const () as usize,
                networking_query_security_info_result as *const () as usize,
                networking_query_security_info_utf16_async as *const () as usize,
                networking_query_security_info_utf16_result_size as *const () as usize,
                networking_query_security_info_utf16_result as *const () as usize,
                networking_verify_server_certificate as *const () as usize,
                networking_get_connectivity_hint as *const () as usize,
                networking_register_connectivity_changed as *const () as usize,
                networking_unregister_connectivity_changed as *const () as usize,
                networking_query_configuration_setting as *const () as usize,
                networking_set_configuration_setting as *const () as usize,
                networking_query_statistics as *const () as usize,
            ],
        })) as *const XNetworkingVtable as usize,
    })
}

unsafe extern "system" fn networking_query_interface(
    _this: *mut c_void,
    iid: *const Guid,
    out: *mut *mut c_void,
) -> HResult {
    if iid.is_null() || out.is_null() {
        return E_POINTER;
    }
    unsafe { out.write(ptr::null_mut()) };
    let iid = unsafe { &*iid };
    if [
        IID_IUNKNOWN,
        IID_IAGILE_OBJECT,
        IID_IINSPECTABLE,
        IID_IXNETWORKING_IMPL,
        IID_IXNETWORKING_IMPL2,
    ]
    .contains(iid)
    {
        unsafe { out.write((networking_interface() as *const NetworkingInterface).cast_mut().cast()) };
        S_OK
    } else {
        E_NOINTERFACE
    }
}

unsafe extern "system" fn networking_query_preferred_udp_port(
    _this: *mut c_void,
    port: *mut u16,
) -> HResult {
    if port.is_null() {
        return E_POINTER;
    }
    unsafe { port.write(0) };
    S_OK
}

unsafe extern "system" fn networking_query_preferred_udp_port_async(
    _this: *mut c_void,
    async_block: *mut XAsyncBlock,
) -> HResult {
    unsafe { xasync::begin(async_block, ptr::null_mut(), &UDP_IDENTITY as *const u8 as *const c_void, UDP_NAME.as_ptr().cast(), udp_provider) }
}

static UDP_IDENTITY: u8 = 0x55;
const UDP_NAME: &[u8] = b"XNetworkingQueryPreferredLocalUdpMultiplayerPortAsync\0";

unsafe extern "system" fn udp_provider(
    operation: XAsyncOp,
    data: *const XAsyncProviderData,
) -> HResult {
    if data.is_null() {
        return E_POINTER;
    }
    let data = unsafe { &*data };
    match operation {
        XAsyncOp::Begin => unsafe {
            xasync::complete(data.async_block, S_OK, size_of::<u16>());
            S_OK
        },
        XAsyncOp::GetResult => {
            if data.buffer.is_null() || data.buffer_size < size_of::<u16>() {
                return E_NOT_SUFFICIENT_BUFFER;
            }
            unsafe { data.buffer.cast::<u16>().write(0) };
            S_OK
        }
        XAsyncOp::DoWork | XAsyncOp::Cancel | XAsyncOp::Cleanup => S_OK,
    }
}

use core::mem::size_of;

unsafe extern "system" fn networking_query_preferred_udp_port_result(
    _this: *mut c_void,
    async_block: *mut XAsyncBlock,
    port: *mut u16,
) -> HResult {
    if async_block.is_null() || port.is_null() {
        return E_POINTER;
    }
    unsafe {
        xasync::get_result(
            async_block,
            &UDP_IDENTITY as *const u8 as *const c_void,
            size_of::<u16>(),
            port.cast(),
            ptr::null_mut(),
        )
    }
}

unsafe extern "system" fn networking_register_udp_port_changed(
    _this: *mut c_void,
    _queue: *mut c_void,
    _context: *mut c_void,
    _callback: Option<unsafe extern "system" fn(*mut c_void, u64)>,
    token: *mut crate::abi::XTaskQueueRegistrationToken,
) -> HResult {
    if token.is_null() {
        return E_POINTER;
    }
    unsafe { token.write(crate::abi::XTaskQueueRegistrationToken { token: 1 }) };
    S_OK
}

unsafe extern "system" fn networking_unregister_udp_port_changed(
    _this: *mut c_void,
    _token: crate::abi::XTaskQueueRegistrationToken,
    _wait: u8,
) -> u8 {
    1
}

static SECURITY_IDENTITY: u8 = 0x53;
const SECURITY_NAME: &[u8] = b"XNetworkingQuerySecurityInformationForUrlAsync\0";

unsafe extern "system" fn security_provider(
    operation: XAsyncOp,
    data: *const XAsyncProviderData,
) -> HResult {
    if data.is_null() {
        return E_POINTER;
    }
    let data = unsafe { &*data };
    match operation {
        XAsyncOp::Begin => {
            let required = size_of::<XNetworkingSecurityInformation>();
            unsafe { xasync::complete(data.async_block, S_OK, required) };
            S_OK
        }
        XAsyncOp::GetResult => {
            let required = size_of::<XNetworkingSecurityInformation>();
            if data.buffer.is_null() || data.buffer_size < required {
                return E_NOT_SUFFICIENT_BUFFER;
            }
            let info = XNetworkingSecurityInformation {
                enabled_http_security_protocol_flags: 0x0000_0A80,
                thumbprint_count: 0,
                thumbprints: ptr::null_mut(),
            };
            unsafe { data.buffer.cast::<XNetworkingSecurityInformation>().write(info) };
            S_OK
        }
        XAsyncOp::DoWork | XAsyncOp::Cancel | XAsyncOp::Cleanup => S_OK,
    }
}

unsafe extern "system" fn networking_query_security_info_async(
    _this: *mut c_void,
    url: *const c_char,
    async_block: *mut XAsyncBlock,
) -> HResult {
    if url.is_null() || async_block.is_null() {
        return E_POINTER;
    }
    unsafe { xasync::begin(async_block, ptr::null_mut(), &SECURITY_IDENTITY as *const u8 as *const c_void, SECURITY_NAME.as_ptr().cast(), security_provider) }
}

unsafe extern "system" fn networking_query_security_info_result_size(
    _this: *mut c_void,
    async_block: *mut XAsyncBlock,
    size: *mut usize,
) -> HResult {
    unsafe { xasync::get_result_size(async_block, size) }
}

unsafe extern "system" fn networking_query_security_info_result(
    _this: *mut c_void,
    async_block: *mut XAsyncBlock,
    buffer_size: usize,
    used: *mut usize,
    buffer: *mut u8,
    information: *mut *mut XNetworkingSecurityInformation,
) -> HResult {
    if async_block.is_null() || buffer.is_null() || information.is_null() {
        return E_POINTER;
    }
    let required = size_of::<XNetworkingSecurityInformation>();
    let mut local_used = 0usize;
    let result = unsafe {
        xasync::get_result(
            async_block,
            &SECURITY_IDENTITY as *const u8 as *const c_void,
            buffer_size,
            buffer.cast(),
            &mut local_used,
        )
    };
    if result < 0 {
        return result;
    }
    if !used.is_null() {
        unsafe { used.write(required.max(local_used)) };
    }
    unsafe { information.write(buffer.cast()) };
    S_OK
}

unsafe extern "system" fn networking_query_security_info_utf16_async(
    _this: *mut c_void,
    url: *const u16,
    async_block: *mut XAsyncBlock,
) -> HResult {
    if url.is_null() || async_block.is_null() {
        return E_POINTER;
    }
    unsafe { xasync::begin(async_block, ptr::null_mut(), &SECURITY_IDENTITY as *const u8 as *const c_void, SECURITY_NAME.as_ptr().cast(), security_provider) }
}

unsafe extern "system" fn networking_query_security_info_utf16_result_size(
    _this: *mut c_void,
    async_block: *mut XAsyncBlock,
    size: *mut usize,
) -> HResult {
    unsafe { xasync::get_result_size(async_block, size) }
}

unsafe extern "system" fn networking_query_security_info_utf16_result(
    _this: *mut c_void,
    async_block: *mut XAsyncBlock,
    buffer_size: usize,
    used: *mut usize,
    buffer: *mut u8,
    information: *mut *mut XNetworkingSecurityInformation,
) -> HResult {
    unsafe {
        networking_query_security_info_result(ptr::null_mut(), async_block, buffer_size, used, buffer, information)
    }
}

unsafe extern "system" fn networking_verify_server_certificate(
    _this: *mut c_void,
    _request: *mut c_void,
    _information: *const XNetworkingSecurityInformation,
) -> HResult {
    S_OK
}

fn connectivity_hint() -> XNetworkingConnectivityHint {
    XNetworkingConnectivityHint {
        connectivity_level: 3,
        connectivity_cost: 1,
        iana_interface_type: 0,
        network_initialized: 1,
        approaching_data_limit: 0,
        over_data_limit: 0,
        roaming: 0,
    }
}

unsafe extern "system" fn networking_get_connectivity_hint(
    _this: *mut c_void,
    hint: *mut XNetworkingConnectivityHint,
) -> HResult {
    if hint.is_null() {
        return E_POINTER;
    }
    unsafe { hint.write(connectivity_hint()) };
    S_OK
}

type ConnectivityChangedCallback =
    unsafe extern "system" fn(*mut c_void, *const XNetworkingConnectivityHint);

unsafe extern "system" fn networking_register_connectivity_changed(
    _this: *mut c_void,
    _queue: *mut c_void,
    context: *mut c_void,
    callback: Option<ConnectivityChangedCallback>,
    token: *mut crate::abi::XTaskQueueRegistrationToken,
) -> HResult {
    if token.is_null() || callback.is_none() {
        return E_POINTER;
    }
    let hint = connectivity_hint();
    unsafe { callback.unwrap()(context, &hint) };
    unsafe { token.write(crate::abi::XTaskQueueRegistrationToken { token: 2 }) };
    S_OK
}

unsafe extern "system" fn networking_unregister_connectivity_changed(
    _this: *mut c_void,
    _token: crate::abi::XTaskQueueRegistrationToken,
    _wait: u8,
) -> u8 {
    1
}

unsafe extern "system" fn networking_query_configuration_setting(
    _this: *mut c_void,
    _setting: u32,
    value: *mut u64,
) -> HResult {
    if value.is_null() {
        return E_POINTER;
    }
    unsafe { value.write(64 * 1024) };
    S_OK
}

unsafe extern "system" fn networking_set_configuration_setting(
    _this: *mut c_void,
    _setting: u32,
    _value: u64,
) -> HResult {
    S_OK
}

unsafe extern "system" fn networking_query_statistics(
    _this: *mut c_void,
    _statistics_type: u32,
    statistics: *mut XNetworkingStatisticsBuffer,
) -> HResult {
    if statistics.is_null() {
        return E_POINTER;
    }
    unsafe { statistics.write(XNetworkingStatisticsBuffer { raw: [0; 5] }) };
    S_OK
}

// ---------------------------------------------------------------------------
// QueryApiImpl and exports
// ---------------------------------------------------------------------------


#[cfg(windows)]
fn native_threading_query(interface_id: *const Guid, out: *mut *mut c_void) -> Option<HResult> {
    unsafe extern "system" {
        fn GetModuleHandleW(name: *const u16) -> *mut c_void;
        fn LoadLibraryW(name: *const u16) -> *mut c_void;
        fn GetProcAddress(module: *mut c_void, name: *const u8) -> *mut c_void;
    }
    let name: Vec<u16> = "xgameruntime.dll.threading".encode_utf16().chain(Some(0)).collect();
    let mut module = unsafe { GetModuleHandleW(name.as_ptr()) };
    if module.is_null() {
        module = unsafe { LoadLibraryW(name.as_ptr()) };
    }
    if module.is_null() {
        return None;
    }
    let proc = unsafe { GetProcAddress(module, b"QueryApiImpl\0".as_ptr()) };
    if proc.is_null() {
        return None;
    }
    let query: QueryApiImplFn = unsafe { core::mem::transmute(proc) };
    Some(unsafe { query(&CLSID_XTHREADING_IMPL, interface_id, out) })
}

#[cfg(not(windows))]
fn native_threading_query(_interface_id: *const Guid, _out: *mut *mut c_void) -> Option<HResult> {
    None
}


const CLSID_XSTORE_IMPL: Guid = Guid::new(
    0x0dd1_12ac,
    0x7c24,
    0x448c,
    [0xb9, 0x2b, 0x39, 0x60, 0xfb, 0x5b, 0xd3, 0x0c],
);
const CLSID_XPACKAGE_IMPL: Guid = Guid::new(
    0xaf40_6016,
    0xe850,
    0x4aa8,
    [0xa8, 0x8d, 0x2f, 0x3d, 0xcb, 0x9d, 0xac, 0x7e],
);
const CLSID_XACCESSIBILITY_IMPL: Guid = Guid::new(
    0x3e24_1977,
    0x6237,
    0x41e9,
    [0x85, 0x59, 0x10, 0x2c, 0x2d, 0x99, 0x83, 0xf1],
);
const CLSID_XGAME_INVITE_IMPL: Guid = Guid::new(
    0x0651_aae2,
    0x4012,
    0x4077,
    [0xbf, 0x84, 0x8b, 0x90, 0x97, 0x09, 0x0e, 0x2c],
);
const CLSID_XERROR_IMPL: Guid = Guid::new(
    0x8ca4_67f7,
    0x22e8,
    0x4096,
    [0x84, 0x56, 0xbb, 0x8a, 0xa1, 0x3f, 0x79, 0xd8],
);
const CLSID_XGAME_PROTOCOL_IMPL: Guid = Guid::new(
    0x95fd_18d2,
    0x74dd,
    0x4d7c,
    [0xaa, 0x1b, 0x0b, 0x51, 0x82, 0x76, 0x65, 0xd6],
);
const CLSID_XUSER_DEVICE_IMPL: Guid = Guid::new(
    0x7d82_4997,
    0x10dc,
    0x45ab,
    [0x86, 0xb7, 0x27, 0x37, 0x76, 0x7c, 0x0b, 0xf1],
);
const CLSID_XGAME_ACTIVATION_IMPL: Guid = Guid::new(
    0x7f0f_e8b8,
    0xe075,
    0x49ab,
    [0x9a, 0xa7, 0xa1, 0xe0, 0x65, 0x48, 0x9a, 0x9e],
);
const CLSID_XLAUNCHER_IMPL: Guid = Guid::new(
    0x1b33_9674,
    0x328d,
    0x4283,
    [0xa2, 0x00, 0x31, 0x71, 0xf1, 0x8d, 0x36, 0x39],
);
const CLSID_XDISPLAY_IMPL: Guid = Guid::new(
    0x03f0_fe74,
    0xfdd9,
    0x4e5c,
    [0xb6, 0x30, 0xf9, 0x33, 0x9c, 0x47, 0xac, 0xc5],
);
const CLSID_XGAME_UI_IMPL: Guid = Guid::new(
    0xdfcd_4649,
    0x4ff8,
    0x4043,
    [0xba, 0x07, 0x35, 0xd6, 0x07, 0xdf, 0x98, 0xb0],
);
const CLSID_XGAME_EVENT_IMPL: Guid = Guid::new(
    0xbbfb_dcc7,
    0xbfe7,
    0x409b,
    [0xa5, 0xca, 0xed, 0xf0, 0x54, 0x96, 0x0b, 0x4d],
);
const CLSID_XGAME_STREAMING_IMPL: Guid = Guid::new(
    0x0a21_92aa,
    0xb2d5,
    0x4d58,
    [0x83, 0xbe, 0x38, 0x3b, 0x6d, 0x80, 0x79, 0x9e],
);
const CLSID_XAPP_CAPTURE_IMPL: Guid = Guid::new(
    0xa4f1_aee2,
    0x4bf1,
    0x4485,
    [0xb0, 0x08, 0xa7, 0xc2, 0x6d, 0x52, 0xac, 0x27],
);
const CLSID_XAPP_CAPTURE_METADATA_IMPL: Guid = Guid::new(
    0x186d_5592,
    0xa72d,
    0x45fb,
    [0x95, 0x60, 0x11, 0xae, 0xd0, 0xe6, 0x64, 0x7a],
);
const CLSID_XPERSISTENT_LOCAL_STORAGE_IMPL: Guid = Guid::new(
    0xf4fa_f4d4,
    0x2d04,
    0x4fce,
    [0xb3, 0xe0, 0x47, 0x4a, 0x71, 0x3a, 0x3e, 0x84],
);

#[unsafe(no_mangle)]
pub unsafe extern "system" fn QueryApiImpl(
    runtime_class_id: *const Guid,
    interface_id: *const Guid,
    out: *mut *mut c_void,
) -> HResult {
    if runtime_class_id.is_null() || interface_id.is_null() || out.is_null() {
        return E_POINTER;
    }
    unsafe { out.write(ptr::null_mut()) };
    let class = unsafe { &*runtime_class_id };
    if *class == CLSID_XUSER_IMPL {
        return unsafe { xuser::query_interface(interface_id, out) };
    }
    if *class == CLSID_XTHREADING_IMPL {
        if std::env::var_os("BMCBL_USE_NATIVE_THREADING").is_some()
            && let Some(result) = native_threading_query(interface_id, out)
        {
            return result;
        }
        return crate::xasync::task_queue::query_interface(interface_id, out);
    }
    if *class == CLSID_XGAME_IMPL {
        return unsafe { game_query_interface(ptr::null_mut(), interface_id, out) };
    }
    if *class == CLSID_XSYSTEM_IMPL {
        return unsafe { system_query_interface(ptr::null_mut(), interface_id, out) };
    }
    if *class == CLSID_XSYSTEM_ANALYTICS_IMPL {
        return unsafe { analytics_query_interface(ptr::null_mut(), interface_id, out) };
    }
    if *class == CLSID_XGAMERUNTIME_FEATURE_IMPL {
        return unsafe { feature_query_interface(ptr::null_mut(), interface_id, out) };
    }
    if *class == CLSID_XNETWORKING_IMPL {
        return unsafe { networking_query_interface(ptr::null_mut(), interface_id, out) };
    }
    if *class == CLSID_XGAMESAVE_IMPL {
        return unsafe { crate::xgamesave::query_interface(interface_id, out) };
    }
    if *class == CLSID_XSTORE_IMPL {
        return unsafe { crate::xstore::interface::query_interface(interface_id, out) };
    }
    if *class == CLSID_XPACKAGE_IMPL {
        return unsafe { crate::services::xpackage::query_interface(interface_id, out) };
    }
    if *class == CLSID_XACCESSIBILITY_IMPL {
        return unsafe { crate::services::xaccessibility::query_interface(interface_id, out) };
    }
    if *class == CLSID_XGAME_INVITE_IMPL {
        return unsafe { crate::services::xgame_invite::query_interface(interface_id, out) };
    }
    if *class == CLSID_XERROR_IMPL {
        return unsafe { crate::services::xerror::query_interface(interface_id, out) };
    }
    if *class == CLSID_XGAME_PROTOCOL_IMPL {
        return unsafe { crate::services::xgame_protocol::query_interface(interface_id, out) };
    }
    if *class == CLSID_XUSER_DEVICE_IMPL {
        return unsafe { crate::xuser::xuser_device::query_interface(interface_id, out) };
    }
    if *class == CLSID_XGAME_ACTIVATION_IMPL {
        return unsafe { crate::services::xgame_activation::query_interface(interface_id, out) };
    }
    if *class == CLSID_XLAUNCHER_IMPL {
        return unsafe { crate::services::xlauncher::query_interface(interface_id, out) };
    }
    if *class == CLSID_XDISPLAY_IMPL {
        return unsafe { crate::services::xdisplay::query_interface(interface_id, out) };
    }
    if *class == CLSID_XGAME_UI_IMPL {
        return unsafe { crate::services::xgame_ui::query_interface(interface_id, out) };
    }
    if *class == CLSID_XGAME_EVENT_IMPL {
        return unsafe { crate::services::xgame_event::query_interface(interface_id, out) };
    }
    if *class == CLSID_XGAME_STREAMING_IMPL {
        return unsafe { crate::services::xgamestreaming::query_interface(interface_id, out) };
    }
    if *class == CLSID_XAPP_CAPTURE_IMPL {
        return unsafe { crate::services::xappcapture::query_capture_interface(interface_id, out) };
    }
    if *class == CLSID_XAPP_CAPTURE_METADATA_IMPL {
        return unsafe { crate::services::xappcapture::query_metadata_interface(interface_id, out) };
    }
    if *class == CLSID_XPERSISTENT_LOCAL_STORAGE_IMPL {
        return unsafe { crate::services::xpersistent_local_storage::query_interface(interface_id, out) };
    }
    // WineGDK and Microsoft's runtime use E_NOTIMPL for unsupported or
    // optional runtime classes; libxgameruntime treats REGDB_E_CLASSNOTREG
    // (and E_NOINTERFACE in some paths) as a fatal missing dependency.
    E_NOTIMPL
}

#[unsafe(no_mangle)]
pub unsafe extern "system" fn InitializeApiImpl(gdk_version: u32, gs_version: u32) -> HResult {
    initialize_api_ex2(gdk_version, gs_version, 0, ptr::null())
}

#[unsafe(no_mangle)]
pub unsafe extern "system" fn InitializeApiImplEx(
    gdk_version: u32,
    gs_version: u32,
    mode: u8,
) -> HResult {
    initialize_api_ex2(gdk_version, gs_version, mode, ptr::null())
}

#[unsafe(no_mangle)]
pub unsafe extern "system" fn InitializeApiImplEx2(
    gdk_version: u32,
    gs_version: u32,
    mode: u8,
    options: *const c_void,
) -> HResult {
    initialize_api_ex2(gdk_version, gs_version, mode, options)
}

#[unsafe(no_mangle)]
pub unsafe extern "system" fn UninitializeApiImpl() -> HResult {
    INITIALIZED.store(false, Ordering::Release);
    S_OK
}

#[unsafe(no_mangle)]
pub unsafe extern "system" fn XErrorReport(status: HResult, message: *const c_char) -> HResult {
    // The message is title-supplied free text and may echo URLs or service
    // responses; log only its presence, never its content.
    log::warn(&format!(
        "XErrorReport status=0x{:08X} message_bytes={}",
        status as u32,
        if message.is_null() {
            0
        } else {
            unsafe { CStr::from_ptr(message) }.to_bytes().len()
        }
    ));
    crate::services::xerror::report(status, message);
    S_OK
}

#[unsafe(no_mangle)]
pub unsafe extern "system" fn XGameRuntimeInitialize() -> HResult {
    initialize_api_ex2(0, 0, 0, ptr::null())
}

#[unsafe(no_mangle)]
pub unsafe extern "system" fn XGameRuntimeUninitialize() {
    INITIALIZED.store(false, Ordering::Release);
}

#[unsafe(no_mangle)]
pub unsafe extern "system" fn DllCanUnloadNow() -> HResult {
    1 // S_FALSE
}

#[unsafe(no_mangle)]
pub unsafe extern "system" fn DllGetClassObject(
    _class_id: *const Guid,
    _interface_id: *const Guid,
    _out: *mut *mut c_void,
) -> HResult {
    E_NOTIMPL
}

/// In-process host handoff used by BLoader after it validates the one-way
/// launcher pipe. The payload is parsed immediately and never persisted.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn XGameRuntimeSetHostSession(
    payload: *const u8,
    payload_len: usize,
) -> HResult {
    if payload.is_null() || payload_len == 0 {
        return E_POINTER;
    }
    let bytes = unsafe { std::slice::from_raw_parts(payload, payload_len) };
    // The loader calls this again whenever it receives a renewed or replaced
    // account session. Replacing it runs the full XUser lifecycle: the old
    // account's presence is cleared and it is signed out before the new
    // session takes over, then subscribers learn the user signed in again.
    match crate::session::parse_session(bytes) {
        Ok(session) => {
            state::mark_host_installed();
            crate::session::lifecycle::replace_session(session);
            log::info(&format!(
                "accepted in-process host session | bytes={payload_len} | since_init_ms={}",
                startup_elapsed_ms().map_or_else(|| "n/a".to_string(), |value| value.to_string())
            ));
            S_OK
        }
        Err(error) => {
            log::warn(&format!("rejected in-process host session | reason={error}"));
            E_INVALIDARG
        }
    }
}

// Keep `state` and `xuser` referenced on non-Windows host checks.
#[allow(dead_code)]
fn host_reference() {
    let _ = take_session;
    let _ = xuser::valid_user;
    let _ = FULL_TRUST.load(Ordering::Relaxed);
    let _ = DOWNLOAD_BANDWIDTH_UNRESTRICTED.load(Ordering::Relaxed);
}

/// Loader extension: notifies the runtime of desktop app lifecycle changes so
/// presence heartbeats pause while suspended and resume with the active
/// record afterwards (the official Windows runtime receives these from the
/// app-state change notification; Wine runners have no such notification).
#[unsafe(no_mangle)]
pub unsafe extern "system" fn XGameRuntimeSetSuspended(suspended: u8) -> HResult {
    crate::session::refresh::set_presence_suspended(suspended != 0);
    S_OK
}

/// Loader extension: registers the in-process function that forwards title
/// license requests up to the launcher. Called by BLoader exactly once per
/// process after the host session has been handed over.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn XGameRuntimeSetLicenseForwarder(
    forwarder: Option<unsafe extern "system" fn(u64, *const u8, usize) -> HResult>,
) -> HResult {
    unsafe { crate::xstore::forward::XGameRuntimeSetLicenseForwarder(forwarder) }
}

/// Loader extension: delivers the launcher's answer for a previously
/// submitted license request. Called from the loader's session reader thread.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn XGameRuntimeDeliverLicenseAnswer(
    request_id: u64,
    status: HResult,
    payload: *const u8,
    payload_len: usize,
) -> HResult {
    unsafe { crate::xstore::forward::XGameRuntimeDeliverLicenseAnswer(request_id, status, payload, payload_len) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_microsoft_game_config_fields() {
        let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<Game configVersion="1">
  <TitleId>896928775</TitleId>
  <MSAAppId>00000000402b5328</MSAAppId>
  <MSAFullTrust>true</MSAFullTrust>
</Game>"#;
        assert_eq!(xml_tag_value(xml, "TitleId").as_deref(), Some("896928775"));
        assert_eq!(
            xml_tag_value(xml, "MSAAppId").as_deref(),
            Some("00000000402b5328")
        );
        assert_eq!(xml_tag_value(xml, "Missing"), None);
    }

    #[test]
    fn unknown_class_returns_not_implemented() {
        let class = Guid::new(1, 2, 3, [4; 8]);
        let iid = Guid::new(5, 6, 7, [8; 8]);
        let mut out: *mut c_void = ptr::null_mut();
        assert_eq!(unsafe { QueryApiImpl(&class, &iid, &mut out) }, E_NOTIMPL);
    }

    #[test]
    fn dispatches_activation_launcher_and_display_classes() {
        let activation_iid = Guid::new(
            0x2e4f_76fe,
            0x0fc7,
            0x461e,
            [0xab, 0x4d, 0xa4, 0x49, 0x94, 0x34, 0xc3, 0xcf],
        );
        let display_iid = Guid::new(
            0x35f0_7670,
            0x706e,
            0x4bfb,
            [0x94, 0x76, 0x09, 0x07, 0x98, 0xc5, 0xeb, 0xf3],
        );
        let game_ui_iid = Guid::new(
            0xeaf6_69df,
            0x5542,
            0x4590,
            [0x99, 0xa3, 0x8d, 0xc0, 0x61, 0xf8, 0x37, 0xcc],
        );
        let game_event_iid = Guid::new(
            0xbbfb_dcc7,
            0xbfe7,
            0x409b,
            [0xa5, 0xca, 0xed, 0xf0, 0x54, 0x96, 0x0b, 0x4d],
        );
        let game_streaming_iid = Guid::new(
            0x5778_6622,
            0x6605,
            0x46d0,
            [0xb9, 0x17, 0x0f, 0x22, 0xbb, 0xcd, 0x9c, 0x52],
        );
        let app_capture_iid = Guid::new(
            0x22e6_72d7,
            0xb4e3,
            0x406c,
            [0xbd, 0x50, 0x8f, 0x0d, 0x25, 0x23, 0x6f, 0x9e],
        );
        let app_capture_metadata_iid = Guid::new(
            0x186d_5592,
            0xa72d,
            0x45fb,
            [0x95, 0x60, 0x11, 0xae, 0xd0, 0xe6, 0x64, 0x7a],
        );
        let persistent_storage_iid = Guid::new(
            0x41a4_e10c,
            0x5a7e,
            0x41d9,
            [0x8c, 0x37, 0x37, 0xbd, 0xe6, 0x2a, 0x07, 0xd6],
        );
        let gamesave2_iid = Guid::new(
            0xab4a_e4fb,
            0x6508,
            0x4950,
            [0xa0, 0x32, 0x45, 0xfd, 0x4b, 0xf8, 0xc4, 0x3b],
        );
        for (class, iid) in [
            (CLSID_XGAME_ACTIVATION_IMPL, activation_iid),
            (CLSID_XLAUNCHER_IMPL, CLSID_XLAUNCHER_IMPL),
            (CLSID_XDISPLAY_IMPL, display_iid),
            (CLSID_XGAME_UI_IMPL, game_ui_iid),
            (CLSID_XGAME_EVENT_IMPL, game_event_iid),
            (CLSID_XGAME_STREAMING_IMPL, game_streaming_iid),
            (CLSID_XAPP_CAPTURE_IMPL, app_capture_iid),
            (CLSID_XAPP_CAPTURE_METADATA_IMPL, app_capture_metadata_iid),
            (
                CLSID_XPERSISTENT_LOCAL_STORAGE_IMPL,
                persistent_storage_iid,
            ),
            (CLSID_XGAMESAVE_IMPL, gamesave2_iid),
        ] {
            let mut out: *mut c_void = ptr::null_mut();
            assert_eq!(unsafe { QueryApiImpl(&class, &iid, &mut out) }, S_OK);
            assert!(!out.is_null());
        }
    }
}
