// SPDX-License-Identifier: GPL-3.0-only
//! Thin async helpers shared by the Rust runtime classes.

use core::ffi::{c_char, c_void};

use crate::abi::{HResult, S_OK, XAsyncBlock, XAsyncOp, XAsyncProvider, XAsyncProviderData, E_POINTER, E_NOT_SUFFICIENT_BUFFER};
use crate::xasync::task_queue;

pub unsafe fn begin(
    async_block: *mut XAsyncBlock,
    context: *mut c_void,
    identity: *const c_void,
    identity_name: *const c_char,
    provider: XAsyncProvider,
) -> HResult {
    crate::xasync::task_queue::xasync_begin(async_block, context, identity, identity_name, provider)
}

pub unsafe fn schedule(async_block: *mut XAsyncBlock, delay_ms: u32) -> HResult {
    crate::xasync::task_queue::xasync_schedule(async_block, delay_ms)
}

pub unsafe fn complete(async_block: *mut XAsyncBlock, result: HResult, required_size: usize) {
    crate::xasync::task_queue::xasync_complete(async_block, result, required_size);
}

pub unsafe fn get_result_size(async_block: *mut XAsyncBlock, size: *mut usize) -> HResult {
    crate::xasync::task_queue::xasync_get_result_size(async_block, size)
}

pub unsafe fn get_result(
    async_block: *mut XAsyncBlock,
    identity: *const c_void,
    buffer_size: usize,
    buffer: *mut c_void,
    used: *mut usize,
) -> HResult {
    crate::xasync::task_queue::xasync_get_result(async_block, identity, buffer_size, buffer, used)
}

/// Placeholder async result used by runtime classes whose Linux/Rust
/// implementation completes synchronously with no extra payload. The
/// provider allocates a one-byte result so XAsyncGetResultSize and
/// XAsyncGetResult behave like the native runtime and release the block
/// exactly once.
static GENERIC_IDENTITY: u8 = 0x53;
const GENERIC_NAME: &[u8] = b"BMCBLGenericAsync\0";

unsafe extern "system" fn generic_provider(
    operation: XAsyncOp,
    provider_data: *const XAsyncProviderData,
) -> HResult {
    if provider_data.is_null() {
        return E_POINTER;
    }
    let provider_data = unsafe { &*provider_data };
    match operation {
        XAsyncOp::Begin => unsafe { schedule(provider_data.async_block, 0) },
        XAsyncOp::DoWork => {
            unsafe { complete(provider_data.async_block, S_OK, 1) };
            S_OK
        }
        XAsyncOp::GetResult => {
            if provider_data.buffer.is_null() || provider_data.buffer_size < 1 {
                return E_NOT_SUFFICIENT_BUFFER;
            }
            unsafe { provider_data.buffer.cast::<u8>().write(0) };
            S_OK
        }
        XAsyncOp::Cancel => S_OK,
        XAsyncOp::Cleanup => {
            if !provider_data.context.is_null() {
                unsafe { drop(Box::from_raw(provider_data.context.cast::<u8>())) };
            }
            S_OK
        }
    }
}

pub unsafe fn begin_generic(async_block: *mut XAsyncBlock) -> HResult {
    if async_block.is_null() {
        return E_POINTER;
    }
    let context = Box::into_raw(Box::new(0u8)).cast::<core::ffi::c_void>();
    let result = unsafe {
        begin(
            async_block,
            context,
            (&GENERIC_IDENTITY as *const u8).cast(),
            GENERIC_NAME.as_ptr().cast(),
            generic_provider,
        )
    };
    if result < 0 {
        unsafe { drop(Box::from_raw(context.cast::<u8>())) };
    }
    result
}

pub unsafe fn finish_generic(async_block: *mut XAsyncBlock) -> HResult {
    if async_block.is_null() {
        return E_POINTER;
    }
    let mut value = 0u8;
    let mut used = 0usize;
    unsafe {
        get_result(
            async_block,
            (&GENERIC_IDENTITY as *const u8).cast(),
            1,
            (&mut value as *mut u8).cast(),
            &mut used,
        )
    }
}
