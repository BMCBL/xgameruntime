# 接口覆盖

## 类与接口矩阵

`QueryApiImpl` 的类/接口矩阵已对照官方 `xgameruntime.dll` 2610（x64 与 arm64）及五个
独立开源 GDK 实现完成审计：

- 接受全部 24 个 `X*Impl` 类与全部 60 个命名接口版本（使用文档中记录的 IID）。
- 有六个类的 CLSID 与基础接口 IID 不同：`XDisplay`、`XGameUi`、
  `XGameStreaming`、`XGameActivation`、`XGameProtocol`、`XPackage`。
- 未知类返回 `E_NOTIMPL`，与微软运行时一致。

## 有意拒绝的官方 GUID

官方 2610 表中有五个 GUID 没有公开资料给出其修订版 vtable 长度；提供过短的 vtable
会让调用越过表尾，因此本运行时明确返回 `E_NOINTERFACE`：

| 家族 | GUID |
| --- | --- |
| XGameUi | `{72C4E70F-4A67-481B-BB84-AA72EDA14FE5}` |
| XGameUi | `{FC0B9BD0-8898-4643-BEE0-4EE6EE034CB6}` |
| XGameStreaming | `{AEBDFE78-4394-49FF-BA3A-001956457044}` |
| XGameStreaming | `{7AC0B612-6354-49E8-8E16-FCFCAF681895}` |
| XPackage | `{BE3F3E9F-C4B3-424D-9A95-D1AF060559A5}` |

标题将其视为可选接口处理；Minecraft 1.26.70 不引用其中任何一个。

## 官方 2610 运行时对照

对照官方 2610 二进制（`msw-2610.0.9661.nupkg`）的导出表、内部模块与实现，当前已对齐：

- 导出表：`DllCanUnloadNow`、`InitializeApiImpl`、`InitializeApiImplEx`、
  `InitializeApiImplEx2`、`QueryApiImpl`、`UninitializeApiImpl`、`XErrorReport`。
- 在线状态：默认 presence 自动发布、`X-Heartbeat-After` 调度与 300 秒回退、挂起暂停/
  恢复与 inactive presence、退出清理。
- 线程调度与 XAsync 生命周期语义。

已知与官方实现的主要差异：

- 官方内置完整 XAL（Windows 凭据存储、MSA refresh token 静默刷新）；本运行时按安全约束
  只使用启动器交付的内存刷新材料，不落盘任何凭据。
- XUser UI 解析类方法在无 UI 环境返回结果；`XUserGetMsaTokenSilentlyAsync` 等平台保留
  槽返回 `E_NOTIMPL`（Minecraft 1.26.70 不调用）。
- `IXGameSaveImpl4` 的 `PFXGameSave*` 为本地文件夹契约，未实现真实 PlayFab 云端传输。
- `XGameInvite`/`XGameStreaming` 为无副作用实现（26.70 不查询这两个类）。
