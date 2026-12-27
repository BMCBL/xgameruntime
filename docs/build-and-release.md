# 构建与发布

## 本地构建

使用 `cargo-xwin` 与本地 LLVM/clang-cl 工具链从 Linux 交叉编译：

```bash
export PATH="$HOME/.local/toolchains/bin:$HOME/.local/toolchains/llvm/usr/bin:$HOME/.cargo/bin:$PATH"
export LD_LIBRARY_PATH="/usr/lib64/llvm23/lib64:$LD_LIBRARY_PATH"
cargo xwin build --release --target x86_64-pc-windows-msvc
```

产物为 `target/x86_64-pc-windows-msvc/release/xgameruntime.dll`。
也可以直接运行 `scripts/build-windows.sh`（同时复制到本地 `dist/xgameruntime.dll`）。

## 不内嵌于 BMCBL

运行时 DLL 不内嵌在 BMCBL 中：GitHub Actions 将其作为 Release 附件发布，启动器通过
HTTPS 下载固定版本的附件、校验 SHA-256 后缓存，再部署到 Wine runner 与前缀
（UMU 路径使用 `WINEDLLOVERRIDES=xgameruntime=n,b`）。这样 Linux 与 macOS Wine 环境
共用同一份运行时产物，运行时也可以独立于启动器发布版本。

## GitHub Actions 发布

类似 BLoader：推送 `master`、`release/v*`、`v*` 标签或 PR 都会触发
`.github/workflows/windows-native-release.yml`；`v*` 标签与 `release/v*` 分支会发布
Release（Release 分支以 `release/<tag>` 形式创建标签）。工作流在 Windows 原生环境运行
测试并构建 x64 DLL，自动发布四个 Release 附件：

- `xgameruntime-<version>-windows-x64.dll`
- `xgameruntime-<version>-windows-x64.dll.sha256`（`<hex>  <filename>` 格式）
- `xgameruntime-windows-x64.dll`（稳定名称别名，供 `releases/latest/download/` 使用）
- `xgameruntime-windows-x64.dll.sha256`

工作流步骤：检出 → 安装 Rust stable（`x86_64-pc-windows-msvc`）→ 缓存依赖 →
`cargo test --lib --target x86_64-pc-windows-msvc` → `cargo build --release --lib` →
校验 DLL 非空且为 PE 映像 → 生成附件与 SHA-256 → 上传 artifact → tag 构建时通过
`gh release create --verify-tag --generate-notes` 发布。

## BMCBL 的下载与缓存

BMCBL 不写死运行时版本，每次启动通过 GitHub 的 `releases/latest/download/` 稳定附件地址
解析最新正式版（而不是源码归档）：

- `https://github.com/BMCBL/xgameruntime/releases/latest/download/xgameruntime-windows-x64.dll`
- `https://github.com/BMCBL/xgameruntime/releases/latest/download/xgameruntime-windows-x64.dll.sha256`

启动器先获取最新校验和，与 BMCBL 自己的组件文件
`<BMCBL 数据目录>/runtime/xgameruntime.dll`（Linux 为
`~/.local/share/bmcbl/runtime/xgameruntime.dll`）的 SHA-256 比较：一致则直接使用
（无需重复下载 DLL）；不一致或缺失时下载最新 DLL，校验 PE 头（`MZ`）、大小范围
（100 KB–16 MB）、SHA-256 与内嵌版本标记（`XGAMERUNTIME_VERSION=<version>;`）后原子
替换该文件。运行时在编译期通过 `build.rs` 写入版本标记与文件版本资源；启动器从 DLL
读取版本号用于日志，不依赖版本子目录。离线时若组件文件是有效 PE 则继续使用；无可用
组件且无法联网时启动任务会给出明确错误提示。
