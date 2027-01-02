// SPDX-License-Identifier: GPL-3.0-only
//! Remaining X-prefixed runtime classes: networking, watchdog, package,
//! save/streaming/UI/invite/event/protocol/activation surfaces, display,
//! launcher, error reporting, accessibility, app capture and persistent
//! local storage. Each file implements one official runtime class.

pub(crate) mod xaccessibility;
pub(crate) mod xappcapture;
pub(crate) mod xdisplay;
pub(crate) mod xerror;
pub(crate) mod xgame_activation;
pub(crate) mod xgame_event;
pub(crate) mod xgame_invite;
pub(crate) mod xgame_protocol;
pub(crate) mod xgame_ui;
pub(crate) mod xgamestreaming;
pub(crate) mod xlauncher;
pub(crate) mod xnetworking;
pub(crate) mod xpackage;
pub(crate) mod xpersistent_local_storage;
pub(crate) mod watchdog;
