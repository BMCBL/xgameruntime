// SPDX-License-Identifier: GPL-3.0-only
//! Login credential chain: the whole session lifecycle from wire format to
//! token refresh, delivered by the launcher through the loader.

pub(crate) mod lifecycle;
pub(crate) mod profile_watch;
pub(crate) mod refresh;
pub(crate) mod state;
pub(crate) mod token;
pub(crate) mod transport;
pub(crate) mod wire;

pub use wire::{relying_party_for_url, Session, TokenRecord};
pub(crate) use wire::{parse_session, request_target_from_url, url_host};
pub(crate) use wire::{
    ACHIEVEMENTS_RP, LICENSING_RP, MULTIPLAYER_RP, PLAYFAB_RP, REALMS_RP, XBOX_LIVE_RP,
    RefreshCredentials,
};
