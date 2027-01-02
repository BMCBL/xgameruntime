// SPDX-License-Identifier: GPL-3.0-only
//! Process-local session ownership for the runtime.
//!
//! Credentials arrive once from the launcher (directly over the stdin pipe or
//! forwarded in memory by BLoader) and are never written to disk.

use std::sync::{Arc, Once, OnceLock, RwLock};

use crate::log;
use crate::session::{Session, parse_session};
use crate::session::transport;

static SESSION: OnceLock<RwLock<Option<Arc<Session>>>> = OnceLock::new();
static INITIALIZED: Once = Once::new();
static INSTALLED_BY_HOST: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

fn session_cell() -> &'static RwLock<Option<Arc<Session>>> {
    SESSION.get_or_init(|| RwLock::new(None))
}

fn initialize_from_transport() {
    INITIALIZED.call_once(|| {
        if INSTALLED_BY_HOST.load(std::sync::atomic::Ordering::Acquire) {
            return;
        }
        if !transport::transport_requested() {
            return;
        }
        match transport::receive_from_stdin() {
            Ok(Some(received)) => {
                log::info(&format!(
                    "received host session over stdin pipe | gamertag={} | xuid={}",
                    received.session.gamertag, received.session.xuid
                ));
                *session_cell().write().unwrap_or_else(|error| error.into_inner()) =
                    Some(Arc::new(received.session));
                crate::session::refresh::start_presence_session();
            }
            Ok(None) => {}
            Err(error) => {
                log::warn(&format!(
                    "stdin credential transport rejected or unavailable | reason={error}"
                ));
            }
        }
    });
}

pub fn session() -> Option<Arc<Session>> {
    initialize_from_transport();
    session_cell()
        .read()
        .unwrap_or_else(|error| error.into_inner())
        .clone()
}

pub fn has_session() -> bool {
    session().is_some()
}

/// Marks that the session came from the in-process loader handoff, so a
/// direct stdin transport is never consulted again.
pub fn mark_host_installed() {
    INSTALLED_BY_HOST.store(true, std::sync::atomic::Ordering::Release);
}

/// Installs a session forwarded by BLoader in process memory.
#[allow(dead_code)]
pub fn install_from_payload(payload: &[u8]) -> Result<(), String> {
    if payload.is_empty() {
        return Err("empty host session payload".to_string());
    }
    let session = parse_session(payload)?;
    mark_host_installed();
    *session_cell().write().unwrap_or_else(|error| error.into_inner()) =
        Some(Arc::new(session));
    crate::session::refresh::start_presence_session();
    Ok(())
}

/// Test-only session installation.
#[cfg(test)]
pub fn install_test_session(session: Session) {
    INSTALLED_BY_HOST.store(true, std::sync::atomic::Ordering::Release);
    *session_cell().write().unwrap_or_else(|error| error.into_inner()) =
        Some(Arc::new(session));
}

#[allow(dead_code)]
pub fn replace_session(session: Arc<Session>) {
    INSTALLED_BY_HOST.store(true, std::sync::atomic::Ordering::Release);
    *session_cell().write().unwrap_or_else(|error| error.into_inner()) = Some(session);
}
