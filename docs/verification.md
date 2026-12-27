# 验证

## 单元测试

```bash
cargo test
```

Windows 原生测试（CI）：`cargo test --lib --target x86_64-pc-windows-msvc`。覆盖范围：

- 每个 vtable 的 ABI 布局（槽数量与结构体大小）及 `QueryApiImpl` 类/接口矩阵；
- XGameSave 文件夹存储往返、事务、配额与 packed 结果布局；
- `IXGameSaveImpl4` 追加表及 `PFXGameSave*` 配置校验、目录/配额/上传/描述/UI 契约；
- XTaskQueue 唤醒、共享端口终止隔离、等待器 re-arm/注销/终止、延迟回调排序与取消、
  XAsync 完成清理与块复用；
- 令牌策略、按依赖方续期、presence 确认、自动 presence 默认记录与挂起状态切换；
- 编译期内嵌版本信息可在 DLL 中被启动器读取（`XGAMERUNTIME_VERSION=<version>;`）。

## Wine 冒烟验证

工作区在 Wine 11 下完成过冒烟测试：加载 DLL、查询全部运行时类（包括 1.26.70 的
`XGameActivation`、`XLauncher`、`XDisplay`、`XGameUi`、`XGameEvent`、
`XGameStreaming`、`XAppCapture` 与 `XPersistentLocalStorage` 类）、执行 XTaskQueue
回调、添加托管 XUser、读取 ID/昵称/权限、为 presence 令牌请求签名，以及从匿名管道读取
会话（包含 UMU/Proton 的 BLoader 到运行时交接与真实游戏启动）。

真实游戏启动验证记录：

- 会话安装后立即出现 `Xbox presence auto-published | next_seconds=300 | server_hint=true`；
  服务端返回 `X-Heartbeat-After` 头并确认账号在线，退出时 presence 清理 HTTP 200。
- 长会话心跳在约 6 分钟后仍在刷新（`Xbox presence heartbeat refreshed`），社交面板显示
  账号在线。
- BMCBL 清空缓存后首次启动会从 GitHub Release 下载并按 SHA-256 校验
  `xgameruntime.dll`，随后部署到 runner 与前缀；再次启动命中本地缓存。
