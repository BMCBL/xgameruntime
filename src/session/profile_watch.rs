// SPDX-License-Identifier: GPL-3.0-only
//! Account profile fetch: reads the signed-in account's profile from Xbox
//! Live after sign-in / session replacement (matching the official runtime's
//! FetchProfile/FetchPicture step in its add-user flow) and dispatches XUser
//! change events when the gamertag or gamer picture differs from the cached
//! values. The official 2610 runtime has no periodic profile polling timer.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use crate::abi::{XUSER_CHANGE_EVENT_GAMER_PICTURE, XUSER_CHANGE_EVENT_GAMERTAG};
use crate::log;
use crate::services::xnetworking::{self, Timeouts};
use crate::session::refresh;
use crate::session::{Session, XBOX_LIVE_RP};
use crate::session::state;

const PROFILE_URL: &str = "https://profile.xboxlive.com/users/batch/profile/settings";
const PROFILE_TARGET: &str = "/users/batch/profile/settings";
/// The size limit the launcher applies to a cached gamer picture.
const MAX_PICTURE_BYTES: usize = 96 * 1024;

struct KnownState {
    xuid: u64,
    gamertag: String,
    picture_url: String,
}

static KNOWN: Mutex<Option<KnownState>> = Mutex::new(None);
static REFRESHING: AtomicBool = AtomicBool::new(false);

/// Fetches the account profile once after sign-in or a session update. Safe to
/// call again on every session install, account switch or revalidation; a
/// concurrent refresh is coalesced.
pub fn refresh_after_sign_in() {
    if state::session().is_none() {
        return;
    }
    if REFRESHING.swap(true, Ordering::AcqRel) {
        return;
    }
    if let Err(error) = std::thread::Builder::new()
        .name("xgameruntime-profile".to_string())
        .spawn(|| {
            if crate::session::lifecycle::state_value() == crate::abi::XUSER_STATE_SIGNED_IN
                && let Some(session) = state::session()
            {
                poll(&session);
            }
            REFRESHING.store(false, Ordering::Release);
        })
    {
        REFRESHING.store(false, Ordering::Release);
        log::warn(&format!(
            "unable to start account profile fetch | reason={error}"
        ));
    }
}

/// Resets the baseline after an account switch so the new account's first
/// profile is recorded instead of compared against the previous one.
pub fn reset() {
    *KNOWN.lock().unwrap_or_else(|error| error.into_inner()) = None;
}

fn find_setting<'a>(settings: &'a [(String, String)], id: &str) -> Option<&'a str> {
    settings
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(id))
        .map(|(_, value)| value.as_str())
}

fn poll(session: &Session) {
    let token = match refresh::ensure_fresh_token(session, XBOX_LIVE_RP, false) {
        Ok(token) => token,
        Err(_) => return,
    };
    let authorization = format!("XBL3.0 x={};{}", token.user_hash, token.token);
    let body = match serde_json::to_vec(&serde_json::json!({
        "userIds": [session.xuid.to_string()],
        "settings": ["GameDisplayName", "GameDisplayPicRaw", "Gamerscore", "Gamertag"]
    })) {
        Ok(body) => body,
        Err(_) => return,
    };
    let signature = match session.signing_key.sign_request(
        1,
        "POST",
        PROFILE_TARGET,
        &authorization,
        &[],
        &body,
    ) {
        Ok(signature) => signature,
        Err(_) => return,
    };
    let headers = format!(
        "Authorization: {authorization}\r\nSignature: {signature}\r\nx-xbl-contract-version: 2\r\nAccept: application/json\r\nContent-Type: application/json; charset=utf-8\r\nAccept-Language: en-US\r\nUser-Agent: XboxServicesAPI/2025.10.20260402.0 c\r\n"
    );
    let response = match crate::services::xnetworking::request(
        "POST",
        PROFILE_URL,
        &headers,
        &body,
        Timeouts {
            resolve_ms: 1_200,
            connect_ms: 1_500,
            send_ms: 1_500,
            receive_ms: 2_000,
        },
    ) {
        Ok(response) => response,
        Err(error) => {
            log::warn(&format!(
                "account state poll failed | reason={error}"
            ));
            return;
        }
    };
    if !(200..300).contains(&response.status) {
        log::warn(&format!(
            "account state poll rejected | http_status={}",
            response.status
        ));
        return;
    }
    let document: serde_json::Value = match serde_json::from_slice(&response.body) {
        Ok(document) => document,
        Err(_) => return,
    };
    let Some(user) = document
        .get("profileUsers")
        .and_then(serde_json::Value::as_array)
        .and_then(|users| {
            users.iter().find(|user| {
                user.get("id")
                    .and_then(serde_json::Value::as_str)
                    .is_some_and(|id| id == session.xuid.to_string())
            })
        })
    else {
        return;
    };
    let settings: Vec<(String, String)> = user
        .get("settings")
        .and_then(serde_json::Value::as_array)
        .map(|settings| {
            settings
                .iter()
                .filter_map(|setting| {
                    Some((
                        setting.get("id")?.as_str()?.to_owned(),
                        setting.get("value")?.as_str()?.to_owned(),
                    ))
                })
                .collect()
        })
        .unwrap_or_default();
    let Some(gamertag) = find_setting(&settings, "Gamertag").filter(|value| !value.is_empty())
    else {
        return;
    };
    let picture_url = find_setting(&settings, "GameDisplayPicRaw")
        .filter(|value| value.starts_with("https://"))
        .unwrap_or_default()
        .to_owned();

    let baseline = {
        let mut known = KNOWN.lock().unwrap_or_else(|error| error.into_inner());
        match known.as_ref() {
            Some(previous) if previous.xuid == session.xuid => {
                let gamertag_changed = previous.gamertag != gamertag;
                let picture_changed = previous.picture_url != picture_url;
                let snapshot = (gamertag_changed, picture_changed);
                if snapshot != (false, false) {
                    *known = Some(KnownState {
                        xuid: session.xuid,
                        gamertag: gamertag.to_owned(),
                        picture_url: picture_url.clone(),
                    });
                }
                Some(snapshot)
            }
            _ => {
                *known = Some(KnownState {
                    xuid: session.xuid,
                    gamertag: gamertag.to_owned(),
                    picture_url: picture_url.clone(),
                });
                None
            }
        }
    };

    match baseline {
        None => {
            // First look at this account: record it and refresh the cached
            // identity without pretending it changed.
            crate::xuser::interface::apply_profile_state(gamertag, None);
            log::info("Xbox account state watcher recorded the current profile");
        }
        Some((gamertag_changed, picture_changed)) => {
            if gamertag_changed {
                crate::xuser::interface::apply_profile_state(gamertag, None);
                log::info("Xbox account gamertag changed; notifying the title");
                crate::session::lifecycle::dispatch_change_event(XUSER_CHANGE_EVENT_GAMERTAG);
            }
            if picture_changed && !picture_url.is_empty() {
                if let Some(bytes) = download_picture(&picture_url) {
                    crate::xuser::interface::apply_profile_state(gamertag, Some(bytes));
                    log::info("Xbox account gamer picture changed; notifying the title");
                    crate::session::lifecycle::dispatch_change_event(XUSER_CHANGE_EVENT_GAMER_PICTURE);
                }
            }
        }
    }
}

fn download_picture(url: &str) -> Option<Vec<u8>> {
    let response = crate::services::xnetworking::request(
        "GET",
        url,
        "Accept: image/*\r\nUser-Agent: XboxServicesAPI/2025.10.20260402.0 c\r\n",
        &[],
        Timeouts {
            resolve_ms: 1_200,
            connect_ms: 1_500,
            send_ms: 1_500,
            receive_ms: 2_000,
        },
    )
    .ok()?;
    if !(200..300).contains(&response.status)
        || response.body.is_empty()
        || response.body.len() > MAX_PICTURE_BYTES
        || !response.body.starts_with(b"\x89PNG\r\n\x1a\n")
    {
        return None;
    }
    Some(response.body)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_lookup_is_case_insensitive() {
        let settings = vec![
            ("Gamertag".to_string(), "Tester".to_string()),
            ("GameDisplayPicRaw".to_string(), "https://example.invalid/a".to_string()),
        ];
        assert_eq!(find_setting(&settings, "gamertag"), Some("Tester"));
        assert_eq!(find_setting(&settings, "missing"), None);
    }
}
