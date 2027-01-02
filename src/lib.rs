// SPDX-License-Identifier: GPL-3.0-only
//! Rust xgameruntime.dll for Windows x64 under Wine/Proton.
//!
//! Credentials arrive in memory from the launcher through BLoader. The
//! exported XGameRuntimeSetHostSession entry is the loader handoff; direct
//! stdin transport is supported as a fallback when the loader is absent.

#![allow(unsafe_op_in_unsafe_fn)]
#![allow(non_snake_case)]

mod abi;
mod build_info;
mod crypto;
mod lifecycle;
mod log;
mod profile_watch;
#[cfg(all(windows, target_arch = "x86_64"))]
mod msvc_intrinsics;
mod network;
mod refresh;
mod runtime;
mod session;
mod state;
mod threading;
mod token;
mod transport;
mod watchdog;
mod xaccessibility;
mod xappcapture;
mod xasync;
mod xdisplay;
mod xerror;
mod xgame_activation;
mod xgame_event;
mod xgame_invite;
mod xgame_protocol;
#[path = "xgamestreaming.rs"]
mod xgame_streaming;
mod xgame_ui;
mod xgamesave;
mod xlauncher;
mod xpackage;
mod xpersistent_local_storage;
mod xstore;
mod xstore_forward;
mod xstore_license;
mod xuser;
mod xuser_device;
