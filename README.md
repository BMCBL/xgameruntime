# xgameruntime（Rust）

面向 Linux / macOS Wine（Proton/UMU）下 Minecraft Bedrock 的 Windows x64
`xgameruntime.dll` 纯 Rust 实现。BMCBL 启动器从 GitHub Release 下载并校验它，
BLoader 把启动器交付的托管 Xbox 会话在进程内转发给本运行时。

与 [BLoader](https://github.com/Chlna6666/BLoader) 和
[BMCBL](https://github.com/Chlna6666/Better-Minecraft-Bedrock-Launcher) 配套工作：
运行时提供游戏所需的 GDK 接口，不包含启动器界面、账号管理或模组加载逻辑。

## 特性概览

- **登录与令牌**：解析启动器交付的托管会话，按依赖方通过标题级 XSTS 链按需刷新令牌，
  提供 P-256 请求签名与 Xbox Live 请求策略；支持运行中重新交付或切换账号会话。
- **在线状态**：按官方 2610 运行时语义自动发布默认 presence、按 `X-Heartbeat-After`
  调度心跳（缺失/非法/失败回退 300 秒），支持挂起/恢复暂停与 inactive presence，
  退出、崩溃与账号切换时清理在线记录。
- **社交状态**：登录或会话更新时读取一次签名个人资料（对齐官方 `FetchProfile`/`FetchPicture`
  流程，不做周期定时轮询），昵称或头像变化时更新 `XUserGetGamertag` /
  `XUserGetGamerPictureAsync` 并派发 `XUserChangeEvent` 通知。
- **异步调度**：XTaskQueue / XAsync 的独立队列上下文、延迟任务专用定时器、等待器
  re-arm/注销，以及零长度完成后的 `XAsyncBlock` 复用。
- **游戏存档**：`IXGameSaveImpl`–`IXGameSaveImpl3` 文件夹存储，以及
  `IXGameSaveImpl4` 的 17 个 `PFXGameSave*` 契约方法。
- **扩展 GDK 类**：Store、Package、持久化本地存储、UI、事件、流式、捕获、邀请、
  协议、激活、启动器、显示、设备关联与错误报告等纯 Rust 实现。
- **接口覆盖**：接受 24 个 `X*Impl` 类与 60 个命名接口版本；5 个无公开表长度的
  官方匿名 GUID 有意返回 `E_NOINTERFACE`。

## 文档

| 文档 | 内容 |
| --- | --- |
| [架构与模块](docs/architecture.md) | 模块职责、会话与令牌生命周期、在线状态、线程调度、存档与扩展接口 |
| [安全模型](docs/security.md) | UMU/Proton 一次性会话通道、凭据零化与日志脱敏约束 |
| [构建与发布](docs/build-and-release.md) | 本地交叉编译、GitHub Actions 正式版发布、BMCBL 下载校验与缓存 |
| [接口覆盖](docs/interface-coverage.md) | 类/接口矩阵与有意拒绝的 GUID |
| [验证](docs/verification.md) | 单元测试覆盖与 Wine 冒烟验证结论 |

## 许可

GPL-3.0-only，见 [LICENSE](LICENSE)。变更记录见 [CHANGELOG.md](CHANGELOG.md)，
发布附件见 [Releases](https://github.com/BMCBL/xgameruntime/releases)。
