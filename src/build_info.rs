// SPDX-License-Identifier: GPL-3.0-only
//! Compile-time version and build metadata embedded in the runtime DLL.

/// Package version (Cargo.toml).
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
/// Short git commit of the build, or `unknown`.
pub const GIT_COMMIT: &str = env!("XGAMERUNTIME_GIT_COMMIT");
/// Rust target triple metadata.
pub const BUILD_TARGET: &str = env!("XGAMERUNTIME_BUILD_TARGET");
pub const BUILD_TARGET_ARCH: &str = env!("XGAMERUNTIME_BUILD_TARGET_ARCH");
pub const BUILD_TARGET_ENV: &str = env!("XGAMERUNTIME_BUILD_TARGET_ENV");
pub const BUILD_PROFILE: &str = env!("XGAMERUNTIME_BUILD_PROFILE");
pub const RUSTC_VERSION: &str = env!("XGAMERUNTIME_RUSTC_VERSION");
pub const SOURCE_DATE_EPOCH: &str = env!("XGAMERUNTIME_SOURCE_DATE_EPOCH");

/// Machine-readable marker embedded in the DLL and read by BMCBL to report
/// the installed runtime version without relying on versioned directories.
pub const VERSION_MARKER: &str = concat!("XGAMERUNTIME_VERSION=", env!("CARGO_PKG_VERSION"), ";");
