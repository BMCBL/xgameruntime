#!/usr/bin/env bash
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$root"

export PATH="$HOME/.local/toolchains/bin:$HOME/.local/toolchains/llvm/usr/bin:$HOME/.cargo/bin:$PATH"
if [[ -d /usr/lib64/llvm23/lib64 ]]; then
  export LD_LIBRARY_PATH="/usr/lib64/llvm23/lib64:${LD_LIBRARY_PATH:-}"
fi

cargo xwin build --release --target x86_64-pc-windows-msvc

artifact="$root/target/x86_64-pc-windows-msvc/release/xgameruntime.dll"
mkdir -p "$root/dist"
cp "$artifact" "$root/dist/xgameruntime.dll"
echo "dist/xgameruntime.dll: $(wc -c < "$root/dist/xgameruntime.dll") bytes"

if [[ -f "$root/../Better-Minecraft-Bedrock-Launcher/Cargo.toml" ]]; then
  cp "$artifact" "$root/../Better-Minecraft-Bedrock-Launcher/assets/bin/xgameruntime.dll"
  echo "updated BMCBL assets/bin/xgameruntime.dll"
fi
