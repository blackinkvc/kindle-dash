#!/bin/bash
# 把 dist/ 里新打出来的 .app 静默装到本机，并让它以最新版跑起来。
#
# 三条要求：
#   1. 不弹管理员密码 —— 装到 ~/Applications，不碰 /Applications。
#   2. 不弹「来自身份不明的开发者」—— 本地构建的包没有 quarantine 属性，这里再显式
#      剥一次；签名用同一张证书，系统才认得出是同一个 App（换了证书等于换了 App，
#      之前给过的「完全磁盘访问」要重新给一次）。
#   3. 不弹防火墙的「要不要接受传入连接」—— 只监听本机与局域网，不做组播发现。
#
# 装完顺手用 LaunchAgent 起一个开机自启的实例：以后开机就在跑，不用点图标。
#
# 用法：
#   bash packaging/install-mac.sh              # 装 + 自启 + 立刻重启成新版本
#   bash packaging/install-mac.sh --agent=0    # 只装，不设开机自启
#   bash packaging/install-mac.sh --open=0     # 装完不打开控制台
set -euo pipefail
cd "$(dirname "$0")/.."

APP_SRC="dist/Kindle 看板.app"
[ -d "$APP_SRC" ] || { echo "没有 $APP_SRC，先跑 packaging/build-mac.sh"; exit 1; }

VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
LABEL="com.pamphile.kindle-dash"
PORT=8787
WANT_AGENT=1
WANT_OPEN=1
for a in "$@"; do
  case "$a" in
    --agent=0) WANT_AGENT=0 ;;
    --open=0)  WANT_OPEN=0 ;;
  esac
done

# ---- 装到用户自己的 Applications：写这个目录不需要任何授权
DEST_ROOT="$HOME/Applications"
mkdir -p "$DEST_ROOT"
APP_DST="$DEST_ROOT/Kindle 看板.app"

# ---- 先退旧实例。新旧共用一个数据目录，两份一起跑会互相覆盖 state.json
OLD=$(/usr/sbin/lsof -nP -iTCP:${PORT} -sTCP:LISTEN 2>/dev/null | awk 'NR>1 {print $2}' | sort -u || true)
for p in $OLD; do kill "$p" 2>/dev/null || true; done
if [ -n "$OLD" ]; then
  for _ in 1 2 3 4; do
    STILL=$(/usr/sbin/lsof -nP -iTCP:${PORT} -sTCP:LISTEN 2>/dev/null | awk 'NR>1 {print $2}' | sort -u || true)
    [ -z "$STILL" ] && break
    sleep 0.4
  done
  for p in ${STILL:-}; do kill -9 "$p" 2>/dev/null || true; done
fi

# ---- 覆盖安装。ditto 保留签名与资源分支，cp -R 有时会把 xattr 弄坏
rm -rf "$APP_DST"
/usr/bin/ditto "$APP_SRC" "$APP_DST"
# 本地构建本来就没有隔离标记；万一从 DMG/下载来的一路带过来，这里剥掉，
# 否则首次打开会卡一个「已损坏，移到废纸篓」的对话框。
/usr/bin/xattr -dr com.apple.quarantine "$APP_DST" 2>/dev/null || true
# 不要往 .app 里塞任何文件：签名封的是整个 bundle，装完再放东西进去会让
# 「sealed resource is missing or invalid」，Finder 双击就变成「已损坏」。
# 版本号从 Info.plist 读，或者问运行中的 /api/env。
echo "== 已装 ${VERSION} → $APP_DST"

# ---- 开机自启（LaunchAgent）。用 KeepAlive 的「非正常退出才重拉」：
# 正常退出（比如端口被占后自己让位）不再反复重启。
AGENT="$HOME/Library/LaunchAgents/${LABEL}.plist"
if [ "$WANT_AGENT" = "1" ]; then
  mkdir -p "$HOME/Library/LaunchAgents" "$HOME/Library/Logs"
  cat > "$AGENT" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key><string>${LABEL}</string>
  <key>ProgramArguments</key>
  <array>
    <string>/usr/bin/open</string>
    <string>-a</string><string>${APP_DST}</string>
    <string>--args</string><string>--port</string><string>${PORT}</string><string>--no-open</string>
  </array>
  <key>RunAtLoad</key><true/>
  <key>KeepAlive</key><dict><key>SuccessfulExit</key><false/></dict>
  <key>ProcessType</key><string>Interactive</string>
  <key>StandardOutPath</key><string>${HOME}/Library/Logs/kindle-dash.log</string>
  <key>StandardErrorPath</key><string>${HOME}/Library/Logs/kindle-dash.log</string>
</dict>
</plist>
PLIST
  # 先卸再装，保证 launchd 认的是新路径（换过位置时尤其重要）
  launchctl bootout "gui/$(id -u)/${LABEL}" 2>/dev/null || \
    launchctl unload "$AGENT" 2>/dev/null || true
  launchctl bootstrap "gui/$(id -u)" "$AGENT" 2>/dev/null || \
    launchctl load -w "$AGENT" 2>/dev/null || true
  # 已经在跑的，让它原地换成新二进制（-k = 杀掉重拉）
  launchctl kickstart -k "gui/$(id -u)/${LABEL}" 2>/dev/null || true
fi

# launchd 在受限环境里会回 EIO（沙箱、CI 都这样），这时退回 LaunchServices
# 拉起一次：现在就能用，下次登录仍由 LaunchAgent 接管。
if ! curl -sf -m 1 "http://127.0.0.1:${PORT}/health" >/dev/null 2>&1; then
  /usr/bin/open -a "$APP_DST" >/dev/null 2>&1 || true
fi

# ---- 等它起来，顺便报一句真实状态（不靠猜）
live=0
for _ in $(seq 1 40); do
  if curl -sf -m 1 "http://127.0.0.1:${PORT}/health" >/dev/null 2>&1; then live=1; break; fi
  sleep 0.25
done
if [ "$live" = "1" ]; then
  got=$(curl -s -m 2 "http://127.0.0.1:${PORT}/api/env" 2>/dev/null \
        | sed -n 's/.*"version":"\([^"]*\)".*/\1/p')
  echo "== 正在运行：${got:-?} · http://127.0.0.1:${PORT}/console"
  if [ "$WANT_OPEN" = "1" ]; then
    /usr/bin/open "http://127.0.0.1:${PORT}/console" >/dev/null 2>&1 || true
  fi
else
  echo "!! 没起来。看日志：tail -30 ~/Library/Logs/kindle-dash.log"
  echo "   手动跑：\"${APP_DST}/Contents/MacOS/kindle-dash\" --port ${PORT}"
fi
