// SPDX-License-Identifier: GPL-3.0-only
//! IXPackageImpl .. IXPackageImpl4: package identity, installation state and chunks.

use core::ffi::{c_char, c_void};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex, OnceLock};

use crate::abi::{
    E_NOINTERFACE, E_NOT_SUFFICIENT_BUFFER, E_POINTER, Guid, HResult, IID_IUNKNOWN, S_OK,
    XAsyncBlock, XTaskQueueRegistrationToken,
};

const IID_IXPACKAGE_IMPL: Guid = Guid::new(
    0x3720_de07,
    0xe8e4,
    0x44a3,
    [0xad, 0x32, 0xb3, 0x59, 0xe8, 0xad, 0xbe, 0x55],
);
const IID_IXPACKAGE_IMPL2: Guid = Guid::new(
    0xf92d_8712,
    0x2b27,
    0x4d8a,
    [0xbf, 0x01, 0x11, 0xa6, 0xf8, 0xe3, 0xeb, 0x42],
);
const IID_IXPACKAGE_IMPL3: Guid = Guid::new(
    0xe2a4_734b,
    0x2f4a,
    0x456d,
    [0xaa, 0x8f, 0xd0, 0x65, 0xe0, 0x4f, 0xb2, 0x09],
);
const IID_IXPACKAGE_IMPL4: Guid = Guid::new(
    0x0b9d_556e,
    0xab70,
    0x43f4,
    [0xba, 0xa0, 0x99, 0x99, 0xac, 0x4c, 0xb0, 0x40],
);

const PACKAGE_IDENTIFIER: &[u8] = b"Microsoft.MinecraftUWP_8wekyb3d8bbwe";
static VTABLE: OnceLock<PackageVtable> = OnceLock::new();
static OBJECT: OnceLock<PackageObject> = OnceLock::new();
static TOKEN: AtomicU64 = AtomicU64::new(1);

struct MountHandle {
    path: Vec<u8>,
}

static MOUNTS: LazyLock<Mutex<HashMap<usize, MountHandle>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));
static NEXT_MOUNT: AtomicU64 = AtomicU64::new(1);

/// Registers an opaque mount token with a UTF-8 path so XPackageGetMountPath
/// and XPersistentLocalStorageMountForPackage share one lifetime model.
pub(crate) fn create_mount_handle(path: &str) -> *mut c_void {
    let mut bytes = path.as_bytes().to_vec();
    bytes.push(0);
    let token = NEXT_MOUNT.fetch_add(1, Ordering::Relaxed);
    MOUNTS
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .insert(token as usize, MountHandle { path: bytes });
    token as usize as *mut c_void
}

#[repr(C)]
struct PackageVtable {
    slots: [usize; 42],
}

#[repr(C)]
struct PackageObject {
    vtable: *const PackageVtable,
}

#[repr(C)]
struct InstallationMonitor {
    _private: u8,
}

#[repr(C)]
struct InstallationProgress {
    total_bytes: u64,
    installed_bytes: u64,
    launch_bytes: u64,
    launchable: u8,
    completed: u8,
}

#[repr(C)]
struct WriteStats {
    interval: u64,
    budget: u64,
    elapsed: u64,
    bytes_written: u64,
}

unsafe impl Send for PackageObject {}
unsafe impl Sync for PackageObject {}

fn object() -> *mut c_void {
    let object = OBJECT.get_or_init(|| PackageObject {
        vtable: VTABLE.get_or_init(|| PackageVtable {
            slots: [
                object_query_interface as *const () as usize,
                add_ref as *const () as usize,
                release as *const () as usize,
                get_current_process_package_identifier as *const () as usize,
                is_packaged_process as *const () as usize,
                create_installation_monitor as *const () as usize,
                close_installation_monitor as *const () as usize,
                get_installation_progress as *const () as usize,
                update_installation_monitor as *const () as usize,
                register_installation_progress_changed as *const () as usize,
                unregister_installation_progress_changed as *const () as usize,
                get_user_locale as *const () as usize,
                find_chunk_availability as *const () as usize,
                enumerate_chunk_availability as *const () as usize,
                change_chunk_install_order as *const () as usize,
                install_chunks as *const () as usize,
                install_chunks_async as *const () as usize,
                install_chunks_result as *const () as usize,
                estimate_download_size as *const () as usize,
                uninstall_chunks as *const () as usize,
                stub_ok as *const () as usize,
                stub_ok as *const () as usize,
                unregister_package_installed as *const () as usize,
                stub_ok as *const () as usize,
                get_mount_path_size as *const () as usize,
                get_mount_path as *const () as usize,
                close_mount_handle as *const () as usize,
                stub_ok as *const () as usize,
                enumerate_packages as *const () as usize,
                register_package_installed as *const () as usize,
                get_write_stats as *const () as usize,
                stub_ok as *const () as usize,
                uninstall_uwp_instance as *const () as usize,
                enumerate_features as *const () as usize,
                uninstall_package as *const () as usize,
                enumerate_packages as *const () as usize,
                register_package_installed as *const () as usize,
                mount_with_ui_async as *const () as usize,
                mount_with_ui_result as *const () as usize,
                enumerate_packages as *const () as usize,
                register_package_installed as *const () as usize,
                get_kind as *const () as usize,
            ],
        }),
    });
    (object as *const PackageObject).cast_mut().cast()
}

pub unsafe fn query_interface(iid: *const Guid, out: *mut *mut c_void) -> HResult {
    if iid.is_null() || out.is_null() {
        return E_POINTER;
    }
    let iid = unsafe { &*iid };
    if *iid == IID_IUNKNOWN
        || *iid == IID_IXPACKAGE_IMPL
        || *iid == IID_IXPACKAGE_IMPL2
        || *iid == IID_IXPACKAGE_IMPL3
        || *iid == IID_IXPACKAGE_IMPL4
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
    unsafe { crate::services::xpackage::query_interface(iid, out) }
}

unsafe extern "system" fn add_ref(_this: *mut c_void) -> u32 {
    2
}

unsafe extern "system" fn release(_this: *mut c_void) -> u32 {
    1
}

unsafe extern "system" fn stub_ok() -> HResult {
    S_OK
}

fn copy_string(bytes: &[u8], size: usize, buffer: *mut c_char) -> HResult {
    if buffer.is_null() || size == 0 {
        return E_NOT_SUFFICIENT_BUFFER;
    }
    if bytes.len() + 1 > size {
        return E_NOT_SUFFICIENT_BUFFER;
    }
    unsafe {
        core::ptr::copy_nonoverlapping(bytes.as_ptr(), buffer.cast::<u8>(), bytes.len());
        buffer.cast::<u8>().add(bytes.len()).write(0);
    }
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

unsafe extern "system" fn get_current_process_package_identifier(
    _this: *mut c_void,
    buffer_size: usize,
    buffer: *mut c_char,
) -> HResult {
    copy_string(PACKAGE_IDENTIFIER, buffer_size, buffer)
}

unsafe extern "system" fn is_packaged_process(_this: *mut c_void) -> u8 {
    1
}

unsafe extern "system" fn create_installation_monitor(
    _this: *mut c_void,
    _package_identifier: *const c_char,
    _selector_count: u32,
    _selectors: *const c_void,
    _minimum_interval_ms: u32,
    _queue: *mut c_void,
    out: *mut *mut c_void,
) -> HResult {
    if out.is_null() {
        return E_POINTER;
    }
    let monitor = Box::into_raw(Box::new(InstallationMonitor { _private: 0 }));
    unsafe { out.write(monitor.cast()) };
    S_OK
}

unsafe extern "system" fn close_installation_monitor(_this: *mut c_void, monitor: *mut c_void) {
    if !monitor.is_null() {
        unsafe { drop(Box::from_raw(monitor.cast::<InstallationMonitor>())) };
    }
}

unsafe extern "system" fn get_installation_progress(
    _this: *mut c_void,
    _monitor: *mut c_void,
    progress: *mut InstallationProgress,
) {
    if progress.is_null() {
        return;
    }
    unsafe {
        progress.write(InstallationProgress {
            total_bytes: 0,
            installed_bytes: 0,
            launch_bytes: 0,
            launchable: 1,
            completed: 1,
        })
    };
}

unsafe extern "system" fn update_installation_monitor(
    _this: *mut c_void,
    _monitor: *mut c_void,
) -> u8 {
    0
}

unsafe extern "system" fn register_installation_progress_changed(
    _this: *mut c_void,
    _monitor: *mut c_void,
    _context: *mut c_void,
    _callback: *const c_void,
    token: *mut XTaskQueueRegistrationToken,
) -> HResult {
    register_token(token)
}

unsafe extern "system" fn unregister_installation_progress_changed(
    _this: *mut c_void,
    _monitor: *mut c_void,
    _token: XTaskQueueRegistrationToken,
    _wait: u8,
) -> u8 {
    1
}

unsafe extern "system" fn get_user_locale(
    _this: *mut c_void,
    locale_size: usize,
    locale: *mut c_char,
) -> HResult {
    let locale_bytes: &[u8] = if std::env::var("LANG")
        .unwrap_or_default()
        .to_ascii_lowercase()
        .starts_with("zh")
    {
        b"zh-CN"
    } else {
        b"en-US"
    };
    copy_string(locale_bytes, locale_size, locale)
}

unsafe extern "system" fn find_chunk_availability(
    _this: *mut c_void,
    _package_identifier: *const c_char,
    _selector_count: u32,
    _selectors: *const c_void,
    availability: *mut u32,
) -> HResult {
    if availability.is_null() {
        return E_POINTER;
    }
    unsafe { availability.write(0) };
    S_OK
}

unsafe extern "system" fn enumerate_chunk_availability(
    _this: *mut c_void,
    _package_identifier: *const c_char,
    _selector_type: u32,
    _context: *mut c_void,
    _callback: *const c_void,
) -> HResult {
    S_OK
}

unsafe extern "system" fn change_chunk_install_order(
    _this: *mut c_void,
    _package_identifier: *const c_char,
    _selector_count: u32,
    _selectors: *const c_void,
) -> HResult {
    S_OK
}

unsafe extern "system" fn install_chunks(
    _this: *mut c_void,
    _package_identifier: *const c_char,
    _selector_count: u32,
    _selectors: *mut c_void,
    _minimum_interval_ms: u32,
    _suppress_confirmation: u8,
    _queue: *mut c_void,
    out: *mut *mut c_void,
) -> HResult {
    if out.is_null() {
        return E_POINTER;
    }
    let monitor = Box::into_raw(Box::new(InstallationMonitor { _private: 0 }));
    unsafe { out.write(monitor.cast()) };
    S_OK
}

unsafe extern "system" fn install_chunks_async(
    _this: *mut c_void,
    _package_identifier: *const c_char,
    _selector_count: u32,
    _selectors: *mut c_void,
    _minimum_interval_ms: u32,
    _suppress_confirmation: u8,
    async_block: *mut XAsyncBlock,
) -> HResult {
    unsafe { crate::xasync::begin_generic(async_block) }
}

unsafe extern "system" fn install_chunks_result(
    _this: *mut c_void,
    async_block: *mut XAsyncBlock,
    out: *mut *mut c_void,
) -> HResult {
    if out.is_null() {
        return E_POINTER;
    }
    let status = unsafe { crate::xasync::finish_generic(async_block) };
    if status < 0 {
        return status;
    }
    let monitor = Box::into_raw(Box::new(InstallationMonitor { _private: 0 }));
    unsafe { out.write(monitor.cast()) };
    S_OK
}

unsafe extern "system" fn estimate_download_size(
    _this: *mut c_void,
    _package_identifier: *const c_char,
    _selector_count: u32,
    _selectors: *mut c_void,
    download_size: *mut u64,
    should_present: *mut u8,
) -> HResult {
    if download_size.is_null() {
        return E_POINTER;
    }
    unsafe {
        download_size.write(0);
        if !should_present.is_null() {
            should_present.write(0);
        }
    };
    S_OK
}

unsafe extern "system" fn uninstall_chunks(
    _this: *mut c_void,
    _package_identifier: *const c_char,
    _selector_count: u32,
    _selectors: *mut c_void,
) -> HResult {
    S_OK
}

unsafe extern "system" fn unregister_package_installed(
    _this: *mut c_void,
    _token: XTaskQueueRegistrationToken,
    _wait: u8,
) -> u8 {
    1
}

unsafe extern "system" fn get_mount_path_size(
    _this: *mut c_void,
    mount: *mut c_void,
    path_size: *mut usize,
) -> HResult {
    if path_size.is_null() {
        return E_POINTER;
    }
    let size = MOUNTS
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .get(&(mount as usize))
        .map(|handle| handle.path.len())
        .unwrap_or(1);
    unsafe { path_size.write(size) };
    S_OK
}

unsafe extern "system" fn get_mount_path(
    _this: *mut c_void,
    mount: *mut c_void,
    path_size: usize,
    path: *mut c_char,
) -> HResult {
    let mounts = MOUNTS.lock().unwrap_or_else(|error| error.into_inner());
    if let Some(handle) = mounts.get(&(mount as usize)) {
        if path.is_null() {
            return E_POINTER;
        }
        if path_size < handle.path.len() {
            return E_NOT_SUFFICIENT_BUFFER;
        }
        unsafe {
            core::ptr::copy_nonoverlapping(
                handle.path.as_ptr(),
                path.cast::<u8>(),
                handle.path.len(),
            );
        }
        return S_OK;
    }
    drop(mounts);
    copy_string(b"", path_size, path)
}

unsafe extern "system" fn close_mount_handle(_this: *mut c_void, mount: *mut c_void) {
    MOUNTS
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .remove(&(mount as usize));
}

unsafe extern "system" fn enumerate_packages(
    _this: *mut c_void,
    _kind: u32,
    _scope: u32,
    _context: *mut c_void,
    _callback: *const c_void,
) -> HResult {
    S_OK
}

unsafe extern "system" fn register_package_installed(
    _this: *mut c_void,
    _queue: *mut c_void,
    _context: *mut c_void,
    _callback: *const c_void,
    token: *mut XTaskQueueRegistrationToken,
) -> HResult {
    register_token(token)
}

unsafe extern "system" fn get_write_stats(_this: *mut c_void, stats: *mut WriteStats) -> HResult {
    if stats.is_null() {
        return E_POINTER;
    }
    unsafe {
        stats.write(WriteStats {
            interval: 0,
            budget: 0,
            elapsed: 0,
            bytes_written: 0,
        })
    };
    S_OK
}

unsafe extern "system" fn uninstall_uwp_instance(
    _this: *mut c_void,
    _package_name: *const c_char,
) -> HResult {
    S_OK
}

unsafe extern "system" fn enumerate_features(
    _this: *mut c_void,
    _package_identifier: *const c_char,
    _context: *mut c_void,
    _callback: *const c_void,
) -> HResult {
    S_OK
}

unsafe extern "system" fn uninstall_package(
    _this: *mut c_void,
    _package_identifier: *const c_char,
) -> u8 {
    0
}

unsafe extern "system" fn mount_with_ui_async(
    _this: *mut c_void,
    _package_identifier: *const c_char,
    async_block: *mut XAsyncBlock,
) -> HResult {
    unsafe { crate::xasync::begin_generic(async_block) }
}

unsafe extern "system" fn mount_with_ui_result(
    _this: *mut c_void,
    async_block: *mut XAsyncBlock,
    mount: *mut *mut c_void,
) -> HResult {
    if mount.is_null() {
        return E_POINTER;
    }
    let status = unsafe { crate::xasync::finish_generic(async_block) };
    if status < 0 {
        return status;
    }
    unsafe { mount.write(core::ptr::null_mut()) };
    S_OK
}

unsafe extern "system" fn get_kind(
    _this: *mut c_void,
    _package_identifier: *const c_char,
    kind: *mut u32,
) -> HResult {
    if kind.is_null() {
        return E_POINTER;
    }
    unsafe { kind.write(0) };
    S_OK
}
