#!/bin/bash
# 打 macOS 包：一个 .app + 一个 DMG。
#
# 不用 electron-builder / tauri-cli 这类打包器：产物就是一个二进制加一个 plist，
# 自己拼 .app 比装一整套构建工具链快得多，也看得见每一步在干什么。
#
# 打完默认就装到本机并重启（--no-install 可跳过）：本机这份永远等于最新构建，
# 不会出现「代码改了、桌面上跑的还是上周那个」。
set -euo pipefail
cd "$(dirname "$0")/.."

INSTALL=1
for a in "$@"; do case "$a" in --no-install) INSTALL=0 ;; esac; done

VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
echo "== 构建 Kindle 看板 ${VERSION}（release）"
env -u NODE_OPTIONS cargo build --release

APP="dist/Kindle 看板.app"
rm -rf "$APP" dist/dmg
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"

cp target/release/kindle-dash "$APP/Contents/MacOS/kindle-dash"
sed "s/__VERSION__/${VERSION}/g" packaging/Info.plist > "$APP/Contents/Info.plist"

# icns：sips 生成各档尺寸，iconutil 打包（系统自带，不需要额外工具）
echo "== 生成图标"
rm -rf build/icon.iconset
mkdir -p build/icon.iconset
for s in 16 32 64 128 256 512; do
  sips -z "$s" "$s" build/icon.png --out "build/icon.iconset/icon_${s}x${s}.png" >/dev/null
  d=$((s * 2))
  sips -z "$d" "$d" build/icon.png --out "build/icon.iconset/icon_${s}x${s}@2x.png" >/dev/null
done
iconutil -c icns build/icon.iconset -o "$APP/Contents/Resources/icon.icns"

# 签名：优先用 $CODESIGN_ID，其次自动挑一把本机证书（名字里带 Local Code Signing
# 或 Developer ID Application），都没有就 ad-hoc。ad-hoc 的问题不是打不开，而是每次
# 构建签名都变，系统会把之前授过的权限（完全磁盘访问）当成「另一个 App」重新问一遍。
#   CODESIGN_ID="Developer ID Application: Your Name (TEAMID)" ./packaging/build-mac.sh
# 三种都不是公证，别人首次打开仍需右键 → 打开。
SIGN_ID="${CODESIGN_ID:-}"
if [ -z "$SIGN_ID" ]; then
  SIGN_ID=$(security find-identity -v -p codesigning 2>/dev/null \
            | sed -n 's/^[^"]*"\(.*\)".*/\1/p' \
            | grep -E 'Local Code Signing|Developer ID Application' | head -1)
fi
if [ -n "$SIGN_ID" ]; then
  echo "== 签名：${SIGN_ID}"
  codesign --force --deep --sign "$SIGN_ID" "$APP" 2>/dev/null || true
else
  echo "== 签名：ad-hoc（换 CODESIGN_ID 可避免每次授权）"
  codesign --force --deep -s - "$APP" 2>/dev/null || true
fi

echo "== 打 DMG"
mkdir -p dist/dmg
cp -R "$APP" dist/dmg/
ln -s /Applications dist/dmg/Applications
hdiutil create -volname "Kindle 看板" -srcfolder dist/dmg -ov -format UDZO \
  "dist/Kindle看板-${VERSION}-arm64.dmg" >/dev/null
rm -rf dist/dmg

echo
echo "完成："
ls -lh dist/*.dmg | awk '{print "  " $5, $9}'
echo "  $APP"

if [ "$INSTALL" = "1" ]; then
  echo
  bash packaging/install-mac.sh
fi
