// SPDX-License-Identifier: GPL-3.0-only
//! Title license requests answered by the launcher through BLoader.
//!
//! Minecraft signs in and then asks the Store which of its products the
//! account owns (`XStoreQueryGameLicenseAsync`, vtable slot 28) and for the
//! signed license token its own services verify (`XStoreQueryLicenseTokenAsync`,
//! vtable slot 43). Both answers must come from Microsoft: a license token is
//! a Microsoft-signed JWT whose payload names the entitled products, and the
//! game's services check the signature, so nothing this runtime makes up could
//! stand in for one.
//!
//! Minting the token takes the player's Store credentials, which stay inside
//! the launcher process. Queries travel out through the loader-registered
//! in-process forwarder (xstore_forward.rs) — the same loader-handoff pattern
//! as the session credentials — and the launcher asks Microsoft's licensing
//! service; the signed token, or the error, comes back the same way. Requests
//! are matched by an identifier this side generates; nothing is written to
//! disk, the environment or the registry, and tokens are held only for the
//! duration of the pending query.

use core::ffi::c_void;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use crate::abi::{HResult, XAsyncBlock, XAsyncOp, XAsyncProviderData};
use crate::log;

/// Minimum poll interval while waiting for the launcher's answer. The queue
/// may be the title's own, so the wait is spread over delayed callbacks
/// instead of holding the queue in one blocking call.
const POLL_INTERVAL_MS: u32 = 100;
/// Total wait budget. A title that gives up and a launcher that never answers
/// both end the query; the launcher's own licensing round trip normally takes
/// well under a second.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(90);
/// Bound for one license token; Microsoft's JWTs for Minecraft stay far below.
pub const MAX_ANSWER_BYTES: usize = 1024 * 1024;
/// Bound for the number of products a title may ask about in one query.
pub const MAX_PRODUCTS: usize = 256;
/// Bound for one Store product identifier.
pub const MAX_PRODUCT_ID_BYTES: usize = 64;
/// Bound for the title's custom developer string.
pub const MAX_CUSTOM_STRING_BYTES: usize = 64 * 1024;

const REQUEST_KIND_GAME_LICENSE: &str = "game-license";
const REQUEST_KIND_LICENSE_TOKEN: &str = "license-token";

/// One pending license query: the document sent to the launcher and the slot
/// where the answer lands.
struct PendingQuery {
    request_json: Vec<u8>,
    answer: Mutex<QueryOutcome>,
    deadline: Instant,
    canceled: AtomicBool,
}

enum QueryOutcome {
    Waiting,
    Answered(Result<Vec<u8>, HResult>),
}

#[derive(Clone)]
struct QueryRef(Arc<PendingQuery>);

static PENDING: OnceLock<Mutex<HashMap<u64, QueryRef>>> = OnceLock::new();
static SEQUENCE: AtomicU64 = AtomicU64::new(1);
/// Set once the launcher channel is known to be available (BLoader forwarded
/// a session and kept the connection open). Without it queries fail at once,
/// like a store that cannot be reached.
static CHANNEL_AVAILABLE: AtomicBool = AtomicBool::new(false);

fn pending_map() -> &'static Mutex<HashMap<u64, QueryRef>> {
    PENDING.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Marks the launcher channel as usable. Called when the host session arrives
/// over the loader connection that stays open for license traffic.
pub fn set_channel_available() {
    CHANNEL_AVAILABLE.store(true, Ordering::Release);
    log::info("launcher license channel is available");
}

/// Marks the channel as gone (the loader connection dropped or the session was
/// replaced by a direct stdin delivery without the loader). New queries fail;
/// pending ones time out on their own deadline.
pub fn set_channel_unavailable() {
    CHANNEL_AVAILABLE.store(false, Ordering::Release);
}

pub fn channel_available() -> bool {
    CHANNEL_AVAILABLE.load(Ordering::Acquire)
}

/// Validates the caller-supplied product identifiers the title passed to
/// XStoreQueryLicenseTokenAsync. Store IDs are alphanumeric.
fn is_product_id(value: &[u8]) -> bool {
    !value.is_empty()
        && value.len() <= MAX_PRODUCT_ID_BYTES
        && value
            .iter()
            .all(|byte| byte.is_ascii_alphanumeric())
}

/// Builds the request document forwarded to the launcher. The JSON mirrors
/// the fields Microsoft's licensing service needs; the launcher never sees
/// anything beyond what the title itself supplied plus this runtime's
/// session context (the launcher already owns that context).
fn build_request(
    kind: &str,
    products: &[&[u8]],
    custom_developer_string: &[u8],
) -> Result<Vec<u8>, HResult> {
    let mut product_array = String::from("[");
    for (index, product) in products.iter().enumerate() {
        let product = core::str::from_utf8(product).map_err(|_| crate::abi::E_INVALIDARG)?;
        if index > 0 {
            product_array.push(',');
        }
        product_array.push('"');
        product_array.push_str(product);
        product_array.push('"');
    }
    product_array.push(']');
    let custom =
        core::str::from_utf8(custom_developer_string).map_err(|_| crate::abi::E_INVALIDARG)?;
    // The custom developer string is title-supplied free text; escape it as a
    // JSON string without relying on serde's Value indirection.
    let mut escaped = String::with_capacity(custom.len());
    for character in custom.chars() {
        match character {
            '"' => escaped.push_str("\\\""),
            '\\' => escaped.push_str("\\\\"),
            '\n' => escaped.push_str("\\n"),
            '\r' => escaped.push_str("\\r"),
            '\t' => escaped.push_str("\\t"),
            c if (c as u32) < 0x20 => escaped.push_str(&format!("\\u{:04x}", c as u32)),
            c => escaped.push(c),
        }
    }
    Ok(format!(
        "{{\"kind\":\"{kind}\",\"products\":{product_array},\"custom_developer_string\":\"{escaped}\"}}"
    )
    .into_bytes())
}

enum Started {
    /// Query registered; the provider polls for the answer.
    Pending(Arc<PendingQuery>),
    /// Immediate failure (no channel, invalid arguments already rejected).
    Failed(HResult),
}

fn begin_query(kind: &str, products: &[&[u8]], custom: &[u8]) -> Started {
    if !channel_available() {
        log::warn(&format!(
            "no launcher license channel available, failing the {kind} query"
        ));
        return Started::Failed(crate::abi::E_FAIL);
    }
    let request_json = match build_request(kind, products, custom) {
        Ok(document) => document,
        Err(status) => return Started::Failed(status),
    };
    let query = Arc::new(PendingQuery {
        request_json,
        answer: Mutex::new(QueryOutcome::Waiting),
        deadline: Instant::now() + ANSWER_TIMEOUT,
        canceled: AtomicBool::new(false),
    });
    let id = SEQUENCE.fetch_add(1, Ordering::Relaxed);
    pending_map()
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .insert(id, QueryRef(query.clone()));
    // Hand the request to the loader connection. A failure fails the query at
    // once instead of burning the whole timeout on a broken channel.
    if let Err(error) = crate::xstore::forward::submit_license_request(id, &query.request_json) {
        log::warn(&format!(
            "could not hand the {kind} query to the launcher | reason={error}"
        ));
        pending_map()
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .remove(&id);
        return Started::Failed(crate::abi::E_FAIL);
    }
    Started::Pending(query)
}

/// Called by the host-link reader when the launcher's answer frame arrives.
/// `payload` is the raw license token (or empty for a denied query); `status`
/// carries S_OK or the launcher-reported failure.
pub fn receive_answer(id: u64, status: HResult, payload: &[u8]) {
    let query = {
        let mut map = pending_map()
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        map.remove(&id)
    };
    let Some(QueryRef(query)) = query else {
        return;
    };
    let outcome = if status < 0 {
        QueryOutcome::Answered(Err(status))
    } else if payload.len() > MAX_ANSWER_BYTES {
        QueryOutcome::Answered(Err(crate::abi::E_FAIL))
    } else {
        QueryOutcome::Answered(Ok(payload.to_vec()))
    };
    *query
        .answer
        .lock()
        .unwrap_or_else(|error| error.into_inner()) = outcome;
}

// ---------------------------------------------------------------------------
// XAsync provider shared by both query kinds
// ---------------------------------------------------------------------------

struct ProviderContext {
    id: u64,
    query: Arc<PendingQuery>,
    token: Mutex<Option<Vec<u8>>>,
    size: Mutex<usize>,
}

static PROVIDER_IDENTITY: u8 = 0x4C; // 'L'

unsafe extern "system" fn license_provider(
    operation: XAsyncOp,
    provider_data: *const XAsyncProviderData,
) -> HResult {
    if provider_data.is_null() {
        return crate::abi::E_POINTER;
    }
    let data = unsafe { &*provider_data };
    // SAFETY: the queue stores the context pointer given to xasync_begin.
    let context = unsafe { &*(data.context as *const ProviderContext) };
    match operation {
        XAsyncOp::Begin => unsafe { crate::xasync::schedule(data.async_block, 0) },
        XAsyncOp::DoWork => {
            if context.query.canceled.load(Ordering::Acquire) {
                return crate::abi::E_ABORT;
            }
            let outcome = {
                let guard = context
                    .query
                    .answer
                    .lock()
                    .unwrap_or_else(|error| error.into_inner());
                match &*guard {
                    QueryOutcome::Waiting => {
                        if Instant::now() >= context.query.deadline {
                            Some(Err(crate::abi::E_FAIL))
                        } else {
                            None
                        }
                    }
                    QueryOutcome::Answered(result) => Some(match result {
                        Ok(token) => Ok(token.clone()),
                        Err(status) => Err(*status),
                    }),
                }
            };
            match outcome {
                None => {
                    // No answer yet: come back later instead of holding the
                    // title's queue while the launcher asks Microsoft.
                    unsafe {
                        crate::xasync::schedule(data.async_block, POLL_INTERVAL_MS)
                    }
                }
                Some(Ok(token)) => {
                    *context
                        .token
                        .lock()
                        .unwrap_or_else(|error| error.into_inner()) = Some(token);
                    let size = context
                        .token
                        .lock()
                        .unwrap_or_else(|error| error.into_inner())
                        .as_ref()
                        .map(|token| token.len() + 1)
                        .unwrap_or(1);
                    *context.size.lock().unwrap_or_else(|error| error.into_inner()) = size;
                    unsafe { crate::xasync::complete(data.async_block, crate::abi::S_OK, size) };
                    crate::abi::S_OK
                }
                Some(Err(status)) => {
                    log::warn(&format!(
                        "license query for {} ended without an answer | status=0x{:08X}",
                        context.id, status as u32
                    ));
                    unsafe { crate::xasync::complete(data.async_block, status, 0) };
                    status
                }
            }
        }
        XAsyncOp::GetResult => {
            let token = context
                .token
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .clone();
            let Some(token) = token else {
                return crate::abi::E_NOT_SUFFICIENT_BUFFER;
            };
            let size = token.len() + 1;
            if data.buffer.is_null() || data.buffer_size < size {
                return crate::abi::E_NOT_SUFFICIENT_BUFFER;
            }
            // SAFETY: the caller-owned buffer covers at least `size` bytes.
            unsafe {
                core::ptr::copy_nonoverlapping(token.as_ptr(), data.buffer.cast::<u8>(), size);
            }
            crate::abi::S_OK
        }
        XAsyncOp::Cancel => {
            context.query.canceled.store(true, Ordering::Release);
            crate::abi::S_OK
        }
        XAsyncOp::Cleanup => {
            pending_map()
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .remove(&context.id);
            // SAFETY: Cleanup runs exactly once per query; the boxed context
            // was created in begin_license_query and has no other owner.
            unsafe { drop(Box::from_raw(data.context.cast::<ProviderContext>())) };
            crate::abi::S_OK
        }
    }
}

/// Begins a game-license query (slot 28). The launcher answers with a JSON
/// document describing the account's real license for the running title.
pub unsafe fn begin_game_license_query(async_block: *mut XAsyncBlock) -> HResult {
    if async_block.is_null() {
        return crate::abi::E_POINTER;
    }
    // The game-license query carries no parameters of its own: the launcher
    // resolves it against the title it launched.
    match begin_query(REQUEST_KIND_GAME_LICENSE, &[], &[]) {
        Started::Failed(status) => status,
        Started::Pending(query) => register_provider(async_block, query),
    }
}

/// Begins a license-token query (slot 43) with the title's product IDs and
/// its custom developer string, both forwarded verbatim.
pub unsafe fn begin_license_token_query(
    async_block: *mut XAsyncBlock,
    products: *const *const core::ffi::c_char,
    product_count: usize,
    custom_developer_string: *const core::ffi::c_char,
) -> HResult {
    if async_block.is_null() || products.is_null() || product_count == 0 {
        return crate::abi::E_POINTER;
    }
    if product_count > MAX_PRODUCTS || custom_developer_string.is_null() {
        return crate::abi::E_INVALIDARG;
    }
    let mut product_ids: Vec<&[u8]> = Vec::with_capacity(product_count);
    for index in 0..product_count {
        // SAFETY: the title supplies an array of `product_count` pointers to
        // NUL-terminated product identifiers.
        let pointer = unsafe { *products.add(index) };
        if pointer.is_null() {
            return crate::abi::E_INVALIDARG;
        }
        // SAFETY: the title promises NUL-terminated product identifiers.
        let value = unsafe { core::ffi::CStr::from_ptr(pointer) }.to_bytes();
        if !is_product_id(value) {
            return crate::abi::E_INVALIDARG;
        }
        product_ids.push(value);
    }
    // SAFETY: the title promises a NUL-terminated custom developer string.
    let custom = unsafe { core::ffi::CStr::from_ptr(custom_developer_string) }.to_bytes();
    if custom.is_empty() || custom.len() > MAX_CUSTOM_STRING_BYTES {
        return crate::abi::E_INVALIDARG;
    }
    match begin_query(
        REQUEST_KIND_LICENSE_TOKEN,
        &product_ids,
        custom,
    ) {
        Started::Failed(status) => status,
        Started::Pending(query) => register_provider(async_block, query),
    }
}

/// Registers the shared provider on the caller's async block.
unsafe fn register_provider(async_block: *mut XAsyncBlock, query: Arc<PendingQuery>) -> HResult {
    let id = SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let context = Box::into_raw(Box::new(ProviderContext {
        id,
        query,
        token: Mutex::new(None),
        size: Mutex::new(0),
    }));
    let result = unsafe {
        crate::xasync::begin(
            async_block,
            context.cast(),
            (&PROVIDER_IDENTITY as *const u8).cast(),
            b"BMCBLLicenseQuery\0".as_ptr().cast(),
            license_provider,
        )
    };
    if result < 0 {
        // SAFETY: registration failed, so the boxed context has no other owner.
        let owned = unsafe { Box::from_raw(context) };
        pending_map()
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .remove(&owned.id);
        drop(owned);
    }
    result
}

/// Result-size callback shared with the XStore vtable (slot 44).
pub unsafe fn result_size(async_block: *mut XAsyncBlock, size: *mut usize) -> HResult {
    if size.is_null() {
        return crate::abi::E_POINTER;
    }
    unsafe { crate::xasync::get_result_size(async_block, size) }
}

/// Result callback shared with the XStore vtable (slot 45).
pub unsafe fn result(
    async_block: *mut XAsyncBlock,
    size: usize,
    buffer: *mut core::ffi::c_char,
) -> HResult {
    if buffer.is_null() {
        return crate::abi::E_POINTER;
    }
    let mut used = 0usize;
    unsafe {
        crate::xasync::get_result(
            async_block,
            (&PROVIDER_IDENTITY as *const u8).cast(),
            size,
            buffer.cast(),
            &mut used,
        )
    }
}

/// Result callback for the game-license query (slot 29). The launcher's
/// answer document is copied into the caller's buffer; the caller owns it.
pub unsafe fn game_license_result(
    async_block: *mut XAsyncBlock,
    size: usize,
    buffer: *mut c_void,
) -> HResult {
    if buffer.is_null() {
        return crate::abi::E_POINTER;
    }
    let mut used = 0usize;
    unsafe {
        crate::xasync::get_result(
            async_block,
            (&PROVIDER_IDENTITY as *const u8).cast(),
            size,
            buffer,
            &mut used,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn product_ids_accept_store_identifiers_only() {
        assert!(is_product_id(b"9MS4LC3GQV17"));
        assert!(is_product_id(b"9NBLGGH2JHXJ"));
        assert!(!is_product_id(b""));
        assert!(!is_product_id(b"with space"));
        assert!(!is_product_id(&[0u8; 65]));
    }

    #[test]
    fn request_documents_escape_the_developer_string() {
        let document = build_request(
            REQUEST_KIND_LICENSE_TOKEN,
            &[b"9MS4LC3GQV17"],
            br#"quote" newline
 tab"#,
        )
        .unwrap();
        let text = String::from_utf8(document).unwrap();
        // The single input quote is escaped; the newline becomes its
        // two-character JSON escape.
        assert!(text.contains(r#"quote\""#));
        assert!(text.contains(r#"newline\n"#));
        assert!(text.contains("9MS4LC3GQV17"));
        assert!(text.starts_with(r#"{"kind":"license-token""#));
        // Round-trip through serde to prove the document is valid JSON.
        let parsed: serde_json::Value = serde_json::from_slice(&text.into_bytes()).unwrap();
        assert_eq!(parsed["custom_developer_string"], "quote\" newline\n tab");
        assert_eq!(parsed["products"][0], "9MS4LC3GQV17");
    }

    #[test]
    fn queries_without_a_channel_fail_immediately() {
        set_channel_unavailable();
        let started = begin_query(REQUEST_KIND_GAME_LICENSE, &[], &[]);
        assert!(matches!(started, Started::Failed(crate::abi::E_FAIL)));
    }
}
