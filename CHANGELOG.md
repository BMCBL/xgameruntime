# Changelog

## 0.2.0 (2027-01-02)

- XStore 游戏许可证查询接入真实微软授权：
  - `XStoreQueryLicenseTokenAsync`（槽 43-45）不再返回空串：产品 ID 与
    customDeveloperString 原样转发给启动器，由其向微软 licensing 服务申请
    微软签名的 license token（JWT），每次查询动态申请、只在查询期间持有。
  - `XStoreQueryGameLicenseAsync`（槽 28-29）不再返回伪造的有效授权：由
    启动器返回微软 licensing 服务的真实结果，无权益时游戏展示自己的
    未拥有提示。
  - 新增 `XGameRuntimeSetLicenseForwarder` / `XGameRuntimeDeliverLicenseAnswer`
    导出：BLoader 在进程内注册转发函数，与 `XGameRuntimeSetHostSession`
    相同的加载器交接模式。查询文档与令牌不落盘、不进环境变量或注册表；
    启动器的 Store 凭据绝不进入游戏进程。
- 未注册转发器（旧加载器或未走托管登录）时两类查询立即以 Store 错误失败，
  行为与商店不可达一致，等待预算 90 秒且通过延迟回调轮询，不占用标题队列。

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
