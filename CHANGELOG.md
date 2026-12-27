# Changelog

## 0.1.1 (2026-12-27)

- 编译期内嵌版本与构建信息（`build.rs` 写入 Windows 版本资源与
  `XGAMERUNTIME_VERSION=<version>;` 标记），启动器直接从 DLL 读取版本，无需版本子目录。
- CI 对齐加载器触发方式：`master`、`release/v*`、`v*` 标签与 PR；tag 或 `release/v*`
  发布 Release，同时提供版本化附件与 `releases/latest/download/` 稳定别名附件。
- 社交资料读取对齐官方流程：登录/会话更新时抓取一次个人资料，移除周期定时轮询。

## 0.1.0 (2026-12-27)

- First official xgameruntime release: Rust implementation of the Windows x64
  `xgameruntime.dll` interfaces for Minecraft Bedrock under Wine/Proton on
  Linux (and macOS Wine setups through BMCBL), covering XUser lifecycle and
  token/signature services, XGame/XSystem/XNetworking, XGameSave (Impl1-Impl3
  folder store and Impl4 PFXGameSave contract), XTaskQueue/XAsync, store,
  package, persistent local storage, accessibility, app capture, game UI,
  events, invites, protocol/activation, display, launcher, device and error
  reporting surfaces.
- Official 2610-runtime presence semantics: automatic default presence
  publication on session install, `X-Heartbeat-After`-scheduled heartbeats
  with the official 300 s fallback, suspend/resume pause and inactive presence
  support, per-relying-party XSTS renewal and sign-out/exit presence cleanup.
