// SPDX-License-Identifier: GPL-3.0-only
//! On-demand WinHTTP client used only for Xbox token refresh and presence cleanup.
//!
//! The DLL intentionally does not statically import `winhttp.dll`: Windows resolves
//! static imports while the library is loaded (BLoader loads this runtime during
//! DllMain), which preloads WinHTTP before the loader's own WinHTTP hooks are
//! installed and breaks the game's Xbox presence requests. Functions are resolved
//! lazily only when a refresh or shutdown cleanup actually needs the network.

#[cfg(windows)]
mod imp {
    use core::ffi::c_void;
    use std::ptr;
    use std::sync::{Mutex, OnceLock};

    const WINHTTP_ACCESS_TYPE_DEFAULT_PROXY: u32 = 0;
    const WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY: u32 = 4;
    const WINHTTP_FLAG_SECURE: u32 = 0x0080_0000;
    const WINHTTP_QUERY_STATUS_CODE: u32 = 19;
    const WINHTTP_QUERY_FLAG_NUMBER: u32 = 0x2000_0000;
    const WINHTTP_QUERY_CUSTOM: u32 = 0x0000_FFFF;
    const MAX_RESPONSE_BYTES: usize = 512 * 1024;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn LoadLibraryW(name: *const u16) -> *mut c_void;
        fn GetProcAddress(module: *mut c_void, name: *const u8) -> *mut c_void;
        fn GetLastError() -> u32;
    }

    type WinHttpOpenFn = unsafe extern "system" fn(
        *const u16,
        u32,
        *const u16,
        *const u16,
        u32,
    ) -> *mut c_void;
    type WinHttpConnectFn =
        unsafe extern "system" fn(*mut c_void, *const u16, u16, u32) -> *mut c_void;
    type WinHttpOpenRequestFn = unsafe extern "system" fn(
        *mut c_void,
        *const u16,
        *const u16,
        *const u16,
        *const u16,
        *const *const u16,
        u32,
    ) -> *mut c_void;
    type WinHttpSetTimeoutsFn =
        unsafe extern "system" fn(*mut c_void, i32, i32, i32, i32) -> i32;
    type WinHttpSendRequestFn = unsafe extern "system" fn(
        *mut c_void,
        *const u16,
        u32,
        *const c_void,
        u32,
        u32,
        usize,
    ) -> i32;
    type WinHttpReceiveResponseFn = unsafe extern "system" fn(*mut c_void, *mut c_void) -> i32;
    type WinHttpQueryHeadersFn = unsafe extern "system" fn(
        *mut c_void,
        u32,
        *const u16,
        *mut c_void,
        *mut u32,
        *mut u32,
    ) -> i32;
    type WinHttpReadDataFn =
        unsafe extern "system" fn(*mut c_void, *mut c_void, u32, *mut u32) -> i32;
    type WinHttpCloseHandleFn = unsafe extern "system" fn(*mut c_void) -> i32;

    struct Api {
        _module: usize,
        open: WinHttpOpenFn,
        connect: WinHttpConnectFn,
        open_request: WinHttpOpenRequestFn,
        set_timeouts: WinHttpSetTimeoutsFn,
        send_request: WinHttpSendRequestFn,
        receive_response: WinHttpReceiveResponseFn,
        query_headers: WinHttpQueryHeadersFn,
        read_data: WinHttpReadDataFn,
        close_handle: WinHttpCloseHandleFn,
    }

    unsafe impl Send for Api {}
    unsafe impl Sync for Api {}

    static API: OnceLock<Api> = OnceLock::new();
    static API_INIT: Mutex<()> = Mutex::new(());

    static MODULE: OnceLock<usize> = OnceLock::new();

    fn module_handle() -> *mut c_void {
        let value = *MODULE.get_or_init(|| {
            let name: Vec<u16> = "winhttp.dll"
                .encode_utf16()
                .chain(core::iter::once(0))
                .collect();
            // SAFETY: name is a NUL-terminated UTF-16 module name.
            let handle = unsafe { LoadLibraryW(name.as_ptr()) };
            if handle.is_null() {
                // SAFETY: GetLastError has no preconditions.
                let code = unsafe { GetLastError() };
                eprintln!("xgameruntime: LoadLibraryW(winhttp.dll) failed: {code}");
            }
            handle as usize
        });
        value as *mut c_void
    }

    fn load_api() -> Result<Api, String> {
        let module = module_handle();
        if module.is_null() {
            return Err("winhttp.dll is unavailable".to_string());
        }
        macro_rules! symbol {
            ($name:literal, $ty:ty) => {{
                let pointer = unsafe { GetProcAddress(module, concat!($name, "\0").as_bytes().as_ptr()) };
                if pointer.is_null() {
                    return Err(format!("winhttp.dll export {} is unavailable", $name));
                }
                unsafe { std::mem::transmute::<*mut c_void, $ty>(pointer) }
            }};
        }
        Ok(Api {
            _module: module as usize,
            open: symbol!("WinHttpOpen", WinHttpOpenFn),
            connect: symbol!("WinHttpConnect", WinHttpConnectFn),
            open_request: symbol!("WinHttpOpenRequest", WinHttpOpenRequestFn),
            set_timeouts: symbol!("WinHttpSetTimeouts", WinHttpSetTimeoutsFn),
            send_request: symbol!("WinHttpSendRequest", WinHttpSendRequestFn),
            receive_response: symbol!("WinHttpReceiveResponse", WinHttpReceiveResponseFn),
            query_headers: symbol!("WinHttpQueryHeaders", WinHttpQueryHeadersFn),
            read_data: symbol!("WinHttpReadData", WinHttpReadDataFn),
            close_handle: symbol!("WinHttpCloseHandle", WinHttpCloseHandleFn),
        })
    }

    fn api() -> Result<&'static Api, String> {
        if let Some(api) = API.get() {
            return Ok(api);
        }
        let _guard = API_INIT.lock().unwrap_or_else(|error| error.into_inner());
        if let Some(api) = API.get() {
            return Ok(api);
        }
        let api = load_api()?;
        let _ = API.set(api);
        API.get()
            .ok_or_else(|| "winhttp initialization race".to_string())
    }

    pub fn preload() -> Result<(), String> {
        api().map(|_| ())
    }

    struct Handle(*mut c_void, &'static Api);

    impl Handle {
        fn new(handle: *mut c_void, operation: &str, api: &'static Api) -> Result<Self, String> {
            if handle.is_null() {
                Err(format!(
                    "{operation} failed: Win32 {}",
                    unsafe { GetLastError() }
                ))
            } else {
                Ok(Self(handle, api))
            }
        }
    }

    impl Drop for Handle {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    let _ = (self.1.close_handle)(self.0);
                }
            }
        }
    }

    pub struct HttpResponse {
        pub status: u32,
        pub body: Vec<u8>,
        /// Response headers named in the call's `collect_headers` list.
        pub headers: Vec<(String, String)>,
    }

    pub struct Timeouts {
        pub resolve_ms: i32,
        pub connect_ms: i32,
        pub send_ms: i32,
        pub receive_ms: i32,
    }

    fn query_header(api: &'static Api, request: *mut c_void, name: &str) -> Option<String> {
        let wide_name = wide(name);
        let mut buffer = [0u16; 256];
        let mut size = u32::try_from(buffer.len() * 2).ok()?;
        if unsafe {
            (api.query_headers)(
                request,
                WINHTTP_QUERY_CUSTOM,
                wide_name.as_ptr(),
                buffer.as_mut_ptr().cast::<c_void>(),
                &mut size,
                ptr::null_mut(),
            )
        } == 0
        {
            return None;
        }
        let units = (size as usize / 2).min(buffer.len());
        let text = String::from_utf16_lossy(&buffer[..units]);
        Some(text.trim_end_matches('\0').trim().to_string())
    }

    pub fn request_collecting_headers(
        method: &str,
        url: &str,
        headers: &str,
        body: &[u8],
        timeouts: Timeouts,
        collect_headers: &[&str],
    ) -> Result<HttpResponse, String> {
        let api = api()?;
        let target = parse_url(url)?;
        let agent = wide("Xal Xbox Live Runtime");
        let verb = wide(method);
        let path = wide(&target.target);
        let wide_headers = wide(headers);
        let host = wide(&target.host);

        let session = {
            let mut handle = unsafe {
                (api.open)(
                    agent.as_ptr(),
                    WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
                    ptr::null(),
                    ptr::null(),
                    0,
                )
            };
            if handle.is_null() {
                handle = unsafe {
                    (api.open)(
                        agent.as_ptr(),
                        WINHTTP_ACCESS_TYPE_DEFAULT_PROXY,
                        ptr::null(),
                        ptr::null(),
                        0,
                    )
                };
            }
            Handle::new(handle, "WinHttpOpen", api)?
        };
        let connect = Handle::new(
            unsafe { (api.connect)(session.0, host.as_ptr(), target.port, 0) },
            "WinHttpConnect",
            api,
        )?;
        let flags = if target.secure {
            WINHTTP_FLAG_SECURE
        } else {
            0
        };
        let request = Handle::new(
            unsafe {
                (api.open_request)(
                    connect.0,
                    verb.as_ptr(),
                    path.as_ptr(),
                    ptr::null(),
                    ptr::null(),
                    ptr::null(),
                    flags,
                )
            },
            "WinHttpOpenRequest",
            api,
        )?;
        unsafe {
            let _ = (api.set_timeouts)(
                request.0,
                timeouts.resolve_ms,
                timeouts.connect_ms,
                timeouts.send_ms,
                timeouts.receive_ms,
            );
        }
        let header_length = u32::try_from(wide_headers.len().saturating_sub(1))
            .map_err(|_| "request headers exceed WinHTTP limits".to_string())?;
        let body_length = u32::try_from(body.len())
            .map_err(|_| "request body exceeds WinHTTP limits".to_string())?;
        let body_pointer = if body.is_empty() {
            ptr::null()
        } else {
            body.as_ptr().cast::<c_void>()
        };
        if unsafe {
            (api.send_request)(
                request.0,
                wide_headers.as_ptr(),
                header_length,
                body_pointer,
                body_length,
                body_length,
                0,
            )
        } == 0
        {
            return Err(format!(
                "WinHttpSendRequest failed: Win32 {}",
                unsafe { GetLastError() }
            ));
        }
        if unsafe { (api.receive_response)(request.0, ptr::null_mut()) } == 0 {
            return Err(format!(
                "WinHttpReceiveResponse failed: Win32 {}",
                unsafe { GetLastError() }
            ));
        }
        let mut status = 0u32;
        let mut status_size = core::mem::size_of::<u32>() as u32;
        if unsafe {
            (api.query_headers)(
                request.0,
                WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
                ptr::null(),
                (&mut status as *mut u32).cast::<c_void>(),
                &mut status_size,
                ptr::null_mut(),
            )
        } == 0
        {
            return Err(format!(
                "WinHttpQueryHeaders(status) failed: Win32 {}",
                unsafe { GetLastError() }
            ));
        }
        let mut collected = Vec::new();
        for name in collect_headers {
            if let Some(value) = query_header(api, request.0, name) {
                collected.push(((*name).to_string(), value));
            }
        }
        let mut response_body = Vec::new();
        let mut chunk = [0u8; 8192];
        loop {
            let mut read = 0u32;
            if unsafe {
                (api.read_data)(
                    request.0,
                    chunk.as_mut_ptr().cast::<c_void>(),
                    chunk.len() as u32,
                    &mut read,
                )
            } == 0
            {
                return Err(format!(
                    "WinHttpReadData failed: Win32 {}",
                    unsafe { GetLastError() }
                ));
            }
            if read == 0 {
                break;
            }
            let read = read as usize;
            if response_body.len().saturating_add(read) > MAX_RESPONSE_BYTES {
                return Err("HTTP response exceeds safety bound".to_string());
            }
            response_body.extend_from_slice(&chunk[..read]);
        }
        Ok(HttpResponse {
            status,
            body: response_body,
            headers: collected,
        })
    }

    pub fn request(
        method: &str,
        url: &str,
        headers: &str,
        body: &[u8],
        timeouts: Timeouts,
    ) -> Result<HttpResponse, String> {
        request_collecting_headers(method, url, headers, body, timeouts, &[])
    }

    struct ParsedUrl {
        secure: bool,
        host: String,
        port: u16,
        target: String,
    }

    fn parse_url(url: &str) -> Result<ParsedUrl, String> {
        let (secure, rest) = if let Some(rest) = url.strip_prefix("https://") {
            (true, rest)
        } else if let Some(rest) = url.strip_prefix("http://") {
            (false, rest)
        } else {
            return Err("unsupported URL scheme".to_string());
        };
        let authority_end = rest
            .char_indices()
            .find_map(|(index, character)| matches!(character, '/' | '?' | '#').then_some(index))
            .unwrap_or(rest.len());
        let authority = &rest[..authority_end];
        let host_port = authority.rsplit_once('@').map_or(authority, |(_, host)| host);
        let (host, port) = if let Some(value) = host_port.strip_prefix('[') {
            let (host, suffix) = value
                .split_once(']')
                .ok_or_else(|| "invalid IPv6 host".to_string())?;
            let port = suffix
                .strip_prefix(':')
                .and_then(|value| value.parse::<u16>().ok())
                .unwrap_or(if secure { 443 } else { 80 });
            (host.to_string(), port)
        } else if let Some((host, port)) = host_port.rsplit_once(':') {
            let port = port
                .parse::<u16>()
                .map_err(|_| "invalid URL port".to_string())?;
            (host.to_string(), port)
        } else {
            (host_port.to_string(), if secure { 443 } else { 80 })
        };
        if host.is_empty() || host.contains(['/', '?', '#', '\0']) {
            return Err("invalid URL host".to_string());
        }
        let suffix = &rest[authority_end..];
        let suffix = suffix.split_once('#').map_or(suffix, |(value, _)| value);
        let target = if suffix.is_empty() {
            "/".to_string()
        } else if suffix.starts_with('?') {
            format!("/{suffix}")
        } else {
            suffix.to_string()
        };
        Ok(ParsedUrl {
            secure,
            host,
            port,
            target,
        })
    }

    fn wide(value: &str) -> Vec<u16> {
        value.encode_utf16().chain(Some(0)).collect()
    }
}

#[cfg(not(windows))]
mod imp {
    pub struct HttpResponse {
        pub status: u32,
        pub body: Vec<u8>,
        pub headers: Vec<(String, String)>,
    }

    #[allow(dead_code)]
    pub struct Timeouts {
        pub resolve_ms: i32,
        pub connect_ms: i32,
        pub send_ms: i32,
        pub receive_ms: i32,
    }

    pub fn preload() -> Result<(), String> {
        Ok(())
    }

    pub fn request(
        _method: &str,
        _url: &str,
        _headers: &str,
        _body: &[u8],
        _timeouts: Timeouts,
    ) -> Result<HttpResponse, String> {
        Err("WinHTTP is only available on Windows targets".to_string())
    }

    pub fn request_collecting_headers(
        method: &str,
        url: &str,
        headers: &str,
        body: &[u8],
        timeouts: Timeouts,
        _collect_headers: &[&str],
    ) -> Result<HttpResponse, String> {
        request(method, url, headers, body, timeouts)
    }
}

pub use imp::{Timeouts, preload, request, request_collecting_headers};

/// Parses the RFC 3339 timestamps returned in Xbox token `NotAfter` fields.
pub fn parse_rfc3339_to_epoch(value: &str) -> Option<u64> {
    let value = value.trim();
    if value.len() < 20 {
        return None;
    }
    let year = value.get(0..4)?.parse::<i64>().ok()?;
    let month = value.get(5..7)?.parse::<i64>().ok()?;
    let day = value.get(8..10)?.parse::<i64>().ok()?;
    let hour = value.get(11..13)?.parse::<i64>().ok()?;
    let minute = value.get(14..16)?.parse::<i64>().ok()?;
    let second = value.get(17..19)?.parse::<i64>().ok()?;
    if value.as_bytes().get(4) != Some(&b'-')
        || value.as_bytes().get(7) != Some(&b'-')
        || !matches!(value.as_bytes().get(10), Some(b'T') | Some(b't') | Some(b' '))
        || value.as_bytes().get(13) != Some(&b':')
        || value.as_bytes().get(16) != Some(&b':')
        || !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || !(0..=23).contains(&hour)
        || !(0..=59).contains(&minute)
        || !(0..=60).contains(&second)
    {
        return None;
    }
    let mut rest = &value[19..];
    if rest.starts_with('.') {
        let digits = rest[1..]
            .bytes()
            .take_while(|byte| byte.is_ascii_digit())
            .count();
        if digits == 0 {
            return None;
        }
        rest = &rest[1 + digits..];
    }
    let offset_seconds = match rest {
        "" | "Z" | "z" => 0i64,
        _ => {
            let sign = match rest.as_bytes().first()? {
                b'+' => 1i64,
                b'-' => -1i64,
                _ => return None,
            };
            let (offset_hour, offset_minute) = if rest.len() == 6 && rest.as_bytes()[3] == b':' {
                (
                    rest.get(1..3)?.parse::<i64>().ok()?,
                    rest.get(4..6)?.parse::<i64>().ok()?,
                )
            } else if rest.len() == 5 {
                (
                    rest.get(1..3)?.parse::<i64>().ok()?,
                    rest.get(3..5)?.parse::<i64>().ok()?,
                )
            } else {
                return None;
            };
            if !(0..=23).contains(&offset_hour) || !(0..=59).contains(&offset_minute) {
                return None;
            }
            sign * (offset_hour * 3600 + offset_minute * 60)
        }
    };
    let days = days_from_civil(year, month, day)?;
    let seconds = days
        .checked_mul(86_400)?
        .checked_add(hour * 3600 + minute * 60 + second)?
        .checked_sub(offset_seconds)?;
    u64::try_from(seconds).ok()
}

fn days_from_civil(year: i64, month: i64, day: i64) -> Option<i64> {
    let year = if month <= 2 { year - 1 } else { year };
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let year_of_era = year - era * 400;
    let month_prime = if month > 2 { month - 3 } else { month + 9 };
    let day_of_year = (153 * month_prime + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    let days = era * 146_097 + day_of_era - 719_468;
    Some(days)
}

#[cfg(test)]
mod tests {
    use super::parse_rfc3339_to_epoch;

    #[test]
    fn parses_rfc3339_utc_and_offsets() {
        assert_eq!(parse_rfc3339_to_epoch("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(
            parse_rfc3339_to_epoch("2026-12-26T21:00:00.1234567Z"),
            parse_rfc3339_to_epoch("2026-12-26T21:00:00Z")
        );
        assert_eq!(
            parse_rfc3339_to_epoch("2026-12-27T05:00:00+08:00"),
            parse_rfc3339_to_epoch("2026-12-26T21:00:00Z")
        );
        assert!(parse_rfc3339_to_epoch("not-a-date").is_none());
    }
}
