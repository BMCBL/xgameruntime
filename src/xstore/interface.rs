// SPDX-License-Identifier: GPL-3.0-only
//! IXStoreImpl family: Microsoft Store context, catalog and license queries.

use core::ffi::{c_char, c_void};
use std::ffi::CStr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;

use crate::abi::{
    E_NOINTERFACE, E_NOT_SUFFICIENT_BUFFER, E_POINTER, Guid, HResult, IID_IUNKNOWN, S_OK,
    XAsyncBlock, XTaskQueueRegistrationToken,
};

const IID_IXSTORE_IMPL: Guid = Guid::new(
    0x0dd1_12ac,
    0x7c24,
    0x448c,
    [0xb9, 0x2b, 0x39, 0x60, 0xfb, 0x5b, 0xd3, 0x0c],
);
const IID_IXSTORE_IMPL2: Guid = Guid::new(
    0x60b0_9f4e,
    0x1b85,
    0x45b1,
    [0x82, 0x6c, 0x16, 0x91, 0x18, 0xe2, 0x30, 0xe1],
);
const IID_IXSTORE_IMPL3: Guid = Guid::new(
    0x2d42_fea5,
    0xe71d,
    0x4b76,
    [0x97, 0xcd, 0xc5, 0x0a, 0xfb, 0xb3, 0xae, 0x5d],
);
const IID_IXSTORE_IMPL4: Guid = Guid::new(
    0xde3d_bdd4,
    0x0b37,
    0x4bdb,
    [0xa1, 0x0e, 0xac, 0xf3, 0xa3, 0x54, 0xd0, 0x6a],
);
const IID_IXSTORE_IMPL5: Guid = Guid::new(
    0x5c48_dedf,
    0x0b67,
    0x4492,
    [0xa4, 0xb5, 0x68, 0x29, 0xb8, 0xe7, 0x96, 0xe1],
);
const IID_IXSTORE_IMPL6: Guid = Guid::new(
    0xb09d_803c,
    0x2414,
    0x4a05,
    [0x82, 0xc6, 0x66, 0xdf, 0xdc, 0x9e, 0x9a, 0x44],
);

static VTABLE: OnceLock<StoreVtable> = OnceLock::new();
static OBJECT: OnceLock<StoreObject> = OnceLock::new();
static TOKEN: AtomicU64 = AtomicU64::new(1);

#[repr(C)]
struct StoreVtable {
    slots: [usize; 84],
}

#[repr(C)]
struct StoreObject {
    vtable: *const StoreVtable,
}

#[repr(C)]
struct StoreContext {
    user: *mut c_void,
}

#[repr(C)]
struct ProductQueryHandle {
    _empty: u8,
}

#[repr(C)]
struct LicenseHandle {
    valid: u8,
}

unsafe impl Send for StoreObject {}
unsafe impl Sync for StoreObject {}

fn object() -> *mut c_void {
    let object = OBJECT.get_or_init(|| StoreObject {
        vtable: VTABLE.get_or_init(|| StoreVtable {
            slots: [
                object_query_interface as *const () as usize,
                add_ref as *const () as usize,
                release as *const () as usize,
                create_context as *const () as usize,
                close_context as *const () as usize,
                async_at_4 as *const () as usize,
                result_handle as *const () as usize,
                async_at_7 as *const () as usize,
                result_handle as *const () as usize,
                async_at_4 as *const () as usize,
                result_handle as *const () as usize,
                async_at_2 as *const () as usize,
                result_handle as *const () as usize,
                async_at_4 as *const () as usize,
                result_handle as *const () as usize,
                enumerate_products_query as *const () as usize,
                products_query_has_more_pages as *const () as usize,
                async_at_2 as *const () as usize,
                result_handle as *const () as usize,
                close_products_query as *const () as usize,
                async_at_3 as *const () as usize,
                result_license as *const () as usize,
                is_license_valid as *const () as usize,
                close_license as *const () as usize,
                async_at_3 as *const () as usize,
                result_zero_can_acquire as *const () as usize,
                async_at_3 as *const () as usize,
                result_zero_can_acquire as *const () as usize,
                license_game_query as *const () as usize,
                license_game_result as *const () as usize,
                async_at_2 as *const () as usize,
                result_zero_u32 as *const () as usize,
                result_addon_licenses as *const () as usize,
                async_at_3 as *const () as usize,
                result_consumable as *const () as usize,
                async_at_5 as *const () as usize,
                result_consumable as *const () as usize,
                async_at_4 as *const () as usize,
                result_size as *const () as usize,
                result_empty_string as *const () as usize,
                async_at_4 as *const () as usize,
                result_size as *const () as usize,
                result_empty_string as *const () as usize,
                license_token_query as *const () as usize,
                license_token_result_size as *const () as usize,
                license_token_result as *const () as usize,
                stub_notimpl as *const () as usize,
                stub_notimpl as *const () as usize,
                stub_notimpl as *const () as usize,
                async_at_5 as *const () as usize,
                result_ok as *const () as usize,
                async_at_2 as *const () as usize,
                result_rate_and_review as *const () as usize,
                async_at_6 as *const () as usize,
                result_ok as *const () as usize,
                async_at_2 as *const () as usize,
                result_zero_u32 as *const () as usize,
                result_ok as *const () as usize,
                async_at_4 as *const () as usize,
                result_ok as *const () as usize,
                async_at_4 as *const () as usize,
                result_ok as *const () as usize,
                async_at_4 as *const () as usize,
                result_zero_u32 as *const () as usize,
                result_ok as *const () as usize,
                query_package_identifier as *const () as usize,
                register_callback as *const () as usize,
                unregister_callback as *const () as usize,
                register_callback as *const () as usize,
                unregister_callback as *const () as usize,
                is_availability_purchasable as *const () as usize,
                async_at_3 as *const () as usize,
                result_license as *const () as usize,
                async_at_4 as *const () as usize,
                result_ok as *const () as usize,
                async_at_3 as *const () as usize,
                result_ok as *const () as usize,
                async_at_5 as *const () as usize,
                result_handle as *const () as usize,
                async_at_4 as *const () as usize,
                result_zero_u32 as *const () as usize,
                result_ok as *const () as usize,
                async_at_5 as *const () as usize,
                result_ok as *const () as usize,
            ],
        }),
    });
    (object as *const StoreObject).cast_mut().cast()
}

pub unsafe fn query_interface(iid: *const Guid, out: *mut *mut c_void) -> HResult {
    if iid.is_null() || out.is_null() {
        return E_POINTER;
    }
    let iid = unsafe { &*iid };
    if *iid == IID_IUNKNOWN
        || *iid == IID_IXSTORE_IMPL
        || *iid == IID_IXSTORE_IMPL2
        || *iid == IID_IXSTORE_IMPL3
        || *iid == IID_IXSTORE_IMPL4
        || *iid == IID_IXSTORE_IMPL5
        || *iid == IID_IXSTORE_IMPL6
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
    unsafe { crate::xstore::interface::query_interface(iid, out) }
}

unsafe extern "system" fn add_ref(_this: *mut c_void) -> u32 {
    2
}

unsafe extern "system" fn release(_this: *mut c_void) -> u32 {
    1
}

unsafe extern "system" fn stub_notimpl() -> HResult {
    0x8000_4001_u32 as i32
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

unsafe extern "system" fn create_context(
    _this: *mut c_void,
    user: *mut c_void,
    out: *mut *mut c_void,
) -> HResult {
    if out.is_null() {
        return E_POINTER;
    }
    let context = Box::into_raw(Box::new(StoreContext { user }));
    unsafe { out.write(context.cast()) };
    S_OK
}

unsafe extern "system" fn close_context(_this: *mut c_void, context: *mut c_void) {
    if !context.is_null() {
        unsafe { drop(Box::from_raw(context.cast::<StoreContext>())) };
    }
}

unsafe extern "system" fn async_at_2(
    _this: *mut c_void,
    _a1: usize,
    async_block: *mut XAsyncBlock,
) -> HResult {
    unsafe { crate::xasync::begin_generic(async_block) }
}

unsafe extern "system" fn async_at_3(
    _this: *mut c_void,
    _a1: usize,
    _a2: usize,
    async_block: *mut XAsyncBlock,
) -> HResult {
    unsafe { crate::xasync::begin_generic(async_block) }
}

unsafe extern "system" fn async_at_4(
    _this: *mut c_void,
    _a1: usize,
    _a2: usize,
    _a3: usize,
    async_block: *mut XAsyncBlock,
) -> HResult {
    unsafe { crate::xasync::begin_generic(async_block) }
}

unsafe extern "system" fn async_at_5(
    _this: *mut c_void,
    _a1: usize,
    _a2: usize,
    _a3: usize,
    _a4: usize,
    async_block: *mut XAsyncBlock,
) -> HResult {
    unsafe { crate::xasync::begin_generic(async_block) }
}

unsafe extern "system" fn async_at_6(
    _this: *mut c_void,
    _a1: usize,
    _a2: usize,
    _a3: usize,
    _a4: usize,
    _a5: usize,
    async_block: *mut XAsyncBlock,
) -> HResult {
    unsafe { crate::xasync::begin_generic(async_block) }
}

unsafe extern "system" fn async_at_7(
    _this: *mut c_void,
    _a1: usize,
    _a2: usize,
    _a3: usize,
    _a4: usize,
    _a5: usize,
    _a6: usize,
    async_block: *mut XAsyncBlock,
) -> HResult {
    unsafe { crate::xasync::begin_generic(async_block) }
}

unsafe extern "system" fn result_handle(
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
    let handle = Box::into_raw(Box::new(ProductQueryHandle { _empty: 0 }));
    unsafe { out.write(handle.cast()) };
    S_OK
}

unsafe extern "system" fn result_license(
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
    let handle = Box::into_raw(Box::new(LicenseHandle { valid: 1 }));
    unsafe { out.write(handle.cast()) };
    S_OK
}

unsafe extern "system" fn result_ok(_this: *mut c_void, async_block: *mut XAsyncBlock) -> HResult {
    unsafe { crate::xasync::finish_generic(async_block) }
}

unsafe extern "system" fn result_zero_u32(
    _this: *mut c_void,
    async_block: *mut XAsyncBlock,
    out: *mut u32,
) -> HResult {
    if out.is_null() {
        return E_POINTER;
    }
    let status = unsafe { crate::xasync::finish_generic(async_block) };
    if status < 0 {
        return status;
    }
    unsafe { out.write(0) };
    S_OK
}

unsafe extern "system" fn result_zero_can_acquire(
    _this: *mut c_void,
    async_block: *mut XAsyncBlock,
    out: *mut c_void,
) -> HResult {
    if out.is_null() {
        return E_POINTER;
    }
    let status = unsafe { crate::xasync::finish_generic(async_block) };
    if status < 0 {
        return status;
    }
    unsafe { core::ptr::write_bytes(out.cast::<u8>(), 0, 12) };
    S_OK
}

unsafe extern "system" fn result_rate_and_review(
    _this: *mut c_void,
    async_block: *mut XAsyncBlock,
    out: *mut c_void,
) -> HResult {
    if out.is_null() {
        return E_POINTER;
    }
    let status = unsafe { crate::xasync::finish_generic(async_block) };
    if status < 0 {
        return status;
    }
    unsafe { out.cast::<u8>().write(0) };
    S_OK
}

unsafe extern "system" fn result_consumable(
    _this: *mut c_void,
    async_block: *mut XAsyncBlock,
    out: *mut c_void,
) -> HResult {
    if out.is_null() {
        return E_POINTER;
    }
    let status = unsafe { crate::xasync::finish_generic(async_block) };
    if status < 0 {
        return status;
    }
    unsafe { out.cast::<u32>().write(0) };
    S_OK
}

unsafe extern "system" fn result_addon_licenses(
    _this: *mut c_void,
    async_block: *mut XAsyncBlock,
) -> HResult {
    unsafe { crate::xasync::finish_generic(async_block) }
}

unsafe extern "system" fn result_size(
    _this: *mut c_void,
    async_block: *mut XAsyncBlock,
    size: *mut usize,
) -> HResult {
    unsafe { crate::xasync::get_result_size(async_block, size) }
}

unsafe extern "system" fn result_empty_string(
    _this: *mut c_void,
    async_block: *mut XAsyncBlock,
    size: usize,
    result: *mut c_char,
) -> HResult {
    let status = unsafe { crate::xasync::finish_generic(async_block) };
    if status < 0 {
        return status;
    }
    if result.is_null() || size == 0 {
        return E_NOT_SUFFICIENT_BUFFER;
    }
    unsafe { result.write(0) };
    S_OK
}

unsafe extern "system" fn enumerate_products_query(
    _this: *mut c_void,
    _handle: *mut c_void,
    _context: *mut c_void,
    _callback: *const c_void,
) -> HResult {
    S_OK
}

unsafe extern "system" fn products_query_has_more_pages(
    _this: *mut c_void,
    _handle: *mut c_void,
) -> u8 {
    0
}

unsafe extern "system" fn close_products_query(_this: *mut c_void, handle: *mut c_void) {
    if !handle.is_null() {
        unsafe { drop(Box::from_raw(handle.cast::<ProductQueryHandle>())) };
    }
}

unsafe extern "system" fn is_license_valid(_this: *mut c_void, handle: *mut c_void) -> u8 {
    u8::from(!handle.is_null())
}

unsafe extern "system" fn close_license(_this: *mut c_void, handle: *mut c_void) {
    if !handle.is_null() {
        unsafe { drop(Box::from_raw(handle.cast::<LicenseHandle>())) };
    }
}

unsafe extern "system" fn query_package_identifier(
    _this: *mut c_void,
    store_id: *const c_char,
    size: usize,
    buffer: *mut c_char,
) -> HResult {
    if buffer.is_null() || size == 0 {
        return E_POINTER;
    }
    let bytes = if store_id.is_null() {
        &b""[..]
    } else {
        unsafe { CStr::from_ptr(store_id) }.to_bytes()
    };
    if bytes.len() + 1 > size {
        return E_NOT_SUFFICIENT_BUFFER;
    }
    unsafe {
        core::ptr::copy_nonoverlapping(bytes.as_ptr(), buffer.cast::<u8>(), bytes.len());
        buffer.cast::<u8>().add(bytes.len()).write(0);
    }
    S_OK
}

unsafe extern "system" fn register_callback(
    _this: *mut c_void,
    _a: *mut c_void,
    _b: *mut c_void,
    _c: *mut c_void,
    _d: *mut c_void,
    token: *mut XTaskQueueRegistrationToken,
) -> HResult {
    register_token(token)
}

unsafe extern "system" fn unregister_callback(
    _this: *mut c_void,
    _token: XTaskQueueRegistrationToken,
    _wait: u8,
) -> u8 {
    1
}

unsafe extern "system" fn is_availability_purchasable(
    _this: *mut c_void,
    _availability: *const c_void,
) -> u8 {
    0
}

// ---------------------------------------------------------------------------
// Real title licensing (slots 28-29 and 43-45)
//
// Both queries forward to the launcher through the loader's in-process
// forwarder; answers are Microsoft's own (the game-license document and the
// signed license token), so nothing is fabricated here. See xstore_license.rs.
// ---------------------------------------------------------------------------

/// Slot 28: `XStoreQueryGameLicenseAsync(context, asyncBlock)`.
unsafe extern "system" fn license_game_query(
    _this: *mut c_void,
    _context: *mut c_void,
    async_block: *mut XAsyncBlock,
) -> HResult {
    unsafe { crate::xstore::license::begin_game_license_query(async_block) }
}

/// Slot 29: `XStoreQueryGameLicenseResult(asyncBlock, buffer)`. The buffer
/// receives the launcher's license document (JSON) and its size including the
/// terminator; a too-small caller buffer yields E_NOT_SUFFICIENT_BUFFER.
unsafe extern "system" fn license_game_result(
    _this: *mut c_void,
    async_block: *mut XAsyncBlock,
    size: usize,
    buffer: *mut c_void,
) -> HResult {
    unsafe { crate::xstore::license::game_license_result(async_block, size, buffer) }
}

/// Slot 43: `XStoreQueryLicenseTokenAsync(context, products, count, string,
/// asyncBlock)`. Product IDs and the title's custom developer string are
/// forwarded verbatim; the answer is Microsoft's signed license token.
unsafe extern "system" fn license_token_query(
    _this: *mut c_void,
    _context: *mut c_void,
    products: *const *const c_char,
    product_count: usize,
    custom_developer_string: *const c_char,
    async_block: *mut XAsyncBlock,
) -> HResult {
    unsafe {
        crate::xstore::license::begin_license_token_query(
            async_block,
            products,
            product_count,
            custom_developer_string,
        )
    }
}

/// Slot 44: `XStoreQueryLicenseTokenResultSize(asyncBlock, size)`.
unsafe extern "system" fn license_token_result_size(
    _this: *mut c_void,
    async_block: *mut XAsyncBlock,
    size: *mut usize,
) -> HResult {
    unsafe { crate::xstore::license::result_size(async_block, size) }
}

/// Slot 45: `XStoreQueryLicenseTokenResult(asyncBlock, size, buffer)`.
unsafe extern "system" fn license_token_result(
    _this: *mut c_void,
    async_block: *mut XAsyncBlock,
    size: usize,
    buffer: *mut c_char,
) -> HResult {
    unsafe { crate::xstore::license::result(async_block, size, buffer) }
}
