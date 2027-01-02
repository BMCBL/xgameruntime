# 安全模型

- UMU/Proton 路径上，启动器先向匿名 stderr 管道预填一小段一次性引导帧
  （`BMCBLXU3`：本机抽象 Unix 套接字名 + 随机密钥）；该管道作为运行器 stderr 继承
  （`--assign-fd=2=4` 可穿过 Steam Runtime 容器；pressure-vessel 会把 stdin 替换为
  `/dev/null`；托管启动时禁用 Proton 日志重定向）。BLoader 在 Wine 进程内通过
  `/proc/self/fd/2` 只读重开自己的 fd 2，读取引导帧并连接启动器的内核本地抽象 Unix
  套接字（同用户 `SO_PEERCRED` 校验加密钥证明），接收会话帧后持续把运行器 stderr 排空到
  `logs/bloader/compat-stderr.log`，并在进程内存中把载荷转发给
  `XGameRuntimeSetHostSession`。凭据不会进入注册表、环境变量、命令行或临时文件。
- 引导帧只包含套接字名和一次性密钥；会话帧受 120 秒时间窗口、大小限制、SHA-256 摘要与
  套接字通道类型约束。解析后的凭据用 `zeroize` 清零，仅保留在进程内存中。
- BLoader 校验会话后在进程内存中转发给 `XGameRuntimeSetHostSession`；若运行时是缺少该
  导出的旧版本，BLoader 回退到内置 XUser 桥接。直连 Wine 启动做冒烟测试时仍可使用匿名
  stdin 传输标记（`stdin-v2`）。
- 日志不包含凭据、请求头、URL 或响应体：网络失败仅报告 Win32 错误码。`XErrorReport`
  只记录状态与标题消息长度，不记录其文本（文本可能包含 URL 或服务响应）。
- 令牌刷新仅使用启动器交付的内存刷新材料，不将凭据、刷新令牌或签名密钥写入磁盘。
- XStore 许可证查询走加载器交接模式：BLoader 在进程内注册转发函数
  （`XGameRuntimeSetLicenseForwarder`），请求经已验证的会话套接字送达启动器，
  启动器向微软 licensing 服务申请签名令牌后原路返回
  （`XGameRuntimeDeliverLicenseAnswer`）。启动器的 Store 凭据绝不进入游戏进程；
  游戏的查询文档与微软签发的令牌只保留在内存中（答案仅在查询期间持有），
  不落盘、不进环境变量或注册表。防重放由游戏服务端校验令牌内的
  customDeveloperString，运行时不缓存令牌。
