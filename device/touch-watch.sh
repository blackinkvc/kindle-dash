#!/bin/sh
# Kindle 看板 · 触摸监听
#
# 为什么需要它：eips 贴的是整屏位图，屏幕上没有控件，Kindle 的 framework 又被
# 图盖着 —— 用户看完想退出却没有入口。所以「返回」「刷新」两个字画在图里
# （服务端合成），这里读触摸屏原始事件，判断落点落在哪一块，再决定做什么。
#
# 两块矩形都不在这里写死：/api/rev 随版本号一起下发
#   rev w h bx by bw bh rx ry rw rh
# 服务端改位置/尺寸，设备端自动跟随，不会两边对不上。
#
# 这一版修了三个「点了没反应」的真因（之前全踩过）：
#   1) 找不到触摸设备就 exit 0 —— 开机早期 event 节点还没出现，一退就永远没了。
#      现在循环重试，最多等 5 分钟。
#   2) 坐标量程没校准 —— 有的驱动给 0..4095，有的直接给像素。按像素判 4095 的
#      坐标，点左边歪打正着、点右边永远 miss。现在首次观测到超屏坐标就自动
#      切到 4095 量程。
#   3) 先置「停止」旗标再回主页 —— lipc 一旦不响应，就变成既退不出去、循环也停了。
#      现在先回主页，成功才停循环。
#
# 另外：触摸（非按钮）会写 /tmp/kindle-dash.touch（暂停到的 epoch），dash-loop
# 看到就暂停重绘 —— 否则用户下拉系统工具栏时，20 秒后的刷新会把面板又盖回去。
# 但点「刷新」不写这个暂停，它就是要立刻重画。
export PATH=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin

CFG=/mnt/us/kindle-dash/config.sh
[ -f "$CFG" ] && . "$CFG"

SERVER="${DASH_URL:-http://127.0.0.1:8787/screen.png}"
FLAG=/tmp/kindle-dash.touch
REDRAW=/tmp/kindle-dash.redraw
STOP=/tmp/kindle-dash.stop
LOG=/tmp/kindle-dash.log
ON=/tmp/kindle-dash.touch.on

case "$SERVER" in
  */screen.png*) BASE="${SERVER%%/screen.png*}" ;;
  *)             BASE="${SERVER%/*}" ;;
esac

log() {
  echo "$(date '+%F %T') touch: $*" >>"$LOG"
  # 同时落一份到 FAT32 分区：/tmp 在设备内部，插上 USB 也拿不到，
  # 「按了没反应」只能靠这一份在电脑上看出卡在哪一步（找设备？心跳？）。
  { echo "$(date '+%F %T') touch: $*" >>/mnt/us/kindle-dash/boot.log; } 2>/dev/null
}

# ---------- 屏幕尺寸（坐标量程缺省值） ----------
SW=""; SH=""
if [ -f /sys/class/graphics/fb0/virtual_size ]; then
  vs="$(cat /sys/class/graphics/fb0/virtual_size 2>/dev/null | tr -d '\r\n ')"
  SW="$(printf '%s' "$vs" | cut -d, -f1 | tr -dc '0-9')"
  SH="$(printf '%s' "$vs" | cut -d, -f2 | tr -dc '0-9')"
fi
[ -n "$SW" ] || SW=1236
[ -n "$SH" ] || SH=1648
# 双缓冲：和 dash-loop 一样，有的固件把 fb 的「高」报成面板高的两倍
# （实测 1248×3296）。不折算的话，按钮矩形会按两倍高算出来（y≈3072），
# 而手指在 1648 高的屏上点，坐标永远差一截 —— 表现就是「按了没反应」。
if [ -n "$SW" ] && [ -n "$SH" ] && [ "$SH" -gt "$((SW * 9 / 5))" ]; then
  SH=$((SH / 2))
fi

# ---------- 上报 ----------
# 一进这里就先说一句话：服务端由此区分「监听没起来」和「起来了但没找到设备」。
# 这两种故障的修法完全相反，而之前只有「找到设备」之后才发心跳，于是两者在
# /api/device 里长得一模一样（alive=false、at=0），只能靠插线看 boot.log 猜。
report() { wget -q -O /dev/null -T 5 "$BASE/api/touch?$1" 2>/dev/null; }
report "hello=2&dev=boot&sw=$SW&sh=$SH&range=0&pid=$$&note=boot"

# 把见过的输入设备名列出来（只留 URL 安全字符），找不到设备时随心跳一起上报，
# 这样下一次不用插线就能看出这台机器到底有哪些 event 节点、各叫什么。
list_names() {
  for f in /sys/class/input/event*; do
    n="$(cat "$f/device/name" 2>/dev/null | tr -cd 'A-Za-z0-9_.-' )"
    [ -n "$n" ] && printf '%s,' "$n"
  done
}

# ---------- 找触摸设备（等它出现，不急着退出） ----------
find_touch() {
  # 第一轮：按名字认。关键词只能靠实测攒，漏一个就是「按了没反应」，
  # 所以宁可多列几个厂商前缀（cypress/atmel/goodix/focaltech/zforce/mxc）。
  for f in /sys/class/input/event*; do
    [ -r "$f/device/name" ] || continue
    n="$(cat "$f/device/name" 2>/dev/null | tr -d '\r\n')"
    case "$n" in
      *ouch*|*ytt*|*Elan*|*elan*|*ynaptics*|*oodix*|*ft5*|*FT5*|*ts_ts*|*_ts|*zforce*|*mxc*|*gt9*|*atmel*|*ili2*|*sitronix*|*himax*)
        echo "/dev/input/$(basename "$f")|$n"
        return 0 ;;
    esac
  done
  # 第二轮：名字靠不住时反着来 —— 排除按键、电源键、耳机检测这些，
  # 剩下的第一个 event 就是触摸屏。这台机器的设备名如果落在第一轮之外，
  # 靠这一轮也能把按钮救回来。
  for f in /sys/class/input/event*; do
    [ -r "$f/device/name" ] || continue
    n="$(cat "$f/device/name" 2>/dev/null | tr -d '\r\n')"
    case "$n" in
      *gpio*|*GPIO*|*button*|*Button*|*power*|*Power*|*jack*|*Jack*|*headset*|*Headset*|*Hall*|*hall*|*accel*|*Accel*|*magnet*|*Magnet*|*als*|*ALS*) continue ;;
    esac
    echo "/dev/input/$(basename "$f")|$n"
    return 0
  done
  # 第三轮：sysfs 的名字全读不到（老内核把 name 放在别的节点下）时，直接看
  # /dev/input。这台机器没有键盘，event* 基本就是「电源键 + 触摸」，而触摸
  # 一般排在后面，所以取最后一个能读的，而不是第一个（第一个通常是电源键，
  # 认错了会 alive=true 却永远点不中，比认不出来更难查）。
  last=""
  for f in /dev/input/event*; do
    [ -r "$f" ] && last="$f"
  done
  if [ -n "$last" ]; then
    echo "$last|?"
    return 0
  fi
  return 1
}

DEV=""; DEVNAME=""
TRIES=0
while [ -z "$DEV" ]; do
  TDEV="$(find_touch)"
  if [ -n "$TDEV" ]; then
    DEV="${TDEV%%|*}"
    DEVNAME="${TDEV#*|}"
    [ -r "$DEV" ] || DEV=""
  fi
  [ -n "$DEV" ] && break
  TRIES=$((TRIES + 1))
  # 找不着也不退出：退出以后就再也不会有心跳，服务端只能看到「从没起过」。
  # 每分钟把「见过的设备名」报一次，插着线也好、没插也好，都能从
  # /api/device 的 note 里直接看出这台机器有哪些 event 节点。
  if [ "$TRIES" -ge 12 ]; then
    log "1 分钟没找到触摸设备；输入设备=$(list_names)"
    report "hello=2&dev=none&sw=$SW&sh=$SH&range=0&note=noddev&names=$(list_names)"
    TRIES=0
    sleep 60
    continue
  fi
  [ "$TRIES" = "1" ] && log "还没看到触摸设备，每 5 秒再看一次"
  sleep 5
done
log "监听 $DEV ($DEVNAME)"

# ---------- 两处矩形 ----------
BX=0; BY=0; BW=0; BH=0
RX=0; RY=0; RW=0; RH=0
REV=""

fetch_rect() {
  url="$BASE/api/rev?w=$SW&h=$SH"
  line="$(wget -q -O - -T 5 "$url" 2>/dev/null | head -n1 | tr -d '\r')"
  [ -n "$line" ] || return 1
  set -- $line
  REV="$1"
  # rev w h bx by bw bh [rx ry rw rh]
  if [ $# -ge 7 ]; then
    BX="$4"; BY="$5"; BW="$6"; BH="$7"
  fi
  if [ $# -ge 11 ]; then
    RX="$8"; RY="$9"; RW="${10}"; RH="${11}"
  fi
  return 0
}

fetch_rect || log "取按钮矩形失败（服务端没起？），先按无按钮处理"

# 正式心跳：设备认出来了，服务端的 alive 从这一刻起算「可点」。
NAME_ENC="$(printf '%s' "$DEVNAME" | tr -d ' ' | sed 's/&/%26/g')"
report "hello=1&dev=$DEV&devname=$NAME_ENC&sw=$SW&sh=$SH&range=0&note=ok"

# ---------- 坐标量程 ----------
# 初始按「驱动直接给像素」。一旦观测到超出屏宽的坐标，就认定量程是 0..4095
# （Kindle 上 Cypress / Elan 触摸控制器的常见满量程），并按比例换算。
MX="$SW"; MY="$SH"
learn_scale() {
  [ "$MX" = "$SW" ] || return 0
  if [ "$TX" -gt $((SW + SW / 20)) ] || [ "$TY" -gt $((SH + SH / 20)) ]; then
    MX=4095; MY=4095
    log "坐标量程判定 0..4095（观测 $TX/$TY，屏 $SW/$SH）"
    report "hello=1&dev=$DEV&devname=$NAME_ENC&sw=$SW&sh=$SH&range=4095&note=r4095"
  fi
}

X2=$((BX + BW)); Y2=$((BY + BH))
RX2=$((RX + RW)); RY2=$((RY + RH))

quake=0          # 冷却：一次按下只处理一次
last_report=0
TX=""; TY=""; HAVE=0

pause_redraw() {
  # 触摸后 90 秒内别重绘，把屏幕让给系统 UI（下拉工具栏、点书）
  echo $(( $(date +%s) + 90 )) > "$FLAG" 2>/dev/null
}

do_back() {
  HX="$1"; HY="$2"
  log "HIT-back x=$HX y=$HY rect=[$BX,$BY ${BW}x${BH}]"
  pause_redraw
  report "x=$HX&y=$HY&hit=back&dev=$DEVNAME&sw=$SW&sh=$SH&raw=$TX/$TY&bt=$MX/$MY"
  # 先回主页，成功才停循环。反过来的话 lipc 不响应时既退不出去、循环也停了。
  if lipc-set-prop com.lab126.appmgrd start app://com.lab126.home 2>/dev/null; then
    log "已请求回主页"
  elif lipc-set-prop com.lab126.appmgrd start app://com.lab126.reader.library 2>/dev/null; then
    log "已请求回图书馆"
  else
    log "回主页失败（lipc 无响应），看板保持运行"
    return 0
  fi
  sleep 2
  touch "$STOP" 2>/dev/null
  exit 0
}

do_reload() {
  HX="$1"; HY="$2"
  log "HIT-reload x=$HX y=$HY rect=[$RX,$RY ${RW}x${RH}]"
  report "x=$HX&y=$HY&hit=reload&dev=$DEVNAME&sw=$SW&sh=$SH&raw=$TX/$TY&bt=$MX/$MY"
  # 只置重画旗标：dash-loop 5 秒内就会带 fresh=1 重新拉一帧。
  # 不写暂停旗标 —— 刷新就是要立刻重绘，暂停了反而没反应。
  echo 1 > "$REDRAW" 2>/dev/null
}

report_miss() {
  now="$(date +%s)"
  [ $((now - last_report)) -lt 3 ] && return 0
  last_report="$now"
  report "x=$1&y=$2&hit=0&dev=$DEVNAME&sw=$SW&sh=$SH&raw=$TX/$TY&bt=$MX/$MY"
}

# 触摸坐标 → 屏幕坐标，再判落在哪一块里。
judge() {
  X="$TX"; Y="$TY"
  if [ "$MX" -gt 0 ] && [ "$MX" -ne "$SW" ]; then
    X=$(( TX * SW / MX ))
  fi
  if [ "$MY" -gt 0 ] && [ "$MY" -ne "$SH" ]; then
    Y=$(( TY * SH / MY ))
  fi
  if [ "$BW" -gt 0 ] && [ "$X" -ge "$BX" ] && [ "$X" -le "$X2" ] && [ "$Y" -ge "$BY" ] && [ "$Y" -le "$Y2" ]; then
    do_back "$X" "$Y"
    return 0
  fi
  if [ "$RW" -gt 0 ] && [ "$X" -ge "$RX" ] && [ "$X" -le "$RX2" ] && [ "$Y" -ge "$RY" ] && [ "$Y" -le "$RY2" ]; then
    do_reload "$X" "$Y"
    return 0
  fi
  report_miss "$X" "$Y"
  pause_redraw
}

# 定期重取矩形（服务端可能改了布局，也可能刚出图才有坐标）。
# 15 秒而不是 60：看板刚起或刚换模板那会儿还是 0，取太慢用户会觉得"点了没反应"。
RECT_EVERY="${RECT_EVERY:-15}"
RECT_AT="$(date +%s)"

touch "$ON"
log "就绪 返回=[$BX,$BY ${BW}x${BH}] 刷新=[$RX,$RY ${RW}x${RH}] 量程=$MX/$MY"

while [ -f "$ON" ]; do
  # input_event（32 位 ARM）= 16 字节：sec, usec, type|code<<16, value
  DATA="$(dd if="$DEV" bs=16 count=1 2>/dev/null | od -An -tu4 2>/dev/null)"
  [ -n "$DATA" ] || { sleep 1; continue; }
  set -- $DATA
  [ $# -ge 4 ] || continue
  W="$3"; VAL="$4"
  TYPE=$((W & 65535))
  CODE=$(((W >> 16) & 65535))

  # 定期重取矩形（顺带发现停旗标：退出时别占着触摸设备）
  now="$(date +%s)"
  if [ $((now - RECT_AT)) -ge "$RECT_EVERY" ]; then
    fetch_rect >/dev/null 2>&1
    X2=$((BX + BW)); Y2=$((BY + BH))
    RX2=$((RX + RW)); RY2=$((RY + RH))
    RECT_AT="$now"
    [ -f "$STOP" ] && break
  fi

  case "$TYPE:$CODE" in
    3:53) TX="$VAL"; HAVE=1; learn_scale ;;   # ABS_MT_POSITION_X
    3:54) TY="$VAL"; HAVE=1; learn_scale ;;   # ABS_MT_POSITION_Y
    3:0)  TX="$VAL"; HAVE=1; learn_scale ;;   # ABS_X（单点驱动）
    3:1)  TY="$VAL"; HAVE=1; learn_scale ;;   # ABS_Y
    1:330)                                    # BTN_TOUCH
      if [ "$VAL" = "1" ]; then quake=1; pause_redraw;
      elif [ "$VAL" = "0" ] && [ "$quake" = "1" ]; then
        quake=0
        [ -n "$TX" ] && [ -n "$TY" ] && judge
      fi ;;
    0:0)                                      # SYN_REPORT：单点驱动只在这里给齐全坐标
      if [ "$quake" = "1" ] && [ "$HAVE" = "1" ] && [ -n "$TX" ] && [ -n "$TY" ]; then
        # 已按下且坐标齐了 → 立刻判（不等抬手，手感更快）
        quake=2
        judge
      fi ;;
  esac
done
