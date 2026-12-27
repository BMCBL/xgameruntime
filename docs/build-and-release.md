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

推送 `v<version>` 标签会触发 `.github/workflows/windows-native-release.yml`，在
Windows 原生环境运行测试并构建 x64 DLL，自动发布两个 Release 附件：

- `xgameruntime-<version>-windows-x64.dll`
- `xgameruntime-<version>-windows-x64.dll.sha256`（`<hex>  <filename>` 格式）

工作流步骤：检出 → 安装 Rust stable（`x86_64-pc-windows-msvc`）→ 缓存依赖 →
`cargo test --lib --target x86_64-pc-windows-msvc` → `cargo build --release --lib` →
校验 DLL 非空且为 PE 映像 → 生成附件与 SHA-256 → 上传 artifact → tag 构建时通过
`gh release create --verify-tag --generate-notes` 发布。

## BMCBL 的下载与缓存

BMCBL 固定版本/标签（当前 `v0.1.0`），从以下地址请求附件（而不是源码归档）：

- `https://github.com/BMCBL/xgameruntime/releases/download/<tag>/xgameruntime-<version>-windows-x64.dll`
- 同名的 `.sha256` 校验文件

下载后校验 PE 头（`MZ`）、大小范围（100 KB–16 MB）与 SHA-256，通过后原子写入
`~/.cache/bmcbl/xgameruntime/<tag>/`，后续启动优先使用已校验的本地缓存。首次使用需要
联网；下载或校验失败时启动任务会给出明确错误提示。
