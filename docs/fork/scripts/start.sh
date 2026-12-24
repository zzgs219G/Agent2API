#!/data/data/com.termux/files/usr/bin/bash
# Agent2API 网关 —— Termux 启停脚本
#
#   ./start.sh          启动（已在跑就只打印状态）
#   ./start.sh stop     停止
#   ./start.sh restart  重启
#   ./start.sh status   看状态
#   ./start.sh log      跟日志（Ctrl+C 退出）
set -u

DIR="$HOME/a2abuild"
HOME_DATA="$HOME/.agent2api"
LOG="$DIR/server.log"
HEALTH="http://127.0.0.1:3065/health"

# glibc-runner 是必需的：这个二进制链的是 glibc，直接 ./agent2api-server 会报
# "cannot execute: required file not found"（Termux 自己是 bionic libc）。
# AGENT2API_UI_DIR 也是必需的：headless 包不会自己找到 ui/，不设就 404。
run() {
  cd "$DIR" || exit 1
  AGENT2API_UI_DIR="$DIR/ui" setsid nohup \
    glibc-runner ./agent2api-server >> "$LOG" 2>&1 < /dev/null &
}

alive() { curl -sS -m 3 -o /dev/null "$HEALTH" 2>/dev/null; }

case "${1:-start}" in
  start)
    if alive; then
      echo "已经在跑了"
    else
      run
      sleep 5
      alive && echo "✅ 已启动 → http://127.0.0.1:3065" || echo "❌ 起不来，看日志：$LOG"
    fi
    ;;
  stop)
    pkill -f "ld.so ./agent2api-server" && echo "已停止" || echo "本来就没在跑"
    sleep 2
    ;;
  restart)
    "$0" stop; "$0" start
    ;;
  status)
    if alive; then
      echo "✅ 运行中（pid $(pgrep -f 'ld.so ./agent2api-server' | head -1)）"
      echo "   面板 http://127.0.0.1:3065/  ｜ 局域网 http://192.168.1.5:3065/"
    else
      echo "❌ 没在跑，用 ./start.sh 启动"
    fi
    ;;
  log)
    tail -f "$LOG"
    ;;
  *)
    echo "用法: $0 [start|stop|restart|status|log]"
    ;;
esac
