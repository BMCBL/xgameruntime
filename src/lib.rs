// SPDX-License-Identifier: GPL-3.0-only
//! Rust xgameruntime.dll for Windows x64 under Wine/Proton.
//!
//! Credentials arrive in memory from the launcher through BLoader. The
//! exported XGameRuntimeSetHostSession entry is the loader handoff; direct
//! stdin transport is supported as a fallback when the loader is absent.
//!
//! 源码按功能域组织：每个目录是一条完整的功能链，目录名即职责——
//! - `session/`：登录凭证整条链（启动器交付、令牌、刷新、生命周期、档案）
//! - `xuser/`：XUser 与设备接口
//! - `xstore/`：XStore 目录查询与真实游戏许可证
//! - `xasync/`：XTaskQueue 线程实现与 XAsync provider
//! - `xgamesave/`：XGameSave 本地存档
//! - `services/`：其余 X 运行时类（网络、包、UI、邀请、事件……）
//! - `runtime.rs`：DLL 导出表与 QueryApiImpl 分发

#![allow(unsafe_op_in_unsafe_fn)]
#![allow(non_snake_case)]

mod runtime;
mod session;
mod services;
mod xasync;
mod xgamesave;
mod xstore;
mod xuser;

// 顶层共享服务
mod abi;
mod build_info;
mod crypto;
mod log;
#[cfg(all(windows, target_arch = "x86_64"))]
mod msvc_intrinsics;
