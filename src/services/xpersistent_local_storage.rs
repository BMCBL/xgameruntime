// SPDX-License-Identifier: GPL-3.0-only
//! IXPersistentLocalStorageImpl family: persistent game-local directory path,
//! free-space reporting and package mount handles.

use core::ffi::{c_char, c_void};
use std::path::PathBuf;
use std::sync::OnceLock;

use crate::abi::{
    E_NOINTERFACE, E_NOT_SUFFICIENT_BUFFER, E_POINTER, Guid, HResult, IID_IUNKNOWN, S_OK,
    XAsyncBlock,
};

const IID_IXPERSISTENT_LOCAL_STORAGE_IMPL: Guid = Guid::new(
    0xf4fa_f4d4,
    0x2d04,
    0x4fce,
    [0xb3, 0xe0, 0x47, 0x4a, 0x71, 0x3a, 0x3e, 0x84],
);
const IID_IXPERSISTENT_LOCAL_STORAGE_IMPL2: Guid = Guid::new(
    0xd294_11df,
    0x0794,
    0x4553,
    [0x8b, 0x27, 0x95, 0xfc, 0x02, 0xd0, 0xf7, 0x5d],
);
const IID_IXPERSISTENT_LOCAL_STORAGE_IMPL3: Guid = Guid::new(
    0x41a4_e10c,
    0x5a7e,
    0x41d9,
    [0x8c, 0x37, 0x37, 0xbd, 0xe6, 0x2a, 0x07, 0xd6],
);

#[repr(C)]
struct SpaceInfo {
    available_free_bytes: u64,
    total_free_bytes: u64,
    used_bytes: u64,
    total_bytes: u64,
}

static VTABLE: OnceLock<LocalStorageVtable> = OnceLock::new();
static OBJECT: OnceLock<LocalStorageObject> = OnceLock::new();

#[repr(C)]
struct LocalStorageVtable {
    slots: [usize; 9],
}

#[repr(C)]
struct LocalStorageObject {
    vtable: *const LocalStorageVtable,
}

unsafe impl Send for LocalStorageObject {}
unsafe impl Sync for LocalStorageObject {}

fn object() -> *mut c_void {
    let object = OBJECT.get_or_init(|| LocalStorageObject {
        vtable: VTABLE.get_or_init(|| LocalStorageVtable {
            slots: [
                object_query_interface as *const () as usize,
                add_ref as *const () as usize,
                release as *const () as usize,
                get_path_size as *const () as usize,
                get_path as *const () as usize,
                get_space_info as *const () as usize,
                prompt_user_for_space_async as *const () as usize,
                prompt_user_for_space_result as *const () as usize,
                mount_for_package as *const () as usize,
            ],
        }),
    });
    (object as *const LocalStorageObject).cast_mut().cast()
}

pub unsafe fn query_interface(iid: *const Guid, out: *mut *mut c_void) -> HResult {
    if iid.is_null() || out.is_null() {
        return E_POINTER;
    }
    let iid = unsafe { &*iid };
    if [
        IID_IUNKNOWN,
        IID_IXPERSISTENT_LOCAL_STORAGE_IMPL,
        IID_IXPERSISTENT_LOCAL_STORAGE_IMPL2,
        IID_IXPERSISTENT_LOCAL_STORAGE_IMPL3,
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
    unsafe { crate::services::xpersistent_local_storage::query_interface(iid, out) }
}

unsafe extern "system" fn add_ref(_this: *mut c_void) -> u32 {
    2
}

unsafe extern "system" fn release(_this: *mut c_void) -> u32 {
    1
}

fn storage_root() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("USERPROFILE")
                .map(|profile| PathBuf::from(profile).join("AppData").join("Local"))
        })
        .unwrap_or_else(std::env::temp_dir);
    base.join("xgameruntime").join("PersistentLocalStorage")
}

fn storage_path() -> String {
    storage_root().to_string_lossy().into_owned()
}

#[cfg(windows)]
fn disk_space(path: &PathBuf) -> (u64, u64) {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetDiskFreeSpaceExW(
            directory: *const u16,
            available: *mut u64,
            total: *mut u64,
            free: *mut u64,
        ) -> i32;
    }
    let wide: Vec<u16> = path
        .to_string_lossy()
        .encode_utf16()
        .chain(core::iter::once(0))
        .collect();
    let mut available = 0u64;
    let mut total = 0u64;
    let ok = unsafe {
        GetDiskFreeSpaceExW(
            wide.as_ptr(),
            &mut available,
            &mut total,
            core::ptr::null_mut(),
        )
    };
    if ok != 0 {
        return (available, total);
    }
    // The storage root may not exist yet on a fresh install; the volume that
    // holds it still answers once the directory has been created.
    let _ = std::fs::create_dir_all(path);
    let ok = unsafe {
        GetDiskFreeSpaceExW(
            wide.as_ptr(),
            &mut available,
            &mut total,
            core::ptr::null_mut(),
        )
    };
    if ok != 0 {
        (available, total)
    } else {
        (0, 0)
    }
}

#[cfg(not(windows))]
fn disk_space(_path: &PathBuf) -> (u64, u64) {
    (1 << 40, 1 << 41)
}

fn used_bytes(root: &PathBuf) -> u64 {
    fn walk(path: &PathBuf, total: &mut u64) {
        let Ok(entries) = std::fs::read_dir(path) else {
            return;
        };
        for entry in entries.flatten() {
            let Ok(metadata) = entry.metadata() else {
                continue;
            };
            if metadata.is_dir() {
                walk(&entry.path(), total);
            } else {
                *total = total.saturating_add(metadata.len());
            }
        }
    }
    let mut total = 0u64;
    walk(root, &mut total);
    total
}

unsafe extern "system" fn get_path_size(
    _this: *mut c_void,
    path_size: *mut usize,
) -> HResult {
    if path_size.is_null() {
        return E_POINTER;
    }
    let len = storage_path().len() + 1;
    unsafe { path_size.write(len) };
    S_OK
}

unsafe extern "system" fn get_path(
    _this: *mut c_void,
    path_size: usize,
    path: *mut c_char,
    path_used: *mut usize,
) -> HResult {
    if path.is_null() {
        return E_POINTER;
    }
    let value = storage_path();
    let required = value.len() + 1;
    if path_size < required {
        return E_NOT_SUFFICIENT_BUFFER;
    }
    let _ = std::fs::create_dir_all(storage_root());
    unsafe {
        core::ptr::copy_nonoverlapping(value.as_ptr(), path.cast::<u8>(), value.len());
        path.add(value.len()).write(0);
    }
    if !path_used.is_null() {
        unsafe { path_used.write(required) };
    }
    S_OK
}

unsafe extern "system" fn get_space_info(_this: *mut c_void, info: *mut SpaceInfo) -> HResult {
    if info.is_null() {
        return E_POINTER;
    }
    let root = storage_root();
    let (available, total) = disk_space(&root);
    let used = used_bytes(&root);
    unsafe {
        info.write(SpaceInfo {
            available_free_bytes: available,
            total_free_bytes: available,
            used_bytes: used,
            total_bytes: total,
        });
    }
    S_OK
}

unsafe extern "system" fn prompt_user_for_space_async(
    _this: *mut c_void,
    _requested_bytes: u64,
    async_block: *mut XAsyncBlock,
) -> HResult {
    if async_block.is_null() {
        return E_POINTER;
    }
    unsafe { crate::xasync::begin_generic(async_block) }
}

unsafe extern "system" fn prompt_user_for_space_result(
    _this: *mut c_void,
    async_block: *mut XAsyncBlock,
) -> HResult {
    if async_block.is_null() {
        return E_POINTER;
    }
    unsafe { crate::xasync::finish_generic(async_block) }
}

unsafe extern "system" fn mount_for_package(
    _this: *mut c_void,
    _package_identifier: *const c_char,
    mount_handle: *mut *mut c_void,
) -> HResult {
    if mount_handle.is_null() {
        return E_POINTER;
    }
    let _ = std::fs::create_dir_all(storage_root());
    let handle = crate::services::xpackage::create_mount_handle(&storage_path());
    unsafe { mount_handle.write(handle) };
    S_OK
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_every_documented_interface_revision() {
        for iid in [
            IID_IUNKNOWN,
            IID_IXPERSISTENT_LOCAL_STORAGE_IMPL,
            IID_IXPERSISTENT_LOCAL_STORAGE_IMPL2,
            IID_IXPERSISTENT_LOCAL_STORAGE_IMPL3,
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
    fn path_round_trips_through_size_and_buffer() {
        let mut out = core::ptr::null_mut();
        assert_eq!(
            unsafe { query_interface(&IID_IXPERSISTENT_LOCAL_STORAGE_IMPL3, &mut out) },
            S_OK
        );
        let mut size = 0usize;
        assert_eq!(unsafe { get_path_size(out, &mut size) }, S_OK);
        assert!(size > 1);
        let mut buffer = vec![0u8; size];
        let mut used = 0usize;
        assert_eq!(
            unsafe { get_path(out, size, buffer.as_mut_ptr().cast(), &mut used) },
            S_OK
        );
        assert_eq!(used, size);
        assert_eq!(buffer[size - 1], 0);
        let path = std::ffi::CStr::from_bytes_with_nul(&buffer).unwrap();
        assert!(path.to_str().unwrap().contains("PersistentLocalStorage"));
        assert_eq!(unsafe { get_path(out, size - 1, buffer.as_mut_ptr().cast(), &mut used) }, E_NOT_SUFFICIENT_BUFFER);
    }

    #[test]
    fn space_info_is_populated_and_mount_handle_hidden_to_package() {
        let mut out = core::ptr::null_mut();
        assert_eq!(
            unsafe { query_interface(&IID_IXPERSISTENT_LOCAL_STORAGE_IMPL, &mut out) },
            S_OK
        );
        let mut info = SpaceInfo {
            available_free_bytes: 0,
            total_free_bytes: 0,
            used_bytes: 0,
            total_bytes: 0,
        };
        assert_eq!(unsafe { get_space_info(out, &mut info) }, S_OK);
        assert!(info.total_bytes > 0);
        let mut mount = core::ptr::null_mut();
        assert_eq!(unsafe { mount_for_package(out, core::ptr::null(), &mut mount) }, S_OK);
        assert!(!mount.is_null());
    }
}
