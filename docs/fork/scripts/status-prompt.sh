# 在终端提示符里显示 Agent2API 网关状态（被 ~/.bashrc 的 PROMPT_COMMAND 调用）
# 判据用进程 cmdline，不出网（比 curl 快得多，每次回车都不会卡）
# 模式写成 "[l]d.so …" 是为了让 pgrep 自己的命令行不匹配到自身
_a2a_state() {
  if pgrep -f '[l]d\.so \./agent2api-server' >/dev/null 2>&1; then
    printf '\033[32m[网关 ● 运行]\033[0m '
  else
    printf '\033[90m[网关 ○ 停止]\033[0m '
  fi
}
PROMPT_COMMAND="_a2a_state"
