#!/bin/sh
# Name: Kindle看板
# 越狱后放在 documents/，点开即后台启动循环；本脚本自身退出，不占前台。
# 关键：所有后台进程必须 </dev/null 彻底脱离启动器，否则 Scriptlet 启动器
# 会一直等 stdin/stdout 关闭 → 界面卡死（用户实测点开卡住的根因）。
export PATH=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin

mkdir -p /mnt/us/kindle-dash
cp /mnt/us/kindle-dash/dash-loop.sh /tmp/kindle-dash-loop.sh 2>/dev/null
[ -x /tmp/kindle-dash-loop.sh ] || chmod +x /tmp/kindle-dash-loop.sh 2>/dev/null

# 单实例
pkill -f "/tmp/kindle-dash-loop\.sh" 2>/dev/null
sleep 1

if [ -f /tmp/kindle-dash-loop.sh ]; then
  cd /
  setsid sh /tmp/kindle-dash-loop.sh </dev/null >>/tmp/kindle-dash.log 2>&1 &
  echo "Kindle看板已启动：$(date)" >>/tmp/kindle-dash.log
else
  echo "缺少 /mnt/us/kindle-dash/dash-loop.sh" >&2
  exit 1
fi

# 触摸监听：图上的「返回」按钮靠它才点得动。
# 独立进程、软依赖 —— 没有这个文件看板照常显示，只是退不出去。
# 同样 </dev/null + setsid，绝不能挂住启动器（之前的卡死根因）。
if [ -f /mnt/us/kindle-dash/touch-watch.sh ]; then
  cp /mnt/us/kindle-dash/touch-watch.sh /tmp/kindle-touch-watch.sh 2>/dev/null
  pkill -f "/tmp/kindle-touch-watch\.sh" 2>/dev/null
  rm -f /tmp/kindle-dash.touch.on
  setsid sh /tmp/kindle-touch-watch.sh </dev/null >>/tmp/kindle-dash.log 2>&1 &
fi

# 若已安装后台 SSH，顺带拉起（软依赖：没装也不影响看板）
# 同样 </dev/null 彻底脱离，避免启动器等待。
if [ -x /mnt/us/ssh/dropbearmulti ]; then
  setsid sh /mnt/us/documents/开启SSH.sh </dev/null >>/tmp/kindle-ssh.log 2>&1 &
fi

# 明确退出：让 Scriptlet 启动器立刻收回界面
exit 0
