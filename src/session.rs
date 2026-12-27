// SPDX-License-Identifier: GPL-3.0-only
//! Managed Xbox session delivered by the launcher through the loader.

use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::Deserialize;
use std::sync::RwLock;
use std::time::{SystemTime, UNIX_EPOCH};
use zeroize::{Zeroize, ZeroizeOnDrop};

use crate::abi::{
    XUSER_AGE_GROUP_ADULT, XUSER_AGE_GROUP_CHILD, XUSER_AGE_GROUP_TEEN, XUSER_AGE_GROUP_UNKNOWN,
    XUserLocalId,
};
use crate::crypto::SigningKey;

pub const XBOX_LIVE_RP: &str = "http://xboxlive.com";
pub const ACHIEVEMENTS_RP: &str = "https://achievements.xboxlive.com";
pub const PLAYFAB_RP: &str = "https://b980a380.minecraft.playfabapi.com/";
pub const MULTIPLAYER_RP: &str = "https://multiplayer.minecraft.net/";
pub const REALMS_RP: &str = "https://pocket.realms.minecraft.net/";
pub const LICENSING_RP: &str = "http://licensing.xboxlive.com";

const MIN_TOKEN_REMAINING_SECONDS: u64 = 30;
const MAX_GAMER_PICTURE_BYTES: usize = 128 * 1024;
const PNG_SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];

#[derive(Clone, Zeroize, ZeroizeOnDrop)]
pub struct TokenRecord {
    pub token: String,
    pub user_hash: String,
    #[zeroize(skip)]
    pub relying_party: String,
    #[zeroize(skip)]
    pub expires_at: u64,
}

#[derive(Zeroize, ZeroizeOnDrop)]
pub struct RefreshCredentials {
    pub user_token: String,
    pub rps_device_token: String,
    pub title_token: String,
}

pub struct Session {
    pub xuid: u64,
    pub local_id: XUserLocalId,
    pub gamertag: String,
    pub modern_gamertag: Option<String>,
    pub modern_gamertag_suffix: Option<String>,
    pub unique_modern_gamertag: Option<String>,
    pub age_group: u32,
    pub privileges: Vec<u32>,
    pub tokens: RwLock<Vec<TokenRecord>>,
    pub refresh_credentials: Option<RefreshCredentials>,
    pub signing_key: SigningKey,
    pub gamer_picture_png: Option<Vec<u8>>,
}

impl std::fmt::Debug for Session {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Session")
            .field("xuid", &self.xuid)
            .field("gamertag", &self.gamertag)
            .field("age_group", &self.age_group)
            .field("token_count", &self.tokens.read().map(|tokens| tokens.len()).unwrap_or(0))
            .field("has_gamer_picture", &self.gamer_picture_png.is_some())
            .finish()
    }
}

impl Session {
    pub fn token_for_relying_party(&self, relying_party: &str) -> Option<TokenRecord> {
        let tokens = self.tokens.read().unwrap_or_else(|error| error.into_inner());
        if relying_party == XBOX_LIVE_RP
            && let Some(xsts) = tokens
                .iter()
                .find(|token| token.relying_party == ACHIEVEMENTS_RP)
        {
            return Some(xsts.clone());
        }
        tokens
            .iter()
            .find(|token| token.relying_party == relying_party)
            .cloned()
    }

    #[allow(dead_code)]
    pub fn token_for_url(&self, url: &str) -> Option<TokenRecord> {
        self.token_for_relying_party(relying_party_for_url(url))
    }

    pub fn update_token(
        &self,
        relying_party: &str,
        token: String,
        user_hash: String,
        expires_at: u64,
    ) {
        let mut tokens = self.tokens.write().unwrap_or_else(|error| error.into_inner());
        let stored_relying_party = if relying_party == XBOX_LIVE_RP
            && tokens
                .iter()
                .any(|entry| entry.relying_party == ACHIEVEMENTS_RP)
        {
            ACHIEVEMENTS_RP
        } else {
            relying_party
        };
        let refreshed = TokenRecord {
            token,
            user_hash,
            relying_party: stored_relying_party.to_string(),
            expires_at,
        };
        if let Some(existing) = tokens
            .iter_mut()
            .find(|entry| entry.relying_party == stored_relying_party)
        {
            *existing = refreshed;
        } else {
            tokens.push(refreshed);
        }
    }
}

#[derive(Deserialize, Zeroize, ZeroizeOnDrop)]
struct WireDocument {
    ecc_private_blob_b64: String,
    xbl_xuid: String,
    xbl_gamertag: String,
    #[serde(default)]
    xbl_age_group: Option<String>,
    #[serde(default)]
    xbl_privileges: Option<String>,
    #[serde(default)]
    xbl_modern_gamertag: Option<String>,
    #[serde(default)]
    xbl_modern_gamertag_suffix: Option<String>,
    #[serde(default)]
    xbl_unique_modern_gamertag: Option<String>,

    xbl_token: String,
    xbl_uhs: String,
    xbl_token_expiry_epoch: String,

    #[serde(default)]
    user_token: Option<String>,
    #[serde(default)]
    rps_device_token: Option<String>,
    #[serde(default)]
    title_token: Option<String>,

    #[serde(default)]
    achievements_token: Option<String>,
    #[serde(default)]
    achievements_uhs: Option<String>,
    #[serde(default)]
    achievements_expiry_epoch: Option<String>,

    sisu_token: String,
    sisu_uhs: String,
    #[serde(default)]
    sisu_rp: Option<String>,
    sisu_expiry_epoch: String,

    mp_token: String,
    mp_uhs: String,
    #[serde(default)]
    mp_rp: Option<String>,
    mp_expiry_epoch: String,

    realms_token: String,
    realms_uhs: String,
    #[serde(default)]
    realms_rp: Option<String>,
    realms_expiry_epoch: String,

    #[serde(default)]
    lic_token: Option<String>,
    #[serde(default)]
    lic_uhs: Option<String>,
    #[serde(default)]
    lic_rp: Option<String>,
    #[serde(default)]
    lic_expiry_epoch: Option<String>,

    #[serde(default)]
    gamer_picture_b64: Option<String>,
}

pub fn parse_session(payload: &[u8]) -> Result<Session, String> {
    let document: WireDocument = serde_json::from_slice(payload)
        .map_err(|_| "pre-authentication payload is not valid JSON".to_string())?;

    let mut private_blob = STANDARD
        .decode(&document.ecc_private_blob_b64)
        .map_err(|_| "invalid P-256 private key encoding".to_string())?;
    let signing_key = SigningKey::from_bcrypt_blob(std::mem::take(&mut private_blob))?;
    private_blob.zeroize();

    let xuid = parse_nonzero_decimal(&document.xbl_xuid)
        .ok_or_else(|| "invalid XUID".to_string())?;
    let local_id = parse_nonzero_decimal(&document.xbl_uhs).unwrap_or(xuid);
    if document.xbl_gamertag.trim().is_empty()
        || document.xbl_gamertag.chars().count() > 256
        || document.xbl_gamertag.chars().any(char::is_control)
    {
        return Err("invalid gamertag".to_string());
    }
    let age_group = match document
        .xbl_age_group
        .as_deref()
        .unwrap_or_default()
        .to_ascii_lowercase()
        .as_str()
    {
        "child" => XUSER_AGE_GROUP_CHILD,
        "teen" | "teenager" => XUSER_AGE_GROUP_TEEN,
        "adult" => XUSER_AGE_GROUP_ADULT,
        _ => XUSER_AGE_GROUP_UNKNOWN,
    };
    let mut privileges = document
        .xbl_privileges
        .as_deref()
        .unwrap_or_default()
        .split(|character: char| character.is_ascii_whitespace() || character == ',')
        .filter_map(|value| value.parse::<u32>().ok())
        .collect::<Vec<_>>();
    privileges.sort_unstable();
    privileges.dedup();

    let mut tokens = vec![
        make_token(
            &document.xbl_token,
            &document.xbl_uhs,
            XBOX_LIVE_RP,
            &document.xbl_token_expiry_epoch,
        )?,
        make_token(
            &document.sisu_token,
            &document.sisu_uhs,
            checked_rp(document.sisu_rp.as_deref(), PLAYFAB_RP)?,
            &document.sisu_expiry_epoch,
        )?,
        make_token(
            &document.mp_token,
            &document.mp_uhs,
            checked_rp(document.mp_rp.as_deref(), MULTIPLAYER_RP)?,
            &document.mp_expiry_epoch,
        )?,
        make_token(
            &document.realms_token,
            &document.realms_uhs,
            checked_rp(document.realms_rp.as_deref(), REALMS_RP)?,
            &document.realms_expiry_epoch,
        )?,
    ];

    match (
        document.achievements_token.as_deref(),
        document.achievements_uhs.as_deref(),
        document.achievements_expiry_epoch.as_deref(),
    ) {
        (None, None, None) => {}
        (Some(token), Some(uhs), Some(expiry)) => tokens.push(make_token(
            token,
            uhs,
            ACHIEVEMENTS_RP,
            expiry,
        )?),
        _ => return Err("incomplete Xbox achievements token".to_string()),
    }

    match (
        document.lic_token.as_deref(),
        document.lic_uhs.as_deref(),
        document.lic_expiry_epoch.as_deref(),
    ) {
        (None, None, None) => {}
        (Some(token), Some(uhs), Some(expiry)) => tokens.push(make_token(
            token,
            uhs,
            checked_rp(document.lic_rp.as_deref(), LICENSING_RP)?,
            expiry,
        )?),
        _ => return Err("incomplete licensing token".to_string()),
    }

    let gamer_picture_png = match document
        .gamer_picture_b64
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        Some(encoded) => {
            let bytes = STANDARD
                .decode(encoded)
                .map_err(|_| "invalid gamer picture encoding".to_string())?;
            if bytes.len() > MAX_GAMER_PICTURE_BYTES || !bytes.starts_with(&PNG_SIGNATURE) {
                return Err("invalid gamer picture payload".to_string());
            }
            Some(bytes)
        }
        None => None,
    };

    let refresh_credentials = match (
        document.user_token.as_deref(),
        document.rps_device_token.as_deref(),
        document.title_token.as_deref(),
    ) {
        (Some(user_token), Some(rps_device_token), Some(title_token))
            if !user_token.is_empty()
                && !rps_device_token.is_empty()
                && !title_token.is_empty() =>
        {
            Some(RefreshCredentials {
                user_token: user_token.to_string(),
                rps_device_token: rps_device_token.to_string(),
                title_token: title_token.to_string(),
            })
        }
        _ => None,
    };

    Ok(Session {
        xuid,
        local_id: XUserLocalId { value: local_id },
        gamertag: document.xbl_gamertag.trim().to_string(),
        modern_gamertag: non_empty(document.xbl_modern_gamertag.clone()),
        modern_gamertag_suffix: non_empty(document.xbl_modern_gamertag_suffix.clone()),
        unique_modern_gamertag: non_empty(document.xbl_unique_modern_gamertag.clone()),
        age_group,
        privileges,
        tokens: RwLock::new(tokens),
        refresh_credentials,
        signing_key,
        gamer_picture_png,
    })
}

fn non_empty(value: Option<String>) -> Option<String> {
    value
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

fn make_token(
    value: &str,
    user_hash: &str,
    relying_party: &str,
    expiry: &str,
) -> Result<TokenRecord, String> {
    let expires_at = expiry
        .parse::<u64>()
        .map_err(|_| "invalid token expiry".to_string())?;
    if value.is_empty()
        || parse_nonzero_decimal(user_hash).is_none()
        || relying_party.is_empty()
        || expires_at <= now_epoch().saturating_add(MIN_TOKEN_REMAINING_SECONDS)
    {
        return Err("invalid or expired Xbox token".to_string());
    }
    Ok(TokenRecord {
        token: value.to_string(),
        user_hash: user_hash.to_string(),
        relying_party: relying_party.to_string(),
        expires_at,
    })
}

fn checked_rp<'a>(provided: Option<&'a str>, expected: &'a str) -> Result<&'a str, String> {
    match provided {
        Some(value) if value != expected => Err("unexpected Xbox relying party".to_string()),
        Some(value) => Ok(value),
        None => Ok(expected),
    }
}

fn parse_nonzero_decimal(value: &str) -> Option<u64> {
    if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    value.parse().ok().filter(|value| *value != 0)
}

pub fn relying_party_for_url(url: &str) -> &'static str {
    let Some(host) = url_host(url) else {
        return XBOX_LIVE_RP;
    };
    if matches!(
        host.as_str(),
        "collections.mp.microsoft.com"
            | "purchase.mp.microsoft.com"
            | "displaycatalog.mp.microsoft.com"
            | "inventory.xboxlive.com"
            | "licensing.xboxlive.com"
            | "licensing.mp.microsoft.com"
    ) || host.ends_with(".licensing.commerce.microsoft.com")
    {
        LICENSING_RP
    } else if host == "playfabapi.com" || host.ends_with(".playfabapi.com") {
        PLAYFAB_RP
    } else if host == "multiplayer.minecraft.net" || host.ends_with(".multiplayer.minecraft.net") {
        MULTIPLAYER_RP
    } else if matches!(
        host.as_str(),
        "pocket.realms.minecraft.net"
            | "bedrock.frontend.realms.minecraft-services.net"
            | "bedrock.frontendlegacy.realms.minecraft-services.net"
    ) {
        REALMS_RP
    } else {
        XBOX_LIVE_RP
    }
}

pub fn url_host(url: &str) -> Option<String> {
    let authority = url.split_once("://")?.1;
    let end = authority
        .char_indices()
        .find_map(|(index, character)| matches!(character, '/' | '?' | '#').then_some(index))
        .unwrap_or(authority.len());
    let authority = &authority[..end];
    let host_port = authority.rsplit_once('@').map_or(authority, |(_, host)| host);
    let host = if let Some(value) = host_port.strip_prefix('[') {
        value.split_once(']')?.0
    } else {
        host_port.split_once(':').map_or(host_port, |(host, _)| host)
    };
    (!host.is_empty()).then(|| host.to_ascii_lowercase())
}

pub fn request_target_from_url(url: &str) -> Option<String> {
    let authority = url.split_once("://")?.1;
    if authority.is_empty() {
        return None;
    }
    let start = authority
        .char_indices()
        .find_map(|(index, character)| matches!(character, '/' | '?' | '#').then_some(index));
    let Some(start) = start else {
        return Some("/".to_string());
    };
    let suffix = &authority[start..];
    if suffix.starts_with('#') {
        return Some("/".to_string());
    }
    let suffix = suffix.split_once('#').map_or(suffix, |(value, _)| value);
    if suffix.starts_with('?') {
        Some(format!("/{suffix}"))
    } else {
        Some(suffix.to_string())
    }
}

fn now_epoch() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn wire() -> serde_json::Value {
        let expiry = (now_epoch() + 3600).to_string();
        let mut blob = vec![0u8; 104];
        blob[..4].copy_from_slice(&0x3253_4345u32.to_le_bytes());
        blob[4..8].copy_from_slice(&32u32.to_le_bytes());
        blob[8..40].fill(1);
        blob[40..72].fill(2);
        blob[72..104].fill(3);
        json!({
            "ecc_private_blob_b64": STANDARD.encode(blob),
            "xbl_xuid": "2535411111111111",
            "xbl_gamertag": "Tester",
            "xbl_age_group": "Adult",
            "xbl_privileges": "185 254 254",
            "xbl_uhs": "123456789",
            "xbl_modern_gamertag": "Tester",
            "xbl_modern_gamertag_suffix": "1234",
            "xbl_unique_modern_gamertag": "Tester#1234",
            "xbl_token": "xbl",
            "xbl_token_expiry_epoch": expiry,
            "user_token": "user",
            "rps_device_token": "device-rps",
            "title_token": "title",
            "achievements_token": "xsts",
            "achievements_uhs": "123456789",
            "achievements_expiry_epoch": expiry,
            "sisu_token": "sisu",
            "sisu_uhs": "123456789",
            "sisu_expiry_epoch": expiry,
            "mp_token": "mp",
            "mp_uhs": "123456789",
            "mp_expiry_epoch": expiry,
            "realms_token": "realms",
            "realms_uhs": "123456789",
            "realms_expiry_epoch": expiry
        })
    }

    #[test]
    fn parses_full_session_and_prefers_xsts_for_xbox_live() {
        let session = parse_session(&serde_json::to_vec(&wire()).unwrap()).unwrap();
        assert_eq!(session.gamertag, "Tester");
        assert_eq!(session.unique_modern_gamertag.as_deref(), Some("Tester#1234"));
        assert_eq!(session.privileges, vec![185, 254]);
        let token = session
            .token_for_url("https://achievements.xboxlive.com/users/xuid(1)/achievements")
            .unwrap();
        assert_eq!(token.relying_party, ACHIEVEMENTS_RP);
        assert_eq!(token.token, "xsts");
        let refresh = session.refresh_credentials.as_ref().expect("refresh material");
        assert_eq!(refresh.user_token, "user");
        assert_eq!(refresh.rps_device_token, "device-rps");
        assert_eq!(refresh.title_token, "title");
        session.update_token(
            XBOX_LIVE_RP,
            "fresh".to_string(),
            "123456789".to_string(),
            now_epoch() + 3600,
        );
        let updated = session
            .token_for_url("https://userpresence.xboxlive.com/users/xuid(1)/presence")
            .unwrap();
        assert_eq!(updated.token, "fresh");
    }

    #[test]
    fn rejects_expired_tokens() {
        let mut value = wire();
        value["mp_expiry_epoch"] = "1".into();
        assert!(parse_session(&serde_json::to_vec(&value).unwrap()).is_err());
    }

    #[test]
    fn routes_relying_parties() {
        assert_eq!(
            relying_party_for_url("https://b980a380.minecraft.playfabapi.com/Client/Login"),
            PLAYFAB_RP
        );
        assert_eq!(
            relying_party_for_url("https://multiplayer.minecraft.net/authentication"),
            MULTIPLAYER_RP
        );
        assert_eq!(
            relying_party_for_url("https://presence.xboxlive.com/presence"),
            XBOX_LIVE_RP
        );
    }
}
