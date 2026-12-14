#!/bin/sh
# Kindle 看板循环：shell wget 拉 PNG，eips 全刷上屏；不等浏览器、不碰老 WebKit。
# 常显模式：WiFi 常开、屏幕常亮，方便 SSH/WiFi 随时连；不关 WiFi、不深睡、不用 RTC。
#
# 多机型适配：**本脚本自己读 fb0 真实尺寸并随请求上报**。
# 服务端按 ?w=&h= 出图，Mac 侧不需要预知你手上是哪台 Kindle —— 换机不用改任何配置。
#
# 同步方式（2026-12 改）：**轮询版本号**。
# 原来只有一个整图周期（INTERVAL，10 分钟），电脑上改完模板得等到下一个周期才上屏，
# 用户的手感就是"要重开一次看板才同步"。现在每 POLL 秒问一次 /api/rev（一行纯文本，
# 几百字节，不刷屏），版本变了立刻拉整图上屏 —— 改完 20 秒内自己到屏上。
# INTERVAL 保留为兜底：就算版本号一直没变，也定期整刷一次，清残影。
export PATH=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin

CFG=/mnt/us/kindle-dash/config.sh
[ -f "$CFG" ] && . "$CFG"

SERVER="${DASH_URL:-http://127.0.0.1:8787/screen.png}"
IMG=/tmp/kindle-dash.png
REVFILE=/tmp/kindle-dash.rev
INTERVAL="${INTERVAL:-600}"
POLL="${POLL:-20}"
# 波形与全刷频率：
#   du      = 局部更新，只驱动「变了的像素」，屏不闪、翻页也不黑一下。
#   gc16 -f = 全灰阶 + 强制整屏刷新，清残影，但屏幕会闪一次。
# 每分钟都整屏 gc16 闪一下，看一天眼睛受不了 —— 所以平时走 du，
# 每 FULL_EVERY 次（约半小时）补一次 gc16 清残影；点「刷新」和第一帧也全刷。
WAVE="${WAVE:-du}"
# 4 次（约 4 分钟）补一次 gc16。不能只靠 24 次那种长间隔：Kindle 自己的顶栏 /
# 搜索框会临时盖在 fb 上，盖住又消失之后那块像素已经被系统改写了，而我们的
# 内容没变 —— du 只驱动「变了的像素」，于是那块永远恢复不了（真机上就是
# 「搜索框消了之后，每小时活跃度有一块显示不出来」）。gc16 是不管有没有变
# 都整屏重写，才能把它擦回来。
FULL_EVERY="${FULL_EVERY:-4}"
# 上一帧上屏的尺寸：一变就整屏重排，必须 gc16，不能 du（会留两层字）
LAST_WH=""
FLAG_STOP=/tmp/kindle-dash.stop
# 图上的「刷新」被点时 touch-watch 立这个旗标：立刻重画一帧，不等下一轮轮询。
REDRAW=/tmp/kindle-dash.redraw

rm -f "$FLAG_STOP" "$REDRAW"

# ---------- 设备自身尺寸（唯一真值来源） ----------
read_fb() {
  FB_W=""; FB_H=""
  if [ -f /sys/class/graphics/fb0/virtual_size ]; then
    vs="$(cat /sys/class/graphics/fb0/virtual_size 2>/dev/null | tr -d '\r\n ')"
    FB_W="$(printf '%s' "$vs" | cut -d, -f1 | tr -dc '0-9')"
    FB_H="$(printf '%s' "$vs" | cut -d, -f2 | tr -dc '0-9')"
  fi
  # 双缓冲：有的固件把 fb 的「高」报成面板高的两倍（实测 Paperwhite 5 报
  # 1248x3296）。照单全收的话服务端会按两倍高排版，上屏只剩半张、字挤成一团。
  # 判据只用形状：正常的 Kindle 屏高宽比 ≈1.33，超过 1.8 就一定不是真面板高。
  if [ -n "$FB_W" ] && [ -n "$FB_H" ] && [ "$FB_H" -gt "$((FB_W * 9 / 5))" ]; then
    FB_H=$((FB_H / 2))
  fi
}
read_fb

SERIAL="$(cat /proc/usid 2>/dev/null | tr -d '\r\n')"

# ---------- 触摸监听（图上「返回」「刷新」） ----------
# documents/Kindle看板.sh 是早期那份、只拉 dash-loop，不会拉 touch-watch ——
# 结果就是图上两个按钮点了永远没反应（/api/device 里 touch.alive 一直是 false）。
# 与其指望用户重新装一遍启动脚本，不如让循环自己把监听拉起来：
# 单实例、脱离终端，挂了也只是触摸失效，看板照常翻。
# （2026-12-12 记：touch-watch 的设备名匹配放宽过一次，所以这一版内容必须
#   真的变，好让设备上的自我更新比对到差异、重启循环把新监听重拉一遍。）
# Kindle 的 busybox 多半没有 setsid（那是 util-linux 的 applet），写死它就会
# 「setsid: not found」然后监听压根没起来 —— 服务端 touch.alive 永远 false，
# 而我们一直以为是「坐标不对」。所以先试 setsid，没有就退回普通 &：
# 父进程是常驻循环，不会退，子进程被 init 接管即可，不需要会话脱离。
spawn_bg() {
  # $1 = 脚本  $2 = 日志文件；结果 pid 落 TW_PID（不放进 $( )，否则是子 shell 的 pid）
  if command -v setsid >/dev/null 2>&1; then
    setsid sh "$1" </dev/null >>"$2" 2>&1 &
  else
    sh "$1" </dev/null >>"$2" 2>&1 &
  fi
  TW_PID="$!"
}

start_touch_watch() {
  [ -f /mnt/us/kindle-dash/touch-watch.sh ] || return 0
  cp /mnt/us/kindle-dash/touch-watch.sh /tmp/kindle-touch-watch.sh 2>/dev/null || return 0
  [ -f /tmp/kindle-touch-watch.sh ] || return 0
  # 停旧的：pid 文件优先（pkill 有的固件也没有），两条都失败不致命
  if [ -f /tmp/kindle-touch-watch.pid ]; then
    kill "$(cat /tmp/kindle-touch-watch.pid 2>/dev/null)" 2>/dev/null || true
  fi
  pkill -f "/tmp/kindle-touch-watch\.sh" 2>/dev/null || true
  sleep 1
  spawn_bg /tmp/kindle-touch-watch.sh /tmp/kindle-dash.log
  echo "$TW_PID" > /tmp/kindle-touch-watch.pid 2>/dev/null
  echo "$(date '+%F %T') touch-watch started pid=$TW_PID setsid=$(command -v setsid || echo none)" >>/tmp/kindle-dash.log
}
start_touch_watch

build_url() {
  base="$SERVER"
  case "$base" in
    *\?*) sep='&' ;;
    *)    sep='?' ;;
  esac
  url="$base"
  [ -n "$FB_W" ] && [ -n "$FB_H" ] && url="${url}${sep}w=${FB_W}&h=${FB_H}" && sep='&'
  [ -n "$SERIAL" ] && url="${url}${sep}id=${SERIAL}"
  printf '%s' "$url"
}

# /screen.png?w=..  →  /api/rev?w=..   （同源、同参数，只换最后一段）
build_rev_url() {
  base="$SERVER"
  case "$base" in
    */screen.png*) base="${base%%/screen.png*}/api/rev" ;;
    *)             return 1 ;;
  esac
  case "$base" in
    *\?*) sep='&' ;;
    *)    sep='?' ;;
  esac
  url="$base"
  [ -n "$FB_W" ] && [ -n "$FB_H" ] && url="${url}${sep}w=${FB_W}&h=${FB_H}" && sep='&'
  [ -n "$SERIAL" ] && url="${url}${sep}id=${SERIAL}"
  printf '%s' "$url"
}

# PNG 头里读宽高（IHDR 第 16..23 字节），用来兜底校验，防止尺寸不匹配的图贴上屏。
png_wh() {
  [ -s "$1" ] || return 1
  od -An -tu1 -j16 -N8 "$1" 2>/dev/null | awk 'NF>=8{printf "%d %d", $1*16777216+$2*65536+$3*256+$4, $5*16777216+$6*65536+$7*256+$8}'
}

# 不进屏保、不深睡：让 WiFi/SSH 全程在线，看板图也不会被系统屏保盖掉。
# 注意 preventScreenSaver 管的是"屏保/休眠"，跟前光（背光）无关。
lipc-set-prop com.lab126.powerd preventScreenSaver 1 2>/dev/null || true

# 前光关闭：墨水屏靠环境光就能显示，不需要背光常亮（那才是耗电大头）。
# 只在启动时关一次；晚上要看书时用户在系统上手动调亮即可，循环不会覆盖。
# flAuto/flIntensity 是 Int 属性，-set 必须带 -i，否则静默失败。
frontlight_off() {
  lipc-set-prop -i com.lab126.powerd flAuto 0 2>/dev/null || true
  lipc-set-prop -i com.lab126.powerd flIntensity 0 2>/dev/null || true
}
frontlight_off

ensure_wifi() {
  st=$(lipc-get-prop com.lab126.wifid cmState 2>/dev/null || true)
  case "$st" in *CONNECTED*) return 0 ;; esac
  lipc-set-prop com.lab126.wifid enable 1 2>/dev/null
  i=0
  while [ "$i" -lt 30 ]; do
    st=$(lipc-get-prop com.lab126.wifid cmState 2>/dev/null || true)
    case "$st" in *CONNECTED*) return 0 ;; esac
    sleep 1
    i=$((i + 1))
  done
  return 1
}

# 拉整图上屏。$1 = 服务端版本号（可空）；$2 = 1 表示强制重截（点「刷新」时用，
# 不然服务端 30 秒缓存 + 版本号没变，会原样回上一帧，看着像没反应）。
# 成功才把版本号落盘，失败下轮还会重试。
draw() {
  want_rev="$1"
  fresh="$2"
  # 尺寸可能在运行中变化（极少见）；每次拉图前重读一次，成本为零。
  [ -z "$FB_W" ] && read_fb
  url="$(build_url)"
  if [ "$fresh" = "1" ]; then
    case "$url" in
      *\?*) url="$url&fresh=1" ;;
      *)    url="$url?fresh=1" ;;
    esac
  fi

  # 保险：万一设备进过屏保，唤醒后让 powerd/无线恢复；平时无副作用。
  lipc-set-prop com.lab126.powerd abortSuspend 1 2>/dev/null || true
  if ensure_wifi; then
    if wget -q -T 20 -O "$IMG.new" "$url" && [ -s "$IMG.new" ]; then
      # 尺寸兜底：服务端若因参数丢失回了默认尺寸，宁可这轮不上屏，也不贴出错位图。
      if [ -n "$FB_W" ] && [ -n "$FB_H" ]; then
        wh="$(png_wh "$IMG.new")"
        if [ -n "$wh" ] && [ "$wh" != "$FB_W $FB_H" ]; then
          rm -f "$IMG.new"
          echo "$(date '+%F %T') size mismatch got=[$wh] want=[$FB_W $FB_H] $url" >>/tmp/kindle-dash.log
          return 1
        fi
      fi
      mv "$IMG.new" "$IMG"
      # 波形选择：平时 du（只刷变化像素、不闪），攒够 FULL_EVERY 次再 gc16 清残影。
      # 首帧（DRAW_COUNT 从 FULL_EVERY 起）、点「刷新」（fresh=1）、**上屏尺寸变了**
      # （换机型/改了 fb 读数）都走全刷：du 只驱动灰阶之间的小幅变化，整屏重排
      # 时会把上一版的字留在底下，看起来就是两层字叠着（真机上拍到了）。
      DRAW_COUNT=$((DRAW_COUNT + 1))
      WH_NOW="${FB_W}x${FB_H}"
      if [ "$fresh" = "1" ] || [ "$DRAW_COUNT" -gt "$FULL_EVERY" ] || [ "$WH_NOW" != "$LAST_WH" ]; then
        DRAW_COUNT=1
        LAST_WH="$WH_NOW"
        eips -w gc16 -g "$IMG" -x 0 -y 0 -f >/dev/null 2>&1
        W_USED="gc16/full"
      else
        # `|| …gc16` 兜底：个别老固件的 eips 不认 du，静默失败会让屏卡住不动
        if eips -w "$WAVE" -g "$IMG" -x 0 -y 0 >/dev/null 2>&1; then
          W_USED="$WAVE"
        else
          eips -w gc16 -g "$IMG" -x 0 -y 0 -f >/dev/null 2>&1
          W_USED="gc16/fallback"
        fi
      fi
      [ -n "$want_rev" ] && printf '%s' "$want_rev" > "$REVFILE"
      echo "$(date '+%F %T') draw ok $W_USED ${FB_W}x${FB_H} rev=[$want_rev] $url" >>/tmp/kindle-dash.log
      return 0
    else
      rm -f "$IMG.new"
      echo "$(date '+%F %T') draw fail $url" >>/tmp/kindle-dash.log
      return 1
    fi
  else
    echo "$(date '+%F %T') wifi not connected" >>/tmp/kindle-dash.log
    return 1
  fi
}

# 停就置停止旗标；分段 sleep 让循环在 5 秒内响应。
# 同时盯着「刷新」旗标：点了刷新不该等满 POLL 秒。
nap() {
  left="$1"
  while [ "$left" -gt 0 ]; do
    [ -f "$FLAG_STOP" ] && return 0
    [ -f "$REDRAW" ] && return 0
    sleep 5
    left=$((left - 5))
  done
}

REV_URL="$(build_rev_url 2>/dev/null)"
[ -z "$REV_URL" ] && echo "$(date '+%F %T') DASH_URL 末尾不是 /screen.png，退化为纯定时模式" >>/tmp/kindle-dash.log

# 自我更新：USB 安装只会覆盖 /mnt/us 里那份，已经在跑的进程还是旧代码。
# 注意 Scriptlet「Kindle看板.sh」是先把脚本**复制到 /tmp 再跑**的，
# 所以要比对**源文件**而不是 $0 —— 盯着 $0 永远看不到覆盖（实测踩到）。
# 变了就把新版本复制到 /tmp 副本再 exec 重来，以后升级不用再点一次看板。
# （这一版之前的旧脚本没有这段，所以**第一次**换到本版仍要手动重启一次。）
SELF="$0"
SRC="${DASH_SRC:-/mnt/us/kindle-dash/dash-loop.sh}"   # DASH_SRC 仅供本机测试
[ -s "$SRC" ] || SRC="$SELF"
self_hash() { md5sum "$1" 2>/dev/null | cut -d' ' -f1; }
MY_HASH="$(self_hash "$SRC")"

last_rev="$(cat "$REVFILE" 2>/dev/null | tr -d '\r\n')"
elapsed=0
# 从「已攒满」开始：第一帧一定走 gc16 全刷，把上一轮留下的残影压掉
DRAW_COUNT="$FULL_EVERY"
W_USED="—"

# 启动先画一帧：不等版本号，脚本被点开就要有画面。
draw "$last_rev" && elapsed=0

while true; do
  [ -f "$FLAG_STOP" ] && break
  nap "$POLL"
  [ -f "$FLAG_STOP" ] && break
  elapsed=$((elapsed + POLL))

  # 源脚本被换过？把新版本同步到正在跑的副本，再交给它继续。
  # -s 挡住「正写到一半」的空文件；复制失败就不 exec（宁可跑旧的）。
  if [ -s "$SRC" ]; then
    nh="$(self_hash "$SRC")"
    if [ -n "$nh" ] && [ -n "$MY_HASH" ] && [ "$nh" != "$MY_HASH" ]; then
      if [ "$SRC" != "$SELF" ]; then
        cp "$SRC" "$SELF" 2>/dev/null || true
        chmod +x "$SELF" 2>/dev/null || true
      fi
      echo "$(date '+%F %T') dash-loop.sh 已更新，重启循环" >>/tmp/kindle-dash.log
      exec /bin/sh "$SELF"
    fi
  fi

  # 有人点了图上的「刷新」：立刻重截一帧，不参与下面的版本号比较，
  # 也不受「刚摸过屏幕先别重绘」的暂停影响 —— 那次暂停是给系统工具栏的。
  if [ -f "$REDRAW" ]; then
    rm -f "$REDRAW"
    draw "$last_rev" 1 && elapsed=0
    continue
  fi

  cur=""
  if [ -n "$REV_URL" ]; then
    # -T 8：版本号请求要极短，WiFi 半死不活时别拖住整轮。
    cur="$(wget -q -O - -T 8 "$REV_URL" 2>/dev/null | head -n1 | cut -d' ' -f1 | tr -d '\r\n')"
  fi

  need=0
  [ -n "$cur" ] && [ "$cur" != "$last_rev" ] && need=1
  [ "$elapsed" -ge "$INTERVAL" ] && need=1

  # 刚有人摸过屏幕：多半正在用系统工具栏 / 点书退出。这段别重绘，
  # 否则刚拉出来的面板被 20 秒后的刷新盖回去，手感就是"点不动"。
  if [ "$need" -eq 1 ] && [ -f /tmp/kindle-dash.touch ]; then
    pause_until="$(cat /tmp/kindle-dash.touch 2>/dev/null | tr -dc '0-9')"
    [ -n "$pause_until" ] || pause_until=0
    [ "$pause_until" -gt "$(date +%s)" ] && need=0
  fi

  if [ "$need" -eq 1 ]; then
    if draw "${cur:-$last_rev}"; then
      [ -n "$cur" ] && last_rev="$cur"
      elapsed=0
    fi
  fi
done

lipc-set-prop com.lab126.powerd preventScreenSaver 0 2>/dev/null || true
rm -f "$FLAG_STOP"
echo "$(date '+%F %T') stopped" >>/tmp/kindle-dash.log
