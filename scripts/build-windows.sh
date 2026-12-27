#!/usr/bin/env bash
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$root"

export PATH="$HOME/.local/toolchains/bin:$HOME/.local/toolchains/llvm/usr/bin:$HOME/.cargo/bin:$PATH"
if [[ -d /usr/lib64/llvm23/lib64 ]]; then
  export LD_LIBRARY_PATH="/usr/lib64/llvm23/lib64:${LD_LIBRARY_PATH:-}"
fi

if [[ -d "$HOME/.local/toolchains/winsdk" ]]; then
  export XGAMERUNTIME_WINRES_TOOLKIT="$HOME/.local/toolchains/winsdk"
fi

cargo xwin build --release --target x86_64-pc-windows-msvc

artifact="$root/target/x86_64-pc-windows-msvc/release/xgameruntime.dll"
mkdir -p "$root/dist"
cp "$artifact" "$root/dist/xgameruntime.dll"
echo "dist/xgameruntime.dll: $(wc -c < "$root/dist/xgameruntime.dll") bytes"

cp "$artifact" "$root/dist/xgameruntime-windows-x64.dll"
sha256sum "$root/dist/xgameruntime-windows-x64.dll" | awk '{print $1"  xgameruntime-windows-x64.dll"}' > "$root/dist/xgameruntime-windows-x64.dll.sha256"
echo "dist/xgameruntime-windows-x64.dll.sha256: $(cat "$root/dist/xgameruntime-windows-x64.dll.sha256")"
