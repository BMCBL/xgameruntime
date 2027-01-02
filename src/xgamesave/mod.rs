// SPDX-License-Identifier: GPL-3.0-only
//! IXGameSaveImpl .. IXGameSaveImpl3: folder-backed local game-save provider,
//! container/blob persistence and the full 61-entry vtable layout.
//!
//! When BLoader's custom cloud-save feature is enabled, BLoader intercepts
//! `QueryApiImpl(CLSID_XGameSaveImpl, ...)` before calls reach this module and
//! serves its own IXGameSaveImpl3 instance. Otherwise this provider stores
//! containers under `%LOCALAPPDATA%\xgameruntime\GameSave\<user>\<config>\`.

use core::ffi::{c_char, c_void, CStr};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::ffi::CString;
use std::fs::{self, File};
use std::io::{self, Write as _};
use std::mem;
use std::path::{Path, PathBuf};
use std::ptr;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::abi::{
    E_FAIL, E_INVALIDARG, E_NOINTERFACE, E_NOT_SUFFICIENT_BUFFER, E_NOTIMPL, E_POINTER, Guid,
    HResult, IID_IUNKNOWN, S_OK, XAsyncBlock, XAsyncOp, XAsyncProviderData,
};

const IID_IXGAMESAVE_IMPL: Guid = Guid::new(
    0x704c_3f58,
    0xe629,
    0x4cc2,
    [0xb1, 0x97, 0x30, 0x51, 0x1b, 0x99, 0x6f, 0xe2],
);
const IID_IXGAMESAVE_IMPL2: Guid = Guid::new(
    0x704c_3f58,
    0xe629,
    0x4cc2,
    [0xb1, 0x97, 0x30, 0x51, 0x1b, 0x99, 0x6e, 0xe2],
);
const IID_IXGAMESAVE_IMPL3: Guid = Guid::new(
    0x1bff_f3af,
    0xf14a,
    0x40a3,
    [0x8e, 0x35, 0x9a, 0xda, 0x90, 0x65, 0x93, 0xf9],
);
/// `IXGameSaveImpl4` (GDK 2504+): `IXGameSaveImpl3` plus the 17
/// `PFXGameSave*` PlayFab game-save methods. Games built against a GDK that
/// exposes it query this id and may index up to slot 77.
const IID_IXGAMESAVE_IMPL4: Guid = Guid::new(
    0xab4a_e4fb,
    0x6508,
    0x4950,
    [0xa0, 0x32, 0x45, 0xfd, 0x4b, 0xf8, 0xc4, 0x3b],
);

const E_GS_INVALID_CONTAINER_NAME: HResult = 0x8083_0001_u32 as i32;
const HRESULT_FILE_NOT_FOUND: HResult = 0x8007_0002_u32 as i32;
const HRESULT_DISK_FULL: HResult = 0x8007_0070_u32 as i32;

const DEFAULT_QUOTA_BYTES: u64 = 4 * 1024 * 1024 * 1024;
const MAX_CONTAINER_NAME_BYTES: usize = 256;
const MAX_BLOB_NAME_BYTES: usize = 1024;
const MAX_BLOB_SIZE: usize = 512 * 1024 * 1024;
const MAX_UPDATE_SIZE: usize = 512 * 1024 * 1024;

type ContainerInfoCallback =
    unsafe extern "system" fn(*const XGameSaveContainerInfo, *mut c_void) -> u8;
type BlobInfoCallback = unsafe extern "system" fn(*const XGameSaveBlobInfo, *mut c_void) -> u8;

#[repr(C)]
struct XGameSaveBlobInfo {
    name: *const c_char,
    size: u32,
}

#[repr(C)]
struct XGameSaveBlob {
    info: XGameSaveBlobInfo,
    data: *mut u8,
}

#[repr(C)]
struct XGameSaveContainerInfo {
    name: *const c_char,
    display_name: *const c_char,
    blob_count: u32,
    total_size: u64,
    last_modified_time: u64,
    needs_sync: u8,
}

static VTABLE: OnceLock<GameSaveVtable> = OnceLock::new();
static OBJECT: OnceLock<GameSaveObject> = OnceLock::new();
static VTABLE_IMPL4: OnceLock<GameSaveVtableImpl4> = OnceLock::new();
static OBJECT_IMPL4: OnceLock<GameSaveObject> = OnceLock::new();

/// Slots of `IXGameSaveImpl3`: IUnknown plus every method through
/// `XGameSaveFilesGetRemainingQuota`.
const IMPL3_SLOTS: usize = 61;
/// `PFXGameSave*` methods `IXGameSaveImpl4` appends, in vtable order.
const IMPL4_EXTRA_SLOTS: usize = 17;

#[repr(C)]
struct GameSaveVtable {
    slots: [usize; IMPL3_SLOTS],
}

/// `IXGameSaveImpl4` extends the `IXGameSaveImpl3` layout. A title compiled
/// against a GDK that exposes it may index any appended slot, so the table
/// must be long enough even where the method is not implemented.
#[repr(C)]
struct GameSaveVtableImpl4 {
    slots: [usize; IMPL3_SLOTS + IMPL4_EXTRA_SLOTS],
}

#[repr(C)]
struct GameSaveObject {
    vtable: *const GameSaveVtable,
}

unsafe impl Send for GameSaveObject {}
unsafe impl Sync for GameSaveObject {}

fn object() -> *mut c_void {
    let object = OBJECT.get_or_init(|| GameSaveObject {
        vtable: VTABLE.get_or_init(|| GameSaveVtable {
            slots: [
                object_query_interface as *const () as usize,
                add_ref as *const () as usize,
                release as *const () as usize,
                initialize_provider as *const () as usize,
                initialize_provider_async as *const () as usize,
                initialize_provider_result as *const () as usize,
                close_provider as *const () as usize,
                get_remaining_quota as *const () as usize,
                get_remaining_quota_async as *const () as usize,
                get_remaining_quota_result as *const () as usize,
                delete_container as *const () as usize,
                delete_container_async as *const () as usize,
                delete_container_result as *const () as usize,
                get_container_info as *const () as usize,
                enumerate_container_info as *const () as usize,
                enumerate_container_info_by_name as *const () as usize,
                create_container as *const () as usize,
                close_container as *const () as usize,
                enumerate_blob_info as *const () as usize,
                enumerate_blob_info_by_name as *const () as usize,
                read_blob_data as *const () as usize,
                read_blob_data_async as *const () as usize,
                read_blob_data_result as *const () as usize,
                create_update as *const () as usize,
                close_update as *const () as usize,
                submit_blob_write as *const () as usize,
                submit_blob_delete as *const () as usize,
                submit_update as *const () as usize,
                submit_update_async as *const () as usize,
                submit_update_result as *const () as usize,
                files_get_folder_with_ui_async as *const () as usize,
                files_get_folder_with_ui_result as *const () as usize,
                files_get_remaining_quota as *const () as usize,
                extension_not_implemented as *const () as usize,
                extension_not_implemented as *const () as usize,
                extension_not_implemented as *const () as usize,
                extension_not_implemented as *const () as usize,
                extension_not_implemented as *const () as usize,
                extension_not_implemented as *const () as usize,
                extension_not_implemented as *const () as usize,
                extension_not_implemented as *const () as usize,
                extension_not_implemented as *const () as usize,
                extension_not_implemented as *const () as usize,
                extension_not_implemented as *const () as usize,
                extension_not_implemented as *const () as usize,
                extension_not_implemented as *const () as usize,
                extension_not_implemented as *const () as usize,
                extension_not_implemented as *const () as usize,
                extension_not_implemented as *const () as usize,
                extension_not_implemented as *const () as usize,
                extension_not_implemented as *const () as usize,
                extension_not_implemented as *const () as usize,
                extension_not_implemented as *const () as usize,
                extension_not_implemented as *const () as usize,
                extension_not_implemented as *const () as usize,
                extension_not_implemented as *const () as usize,
                extension_not_implemented as *const () as usize,
                extension_not_implemented as *const () as usize,
                extension_not_implemented as *const () as usize,
                extension_not_implemented as *const () as usize,
                extension_not_implemented as *const () as usize,
            ],
        }),
    });
    (object as *const GameSaveObject).cast_mut().cast()
}

/// The object serving `IXGameSaveImpl4`: the `IXGameSaveImpl3` table followed
/// by `E_NOTIMPL` for the PlayFab game-save methods. Built after the base
/// table so both revisions share one set of function pointers.
fn object_impl4() -> *mut c_void {
    // `object()` fills the real base table; it is also the base object itself.
    let _base_object = object();
    let base = VTABLE.get().expect("IXGameSaveImpl3 vtable is initialized");
    let table = VTABLE_IMPL4.get_or_init(|| {
        let mut slots = [0usize; IMPL3_SLOTS + IMPL4_EXTRA_SLOTS];
        slots[..IMPL3_SLOTS].copy_from_slice(&base.slots);
        // IXGameSaveImpl4 appends the 17 PFXGameSave* PlayFab game-save
        // methods in PFXGameSave.h declaration order.
        let extras: [usize; IMPL4_EXTRA_SLOTS] = [
            pfx_initialize_config as *const () as usize,
            pfx_free_config as *const () as usize,
            pfx_files_get_folder_with_ui_async as *const () as usize,
            pfx_files_get_folder_with_ui_result as *const () as usize,
            pfx_files_get_remaining_quota as *const () as usize,
            pfx_files_upload_with_ui_async as *const () as usize,
            pfx_files_upload_with_ui_result as *const () as usize,
            pfx_files_set_save_description_async as *const () as usize,
            pfx_files_set_save_description_result as *const () as usize,
            pfx_set_ui_callbacks as *const () as usize,
            pfx_set_active_device_changed_callback as *const () as usize,
            pfx_progress_ui_get_progress as *const () as usize,
            pfx_set_progress_ui_response as *const () as usize,
            pfx_set_sync_failed_ui_response as *const () as usize,
            pfx_set_active_device_contention_ui_response as *const () as usize,
            pfx_set_conflict_ui_response as *const () as usize,
            pfx_set_out_of_storage_ui_response as *const () as usize,
        ];
        slots[IMPL3_SLOTS..].copy_from_slice(&extras);
        GameSaveVtableImpl4 { slots }
    });
    let object = OBJECT_IMPL4.get_or_init(|| GameSaveObject {
        vtable: (table as *const GameSaveVtableImpl4).cast(),
    });
    (object as *const GameSaveObject).cast_mut().cast()
}

/// Whether `this` is the `IXGameSaveImpl4` object rather than the base one.
unsafe fn is_impl4_object(this: *mut c_void) -> bool {
    let Some(table) = VTABLE_IMPL4.get() else {
        return false;
    };
    let expected: *const GameSaveVtable = (table as *const GameSaveVtableImpl4).cast();
    unsafe { !this.is_null() && (*(this as *const GameSaveObject)).vtable == expected }
}

pub unsafe fn query_interface(iid: *const Guid, out: *mut *mut c_void) -> HResult {
    if iid.is_null() || out.is_null() {
        return E_POINTER;
    }
    let iid = unsafe { &*iid };
    if *iid == IID_IXGAMESAVE_IMPL4 {
        unsafe { out.write(object_impl4()) };
        S_OK
    } else if [
        IID_IUNKNOWN,
        IID_IXGAMESAVE_IMPL,
        IID_IXGAMESAVE_IMPL2,
        IID_IXGAMESAVE_IMPL3,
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
    this: *mut c_void,
    iid: *const Guid,
    out: *mut *mut c_void,
) -> HResult {
    if iid.is_null() || out.is_null() {
        return E_POINTER;
    }
    let iid = unsafe { &*iid };
    // An object handed out as IXGameSaveImpl4 keeps answering with its own
    // (longer) view for every supported revision, as COM requires.
    let known = *iid == IID_IUNKNOWN
        || *iid == IID_IXGAMESAVE_IMPL
        || *iid == IID_IXGAMESAVE_IMPL2
        || *iid == IID_IXGAMESAVE_IMPL3
        || *iid == IID_IXGAMESAVE_IMPL4;
    if !known {
        unsafe { out.write(core::ptr::null_mut()) };
        return E_NOINTERFACE;
    }
    if unsafe { is_impl4_object(this) } {
        unsafe { out.write(object_impl4()) };
    } else if *iid == IID_IXGAMESAVE_IMPL4 {
        unsafe { out.write(object_impl4()) };
    } else {
        unsafe { out.write(object()) };
    }
    S_OK
}

unsafe extern "system" fn add_ref(_this: *mut c_void) -> u32 {
    2
}

unsafe extern "system" fn release(_this: *mut c_void) -> u32 {
    1
}

unsafe extern "system" fn extension_not_implemented(_this: *mut c_void) -> HResult {
    static LOGGED: AtomicBool = AtomicBool::new(false);
    if !LOGGED.swap(true, std::sync::atomic::Ordering::Relaxed) {
        crate::log::warn("XGameSaveImpl3 extension method called; returning E_NOTIMPL");
    }
    E_NOTIMPL
}

// ---------------------------------------------------------------------------
// Folder-backed store
// ---------------------------------------------------------------------------

static STORE_LOCK: Mutex<()> = Mutex::new(());

fn lock_store() -> MutexGuard<'static, ()> {
    STORE_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[derive(Debug)]
enum StoreError {
    Io(io::Error),
    InvalidContainerName,
    InvalidBlobName,
    InvalidArgument,
    BlobNotFound,
    BlobTooBig,
    QuotaExceeded,
    Corrupt,
}

impl From<io::Error> for StoreError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl StoreError {
    fn hresult(&self) -> HResult {
        match self {
            Self::InvalidContainerName => E_GS_INVALID_CONTAINER_NAME,
            Self::InvalidBlobName | Self::InvalidArgument => E_INVALIDARG,
            Self::BlobNotFound => HRESULT_FILE_NOT_FOUND,
            Self::QuotaExceeded => HRESULT_DISK_FULL,
            Self::BlobTooBig | Self::Io(_) | Self::Corrupt => E_FAIL,
        }
    }
}

#[derive(Clone, Debug)]
enum UpdateOp {
    Write { name: String, data: Vec<u8> },
    Delete { name: String },
}

impl UpdateOp {
    fn name(&self) -> &str {
        match self {
            Self::Write { name, .. } | Self::Delete { name } => name,
        }
    }
}

#[derive(Clone, Debug)]
struct ContainerInfo {
    name: String,
    display_name: String,
    blobs: BTreeMap<String, u64>,
    modified: u64,
    needs_sync: bool,
}

impl ContainerInfo {
    fn blob_count(&self) -> u32 {
        self.blobs.len().min(u32::MAX as usize) as u32
    }

    fn total_size(&self) -> u64 {
        self.blobs
            .values()
            .fold(0u64, |total, size| total.saturating_add(*size))
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct BlobMeta {
    #[serde(default)]
    size: u64,
}

fn meta_version() -> u32 {
    1
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct ContainerMeta {
    #[serde(default = "meta_version")]
    version: u32,
    #[serde(default)]
    display_name: String,
    #[serde(default)]
    modified: u64,
    #[serde(default)]
    needs_sync: bool,
    #[serde(default)]
    blobs: BTreeMap<String, BlobMeta>,
}

impl Default for ContainerMeta {
    fn default() -> Self {
        Self {
            version: meta_version(),
            display_name: String::new(),
            modified: 0,
            needs_sync: false,
            blobs: BTreeMap::new(),
        }
    }
}

#[derive(Clone, Debug)]
struct Store {
    root: PathBuf,
    quota_bytes: u64,
}

impl Store {
    fn new(root: PathBuf, quota_bytes: u64) -> Self {
        Self { root, quota_bytes }
    }

    fn quota_bytes(&self) -> u64 {
        self.quota_bytes
    }

    fn ensure_ready(&self) -> Result<(), StoreError> {
        fs::create_dir_all(self.containers_dir())?;
        Ok(())
    }

    fn containers_dir(&self) -> PathBuf {
        self.root.join("containers")
    }

    fn container_dir(&self, container: &str) -> PathBuf {
        self.containers_dir().join(hex_encode(container.as_bytes()))
    }

    fn blobs_dir(&self, container: &str) -> PathBuf {
        self.container_dir(container).join("blobs")
    }

    fn blob_path(&self, container: &str, blob: &str) -> PathBuf {
        self.blobs_dir(container).join(hex_encode(blob.as_bytes()))
    }

    fn read_meta_at(dir: &Path) -> Result<Option<ContainerMeta>, StoreError> {
        let path = dir.join("meta.json");
        if !path.exists() {
            return Ok(None);
        }
        let content = fs::read_to_string(&path)?;
        let meta =
            serde_json::from_str::<ContainerMeta>(&content).map_err(|_| StoreError::Corrupt)?;
        Ok(Some(meta))
    }

    fn load_meta_locked(&self, container: &str) -> Result<Option<ContainerMeta>, StoreError> {
        Self::read_meta_at(&self.container_dir(container))
    }

    fn write_meta_locked(dir: &Path, meta: &ContainerMeta) -> Result<(), StoreError> {
        fs::create_dir_all(dir)?;
        let bytes = serde_json::to_vec_pretty(meta).map_err(|_| StoreError::Corrupt)?;
        let temp = dir.join("meta.json.tmp");
        {
            let mut file = File::create(&temp)?;
            file.write_all(&bytes)?;
            file.flush()?;
        }
        let target = dir.join("meta.json");
        if let Err(error) = fs::rename(&temp, &target) {
            if target.exists() {
                let _ = fs::remove_file(&target);
                fs::rename(&temp, &target)?;
            } else {
                return Err(error.into());
            }
        }
        Ok(())
    }

    fn write_blob_locked(&self, container: &str, blob: &str, data: &[u8]) -> Result<(), StoreError> {
        let dir = self.blobs_dir(container);
        fs::create_dir_all(&dir)?;
        let encoded = hex_encode(blob.as_bytes());
        let temp = dir.join(format!("{encoded}.tmp"));
        let target = dir.join(encoded);
        fs::write(&temp, data)?;
        if let Err(error) = fs::rename(&temp, &target) {
            if target.exists() {
                let _ = fs::remove_file(&target);
                fs::rename(&temp, &target)?;
            } else {
                return Err(error.into());
            }
        }
        Ok(())
    }

    fn delete_blob_locked(&self, container: &str, blob: &str) {
        let _ = fs::remove_file(self.blob_path(container, blob));
    }

    fn total_used_except_locked(&self, skipped_container: Option<&str>) -> Result<u64, StoreError> {
        let base = self.containers_dir();
        if !base.exists() {
            return Ok(0);
        }
        let mut used = 0u64;
        for entry in fs::read_dir(&base)? {
            let entry = entry?;
            if !entry.file_type()?.is_dir() {
                continue;
            }
            let Some(name) = decode_container_dir(&entry.file_name().to_string_lossy()) else {
                continue;
            };
            if skipped_container == Some(name.as_str()) {
                continue;
            }
            if let Some(meta) = Self::read_meta_at(&entry.path())? {
                for blob in meta.blobs.values() {
                    used = used.saturating_add(blob.size);
                }
            }
        }
        Ok(used)
    }

    fn apply_update(
        &self,
        container: &str,
        display_name: Option<&str>,
        ops: &[UpdateOp],
    ) -> Result<(), StoreError> {
        validate_container_name(container)?;
        let mut seen = BTreeSet::new();
        let mut update_bytes = 0usize;
        for op in ops {
            let name = op.name();
            validate_blob_name(name)?;
            if !seen.insert(name) {
                return Err(StoreError::InvalidArgument);
            }
            if let UpdateOp::Write { data, .. } = op {
                if data.len() > MAX_BLOB_SIZE {
                    return Err(StoreError::BlobTooBig);
                }
                update_bytes = update_bytes.saturating_add(data.len());
            }
        }
        if update_bytes > MAX_UPDATE_SIZE {
            return Err(StoreError::BlobTooBig);
        }

        let _guard = lock_store();
        let dir = self.container_dir(container);
        let mut meta = Self::read_meta_at(&dir)?.unwrap_or_default();
        if meta.display_name.is_empty() {
            meta.display_name = container.to_string();
        }
        if let Some(display_name) = display_name
            && !display_name.is_empty()
        {
            meta.display_name = display_name.to_string();
        }

        let mut blobs = meta.blobs.clone();
        for op in ops {
            match op {
                UpdateOp::Write { name, data } => {
                    blobs.insert(
                        name.clone(),
                        BlobMeta {
                            size: data.len() as u64,
                        },
                    );
                }
                UpdateOp::Delete { name } => {
                    blobs.remove(name);
                }
            }
        }

        let new_total = blobs.values().fold(0u64, |total, blob| {
            total.saturating_add(blob.size)
        });
        let other_total = self.total_used_except_locked(Some(container))?;
        if self.quota_bytes > 0 && other_total.saturating_add(new_total) > self.quota_bytes {
            return Err(StoreError::QuotaExceeded);
        }

        for op in ops {
            if let UpdateOp::Write { name, data } = op {
                self.write_blob_locked(container, name, data)?;
            }
        }
        for op in ops {
            if let UpdateOp::Delete { name } = op {
                self.delete_blob_locked(container, name);
            }
        }

        meta.version = meta_version();
        meta.blobs = blobs;
        meta.modified = now_unix();
        meta.needs_sync = false;
        Self::write_meta_locked(&dir, &meta)
    }

    fn delete_container(&self, container: &str) -> Result<(), StoreError> {
        validate_container_name(container)?;
        let _guard = lock_store();
        let dir = self.container_dir(container);
        if dir.exists() {
            fs::remove_dir_all(&dir)?;
        }
        Ok(())
    }

    fn container_info(&self, container: &str) -> Result<Option<ContainerInfo>, StoreError> {
        validate_container_name(container)?;
        let _guard = lock_store();
        let Some(meta) = self.load_meta_locked(container)? else {
            return Ok(None);
        };
        Ok(Some(ContainerInfo {
            name: container.to_string(),
            display_name: if meta.display_name.is_empty() {
                container.to_string()
            } else {
                meta.display_name
            },
            blobs: meta
                .blobs
                .into_iter()
                .map(|(name, blob)| (name, blob.size))
                .collect(),
            modified: meta.modified,
            needs_sync: meta.needs_sync,
        }))
    }

    fn enumerate_containers(&self, prefix: Option<&str>) -> Result<Vec<ContainerInfo>, StoreError> {
        let _guard = lock_store();
        let base = self.containers_dir();
        if !base.exists() {
            return Ok(Vec::new());
        }
        let mut containers = Vec::new();
        for entry in fs::read_dir(&base)? {
            let entry = entry?;
            if !entry.file_type()?.is_dir() {
                continue;
            }
            let Some(name) = decode_container_dir(&entry.file_name().to_string_lossy()) else {
                continue;
            };
            if let Some(prefix) = prefix
                && !name.starts_with(prefix)
            {
                continue;
            }
            let Some(meta) = Self::read_meta_at(&entry.path())? else {
                continue;
            };
            containers.push(ContainerInfo {
                display_name: if meta.display_name.is_empty() {
                    name.clone()
                } else {
                    meta.display_name
                },
                name,
                blobs: meta
                    .blobs
                    .into_iter()
                    .map(|(name, blob)| (name, blob.size))
                    .collect(),
                modified: meta.modified,
                needs_sync: meta.needs_sync,
            });
        }
        containers.sort_by(|left, right| left.name.cmp(&right.name));
        Ok(containers)
    }

    fn enumerate_blobs(
        &self,
        container: &str,
        prefix: Option<&str>,
    ) -> Result<Vec<(String, u64)>, StoreError> {
        validate_container_name(container)?;
        let _guard = lock_store();
        let Some(meta) = self.load_meta_locked(container)? else {
            return Ok(Vec::new());
        };
        let mut blobs = meta
            .blobs
            .into_iter()
            .filter(|(name, _)| prefix.is_none_or(|prefix| name.starts_with(prefix)))
            .map(|(name, blob)| (name, blob.size))
            .collect::<Vec<_>>();
        blobs.sort_by(|left, right| left.0.cmp(&right.0));
        Ok(blobs)
    }

    fn read_blobs(
        &self,
        container: &str,
        blob_names: &[String],
    ) -> Result<Vec<(String, Vec<u8>)>, StoreError> {
        validate_container_name(container)?;
        let _guard = lock_store();
        let Some(meta) = self.load_meta_locked(container)? else {
            return Err(StoreError::BlobNotFound);
        };
        let mut result = Vec::with_capacity(blob_names.len());
        for name in blob_names {
            validate_blob_name(name)?;
            let Some(expected) = meta.blobs.get(name) else {
                return Err(StoreError::BlobNotFound);
            };
            let data = match fs::read(self.blob_path(container, name)) {
                Ok(data) => data,
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    return Err(StoreError::BlobNotFound);
                }
                Err(error) => return Err(error.into()),
            };
            if data.len() as u64 != expected.size {
                return Err(StoreError::Corrupt);
            }
            result.push((name.clone(), data));
        }
        Ok(result)
    }

    fn remaining_quota(&self) -> Result<i64, StoreError> {
        let _guard = lock_store();
        let used = self.total_used_except_locked(None)?;
        if self.quota_bytes == 0 {
            let remaining = disk_free_bytes(&self.root)
                .unwrap_or_else(|| (1u64 << 40).saturating_sub(used));
            return Ok(remaining.min(i64::MAX as u64) as i64);
        }
        Ok(self.quota_bytes.saturating_sub(used).min(i64::MAX as u64) as i64)
    }
}

fn validate_container_name(name: &str) -> Result<(), StoreError> {
    if name.is_empty() || name.len() > MAX_CONTAINER_NAME_BYTES {
        return Err(StoreError::InvalidContainerName);
    }
    Ok(())
}

fn validate_blob_name(name: &str) -> Result<(), StoreError> {
    if name.is_empty() || name.len() > MAX_BLOB_NAME_BYTES {
        return Err(StoreError::InvalidBlobName);
    }
    Ok(())
}

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}

fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut encoded = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        encoded.push(HEX[(byte >> 4) as usize] as char);
        encoded.push(HEX[(byte & 0x0f) as usize] as char);
    }
    encoded
}

fn hex_decode(text: &str) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(2) {
        return None;
    }
    let bytes = text.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len() / 2);
    let (pairs, _) = bytes.as_chunks::<2>();
    for pair in pairs {
        let high = hex_value(pair[0])?;
        let low = hex_value(pair[1])?;
        decoded.push((high << 4) | low);
    }
    Some(decoded)
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn decode_container_dir(name: &str) -> Option<String> {
    let bytes = hex_decode(name)?;
    String::from_utf8(bytes).ok()
}

#[cfg(windows)]
#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetDiskFreeSpaceExW(
        directory: *const u16,
        available: *mut u64,
        total: *mut u64,
        free: *mut u64,
    ) -> i32;
}

#[cfg(windows)]
fn disk_free_bytes(path: &Path) -> Option<u64> {
    let wide: Vec<u16> = path
        .to_string_lossy()
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let mut available = 0u64;
    let ok = unsafe {
        GetDiskFreeSpaceExW(
            wide.as_ptr(),
            &mut available,
            ptr::null_mut(),
            ptr::null_mut(),
        )
    };
    (ok != 0).then_some(available)
}

#[cfg(not(windows))]
fn disk_free_bytes(_path: &Path) -> Option<u64> {
    None
}

// ---------------------------------------------------------------------------
// Storage path resolution and COM handle registries
// ---------------------------------------------------------------------------

fn default_storage_root() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("USERPROFILE")
                .map(|profile| PathBuf::from(profile).join("AppData").join("Local"))
        })
        .unwrap_or_else(std::env::temp_dir);
    base.join("xgameruntime").join("GameSave")
}

fn store_root_for_config(config_id: &str, user_key: &str) -> PathBuf {
    default_storage_root()
        .join(hex_encode(user_key.as_bytes()))
        .join(hex_encode(config_id.as_bytes()))
}

fn store_for_config(config_id: &str, user_key: &str) -> Store {
    Store::new(store_root_for_config(config_id, user_key), DEFAULT_QUOTA_BYTES)
}

fn files_folder_for_config(config_id: &str, user_key: &str) -> PathBuf {
    store_root_for_config(config_id, user_key).join("files")
}

#[derive(Clone)]
struct ProviderHandle {
    store: Arc<Store>,
    #[allow(dead_code)]
    config_id: String,
}

#[derive(Clone)]
struct ContainerHandle {
    store: Arc<Store>,
    name: String,
}

struct UpdateData {
    store: Arc<Store>,
    container_name: String,
    display_name: String,
    ops: Vec<UpdateOp>,
}

#[derive(Clone)]
struct UpdateHandle {
    inner: Arc<Mutex<UpdateData>>,
}

static PROVIDERS: LazyLock<Mutex<HashSet<usize>>> = LazyLock::new(|| Mutex::new(HashSet::new()));
static CONTAINERS: LazyLock<Mutex<HashSet<usize>>> = LazyLock::new(|| Mutex::new(HashSet::new()));
static UPDATES: LazyLock<Mutex<HashSet<usize>>> = LazyLock::new(|| Mutex::new(HashSet::new()));

fn registry(cell: &'static Mutex<HashSet<usize>>) -> MutexGuard<'static, HashSet<usize>> {
    cell.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn register_handle<T>(cell: &'static Mutex<HashSet<usize>>, value: T) -> *mut c_void {
    let raw = Box::into_raw(Box::new(value)).cast::<c_void>();
    registry(cell).insert(raw as usize);
    raw
}

fn unregister_handle<T>(cell: &'static Mutex<HashSet<usize>>, raw: *mut c_void) {
    if raw.is_null() {
        return;
    }
    let removed = registry(cell).remove(&(raw as usize));
    if removed {
        unsafe {
            drop(Box::from_raw(raw.cast::<T>()));
        }
    }
}

fn lookup_provider(raw: *mut c_void) -> Option<ProviderHandle> {
    if raw.is_null() {
        return None;
    }
    let guard = registry(&PROVIDERS);
    guard
        .contains(&(raw as usize))
        .then(|| unsafe { (&*raw.cast::<ProviderHandle>()).clone() })
}

fn lookup_container(raw: *mut c_void) -> Option<ContainerHandle> {
    if raw.is_null() {
        return None;
    }
    let guard = registry(&CONTAINERS);
    guard
        .contains(&(raw as usize))
        .then(|| unsafe { (&*raw.cast::<ContainerHandle>()).clone() })
}

fn lookup_update(raw: *mut c_void) -> Option<UpdateHandle> {
    if raw.is_null() {
        return None;
    }
    let guard = registry(&UPDATES);
    guard
        .contains(&(raw as usize))
        .then(|| unsafe { (&*raw.cast::<UpdateHandle>()).clone() })
}

fn cstr_to_string(ptr: *const c_char) -> Result<String, HResult> {
    if ptr.is_null() {
        return Err(E_INVALIDARG);
    }
    let value = unsafe { CStr::from_ptr(ptr) };
    value
        .to_str()
        .map(ToOwned::to_owned)
        .map_err(|_| E_INVALIDARG)
}

fn optional_cstr(ptr: *const c_char) -> Result<Option<String>, HResult> {
    if ptr.is_null() {
        Ok(None)
    } else {
        cstr_to_string(ptr).map(Some)
    }
}

fn identity_ptr(identity: &'static u8) -> *const c_void {
    (identity as *const u8).cast()
}

fn resolve_user_key(requesting_user: *mut c_void) -> String {
    // Only a hosted session gives the game a real identity; the offline local
    // player keeps the default namespace instead of a synthetic XUID.
    if crate::session::state::session().is_some()
        && let Some(xuid) = crate::xuser::user_xuid(requesting_user)
    {
        return xuid.to_string();
    }
    "default".to_string()
}

fn register_provider(store: Store, config_id: String) -> *mut c_void {
    register_handle(
        &PROVIDERS,
        ProviderHandle {
            store: Arc::new(store),
            config_id,
        },
    )
}

fn create_provider(config_id: &str, user_key: &str) -> Result<*mut c_void, HResult> {
    let store = store_for_config(config_id, user_key);
    store.ensure_ready().map_err(|error| {
        crate::log::warn(&format!(
            "local XGameSave store unavailable | hresult=0x{:08X}",
            error.hresult() as u32
        ));
        error.hresult()
    })?;
    crate::log::info(&format!(
        "local XGameSave provider initialized | quota_bytes={}",
        store.quota_bytes()
    ));
    Ok(register_provider(store, config_id.to_string()))
}

// ---------------------------------------------------------------------------
// Provider initialization
// ---------------------------------------------------------------------------

struct InitContext {
    config_id: String,
    user_key: String,
    provider: Option<*mut c_void>,
    claimed: bool,
}

unsafe extern "system" fn init_provider(
    operation: XAsyncOp,
    provider_data: *const XAsyncProviderData,
) -> HResult {
    if provider_data.is_null() {
        return E_POINTER;
    }
    let provider_data = unsafe { &*provider_data };
    let context = provider_data.context.cast::<InitContext>();
    if context.is_null() {
        return E_POINTER;
    }
    match operation {
        XAsyncOp::Begin => unsafe { crate::xasync::schedule(provider_data.async_block, 0) },
        XAsyncOp::DoWork => {
            let context = unsafe { &mut *context };
            let (status, size) = match create_provider(&context.config_id, &context.user_key) {
                Ok(provider) => {
                    context.provider = Some(provider);
                    (S_OK, mem::size_of::<*mut c_void>())
                }
                Err(status) => (status, 0),
            };
            unsafe { crate::xasync::complete(provider_data.async_block, status, size) };
            S_OK
        }
        XAsyncOp::GetResult => {
            let context = unsafe { &mut *context };
            let Some(provider) = context.provider else {
                return E_FAIL;
            };
            if provider_data.buffer.is_null()
                || provider_data.buffer_size < mem::size_of::<*mut c_void>()
            {
                return E_NOT_SUFFICIENT_BUFFER;
            }
            unsafe {
                provider_data.buffer.cast::<*mut c_void>().write(provider);
            }
            context.claimed = true;
            S_OK
        }
        XAsyncOp::Cancel => S_OK,
        XAsyncOp::Cleanup => {
            let context = unsafe { Box::from_raw(context) };
            if !context.claimed
                && let Some(provider) = context.provider
            {
                unregister_handle::<ProviderHandle>(&PROVIDERS, provider);
            }
            S_OK
        }
    }
}

const NAME_INIT_PROVIDER: &[u8] = b"XGameSaveInitializeProviderAsync\0";
static ID_INIT_PROVIDER: u8 = 0x11;

unsafe extern "system" fn initialize_provider(
    _this: *mut c_void,
    requesting_user: *mut c_void,
    configuration_id: *const c_char,
    sync_on_demand: u8,
    provider: *mut *mut c_void,
) -> HResult {
    if provider.is_null() {
        return E_POINTER;
    }
    unsafe { provider.write(ptr::null_mut()) };
    let config_id = match optional_cstr(configuration_id) {
        Ok(Some(value)) => value,
        Ok(None) => "default".to_string(),
        Err(status) => return status,
    };
    crate::log::info(&format!(
        "XGameSaveInitializeProvider sync_on_demand={sync_on_demand}"
    ));
    match create_provider(&config_id, &resolve_user_key(requesting_user)) {
        Ok(raw) => {
            unsafe { provider.write(raw) };
            S_OK
        }
        Err(status) => status,
    }
}

unsafe extern "system" fn initialize_provider_async(
    _this: *mut c_void,
    requesting_user: *mut c_void,
    configuration_id: *const c_char,
    sync_on_demand: u8,
    async_block: *mut XAsyncBlock,
) -> HResult {
    if async_block.is_null() {
        return E_POINTER;
    }
    let config_id = match optional_cstr(configuration_id) {
        Ok(Some(value)) => value,
        Ok(None) => "default".to_string(),
        Err(status) => return status,
    };
    crate::log::info(&format!(
        "XGameSaveInitializeProviderAsync sync_on_demand={sync_on_demand}"
    ));
    let context = Box::into_raw(Box::new(InitContext {
        config_id,
        user_key: resolve_user_key(requesting_user),
        provider: None,
        claimed: false,
    }));
    let status = unsafe {
        crate::xasync::begin(
            async_block,
            context.cast(),
            identity_ptr(&ID_INIT_PROVIDER),
            NAME_INIT_PROVIDER.as_ptr().cast(),
            init_provider,
        )
    };
    if status < 0 {
        unsafe { drop(Box::from_raw(context)) };
    }
    status
}

unsafe extern "system" fn initialize_provider_result(
    _this: *mut c_void,
    async_block: *mut XAsyncBlock,
    provider: *mut *mut c_void,
) -> HResult {
    if async_block.is_null() || provider.is_null() {
        return E_POINTER;
    }
    unsafe {
        crate::xasync::get_result(
            async_block,
            identity_ptr(&ID_INIT_PROVIDER),
            mem::size_of::<*mut c_void>(),
            provider.cast(),
            ptr::null_mut(),
        )
    }
}

unsafe extern "system" fn close_provider(_this: *mut c_void, provider: *mut c_void) {
    if !provider.is_null() {
        unregister_handle::<ProviderHandle>(&PROVIDERS, provider);
    }
}

// ---------------------------------------------------------------------------
// Quota
// ---------------------------------------------------------------------------

static ID_QUOTA_ASYNC: u8 = 0x12;
const NAME_QUOTA_ASYNC: &[u8] = b"XGameSaveGetRemainingQuotaAsync\0";

struct QuotaContext {
    value: i64,
}

unsafe extern "system" fn quota_provider(
    operation: XAsyncOp,
    provider_data: *const XAsyncProviderData,
) -> HResult {
    if provider_data.is_null() {
        return E_POINTER;
    }
    let provider_data = unsafe { &*provider_data };
    let context = provider_data.context.cast::<QuotaContext>();
    if context.is_null() {
        return E_POINTER;
    }
    match operation {
        XAsyncOp::Begin => unsafe { crate::xasync::schedule(provider_data.async_block, 0) },
        XAsyncOp::DoWork => {
            unsafe {
                crate::xasync::complete(
                    provider_data.async_block,
                    S_OK,
                    mem::size_of::<i64>(),
                );
            }
            S_OK
        }
        XAsyncOp::GetResult => {
            let context = unsafe { &*context };
            if provider_data.buffer.is_null()
                || provider_data.buffer_size < mem::size_of::<i64>()
            {
                return E_NOT_SUFFICIENT_BUFFER;
            }
            unsafe { provider_data.buffer.cast::<i64>().write(context.value) };
            S_OK
        }
        XAsyncOp::Cancel => S_OK,
        XAsyncOp::Cleanup => {
            unsafe { drop(Box::from_raw(context)) };
            S_OK
        }
    }
}

unsafe extern "system" fn get_remaining_quota_async(
    _this: *mut c_void,
    provider: *mut c_void,
    async_block: *mut XAsyncBlock,
) -> HResult {
    if async_block.is_null() {
        return E_POINTER;
    }
    let Some(provider) = lookup_provider(provider) else {
        return E_INVALIDARG;
    };
    let value = match provider.store.remaining_quota() {
        Ok(value) => value,
        Err(error) => return error.hresult(),
    };
    let context = Box::into_raw(Box::new(QuotaContext { value }));
    let status = unsafe {
        crate::xasync::begin(
            async_block,
            context.cast(),
            identity_ptr(&ID_QUOTA_ASYNC),
            NAME_QUOTA_ASYNC.as_ptr().cast(),
            quota_provider,
        )
    };
    if status < 0 {
        unsafe { drop(Box::from_raw(context)) };
    }
    status
}

unsafe extern "system" fn get_remaining_quota(
    _this: *mut c_void,
    provider: *mut c_void,
    remaining_quota: *mut i64,
) -> HResult {
    if remaining_quota.is_null() {
        return E_POINTER;
    }
    let Some(provider) = lookup_provider(provider) else {
        return E_INVALIDARG;
    };
    match provider.store.remaining_quota() {
        Ok(value) => {
            unsafe { remaining_quota.write(value) };
            S_OK
        }
        Err(error) => error.hresult(),
    }
}

unsafe extern "system" fn get_remaining_quota_result(
    _this: *mut c_void,
    async_block: *mut XAsyncBlock,
    remaining_quota: *mut i64,
) -> HResult {
    if async_block.is_null() || remaining_quota.is_null() {
        return E_POINTER;
    }
    unsafe {
        crate::xasync::get_result(
            async_block,
            identity_ptr(&ID_QUOTA_ASYNC),
            mem::size_of::<i64>(),
            remaining_quota.cast(),
            ptr::null_mut(),
        )
    }
}

// ---------------------------------------------------------------------------
// Container enumeration and deletion
// ---------------------------------------------------------------------------

static ID_DELETE_ASYNC: u8 = 0x13;
const NAME_DELETE_ASYNC: &[u8] = b"XGameSaveDeleteContainerAsync\0";

struct DeleteContext {
    store: Arc<Store>,
    container: String,
    hr: HResult,
}

unsafe extern "system" fn delete_container_provider(
    operation: XAsyncOp,
    provider_data: *const XAsyncProviderData,
) -> HResult {
    if provider_data.is_null() {
        return E_POINTER;
    }
    let provider_data = unsafe { &*provider_data };
    let context = provider_data.context.cast::<DeleteContext>();
    if context.is_null() {
        return E_POINTER;
    }
    match operation {
        XAsyncOp::Begin => unsafe { crate::xasync::schedule(provider_data.async_block, 0) },
        XAsyncOp::DoWork => {
            let context = unsafe { &mut *context };
            context.hr = match context.store.delete_container(&context.container) {
                Ok(()) => S_OK,
                Err(error) => error.hresult(),
            };
            unsafe {
                crate::xasync::complete(
                    provider_data.async_block,
                    S_OK,
                    mem::size_of::<HResult>(),
                );
            }
            S_OK
        }
        XAsyncOp::GetResult => {
            let context = unsafe { &*context };
            if provider_data.buffer.is_null()
                || provider_data.buffer_size < mem::size_of::<HResult>()
            {
                return E_NOT_SUFFICIENT_BUFFER;
            }
            unsafe { provider_data.buffer.cast::<HResult>().write(context.hr) };
            S_OK
        }
        XAsyncOp::Cancel => S_OK,
        XAsyncOp::Cleanup => {
            unsafe { drop(Box::from_raw(context)) };
            S_OK
        }
    }
}

unsafe extern "system" fn delete_container(
    _this: *mut c_void,
    provider: *mut c_void,
    container_name: *const c_char,
) -> HResult {
    let Some(provider) = lookup_provider(provider) else {
        return E_INVALIDARG;
    };
    let container = match cstr_to_string(container_name) {
        Ok(value) => value,
        Err(status) => return status,
    };
    match provider.store.delete_container(&container) {
        Ok(()) => S_OK,
        Err(error) => error.hresult(),
    }
}

unsafe extern "system" fn delete_container_async(
    _this: *mut c_void,
    provider: *mut c_void,
    container_name: *const c_char,
    async_block: *mut XAsyncBlock,
) -> HResult {
    if async_block.is_null() {
        return E_POINTER;
    }
    let Some(provider) = lookup_provider(provider) else {
        return E_INVALIDARG;
    };
    let container = match cstr_to_string(container_name) {
        Ok(value) => value,
        Err(status) => return status,
    };
    let context = Box::into_raw(Box::new(DeleteContext {
        store: provider.store,
        container,
        hr: S_OK,
    }));
    let status = unsafe {
        crate::xasync::begin(
            async_block,
            context.cast(),
            identity_ptr(&ID_DELETE_ASYNC),
            NAME_DELETE_ASYNC.as_ptr().cast(),
            delete_container_provider,
        )
    };
    if status < 0 {
        unsafe { drop(Box::from_raw(context)) };
    }
    status
}

unsafe extern "system" fn delete_container_result(
    _this: *mut c_void,
    async_block: *mut XAsyncBlock,
) -> HResult {
    if async_block.is_null() {
        return E_POINTER;
    }
    let mut status = E_FAIL;
    let result = unsafe {
        crate::xasync::get_result(
            async_block,
            identity_ptr(&ID_DELETE_ASYNC),
            mem::size_of::<HResult>(),
            (&mut status as *mut HResult).cast(),
            ptr::null_mut(),
        )
    };
    if result < 0 { result } else { status }
}

fn emit_container_info(
    callback: ContainerInfoCallback,
    context: *mut c_void,
    info: &ContainerInfo,
) -> bool {
    let Ok(name) = CString::new(info.name.as_str()) else {
        return false;
    };
    let Ok(display_name) = CString::new(info.display_name.as_str()) else {
        return false;
    };
    let raw = XGameSaveContainerInfo {
        name: name.as_ptr(),
        display_name: display_name.as_ptr(),
        blob_count: info.blob_count(),
        total_size: info.total_size(),
        last_modified_time: info.modified,
        needs_sync: u8::from(info.needs_sync),
    };
    unsafe { callback(&raw, context) != 0 }
}

unsafe extern "system" fn get_container_info(
    _this: *mut c_void,
    provider: *mut c_void,
    container_name: *const c_char,
    context: *mut c_void,
    callback: Option<ContainerInfoCallback>,
) -> HResult {
    let Some(provider) = lookup_provider(provider) else {
        return E_INVALIDARG;
    };
    let Some(callback) = callback else {
        return E_INVALIDARG;
    };
    let container = match cstr_to_string(container_name) {
        Ok(value) => value,
        Err(status) => return status,
    };
    match provider.store.container_info(&container) {
        Ok(Some(info)) => {
            emit_container_info(callback, context, &info);
            S_OK
        }
        Ok(None) => HRESULT_FILE_NOT_FOUND,
        Err(error) => error.hresult(),
    }
}

unsafe fn enumerate_container_infos(
    provider: *mut c_void,
    prefix: Option<&str>,
    context: *mut c_void,
    callback: Option<ContainerInfoCallback>,
) -> HResult {
    let Some(provider) = lookup_provider(provider) else {
        return E_INVALIDARG;
    };
    let Some(callback) = callback else {
        return E_INVALIDARG;
    };
    let containers = match provider.store.enumerate_containers(prefix) {
        Ok(containers) => containers,
        Err(error) => return error.hresult(),
    };
    for info in &containers {
        if !emit_container_info(callback, context, info) {
            break;
        }
    }
    S_OK
}

unsafe extern "system" fn enumerate_container_info(
    _this: *mut c_void,
    provider: *mut c_void,
    context: *mut c_void,
    callback: Option<ContainerInfoCallback>,
) -> HResult {
    unsafe { enumerate_container_infos(provider, None, context, callback) }
}

unsafe extern "system" fn enumerate_container_info_by_name(
    _this: *mut c_void,
    provider: *mut c_void,
    container_name_prefix: *const c_char,
    context: *mut c_void,
    callback: Option<ContainerInfoCallback>,
) -> HResult {
    let prefix = match optional_cstr(container_name_prefix) {
        Ok(prefix) => prefix,
        Err(status) => return status,
    };
    unsafe { enumerate_container_infos(provider, prefix.as_deref(), context, callback) }
}

// ---------------------------------------------------------------------------
// Containers and blob enumeration
// ---------------------------------------------------------------------------

unsafe extern "system" fn create_container(
    _this: *mut c_void,
    provider: *mut c_void,
    container_name: *const c_char,
    container: *mut *mut c_void,
) -> HResult {
    if container.is_null() {
        return E_POINTER;
    }
    unsafe { container.write(ptr::null_mut()) };
    let Some(provider) = lookup_provider(provider) else {
        return E_INVALIDARG;
    };
    let name = match cstr_to_string(container_name) {
        Ok(value) => value,
        Err(status) => return status,
    };
    if let Err(error) = validate_container_name(&name) {
        return error.hresult();
    }
    let raw = register_handle(
        &CONTAINERS,
        ContainerHandle {
            store: provider.store,
            name,
        },
    );
    unsafe { container.write(raw) };
    S_OK
}

unsafe extern "system" fn close_container(_this: *mut c_void, container: *mut c_void) {
    if !container.is_null() {
        unregister_handle::<ContainerHandle>(&CONTAINERS, container);
    }
}

fn emit_blob_infos(callback: BlobInfoCallback, context: *mut c_void, blobs: &[(String, u64)]) {
    for (name, size) in blobs {
        let Ok(name) = CString::new(name.as_str()) else {
            break;
        };
        let info = XGameSaveBlobInfo {
            name: name.as_ptr(),
            size: (*size).min(u32::MAX as u64) as u32,
        };
        if unsafe { callback(&info, context) } == 0 {
            break;
        }
    }
}

unsafe fn enumerate_blobs_for(
    container: *mut c_void,
    prefix: Option<&str>,
    context: *mut c_void,
    callback: Option<BlobInfoCallback>,
) -> HResult {
    let Some(container) = lookup_container(container) else {
        return E_INVALIDARG;
    };
    let Some(callback) = callback else {
        return E_INVALIDARG;
    };
    let blobs = match container.store.enumerate_blobs(&container.name, prefix) {
        Ok(blobs) => blobs,
        Err(error) => return error.hresult(),
    };
    emit_blob_infos(callback, context, &blobs);
    S_OK
}

unsafe extern "system" fn enumerate_blob_info(
    _this: *mut c_void,
    container: *mut c_void,
    context: *mut c_void,
    callback: Option<BlobInfoCallback>,
) -> HResult {
    unsafe { enumerate_blobs_for(container, None, context, callback) }
}

unsafe extern "system" fn enumerate_blob_info_by_name(
    _this: *mut c_void,
    container: *mut c_void,
    blob_name_prefix: *const c_char,
    context: *mut c_void,
    callback: Option<BlobInfoCallback>,
) -> HResult {
    let prefix = match optional_cstr(blob_name_prefix) {
        Ok(prefix) => prefix,
        Err(status) => return status,
    };
    unsafe { enumerate_blobs_for(container, prefix.as_deref(), context, callback) }
}

// ---------------------------------------------------------------------------
// Blob reading
// ---------------------------------------------------------------------------

fn packed_blob_size(blobs: &[(String, Vec<u8>)]) -> usize {
    if blobs.is_empty() {
        return 0;
    }
    let structs = blobs.len().saturating_mul(mem::size_of::<XGameSaveBlob>());
    let data = blobs.iter().map(|(_, data)| data.len()).sum::<usize>();
    let names = blobs.iter().map(|(name, _)| name.len() + 1).sum::<usize>();
    structs.saturating_add(data).saturating_add(names)
}

fn write_blob_result(
    buffer: *mut XGameSaveBlob,
    buffer_size: usize,
    blobs: &[(String, Vec<u8>)],
    fallback_names: Option<&[*const c_char]>,
) -> HResult {
    if blobs.is_empty() {
        return S_OK;
    }
    if buffer.is_null() {
        return E_POINTER;
    }
    let structs_size = match blobs.len().checked_mul(mem::size_of::<XGameSaveBlob>()) {
        Some(size) => size,
        None => return E_FAIL,
    };
    let data_size = match blobs
        .iter()
        .try_fold(0usize, |total, (_, data)| total.checked_add(data.len()))
    {
        Some(size) => size,
        None => return E_FAIL,
    };
    let names_size = match blobs
        .iter()
        .try_fold(0usize, |total, (name, _)| total.checked_add(name.len() + 1))
    {
        Some(size) => size,
        None => return E_FAIL,
    };
    let minimal_size = match structs_size.checked_add(data_size) {
        Some(size) => size,
        None => return E_FAIL,
    };
    let full_size = match minimal_size.checked_add(names_size) {
        Some(size) => size,
        None => return E_FAIL,
    };
    if buffer_size < minimal_size {
        return E_NOT_SUFFICIENT_BUFFER;
    }
    let names_inline = buffer_size >= full_size;
    if !names_inline && fallback_names.is_none() {
        return E_NOT_SUFFICIENT_BUFFER;
    }
    let base = buffer.cast::<u8>();
    let mut data_offset = structs_size;
    let mut names_offset = minimal_size;
    for (index, (name, data)) in blobs.iter().enumerate() {
        let data_ptr = unsafe { base.add(data_offset) };
        let name_ptr = if names_inline {
            let slot_ptr = unsafe { base.add(names_offset) };
            unsafe {
                ptr::copy_nonoverlapping(name.as_ptr(), slot_ptr, name.len());
                *slot_ptr.add(name.len()) = 0;
            }
            names_offset += name.len() + 1;
            slot_ptr.cast::<c_char>()
        } else {
            match fallback_names.and_then(|names| names.get(index)) {
                Some(ptr) => *ptr,
                None => return E_INVALIDARG,
            }
        };
        if data.len() > u32::MAX as usize {
            return E_FAIL;
        }
        unsafe {
            ptr::copy_nonoverlapping(data.as_ptr(), data_ptr, data.len());
            buffer.add(index).write(XGameSaveBlob {
                info: XGameSaveBlobInfo {
                    name: name_ptr,
                    size: data.len() as u32,
                },
                data: data_ptr,
            });
        }
        data_offset += data.len();
    }
    S_OK
}

unsafe extern "system" fn read_blob_data(
    _this: *mut c_void,
    container: *mut c_void,
    blob_names: *const *const c_char,
    count_of_blobs: *mut u32,
    blobs_size: usize,
    blob_data: *mut XGameSaveBlob,
) -> HResult {
    if count_of_blobs.is_null() {
        return E_POINTER;
    }
    let requested = unsafe { *count_of_blobs } as usize;
    if requested == 0 {
        unsafe { count_of_blobs.write(0) };
        return S_OK;
    }
    if blob_names.is_null() || blob_data.is_null() {
        return E_POINTER;
    }
    let Some(container) = lookup_container(container) else {
        return E_INVALIDARG;
    };
    let mut names = Vec::with_capacity(requested);
    let mut name_ptrs = Vec::with_capacity(requested);
    for index in 0..requested {
        let ptr = unsafe { *blob_names.add(index) };
        if ptr.is_null() {
            return E_INVALIDARG;
        }
        let name = match cstr_to_string(ptr) {
            Ok(name) => name,
            Err(status) => return status,
        };
        names.push(name);
        name_ptrs.push(ptr);
    }
    let blobs = match container.store.read_blobs(&container.name, &names) {
        Ok(blobs) => blobs,
        Err(error) => return error.hresult(),
    };
    let status = write_blob_result(blob_data, blobs_size, &blobs, Some(&name_ptrs));
    if status >= 0 {
        unsafe { count_of_blobs.write(blobs.len() as u32) };
    }
    status
}

static ID_READ_ASYNC: u8 = 0x14;
const NAME_READ_ASYNC: &[u8] = b"XGameSaveReadBlobDataAsync\0";

struct ReadContext {
    store: Arc<Store>,
    container: String,
    names: Vec<String>,
    blobs: Option<Vec<(String, Vec<u8>)>>,
    hr: HResult,
}

unsafe extern "system" fn read_blob_data_provider(
    operation: XAsyncOp,
    provider_data: *const XAsyncProviderData,
) -> HResult {
    if provider_data.is_null() {
        return E_POINTER;
    }
    let provider_data = unsafe { &*provider_data };
    let context = provider_data.context.cast::<ReadContext>();
    if context.is_null() {
        return E_POINTER;
    }
    match operation {
        XAsyncOp::Begin => unsafe { crate::xasync::schedule(provider_data.async_block, 0) },
        XAsyncOp::DoWork => {
            let context = unsafe { &mut *context };
            match context.store.read_blobs(&context.container, &context.names) {
                Ok(blobs) => {
                    let required =
                        packed_blob_size(&blobs).saturating_add(mem::size_of::<u32>());
                    context.blobs = Some(blobs);
                    unsafe {
                        crate::xasync::complete(provider_data.async_block, S_OK, required);
                    }
                }
                Err(error) => {
                    context.hr = error.hresult();
                    context.blobs = None;
                    unsafe {
                        crate::xasync::complete(
                            provider_data.async_block,
                            S_OK,
                            mem::size_of::<HResult>(),
                        );
                    }
                }
            }
            S_OK
        }
        XAsyncOp::GetResult => {
            let context = unsafe { &*context };
            if context.hr < 0 {
                if provider_data.buffer.is_null()
                    || provider_data.buffer_size < mem::size_of::<HResult>()
                {
                    return E_NOT_SUFFICIENT_BUFFER;
                }
                unsafe { provider_data.buffer.cast::<HResult>().write(context.hr) };
                return S_OK;
            }
            let Some(blobs) = context.blobs.as_ref() else {
                return E_FAIL;
            };
            let packed = packed_blob_size(blobs);
            let required = packed.saturating_add(mem::size_of::<u32>());
            if provider_data.buffer.is_null() || provider_data.buffer_size < required {
                return E_NOT_SUFFICIENT_BUFFER;
            }
            let status = write_blob_result(
                provider_data.buffer.cast::<XGameSaveBlob>(),
                packed,
                blobs,
                None,
            );
            if status < 0 {
                return status;
            }
            unsafe {
                provider_data
                    .buffer
                    .cast::<u8>()
                    .add(packed)
                    .cast::<u32>()
                    .write(blobs.len() as u32);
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

unsafe extern "system" fn read_blob_data_async(
    _this: *mut c_void,
    container: *mut c_void,
    blob_names: *const *const c_char,
    count_of_blobs: u32,
    async_block: *mut XAsyncBlock,
) -> HResult {
    if async_block.is_null() {
        return E_POINTER;
    }
    let Some(container) = lookup_container(container) else {
        return E_INVALIDARG;
    };
    let count = count_of_blobs as usize;
    if count > 100_000 {
        return E_INVALIDARG;
    }
    let mut names = Vec::with_capacity(count);
    if count > 0 && blob_names.is_null() {
        return E_POINTER;
    }
    for index in 0..count {
        let ptr = unsafe { *blob_names.add(index) };
        match cstr_to_string(ptr) {
            Ok(name) => names.push(name),
            Err(status) => return status,
        }
    }
    let context = Box::into_raw(Box::new(ReadContext {
        store: container.store,
        container: container.name,
        names,
        blobs: None,
        hr: S_OK,
    }));
    let status = unsafe {
        crate::xasync::begin(
            async_block,
            context.cast(),
            identity_ptr(&ID_READ_ASYNC),
            NAME_READ_ASYNC.as_ptr().cast(),
            read_blob_data_provider,
        )
    };
    if status < 0 {
        unsafe { drop(Box::from_raw(context)) };
    }
    status
}

unsafe extern "system" fn read_blob_data_result(
    _this: *mut c_void,
    async_block: *mut XAsyncBlock,
    blobs_size: usize,
    blob_data: *mut XGameSaveBlob,
    count_of_blobs: *mut u32,
) -> HResult {
    if async_block.is_null() || count_of_blobs.is_null() {
        return E_POINTER;
    }
    let mut required = 0usize;
    let status = unsafe { crate::xasync::get_result_size(async_block, &mut required) };
    if status < 0 {
        return status;
    }
    if required < mem::size_of::<i32>() {
        return E_FAIL;
    }
    if blob_data.is_null() || blobs_size < required {
        return E_NOT_SUFFICIENT_BUFFER;
    }
    let status = unsafe {
        crate::xasync::get_result(
            async_block,
            identity_ptr(&ID_READ_ASYNC),
            blobs_size,
            blob_data.cast(),
            ptr::null_mut(),
        )
    };
    if status < 0 {
        return status;
    }
    let marker = unsafe {
        blob_data
            .cast::<u8>()
            .add(required - mem::size_of::<i32>())
            .cast::<i32>()
            .read()
    };
    if marker < 0 {
        return marker;
    }
    unsafe { count_of_blobs.write(marker as u32) };
    S_OK
}

// ---------------------------------------------------------------------------
// Updates
// ---------------------------------------------------------------------------

unsafe extern "system" fn create_update(
    _this: *mut c_void,
    container: *mut c_void,
    container_display_name: *const c_char,
    update: *mut *mut c_void,
) -> HResult {
    if update.is_null() {
        return E_POINTER;
    }
    unsafe { update.write(ptr::null_mut()) };
    let Some(container) = lookup_container(container) else {
        return E_INVALIDARG;
    };
    let display_name = match optional_cstr(container_display_name) {
        Ok(Some(value)) => value,
        Ok(None) => container.name.clone(),
        Err(status) => return status,
    };
    if display_name.len() > 256 {
        return E_INVALIDARG;
    }
    let raw = register_handle(
        &UPDATES,
        UpdateHandle {
            inner: Arc::new(Mutex::new(UpdateData {
                store: container.store,
                container_name: container.name,
                display_name,
                ops: Vec::new(),
            })),
        },
    );
    unsafe { update.write(raw) };
    S_OK
}

unsafe extern "system" fn close_update(_this: *mut c_void, update: *mut c_void) {
    if !update.is_null() {
        unregister_handle::<UpdateHandle>(&UPDATES, update);
    }
}

unsafe extern "system" fn submit_blob_write(
    _this: *mut c_void,
    update: *mut c_void,
    blob_name: *const c_char,
    data: *mut u8,
    byte_count: usize,
) -> HResult {
    let Some(update) = lookup_update(update) else {
        return E_INVALIDARG;
    };
    let name = match cstr_to_string(blob_name) {
        Ok(name) => name,
        Err(status) => return status,
    };
    if let Err(error) = validate_blob_name(&name) {
        return error.hresult();
    }
    if byte_count > MAX_BLOB_SIZE {
        return E_INVALIDARG;
    }
    if byte_count > 0 && data.is_null() {
        return E_POINTER;
    }
    let mut data_guard = update
        .inner
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if data_guard.ops.iter().any(|op| op.name() == name) {
        return E_INVALIDARG;
    }
    let bytes = if byte_count == 0 {
        Vec::new()
    } else {
        unsafe { std::slice::from_raw_parts(data, byte_count) }.to_vec()
    };
    let current = data_guard
        .ops
        .iter()
        .map(|op| match op {
            UpdateOp::Write { data, .. } => data.len(),
            UpdateOp::Delete { .. } => 0,
        })
        .sum::<usize>();
    if current.saturating_add(bytes.len()) > MAX_UPDATE_SIZE {
        return E_INVALIDARG;
    }
    data_guard.ops.push(UpdateOp::Write { name, data: bytes });
    S_OK
}

unsafe extern "system" fn submit_blob_delete(
    _this: *mut c_void,
    update: *mut c_void,
    blob_name: *const c_char,
) -> HResult {
    let Some(update) = lookup_update(update) else {
        return E_INVALIDARG;
    };
    let name = match cstr_to_string(blob_name) {
        Ok(name) => name,
        Err(status) => return status,
    };
    if let Err(error) = validate_blob_name(&name) {
        return error.hresult();
    }
    let mut data_guard = update
        .inner
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if data_guard.ops.iter().any(|op| op.name() == name) {
        return E_INVALIDARG;
    }
    data_guard.ops.push(UpdateOp::Delete { name });
    S_OK
}

fn submit_update_data(data: &mut UpdateData) -> HResult {
    let status = match data.store.apply_update(
        &data.container_name,
        Some(&data.display_name),
        &data.ops,
    ) {
        Ok(()) => S_OK,
        Err(error) => error.hresult(),
    };
    if status >= 0 {
        data.ops.clear();
    }
    status
}

unsafe extern "system" fn submit_update(_this: *mut c_void, update: *mut c_void) -> HResult {
    let Some(update) = lookup_update(update) else {
        return E_INVALIDARG;
    };
    let mut data = update
        .inner
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    submit_update_data(&mut data)
}

static ID_UPDATE_ASYNC: u8 = 0x15;
const NAME_UPDATE_ASYNC: &[u8] = b"XGameSaveSubmitUpdateAsync\0";

struct UpdateContext {
    inner: Arc<Mutex<UpdateData>>,
    hr: HResult,
}

unsafe extern "system" fn update_provider(
    operation: XAsyncOp,
    provider_data: *const XAsyncProviderData,
) -> HResult {
    if provider_data.is_null() {
        return E_POINTER;
    }
    let provider_data = unsafe { &*provider_data };
    let context = provider_data.context.cast::<UpdateContext>();
    if context.is_null() {
        return E_POINTER;
    }
    match operation {
        XAsyncOp::Begin => unsafe { crate::xasync::schedule(provider_data.async_block, 0) },
        XAsyncOp::DoWork => {
            let context = unsafe { &mut *context };
            let status = {
                let mut data = context
                    .inner
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                submit_update_data(&mut data)
            };
            context.hr = status;
            unsafe {
                crate::xasync::complete(
                    provider_data.async_block,
                    S_OK,
                    mem::size_of::<HResult>(),
                );
            }
            S_OK
        }
        XAsyncOp::GetResult => {
            let context = unsafe { &*context };
            if provider_data.buffer.is_null()
                || provider_data.buffer_size < mem::size_of::<HResult>()
            {
                return E_NOT_SUFFICIENT_BUFFER;
            }
            unsafe { provider_data.buffer.cast::<HResult>().write(context.hr) };
            S_OK
        }
        XAsyncOp::Cancel => S_OK,
        XAsyncOp::Cleanup => {
            unsafe { drop(Box::from_raw(context)) };
            S_OK
        }
    }
}

unsafe extern "system" fn submit_update_async(
    _this: *mut c_void,
    update: *mut c_void,
    async_block: *mut XAsyncBlock,
) -> HResult {
    if async_block.is_null() {
        return E_POINTER;
    }
    let Some(update) = lookup_update(update) else {
        return E_INVALIDARG;
    };
    let context = Box::into_raw(Box::new(UpdateContext {
        inner: update.inner,
        hr: S_OK,
    }));
    let status = unsafe {
        crate::xasync::begin(
            async_block,
            context.cast(),
            identity_ptr(&ID_UPDATE_ASYNC),
            NAME_UPDATE_ASYNC.as_ptr().cast(),
            update_provider,
        )
    };
    if status < 0 {
        unsafe { drop(Box::from_raw(context)) };
    }
    status
}

unsafe extern "system" fn submit_update_result(
    _this: *mut c_void,
    async_block: *mut XAsyncBlock,
) -> HResult {
    if async_block.is_null() {
        return E_POINTER;
    }
    let mut status = E_FAIL;
    let result = unsafe {
        crate::xasync::get_result(
            async_block,
            identity_ptr(&ID_UPDATE_ASYNC),
            mem::size_of::<HResult>(),
            (&mut status as *mut HResult).cast(),
            ptr::null_mut(),
        )
    };
    if result < 0 { result } else { status }
}

// ---------------------------------------------------------------------------
// XGameSaveFiles folder mapping
// ---------------------------------------------------------------------------

static ID_FILES_FOLDER_ASYNC: u8 = 0x16;
const NAME_FILES_FOLDER_ASYNC: &[u8] = b"XGameSaveFilesGetFolderWithUiAsync\0";

struct FolderContext {
    path: PathBuf,
    folder: Vec<u8>,
    hr: HResult,
}

unsafe extern "system" fn folder_provider(
    operation: XAsyncOp,
    provider_data: *const XAsyncProviderData,
) -> HResult {
    if provider_data.is_null() {
        return E_POINTER;
    }
    let provider_data = unsafe { &*provider_data };
    let context = provider_data.context.cast::<FolderContext>();
    if context.is_null() {
        return E_POINTER;
    }
    match operation {
        XAsyncOp::Begin => unsafe { crate::xasync::schedule(provider_data.async_block, 0) },
        XAsyncOp::DoWork => {
            let context = unsafe { &mut *context };
            if fs::create_dir_all(&context.path).is_err() {
                context.hr = E_FAIL;
            }
            let required = if context.hr == S_OK {
                context.folder.len()
            } else {
                0
            };
            unsafe {
                crate::xasync::complete(provider_data.async_block, context.hr, required);
            }
            S_OK
        }
        XAsyncOp::GetResult => {
            let context = unsafe { &*context };
            if context.hr < 0 {
                return context.hr;
            }
            if context.folder.is_empty() {
                return S_OK;
            }
            if provider_data.buffer.is_null() || provider_data.buffer_size < context.folder.len() {
                return E_NOT_SUFFICIENT_BUFFER;
            }
            unsafe {
                ptr::copy_nonoverlapping(
                    context.folder.as_ptr(),
                    provider_data.buffer.cast::<u8>(),
                    context.folder.len(),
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

unsafe extern "system" fn files_get_folder_with_ui_async(
    _this: *mut c_void,
    requesting_user: *mut c_void,
    configuration_id: *const c_char,
    async_block: *mut XAsyncBlock,
) -> HResult {
    if async_block.is_null() {
        return E_POINTER;
    }
    let config_id = match optional_cstr(configuration_id) {
        Ok(Some(value)) => value,
        Ok(None) => "default".to_string(),
        Err(status) => return status,
    };
    let folder = files_folder_for_config(&config_id, &resolve_user_key(requesting_user));
    let mut bytes = folder.to_string_lossy().into_owned().into_bytes();
    bytes.push(0);
    let context = Box::into_raw(Box::new(FolderContext {
        path: folder,
        folder: bytes,
        hr: S_OK,
    }));
    let status = unsafe {
        crate::xasync::begin(
            async_block,
            context.cast(),
            identity_ptr(&ID_FILES_FOLDER_ASYNC),
            NAME_FILES_FOLDER_ASYNC.as_ptr().cast(),
            folder_provider,
        )
    };
    if status < 0 {
        unsafe { drop(Box::from_raw(context)) };
    }
    status
}

unsafe extern "system" fn files_get_folder_with_ui_result(
    _this: *mut c_void,
    async_block: *mut XAsyncBlock,
    folder_size: usize,
    folder_result: *mut c_char,
) -> HResult {
    if async_block.is_null() || folder_result.is_null() {
        return E_POINTER;
    }
    unsafe {
        crate::xasync::get_result(
            async_block,
            identity_ptr(&ID_FILES_FOLDER_ASYNC),
            folder_size,
            folder_result.cast(),
            ptr::null_mut(),
        )
    }
}

unsafe extern "system" fn files_get_remaining_quota(
    _this: *mut c_void,
    user: *mut c_void,
    configuration_id: *const c_char,
    remaining_quota: *mut i64,
) -> HResult {
    if remaining_quota.is_null() {
        return E_POINTER;
    }
    let config_id = match optional_cstr(configuration_id) {
        Ok(Some(value)) => value,
        Ok(None) => "default".to_string(),
        Err(status) => return status,
    };
    let store = store_for_config(&config_id, &resolve_user_key(user));
    match store.remaining_quota() {
        Ok(value) => {
            unsafe { remaining_quota.write(value) };
            S_OK
        }
        Err(error) => error.hresult(),
    }
}


// ---------------------------------------------------------------------------
// IXGameSaveImpl4 extension: PFXGameSave (PlayFab cloud game-save contract)
// ---------------------------------------------------------------------------
//
// The official runtime's PlayFab game-save provider syncs the per-user save
// folder with PlayFab. Without a reachable PlayFab title entity this provider
// keeps the same contract locally: the config handle owns a real per-user
// save folder, quota/upload/description async operations follow the official
// XAsync lifecycle, and the UI callback/response bookkeeping is preserved.

const PFX_INIT_FLAG_USE_ENTITY_AUTH: u32 = 0x4;
const PFX_INIT_FLAG_USE_FILE_LOCATION: u32 = 0x8;
const PFX_KNOWN_INIT_FLAGS: u32 = 0xf;
const PFX_UPLOAD_KEEP_ACTIVE: u32 = 0x0;
const PFX_UPLOAD_RELEASE_ACTIVE: u32 = 0x1;
const PFX_DEFAULT_QUOTA_BYTES: i64 = 1024 * 1024 * 1024;
const E_GS_PLAYFAB_INVALID_LOCATION: HResult = 0x8083_2305_u32 as i32;

// PFXGameSaveSyncState
const PFX_SYNC_COMPLETE: u32 = 5;

#[repr(C)]
struct PfxGameSaveConfigRequest {
    requesting_user: *mut c_void,
    title_id: *const c_char,
    api_url: *const c_char,
    flags: u32,
    entity_id: *const c_char,
    entity_token: *const c_char,
    file_location: *const c_char,
}

#[allow(dead_code)]
struct PfxGameSaveConfig {
    title_id: String,
    api_url: String,
    flags: u32,
    entity_id: Option<String>,
    entity_token: Option<String>,
    folder: PathBuf,
    user_xuid: u64,
}

/// Mirrors `PFXGameSaveUiCallbacks` (14 pointers, layout only; callbacks are
/// retained for UI-driven sync flows).
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct PfxGameSaveUiCallbacks {
    progress_callback: usize,
    progress_context: usize,
    sync_failed_callback: usize,
    sync_failed_context: usize,
    active_device_contention_callback: usize,
    active_device_contention_context: usize,
    conflict_callback: usize,
    conflict_context: usize,
    out_of_storage_callback: usize,
    out_of_storage_context: usize,
    active_device_contention_with_descriptor_callback: usize,
    active_device_contention_with_descriptor_context: usize,
    conflict_with_descriptor_callback: usize,
    conflict_with_descriptor_context: usize,
}

#[derive(Default)]
struct PfxUiState {
    description: String,
    sync_state: u32,
    current: u64,
    total: u64,
    ui_callbacks: Option<PfxGameSaveUiCallbacks>,
    active_device_changed_callback: (usize, usize),
    progress_response: u32,
    sync_failed_response: u32,
    active_device_contention_response: u32,
    conflict_response: u32,
    out_of_storage_response: u32,
}

static PFX_CONFIGS: LazyLock<Mutex<HashSet<usize>>> =
    LazyLock::new(|| Mutex::new(HashSet::new()));
static PFX_UI: LazyLock<Mutex<PfxUiState>> = LazyLock::new(|| Mutex::new(PfxUiState::default()));

fn pfx_config(handle: *mut c_void) -> Option<&'static PfxGameSaveConfig> {
    if handle.is_null() {
        return None;
    }
    let known = PFX_CONFIGS
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .contains(&(handle as usize));
    known.then(|| unsafe { &*handle.cast::<PfxGameSaveConfig>() })
}

fn folder_size(path: &Path) -> u64 {
    let Ok(entries) = fs::read_dir(path) else {
        return 0;
    };
    let mut total = 0u64;
    for entry in entries.flatten() {
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() {
            total = total.saturating_add(folder_size(&entry.path()));
        } else if let Ok(metadata) = entry.metadata() {
            total = total.saturating_add(metadata.len());
        }
    }
    total
}

fn pfx_default_folder(title_id: &str, xuid: u64) -> PathBuf {
    default_storage_root()
        .join("PlayFabGameSave")
        .join(hex_encode(title_id.as_bytes()))
        .join(xuid.to_string())
}

unsafe extern "system" fn pfx_initialize_config(
    request: *mut PfxGameSaveConfigRequest,
    out_config: *mut *mut c_void,
) -> HResult {
    if out_config.is_null() {
        return E_POINTER;
    }
    unsafe { out_config.write(ptr::null_mut()) };
    if request.is_null() {
        return E_POINTER;
    }
    let request = unsafe { &*request };
    if !crate::xuser::valid_user(request.requesting_user) {
        return E_INVALIDARG;
    }
    let Some(user_xuid) = crate::xuser::user_xuid(request.requesting_user) else {
        return E_INVALIDARG;
    };
    let title_id = match cstr_to_string(request.title_id) {
        Ok(value) if !value.is_empty() => value,
        Ok(_) => return E_INVALIDARG,
        Err(status) => return status,
    };
    if request.flags & !PFX_KNOWN_INIT_FLAGS != 0 {
        return E_INVALIDARG;
    }
    let api_url = match optional_cstr(request.api_url) {
        Ok(value) => value.unwrap_or_default(),
        Err(status) => return status,
    };
    let entity_auth = request.flags & PFX_INIT_FLAG_USE_ENTITY_AUTH != 0;
    let (entity_id, entity_token) = if entity_auth {
        let entity_id = match cstr_to_string(request.entity_id) {
            Ok(value) if !value.is_empty() => value,
            _ => return E_INVALIDARG,
        };
        let entity_token = match cstr_to_string(request.entity_token) {
            Ok(value) if !value.is_empty() => value,
            _ => return E_INVALIDARG,
        };
        (Some(entity_id), Some(entity_token))
    } else {
        (None, None)
    };
    let folder = if request.flags & PFX_INIT_FLAG_USE_FILE_LOCATION != 0 {
        match cstr_to_string(request.file_location) {
            Ok(value) if !value.is_empty() => PathBuf::from(value),
            _ => return E_INVALIDARG,
        }
    } else {
        pfx_default_folder(&title_id, user_xuid)
    };
    if let Err(error) = fs::create_dir_all(&folder) {
        crate::log::warn(&format!(
            "PFXGameSave folder unavailable | reason={error}"
        ));
        return E_GS_PLAYFAB_INVALID_LOCATION;
    }
    let config = Box::new(PfxGameSaveConfig {
        title_id,
        api_url,
        flags: request.flags,
        entity_id,
        entity_token,
        folder,
        user_xuid,
    });
    let raw = Box::into_raw(config);
    PFX_CONFIGS
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .insert(raw as usize);
    crate::log::info(&format!(
        "PFXGameSave config initialized | flags=0x{:X}",
        request.flags
    ));
    unsafe { out_config.write(raw.cast()) };
    S_OK
}

unsafe extern "system" fn pfx_free_config(config: *mut c_void) {
    if config.is_null() {
        return;
    }
    let removed = PFX_CONFIGS
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .remove(&(config as usize));
    if removed {
        // SAFETY: the pointer came from `Box::into_raw` in this module and
        // was still registered.
        unsafe { drop(Box::from_raw(config.cast::<PfxGameSaveConfig>())) };
    }
}

// --- GetFolderWithUi -------------------------------------------------------

static ID_PFX_FOLDER_ASYNC: u8 = 0x61;
const NAME_PFX_FOLDER_ASYNC: &[u8] = b"PFXGameSaveFilesGetFolderWithUiAsync\0";

struct PfxFolderContext {
    /// NUL-terminated UTF-8 folder path.
    path: Vec<u8>,
}

unsafe extern "system" fn pfx_folder_provider(
    operation: XAsyncOp,
    provider_data: *const XAsyncProviderData,
) -> HResult {
    if provider_data.is_null() {
        return E_POINTER;
    }
    let provider_data = unsafe { &*provider_data };
    let context = provider_data.context.cast::<PfxFolderContext>();
    if context.is_null() {
        return E_POINTER;
    }
    match operation {
        XAsyncOp::Begin => unsafe { crate::xasync::schedule(provider_data.async_block, 0) },
        XAsyncOp::DoWork => {
            let required = unsafe { (&*context).path.len() };
            unsafe { crate::xasync::complete(provider_data.async_block, S_OK, required) };
            S_OK
        }
        XAsyncOp::GetResult => {
            let bytes = unsafe { &(&*context).path };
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

unsafe extern "system" fn pfx_files_get_folder_with_ui_async(
    config_handle: *mut c_void,
    async_block: *mut XAsyncBlock,
) -> HResult {
    if async_block.is_null() {
        return E_POINTER;
    }
    let Some(config) = pfx_config(config_handle) else {
        return E_INVALIDARG;
    };
    let folder = config.folder.to_string_lossy().into_owned();
    let context = Box::into_raw(Box::new(PfxFolderContext {
        path: folder.into_bytes(),
    }));
    let status = unsafe {
        crate::xasync::begin(
            async_block,
            context.cast(),
            identity_ptr(&ID_PFX_FOLDER_ASYNC),
            NAME_PFX_FOLDER_ASYNC.as_ptr().cast(),
            pfx_folder_provider,
        )
    };
    if status < 0 {
        unsafe { drop(Box::from_raw(context)) };
    }
    status
}

unsafe extern "system" fn pfx_files_get_folder_with_ui_result(
    async_block: *mut XAsyncBlock,
    folder_size: usize,
    folder_result: *mut c_char,
) -> HResult {
    if async_block.is_null() {
        return E_POINTER;
    }
    unsafe {
        crate::xasync::get_result(
            async_block,
            identity_ptr(&ID_PFX_FOLDER_ASYNC),
            folder_size,
            folder_result.cast(),
            ptr::null_mut(),
        )
    }
}

unsafe extern "system" fn pfx_files_get_remaining_quota(
    config_handle: *mut c_void,
    remaining_quota: *mut i64,
) -> HResult {
    if remaining_quota.is_null() {
        return E_POINTER;
    }
    let Some(config) = pfx_config(config_handle) else {
        return E_INVALIDARG;
    };
    let used = folder_size(&config.folder).min(i64::MAX as u64) as i64;
    let remaining = (PFX_DEFAULT_QUOTA_BYTES - used).max(0);
    unsafe { remaining_quota.write(remaining) };
    S_OK
}

// --- Upload / SaveDescription async work -----------------------------------

static ID_PFX_WORK_ASYNC: u8 = 0x62;
const NAME_PFX_UPLOAD_ASYNC: &[u8] = b"PFXGameSaveFilesUploadWithUiAsync\0";
const NAME_PFX_DESCRIPTION_ASYNC: &[u8] = b"PFXGameSaveFilesSetSaveDescriptionAsync\0";

enum PfxWorkAction {
    Upload(PathBuf),
    SetDescription(String),
}

struct PfxWorkContext {
    action: PfxWorkAction,
}

unsafe extern "system" fn pfx_work_provider(
    operation: XAsyncOp,
    provider_data: *const XAsyncProviderData,
) -> HResult {
    if provider_data.is_null() {
        return E_POINTER;
    }
    let provider_data = unsafe { &*provider_data };
    let context = provider_data.context.cast::<PfxWorkContext>();
    if context.is_null() {
        return E_POINTER;
    }
    match operation {
        XAsyncOp::Begin => unsafe { crate::xasync::schedule(provider_data.async_block, 0) },
        XAsyncOp::DoWork => {
            let context = unsafe { &*context };
            let mut state = PFX_UI
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            match &context.action {
                PfxWorkAction::Upload(folder) => {
                    let total = folder_size(folder);
                    state.sync_state = PFX_SYNC_COMPLETE;
                    state.current = total;
                    state.total = total;
                }
                PfxWorkAction::SetDescription(description) => {
                    state.description = description.clone();
                }
            }
            drop(state);
            unsafe { crate::xasync::complete(provider_data.async_block, S_OK, 0) };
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

unsafe extern "system" fn pfx_files_upload_with_ui_async(
    config_handle: *mut c_void,
    options: u32,
    async_block: *mut XAsyncBlock,
) -> HResult {
    if async_block.is_null() {
        return E_POINTER;
    }
    if options != PFX_UPLOAD_KEEP_ACTIVE && options != PFX_UPLOAD_RELEASE_ACTIVE {
        return E_INVALIDARG;
    }
    let Some(config) = pfx_config(config_handle) else {
        return E_INVALIDARG;
    };
    let folder = config.folder.clone();
    let context = Box::into_raw(Box::new(PfxWorkContext {
        action: PfxWorkAction::Upload(folder),
    }));
    let status = unsafe {
        crate::xasync::begin(
            async_block,
            context.cast(),
            identity_ptr(&ID_PFX_WORK_ASYNC),
            NAME_PFX_UPLOAD_ASYNC.as_ptr().cast(),
            pfx_work_provider,
        )
    };
    if status < 0 {
        unsafe { drop(Box::from_raw(context)) };
    }
    status
}

unsafe extern "system" fn pfx_files_upload_with_ui_result(
    async_block: *mut XAsyncBlock,
) -> HResult {
    if async_block.is_null() {
        return E_POINTER;
    }
    crate::xasync::task_queue::xasync_get_status(async_block, 1)
}

unsafe extern "system" fn pfx_files_set_save_description_async(
    config_handle: *mut c_void,
    short_save_description: *const c_char,
    async_block: *mut XAsyncBlock,
) -> HResult {
    if async_block.is_null() {
        return E_POINTER;
    }
    if pfx_config(config_handle).is_none() {
        return E_INVALIDARG;
    }
    let description = match cstr_to_string(short_save_description) {
        Ok(value) => value,
        Err(status) => return status,
    };
    let context = Box::into_raw(Box::new(PfxWorkContext {
        action: PfxWorkAction::SetDescription(description),
    }));
    let status = unsafe {
        crate::xasync::begin(
            async_block,
            context.cast(),
            identity_ptr(&ID_PFX_WORK_ASYNC),
            NAME_PFX_DESCRIPTION_ASYNC.as_ptr().cast(),
            pfx_work_provider,
        )
    };
    if status < 0 {
        unsafe { drop(Box::from_raw(context)) };
    }
    status
}

unsafe extern "system" fn pfx_files_set_save_description_result(
    async_block: *mut XAsyncBlock,
) -> HResult {
    if async_block.is_null() {
        return E_POINTER;
    }
    crate::xasync::task_queue::xasync_get_status(async_block, 1)
}

// --- UI callbacks / progress bookkeeping -----------------------------------

unsafe extern "system" fn pfx_set_ui_callbacks(
    callbacks: *const PfxGameSaveUiCallbacks,
) -> HResult {
    let mut state = PFX_UI
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    state.ui_callbacks = if callbacks.is_null() {
        None
    } else {
        Some(unsafe { ptr::read(callbacks) })
    };
    S_OK
}

unsafe extern "system" fn pfx_set_active_device_changed_callback(
    callback: *mut c_void,
    context: *mut c_void,
) -> HResult {
    let mut state = PFX_UI
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    state.active_device_changed_callback = (callback as usize, context as usize);
    S_OK
}

unsafe extern "system" fn pfx_progress_ui_get_progress(
    requesting_user: *mut c_void,
    sync_state: *mut u32,
    current: *mut u64,
    total: *mut u64,
) -> HResult {
    if !crate::xuser::valid_user(requesting_user) {
        return E_INVALIDARG;
    }
    let state = PFX_UI
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    unsafe {
        if !sync_state.is_null() {
            sync_state.write(state.sync_state);
        }
        if !current.is_null() {
            current.write(state.current);
        }
        if !total.is_null() {
            total.write(state.total);
        }
    }
    S_OK
}

unsafe fn pfx_store_response(
    requesting_user: *mut c_void,
    response: u32,
    valid: impl Fn(u32) -> bool,
    slot: impl FnOnce(&mut PfxUiState) -> &mut u32,
) -> HResult {
    if !crate::xuser::valid_user(requesting_user) || !valid(response) {
        return E_INVALIDARG;
    }
    let mut state = PFX_UI
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    *slot(&mut state) = response;
    S_OK
}

unsafe extern "system" fn pfx_set_progress_ui_response(
    requesting_user: *mut c_void,
    response: u32,
) -> HResult {
    unsafe {
        pfx_store_response(requesting_user, response, |value| value == 0, |state| {
            &mut state.progress_response
        })
    }
}

unsafe extern "system" fn pfx_set_sync_failed_ui_response(
    requesting_user: *mut c_void,
    response: u32,
) -> HResult {
    unsafe {
        pfx_store_response(requesting_user, response, |value| value <= 2, |state| {
            &mut state.sync_failed_response
        })
    }
}

unsafe extern "system" fn pfx_set_active_device_contention_ui_response(
    requesting_user: *mut c_void,
    response: u32,
) -> HResult {
    unsafe {
        pfx_store_response(requesting_user, response, |value| value <= 2, |state| {
            &mut state.active_device_contention_response
        })
    }
}

unsafe extern "system" fn pfx_set_conflict_ui_response(
    requesting_user: *mut c_void,
    response: u32,
) -> HResult {
    unsafe {
        pfx_store_response(requesting_user, response, |value| value <= 2, |state| {
            &mut state.conflict_response
        })
    }
}

unsafe extern "system" fn pfx_set_out_of_storage_ui_response(
    requesting_user: *mut c_void,
    response: u32,
) -> HResult {
    unsafe {
        pfx_store_response(requesting_user, response, |value| value <= 1, |state| {
            &mut state.out_of_storage_response
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

    fn temp_root(label: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "xgameruntime-gamesave-{label}-{}-{}",
            std::process::id(),
            NEXT_TEMP.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&path);
        path
    }

    fn test_store(quota: u64) -> (Store, PathBuf) {
        let path = temp_root("store");
        let store = Store::new(path.clone(), quota);
        store.ensure_ready().unwrap();
        (store, path)
    }

    #[test]
    fn abi_layout_and_vtable_size_match_windows_contract() {
        assert_eq!(mem::size_of::<XGameSaveBlobInfo>(), 16);
        assert_eq!(mem::size_of::<XGameSaveBlob>(), 24);
        assert_eq!(mem::size_of::<XGameSaveContainerInfo>(), 48);
        assert_eq!(mem::size_of::<GameSaveVtable>(), 61 * 8);
        assert_eq!(mem::size_of::<GameSaveVtableImpl4>(), 78 * 8);
        assert_eq!(core::mem::size_of_val(&GameSaveVtable { slots: [0; 61] }), 61 * 8);
    }

    #[test]
    fn impl4_extends_the_same_table_instead_of_letting_calls_run_past_it() {
        // Asking for Impl4 first must still yield the real base methods.
        let mut out = core::ptr::null_mut();
        assert_eq!(unsafe { query_interface(&IID_IXGAMESAVE_IMPL4, &mut out) }, S_OK);
        let holder = unsafe { &*(out as *const GameSaveObject) };
        let table = unsafe { &*holder.vtable.cast::<GameSaveVtableImpl4>() };
        let base = VTABLE.get().expect("base table initialized");
        assert_eq!(&table.slots[..61], &base.slots[..]);
        assert!(
            table.slots[0] != 0,
            "the base methods must be copied, not left null"
        );
        assert!(table.slots[61..].iter().all(|slot| *slot != 0));
        assert_eq!(
            table.slots[61],
            pfx_initialize_config as *const () as usize
        );
        assert_eq!(
            table.slots[77],
            pfx_set_out_of_storage_ui_response as *const () as usize
        );

        // An Impl4 object answers every supported revision with its own view.
        for iid in [
            IID_IUNKNOWN,
            IID_IXGAMESAVE_IMPL,
            IID_IXGAMESAVE_IMPL2,
            IID_IXGAMESAVE_IMPL3,
            IID_IXGAMESAVE_IMPL4,
        ] {
            let mut view = core::ptr::null_mut();
            assert_eq!(
                unsafe { object_query_interface(out, &iid, &mut view) },
                S_OK
            );
            assert_eq!(view, out, "Impl4 object must stay Impl4 for {iid:?}");
        }
        // The base object upgrades to Impl4 on request and keeps its view otherwise.
        let base_object = object();
        for iid in [IID_IUNKNOWN, IID_IXGAMESAVE_IMPL3] {
            let mut view = core::ptr::null_mut();
            assert_eq!(unsafe { object_query_interface(base_object, &iid, &mut view) }, S_OK);
            assert_eq!(view, base_object);
        }
        let mut view = core::ptr::null_mut();
        assert_eq!(
            unsafe { object_query_interface(base_object, &IID_IXGAMESAVE_IMPL4, &mut view) },
            S_OK
        );
        assert_eq!(view, out);
    }

    #[test]
    fn accepts_all_gamesave_interface_revisions() {
        for iid in [
            IID_IUNKNOWN,
            IID_IXGAMESAVE_IMPL,
            IID_IXGAMESAVE_IMPL2,
            IID_IXGAMESAVE_IMPL3,
            IID_IXGAMESAVE_IMPL4,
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
    fn store_round_trips_containers_blobs_and_transactions() {
        let (store, path) = test_store(1024 * 1024);
        let write = UpdateOp::Write {
            name: "level.dat".into(),
            data: vec![1, 2, 3, 4],
        };
        store
            .apply_update("WORLDabc=", Some("My World"), &[write])
            .unwrap();
        let info = store.container_info("WORLDabc=").unwrap().unwrap();
        assert_eq!(info.display_name, "My World");
        assert_eq!(info.blob_count(), 1);
        assert_eq!(info.total_size(), 4);
        assert!(!info.needs_sync);

        let blobs = store
            .read_blobs("WORLDabc=", &["level.dat".into()])
            .unwrap();
        assert_eq!(blobs[0].1, vec![1, 2, 3, 4]);

        let listed = store.enumerate_containers(Some("WORLD")).unwrap();
        assert_eq!(listed.len(), 1);
        let blob_info = store.enumerate_blobs("WORLDabc=", Some("level")).unwrap();
        assert_eq!(blob_info, vec![("level.dat".to_string(), 4)]);

        store
            .apply_update(
                "WORLDabc=",
                None,
                &[UpdateOp::Delete {
                    name: "level.dat".into(),
                }],
            )
            .unwrap();
        assert_eq!(
            store.container_info("WORLDabc=").unwrap().unwrap().blob_count(),
            0
        );
        let _ = fs::remove_dir_all(path);
    }

    #[test]
    fn store_rejects_duplicate_ops_and_quota_overruns() {
        let (store, path) = test_store(8);
        let duplicate = [
            UpdateOp::Write {
                name: "a".into(),
                data: vec![0],
            },
            UpdateOp::Delete { name: "a".into() },
        ];
        assert!(matches!(
            store.apply_update("C", None, &duplicate),
            Err(StoreError::InvalidArgument)
        ));
        let too_big = [UpdateOp::Write {
            name: "a".into(),
            data: vec![0; 9],
        }];
        assert!(matches!(
            store.apply_update("C", None, &too_big),
            Err(StoreError::QuotaExceeded)
        ));
        store
            .apply_update(
                "C",
                None,
                &[UpdateOp::Write {
                    name: "a".into(),
                    data: vec![0; 8],
                }],
            )
            .unwrap();
        assert_eq!(store.remaining_quota().unwrap(), 0);
        let _ = fs::remove_dir_all(path);
    }

    #[test]
    fn synchronous_com_provider_round_trips_blob_data() {
        let root = temp_root("com");
        let store = Store::new(root.clone(), 1024 * 1024);
        store.ensure_ready().unwrap();
        let provider = register_provider(store, "SCID-test".into());

        let container_name = CString::new("WORLDabc").unwrap();
        let mut container = ptr::null_mut();
        assert_eq!(
            unsafe {
                create_container(
                    ptr::null_mut(),
                    provider,
                    container_name.as_ptr(),
                    &mut container,
                )
            },
            S_OK
        );
        assert!(!container.is_null());

        let display = CString::new("Display").unwrap();
        let mut update = ptr::null_mut();
        assert_eq!(
            unsafe {
                create_update(
                    ptr::null_mut(),
                    container,
                    display.as_ptr(),
                    &mut update,
                )
            },
            S_OK
        );
        let blob_name = CString::new("level.dat").unwrap();
        let mut payload = vec![9u8, 8, 7, 6];
        assert_eq!(
            unsafe {
                submit_blob_write(
                    ptr::null_mut(),
                    update,
                    blob_name.as_ptr(),
                    payload.as_mut_ptr(),
                    payload.len(),
                )
            },
            S_OK
        );
        assert_eq!(
            unsafe { submit_update(ptr::null_mut(), update) },
            S_OK
        );
        unsafe { close_update(ptr::null_mut(), update) };

        let mut names = [blob_name.as_ptr()];
        let mut count = 1u32;
        let mut buffer = [0u64; 32];
        let buffer_size = buffer.len() * mem::size_of::<u64>();
        assert_eq!(
            unsafe {
                read_blob_data(
                    ptr::null_mut(),
                    container,
                    names.as_mut_ptr(),
                    &mut count,
                    buffer_size,
                    buffer.as_mut_ptr().cast::<XGameSaveBlob>(),
                )
            },
            S_OK
        );
        assert_eq!(count, 1);
        let blob = unsafe { &*buffer.as_ptr().cast::<XGameSaveBlob>() };
        assert_eq!(blob.info.size, 4);
        assert_eq!(
            unsafe { CStr::from_ptr(blob.info.name) }.to_str().unwrap(),
            "level.dat"
        );
        assert_eq!(unsafe { std::slice::from_raw_parts(blob.data, 4) }, &[9, 8, 7, 6]);

        let mut quota = 0i64;
        assert_eq!(
            unsafe { get_remaining_quota(ptr::null_mut(), provider, &mut quota) },
            S_OK
        );
        assert_eq!(quota, 1024 * 1024 - 4);

        unsafe { close_container(ptr::null_mut(), container) };
        unsafe { close_provider(ptr::null_mut(), provider) };
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn packed_blob_result_places_names_and_data_contiguously() {
        let blobs = vec![
            ("level.dat".to_string(), vec![1u8, 2, 3]),
            ("db/000.log".to_string(), vec![4u8, 5]),
        ];
        let full = packed_blob_size(&blobs);
        let mut buffer = vec![0u64; full.div_ceil(8)];
        assert_eq!(
            write_blob_result(buffer.as_mut_ptr().cast(), full, &blobs, None),
            S_OK
        );
        unsafe {
            let entries = buffer.as_ptr().cast::<XGameSaveBlob>();
            let first = &*entries;
            assert_eq!(first.info.size, 3);
            assert_eq!(
                CStr::from_ptr(first.info.name).to_str().unwrap(),
                "level.dat"
            );
            assert_eq!(std::slice::from_raw_parts(first.data, 3), &[1, 2, 3]);
            let second = &*entries.add(1);
            assert_eq!(second.info.size, 2);
            assert_eq!(
                CStr::from_ptr(second.info.name).to_str().unwrap(),
                "db/000.log"
            );
            assert_eq!(std::slice::from_raw_parts(second.data, 2), &[4, 5]);
        }
    }

    fn pfx_test_user() -> *mut c_void {
        let mut user = ptr::null_mut();
        assert_eq!(
            unsafe { crate::xuser::query_interface(&crate::abi::IID_IXUSER_BASE, &mut user) },
            S_OK
        );
        assert!(!user.is_null());
        user
    }

    fn empty_async_block() -> XAsyncBlock {
        XAsyncBlock {
            queue: ptr::null_mut(),
            context: ptr::null_mut(),
            callback: None,
            internal: [0; 4],
        }
    }

    #[test]
    fn pfx_initialize_config_validates_flags_and_creates_folder() {
        let user = pfx_test_user();
        let root = temp_root("pfx-config");
        fs::create_dir_all(&root).unwrap();
        let folder = CString::new(root.to_string_lossy().into_owned()).unwrap();
        let title = CString::new("896928775").unwrap();
        let request = PfxGameSaveConfigRequest {
            requesting_user: user,
            title_id: title.as_ptr(),
            api_url: ptr::null(),
            flags: PFX_INIT_FLAG_USE_FILE_LOCATION,
            entity_id: ptr::null(),
            entity_token: ptr::null(),
            file_location: folder.as_ptr(),
        };
        let mut out = ptr::null_mut();
        assert_eq!(
            unsafe {
                pfx_initialize_config(
                    &request as *const PfxGameSaveConfigRequest as *mut _,
                    &mut out,
                )
            },
            S_OK
        );
        assert!(!out.is_null());
        assert!(pfx_config(out).is_some());
        unsafe { pfx_free_config(out) };
        assert!(pfx_config(out).is_none());
        // Double free is a safe no-op.
        unsafe { pfx_free_config(out) };

        let mut invalid = PfxGameSaveConfigRequest {
            requesting_user: user,
            title_id: title.as_ptr(),
            api_url: ptr::null(),
            flags: 0x10,
            entity_id: ptr::null(),
            entity_token: ptr::null(),
            file_location: folder.as_ptr(),
        };
        let mut rejected = ptr::null_mut();
        assert_eq!(
            unsafe {
                pfx_initialize_config(
                    &invalid as *const PfxGameSaveConfigRequest as *mut _,
                    &mut rejected,
                )
            },
            E_INVALIDARG
        );
        assert!(rejected.is_null());
        invalid.flags = PFX_INIT_FLAG_USE_ENTITY_AUTH;
        assert_eq!(
            unsafe {
                pfx_initialize_config(
                    &invalid as *const PfxGameSaveConfigRequest as *mut _,
                    &mut rejected,
                )
            },
            E_INVALIDARG
        );
        assert_eq!(
            unsafe { pfx_initialize_config(ptr::null_mut(), &mut rejected) },
            E_POINTER
        );
        assert_eq!(
            unsafe {
                pfx_initialize_config(
                    &request as *const PfxGameSaveConfigRequest as *mut _,
                    ptr::null_mut(),
                )
            },
            E_POINTER
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn pfx_folder_quota_upload_and_ui_contracts() {
        let user = pfx_test_user();
        let root = temp_root("pfx-work");
        fs::create_dir_all(&root).unwrap();
        let folder = CString::new(root.to_string_lossy().into_owned()).unwrap();
        let title = CString::new("896928775").unwrap();
        let request = PfxGameSaveConfigRequest {
            requesting_user: user,
            title_id: title.as_ptr(),
            api_url: ptr::null(),
            flags: PFX_INIT_FLAG_USE_FILE_LOCATION,
            entity_id: ptr::null(),
            entity_token: ptr::null(),
            file_location: folder.as_ptr(),
        };
        let mut config = ptr::null_mut();
        assert_eq!(
            unsafe {
                pfx_initialize_config(
                    &request as *const PfxGameSaveConfigRequest as *mut _,
                    &mut config,
                )
            },
            S_OK
        );

        // GetFolderWithUi returns the configured folder through XAsync.
        let mut block = empty_async_block();
        assert_eq!(
            unsafe { pfx_files_get_folder_with_ui_async(config, &mut block) },
            S_OK
        );
        assert_eq!(
            unsafe { crate::xasync::task_queue::xasync_get_status(&mut block, 1) },
            S_OK
        );
        let mut size = 0usize;
        assert_eq!(
            unsafe { crate::xasync::get_result_size(&mut block, &mut size) },
            S_OK
        );
        let mut buffer = vec![0u8; size];
        assert_eq!(
            unsafe {
                pfx_files_get_folder_with_ui_result(
                    &mut block,
                    buffer.len(),
                    buffer.as_mut_ptr().cast(),
                )
            },
            S_OK
        );
        let returned = unsafe { CStr::from_ptr(buffer.as_ptr().cast()) };
        assert_eq!(Path::new(returned.to_str().unwrap()), root.as_path());

        fs::write(root.join("save.bin"), vec![7u8; 64]).unwrap();
        let mut quota = 0i64;
        assert_eq!(
            unsafe { pfx_files_get_remaining_quota(config, &mut quota) },
            S_OK
        );
        assert_eq!(quota, PFX_DEFAULT_QUOTA_BYTES - 64);

        let mut block = empty_async_block();
        assert_eq!(
            unsafe { pfx_files_upload_with_ui_async(config, PFX_UPLOAD_KEEP_ACTIVE, &mut block) },
            S_OK
        );
        assert_eq!(unsafe { pfx_files_upload_with_ui_result(&mut block) }, S_OK);
        assert_eq!(
            unsafe { pfx_files_upload_with_ui_async(config, 7, &mut block) },
            E_INVALIDARG
        );

        let description = CString::new("before the boss").unwrap();
        let mut block = empty_async_block();
        assert_eq!(
            unsafe {
                pfx_files_set_save_description_async(
                    config,
                    description.as_ptr(),
                    &mut block,
                )
            },
            S_OK
        );
        assert_eq!(
            unsafe { pfx_files_set_save_description_result(&mut block) },
            S_OK
        );
        assert_eq!(
            PFX_UI
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .description,
            "before the boss"
        );

        let mut sync_state = 0u32;
        let mut current = 0u64;
        let mut total = 0u64;
        assert_eq!(
            unsafe {
                pfx_progress_ui_get_progress(
                    user,
                    &mut sync_state,
                    &mut current,
                    &mut total,
                )
            },
            S_OK
        );
        assert_eq!(sync_state, PFX_SYNC_COMPLETE);
        assert_eq!(current, 64);
        assert_eq!(total, 64);
        assert_eq!(
            unsafe {
                pfx_progress_ui_get_progress(
                    ptr::null_mut(),
                    &mut sync_state,
                    &mut current,
                    &mut total,
                )
            },
            E_INVALIDARG
        );

        let mut callbacks = PfxGameSaveUiCallbacks::default();
        callbacks.progress_callback = 0x1234;
        assert_eq!(unsafe { pfx_set_ui_callbacks(&callbacks) }, S_OK);
        assert_eq!(
            PFX_UI
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .ui_callbacks
                .unwrap()
                .progress_callback,
            0x1234
        );
        assert_eq!(unsafe { pfx_set_ui_callbacks(ptr::null()) }, S_OK);
        assert!(
            PFX_UI
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .ui_callbacks
                .is_none()
        );
        assert_eq!(
            unsafe { pfx_set_active_device_changed_callback(0x55 as *mut c_void, 0x66 as *mut c_void) },
            S_OK
        );
        assert_eq!(
            PFX_UI
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .active_device_changed_callback,
            (0x55, 0x66)
        );

        assert_eq!(unsafe { pfx_set_progress_ui_response(user, 0) }, S_OK);
        assert_eq!(
            unsafe { pfx_set_progress_ui_response(user, 1) },
            E_INVALIDARG
        );
        assert_eq!(unsafe { pfx_set_sync_failed_ui_response(user, 2) }, S_OK);
        assert_eq!(
            unsafe { pfx_set_sync_failed_ui_response(user, 3) },
            E_INVALIDARG
        );
        assert_eq!(unsafe { pfx_set_out_of_storage_ui_response(user, 1) }, S_OK);
        assert_eq!(
            unsafe { pfx_set_out_of_storage_ui_response(user, 2) },
            E_INVALIDARG
        );
        assert_eq!(
            unsafe { pfx_set_conflict_ui_response(user, 2) },
            S_OK
        );
        assert_eq!(
            unsafe { pfx_set_active_device_contention_ui_response(user, 1) },
            S_OK
        );

        unsafe { pfx_free_config(config) };
        let mut stale_quota = 0i64;
        assert_eq!(
            unsafe { pfx_files_get_remaining_quota(config, &mut stale_quota) },
            E_INVALIDARG
        );
        let mut block = empty_async_block();
        assert_eq!(
            unsafe { pfx_files_upload_with_ui_async(ptr::null_mut(), 0, &mut block) },
            E_INVALIDARG
        );
        let _ = fs::remove_dir_all(&root);
    }
}
