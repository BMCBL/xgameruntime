# 架构与模块

本运行时实现 Windows x64 `xgameruntime.dll` 的接口，使 Wine/Proton 下的
Minecraft Bedrock 可以使用 BMCBL 托管的 Xbox 账号与 GDK 运行时能力。
下文按模块与生命周期说明实现细节。

## 运行协作方式

1. BMCBL 在 UMU/Proton 启动路径中准备一次性引导帧，把 Minecraft 需要的
   `xgameruntime.dll` 部署到 runner 与 Wine 前缀，并启动 BLoader。
2. BLoader 校验并接收托管会话帧，在进程内调用本运行时的
   `XGameRuntimeSetHostSession` 导出函数；该函数可以反复调用，用于续期或切换账号。
3. 游戏通过静态链接的 GDK 库调用 `QueryApiImpl` 获取所需运行时类。

## 源码组织

源码按功能域组织，每个目录是一条完整的功能链，目录名即职责：

- `src/session/`：登录凭证整条链。`wire.rs` 解析启动器交付的预认证文档、
  `transport.rs` 校验匿名 stdin 会话帧、`state.rs` 进程内会话所有权、
  `token.rs` 带签名的取令牌接口、`refresh.rs` 按依赖方续期 XSTS 与 presence 维护、
  `lifecycle.rs` 登出/进程退出生命周期、`profile_watch.rs` 档案与头像刷新。
- `src/xuser/`：`XUser` COM 接口（`interface.rs`）与设备端点（`xuser_device.rs`）。
- `src/xstore/`：`XStore` 目录查询（`interface.rs`）、真实游戏许可证（`license.rs`）、
  BLoader 进程内转发（`forward.rs`）。
- `src/xasync/`：XTaskQueue 线程实现（`task_queue.rs`）与 XAsync provider 助手
  （`provider.rs`）；`scheduler_lifecycle/` 是独立编译的调度器生命周期测试树。
- `src/xgamesave/`：XGameSave 本地存档实现。
- `src/services/`：其余 X 运行时类，每文件一个官方类（网络、包、UI、邀请、事件、
  协议/激活、显示、启动器、错误、辅助功能、捕获、持久化本地存储、串流、看门狗）。
- `src/runtime.rs`：DLL 导出表与 `QueryApiImpl` 分发。
- 顶层 `abi.rs`/`crypto.rs`/`log.rs`/`build_info.rs` 为跨域共享服务。

## 核心模块

- `src/session/transport.rs`：校验直接匿名 stdin 管道会话帧（`BMCBLXU2` v2，用于直连 Wine
  冒烟测试），或接收 BLoader 通过 `XGameRuntimeSetHostSession` 转发的已校验载荷
  （正常 UMU/Proton 路径）。
- `src/session/wire.rs`：解析启动器交付的托管 Xbox 预认证文档（与 Windows GDK 路径相同
  格式），包括个人资料、昵称变体、权限、玩家头像、许可令牌与成就 XSTS 令牌，并在
  内存中保留 user/device/title 刷新材料，用于不落盘地续期标题级 XSTS 令牌。
- `src/xuser/interface.rs`、`src/session/lifecycle.rs`、`src/session/token.rs`：XUser COM 接口、
  用户状态与变更
  事件、登出延期、`XUserSignOutAsync`、进程退出生命周期清理，以及带 P-256 请求签名
  与按需 XSTS 刷新/续期的 `XUserGetTokenAndSignature`。
  - 只有一个本地用户句柄：会话到达前它代表离线本地玩家（XUID
    `{00090000-0000-0000-0001}`，昵称 = 系统用户名，成人，全权限）；会话到达后
    代表托管账号，切换前后句柄查询与比较保持可用。
  - `XUserGetState` 在登出开始前报告 `SignedIn`；`XUserGetId`、
    `XUserGetGamertag`（全部四个组成字段）、`XUserGetAgeGroup`、
    `XUserCheckPrivilege` 同时覆盖两种身份。
  - `RtlExitUserProcess` Hook 通过近跳转补丁安装，不挂起全部进程线程，避免 Wine
    启动死锁。崩溃清理 Hook 在标题注册用户事件或发布 presence 后延迟包装
    `kernelbase!UnhandledExceptionFilter` 与 `kernelbase!RaiseFailFastException`，
    即使进程异常退出也会清理 Xbox Live presence。
  - 签名策略覆盖 Xbox 标题元数据规定的按端点策略版本与请求体大小限制（包括默认
    `*.xboxlive.com` 策略 v1 契约）。
  - 替换宿主会话（账号切换或凭据续期）会让旧账号登出、在旧凭据消失前清理其 Xbox Live
    presence，并通知订阅者用户已重新登录。
- `src/session/profile_watch.rs`：对齐官方 `FetchProfile`/`FetchPicture` 流程，在登录、账号切换
  或会话更新时使用签名请求读取一次 `profile.xboxlive.com` 资料（官方 2610 运行时没有
  周期性资料轮询定时器）；昵称或头像变化时更新 `XUserGetGamertag` /
  `XUserGetGamerPictureAsync` 的返回值，并向已注册的标题回调派发
  `XUserChangeEvent_Gamertag` / `XUserChangeEvent_GamerPicture`。账号切换时重置基线；
  并发刷新会合并。
- `src/services/xnetworking.rs`：按需动态加载 WinHTTP（不进入 DLL 静态导入表），避免在 BLoader
  `DllMain` 中加载运行时就把 WinHTTP 提前加载到加载器自身 Hook 之前；首次加载失败可
  重试。支持按名称收集响应头（用于读取 `X-Heartbeat-After`）。
- `src/session/refresh.rs`：为标题会签名的每个依赖方（不仅 `http://xboxlive.com`）续期标题级
  Xbox Live 令牌：令牌进入 120 秒余量前，通过同一条标题级 XSTS 链和启动器交付的内存
  刷新材料续期；续期失败时当前请求仍可使用未过期令牌，标题在收到 401 后以 ForceRefresh
  重试；同一依赖方的并发请求通过刷新锁合并为一次网络往返。另负责退出时的 presence
  `DELETE` 与 presence 确认（见下文）。
- `src/services/watchdog.rs`：主窗口关闭时结束隐藏的标题进程（Wine/Proton 下否则可能遗留渲染
  循环和 Xbox presence 会话）；启动长时间无窗口时放弃等待。
- `src/runtime.rs`：`QueryApiImpl`（游戏静态链接 GDK 库解析的唯一入口）、XGame、
  XSystem、XSystemAnalytics、XNetworking、XGameRuntimeFeature、初始化导出以及
  `XGameRuntimeSetHostSession` 会话交接（可随时以续期或替换的账号会话再次调用）。
  游戏 1.26.70 各二进制（`Minecraft.Windows.exe`、
  `Microsoft.Xbox.Services.C.Thunks.dll`、`PlayFabMultiplayerGDK.dll`、
  `libHttpClient.dll` 与 BLoader）请求的每个运行时类及其接口版本都会被接受；未知类像
  微软运行时一样返回 `E_NOTIMPL`。启动耗时通过 `since_init_ms` 标记记录一次（会话交接与
  首个签名请求）。
- `src/xasync/task_queue.rs`：IXThreading（XAsync、XTaskQueue 含共享组合端口与监视通知、线程
  标志）。
  - 每个队列拥有独立生命周期上下文：终止组合队列只取消该队列的待执行回调，共享端口上
    的兄弟队列继续运行；队列销毁会等待已接受的回调完成，并向待执行延迟回调和已注册
    等待器投递取消状态（`canceled=1`）。
  - 延迟回调共享一个专用定时线程，按截止时间排序执行。
  - 等待句柄注册在每次信号后自动重新挂起；注销时释放且不调用回调；线程创建失败时先归还
    计数再返回 `E_FAIL`。
  - XAsync 在零长度或失败完成时先清理内部状态再派发完成回调，使同一个 `XAsyncBlock`
    可立即复用，同时块本身仍可读出终止状态。
- `src/xgamesave/`：`IXGameSaveImpl3` 的完整 61 槽对象（同时提供
  `IXGameSaveImpl`/`IXGameSaveImpl2`）。`IXGameSaveImpl4`（GDK 2504+，
  `{AB4AE4FB-6508-4950-A032-45FD4BF8C43B}`）追加 17 个 `PFXGameSave*` 方法，拥有
  独立的 78 槽表：前 61 个函数指针相同，后 17 个按 `PFXGameSave.h` 声明顺序排列，
  避免访问追加槽的标题越界读取。以 Impl4 交出的对象在所有 `QueryInterface` 查询中保持
  该更长视图（COM 要求）。
- `src/xstore/interface.rs` 与 `src/services/`（`xpackage.rs`、
  `xpersistent_local_storage.rs`、
  `xaccessibility.rs`、`xgame_ui.rs`、`xgame_event.rs`、
  `xgamestreaming.rs`、`xappcapture.rs`、`xgame_invite.rs`、
  `xgame_protocol.rs`、`xgame_activation.rs`、`xlauncher.rs`、
  `xdisplay.rs`、`xuser_device.rs`、`xerror.rs`）：扩展 GDK 运行时类的纯
  Rust 实现（商店/目录/许可查询、包标识、安装状态与挂载句柄、游戏存档、持久化本地存储
  目录、辅助功能与语音属性、标题 UI 对话框/选择器/文本输入、遥测事件、云串流查询、
  应用捕获与广播元数据、邀请、协议/激活事件、URI 启动与显示超时延期、HDR 能力查询、
  设备端点与错误报告），游戏无需这些表面的厂商 DLL。
- `src/xstore/license.rs`：XStore 游戏许可证查询（槽 28-29 与 43-45）的真实实现。
  `XStoreQueryLicenseTokenAsync` 把标题请求的产品 ID 与 customDeveloperString 原样
  交给启动器申请微软签名的 license token（每次查询动态申请，令牌只在查询期间持有）；
  `XStoreQueryGameLicenseAsync` 由启动器返回微软 licensing 服务的真实结果。
  等待通过 XAsync 延迟回调轮询（100 ms 间隔、90 秒预算），不占用标题队列。
- `src/xstore/forward.rs`：BLoader 注册的进程内转发函数（`XGameRuntimeSetLicenseForwarder`
  / `XGameRuntimeDeliverLicenseAnswer` 导出），与 `XGameRuntimeSetHostSession`
  相同的加载器交接模式；未注册时两类查询立即以 Store 错误失败。
- 运行时初始化会预热退出生命周期 Hook、WinHTTP 导出（在 BLoader Hook 安装后）和默认
  XTaskQueue 工作线程池，避免早期游戏异步工作支付首次初始化开销。

## 在线状态（Presence）

运行时按官方 `xgameruntime.dll` 2610 的语义维护账号在线状态：

- 会话安装后立即自动发布默认 active 记录 `{"expiration":360,"state":"active"}`
  （附加显式 `titleId`），早于标题自身发布的记录；标题随后发布的富状态记录会替换它。
- 心跳间隔遵循官方契约：读取 presence 写入响应的 `X-Heartbeat-After` 头（秒）作为下一次
  心跳延迟；缺失、为 0、无法解析或请求失败时回退官方默认 300 秒（官方运行时中的
  `0x493e0` 毫秒）。
- 写入失败时通过 XSTS 强制刷新一次 Xbox Live 令牌并重试；仍失败则按 300 秒默认间隔重试。
- 标题发布 presence 后，后台线程检查 Xbox Live 报告账号在线（写入后 2 秒、5 秒和 9 秒）。
  长时间离线后的首个会话中，服务会确认写入但不聚合该记录，因此线程会以显式 `titleId`
  重新断言同一记录，再用续期后的 XSTS 令牌重试一次，之后才报告
  `Xbox presence not confirmed`。确认最多每 15 秒执行一次，且从不阻塞标题线程。
- 挂起/恢复：`XGameRuntimeSetSuspended(1/0)`（Wine 环境没有 Windows 应用状态通知，
  作为加载器扩展导出）挂起时暂停 active 心跳并发布 inactive 默认记录，用同一
  `X-Heartbeat-After` 调度保持账号在线；恢复后立即重新发布 active 记录。
- 退出/崩溃时执行 presence `DELETE`；账号切换或会话清除会暂停心跳并丢弃旧账号记录，
  避免被重新发布给新账号。

## 游戏存档

- 文件存储：provider、container、update 与 blob 由
  `%LOCALAPPDATA%\xgameruntime\<user>\<config>` 下的带事务文件夹存储支撑，包含 JSON
  元数据、十六进制名称编码、配额统计与 GDK 头定义的 packed blob 结果布局。
- 运行时行为与微软实现一致且不感知 BLoader：启用 BLoader 自定义云存档时，其自身
  `QueryApiImpl` Hook 提供 `CLSID_XGameSaveImpl`，不会到达本运行时存储。
- `IXGameSaveImpl4` 的 `PFXGameSave*` 契约（`PFXGameSave.h` 顺序）：
  - `PFXGameSaveInitializeConfig` / `PFXGameSaveFreeConfig` 校验标志位与
    entity-auth/file-location 字段，拥有每用户存档目录
    `%LOCALAPPDATA%\xgameruntime\GameSave\PlayFabGameSave\<title>\<xuid>`
    （或配置指定的位置）。
  - `PFXGameSaveFilesGetFolderWithUiAsync/Result`、`PFXGameSaveFilesGetRemainingQuota`、
    `PFXGameSaveFilesUploadWithUiAsync/Result`、`PFXGameSaveFilesSetSaveDescriptionAsync/Result`
    通过 XAsync 工作，维护配额统计、目录大小进度与保存描述状态。
  - UI 回调与响应设置方法保留官方记录状态和枚举值校验。
  - 当前实现为本地文件夹契约，不包含真实 PlayFab 云端同步传输。
