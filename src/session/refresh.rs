// SPDX-License-Identifier: GPL-3.0-only
//! Refresh short-lived Xbox Live tokens from the launcher-delivered in-memory session,
//! confirm published presence from a background thread and clear the player's Xbox
//! presence during shutdown.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Condvar, Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::abi::{E_FAIL, E_INVALIDARG, HResult, XUSER_STATE_SIGNED_IN};
use crate::log;
use crate::services::xnetworking::{self, Timeouts};
use crate::session::{
    ACHIEVEMENTS_RP, Session, TokenRecord, XBOX_LIVE_RP,
};
use crate::session::state;

const XSTS_ENDPOINT: &str = "https://xsts.auth.xboxlive.com/xsts/authorize";
const PRESENCE_HOST: &str = "https://userpresence.xboxlive.com";
const TOKEN_REFRESH_MARGIN_SECONDS: u64 = 120;

fn refresh_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

fn now_epoch() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn token_is_usable_at(token: &TokenRecord, now: u64) -> bool {
    token.expires_at > now.saturating_add(TOKEN_REFRESH_MARGIN_SECONDS)
}

fn token_is_usable(token: &TokenRecord) -> bool {
    token_is_usable_at(token, now_epoch())
}

/// A token still inside the refresh margin may carry the current request when
/// a renewal attempt fails; one about to expire must not (the title retries
/// with ForceRefresh on a 401 anyway).
fn can_continue_with(existing: Option<&TokenRecord>, now: u64) -> bool {
    existing.is_some_and(|token| token.expires_at > now.saturating_add(30))
}

/// Returns a usable token for the requested relying party. Every relying party
/// the title signs for — Xbox Live itself and each Minecraft service — is
/// minted through the same title-scoped XSTS chain from the long-lived user,
/// device and title tokens received from the launcher, so a token is renewed
/// before it expires instead of failing once it has. The official API makes
/// the runtime responsible for this: a title calls it for every HTTP attempt
/// and never caches tokens itself.
pub fn ensure_fresh_token(
    session: &Session,
    relying_party: &str,
    force_refresh: bool,
) -> Result<TokenRecord, HResult> {
    let existing = session.token_for_relying_party(relying_party);
    if !force_refresh
        && let Some(token) = existing.as_ref()
        && token_is_usable(token)
    {
        return Ok(token.clone());
    }
    match refresh_xsts(session, relying_party) {
        Ok(token) => Ok(token),
        Err(error) => {
            // A failed renewal must not break a request the current token can
            // still carry; the title retries with ForceRefresh on a 401.
            if can_continue_with(existing.as_ref(), now_epoch())
                && let Some(token) = existing
            {
                log::warn(&format!(
                    "XSTS token refresh failed for a relying party; continuing with current unexpired token | reason=0x{:08X}",
                    error as u32
                ));
                Ok(token)
            } else {
                Err(error)
            }
        }
    }
}

fn refresh_xsts(session: &Session, relying_party: &str) -> Result<TokenRecord, HResult> {
    let _guard = refresh_lock().lock().unwrap_or_else(|error| error.into_inner());
    // Another worker may have refreshed this relying party while this one
    // waited for the lock; concurrent requests for it share one round trip.
    if let Some(token) = session.token_for_relying_party(relying_party)
        && token_is_usable(&token)
    {
        return Ok(token);
    }
    let credentials = session.refresh_credentials.as_ref().ok_or(E_FAIL)?;
    let body = serde_json::to_vec(&serde_json::json!({
        "RelyingParty": relying_party,
        "TokenType": "JWT",
        "Properties": {
            "SandboxId": "RETAIL",
            "UserTokens": [credentials.user_token],
            "DeviceToken": credentials.rps_device_token,
            "TitleToken": credentials.title_token,
        }
    }))
    .map_err(|_| E_FAIL)?;
    let signature = session
        .signing_key
        .sign_request(1, "POST", "/xsts/authorize", "", &[], &body)?;
    let headers = format!(
        "Content-Type: application/json\r\nAccept: application/json\r\nx-xbl-contract-version: 1\r\nSignature: {signature}\r\n"
    );
    let response = crate::services::xnetworking::request(
        "POST",
        XSTS_ENDPOINT,
        &headers,
        &body,
        Timeouts {
            resolve_ms: 3_000,
            connect_ms: 5_000,
            send_ms: 5_000,
            receive_ms: 10_000,
        },
    )
    .map_err(|error| {
        log::warn(&format!("XSTS token refresh request failed | reason={error}"));
        E_FAIL
    })?;
    if !(200..300).contains(&response.status) {
        log::warn(&format!(
            "XSTS token refresh rejected | http_status={}",
            response.status
        ));
        return Err(E_FAIL);
    }
    let document: serde_json::Value =
        serde_json::from_slice(&response.body).map_err(|_| E_FAIL)?;
    let token = document
        .get("Token")
        .and_then(serde_json::Value::as_str)
        .filter(|value| !value.is_empty())
        .ok_or(E_INVALIDARG)?;
    let not_after = document
        .get("NotAfter")
        .and_then(serde_json::Value::as_str)
        .ok_or(E_INVALIDARG)?;
    let expires_at = crate::services::xnetworking::parse_rfc3339_to_epoch(not_after).ok_or(E_INVALIDARG)?;
    let claims = document
        .get("DisplayClaims")
        .and_then(|value| value.get("xui"))
        .and_then(|value| value.as_array())
        .and_then(|value| value.first())
        .ok_or(E_INVALIDARG)?;
    let xid = claims
        .get("xid")
        .and_then(serde_json::Value::as_str)
        .and_then(|value| value.parse::<u64>().ok());
    if xid.is_some_and(|xid| xid != session.xuid) {
        log::warn("XSTS token refresh returned another account; rejected");
        return Err(E_FAIL);
    }
    let user_hash = claims
        .get("uhs")
        .and_then(serde_json::Value::as_str)
        .filter(|value| !value.is_empty())
        .ok_or(E_INVALIDARG)?;
    if expires_at <= now_epoch().saturating_add(30) {
        return Err(E_FAIL);
    }
    session.update_token(
        relying_party,
        token.to_string(),
        user_hash.to_string(),
        expires_at,
    );
    log::info(&format!(
        "XSTS token refreshed | remaining_seconds={}",
        expires_at.saturating_sub(now_epoch())
    ));
    session
        .token_for_relying_party(relying_party)
        .ok_or(E_FAIL)
}

/// Clears the Xbox Live title presence entry so other players see this account
/// offline immediately after the game exits.
pub fn clear_presence_blocking() {
    // Stop the heartbeat from republishing the record while shutdown or an
    // account switch is clearing it.
    PRESENCE_CLEARED.store(true, Ordering::Release);
    wake_presence();
    let Some(session) = state::session() else {
        return;
    };
    let token = match ensure_fresh_token(&session, XBOX_LIVE_RP, false) {
        Ok(token) => token,
        Err(_) => {
            log::warn("presence cleanup skipped: no usable Xbox Live token");
            return;
        }
    };
    let path = format!(
        "/users/xuid({})/devices/current/titles/current",
        session.xuid
    );
    let authorization = format!("XBL3.0 x={};{}", token.user_hash, token.token);
    let signature = match session.signing_key.sign_request(
        1,
        "DELETE",
        &path,
        &authorization,
        &[],
        &[],
    ) {
        Ok(signature) => signature,
        Err(_) => {
            log::warn("presence cleanup signing failed");
            return;
        }
    };
    let headers = format!(
        "Authorization: {authorization}\r\nSignature: {signature}\r\nx-xbl-contract-version: 3\r\nAccept: application/json\r\nContent-Type: application/json\r\n"
    );
    let url = format!("{PRESENCE_HOST}{path}");
    match crate::services::xnetworking::request(
        "DELETE",
        &url,
        &headers,
        &[],
        Timeouts {
            resolve_ms: 1_000,
            connect_ms: 1_500,
            send_ms: 1_500,
            receive_ms: 2_000,
        },
    ) {
        Ok(response) if (200..300).contains(&response.status) || response.status == 404 => {
            log::info(&format!(
                "Xbox presence cleared on exit | http_status={}",
                response.status
            ));
        }
        Ok(response) => {
            log::warn(&format!(
                "Xbox presence cleanup rejected | http_status={}",
                response.status
            ));
        }
        Err(error) => {
            log::warn(&format!("Xbox presence cleanup request failed | reason={error}"));
        }
    }
}

fn locked<T>(value: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    value.lock().unwrap_or_else(|error| error.into_inner())
}

static PRESENCE_CONFIRMATION_RUNNING: AtomicBool = AtomicBool::new(false);
static LAST_PRESENCE_UPDATE_MS: Mutex<u64> = Mutex::new(0);
static LAST_PRESENCE_BODY: Mutex<Vec<u8>> = Mutex::new(Vec::new());
// Presence writes normally arrive seconds apart. A tighter burst is a retry
// of the same record and does not need its own confirmation.
const PRESENCE_CONFIRMATION_MIN_INTERVAL_MS: u64 = 15_000;
// Official xgameruntime 2610 presence heartbeat semantics: the presence write
// response's `X-Heartbeat-After` header (seconds) schedules the next write;
// when the request fails or the header is missing/unparseable/zero the default
// is 300 seconds, same as the official runtime's `0x493e0` ms fallback.
const PRESENCE_HEARTBEAT_DEFAULT_SECONDS: u32 = 300;
// While waiting for a session/presence record or while signed out no request
// is sent; re-check at this cadence instead of sleeping the whole interval.
const PRESENCE_HEARTBEAT_POLL: Duration = Duration::from_secs(30);
/// The official runtime's automatic title presence record: a short-lived
/// active record ("expiration" 360 s) that the runtime itself publishes and
/// renews (also used as the inactive record while the title is suspended).
const DEFAULT_PRESENCE_BODY: &[u8] = br#"{"expiration":360,"state":"active"}"#;
static PRESENCE_HEARTBEAT_STARTED: AtomicBool = AtomicBool::new(false);
static PRESENCE_CLEARED: AtomicBool = AtomicBool::new(false);
/// True while the title is suspended: active heartbeats pause and the runtime
/// keeps the account online with the official inactive presence record.
static PRESENCE_SUSPENDED: AtomicBool = AtomicBool::new(false);
/// XUID whose presence this runtime last published; 0 = nothing published for
/// the current session yet.
static PRESENCE_PUBLISHED_XUID: AtomicU64 = AtomicU64::new(0);
/// Whether the published record was the suspended (inactive) record.
static PRESENCE_PUBLISHED_SUSPENDED: AtomicBool = AtomicBool::new(false);
/// Set when the title itself published a record so the active heartbeat
/// timer restarts from that write.
static PRESENCE_TIMER_RESET: AtomicBool = AtomicBool::new(false);

fn presence_signal() -> &'static (Mutex<u64>, Condvar) {
    static SIGNAL: OnceLock<(Mutex<u64>, Condvar)> = OnceLock::new();
    SIGNAL.get_or_init(|| (Mutex::new(0), Condvar::new()))
}

/// Wakes the presence thread so it re-evaluates the desired record.
fn wake_presence() {
    let (lock, cv) = presence_signal();
    let mut generation = locked(lock);
    *generation = generation.wrapping_add(1);
    cv.notify_all();
}

/// Called after the title publishes its presence. Xbox Live acknowledges the
/// write, but on the first session after a long offline gap the record is not
/// aggregated and the account keeps reading as offline; re-asserting the same
/// record with an explicit title id makes it visible. The confirmation runs on
/// a background thread so the title's own presence reads are never delayed.
pub fn record_presence_update(body: Vec<u8>) {
    PRESENCE_CLEARED.store(false, Ordering::Release);
    let schedule = presence_confirmation_due(now_epoch_ms());
    *locked(&LAST_PRESENCE_BODY) = body;
    // The title's own write refreshed the record; schedule our next refresh
    // from it instead of sending immediately.
    PRESENCE_TIMER_RESET.store(true, Ordering::Release);
    ensure_presence_heartbeat();
    wake_presence();
    if !schedule || PRESENCE_CONFIRMATION_RUNNING.swap(true, Ordering::AcqRel) {
        return;
    }
    let Some(session) = state::session() else {
        PRESENCE_CONFIRMATION_RUNNING.store(false, Ordering::Release);
        return;
    };
    if let Err(error) = std::thread::Builder::new()
        .name("xgameruntime-presence-confirm".to_string())
        .spawn(move || {
            let started = std::time::Instant::now();
            match confirm_presence_online(&session) {
                Ok(()) => log::info(&format!(
                    "Xbox presence confirmed online | elapsed_ms={}",
                    started.elapsed().as_millis()
                )),
                Err(reason) => log::warn(&format!(
                    "Xbox presence not confirmed | reason={reason} | elapsed_ms={}",
                    started.elapsed().as_millis()
                )),
            }
            PRESENCE_CONFIRMATION_RUNNING.store(false, Ordering::Release);
        })
    {
        PRESENCE_CONFIRMATION_RUNNING.store(false, Ordering::Release);
        log::warn(&format!(
            "unable to start presence confirmation thread | reason={error}"
        ));
    }
}

/// Forgets the previous account's presence record after an account switch so
/// the heartbeat never republishes it for the new account.
pub fn reset_presence_state() {
    *locked(&LAST_PRESENCE_BODY) = Vec::new();
    PRESENCE_CLEARED.store(false, Ordering::Release);
    PRESENCE_PUBLISHED_XUID.store(0, Ordering::Release);
    PRESENCE_PUBLISHED_SUSPENDED.store(false, Ordering::Release);
    PRESENCE_TIMER_RESET.store(false, Ordering::Release);
    wake_presence();
}

/// Starts presence management for a newly installed session: the runtime
/// publishes the official default active record immediately even before the
/// title publishes its own presence.
pub fn start_presence_session() {
    ensure_presence_heartbeat();
    wake_presence();
}

/// Suspends or resumes presence heartbeats. While suspended the active
/// heartbeat pauses and the runtime keeps the account online with the
/// inactive presence record, matching the official runtime's
/// Pause/ResumeForAllUsers behavior.
pub fn set_presence_suspended(suspended: bool) {
    if PRESENCE_SUSPENDED.swap(suspended, Ordering::AcqRel) != suspended {
        log::info(if suspended {
            "Xbox presence heartbeats paused for suspend; publishing inactive presence"
        } else {
            "Xbox presence heartbeats resumed after suspend"
        });
        wake_presence();
    }
}

#[allow(dead_code)]
pub fn presence_suspended() -> bool {
    PRESENCE_SUSPENDED.load(Ordering::Acquire)
}

/// Starts the heartbeat that keeps the title's latest presence record fresh.
fn ensure_presence_heartbeat() {
    if PRESENCE_HEARTBEAT_STARTED.swap(true, Ordering::AcqRel) {
        return;
    }
    if let Err(error) = std::thread::Builder::new()
        .name("xgameruntime-presence-heartbeat".to_string())
        .spawn(presence_heartbeat_loop)
    {
        PRESENCE_HEARTBEAT_STARTED.store(false, Ordering::Release);
        log::warn(&format!(
            "unable to start presence heartbeat thread | reason={error}"
        ));
    }
}

fn presence_shutdown_started() -> bool {
    crate::session::lifecycle::process_shutdown_started()
}

/// Parses the official `X-Heartbeat-After` header value into seconds. Zero,
/// negative or non-numeric values fall back to the default like the official
/// runtime (a zero result is treated as no hint).
fn parse_heartbeat_after(value: &str) -> Option<u32> {
    value
        .trim()
        .parse::<u32>()
        .ok()
        .filter(|seconds| *seconds > 0)
}

/// Next heartbeat delay: the server's `X-Heartbeat-After` hint when usable,
/// otherwise the official 300 s default.
fn heartbeat_delay(header_seconds: Option<u32>) -> Duration {
    Duration::from_secs(u64::from(
        header_seconds.unwrap_or(PRESENCE_HEARTBEAT_DEFAULT_SECONDS),
    ))
}

/// Injects an explicit title id into a presence JSON record. Unparseable
/// records are returned unchanged.
fn with_title_id(body: &[u8], title_id: u32) -> Vec<u8> {
    let Ok(serde_json::Value::Object(record)) =
        serde_json::from_slice::<serde_json::Value>(body)
    else {
        return body.to_vec();
    };
    let mut record = record;
    record.insert(
        "titleId".to_string(),
        serde_json::Value::String(title_id.to_string()),
    );
    serde_json::to_vec(&serde_json::Value::Object(record)).unwrap_or_else(|_| body.to_vec())
}

/// The presence record for the current state: while suspended (or before the
/// title published anything) the official default active record, otherwise
/// the title's latest record with an explicit title id.
fn presence_body(suspended: bool, recorded: &[u8], title_id: u32) -> Vec<u8> {
    let base = if suspended || recorded.is_empty() {
        DEFAULT_PRESENCE_BODY.to_vec()
    } else {
        recorded.to_vec()
    };
    if title_id != 0 {
        with_title_id(&base, title_id)
    } else {
        base
    }
}

fn presence_heartbeat_loop() {
    let default_delay = Duration::from_secs(u64::from(PRESENCE_HEARTBEAT_DEFAULT_SECONDS));
    let mut due = std::time::Instant::now();
    loop {
        // Wait until the next scheduled write, wakeup or state change.
        let (lock, cv) = presence_signal();
        let mut guard = locked(lock);
        let mut generation = *guard;
        loop {
            if presence_shutdown_started() {
                return;
            }
            let now = std::time::Instant::now();
            if now >= due {
                break;
            }
            let wait = (due - now).min(Duration::from_millis(500));
            let (next, _) = cv
                .wait_timeout(guard, wait)
                .unwrap_or_else(|error| error.into_inner());
            guard = next;
            if *guard != generation {
                break;
            }
            if crate::session::lifecycle::state_value() != XUSER_STATE_SIGNED_IN {
                break;
            }
        }
        drop(guard);
        if presence_shutdown_started() {
            return;
        }

        let suspended = PRESENCE_SUSPENDED.load(Ordering::Acquire);
        let timer_reset = PRESENCE_TIMER_RESET.swap(false, Ordering::AcqRel);
        if PRESENCE_CLEARED.load(Ordering::Acquire)
            || crate::session::lifecycle::state_value() != XUSER_STATE_SIGNED_IN
        {
            due = std::time::Instant::now() + PRESENCE_HEARTBEAT_POLL;
            continue;
        }
        let Some(session) = state::session() else {
            due = std::time::Instant::now() + PRESENCE_HEARTBEAT_POLL;
            continue;
        };
        let published_xuid = PRESENCE_PUBLISHED_XUID.load(Ordering::Acquire);
        let published_suspended = PRESENCE_PUBLISHED_SUSPENDED.load(Ordering::Acquire);
        if published_xuid != session.xuid || published_suspended != suspended {
            // New session, account or suspend mode: publish immediately.
            due = std::time::Instant::now();
        } else if timer_reset {
            // The title just published; wait one heartbeat interval before
            // the next runtime refresh.
            due = std::time::Instant::now() + default_delay;
            continue;
        }
        if std::time::Instant::now() < due {
            continue;
        }

        let recorded = locked(&LAST_PRESENCE_BODY).clone();
        let title_id = crate::runtime::title_id();
        let body = presence_body(suspended, &recorded, title_id);
        let auto_default = suspended || recorded.is_empty();

        let (hint, renewed) = match write_presence(&session, &body, false) {
            Ok(hint) => (hint, false),
            Err(_) => {
                // The cached Xbox Live token may have expired during a long
                // session that published no new presence; renew it once and
                // retry.
                match write_presence(&session, &body, true) {
                    Ok(hint) => (hint, true),
                    Err(reason) => {
                        due = std::time::Instant::now() + default_delay;
                        log::warn(&format!(
                            "Xbox presence heartbeat failed | reason={reason} | next_seconds={}",
                            default_delay.as_secs()
                        ));
                        continue;
                    }
                }
            }
        };
        let next = heartbeat_delay(hint);
        due = std::time::Instant::now() + next;
        PRESENCE_PUBLISHED_XUID.store(session.xuid, Ordering::Release);
        PRESENCE_PUBLISHED_SUSPENDED.store(suspended, Ordering::Release);
        let label = if suspended {
            "Xbox inactive presence heartbeat refreshed"
        } else if auto_default {
            "Xbox presence auto-published"
        } else {
            "Xbox presence heartbeat refreshed"
        };
        let renewal = if renewed { " after token renewal" } else { "" };
        log::info(&format!(
            "{label}{renewal} | next_seconds={} | server_hint={}",
            next.as_secs(),
            hint.is_some()
        ));
    }
}

fn presence_confirmation_due(now: u64) -> bool {
    let mut last = locked(&LAST_PRESENCE_UPDATE_MS);
    if now < *last + PRESENCE_CONFIRMATION_MIN_INTERVAL_MS {
        false
    } else {
        *last = now;
        true
    }
}

fn wait_while_running(seconds: u64) -> Result<(), &'static str> {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(seconds);
    loop {
        if crate::session::lifecycle::process_shutdown_started() {
            return Err("process is shutting down");
        }
        let now = std::time::Instant::now();
        if now >= deadline {
            return Ok(());
        }
        std::thread::sleep((deadline - now).min(std::time::Duration::from_millis(250)));
    }
}

fn confirm_presence_online(session: &Session) -> Result<(), &'static str> {
    for delay in [2u64, 3, 4] {
        wait_while_running(delay)?;
        if presence_is_online(session) {
            return Ok(());
        }
    }
    let title_id = crate::runtime::title_id();
    if title_id == 0 {
        return Err("title id unavailable for the explicit presence write");
    }
    let body = explicit_title_presence_body(title_id);
    if crate::session::lifecycle::process_shutdown_started() {
        return Err("process is shutting down");
    }
    write_presence(session, &body, false)?;
    for delay in [4u64, 4] {
        wait_while_running(delay)?;
        if presence_is_online(session) {
            return Ok(());
        }
    }
    // A token renewed through the title-scoped XSTS chain is the last resort
    // before giving up on this presence update.
    let _ = ensure_fresh_token(session, XBOX_LIVE_RP, true);
    if crate::session::lifecycle::process_shutdown_started() {
        return Err("process is shutting down");
    }
    write_presence(session, &body, true)?;
    for delay in [5u64, 5] {
        wait_while_running(delay)?;
        if presence_is_online(session) {
            return Ok(());
        }
    }
    Err("presence service still reports the account offline")
}

/// Rebuilds the title's latest presence record with an explicit title id.
fn explicit_title_presence_body(title_id: u32) -> Vec<u8> {
    let body = locked(&LAST_PRESENCE_BODY).clone();
    with_title_id(&body, title_id)
}

/// Signed request against the presence service for the current user.
fn presence_request(
    session: &Session,
    method: &str,
    path: &str,
    body: &[u8],
    force_refresh: bool,
) -> Option<(u32, Vec<u8>, Vec<(String, String)>)> {
    let token = ensure_fresh_token(session, XBOX_LIVE_RP, force_refresh).ok()?;
    let authorization = format!("XBL3.0 x={};{}", token.user_hash, token.token);
    let signature = session
        .signing_key
        .sign_request(1, method, path, &authorization, &[], body)
        .ok()?;
    let headers = format!(
        "Authorization: {authorization}\r\nSignature: {signature}\r\nx-xbl-contract-version: 3\r\nAccept-Language: zh-CN,zh\r\nContent-Type: application/json; charset=utf-8\r\nUser-Agent: XboxServicesAPI/2025.10.20260402.0 c\r\n"
    );
    let response = crate::services::xnetworking::request_collecting_headers(
        method,
        &format!("{PRESENCE_HOST}{path}"),
        &headers,
        body,
        Timeouts {
            resolve_ms: 1_200,
            connect_ms: 1_500,
            send_ms: 1_500,
            receive_ms: 2_000,
        },
        &["X-Heartbeat-After"],
    )
    .ok()?;
    Some((response.status, response.body, response.headers))
}

/// Re-asserts the latest presence record. On success returns the next
/// heartbeat delay hint parsed from the response's `X-Heartbeat-After` header
/// when the server provided one (`None` means the caller uses the default).
fn write_presence(
    session: &Session,
    body: &[u8],
    force_refresh: bool,
) -> Result<Option<u32>, &'static str> {
    let path = format!("/users/xuid({})/devices/current/titles/current", session.xuid);
    match presence_request(session, "POST", &path, body, force_refresh) {
        Some((status, _, headers)) if (200..300).contains(&status) => {
            let hint = headers
                .iter()
                .find(|(name, _)| name.eq_ignore_ascii_case("X-Heartbeat-After"))
                .and_then(|(_, value)| parse_heartbeat_after(value));
            Ok(hint)
        }
        Some((status, _, _)) => {
            log::warn(&format!(
                "presence re-assert rejected | http_status={status}"
            ));
            Err("presence re-assert rejected")
        }
        None => Err("presence re-assert request failed"),
    }
}

fn presence_is_online(session: &Session) -> bool {
    let xuid = session.xuid.to_string();
    let body = format!(
        r#"{{"broadcastingOnly":false,"level":"all","onlineOnly":false,"users":["{xuid}"]}}"#
    );
    let path = "/users/batch";
    let Some((status, response, _)) =
        presence_request(session, "POST", path, body.as_bytes(), false)
    else {
        return false;
    };
    if !(200..300).contains(&status) {
        return false;
    }
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(&response) else {
        return false;
    };
    fn has_online(value: &serde_json::Value) -> bool {
        match value {
            serde_json::Value::Object(map) => map.iter().any(|(key, child)| {
                (key == "state" && child.as_str() == Some("Online")) || has_online(child)
            }),
            serde_json::Value::Array(items) => items.iter().any(has_online),
            _ => false,
        }
    }
    has_online(&value)
}

/// Clears the title presence record after an unhandled crash. Runs on a
/// separate thread with a bounded wait so a fault inside a WinHTTP lock or a
/// corrupted caller stack does not deadlock the crash path.
pub fn clear_presence_after_crash(trigger: &str) {
    if state::session().is_none() {
        return;
    }
    if !crate::session::lifecycle::begin_crash_cleanup() {
        return;
    }
    log::warn(&format!(
        "process crash detected; clearing Xbox presence | trigger={trigger}"
    ));
    let (sender, receiver) = std::sync::mpsc::channel();
    match std::thread::Builder::new()
        .name("xgameruntime-presence-crash".to_string())
        .spawn(move || {
            clear_presence_blocking();
            let _ = sender.send(());
        })
    {
        Ok(_) => {
            let _ = receiver.recv_timeout(std::time::Duration::from_millis(4_000));
        }
        Err(error) => {
            log::warn(&format!(
                "unable to start crash presence cleanup thread | reason={error}"
            ));
            clear_presence_blocking();
        }
    }
}

/// Starts presence cleanup without blocking a title thread that is shutting down.
pub fn clear_presence_async() {
    if state::session().is_none() {
        return;
    }
    if let Err(error) = std::thread::Builder::new()
        .name("xgameruntime-presence-exit".to_string())
        .spawn(clear_presence_blocking)
    {
        log::warn(&format!(
            "unable to start presence cleanup thread | reason={error}"
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    static TEST_BODY_LOCK: Mutex<()> = Mutex::new(());

    #[test]
    fn explicit_title_presence_body_adds_or_replaces_the_title_id() {
        let _serialized = TEST_BODY_LOCK.lock().unwrap_or_else(|error| error.into_inner());
        *locked(&LAST_PRESENCE_BODY) =
            br#"{"state":"active","activity":{"richPresence":{"id":"Menus"}}}"#.to_vec();
        let value: serde_json::Value =
            serde_json::from_slice(&explicit_title_presence_body(896_928_775)).unwrap();
        assert_eq!(value["titleId"], "896928775");
        assert_eq!(value["state"], "active");
        assert_eq!(value["activity"]["richPresence"]["id"], "Menus");

        *locked(&LAST_PRESENCE_BODY) =
            br#"{"state":"active","titleId":"1"}"#.to_vec();
        let value: serde_json::Value =
            serde_json::from_slice(&explicit_title_presence_body(896_928_775)).unwrap();
        assert_eq!(value["titleId"], "896928775");
    }

    #[test]
    fn explicit_title_presence_body_keeps_unparseable_records() {
        let _serialized = TEST_BODY_LOCK.lock().unwrap_or_else(|error| error.into_inner());
        *locked(&LAST_PRESENCE_BODY) = b"not json".to_vec();
        assert_eq!(explicit_title_presence_body(896_928_775), b"not json");
        *locked(&LAST_PRESENCE_BODY) = b"[1,2]".to_vec();
        assert_eq!(explicit_title_presence_body(896_928_775), b"[1,2]");
    }

    #[test]
    fn every_relying_party_is_renewed_through_the_same_chain() {
        let now = 1_700_000_000u64;
        let record = |relying_party: &str, expires_at: u64| TokenRecord {
            token: format!("token-{relying_party}"),
            user_hash: "123456789".to_string(),
            relying_party: relying_party.to_string(),
            expires_at,
        };
        // Every relying party, not only Xbox Live, is renewed before expiry.
        for rp in [XBOX_LIVE_RP, ACHIEVEMENTS_RP, crate::session::PLAYFAB_RP,
            crate::session::MULTIPLAYER_RP, crate::session::REALMS_RP,
            crate::session::LICENSING_RP]
        {
            let fresh = record(rp, now + 3600);
            assert!(token_is_usable_at(&fresh, now));
            let near = record(rp, now + 60);
            assert!(!token_is_usable_at(&near, now));
            // Inside the margin the token can still carry a request when the
            // renewal fails; one about to expire cannot.
            assert!(can_continue_with(Some(&near), now));
            let expiring = record(rp, now + 20);
            assert!(!can_continue_with(Some(&expiring), now));
            assert!(!can_continue_with(None, now));
        }
        // The token record is bound to the relying party it was minted for.
        let token = record(crate::session::REALMS_RP, now + 3600);
        assert_eq!(token.relying_party, crate::session::REALMS_RP);
    }

    #[test]
    fn heartbeat_delay_follows_the_official_header_and_default() {
        // Official runtime: X-Heartbeat-After seconds, default 300 s when the
        // header is missing, unparseable, zero or the request failed.
        assert_eq!(parse_heartbeat_after("240"), Some(240));
        assert_eq!(parse_heartbeat_after(" 90 "), Some(90));
        assert_eq!(parse_heartbeat_after("0"), None);
        assert_eq!(parse_heartbeat_after("-5"), None);
        assert_eq!(parse_heartbeat_after("abc"), None);
        assert_eq!(parse_heartbeat_after(""), None);
        assert_eq!(heartbeat_delay(Some(240)), Duration::from_secs(240));
        assert_eq!(
            heartbeat_delay(None),
            Duration::from_secs(u64::from(PRESENCE_HEARTBEAT_DEFAULT_SECONDS))
        );
        assert_eq!(PRESENCE_HEARTBEAT_DEFAULT_SECONDS, 300);
    }

    #[test]
    fn presence_body_uses_the_official_default_and_explicit_title_id() {
        let _serialized = TEST_BODY_LOCK.lock().unwrap_or_else(|error| error.into_inner());
        // Before the title publishes anything, auto-presence uses the official
        // default record verbatim.
        assert_eq!(presence_body(false, b"", 0), DEFAULT_PRESENCE_BODY);
        let default_json: serde_json::Value =
            serde_json::from_slice(&presence_body(false, b"", 896_928_775)).unwrap();
        assert_eq!(default_json["state"], "active");
        assert_eq!(default_json["expiration"], 360);
        assert_eq!(default_json["titleId"], "896928775");

        // With a title record, the active heartbeat keeps its rich presence.
        let recorded = br#"{"state":"active","activity":{"richPresence":{"id":"Menus"}}}"#;
        let active: serde_json::Value =
            serde_json::from_slice(&presence_body(false, recorded, 896_928_775)).unwrap();
        assert_eq!(active["activity"]["richPresence"]["id"], "Menus");
        assert_eq!(active["titleId"], "896928775");

        // While suspended the inactive heartbeat uses the default record with
        // no title rich-presence/activity.
        let inactive: serde_json::Value =
            serde_json::from_slice(&presence_body(true, recorded, 0)).unwrap();
        assert_eq!(inactive["state"], "active");
        assert_eq!(inactive["expiration"], 360);
        assert!(inactive.get("activity").is_none());
        assert_eq!(presence_body(true, recorded, 0), DEFAULT_PRESENCE_BODY);
    }

    #[test]
    fn suspend_flag_round_trips_and_wakes_without_panicking() {
        let _serialized = TEST_BODY_LOCK.lock().unwrap_or_else(|error| error.into_inner());
        let previous = presence_suspended();
        set_presence_suspended(!previous);
        assert_eq!(presence_suspended(), !previous);
        set_presence_suspended(previous);
        assert_eq!(presence_suspended(), previous);
    }

    #[test]
    fn reset_presence_state_forgets_the_previous_accounts_record() {
        let _serialized = TEST_BODY_LOCK.lock().unwrap_or_else(|error| error.into_inner());
        *locked(&LAST_PRESENCE_BODY) = br#"{"state":"active"}"#.to_vec();
        PRESENCE_CLEARED.store(true, Ordering::Release);
        PRESENCE_PUBLISHED_XUID.store(123, Ordering::Release);
        PRESENCE_PUBLISHED_SUSPENDED.store(true, Ordering::Release);
        reset_presence_state();
        assert!(locked(&LAST_PRESENCE_BODY).is_empty());
        assert!(!PRESENCE_CLEARED.load(Ordering::Acquire));
        assert_eq!(PRESENCE_PUBLISHED_XUID.load(Ordering::Acquire), 0);
        assert!(!PRESENCE_PUBLISHED_SUSPENDED.load(Ordering::Acquire));
    }

    #[test]
    fn presence_updates_are_confirmed_at_most_once_per_interval() {
        let base = 10_000_000_000_000;
        assert!(presence_confirmation_due(base));
        assert!(!presence_confirmation_due(base + 1));
        assert!(!presence_confirmation_due(
            base + PRESENCE_CONFIRMATION_MIN_INTERVAL_MS - 1
        ));
        assert!(presence_confirmation_due(base + PRESENCE_CONFIRMATION_MIN_INTERVAL_MS));
    }
}
