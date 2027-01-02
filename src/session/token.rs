// SPDX-License-Identifier: GPL-3.0-only
//! XUserGetTokenAndSignature implementation for the Rust runtime.

use core::ffi::{c_char, c_void};
use std::ffi::CStr;
use std::mem;
use std::ptr;
use std::sync::Arc;
use zeroize::{Zeroize, Zeroizing};

use crate::abi::{
    E_FAIL, E_INVALIDARG, E_NOT_SUFFICIENT_BUFFER, E_POINTER, HResult, S_OK, TokenData,
    TokenHeader, TokenUtf16Data, TokenUtf16Header, XAsyncBlock, XAsyncOp, XAsyncProviderData,
    XUserHandle,
};
use crate::log;
use crate::session::{request_target_from_url, url_host};
use crate::session::state;
use crate::xasync;
use crate::xuser;

const TOKEN_OPTIONS_MASK: u32 = 0x03;
const MAX_METHOD_LENGTH: usize = 32;
const MAX_URL_LENGTH: usize = 32 * 1024;
const MAX_HEADER_COUNT: usize = 128;
const MAX_HEADER_NAME_LENGTH: usize = 256;
const MAX_HEADER_VALUE_LENGTH: usize = 32 * 1024;
const MAX_REQUEST_BODY_SIZE: usize = 64 * 1024 * 1024;
const MAX_UTF16_INPUT_UNITS: usize = 32 * 1024;
const DEFAULT_XBOX_MAX_BODY_BYTES: usize = 8 * 1024;
const FULL_BODY_MAX_BYTES: usize = 0x7FFF_FFFF;
const TOKEN_NAME_ANSI: &[u8] = b"XUserGetTokenAndSignatureAsync\0";
const TOKEN_NAME_UTF16: &[u8] = b"XUserGetTokenAndSignatureUtf16Async\0";
static TOKEN_IDENTITY_ANSI: u8 = 0x41;
static TOKEN_IDENTITY_UTF16: u8 = 0x57;

#[derive(Clone, Debug, PartialEq, Eq)]
struct RequestHeader {
    name: String,
    value: String,
}

struct SigningPolicy {
    version: u32,
    max_body_bytes: usize,
    extra_header_names: Vec<String>,
}

impl SigningPolicy {
    fn xbox_default() -> Self {
        Self {
            version: 1,
            max_body_bytes: DEFAULT_XBOX_MAX_BODY_BYTES,
            extra_header_names: Vec::new(),
        }
    }

    fn xbox_full_body() -> Self {
        Self {
            version: 1,
            max_body_bytes: FULL_BODY_MAX_BYTES,
            extra_header_names: Vec::new(),
        }
    }

    fn xbox_dpop() -> Self {
        Self {
            version: 2,
            max_body_bytes: 0,
            extra_header_names: Vec::new(),
        }
    }

    fn caller_headers(headers: &[RequestHeader]) -> Self {
        let mut names: Vec<String> = Vec::new();
        for header in headers {
            if is_transport_or_auth_header(&header.name)
                || names.iter().any(|name| name.eq_ignore_ascii_case(&header.name))
            {
                continue;
            }
            names.push(header.name.clone());
        }
        Self {
            version: 1,
            max_body_bytes: FULL_BODY_MAX_BYTES,
            extra_header_names: names,
        }
    }
}

struct TokenContext {
    identity: Arc<crate::session::Session>,
    utf16: bool,
    method: String,
    url: String,
    request_target: String,
    policy_version: u32,
    policy_header_values: Vec<String>,
    max_body_bytes: usize,
    body: Vec<u8>,
    authorization: Vec<u8>,
    authorization_utf16: Vec<u16>,
    signature: Vec<u8>,
    signature_utf16: Vec<u16>,
    prepared: bool,
    force_refresh: bool,
}

impl TokenContext {
    fn new(
        user: XUserHandle,
        method: &str,
        url: &str,
        headers: Vec<RequestHeader>,
        body: &[u8],
        utf16: bool,
        force_refresh: bool,
    ) -> Result<Self, HResult> {
        let session = xuser::session_for_user(user).ok_or(E_INVALIDARG)?;
        let request_target = request_target_from_url(url).ok_or(E_INVALIDARG)?;
        let policy = signing_policy_for_url(url, &headers);
        let policy_header_values =
            select_policy_header_values(&headers, &policy.extra_header_names);
        Ok(Self {
            identity: session,
            utf16,
            method: method.to_ascii_uppercase(),
            url: url.to_string(),
            request_target,
            policy_version: policy.version,
            policy_header_values,
            max_body_bytes: policy.max_body_bytes,
            body: body.to_vec(),
            authorization: Vec::new(),
            authorization_utf16: Vec::new(),
            signature: Vec::new(),
            signature_utf16: Vec::new(),
            prepared: false,
            force_refresh,
        })
    }

    fn prepare(&mut self) -> Result<(), HResult> {
        if state::session().is_none_or(|current| !Arc::ptr_eq(&current, &self.identity)) {
            return Err(E_FAIL);
        }
        if self.prepared {
            return Ok(());
        }
        let relying_party = crate::session::relying_party_for_url(&self.url);
        let token = crate::session::refresh::ensure_fresh_token(
            &self.identity,
            relying_party,
            self.force_refresh,
        )?;
        let authorization_text = Zeroizing::new(format!(
            "XBL3.0 x={};{}",
            token.user_hash, token.token
        ));
        let mut authorization_buffer = authorization_text.as_bytes().to_vec();
        authorization_buffer.push(0);
        let mut authorization_utf16 = authorization_text.encode_utf16().collect::<Vec<_>>();
        authorization_utf16.push(0);
        let policy_header_values = self
            .policy_header_values
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>();
        let body_to_sign = &self.body[..self.body.len().min(self.max_body_bytes)];
        let signature_text = Zeroizing::new(
            self.identity.signing_key.sign_request(
                self.policy_version,
                &self.method,
                &self.request_target,
                authorization_text.as_str(),
                &policy_header_values,
                body_to_sign,
            )?,
        );
        self.authorization = authorization_buffer;
        self.authorization_utf16 = authorization_utf16;
        self.body.zeroize();
        self.body.clear();
        self.policy_header_values.zeroize();
        self.policy_header_values.clear();
        self.signature = signature_text.as_bytes().to_vec();
        self.signature.push(0);
        self.signature_utf16 = signature_text.encode_utf16().collect();
        self.signature_utf16.push(0);
        self.prepared = true;
        Ok(())
    }

    fn required_size(&self) -> Option<usize> {
        if !self.prepared {
            return None;
        }
        if self.utf16 {
            self.authorization_utf16
                .len()
                .checked_add(self.signature_utf16.len())?
                .checked_mul(mem::size_of::<u16>())?
                .checked_add(mem::size_of::<TokenUtf16Data>())
        } else {
            self.authorization
                .len()
                .checked_add(self.signature.len())?
                .checked_add(mem::size_of::<TokenData>())
        }
    }
}

impl Drop for TokenContext {
    fn drop(&mut self) {
        self.body.zeroize();
        self.policy_header_values.zeroize();
        self.authorization.zeroize();
        self.authorization_utf16.zeroize();
        self.signature.zeroize();
        self.signature_utf16.zeroize();
    }
}

/// One-time startup timing marker: the first request the title signs marks
/// the end of the runtime's own startup work.
fn log_first_token(host: &str) {
    static LOGGED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if LOGGED.swap(true, std::sync::atomic::Ordering::AcqRel) {
        return;
    }
    log::info(&format!(
        "first token request served | host={host} | since_init_ms={}",
        crate::runtime::startup_elapsed_ms()
            .map_or_else(|| "n/a".to_string(), |value| value.to_string())
    ));
}

fn token_identity(utf16: bool) -> *const c_void {
    if utf16 {
        (&TOKEN_IDENTITY_UTF16 as *const u8).cast()
    } else {
        (&TOKEN_IDENTITY_ANSI as *const u8).cast()
    }
}

fn token_name(utf16: bool) -> *const c_char {
    if utf16 {
        TOKEN_NAME_UTF16.as_ptr().cast()
    } else {
        TOKEN_NAME_ANSI.as_ptr().cast()
    }
}

unsafe extern "system" fn token_provider(
    operation: XAsyncOp,
    provider_data: *const XAsyncProviderData,
) -> HResult {
    if provider_data.is_null() {
        return E_POINTER;
    }
    let provider_data = unsafe { &*provider_data };
    let context = provider_data.context.cast::<TokenContext>();
    if context.is_null() {
        return E_POINTER;
    }
    match operation {
        XAsyncOp::Begin => unsafe { xasync::schedule(provider_data.async_block, 0) },
        XAsyncOp::DoWork => {
            let context = unsafe { &mut *context };
            let host = url_host(&context.url).unwrap_or_default();
            let is_presence_update = host == "userpresence.xboxlive.com"
                && context.method == "POST"
                && context.request_target.ends_with("/titles/current");
            // Signing consumes the request body; keep the title's presence
            // record for the follow-up confirmation.
            let presence_body = is_presence_update.then(|| context.body.clone());
            let completion = context
                .prepare()
                .and_then(|()| context.required_size().ok_or(E_FAIL));
            if completion.is_ok() {
                log_first_token(&host);
            }
            if completion.is_ok()
                && let Some(body) = presence_body
            {
                crate::session::lifecycle::ensure_crash_hooks();
                crate::session::refresh::record_presence_update(body);
            }
            match completion {
                Ok(required_size) => unsafe {
                    xasync::complete(provider_data.async_block, S_OK, required_size)
                },
                Err(error) => unsafe { xasync::complete(provider_data.async_block, error, 0) },
            }
            S_OK
        }
        XAsyncOp::GetResult => {
            let context = unsafe { &*context };
            if state::session().is_none_or(|current| !Arc::ptr_eq(&current, &context.identity)) {
                return E_FAIL;
            }
            let Some(required_size) = context.required_size() else {
                return E_FAIL;
            };
            if provider_data.buffer.is_null() || provider_data.buffer_size < required_size {
                return E_NOT_SUFFICIENT_BUFFER;
            }
            if context.utf16 {
                let data = provider_data.buffer.cast::<TokenUtf16Data>();
                let token = unsafe { data.add(1).cast::<u16>() };
                let signature = unsafe { token.add(context.authorization_utf16.len()) };
                unsafe {
                    ptr::copy_nonoverlapping(
                        context.authorization_utf16.as_ptr(),
                        token,
                        context.authorization_utf16.len(),
                    );
                    ptr::copy_nonoverlapping(
                        context.signature_utf16.as_ptr(),
                        signature,
                        context.signature_utf16.len(),
                    );
                    data.write(TokenUtf16Data {
                        token_count: context.authorization_utf16.len().saturating_sub(1),
                        signature_count: context.signature_utf16.len().saturating_sub(1),
                        token,
                        signature,
                    });
                }
            } else {
                let data = provider_data.buffer.cast::<TokenData>();
                let token = unsafe { data.add(1).cast::<u8>() };
                let signature = unsafe { token.add(context.authorization.len()) };
                unsafe {
                    ptr::copy_nonoverlapping(
                        context.authorization.as_ptr(),
                        token,
                        context.authorization.len(),
                    );
                    ptr::copy_nonoverlapping(
                        context.signature.as_ptr(),
                        signature,
                        context.signature.len(),
                    );
                    data.write(TokenData {
                        token_size: context.authorization.len().saturating_sub(1),
                        signature_size: context.signature.len().saturating_sub(1),
                        token: token.cast(),
                        signature: signature.cast(),
                    });
                }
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


unsafe fn begin_token_request(
    user: XUserHandle,
    options: u32,
    method: &str,
    url: &str,
    headers: Vec<RequestHeader>,
    body_size: usize,
    body: *const c_void,
    async_block: *mut XAsyncBlock,
    utf16: bool,
) -> HResult {
    if user.is_null() || async_block.is_null() || (body_size != 0 && body.is_null()) {
        return E_POINTER;
    }
    if options & !TOKEN_OPTIONS_MASK != 0
        || method.is_empty()
        || method.len() > MAX_METHOD_LENGTH
        || !method.is_ascii()
        || url.is_empty()
        || url.len() > MAX_URL_LENGTH
        || !url.is_ascii()
        || body_size > MAX_REQUEST_BODY_SIZE
    {
        return E_INVALIDARG;
    }
    let body = if body_size == 0 {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(body.cast::<u8>(), body_size) }
    };
    let force_refresh = options & 0x01 != 0;
    let context = match TokenContext::new(user, method, url, headers, body, utf16, force_refresh) {
        Ok(context) => Box::into_raw(Box::new(context)),
        Err(error) => return error,
    };
    let result = unsafe {
        xasync::begin(
            async_block,
            context.cast(),
            token_identity(utf16),
            token_name(utf16),
            token_provider,
        )
    };
    if result < 0 {
        unsafe { drop(Box::from_raw(context)) };
    }
    result
}

pub unsafe extern "system" fn get_token_and_signature_async(
    _interface: *mut c_void,
    user: XUserHandle,
    options: u32,
    method: *const c_char,
    url: *const c_char,
    header_count: usize,
    headers: *const TokenHeader,
    body_size: usize,
    body: *const c_void,
    async_block: *mut XAsyncBlock,
) -> HResult {
    if method.is_null()
        || url.is_null()
        || header_count > MAX_HEADER_COUNT
        || (header_count != 0 && headers.is_null())
    {
        return E_POINTER;
    }
    let headers = match unsafe { copy_ansi_headers(headers, header_count) } {
        Ok(headers) => headers,
        Err(error) => return error,
    };
    let method = match unsafe { CStr::from_ptr(method) }.to_str() {
        Ok(value) if value.len() <= MAX_METHOD_LENGTH && value.is_ascii() => value,
        _ => return E_INVALIDARG,
    };
    let url = match unsafe { CStr::from_ptr(url) }.to_str() {
        Ok(value) if value.len() <= MAX_URL_LENGTH && value.is_ascii() => value,
        _ => return E_INVALIDARG,
    };
    unsafe {
        begin_token_request(
            user,
            options,
            method,
            url,
            headers,
            body_size,
            body,
            async_block,
            false,
        )
    }
}

pub unsafe extern "system" fn get_token_and_signature_result_size(
    _interface: *mut c_void,
    async_block: *mut XAsyncBlock,
    size: *mut usize,
) -> HResult {
    unsafe { xasync::get_result_size(async_block, size) }
}

pub unsafe extern "system" fn get_token_and_signature_result(
    _interface: *mut c_void,
    async_block: *mut XAsyncBlock,
    size: usize,
    buffer: *mut c_void,
    data: *mut *mut TokenData,
    used: *mut usize,
) -> HResult {
    if async_block.is_null() || buffer.is_null() || data.is_null() {
        return E_POINTER;
    }
    let result =
        unsafe { xasync::get_result(async_block, token_identity(false), size, buffer, used) };
    if result >= 0 {
        unsafe { data.write(buffer.cast()) };
    }
    result
}

pub unsafe extern "system" fn get_token_and_signature_utf16_async(
    _interface: *mut c_void,
    user: XUserHandle,
    options: u32,
    method: *const u16,
    url: *const u16,
    header_count: usize,
    headers: *const TokenUtf16Header,
    body_size: usize,
    body: *const c_void,
    async_block: *mut XAsyncBlock,
) -> HResult {
    if header_count > MAX_HEADER_COUNT || (header_count != 0 && headers.is_null()) {
        return E_POINTER;
    }
    let headers = match unsafe { copy_utf16_headers(headers, header_count) } {
        Ok(headers) => headers,
        Err(error) => return error,
    };
    let method = match unsafe { utf16_to_string_bounded(method, MAX_METHOD_LENGTH) } {
        Ok(value) if value.is_ascii() => value,
        Ok(_) => return E_INVALIDARG,
        Err(error) => return error,
    };
    let url = match unsafe { utf16_to_string_bounded(url, MAX_URL_LENGTH) } {
        Ok(value) if value.is_ascii() => value,
        Ok(_) => return E_INVALIDARG,
        Err(error) => return error,
    };
    unsafe {
        begin_token_request(
            user,
            options,
            &method,
            &url,
            headers,
            body_size,
            body,
            async_block,
            true,
        )
    }
}

pub unsafe extern "system" fn get_token_and_signature_utf16_result_size(
    interface: *mut c_void,
    async_block: *mut XAsyncBlock,
    size: *mut usize,
) -> HResult {
    unsafe { get_token_and_signature_result_size(interface, async_block, size) }
}

pub unsafe extern "system" fn get_token_and_signature_utf16_result(
    _interface: *mut c_void,
    async_block: *mut XAsyncBlock,
    size: usize,
    buffer: *mut c_void,
    data: *mut *mut TokenUtf16Data,
    used: *mut usize,
) -> HResult {
    if async_block.is_null() || buffer.is_null() || data.is_null() {
        return E_POINTER;
    }
    let result =
        unsafe { xasync::get_result(async_block, token_identity(true), size, buffer, used) };
    if result >= 0 {
        unsafe { data.write(buffer.cast()) };
    }
    result
}

unsafe fn copy_ansi_headers(
    headers: *const TokenHeader,
    count: usize,
) -> Result<Vec<RequestHeader>, HResult> {
    if count == 0 {
        return Ok(Vec::new());
    }
    if headers.is_null() {
        return Err(E_POINTER);
    }
    let mut copied = Vec::with_capacity(count);
    for header in unsafe { std::slice::from_raw_parts(headers, count) } {
        if header.name.is_null() || header.value.is_null() {
            return Err(E_POINTER);
        }
        let name = unsafe { CStr::from_ptr(header.name) }
            .to_str()
            .map_err(|_| E_INVALIDARG)?;
        let value = unsafe { CStr::from_ptr(header.value) }
            .to_str()
            .map_err(|_| E_INVALIDARG)?;
        copied.push(validate_header(name, value)?);
    }
    Ok(copied)
}

unsafe fn copy_utf16_headers(
    headers: *const TokenUtf16Header,
    count: usize,
) -> Result<Vec<RequestHeader>, HResult> {
    if count == 0 {
        return Ok(Vec::new());
    }
    if headers.is_null() {
        return Err(E_POINTER);
    }
    let mut copied = Vec::with_capacity(count);
    for header in unsafe { std::slice::from_raw_parts(headers, count) } {
        let name = unsafe { utf16_to_string_bounded(header.name, MAX_HEADER_NAME_LENGTH) }?;
        let value = unsafe { utf16_to_string_bounded(header.value, MAX_HEADER_VALUE_LENGTH) }?;
        copied.push(validate_header(&name, &value)?);
    }
    Ok(copied)
}

fn validate_header(name: &str, value: &str) -> Result<RequestHeader, HResult> {
    if name.is_empty()
        || name.len() > MAX_HEADER_NAME_LENGTH
        || value.len() > MAX_HEADER_VALUE_LENGTH
        || !name.is_ascii()
        || !value.is_ascii()
        || !name.bytes().all(is_http_token_byte)
        || value.bytes().any(|byte| matches!(byte, b'\r' | b'\n' | 0))
    {
        return Err(E_INVALIDARG);
    }
    Ok(RequestHeader {
        name: name.to_ascii_lowercase(),
        value: value.to_string(),
    })
}

fn is_http_token_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric()
        || matches!(
            byte,
            b'!' | b'#'
                | b'$'
                | b'%'
                | b'&'
                | b'\''
                | b'*'
                | b'+'
                | b'-'
                | b'.'
                | b'^'
                | b'_'
                | b'`'
                | b'|'
                | b'~'
        )
}

fn is_transport_or_auth_header(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "authorization"
            | "signature"
            | "host"
            | "content-length"
            | "connection"
            | "proxy-connection"
            | "transfer-encoding"
    )
}

fn select_policy_header_values(
    headers: &[RequestHeader],
    policy_header_names: &[String],
) -> Vec<String> {
    policy_header_names
        .iter()
        .map(|policy_name| {
            headers
                .iter()
                .find(|header| header.name.eq_ignore_ascii_case(policy_name))
                .map(|header| header.value.clone())
                .unwrap_or_default()
        })
        .collect()
}

fn signing_policy_for_url(url: &str, headers: &[RequestHeader]) -> SigningPolicy {
    let host = url_host(url).unwrap_or_default();
    if matches!(
        host.as_str(),
        "device.mgt.xboxlive.com"
            | "data-vef.xboxlive.com"
            | "privileges.xboxlive.com"
            | "settings.xboxlive.com"
            | "sisu.xboxlive.com"
            | "beta-sisu.xboxlive.com"
    ) || host.ends_with(".experimentation.xboxlive.com")
    {
        return SigningPolicy::xbox_full_body();
    }
    if host == "instance.mgt.xboxlive.com" {
        return SigningPolicy::xbox_dpop();
    }
    if matches!(
        host.as_str(),
        "xboxlive.com"
            | "licensing.mp.microsoft.com"
            | "collections.mp.microsoft.com"
    ) || host.ends_with(".xboxlive.com")
        || host.ends_with(".licensing.commerce.microsoft.com")
    {
        return SigningPolicy::xbox_default();
    }
    SigningPolicy::caller_headers(headers)
}

unsafe fn utf16_to_string_bounded(value: *const u16, max_units: usize) -> Result<String, HResult> {
    if value.is_null() {
        return Err(E_POINTER);
    }
    let mut length = 0usize;
    while length <= max_units && length < MAX_UTF16_INPUT_UNITS {
        if unsafe { value.add(length).read() } == 0 {
            return String::from_utf16(unsafe { std::slice::from_raw_parts(value, length) })
                .map_err(|_| E_INVALIDARG);
        }
        length += 1;
    }
    Err(E_INVALIDARG)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn header(name: &str, value: &str) -> RequestHeader {
        RequestHeader {
            name: name.to_ascii_lowercase(),
            value: value.to_string(),
        }
    }

    #[test]
    fn xbox_live_policies_use_default_contract() {
        let policy = signing_policy_for_url(
            "https://userpresence.xboxlive.com/users/xuid(1)/presence",
            &[header("X-Xbl-Contract-Version", "3")],
        );
        assert_eq!(policy.version, 1);
        assert_eq!(policy.max_body_bytes, DEFAULT_XBOX_MAX_BODY_BYTES);
        assert!(policy.extra_header_names.is_empty());
        let full = signing_policy_for_url("https://data-vef.xboxlive.com/", &[]);
        assert_eq!(full.version, 1);
        assert_eq!(full.max_body_bytes, FULL_BODY_MAX_BYTES);
        let siswa = signing_policy_for_url("https://sisu.xboxlive.com/authorize", &[]);
        assert_eq!(siswa.max_body_bytes, FULL_BODY_MAX_BYTES);
        let dpop = signing_policy_for_url("https://instance.mgt.xboxlive.com/", &[]);
        assert_eq!(dpop.version, 2);
    }

    #[test]
    fn caller_headers_drop_transport_headers() {
        let policy = signing_policy_for_url(
            "https://example.invalid/",
            &[
                header("Authorization", "secret"),
                header("X-Custom", "1"),
                header("Content-Length", "2"),
            ],
        );
        assert_eq!(policy.extra_header_names, vec!["x-custom"]);
    }
}
