#!/bin/bash
# 打 Windows 包：交叉编译出 .exe，再用 NSIS 包成安装器（带桌面快捷方式）。
#
# 需要：rustup 的 x86_64-pc-windows-gnu target + homebrew 的 mingw-w64 + makensis。
# 在 mac 上就能完成，不用去 Windows 机器上重来一遍。
set -euo pipefail
cd "$(dirname "$0")/.."

VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
echo "== 交叉编译 Windows 版 ${VERSION}"
# 必须用 rustup 的 cargo：homebrew 的 rust 只有 host 的 std，找不到 windows target
export PATH="$HOME/.cargo/bin:/opt/homebrew/bin:/usr/bin:/bin:/usr/sbin:/sbin"
env -u NODE_OPTIONS cargo build --release --target x86_64-pc-windows-gnu

mkdir -p build dist
if [ ! -f build/icon.ico ] || [ build/icon.png -nt build/icon.ico ]; then
  echo "== 生成 ico"
  magick build/icon.png -define icon:auto-resize=256,128,64,48,32,16 build/icon.ico
fi

echo "== 打安装器"
cd packaging
makensis -DVER="$VERSION" installer.nsi | tail -6
cd ..

echo
echo "完成："
ls -lh dist/*.exe | awk '{print "  " $5, $9}'
