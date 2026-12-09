#!/bin/sh
# Name: 设备自检
# 设备自检：把本机真实信息写到 /mnt/us/kindle-info.txt，供 Mac 侧插线探测读取。
#
# 存在的唯一理由：**屏幕尺寸 / 机型只有设备自己知道得准**。
# Mac 侧按机型表猜分辨率，猜错就是图被斜切或右边露主界面。
#
# 用法：放进 documents/，图书馆点一下即可（几秒完成，不改任何系统状态）。

OUT=/mnt/us/kindle-info.txt
TMP="${OUT}.tmp"

val() { printf '%s' "$1" | tr -d '\r\n'; }

# --- 固件版本 ---
FW=""
for f in /etc/version.txt /mnt/us/system/version.txt /mnt/us/version.txt; do
  if [ -f "$f" ]; then
    v="$(cat "$f" 2>/dev/null | head -n 1 | tr -d '\r\n' | grep -Eo '[0-9]+\.[0-9]+(\.[0-9]+)?' | head -n 1)"
    if [ -n "$v" ]; then FW="$v"; break; fi
  fi
done

# --- 机型名 ---
MODEL=""
for f in /proc/device-info /sys/firmware/devicetree/base/model /etc/prettyversion.txt /mnt/us/system/version.txt; do
  [ -f "$f" ] || continue
  m="$(tr '\0' ' ' < "$f" 2>/dev/null | tr -d '\r' | grep -Eio 'Kindle[ A-Za-z0-9._-]{0,40}' | head -n 1)"
  if [ -n "$m" ]; then MODEL="$m"; break; fi
done

# --- 序列号 ---
SERIAL=""
for f in /proc/usid /sys/class/net/wlan0/address; do
  if [ -f "$f" ]; then
    s="$(cat "$f" 2>/dev/null | tr -d '\r\n' | head -c 40)"
    [ -n "$s" ] && SERIAL="$s" && break
  fi
done

# --- 屏幕真值 ---
FB_W=""; FB_H=""; FB_BPP=""
if [ -f /sys/class/graphics/fb0/virtual_size ]; then
  vs="$(cat /sys/class/graphics/fb0/virtual_size 2>/dev/null | tr -d '\r\n')"
  FB_W="$(printf '%s' "$vs" | cut -d, -f1 | tr -dc '0-9')"
  FB_H="$(printf '%s' "$vs" | cut -d, -f2 | tr -dc '0-9')"
fi
if [ -f /sys/class/graphics/fb0/bits_per_pixel ]; then
  FB_BPP="$(cat /sys/class/graphics/fb0/bits_per_pixel 2>/dev/null | tr -dc '0-9')"
fi

# --- eips 是否可用 ---
EIPS=no
command -v eips >/dev/null 2>&1 && EIPS=yes
[ -x /usr/sbin/eips ] && EIPS=yes

# --- 越狱痕迹 ---
TRACE=""
for p in /mnt/us/hdnext /mnt/us/.hdnext /mnt/us/extensions /mnt/us/ssh /mnt/us/kindle-dash; do
  [ -e "$p" ] || continue
  TRACE="${TRACE}${TRACE:+,}$(basename "$p")"
done

UPTIME_S="$(awk '{printf "%d", $1}' /proc/uptime 2>/dev/null)"

{
  printf 'fw=%s\n' "$(val "$FW")"
  printf 'model=%s\n' "$(val "$MODEL")"
  printf 'serial=%s\n' "$(val "$SERIAL")"
  printf 'fb_w=%s\n' "$(val "$FB_W")"
  printf 'fb_h=%s\n' "$(val "$FB_H")"
  printf 'fb_bpp=%s\n' "$(val "$FB_BPP")"
  printf 'eips=%s\n' "$EIPS"
  printf 'jail_trace=%s\n' "$TRACE"
  printf 'uptime_s=%s\n' "$(val "$UPTIME_S")"
  printf 'checked_at=%s\n' "$(date '+%Y-%m-%d %H:%M:%S' 2>/dev/null)"
} > "$TMP" 2>/dev/null && mv "$TMP" "$OUT" 2>/dev/null

# 屏幕上回显一眼，确认真的写进去了
if [ "$EIPS" = "yes" ]; then
  eips -c >/dev/null 2>&1
  eips 2 1 "KINDLE SELF-CHECK" >/dev/null 2>&1
  eips 2 3 "fw      : ${FW:-?}" >/dev/null 2>&1
  eips 2 4 "model   : ${MODEL:-?}" >/dev/null 2>&1
  eips 2 5 "screen  : ${FB_W:-?} x ${FB_H:-?} bpp=${FB_BPP:-?}" >/dev/null 2>&1
  eips 2 7 "written : /mnt/us/kindle-info.txt" >/dev/null 2>&1
  eips 2 9 "back to library in 6s..." >/dev/null 2>&1
  sleep 6
  eips -c >/dev/null 2>&1
fi

exit 0
