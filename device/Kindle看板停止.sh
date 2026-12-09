#!/bin/sh
# Name: Kindle看板停止
# 置停止旗标，下一轮循环退出；顺带把触摸监听也停掉。
: > /tmp/kindle-dash.stop
rm -f /tmp/kindle-dash.touch.on /tmp/kindle-dash.touch
pkill -f "/tmp/kindle-dash-loop\.sh" 2>/dev/null || true
pkill -f "/tmp/kindle-touch-watch\.sh" 2>/dev/null || true
lipc-set-prop com.lab126.powerd preventScreenSaver 0 2>/dev/null || true

# 图是直接刷进 framebuffer 的，停掉循环后屏幕上还是那张图 —— 得让系统重绘一次，
# 否则用户以为没停。起一下主页应用就会整屏重画（跟图上「返回」按钮同一动作）。
sleep 1
lipc-set-prop com.lab126.appmgrd start app://com.lab126.home 2>/dev/null || true
echo "Kindle看板已停止：$(date)" >>/tmp/kindle-dash.log
