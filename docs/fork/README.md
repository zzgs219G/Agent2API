# fork 自用文档

本目录是 `zzgs219G/Agent2API` 这个 fork **自己维护**的文档，上游没有。

上游（`aimod-cc/Agent2API`）的文档在 `docs/` 根下，**这里的东西不要和上游混**——
同步上游时 `docs/` 根下的文件会被覆盖，放这里才保得住。

| 文件 | 内容 |
|---|---|
| [termux-deploy.md](./termux-deploy.md) | 在 Android/Termux 上跑这个网关的完整笔记（含 plugins CDN 补丁、OpenCode v2 适配、账号导入格式差异、换机恢复步骤） |
| [scripts/](./scripts/) | Termux 启动脚本副本：`agent2api`（默认后台常驻，`-f` 前台）、`start.sh`、`status-prompt.sh` |
| [opencode-usage-上下文数字乱跳.md](./opencode-usage-上下文数字乱跳.md) | **已修复**：OpenCode 底部上下文只显示几百 / `prompt == cached` 的根因（phanthy 插件 0.1.10 用量换算）与修复、实测对照 |
| [phanthy-刷新掉线-排查.md](./phanthy-刷新掉线-排查.md) | **已加固**：refresh_token 轮换丢票导致账号 400 `invalid_grant` 的排查、插件 0.1.12 的 refresh_guard 防护 |

## 这个 fork 相对上游的改动

| 改动 | 说明 |
|---|---|
| 插件包下载优先走 CDN | 官网源站按 IP 限流 429 时改走 `cdn.agent2api.dev` 同名文件；下载后仍校验 SHA-256 + ed25519 签名 |
| OpenCode v2 配置格式 | `providers` / `settings` / `package` / `capabilities` 两代都认，按原配置格式写回 |
| `.github/workflows/build-server-arm64.yml` | 自用云构建：只编 `aarch64-unknown-linux-gnu` 的 `agent2api-server`，产出挂 Artifact |
| 本目录 `docs/fork/` | fork 自用文档 |
| phanthy 插件修复合集 | 不走本仓库：fork `zzgs219G/phanthywork-agent2api` **v0.1.12**（0.1.11 修 Anthropic 用量换算，PR `1720609125/phanthywork-agent2api#4`；0.1.12 加 refresh_guard 防护续期丢票，**未提上游 PR**） |
| 与上游关系 | 2026-12-26 查：上游 `main` 已到 `50281f8c`（9 个新提交：UI 列宽/冻结列/滚动条、后台请求优化、`fbeb874f` 统一未确认续期错误处理等）；本 fork `main` = 上游旧基线 `97014f7f` + 9 个 fork 提交（CDN 补丁 / OpenCode v2 / docs/fork），**尚未合并上游** |

## 发版

- 最新 Release：<https://github.com/zzgs219G/Agent2API/releases>
- tag 形如 `v3.7.5-fork.1`（版本号沿用上游，加 `-fork.N` 后缀）
- Release 附件：`agent2api-server-linux-arm64.tar.gz` + `.sha256`
