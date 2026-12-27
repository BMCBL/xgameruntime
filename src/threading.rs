// SPDX-License-Identifier: GPL-3.0-only
//! Rust implementation of IXThreading: XAsync, XTaskQueue and thread APIs.
//!
//! The layout is compatible with the GDK xgameruntime COM vtable, while the
//! implementation is independent and keeps provider ownership explicit so
//! asynchronous game work (including BLoader's XUser bridge) never frees
//! caller context before result retrieval.

use core::ffi::{c_char, c_void};
use std::cell::Cell;
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};


use crate::abi::{
    E_ABORT, E_FAIL, E_INVALIDARG, E_NOT_SUFFICIENT_BUFFER, E_NOTIMPL, E_PENDING, E_POINTER,
    E_UNEXPECTED, Guid, HResult, IID_IAGILE_OBJECT, IID_IINSPECTABLE, E_NOINTERFACE, IID_IUNKNOWN,
    IID_IXTHREADING_IMPL, S_OK, XAsyncBlock, XAsyncOp, XAsyncProvider, XAsyncProviderData,
    XAsyncWork, XTaskQueueCallback, XTaskQueueMonitorCallback, XTaskQueueRegistrationToken,
    XTaskQueueTerminatedCallback, XTASKQUEUE_DISPATCH_MODE_IMMEDIATE,
    XTASKQUEUE_DISPATCH_MODE_MANUAL, XTASKQUEUE_DISPATCH_MODE_SERIALIZED_THREAD_POOL,
    XTASKQUEUE_DISPATCH_MODE_THREAD_POOL, XTASKQUEUE_PORT_COMPLETION, XTASKQUEUE_PORT_WORK,
    XThreadingVtable,
};

// Keep the type exported from abi for runtime dispatcher construction.
const _: () = assert!(core::mem::size_of::<XThreadingVtable>() == 31 * 8);

const INTERNAL_STATE_ID: usize = 0;
const INTERNAL_STATUS: usize = 1;
const INTERNAL_SIGNATURE: usize = 2;
const SIGNATURE_ACTIVE: usize = 0x4153_5942;
const SIGNATURE_RESULT: usize = 0x4153_5242;
/// The block was cleaned up after a zero-size completion (no result to fetch)
/// and can be used for a new asynchronous operation right away.
const SIGNATURE_COMPLETED: usize = 0x4153_434C;

const HANDLE_MAGIC: u32 = 0x5451_4F42; // "TQOB"
const HANDLE_KIND_QUEUE: u32 = 0;
const HANDLE_KIND_PORT_WORK: u32 = 1;
const HANDLE_KIND_PORT_COMPLETION: u32 = 2;

static NEXT_ASYNC_ID: AtomicU64 = AtomicU64::new(1);
static ASYNC_STATES: OnceLock<Mutex<HashMap<u64, Arc<AsyncState>>>> = OnceLock::new();
thread_local! {
    static TIME_SENSITIVE: Cell<u8> = const { Cell::new(0) };
}

fn async_states() -> &'static Mutex<HashMap<u64, Arc<AsyncState>>> {
    ASYNC_STATES.get_or_init(|| Mutex::new(HashMap::new()))
}

fn next_async_id() -> u64 {
    loop {
        let id = NEXT_ASYNC_ID.fetch_add(1, Ordering::Relaxed);
        if id != 0 {
            return id;
        }
    }
}

struct AsyncInner {
    user_block: usize,
    provider: XAsyncProvider,
    context: usize,
    identity: usize,
    _identity_name: usize,
    status: HResult,
    required_size: usize,
    queue: Arc<TaskQueue>,
    work_scheduled: bool,
    canceled: bool,
    wait_satisfied: bool,
    result_retrieved: bool,
    provider_cleanup: CleanupLocation,
    valid: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CleanupLocation {
    Destructor,
    AfterComplete,
    InCancel,
    CleanedUp,
}

struct AsyncState {
    id: u64,
    inner: Mutex<AsyncInner>,
    wait: Condvar,
    provider_block: Box<core::cell::UnsafeCell<XAsyncBlock>>,
}

unsafe impl Send for AsyncState {}
unsafe impl Sync for AsyncState {}

impl AsyncState {
    fn provider_block_pointer(&self) -> *mut XAsyncBlock {
        self.provider_block.get()
    }
}

fn block_internal(block: *mut XAsyncBlock) -> Option<&'static mut [usize; 4]> {
    if block.is_null() {
        return None;
    }
    // SAFETY: COM callers pass a live XAsyncBlock for the duration of the call.
    Some(unsafe { &mut (*block).internal })
}

fn read_state_id(block: *mut XAsyncBlock) -> u64 {
    block_internal(block)
        .map(|internal| internal[INTERNAL_STATE_ID] as u64)
        .unwrap_or(0)
}

fn read_status(block: *mut XAsyncBlock) -> HResult {
    block_internal(block)
        .filter(|internal| {
            matches!(
                internal[INTERNAL_SIGNATURE],
                SIGNATURE_ACTIVE | SIGNATURE_RESULT | SIGNATURE_COMPLETED
            )
        })
        .map(|internal| internal[INTERNAL_STATUS] as u32 as i32)
        .unwrap_or(E_INVALIDARG)
}

fn read_signature(block: *mut XAsyncBlock) -> usize {
    block_internal(block)
        .map(|internal| internal[INTERNAL_SIGNATURE])
        .unwrap_or(0)
}

fn write_status(block: *mut XAsyncBlock, status: HResult) {
    if let Some(internal) = block_internal(block)
        && internal[INTERNAL_SIGNATURE] == SIGNATURE_ACTIVE
    {
        internal[INTERNAL_STATUS] = status as u32 as usize;
    }
}

fn write_signature(block: *mut XAsyncBlock, signature: usize) {
    if let Some(internal) = block_internal(block) {
        internal[INTERNAL_SIGNATURE] = signature;
    }
}

unsafe fn provider_data_for(
    state: &AsyncState,
    inner: &AsyncInner,
    buffer_size: usize,
    buffer: *mut c_void,
) -> XAsyncProviderData {
    XAsyncProviderData {
        async_block: state.provider_block_pointer(),
        buffer_size,
        buffer,
        context: inner.context as *mut c_void,
    }
}

fn state_for_block(block: *mut XAsyncBlock) -> Option<Arc<AsyncState>> {
    let id = read_state_id(block);
    if id == 0 {
        return None;
    }
    async_states()
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .get(&id)
        .cloned()
}

fn remove_state(id: u64) -> Option<Arc<AsyncState>> {
    async_states()
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .remove(&id)
}

// Cleanup is called with data captured without holding the lock.
fn provider_cleanup_if_needed(state: &Arc<AsyncState>) {
    let (data, provider) = {
        let mut inner = state.inner.lock().unwrap_or_else(|error| error.into_inner());
        if inner.provider_cleanup == CleanupLocation::CleanedUp || !inner.valid {
            return;
        }
        inner.provider_cleanup = CleanupLocation::CleanedUp;
        let data = unsafe { provider_data_for(state, &inner, 0, ptr::null_mut()) };
        (data, inner.provider)
    };
    unsafe {
        (provider)(XAsyncOp::Cleanup, &data);
    }
}

fn complete_status(block: *mut XAsyncBlock, result: HResult, required_size: usize) {
    if result == E_PENDING {
        return;
    }
    let Some(state) = state_for_block(block) else {
        // The state may have been cleaned up after a zero-size completion.
        // Never overwrite an existing terminal status with a late error.
        return;
    };
    let (callback, user_block, cleanup_after_completion) = {
        let mut inner = state.inner.lock().unwrap_or_else(|error| error.into_inner());
        if inner.status != E_PENDING {
            return;
        }
        inner.status = result;
        inner.required_size = if result >= 0 { required_size } else { 0 };
        let cleanup_after_completion = inner.required_size == 0;
        if cleanup_after_completion {
            inner.provider_cleanup = CleanupLocation::AfterComplete;
        }
        write_status(inner.user_block as *mut XAsyncBlock, result);
        write_status(state.provider_block_pointer(), result);
        // XAsyncGetStatus(wait=TRUE) waits for the asynchronous work to reach
        // a terminal status, not for the completion callback to be dispatched
        // or finish running. Satisfy waiters here so a callback blocked on the
        // waiting thread (or a manual dispatch queue) cannot deadlock it.
        inner.wait_satisfied = true;
        state.wait.notify_all();
        let callback = unsafe { (*state.provider_block_pointer()).callback };
        (callback, inner.user_block, cleanup_after_completion)
    };
    if cleanup_after_completion {
        // Detach the completed state before dispatching the callback so the
        // title may reuse the same XAsyncBlock for a new operation from inside
        // the callback. A later XAsyncGetResult still sees the terminal status
        // through the block itself.
        remove_state(state.id);
        provider_cleanup_if_needed(&state);
        write_signature(user_block as *mut XAsyncBlock, SIGNATURE_COMPLETED);
        write_signature(state.provider_block_pointer(), SIGNATURE_COMPLETED);
    }
    if let Some(callback) = callback {
        let queue = state
            .inner
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .queue
            .clone();
        let callback_ctx = Arc::into_raw(state.clone()) as *mut c_void;
        let submit = submit_callback_internal(
            &queue,
            XTASKQUEUE_PORT_COMPLETION,
            callback_ctx,
            completion_callback,
        );
        if submit < 0 {
            // Reclaim the reference if the queue refused the callback.
            unsafe {
                let _ = Arc::from_raw(callback_ctx as *const AsyncState);
            }
            unsafe { callback(user_block as *mut XAsyncBlock) };
            if let Ok(mut inner) = state.inner.lock() {
                inner.wait_satisfied = true;
                state.wait.notify_all();
            }
        }
    }
}

unsafe extern "system" fn completion_callback(context: *mut c_void, _canceled: u8) {
    // SAFETY: the completion submission owns one Arc reference.
    let state = unsafe { Arc::from_raw(context as *const AsyncState) };
    let user_block = {
        let inner = state.inner.lock().unwrap_or_else(|error| error.into_inner());
        inner.user_block as *mut XAsyncBlock
    };
    let callback = unsafe { (*state.provider_block_pointer()).callback };
    if let Some(callback) = callback {
        unsafe { callback(user_block) };
    }
    if let Ok(mut inner) = state.inner.lock() {
        inner.wait_satisfied = true;
        state.wait.notify_all();
    }
}

unsafe extern "system" fn worker_callback(context: *mut c_void, canceled: u8) {
    // SAFETY: the work submission owns one Arc reference.
    let state = unsafe { Arc::from_raw(context as *const AsyncState) };
    let (provider, data, is_canceled, pending) = {
        let mut inner = state.inner.lock().unwrap_or_else(|error| error.into_inner());
        inner.work_scheduled = false;
        if !inner.valid {
            return;
        }
        let pending = inner.status == E_PENDING;
        let is_canceled = canceled != 0 || inner.canceled;
        let data = unsafe { provider_data_for(&state, &inner, 0, ptr::null_mut()) };
        (inner.provider, data, is_canceled, pending)
    };
    if is_canceled {
        let provider_data = {
            let inner = state.inner.lock().unwrap_or_else(|error| error.into_inner());
            unsafe { provider_data_for(&state, &inner, 0, ptr::null_mut()) }
        };
        unsafe {
            (provider)(XAsyncOp::Cancel, &provider_data);
        }
        if pending {
            let user_block = state
                .inner
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .user_block as *mut XAsyncBlock;
            complete_status(user_block, E_ABORT, 0);
        }
        return;
    }
    let result = unsafe { (provider)(XAsyncOp::DoWork, &data) };
    if result != E_PENDING {
        let result = if result >= 0 { E_UNEXPECTED } else { result };
        let user_block = state
            .inner
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .user_block as *mut XAsyncBlock;
        complete_status(user_block, result, 0);
    }
}

pub fn xasync_get_status(async_block: *mut XAsyncBlock, wait: u8) -> HResult {
    if async_block.is_null() {
        return E_POINTER;
    }
    let state = state_for_block(async_block);
    let mut status = read_status(async_block);
    if status == E_INVALIDARG {
        // After a result has been retrieved or a zero-size state was cleaned
        // up, the block still carries the terminal status.
        if let Some(internal) = block_internal(async_block)
            && internal[INTERNAL_SIGNATURE] == SIGNATURE_RESULT
        {
            status = internal[INTERNAL_STATUS] as u32 as i32;
        }
    }
    if wait == 0 {
        return status;
    }
    let Some(state) = state else {
        return if status == E_PENDING { E_INVALIDARG } else { status };
    };
    let mut inner = state.inner.lock().unwrap_or_else(|error| error.into_inner());
    while !inner.wait_satisfied && inner.status == E_PENDING {
        inner = state
            .wait
            .wait(inner)
            .unwrap_or_else(|error| error.into_inner());
    }
    inner.status
}

pub fn xasync_get_result_size(async_block: *mut XAsyncBlock, size: *mut usize) -> HResult {
    if async_block.is_null() || size.is_null() {
        return E_POINTER;
    }
    let status = read_status(async_block);
    let required = state_for_block(async_block)
        .and_then(|state| {
            let inner = state.inner.lock().unwrap_or_else(|error| error.into_inner());
            (inner.status != E_PENDING).then_some(inner.required_size)
        })
        .unwrap_or(0);
    unsafe { size.write(required) };
    status
}

pub fn xasync_cancel(async_block: *mut XAsyncBlock) {
    if async_block.is_null() {
        return;
    }
    let Some(state) = state_for_block(async_block) else {
        return;
    };
    let (provider, data) = {
        let mut inner = state.inner.lock().unwrap_or_else(|error| error.into_inner());
        if inner.status != E_PENDING || inner.provider_cleanup == CleanupLocation::InCancel {
            return;
        }
        inner.canceled = true;
        inner.provider_cleanup = CleanupLocation::InCancel;
        let data = unsafe { provider_data_for(&state, &inner, 0, ptr::null_mut()) };
        (inner.provider, data)
    };
    unsafe {
        (provider)(XAsyncOp::Cancel, &data);
    }
    let mut inner = state.inner.lock().unwrap_or_else(|error| error.into_inner());
    if inner.provider_cleanup == CleanupLocation::InCancel {
        inner.provider_cleanup = CleanupLocation::Destructor;
    }
    if inner.canceled && inner.status == E_PENDING && !inner.work_scheduled {
        // No scheduled worker will complete the cancellation; complete it
        // here so waiters are released.
        let user_block = inner.user_block as *mut XAsyncBlock;
        drop(inner);
        complete_status(user_block, E_ABORT, 0);
    }
}

pub fn xasync_schedule(async_block: *mut XAsyncBlock, delay_ms: u32) -> HResult {
    if async_block.is_null() {
        return E_POINTER;
    }
    let existing = read_status(async_block);
    if existing < 0 && existing != E_PENDING {
        return existing;
    }
    let Some(state) = state_for_block(async_block) else {
        return E_INVALIDARG;
    };
    let queue = {
        let mut inner = state.inner.lock().unwrap_or_else(|error| error.into_inner());
        if inner.status != E_PENDING {
            return if inner.status < 0 { inner.status } else { S_OK };
        }
        if inner.work_scheduled {
            return E_UNEXPECTED;
        }
        inner.work_scheduled = true;
        inner.queue.clone()
    };
    let raw = Arc::into_raw(state) as *mut c_void;
    let result = if delay_ms == 0 {
        submit_callback_internal(&queue, XTASKQUEUE_PORT_WORK, raw, worker_callback)
    } else {
        submit_delayed_callback_internal(
            &queue,
            XTASKQUEUE_PORT_WORK,
            delay_ms,
            raw,
            worker_callback,
        )
    };
    if result < 0 {
        // SAFETY: the submission failed before taking ownership.
        unsafe {
            let state = Arc::from_raw(raw as *const AsyncState);
            let mut inner = state.inner.lock().unwrap_or_else(|error| error.into_inner());
            inner.work_scheduled = false;
        }
    }
    result
}

pub fn xasync_begin(
    async_block: *mut XAsyncBlock,
    context: *mut c_void,
    identity: *const c_void,
    identity_name: *const c_char,
    provider: XAsyncProvider,
) -> HResult {
    if async_block.is_null() || provider as usize == 0 {
        return E_POINTER;
    }
    let internal = match block_internal(async_block) {
        Some(internal) => internal,
        None => return E_INVALIDARG,
    };
    if internal[INTERNAL_SIGNATURE] == SIGNATURE_ACTIVE {
        return E_INVALIDARG;
    }
    internal.fill(0);
    let id = next_async_id();
    let (queue, queue_handle) = match queue_from_block_or_default(async_block) {
        Ok(queue) => queue,
        Err(error) => return error,
    };
    let provider_block = XAsyncBlock {
        queue: queue_handle,
        context: context as *mut c_void,
        callback: unsafe { (*async_block).callback },
        internal: [id as usize, E_PENDING as u32 as usize, SIGNATURE_ACTIVE, 0],
    };
    let state = Arc::new(AsyncState {
        id,
        inner: Mutex::new(AsyncInner {
            user_block: async_block as usize,
            provider,
            context: context as usize,
            identity: identity as usize,
            _identity_name: identity_name as usize,
            status: E_PENDING,
            required_size: 0,
            queue,
            work_scheduled: false,
            canceled: false,
            wait_satisfied: false,
            result_retrieved: false,
            provider_cleanup: CleanupLocation::Destructor,
            valid: true,
        }),
        wait: Condvar::new(),
        provider_block: Box::new(core::cell::UnsafeCell::new(provider_block)),
    });

    internal[INTERNAL_STATE_ID] = id as usize;
    internal[INTERNAL_STATUS] = E_PENDING as u32 as usize;
    internal[INTERNAL_SIGNATURE] = SIGNATURE_ACTIVE;
    async_states()
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .insert(id, state.clone());

    let data = {
        let inner = state.inner.lock().unwrap_or_else(|error| error.into_inner());
        unsafe { provider_data_for(&state, &inner, 0, ptr::null_mut()) }
    };
    let result = unsafe { (provider)(XAsyncOp::Begin, &data) };
    if result < 0 {
        complete_status(async_block, result, 0);
    }
    S_OK
}

unsafe extern "system" fn run_provider(
    operation: XAsyncOp,
    data: *const XAsyncProviderData,
) -> HResult {
    if data.is_null() {
        return E_POINTER;
    }
    let data = unsafe { &*data };
    match operation {
        XAsyncOp::Begin => xasync_schedule(data.async_block, 0),
        XAsyncOp::DoWork => {
            let work: XAsyncWork = unsafe { core::mem::transmute(data.context) };
            let result = unsafe { work(data.async_block) };
            complete_status(data.async_block, result, 0);
            result
        }
        XAsyncOp::Cancel | XAsyncOp::Cleanup | XAsyncOp::GetResult => S_OK,
    }
}

static RUN_IDENTITY: u8 = 0x52;
const RUN_IDENTITY_NAME: &[u8] = b"XAsyncRun\0";

pub fn xasync_run(async_block: *mut XAsyncBlock, work: XAsyncWork) -> HResult {
    if async_block.is_null() || work as usize == 0 {
        return E_POINTER;
    }
    xasync_begin(
        async_block,
        work as *mut c_void,
        (&RUN_IDENTITY as *const u8).cast(),
        RUN_IDENTITY_NAME.as_ptr().cast(),
        run_provider,
    )
}

pub fn xasync_complete(async_block: *mut XAsyncBlock, result: HResult, required_size: usize) {
    if async_block.is_null() {
        return;
    }
    complete_status(async_block, result, required_size);
}

pub fn xasync_get_result(
    async_block: *mut XAsyncBlock,
    identity: *const c_void,
    buffer_size: usize,
    buffer: *mut c_void,
    buffer_used: *mut usize,
) -> HResult {
    if async_block.is_null() {
        return E_POINTER;
    }
    let status = read_status(async_block);
    if status == E_PENDING {
        return E_PENDING;
    }
    if status < 0 {
        if let Some(state) = state_for_block(async_block) {
            remove_state(state.id);
            provider_cleanup_if_needed(&state);
            write_signature(async_block, SIGNATURE_RESULT);
            write_signature(state.provider_block_pointer(), SIGNATURE_RESULT);
        }
        return status;
    }
    if read_signature(async_block) == SIGNATURE_RESULT {
        return 0x8000_000Eu32 as i32; // E_ILLEGAL_METHOD_CALL
    }
    let Some(state) = state_for_block(async_block) else {
        if !buffer_used.is_null() {
            unsafe { buffer_used.write(0) };
        }
        return status;
    };
    let (required_size, provider, data) = {
        let mut inner = state.inner.lock().unwrap_or_else(|error| error.into_inner());
        if inner.result_retrieved {
            return 0x8000_000Eu32 as i32;
        }
        if identity as usize != inner.identity {
            drop(inner);
            let _ = cleanup_after_result(&state, async_block);
            return E_INVALIDARG;
        }
        if inner.required_size == 0 {
            drop(inner);
            let _ = cleanup_after_result(&state, async_block);
            return E_NOTIMPL;
        }
        if buffer.is_null() {
            drop(inner);
            let _ = cleanup_after_result(&state, async_block);
            return E_INVALIDARG;
        }
        if buffer_size < inner.required_size {
            drop(inner);
            let _ = cleanup_after_result(&state, async_block);
            return E_NOT_SUFFICIENT_BUFFER;
        }
        inner.result_retrieved = true;
        let required_size = inner.required_size;
        let data = unsafe { provider_data_for(&state, &inner, buffer_size, buffer) };
        (required_size, inner.provider, data)
    };
    if !buffer_used.is_null() {
        unsafe { buffer_used.write(required_size) };
    }
    let result = unsafe { (provider)(XAsyncOp::GetResult, &data) };
    let _ = cleanup_after_result(&state, async_block);
    result
}

fn cleanup_after_result(state: &Arc<AsyncState>, user_block: *mut XAsyncBlock) -> HResult {
    remove_state(state.id);
    write_signature(user_block, SIGNATURE_RESULT);
    write_signature(state.provider_block_pointer(), SIGNATURE_RESULT);
    provider_cleanup_if_needed(state);
    S_OK
}

// ---------------------------------------------------------------------------
// XTaskQueue
// ---------------------------------------------------------------------------

/// Per-queue lifecycle context. Termination is isolated per context even when
/// a composite queue shares a port with the queue it was created from.
struct QueueContext {
    closing: AtomicBool,
    terminated: AtomicBool,
    /// Accepted callbacks not finished yet: queued, delayed, waiting or running.
    outstanding: AtomicUsize,
    /// Callbacks of this context currently running.
    active: AtomicUsize,
    drained: (Mutex<()>, Condvar),
}

impl QueueContext {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            closing: AtomicBool::new(false),
            terminated: AtomicBool::new(false),
            outstanding: AtomicUsize::new(0),
            active: AtomicUsize::new(0),
            drained: (Mutex::new(()), Condvar::new()),
        })
    }

    fn is_closing(&self) -> bool {
        self.closing.load(Ordering::Acquire)
    }

    fn is_terminated(&self) -> bool {
        self.terminated.load(Ordering::Acquire)
    }

    /// Accounts one accepted callback for this queue. Rejects once the queue
    /// starts terminating.
    fn add_job(&self) -> bool {
        loop {
            if self.is_closing() {
                return false;
            }
            let current = self.outstanding.load(Ordering::Acquire);
            if let Err(_) = self.outstanding.compare_exchange(
                current,
                current.saturating_add(1),
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                continue;
            }
            if self.is_closing() {
                self.finish_job();
                return false;
            }
            return true;
        }
    }

    fn finish_job(&self) {
        loop {
            let current = self.outstanding.load(Ordering::Acquire);
            if current == 0 {
                return;
            }
            match self.outstanding.compare_exchange(
                current,
                current.saturating_sub(1),
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => {
                    if current == 1 && self.is_closing() {
                        // Lock the drain mutex so a waiter that checked
                        // `outstanding` before its condition wait cannot miss
                        // this wakeup.
                        let _guard = self
                            .drained
                            .0
                            .lock()
                            .unwrap_or_else(|error| error.into_inner());
                        self.drained.1.notify_all();
                    }
                    return;
                }
                Err(_) => continue,
            }
        }
    }

    fn begin_callback(&self) {
        self.active.fetch_add(1, Ordering::AcqRel);
    }

    fn end_callback(&self) {
        self.active.fetch_sub(1, Ordering::AcqRel);
    }

    /// Waits until every accepted callback of this queue finished.
    fn wait_drained(&self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        let mut guard = self
            .drained
            .0
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        loop {
            if self.outstanding.load(Ordering::Acquire) == 0 {
                return true;
            }
            let now = Instant::now();
            if now >= deadline {
                return self.outstanding.load(Ordering::Acquire) == 0;
            }
            guard = self
                .drained
                .1
                .wait_timeout(guard, deadline - now)
                .unwrap_or_else(|error| error.into_inner())
                .0;
        }
    }
}

struct Task {
    owner: Arc<QueueContext>,
    context: usize,
    callback: XTaskQueueCallback,
}

struct PortState {
    mode: u32,
    items: VecDeque<Task>,
    worker_count: usize,
    terminating: bool,
    terminated: bool,
    active_tasks: usize,
}

struct PortAttachment {
    queue: std::sync::Weak<TaskQueue>,
    port: u32,
}

struct QueuePort {
    inner: Mutex<PortState>,
    cv: Condvar,
    queues: Mutex<Vec<PortAttachment>>,
}

impl QueuePort {
    fn new(mode: u32) -> Arc<Self> {
        Arc::new(Self {
            inner: Mutex::new(PortState {
                mode,
                items: VecDeque::new(),
                worker_count: 0,
                terminating: false,
                terminated: false,
                active_tasks: 0,
            }),
            cv: Condvar::new(),
            queues: Mutex::new(Vec::new()),
        })
    }

    fn attach(&self, queue: &Arc<TaskQueue>, port: u32) {
        self.queues
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .push(PortAttachment {
                queue: Arc::downgrade(queue),
                port,
            });
    }

    /// Stops the port workers once no attached queue is still alive.
    fn try_shut_down(self: &Arc<Self>) {
        let mut state = self.inner.lock().unwrap_or_else(|error| error.into_inner());
        if state.terminating || state.terminated {
            return;
        }
        if !state.items.is_empty() || state.active_tasks > 0 {
            return;
        }
        let live = {
            let mut queues = self.queues.lock().unwrap_or_else(|error| error.into_inner());
            queues.retain(|attachment| attachment.queue.strong_count() > 0);
            queues.iter().any(|attachment| {
                attachment
                    .queue
                    .upgrade()
                    .is_some_and(|queue| !queue.context.is_terminated())
            })
        };
        if live {
            return;
        }
        state.terminating = true;
        state.terminated = true;
        drop(state);
        self.cv.notify_all();
    }

    fn ensure_worker(self: &Arc<Self>) {
        let spawn_count = {
            let mut state = self.inner.lock().unwrap_or_else(|error| error.into_inner());
            if state.terminating || state.terminated {
                0
            } else {
                let target = match state.mode {
                    XTASKQUEUE_DISPATCH_MODE_SERIALIZED_THREAD_POOL => 1,
                    XTASKQUEUE_DISPATCH_MODE_THREAD_POOL => 4,
                    _ => 0,
                };
                if target > state.worker_count {
                    let count = target - state.worker_count;
                    state.worker_count = target;
                    count
                } else {
                    0
                }
            }
        };
        for index in 0..spawn_count {
            let port = self.clone();
            if let Err(error) = thread::Builder::new()
                .name(format!("xgameruntime-tq-{index}"))
                .spawn(move || port.worker_loop())
            {
                let mut state = self.inner.lock().unwrap_or_else(|error| error.into_inner());
                state.worker_count = state.worker_count.saturating_sub(1);
                crate::log::warn(&format!(
                    "unable to start task queue worker; will retry | reason={error}"
                ));
            }
        }
    }

    fn worker_loop(self: Arc<Self>) {
        loop {
            let task = {
                let mut state = self.inner.lock().unwrap_or_else(|error| error.into_inner());
                loop {
                    if let Some(task) = state.items.pop_front() {
                        state.active_tasks += 1;
                        break Some(task);
                    }
                    if state.terminating || state.terminated {
                        break None;
                    }
                    state = self
                        .cv
                        .wait_timeout(state, Duration::from_millis(250))
                        .unwrap_or_else(|error| error.into_inner())
                        .0;
                }
            };
            let Some(task) = task else {
                return;
            };
            // A callback queued by a queue that is now terminating is delivered
            // with canceled=1, but still runs (its owner may be awaiting drain).
            let canceled = u8::from(task.owner.is_closing());
            task.owner.begin_callback();
            unsafe { (task.callback)(task.context as *mut c_void, canceled) };
            task.owner.end_callback();
            task.owner.finish_job();
            let mut state = self.inner.lock().unwrap_or_else(|error| error.into_inner());
            state.active_tasks = state.active_tasks.saturating_sub(1);
            if state.terminating {
                self.cv.notify_all();
            }
        }
    }
}

struct MonitorEntry {
    token: u64,
    context: usize,
    callback: XTaskQueueMonitorCallback,
}

struct TaskQueue {
    work: Arc<QueuePort>,
    completion: Arc<QueuePort>,
    handle: AtomicUsize,
    monitors: Mutex<Vec<MonitorEntry>>,
    next_monitor_token: AtomicU64,
    context: Arc<QueueContext>,
}

impl TaskQueue {
    fn new(work_mode: u32, completion_mode: u32) -> Arc<Self> {
        Self::from_ports(QueuePort::new(work_mode), QueuePort::new(completion_mode))
    }

    fn from_ports(work: Arc<QueuePort>, completion: Arc<QueuePort>) -> Arc<Self> {
        let queue = Arc::new(Self {
            work,
            completion,
            handle: AtomicUsize::new(0),
            monitors: Mutex::new(Vec::new()),
            next_monitor_token: AtomicU64::new(1),
            context: QueueContext::new(),
        });
        queue.work.attach(&queue, XTASKQUEUE_PORT_WORK);
        queue.completion.attach(&queue, XTASKQUEUE_PORT_COMPLETION);
        queue
    }

    fn port(&self, port: u32) -> &Arc<QueuePort> {
        if port == XTASKQUEUE_PORT_WORK {
            &self.work
        } else {
            &self.completion
        }
    }

    fn notify_port_monitors(queue_port: &Arc<QueuePort>) {
        let attached: Vec<(Arc<TaskQueue>, u32)> = {
            let mut queues = queue_port
                .queues
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            queues.retain(|attachment| attachment.queue.strong_count() > 0);
            queues
                .iter()
                .filter_map(|attachment| {
                    attachment
                        .queue
                        .upgrade()
                        .map(|queue| (queue, attachment.port))
                })
                .collect()
        };
        for (attached_queue, port) in attached {
            let handle = attached_queue.handle.load(Ordering::Acquire) as *mut c_void;
            if handle.is_null() {
                continue;
            }
            let callbacks: Vec<(usize, XTaskQueueMonitorCallback)> = attached_queue
                .monitors
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .iter()
                .map(|entry| (entry.context, entry.callback))
                .collect();
            for (context, callback) in callbacks {
                unsafe { callback(context as *mut c_void, handle, port) };
            }
        }
    }
}

enum HandleTarget {
    Queue(Arc<TaskQueue>),
    WorkPort(Arc<QueuePort>),
    CompletionPort(Arc<QueuePort>),
}

#[repr(C)]
struct HandleObject {
    magic: u32,
    kind: u32,
    refs: std::sync::atomic::AtomicU32,
    target: HandleTarget,
}

fn queue_from_block_or_default(
    block: *mut XAsyncBlock,
) -> Result<(Arc<TaskQueue>, *mut c_void), HResult> {
    let handle = unsafe { (*block).queue };
    if !handle.is_null() {
        return Ok((unsafe { handle_queue(handle) }?, handle));
    }
    let queue = process_task_queue().ok_or(0x8007_03E8u32 as i32)?;
    let handle = process_queue_handle(&queue);
    Ok((queue, handle))
}

static PROCESS_QUEUE: OnceLock<Mutex<Option<Arc<TaskQueue>>>> = OnceLock::new();
static PROCESS_QUEUE_HANDLE: OnceLock<Mutex<(usize, usize)>> = OnceLock::new();

fn process_queue_handle(queue: &Arc<TaskQueue>) -> *mut c_void {
    let cell = PROCESS_QUEUE_HANDLE.get_or_init(|| Mutex::new((0, 0)));
    let mut guard = cell.lock().unwrap_or_else(|error| error.into_inner());
    let key = Arc::as_ptr(queue) as usize;
    if guard.0 != key || guard.1 == 0 {
        guard.0 = key;
        guard.1 = allocate_queue_handle(queue.clone()) as usize;
    }
    guard.1 as *mut c_void
}

fn process_task_queue() -> Option<Arc<TaskQueue>> {
    let cell = PROCESS_QUEUE.get_or_init(|| Mutex::new(None));
    let mut guard = cell.lock().unwrap_or_else(|error| error.into_inner());
    if let Some(queue) = guard.as_ref() {
        return Some(queue.clone());
    }
    let queue = TaskQueue::new(
        XTASKQUEUE_DISPATCH_MODE_THREAD_POOL,
        XTASKQUEUE_DISPATCH_MODE_THREAD_POOL,
    );
    *guard = Some(queue.clone());
    Some(queue)
}

unsafe fn handle_object<'a>(handle: *mut c_void) -> Option<&'a HandleObject> {
    if handle.is_null() {
        return None;
    }
    let object = unsafe { &*(handle as *const HandleObject) };
    (object.magic == HANDLE_MAGIC).then_some(object)
}

unsafe fn handle_queue(handle: *mut c_void) -> Result<Arc<TaskQueue>, HResult> {
    let object = unsafe { handle_object(handle) }.ok_or(E_FAIL)?;
    match &object.target {
        HandleTarget::Queue(queue) => Ok(queue.clone()),
        HandleTarget::WorkPort(_) | HandleTarget::CompletionPort(_) => Err(E_INVALIDARG),
    }
}

unsafe fn handle_queue_and_kind(handle: *mut c_void) -> Option<(Arc<TaskQueue>, u32)> {
    let object = unsafe { handle_object(handle) }?;
    match &object.target {
        HandleTarget::Queue(queue) => Some((queue.clone(), HANDLE_KIND_QUEUE)),
        HandleTarget::WorkPort(_) => Some((
            handle_queue_for_port(handle).ok()?,
            HANDLE_KIND_PORT_WORK,
        )),
        HandleTarget::CompletionPort(_) => Some((
            handle_queue_for_port(handle).ok()?,
            HANDLE_KIND_PORT_COMPLETION,
        )),
    }
}

unsafe fn handle_queue_for_port(handle: *mut c_void) -> Result<Arc<TaskQueue>, HResult> {
    let object = unsafe { handle_object(handle) }.ok_or(E_FAIL)?;
    match &object.target {
        HandleTarget::Queue(queue) => Ok(queue.clone()),
        _ => Err(E_INVALIDARG),
    }
}

unsafe fn handle_port_shared(handle: *mut c_void, fallback_port: u32) -> Option<Arc<QueuePort>> {
    let object = unsafe { handle_object(handle) }?;
    match &object.target {
        HandleTarget::Queue(queue) => Some(queue.port(fallback_port).clone()),
        HandleTarget::WorkPort(port) | HandleTarget::CompletionPort(port) => Some(port.clone()),
    }
}

fn allocate_queue_handle(queue: Arc<TaskQueue>) -> *mut c_void {
    let handle = Box::into_raw(Box::new(HandleObject {
        magic: HANDLE_MAGIC,
        kind: HANDLE_KIND_QUEUE,
        refs: std::sync::atomic::AtomicU32::new(1),
        target: HandleTarget::Queue(queue.clone()),
    }))
    .cast::<c_void>();
    let _ = queue.handle.compare_exchange(
        0,
        handle as usize,
        Ordering::AcqRel,
        Ordering::Relaxed,
    );
    handle
}

/// Enqueues a callback for a queue. `counted` is true when the queue context
/// already accounted this callback (delayed timers, waiters, termination).
fn enqueue_task_internal(
    queue: &Arc<TaskQueue>,
    port: u32,
    context: usize,
    callback: XTaskQueueCallback,
    counted: bool,
) -> HResult {
    let queue_port = queue.port(port).clone();
    let owner = queue.context.clone();
    if !counted && !owner.add_job() {
        return E_ABORT;
    }
    let mode = {
        let mut state = queue_port.inner.lock().unwrap_or_else(|error| error.into_inner());
        if state.terminating || state.terminated {
            drop(state);
            if !counted {
                owner.finish_job();
            }
            return E_ABORT;
        }
        let mode = state.mode;
        if mode == XTASKQUEUE_DISPATCH_MODE_IMMEDIATE {
            state.active_tasks += 1;
        } else {
            state.items.push_back(Task {
                owner: owner.clone(),
                context,
                callback,
            });
        }
        mode
    };
    match mode {
        XTASKQUEUE_DISPATCH_MODE_IMMEDIATE => {
            let canceled = u8::from(owner.is_closing());
            TaskQueue::notify_port_monitors(&queue_port);
            owner.begin_callback();
            unsafe { callback(context as *mut c_void, canceled) };
            owner.end_callback();
            owner.finish_job();
            let mut state = queue_port.inner.lock().unwrap_or_else(|error| error.into_inner());
            state.active_tasks = state.active_tasks.saturating_sub(1);
            if state.terminating {
                queue_port.cv.notify_all();
            }
        }
        XTASKQUEUE_DISPATCH_MODE_MANUAL => {
            queue_port.cv.notify_all();
            TaskQueue::notify_port_monitors(&queue_port);
        }
        _ => {
            queue_port.ensure_worker();
            queue_port.cv.notify_all();
            TaskQueue::notify_port_monitors(&queue_port);
        }
    }
    S_OK
}

fn submit_callback_internal(
    queue: &Arc<TaskQueue>,
    port: u32,
    context: *mut c_void,
    callback: XTaskQueueCallback,
) -> HResult {
    enqueue_task_internal(queue, port, context as usize, callback, false)
}

// ---------------------------------------------------------------------------
// Delayed callbacks: one dedicated timer thread serves every queue
// ---------------------------------------------------------------------------

struct DelayedJob {
    queue: Arc<TaskQueue>,
    port: u32,
    context: usize,
    callback: XTaskQueueCallback,
    owner: Arc<QueueContext>,
}

struct TimerState {
    jobs: BTreeMap<(Instant, u64), DelayedJob>,
    next_id: u64,
}

struct DelayTimer {
    state: Mutex<TimerState>,
    cv: Condvar,
}

static DELAY_TIMER: OnceLock<Arc<DelayTimer>> = OnceLock::new();

fn delay_timer() -> &'static Arc<DelayTimer> {
    DELAY_TIMER.get_or_init(|| {
        let timer = Arc::new(DelayTimer {
            state: Mutex::new(TimerState {
                jobs: BTreeMap::new(),
                next_id: 1,
            }),
            cv: Condvar::new(),
        });
        let worker = timer.clone();
        let _ = thread::Builder::new()
            .name("xgameruntime-tq-timer".to_string())
            .spawn(move || timer_worker(worker));
        timer
    })
}

fn timer_worker(timer: Arc<DelayTimer>) {
    loop {
        let mut state = timer
            .state
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let due = match state.jobs.first_key_value().map(|(key, _)| *key) {
            Some(key) if key.0 <= Instant::now() => key,
            Some(key) => {
                let delay = key.0.saturating_duration_since(Instant::now());
                let (next, _) = timer
                    .cv
                    .wait_timeout(state, delay)
                    .unwrap_or_else(|error| error.into_inner());
                state = next;
                continue;
            }
            None => {
                state = timer
                    .cv
                    .wait(state)
                    .unwrap_or_else(|error| error.into_inner());
                continue;
            }
        };
        let job = state.jobs.remove(&due).expect("timer entry");
        drop(state);
        if enqueue_task_internal(&job.queue, job.port, job.context, job.callback, true) < 0 {
            job.owner.finish_job();
        }
    }
}

fn cancel_delayed_for(owner: &Arc<QueueContext>) {
    let timer = delay_timer();
    let mut state = timer
        .state
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let key = Arc::as_ptr(owner) as usize;
    let keys: Vec<_> = state
        .jobs
        .iter()
        .filter_map(|(key_entry, job)| {
            (Arc::as_ptr(&job.owner) as usize == key).then_some(*key_entry)
        })
        .collect();
    let mut pending = Vec::new();
    for key_entry in keys {
        if let Some(job) = state.jobs.remove(&key_entry) {
            pending.push(job);
        }
    }
    drop(state);
    for job in pending {
        // Already counted at submit time; the worker delivers it with
        // canceled=1 because the owning queue is closing.
        if enqueue_task_internal(&job.queue, job.port, job.context, job.callback, true) < 0 {
            job.owner.finish_job();
        }
    }
    timer.cv.notify_one();
}

fn submit_delayed_callback_internal(
    queue: &Arc<TaskQueue>,
    port: u32,
    delay_ms: u32,
    context: *mut c_void,
    callback: XTaskQueueCallback,
) -> HResult {
    if delay_ms == 0 {
        return submit_callback_internal(queue, port, context, callback);
    }
    let owner = queue.context.clone();
    if !owner.add_job() {
        return E_ABORT;
    }
    let timer = delay_timer();
    let mut state = timer
        .state
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let id = state.next_id;
    state.next_id = state.next_id.wrapping_add(1);
    let deadline = Instant::now() + Duration::from_millis(u64::from(delay_ms));
    state.jobs.insert(
        (deadline, id),
        DelayedJob {
            queue: queue.clone(),
            port,
            context: context as usize,
            callback,
            owner,
        },
    );
    drop(state);
    timer.cv.notify_one();
    S_OK
}

pub fn task_queue_create(
    work_mode: u32,
    completion_mode: u32,
    out: *mut *mut c_void,
) -> HResult {
    if out.is_null() {
        return E_POINTER;
    }
    unsafe { out.write(ptr::null_mut()) };
    if work_mode > XTASKQUEUE_DISPATCH_MODE_IMMEDIATE
        || completion_mode > XTASKQUEUE_DISPATCH_MODE_IMMEDIATE
    {
        return E_INVALIDARG;
    }
    let queue = TaskQueue::new(work_mode, completion_mode);
    let handle = allocate_queue_handle(queue);
    unsafe { out.write(handle) };
    S_OK
}

pub fn task_queue_create_composite(
    work_port: *mut c_void,
    completion_port: *mut c_void,
    out: *mut *mut c_void,
) -> HResult {
    if out.is_null() {
        return E_POINTER;
    }
    unsafe { out.write(ptr::null_mut()) };
    let Some(work) = (unsafe { handle_port_shared(work_port, XTASKQUEUE_PORT_WORK) }) else {
        return E_INVALIDARG;
    };
    let Some(completion) =
        (unsafe { handle_port_shared(completion_port, XTASKQUEUE_PORT_COMPLETION) })
    else {
        return E_INVALIDARG;
    };
    let queue = TaskQueue::from_ports(work, completion);
    let handle = allocate_queue_handle(queue);
    unsafe { out.write(handle) };
    S_OK
}

pub fn task_queue_get_port(
    queue: *mut c_void,
    port: u32,
    out: *mut *mut c_void,
) -> HResult {
    if out.is_null() {
        return E_POINTER;
    }
    unsafe { out.write(ptr::null_mut()) };
    let Some((queue, kind)) = (unsafe { handle_queue_and_kind(queue) }) else {
        return E_INVALIDARG;
    };
    if kind != HANDLE_KIND_QUEUE || port > XTASKQUEUE_PORT_COMPLETION {
        return E_INVALIDARG;
    }
    let shared = queue.port(port).clone();
    let target = if port == XTASKQUEUE_PORT_WORK {
        HandleTarget::WorkPort(shared)
    } else {
        HandleTarget::CompletionPort(shared)
    };
    let handle = Box::into_raw(Box::new(HandleObject {
        magic: HANDLE_MAGIC,
        kind: if port == XTASKQUEUE_PORT_WORK {
            HANDLE_KIND_PORT_WORK
        } else {
            HANDLE_KIND_PORT_COMPLETION
        },
        refs: std::sync::atomic::AtomicU32::new(1),
        target,
    }))
    .cast();
    unsafe { out.write(handle) };
    S_OK
}

pub fn task_queue_duplicate_handle(
    queue: *mut c_void,
    out: *mut *mut c_void,
) -> HResult {
    if out.is_null() {
        return E_POINTER;
    }
    unsafe { out.write(ptr::null_mut()) };
    let Some(object) = (unsafe { handle_object(queue) }) else {
        return E_INVALIDARG;
    };
    object.refs.fetch_add(1, Ordering::AcqRel);
    unsafe { out.write(queue) };
    S_OK
}

pub fn task_queue_dispatch(queue: *mut c_void, port: u32, timeout_ms: u32) -> u8 {
    let Some((queue, kind)) = (unsafe { handle_queue_and_kind(queue) }) else {
        return 0;
    };
    if kind != HANDLE_KIND_QUEUE || port > XTASKQUEUE_PORT_COMPLETION {
        return 0;
    }
    let queue_port = queue.port(port).clone();
    let deadline = (timeout_ms != u32::MAX)
        .then(|| Instant::now() + Duration::from_millis(u64::from(timeout_ms)));
    let task = {
        let mut state = queue_port.inner.lock().unwrap_or_else(|error| error.into_inner());
        loop {
            if let Some(task) = state.items.pop_front() {
                state.active_tasks += 1;
                break Some(task);
            }
            if timeout_ms == 0 {
                break None;
            }
            match deadline {
                Some(limit) => {
                    let now = Instant::now();
                    if now >= limit {
                        break None;
                    }
                    let (next, _) = queue_port
                        .cv
                        .wait_timeout(state, limit - now)
                        .unwrap_or_else(|error| error.into_inner());
                    state = next;
                }
                None => {
                    state = queue_port
                        .cv
                        .wait(state)
                        .unwrap_or_else(|error| error.into_inner());
                }
            }
        }
    };
    match task {
        Some(task) => {
            let canceled = u8::from(task.owner.is_closing());
            task.owner.begin_callback();
            unsafe { (task.callback)(task.context as *mut c_void, canceled) };
            task.owner.end_callback();
            task.owner.finish_job();
            let mut state = queue_port.inner.lock().unwrap_or_else(|error| error.into_inner());
            state.active_tasks = state.active_tasks.saturating_sub(1);
            if state.terminating {
                queue_port.cv.notify_all();
            }
            1
        }
        None => 0,
    }
}

pub fn task_queue_close_handle(queue: *mut c_void) {
    let Some(object) = (unsafe { handle_object(queue) }) else {
        return;
    };
    if object.refs.fetch_sub(1, Ordering::AcqRel) == 1 {
        if let HandleTarget::Queue(task_queue) = &object.target {
            let _ = task_queue.handle.compare_exchange(
                queue as usize,
                0,
                Ordering::AcqRel,
                Ordering::Relaxed,
            );
        }
        // SAFETY: the final reference belongs to this allocation.
        unsafe {
            drop(Box::from_raw(queue as *mut HandleObject));
        }
    }
}

pub fn task_queue_submit_callback(
    queue: *mut c_void,
    port: u32,
    context: *mut c_void,
    callback: XTaskQueueCallback,
) -> HResult {
    let Some((queue, kind)) = (unsafe { handle_queue_and_kind(queue) }) else {
        return E_INVALIDARG;
    };
    if kind != HANDLE_KIND_QUEUE || port > XTASKQUEUE_PORT_COMPLETION {
        return E_INVALIDARG;
    }
    submit_callback_internal(&queue, port, context, callback)
}

pub fn task_queue_submit_delayed_callback(
    queue: *mut c_void,
    port: u32,
    delay_ms: u32,
    context: *mut c_void,
    callback: XTaskQueueCallback,
) -> HResult {
    let Some((queue, kind)) = (unsafe { handle_queue_and_kind(queue) }) else {
        return E_INVALIDARG;
    };
    if kind != HANDLE_KIND_QUEUE || port > XTASKQUEUE_PORT_COMPLETION {
        return E_INVALIDARG;
    }
    submit_delayed_callback_internal(&queue, port, delay_ms, context, callback)
}

// ---------------------------------------------------------------------------
// Wait handle registrations
// ---------------------------------------------------------------------------

struct WaiterRegistration {
    token: u64,
    owner: Arc<QueueContext>,
    queue: Arc<TaskQueue>,
    port: u32,
    wait_handle: usize,
    context: usize,
    callback: XTaskQueueCallback,
    canceled: AtomicBool,
}

static WAITERS: OnceLock<Mutex<HashMap<u64, Arc<WaiterRegistration>>>> = OnceLock::new();
static NEXT_WAITER_TOKEN: AtomicU64 = AtomicU64::new(1);

fn waiters() -> &'static Mutex<HashMap<u64, Arc<WaiterRegistration>>> {
    WAITERS.get_or_init(|| Mutex::new(HashMap::new()))
}

#[cfg(windows)]
unsafe extern "system" {
    fn WaitForSingleObject(handle: *mut c_void, milliseconds: u32) -> u32;
}

fn wait_thread(reg: Arc<WaiterRegistration>) {
    let mut deliver_canceled = false;
    loop {
        if reg.canceled.load(Ordering::Acquire) {
            break;
        }
        if reg.owner.is_closing() {
            deliver_canceled = true;
            break;
        }
        #[cfg(windows)]
        let result = unsafe { WaitForSingleObject(reg.wait_handle as *mut c_void, 100) };
        #[cfg(not(windows))]
        let result = 258u32; // WAIT_TIMEOUT
        #[cfg(not(windows))]
        thread::sleep(Duration::from_millis(20));
        if result == 0 {
            // A signal queues one callback and re-arms the wait for the next
            // signal, matching the threadpool wait used by the reference
            // runtime. The registration keeps its own pending account until
            // it is unregistered or the queue terminates.
            if reg.canceled.load(Ordering::Acquire) {
                break;
            }
            if reg.owner.is_closing() {
                deliver_canceled = true;
                break;
            }
            if !reg.owner.add_job() {
                break;
            }
            if enqueue_task_internal(&reg.queue, reg.port, reg.context, reg.callback, true) < 0 {
                reg.owner.finish_job();
            }
            continue;
        }
        if result == 0xFFFF_FFFF {
            // Invalid handle: stop polling instead of spinning.
            break;
        }
    }
    let removed = waiters()
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .remove(&reg.token);
    if removed.is_none() {
        // Unregistered concurrently; that path already released the account.
        return;
    }
    if reg.canceled.load(Ordering::Acquire) || !deliver_canceled {
        // Unregistration removes the waiter without invoking its callback;
        // an invalid wait handle also just releases the registration.
        reg.owner.finish_job();
        return;
    }
    // The queue is terminating: the registration's pending callback is
    // delivered with canceled=1 instead of being dropped silently.
    if enqueue_task_internal(&reg.queue, reg.port, reg.context, reg.callback, true) < 0 {
        reg.owner.finish_job();
    }
}

pub fn task_queue_register_waiter(
    queue: *mut c_void,
    port: u32,
    wait_handle: *mut c_void,
    context: *mut c_void,
    callback: XTaskQueueCallback,
    token: *mut XTaskQueueRegistrationToken,
) -> HResult {
    if token.is_null() || wait_handle.is_null() || callback as usize == 0 {
        return E_POINTER;
    }
    let Some((queue, kind)) = (unsafe { handle_queue_and_kind(queue) }) else {
        return E_INVALIDARG;
    };
    if kind != HANDLE_KIND_QUEUE || port > XTASKQUEUE_PORT_COMPLETION {
        return E_INVALIDARG;
    }
    let owner = queue.context.clone();
    if !owner.add_job() {
        return E_ABORT;
    }
    let owner_for_error = owner.clone();
    let token_value = NEXT_WAITER_TOKEN.fetch_add(1, Ordering::Relaxed);
    let reg = Arc::new(WaiterRegistration {
        token: token_value,
        owner,
        queue,
        port,
        wait_handle: wait_handle as usize,
        context: context as usize,
        callback,
        canceled: AtomicBool::new(false),
    });
    waiters()
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .insert(token_value, reg.clone());
    if let Err(error) = thread::Builder::new()
        .name("xgameruntime-tq-wait".to_string())
        .spawn(move || wait_thread(reg))
    {
        waiters()
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .remove(&token_value);
        owner_for_error.finish_job();
        let _ = error;
        return E_FAIL;
    }
    unsafe {
        token.write(XTaskQueueRegistrationToken {
            token: token_value,
        });
    }
    S_OK
}

pub fn task_queue_unregister_waiter(_queue: *mut c_void, token: XTaskQueueRegistrationToken) {
    if token.token == 0 {
        return;
    }
    let removed = waiters()
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .remove(&token.token);
    if let Some(reg) = removed {
        reg.canceled.store(true, Ordering::Release);
        reg.owner.finish_job();
    }
}

pub fn task_queue_terminate(
    queue: *mut c_void,
    wait: u8,
    callback_context: *mut c_void,
    callback: Option<XTaskQueueTerminatedCallback>,
) -> HResult {
    let Some((queue, kind)) = (unsafe { handle_queue_and_kind(queue) }) else {
        return E_INVALIDARG;
    };
    if kind != HANDLE_KIND_QUEUE {
        return E_INVALIDARG;
    }
    let context = queue.context.clone();
    context.closing.store(true, Ordering::Release);
    // Move this queue's delayed callbacks into its ports as canceled work so
    // they complete promptly instead of waiting for their deadline.
    cancel_delayed_for(&context);
    // Wake the queue's ports so workers can cancel the remaining callbacks.
    for port in [&queue.work, &queue.completion] {
        port.cv.notify_all();
    }
    if wait != 0 {
        let _ = context.wait_drained(Duration::from_secs(60));
        finish_termination(&queue, &context);
        if let Some(callback) = callback {
            unsafe { callback(callback_context) };
        }
        S_OK
    } else {
        // Asynchronous termination: a watcher completes the teardown and then
        // invokes the terminated callback.
        let queue_for_watcher = queue.clone();
        let context_for_watcher = context.clone();
        let callback_ctx = callback_context as usize;
        if let Err(error) = thread::Builder::new()
            .name("xgameruntime-tq-term".to_string())
            .spawn(move || {
                let _ = context_for_watcher.wait_drained(Duration::from_secs(60));
                finish_termination(&queue_for_watcher, &context_for_watcher);
                if let Some(callback) = callback {
                    unsafe { callback(callback_ctx as *mut c_void) };
                }
            })
        {
            crate::log::warn(&format!(
                "unable to start task queue termination watcher | reason={error}"
            ));
            let _ = context.wait_drained(Duration::from_secs(60));
            finish_termination(&queue, &context);
            if let Some(callback) = callback {
                unsafe { callback(callback_context) };
            }
        }
        S_OK
    }
}

fn finish_termination(queue: &Arc<TaskQueue>, context: &Arc<QueueContext>) {
    context.terminated.store(true, Ordering::Release);
    for port in [&queue.work, &queue.completion] {
        port.try_shut_down();
    }
}

pub fn task_queue_register_monitor(
    queue: *mut c_void,
    callback_context: *mut c_void,
    callback: Option<XTaskQueueMonitorCallback>,
    token: *mut XTaskQueueRegistrationToken,
) -> HResult {
    if token.is_null() || callback.is_none() {
        return E_POINTER;
    }
    let Some((queue, kind)) = (unsafe { handle_queue_and_kind(queue) }) else {
        return E_INVALIDARG;
    };
    if kind != HANDLE_KIND_QUEUE {
        return E_INVALIDARG;
    }
    let callback = callback.unwrap();
    let token_value = queue.next_monitor_token.fetch_add(1, Ordering::Relaxed);
    queue
        .monitors
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .push(MonitorEntry {
            token: token_value,
            context: callback_context as usize,
            callback,
        });
    unsafe { token.write(XTaskQueueRegistrationToken { token: token_value }) };
    S_OK
}

pub fn task_queue_unregister_monitor(
    queue: *mut c_void,
    token: XTaskQueueRegistrationToken,
) {
    let Some((queue, kind)) = (unsafe { handle_queue_and_kind(queue) }) else {
        return;
    };
    if kind != HANDLE_KIND_QUEUE {
        return;
    }
    queue
        .monitors
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .retain(|entry| entry.token != token.token);
}

pub fn task_queue_get_current_process_task_queue(out: *mut *mut c_void) -> u8 {
    if out.is_null() {
        return 0;
    }
    let Some(queue) = process_task_queue() else {
        return 0;
    };
    let handle = process_queue_handle(&queue);
    unsafe { out.write(handle) };
    1
}

pub fn task_queue_set_current_process_task_queue(queue: *mut c_void) {
    if let Ok(queue) = unsafe { handle_queue(queue) } {
        let cell = PROCESS_QUEUE.get_or_init(|| Mutex::new(None));
        *cell.lock().unwrap_or_else(|error| error.into_inner()) = Some(queue);
    }
}

pub fn task_queue_is_empty(queue: *mut c_void, port: u32) -> u8 {
    let Some((queue, kind)) = (unsafe { handle_queue_and_kind(queue) }) else {
        return 1;
    };
    if kind != HANDLE_KIND_QUEUE || port > XTASKQUEUE_PORT_COMPLETION {
        return 1;
    }
    let queue_port = queue.port(port);
    let state = queue_port
        .inner
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let pending = state
        .items
        .iter()
        .any(|task| Arc::ptr_eq(&task.owner, &queue.context));
    u8::from(!pending && queue.context.active.load(Ordering::Acquire) == 0)
}

/// Pre-warms the process-wide default task queue workers so early runtime
/// async work does not have to create threads from a game callback path.
pub fn preload() {
    if let Some(queue) = process_task_queue() {
        queue.work.ensure_worker();
        queue.completion.ensure_worker();
    }
}

pub fn thread_set_time_sensitive(value: u8) -> HResult {
    TIME_SENSITIVE.with(|flag| flag.set(u8::from(value != 0)));
    S_OK
}

pub fn thread_assert_not_time_sensitive() {
    TIME_SENSITIVE.with(|flag| {
        if flag.get() != 0 {
            // Match the GDK semantic: time-sensitive threads must not block.
            debug_assert!(false, "time sensitive thread called blocking API");
        }
    });
}

pub fn thread_is_time_sensitive() -> u8 {
    TIME_SENSITIVE.with(Cell::get)
}

// ---------------------------------------------------------------------------
// COM interface for IXThreadingImpl
// ---------------------------------------------------------------------------

#[repr(C)]
struct ThreadingInterface {
    vtable: usize,
}

static THREADING_INTERFACE: OnceLock<ThreadingInterface> = OnceLock::new();

fn threading_interface() -> &'static ThreadingInterface {
    THREADING_INTERFACE.get_or_init(|| {
        let vtable = Box::leak(Box::new(XThreadingVtable {
            slots: [
                threading_query_interface as *const () as usize,
                threading_add_ref as *const () as usize,
                threading_release as *const () as usize,
                th_async_get_status as *const () as usize,
                th_async_get_result_size as *const () as usize,
                th_async_cancel as *const () as usize,
                th_async_run as *const () as usize,
                th_async_begin as *const () as usize,
                th_padding as *const () as usize,
                th_async_schedule as *const () as usize,
                th_async_complete as *const () as usize,
                th_async_get_result as *const () as usize,
                th_task_queue_create as *const () as usize,
                th_task_queue_create_composite as *const () as usize,
                th_task_queue_get_port as *const () as usize,
                th_task_queue_duplicate_handle as *const () as usize,
                th_task_queue_dispatch as *const () as usize,
                th_task_queue_close_handle as *const () as usize,
                th_task_queue_submit_callback as *const () as usize,
                th_task_queue_submit_delayed_callback as *const () as usize,
                th_task_queue_register_waiter as *const () as usize,
                th_task_queue_unregister_waiter as *const () as usize,
                th_task_queue_terminate as *const () as usize,
                th_task_queue_register_monitor as *const () as usize,
                th_task_queue_unregister_monitor as *const () as usize,
                th_task_queue_get_current_process_task_queue as *const () as usize,
                th_task_queue_set_current_process_task_queue as *const () as usize,
                th_thread_set_time_sensitive as *const () as usize,
                th_task_queue_is_empty as *const () as usize,
                th_thread_assert_not_time_sensitive as *const () as usize,
                th_thread_is_time_sensitive as *const () as usize,
            ],
        }));
        ThreadingInterface {
            vtable: vtable as *const XThreadingVtable as usize,
        }
    })
}

pub fn query_interface(iid: *const Guid, out: *mut *mut c_void) -> HResult {
    if iid.is_null() || out.is_null() {
        return E_POINTER;
    }
    unsafe { out.write(ptr::null_mut()) };
    let iid = unsafe { &*iid };
    if *iid == IID_IUNKNOWN
        || *iid == IID_IAGILE_OBJECT
        || *iid == IID_IINSPECTABLE
        || *iid == IID_IXTHREADING_IMPL
    {
        unsafe { out.write((threading_interface() as *const ThreadingInterface).cast_mut().cast()) };
        S_OK
    } else {
        E_NOINTERFACE
    }
}

unsafe extern "system" fn threading_query_interface(
    this: *mut c_void,
    iid: *const Guid,
    out: *mut *mut c_void,
) -> HResult {
    let _ = this;
    query_interface(iid, out)
}

unsafe extern "system" fn threading_add_ref(_this: *mut c_void) -> u32 {
    0x7FFF_FFFF
}

unsafe extern "system" fn threading_release(_this: *mut c_void) -> u32 {
    0x7FFF_FFFF
}

unsafe extern "system" fn th_async_get_status(
    _this: *mut c_void,
    async_block: *mut XAsyncBlock,
    wait: u8,
) -> HResult {
    xasync_get_status(async_block, wait)
}

unsafe extern "system" fn th_async_get_result_size(
    _this: *mut c_void,
    async_block: *mut XAsyncBlock,
    size: *mut usize,
) -> HResult {
    xasync_get_result_size(async_block, size)
}

unsafe extern "system" fn th_async_cancel(_this: *mut c_void, async_block: *mut XAsyncBlock) {
    xasync_cancel(async_block);
}

unsafe extern "system" fn th_async_run(
    _this: *mut c_void,
    async_block: *mut XAsyncBlock,
    work: Option<XAsyncWork>,
) -> HResult {
    match work {
        Some(work) => xasync_run(async_block, work),
        None => E_POINTER,
    }
}

unsafe extern "system" fn th_async_begin(
    _this: *mut c_void,
    async_block: *mut XAsyncBlock,
    context: *mut c_void,
    identity: *const c_void,
    identity_name: *const c_char,
    provider: Option<XAsyncProvider>,
) -> HResult {
    match provider {
        Some(provider) => xasync_begin(async_block, context, identity, identity_name, provider),
        None => E_POINTER,
    }
}

unsafe extern "system" fn th_padding(_this: *mut c_void) -> HResult {
    E_NOTIMPL
}

unsafe extern "system" fn th_async_schedule(
    _this: *mut c_void,
    async_block: *mut XAsyncBlock,
    delay_ms: u32,
) -> HResult {
    xasync_schedule(async_block, delay_ms)
}

unsafe extern "system" fn th_async_complete(
    _this: *mut c_void,
    async_block: *mut XAsyncBlock,
    result: HResult,
    required_size: usize,
) {
    xasync_complete(async_block, result, required_size);
}

unsafe extern "system" fn th_async_get_result(
    _this: *mut c_void,
    async_block: *mut XAsyncBlock,
    identity: *const c_void,
    buffer_size: usize,
    buffer: *mut c_void,
    buffer_used: *mut usize,
) -> HResult {
    xasync_get_result(async_block, identity, buffer_size, buffer, buffer_used)
}

unsafe extern "system" fn th_task_queue_create(
    _this: *mut c_void,
    work_mode: u32,
    completion_mode: u32,
    out: *mut *mut c_void,
) -> HResult {
    task_queue_create(work_mode, completion_mode, out)
}

unsafe extern "system" fn th_task_queue_create_composite(
    _this: *mut c_void,
    work_port: *mut c_void,
    completion_port: *mut c_void,
    out: *mut *mut c_void,
) -> HResult {
    task_queue_create_composite(work_port, completion_port, out)
}

unsafe extern "system" fn th_task_queue_get_port(
    _this: *mut c_void,
    queue: *mut c_void,
    port: u32,
    out: *mut *mut c_void,
) -> HResult {
    task_queue_get_port(queue, port, out)
}

unsafe extern "system" fn th_task_queue_duplicate_handle(
    _this: *mut c_void,
    queue: *mut c_void,
    out: *mut *mut c_void,
) -> HResult {
    task_queue_duplicate_handle(queue, out)
}

unsafe extern "system" fn th_task_queue_dispatch(
    _this: *mut c_void,
    queue: *mut c_void,
    port: u32,
    timeout_ms: u32,
) -> u8 {
    task_queue_dispatch(queue, port, timeout_ms)
}

unsafe extern "system" fn th_task_queue_close_handle(_this: *mut c_void, queue: *mut c_void) {
    task_queue_close_handle(queue);
}

unsafe extern "system" fn th_task_queue_submit_callback(
    _this: *mut c_void,
    queue: *mut c_void,
    port: u32,
    context: *mut c_void,
    callback: Option<XTaskQueueCallback>,
) -> HResult {
    match callback {
        Some(callback) => task_queue_submit_callback(queue, port, context, callback),
        None => E_POINTER,
    }
}

unsafe extern "system" fn th_task_queue_submit_delayed_callback(
    _this: *mut c_void,
    queue: *mut c_void,
    port: u32,
    delay_ms: u32,
    context: *mut c_void,
    callback: Option<XTaskQueueCallback>,
) -> HResult {
    match callback {
        Some(callback) => {
            task_queue_submit_delayed_callback(queue, port, delay_ms, context, callback)
        }
        None => E_POINTER,
    }
}

unsafe extern "system" fn th_task_queue_register_waiter(
    _this: *mut c_void,
    queue: *mut c_void,
    port: u32,
    wait_handle: *mut c_void,
    context: *mut c_void,
    callback: Option<XTaskQueueCallback>,
    token: *mut XTaskQueueRegistrationToken,
) -> HResult {
    match callback {
        Some(callback) => {
            task_queue_register_waiter(queue, port, wait_handle, context, callback, token)
        }
        None => E_POINTER,
    }
}

unsafe extern "system" fn th_task_queue_unregister_waiter(
    _this: *mut c_void,
    queue: *mut c_void,
    token: XTaskQueueRegistrationToken,
) {
    task_queue_unregister_waiter(queue, token);
}

unsafe extern "system" fn th_task_queue_terminate(
    _this: *mut c_void,
    queue: *mut c_void,
    wait: u8,
    context: *mut c_void,
    callback: Option<XTaskQueueTerminatedCallback>,
) -> HResult {
    task_queue_terminate(queue, wait, context, callback)
}

unsafe extern "system" fn th_task_queue_register_monitor(
    _this: *mut c_void,
    queue: *mut c_void,
    context: *mut c_void,
    callback: Option<XTaskQueueMonitorCallback>,
    token: *mut XTaskQueueRegistrationToken,
) -> HResult {
    task_queue_register_monitor(queue, context, callback, token)
}

unsafe extern "system" fn th_task_queue_unregister_monitor(
    _this: *mut c_void,
    queue: *mut c_void,
    token: XTaskQueueRegistrationToken,
) {
    task_queue_unregister_monitor(queue, token);
}

unsafe extern "system" fn th_task_queue_get_current_process_task_queue(
    _this: *mut c_void,
    out: *mut *mut c_void,
) -> u8 {
    task_queue_get_current_process_task_queue(out)
}

unsafe extern "system" fn th_task_queue_set_current_process_task_queue(
    _this: *mut c_void,
    queue: *mut c_void,
) {
    task_queue_set_current_process_task_queue(queue);
}

unsafe extern "system" fn th_thread_set_time_sensitive(
    _this: *mut c_void,
    value: u8,
) -> HResult {
    thread_set_time_sensitive(value)
}

unsafe extern "system" fn th_task_queue_is_empty(
    _this: *mut c_void,
    queue: *mut c_void,
    port: u32,
) -> u8 {
    task_queue_is_empty(queue, port)
}

unsafe extern "system" fn th_thread_assert_not_time_sensitive(_this: *mut c_void) {
    thread_assert_not_time_sensitive();
}

unsafe extern "system" fn th_thread_is_time_sensitive(_this: *mut c_void) -> u8 {
    thread_is_time_sensitive()
}

#[allow(dead_code)]
pub fn interface_pointer() -> *mut c_void {
    (threading_interface() as *const ThreadingInterface)
        .cast_mut()
        .cast()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicI32;

    static ORDER: [AtomicI32; 4] = [
        AtomicI32::new(0),
        AtomicI32::new(0),
        AtomicI32::new(0),
        AtomicI32::new(0),
    ];

    unsafe extern "system" fn provider_double(
        operation: XAsyncOp,
        data: *const XAsyncProviderData,
    ) -> HResult {
        match operation {
            XAsyncOp::Begin => {
                // Complete immediately with a 4-byte result.
                xasync_complete(unsafe { (*data).async_block }, S_OK, 4);
                S_OK
            }
            XAsyncOp::DoWork => S_OK,
            XAsyncOp::GetResult => {
                if unsafe { (*data).buffer_size < 4 } {
                    return E_NOT_SUFFICIENT_BUFFER;
                }
                unsafe { (*data).buffer.cast::<u32>().write(42) };
                S_OK
            }
            XAsyncOp::Cleanup => {
                ORDER[3].store(1, Ordering::SeqCst);
                S_OK
            }
            XAsyncOp::Cancel => S_OK,
        }
    }

    #[test]
    fn task_queue_worker_wakes_for_later_submissions() {
        use std::sync::atomic::{AtomicU32, Ordering};
        static HITS: AtomicU32 = AtomicU32::new(0);
        unsafe extern "system" fn count(_context: *mut c_void, _canceled: u8) {
            HITS.fetch_add(1, Ordering::SeqCst);
        }
        unsafe extern "system" fn record(_context: *mut c_void, _canceled: u8) {
            HITS.fetch_add(1, Ordering::SeqCst);
        }
        HITS.store(0, Ordering::SeqCst);
        let mut queue = ptr::null_mut();
        assert_eq!(task_queue_create(1, 1, &mut queue), S_OK);
        assert_eq!(
            task_queue_submit_callback(queue, XTASKQUEUE_PORT_WORK, ptr::null_mut(), count),
            S_OK
        );
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while HITS.load(Ordering::SeqCst) < 1 && std::time::Instant::now() < deadline {
            thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(HITS.load(Ordering::SeqCst), 1);
        assert_eq!(
            task_queue_submit_callback(queue, XTASKQUEUE_PORT_WORK, ptr::null_mut(), record),
            S_OK
        );
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while HITS.load(Ordering::SeqCst) < 2 && std::time::Instant::now() < deadline {
            thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(HITS.load(Ordering::SeqCst), 2);
        task_queue_close_handle(queue);
    }

    #[test]
    fn async_provider_round_trips_result_and_cleanup() {
        let mut block = XAsyncBlock {
            queue: ptr::null_mut(),
            context: ptr::null_mut(),
            callback: None,
            internal: [0; 4],
        };
        let identity = 7u8;
        assert_eq!(
            xasync_begin(
                &mut block,
                ptr::null_mut(),
                (&identity as *const u8).cast(),
                b"test\0".as_ptr().cast(),
                provider_double,
            ),
            S_OK
        );
        assert_eq!(xasync_get_status(&mut block, 1), S_OK);
        let mut size = 0usize;
        assert_eq!(xasync_get_result_size(&mut block, &mut size), S_OK);
        assert_eq!(size, 4);
        let mut output = 0u32;
        assert_eq!(
            xasync_get_result(
                &mut block,
                (&identity as *const u8).cast(),
                size,
                (&mut output as *mut u32).cast(),
                ptr::null_mut(),
            ),
            S_OK
        );
        assert_eq!(output, 42);
        assert_eq!(ORDER[3].load(Ordering::SeqCst), 1);
    }

    #[cfg(windows)]
    unsafe extern "system" {
        fn CreateEventW(
            attributes: *mut c_void,
            manual_reset: i32,
            initial_state: i32,
            name: *const u16,
        ) -> *mut c_void;
        fn SetEvent(event: *mut c_void) -> i32;
        fn CloseHandle(handle: *mut c_void) -> i32;
    }

    fn wait_until(timeout: Duration, condition: impl Fn() -> bool) -> bool {
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            if condition() {
                return true;
            }
            thread::sleep(Duration::from_millis(5));
        }
        condition()
    }

    #[test]
    fn composite_queue_termination_leaves_sibling_queue_running() {
        static A_HITS: AtomicI32 = AtomicI32::new(0);
        static B_HITS: AtomicI32 = AtomicI32::new(0);
        static TERMINATED: AtomicI32 = AtomicI32::new(0);
        unsafe extern "system" fn count_a(_context: *mut c_void, canceled: u8) {
            A_HITS.fetch_add(if canceled != 0 { 100 } else { 1 }, Ordering::SeqCst);
        }
        unsafe extern "system" fn count_b(_context: *mut c_void, canceled: u8) {
            B_HITS.fetch_add(if canceled != 0 { 100 } else { 1 }, Ordering::SeqCst);
        }
        unsafe extern "system" fn mark_terminated(_context: *mut c_void) {
            TERMINATED.fetch_add(1, Ordering::SeqCst);
        }
        A_HITS.store(0, Ordering::SeqCst);
        B_HITS.store(0, Ordering::SeqCst);
        TERMINATED.store(0, Ordering::SeqCst);

        // Shared work port with independent completion ports, as created for
        // composite queues (for example when a title hosts user callbacks).
        let mut shared = ptr::null_mut();
        let mut completion_owner_a = ptr::null_mut();
        let mut completion_owner_b = ptr::null_mut();
        assert_eq!(task_queue_create(1, 1, &mut shared), S_OK);
        assert_eq!(task_queue_create(1, 1, &mut completion_owner_a), S_OK);
        assert_eq!(task_queue_create(1, 1, &mut completion_owner_b), S_OK);
        let mut work_port = ptr::null_mut();
        let mut completion_a = ptr::null_mut();
        let mut completion_b = ptr::null_mut();
        assert_eq!(
            task_queue_get_port(shared, XTASKQUEUE_PORT_WORK, &mut work_port),
            S_OK
        );
        assert_eq!(
            task_queue_get_port(
                completion_owner_a,
                XTASKQUEUE_PORT_COMPLETION,
                &mut completion_a
            ),
            S_OK
        );
        assert_eq!(
            task_queue_get_port(
                completion_owner_b,
                XTASKQUEUE_PORT_COMPLETION,
                &mut completion_b
            ),
            S_OK
        );
        let mut queue_a = ptr::null_mut();
        let mut queue_b = ptr::null_mut();
        assert_eq!(
            task_queue_create_composite(work_port, completion_a, &mut queue_a),
            S_OK
        );
        assert_eq!(
            task_queue_create_composite(work_port, completion_b, &mut queue_b),
            S_OK
        );

        // A long delayed callback on queue_a must be canceled on terminate,
        // while queue_b's delayed callback still fires on time.
        assert_eq!(
            task_queue_submit_delayed_callback(
                queue_a,
                XTASKQUEUE_PORT_WORK,
                60_000,
                ptr::null_mut(),
                count_a,
            ),
            S_OK
        );
        assert_eq!(
            task_queue_submit_delayed_callback(
                queue_b,
                XTASKQUEUE_PORT_WORK,
                30,
                ptr::null_mut(),
                count_b,
            ),
            S_OK
        );
        let started = Instant::now();
        assert_eq!(
            task_queue_terminate(queue_a, 1, ptr::null_mut(), Some(mark_terminated)),
            S_OK
        );
        assert!(started.elapsed() < Duration::from_secs(5));
        assert_eq!(TERMINATED.load(Ordering::SeqCst), 1);
        assert_eq!(A_HITS.load(Ordering::SeqCst), 100);
        assert_eq!(task_queue_is_empty(queue_a, XTASKQUEUE_PORT_WORK), 1);

        // The sibling queue shares the work port but must remain fully usable.
        assert!(wait_until(Duration::from_secs(2), || {
            B_HITS.load(Ordering::SeqCst) >= 1
        }));
        assert_eq!(B_HITS.load(Ordering::SeqCst), 1);
        assert_eq!(
            task_queue_submit_callback(
                queue_b,
                XTASKQUEUE_PORT_WORK,
                ptr::null_mut(),
                count_b
            ),
            S_OK
        );
        assert!(wait_until(Duration::from_secs(2), || {
            B_HITS.load(Ordering::SeqCst) >= 2
        }));
        assert_eq!(B_HITS.load(Ordering::SeqCst), 2);

        assert_eq!(task_queue_terminate(queue_b, 1, ptr::null_mut(), None), S_OK);
        task_queue_close_handle(queue_a);
        task_queue_close_handle(queue_b);
        task_queue_close_handle(work_port);
        task_queue_close_handle(completion_a);
        task_queue_close_handle(completion_b);
        assert_eq!(task_queue_terminate(shared, 1, ptr::null_mut(), None), S_OK);
        assert_eq!(
            task_queue_terminate(completion_owner_a, 1, ptr::null_mut(), None),
            S_OK
        );
        assert_eq!(
            task_queue_terminate(completion_owner_b, 1, ptr::null_mut(), None),
            S_OK
        );
        task_queue_close_handle(shared);
        task_queue_close_handle(completion_owner_a);
        task_queue_close_handle(completion_owner_b);
    }

    #[cfg(windows)]
    #[test]
    fn waiter_rearms_after_signal_and_unregisters_cleanly() {
        static HITS: AtomicI32 = AtomicI32::new(0);
        unsafe extern "system" fn count_wait(_context: *mut c_void, canceled: u8) {
            HITS.fetch_add(if canceled != 0 { 100 } else { 1 }, Ordering::SeqCst);
        }
        HITS.store(0, Ordering::SeqCst);
        let event = unsafe { CreateEventW(ptr::null_mut(), 0, 0, ptr::null()) };
        assert!(!event.is_null());
        let mut queue = ptr::null_mut();
        assert_eq!(task_queue_create(1, 1, &mut queue), S_OK);

        let mut removed = XTaskQueueRegistrationToken { token: 0 };
        assert_eq!(
            task_queue_register_waiter(
                queue,
                XTASKQUEUE_PORT_COMPLETION,
                event,
                ptr::null_mut(),
                count_wait,
                &mut removed,
            ),
            S_OK
        );
        assert_ne!(removed.token, 0);
        // Unregister before the handle is signaled: no callback may run, and
        // the pending registration account is released.
        task_queue_unregister_waiter(queue, removed);
        assert_eq!(task_queue_is_empty(queue, XTASKQUEUE_PORT_COMPLETION), 1);
        unsafe { SetEvent(event) };
        thread::sleep(Duration::from_millis(150));
        assert_eq!(HITS.load(Ordering::SeqCst), 0);

        // The wait is re-armed: each signal delivers one callback.
        let mut active = XTaskQueueRegistrationToken { token: 0 };
        assert_eq!(
            task_queue_register_waiter(
                queue,
                XTASKQUEUE_PORT_COMPLETION,
                event,
                ptr::null_mut(),
                count_wait,
                &mut active,
            ),
            S_OK
        );
        for expected in 1..=2 {
            unsafe { SetEvent(event) };
            assert!(wait_until(Duration::from_secs(2), || {
                HITS.load(Ordering::SeqCst) == expected
            }));
            assert_eq!(HITS.load(Ordering::SeqCst), expected);
        }
        task_queue_unregister_waiter(queue, active);
        // The hook may already hold one signal from the re-arm loop; drain it
        // before asserting that unregistered waits stay silent.
        thread::sleep(Duration::from_millis(120));
        let settled = HITS.load(Ordering::SeqCst);
        unsafe { SetEvent(event) };
        thread::sleep(Duration::from_millis(150));
        assert_eq!(HITS.load(Ordering::SeqCst), settled);
        assert_eq!(task_queue_is_empty(queue, XTASKQUEUE_PORT_COMPLETION), 1);

        unsafe { CloseHandle(event) };
        task_queue_close_handle(queue);
    }

    #[cfg(windows)]
    #[test]
    fn terminating_a_queue_cancels_registered_waiters() {
        static HITS: AtomicI32 = AtomicI32::new(0);
        unsafe extern "system" fn count_wait(_context: *mut c_void, canceled: u8) {
            HITS.fetch_add(if canceled != 0 { 100 } else { 1 }, Ordering::SeqCst);
        }
        HITS.store(0, Ordering::SeqCst);
        let event = unsafe { CreateEventW(ptr::null_mut(), 0, 0, ptr::null()) };
        assert!(!event.is_null());
        let mut queue = ptr::null_mut();
        assert_eq!(task_queue_create(1, 1, &mut queue), S_OK);
        let mut token = XTaskQueueRegistrationToken { token: 0 };
        assert_eq!(
            task_queue_register_waiter(
                queue,
                XTASKQUEUE_PORT_COMPLETION,
                event,
                ptr::null_mut(),
                count_wait,
                &mut token,
            ),
            S_OK
        );
        let started = Instant::now();
        assert_eq!(task_queue_terminate(queue, 1, ptr::null_mut(), None), S_OK);
        assert!(started.elapsed() < Duration::from_secs(5));
        assert_eq!(HITS.load(Ordering::SeqCst), 100);
        assert_eq!(task_queue_is_empty(queue, XTASKQUEUE_PORT_COMPLETION), 1);
        unsafe { CloseHandle(event) };
        task_queue_close_handle(queue);
    }

    #[test]
    fn delayed_callbacks_fire_in_deadline_order() {
        static ORDER: Mutex<Vec<usize>> = Mutex::new(Vec::new());
        unsafe extern "system" fn record(context: *mut c_void, canceled: u8) {
            assert_eq!(canceled, 0);
            ORDER
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .push(context as usize);
        }
        ORDER.lock().unwrap_or_else(|error| error.into_inner()).clear();
        let mut queue = ptr::null_mut();
        assert_eq!(task_queue_create(1, 1, &mut queue), S_OK);
        // Submit the latest deadline first; the timer must still order them.
        for (delay, marker) in [(120u32, 3usize), (40, 1), (80, 2)] {
            assert_eq!(
                task_queue_submit_delayed_callback(
                    queue,
                    XTASKQUEUE_PORT_WORK,
                    delay,
                    marker as *mut c_void,
                    record,
                ),
                S_OK
            );
        }
        assert!(wait_until(Duration::from_secs(3), || {
            ORDER
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .len()
                == 3
        }));
        assert_eq!(
            *ORDER.lock().unwrap_or_else(|error| error.into_inner()),
            vec![1, 2, 3]
        );
        task_queue_close_handle(queue);
    }

    #[test]
    fn terminating_a_queue_cancels_pending_delayed_callbacks_promptly() {
        static HITS: AtomicI32 = AtomicI32::new(0);
        unsafe extern "system" fn delayed(_context: *mut c_void, canceled: u8) {
            HITS.fetch_add(if canceled != 0 { 10 } else { 1 }, Ordering::SeqCst);
        }
        unsafe extern "system" fn terminated(_context: *mut c_void) {
            HITS.fetch_add(100, Ordering::SeqCst);
        }
        HITS.store(0, Ordering::SeqCst);
        let mut queue = ptr::null_mut();
        assert_eq!(task_queue_create(1, 1, &mut queue), S_OK);
        assert_eq!(
            task_queue_submit_delayed_callback(
                queue,
                XTASKQUEUE_PORT_WORK,
                60_000,
                ptr::null_mut(),
                delayed,
            ),
            S_OK
        );
        let started = Instant::now();
        assert_eq!(
            task_queue_terminate(queue, 1, ptr::null_mut(), Some(terminated)),
            S_OK
        );
        assert!(started.elapsed() < Duration::from_secs(5));
        assert_eq!(HITS.load(Ordering::SeqCst), 110);
        assert_eq!(task_queue_is_empty(queue, XTASKQUEUE_PORT_WORK), 1);
        task_queue_close_handle(queue);
    }

    #[test]
    fn zero_size_completion_cleans_up_and_allows_block_reuse() {
        static CLEANUPS: AtomicI32 = AtomicI32::new(0);
        unsafe extern "system" fn provider_zero(
            operation: XAsyncOp,
            data: *const XAsyncProviderData,
        ) -> HResult {
            match operation {
                XAsyncOp::Begin => {
                    xasync_complete(unsafe { (*data).async_block }, S_OK, 0);
                    S_OK
                }
                XAsyncOp::Cleanup => {
                    CLEANUPS.fetch_add(1, Ordering::SeqCst);
                    S_OK
                }
                _ => S_OK,
            }
        }
        CLEANUPS.store(0, Ordering::SeqCst);
        let mut block = XAsyncBlock {
            queue: ptr::null_mut(),
            context: ptr::null_mut(),
            callback: None,
            internal: [0; 4],
        };
        let identity = 9u8;
        for expected_cleanups in 1..=2 {
            assert_eq!(
                xasync_begin(
                    &mut block,
                    ptr::null_mut(),
                    (&identity as *const u8).cast(),
                    b"zero\0".as_ptr().cast(),
                    provider_zero,
                ),
                S_OK
            );
            assert_eq!(xasync_get_status(&mut block, 0), S_OK);
            assert_eq!(CLEANUPS.load(Ordering::SeqCst), expected_cleanups);
            assert_eq!(read_signature(&mut block), SIGNATURE_COMPLETED);
        }
    }
}
