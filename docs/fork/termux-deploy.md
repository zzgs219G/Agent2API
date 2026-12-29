# Termux 上的 Agent2API 网关（本地部署笔记）

> 这份文档记录 **在这台 Android 手机（Termux）上** 把 Agent2API 的 headless 服务端跑起来的
> 全过程、踩过的坑、以及自己打的补丁。项目本身的文档在 `install.md` / `README.md`，
> 这里只写这台机器特有的东西。
>
> 最后更新：2026-12-24

---

## 一、为什么用 headless 服务端形态

| 形态 | 能不能在 Termux 跑 |
|---|---|
| 桌面端（Tauri） | ❌ 需要 WebKitGTK / GTK3 一整套，Termux 里没有 |
| **服务端（headless）** | ✅ 单个二进制 + `ui/` 目录，没有 GUI 依赖 |
| Docker | ❌ 没有容器运行时 |

所以选 **服务端包**（`agent2api-server`）。界面用浏览器开 `http://127.0.0.1:3065/`。

---

## 二、怎么跑起来（关键三个坑）

```bash
cd ~/a2abuild
./start.sh          # 启动（脚本见下）
```

等价的手动命令：

```bash
cd ~/a2abuild && AGENT2API_UI_DIR=$HOME/a2abuild/ui \
  setsid nohup glibc-runner ./agent2api-server >> ~/a2abuild/server.log 2>&1 < /dev/null &
```

**三个不能省的东西**：

| 东西 | 不设会怎样 | 为什么 |
|---|---|---|
| `glibc-runner` | `cannot execute: required file not found` | 官方二进制链的是 **glibc**，Termux 本身是 bionic libc。`glibc-runner` 用 `patchelf` 把解释器改成 `$PREFIX/glibc/lib/ld-linux-aarch64.so.1` |
| `AGENT2API_UI_DIR` | 面板 404 | headless 包不会自己找 `ui/` 目录 |
| `setsid nohup … < /dev/null &` | 退出 shell 就死 | 不这样跑，进程会挂在会话上 |

**其他环境变量**（默认值已经能用，一般不用管）：

| 变量 | 默认 | 说明 |
|---|---|---|
| `AGENT2API_PROXY_HOME` | `$HOME/.agent2api` | 数据目录（SQLite、插件、日志） |
| `AGENT2API_PROXY_PORT` | `3065` | 监听端口 |
| `AGENT2API_HOST` | `0.0.0.0` | 监听地址。**0.0.0.0 意味着局域网可访问**，注册管理员前 `/v1/*` 是 fail-closed 的 |

**`install.sh` 用不了** —— 它要 sudo、`/opt/agent2api`、systemd，Termux 都没有。所以干脆手动放二进制。

### 目录布局

```
~/a2abuild/                 程序目录（98 MB）
  agent2api-server          ELF aarch64，glibc
  ui/                       面板静态文件（含 /m 手机端 PWA）
  start.sh                  启停脚本
  server.log                运行日志
~/.agent2api/               数据目录
  agent2api.db              SQLite（账号 / Key / 日志 / kv）
  plugins/                  已装的 WASM 插件
  script-plugins/           官网插件目录缓存
```

### start.sh

```bash
#!/data/data/com.termux/files/usr/bin/bash
set -u
DIR="$HOME/a2abuild"
LOG="$DIR/server.log"
HEALTH="http://127.0.0.1:3065/health"

run() {
  cd "$DIR" || exit 1
  AGENT2API_UI_DIR="$DIR/ui" setsid nohup \
    glibc-runner ./agent2api-server >> "$LOG" 2>&1 < /dev/null &
}
alive() { curl -sS -m 3 -o /dev/null "$HEALTH" 2>/dev/null; }

case "${1:-start}" in
  start)   alive && echo "已经在跑了" || { run; sleep 5; alive && echo "✅ 已启动 → http://127.0.0.1:3065" || echo "❌ 起不来，看日志：$LOG"; } ;;
  stop)    pkill -f "ld.so ./agent2api-server" && echo "已停止" || echo "本来就没在跑"; sleep 2 ;;
  restart) "$0" stop; "$0" start ;;
  status)  alive && echo "✅ 运行中（pid $(pgrep -f 'ld.so ./agent2api-server' | head -1)）" || echo "❌ 没在跑" ;;
  log)     tail -f "$LOG" ;;
  *)       echo "用法: $0 [start|stop|restart|status|log]" ;;
esac
```

---

## 三、补丁一：插件包优先走 CDN（解决官网 429）

### 现象

插件商店里点「安装」失败，日志刷：

```
[Plugin] 下载插件包失败：官网返回 HTTP 429
```

### 根因

插件目录 JSON 里每个包只有一个下载地址：

```
https://agent2api.dev/downloads/plugins/<id>/<tag>/<name>
```

这条路径 CF 响应头是 `cf-cache-status: BYPASS`（**每次回源**），会按 IP 被限流。
而**同一个文件**的 CDN 地址是：

```
https://cdn.agent2api.dev/agent2api/plugins/<id>/<tag>/<sha256>/<name>
```

`cf-cache-status: HIT`（边缘缓存），不限流。sha256 在目录的 `digest` 字段里。

### 改法

`desktop-tauri/src-tauri/server/src/server/core/update/website.rs` 新增：

```rust
/// 官网 `/downloads/plugins/{id}/{tag}/{name}` → CDN `/agent2api/plugins/{id}/{tag}/{sha256}/{name}`
pub fn cdn_plugin_url(value: &str, sha256: &str) -> Option<String> {
    if !is_sha256_hex(sha256) { return None; }
    let url = url::Url::parse(value).ok()?;
    if url.origin().ascii_serialization() != ORIGIN || url.query().is_some() { return None; }
    let segments: Vec<&str> = url.path_segments()?.collect();
    let [first, second, id, tag, name] = segments.as_slice() else { return None };
    if *first != "downloads" || *second != "plugins" { return None; }
    let candidate = format!("{CDN_ORIGIN}/agent2api/plugins/{id}/{tag}/{sha256}/{name}");
    plugin_download_url(&candidate).then_some(candidate)
}
```

`server/src/server/core/plugin_host/update.rs` 的 `download()` 改成「先 CDN，非 200 回落原地址」。

**安全性没降**：两条地址指向同一文件，下载后仍要过 SHA-256 比对 + 包内 ed25519 验签。
而且既有的 `plugin_url()` / `plugin_download_url()` 本来就同时允许 CDN 与官网两种 URL 形态
（`website.rs` 的测试就覆盖了），只是目录里没给 CDN 地址。

### 云构建

上游的 `.github/workflows/build.yml` **只是往作者仓库派发**（`Agent2Builder/agent2api-releases`），
fork 无权触发。所以自建 `.github/workflows/build-server-arm64.yml`：

- 只编 `aarch64-unknown-linux-gnu` 的 `agent2api-server`
- `ubuntu-latest` + `gcc-aarch64-linux-gnu libc6-dev-arm64-cross` 交叉（跟上游 Dockerfile 的 arm64 路径一致）
- 编译前先跑 CDN 改写那个单测
- 产出与官方同布局的 `agent2api-server-linux-arm64.tar.gz` + `.sha256`，挂 Artifact

**绝不在手机上本地编译**（774 个 crate，且 rustc 目标是 android/bionic，跟 glibc 目标不兼容）。

### 验证

```bash
# artifact 下载后
sha256sum agent2api-server-linux-arm64.tar.gz   # 与 .sha256 对齐
tar xzf agent2api-server-linux-arm64.tar.gz
```

解包替换后调 `POST /api/plugins/install-from-release` 装 WorkBuddy 插件：
日志里 `grep -c 429` = 0，插件落盘且 `signed: true`。

---

## 四、补丁二（已完成）：OpenCode v2 配置格式

### 现象

「Agent 配置」页对 OpenCode 报：

```
配置文件读取失败：检测到 OpenCode v2 的 providers 格式；
当前仅适配 v1 provider 格式，已停止写入
```

### 现状

- 本机装的是 **opencode v2.6.6**，配置在 `~/.config/opencode/opencode.jsonc`
- 代码位置：`server/src/server/core/agents/clients/opencode.rs:8`（见到顶层 `providers` 直接拒绝）
  和 `server/src/server/core/agents/paths.rs:525`（检测到 version >= 2 就标 unsupported）

### v1 vs v2 字段对照

| v1 | v2 |
|---|---|
| `provider`（单数） | **`providers`**（复数） |
| `npm: "@ai-sdk/openai-compatible"` | **`package: "@opencode/ai/providers/openai-compatible"`** |
| `options.baseURL` / `options.apiKey` | **`settings.baseURL` / `settings.apiKey`** |
| `tool_call` | `capabilities.tools` |
| `modalities.input` | `capabilities.input` |
| `reasoning` (bool) | `capabilities.reasoning: { supported, effort: [...] }` |
| `limit.context` / `limit.output` | 同 v1（`limit.context` / `limit.output`） |
| — | 模型多一个 `modelID` 字段 |

schema 来源：`https://opencode.ai/config.json`（`$defs.Config.ProviderEncoded` / `Config.ModelEncoded`）

### 处理结果（已完成）

`opencode.rs` 已按顶层字段分支：有 `providers` 走 v2、有 `provider` 走 v1，两代字段都认、按原格式写回
（提交 `168fd03f`、`c35e4dc7`、`3af07fb7`）；`paths.rs` 不再因 version >= 2 标 unsupported。
本机 `~/.config/opencode/opencode.jsonc` 已是 v2 格式（`providers` / `settings` / `package`），无需改回 v1。

---

## 五、账号批量导入：两套不兼容的格式

本机 `Download/` 里有两个导出的 JSON，**它们不是同一种东西**：

| 文件 | 导出方 | 形状 |
|---|---|---|
| `workbuddy-夕-1798091753345-001.json` | **Agent2API** | **单个对象**，`format: "agent2api-account"`，顶层就是账号字段（`id` / `provider` / `pluginSecret` / `accessToken`…） |
| `workbuddy-accounts-10 (1).json` | **WorkBuddy2API-Android** | **数组**（10 个），每项 `{ region, auth, account, local }` |

### 为什么数组那个导不进来

1. **插件那侧**（`workbuddy.wasm` 里的字符串）：
   ```
   凭据格式不正确：仅支持单个账号的 JSON 对象（以 { 开头），不支持列表/数组（以 [ 开头）
   ```
   这是 WorkBuddy 插件处理「粘贴 / 上传凭据」那条入口时的判据 —— 只收单个对象。
2. **服务端那侧**其实支持数组：`api/accounts_export.rs` 的 `extract_export_document()`
   对 `array + 全是软件账号记录` 会走 `ExportDocument::Batch` → `import_batch_account_file()`。
   但那个分支要求每项长得像 **Agent2API 自己的账号记录**（有 `id` / `provider` 等字段），
   而 WorkBuddy2API-Android 的 `{region, auth, account, local}` 不符合 `is_software_account_record()`。

### 可行的路子

- 把安卓那份数组**转换成 Agent2API 的账号记录格式**（`provider: "workbuddy"`，
  填 `accessToken` / `refreshToken` / `uid` / `edition`…）再走 `/api/accounts/import`
- 或者从「设置 → 账号导入」那个全局入口导（它走 `import_accounts()`，merge 语义，不限提供商）
- 一次 10 个的话也可以一个个从面板加，但转换一次能一劳永逸

> ⚠️ 这批文件里有真实 token，别提交进 git，也别贴到公开地方。

---

## 六、日常运维

```bash
agent2api              # 启动（后台常驻，命令立刻返回，同一会话可继续用）
agent2api -f           # 前台启动（占住终端，Ctrl+C 停）
agent2api status       # 看状态
agent2api stop         # 停止
agent2api log          # 跟日志
```

`agent2api` / `start.sh` / `status-prompt.sh` 三个脚本的副本收在
[`docs/fork/scripts/`](./scripts/) 里，换手机时按下面恢复：

```bash
# 1. 装依赖
pkg install glibc-runner curl
# 2. 程序目录（从 GitHub Release 下载 arm64 包解压到 ~/a2abuild，见第二节）
mkdir -p ~/a2abuild && tar xzf agent2api-server-linux-arm64.tar.gz -C ~/a2abuild
# 3. 还原脚本
cd ~/"克隆仓库x/Agent2API"
cp docs/fork/scripts/agent2api  $PREFIX/bin/agent2api && chmod +x $PREFIX/bin/agent2api
cp docs/fork/scripts/start.sh   ~/a2abuild/start.sh
cp docs/fork/scripts/status-prompt.sh ~/a2abuild/status-prompt.sh
# 4. 提示符状态（~/.bashrc 末尾）
echo 'source "$HOME/a2abuild/status-prompt.sh"' >> ~/.bashrc
# 5. 数据目录 ~/.agent2api 单独备份/拷贝（含账号凭据，勿入 git）
```

| 事项 | 说明 |
|---|---|
| 面板地址 | 本机 `http://127.0.0.1:3065/login`，局域网 `http://192.168.1.5:3065/login` |
| 手机端 PWA | `…:3065/m` |
| 开机自启 | ❌ 没配。Termux 重启/被杀后要手动 `./start.sh` |
| 防杀后台 | 可以用 `termux-wake-lock`，还没加进脚本 |
| 数据备份 | 拷 `~/.agent2api/agent2api.db` 即可（里面是账号凭据，注意安全） |

---

## 七、已知坑速查

| 现象 | 原因 | 处理 |
|---|---|---|
| `cannot execute: required file not found` | 没走 glibc-runner | 用 `glibc-runner ./agent2api-server` |
| 面板 404，但 `/health` 200 | 没设 `AGENT2API_UI_DIR` | 设成 `~/a2abuild/ui` |
| 面板 401 `panel_login_required` | 没登录 / 没注册管理员 | 打开 `/login` |
| `/v1/*` 全拒 | 还没建网关 Key（fail-closed） | 面板「网关 Key」页建一把 |
| 插件安装 429 | 官网源站限流 | 见第三节补丁 |
| 端口 3065 被占 | 已有一个实例在跑 | `./start.sh status` |
| `[Docs] 同步失败 429` / `EasyClash 出口不可用` | 无害告警 | 忽略 |
| 日志里 `Wasm 资源池初始化失败` | Termux 内存映射限制 | 自动降级为按需分配，插件照常工作 |
| `Refresh token is invalid or expired.` | 该账号 refresh_token 失效（上游 400） | 面板里重新授权 / 重新粘贴 refresh_token，或禁用该账号 |
| 请求日志 `prompt == 缓存` 且只有几百 token | 插件 0.1.10 用量换算 bug | 装 fork Release 的 phanthy 0.1.11+（当前 0.1.13），见 `opencode-usage-上下文数字乱跳.md` |
| `refresh_result_unconfirmed` / 上次续期结果尚未确认 | 刷新响应丢失，旧票可能已被轮换 | 不要反复重试，重新登录该账号；插件 0.1.12 起不再重复消耗旧票，见 `phanthy-刷新掉线-排查.md` |
| 代理测试报 `google.com/generate_204` Connection reset | 本机网络访问不了 Google（默认测试网址） | 面板「网络代理 → 设置」把测试网址改成 `https://www.gstatic.com/generate_204` |

---

## 八、当前状态（2026-12-27 18:40 更新）

| 项 | 值 |
|---|---|
| 网关版本 | 运行中 **v3.7.7**（上游 `ea45a84f` 已合入 fork `main`，merge `d3e666ed`；2026-12-27 18:37 Termux 本地交叉编译部署生效）+ CDN 补丁 + OpenCode v2 适配 + 云构建 workflow |
| 上游更新 | 3.7.7 已合并（9 个提交：语音转写 `/v1/audio/transcriptions`、全局 IP 白名单、Antigravity 桌面端独立多开、插件版本兼容预检、WorkBuddy 国内版单账号换号容错等）；3.7.6 / 3.7.5 此前已合并部署。注意：3.7.7 起「管理员登录开启后默认关闭 API Key 访问普通管理接口」，用 API Key 调管理接口会返回 `api_key_management_disabled`，需在「设置 → 安全 → 管理接口访问控制」开启（面板网页登录不受影响） |
| 云同步 | 2026-12-26 17:27 切换到 **Cloudflare R2**（S3 兼容，桶 `cloud-r2`，区域 `auto`），自动同步开启、间隔 **60 分钟**；原坚果云 WebDAV 配置保留未启用；WebDAV 流量 bug 见 `cloud-sync-流量排查.md` |
| 运行目录 | `~/a2abuild/`（启动：`agent2api`，后台常驻；`agent2api -f` 前台） |
| 数据目录 | `~/.agent2api/` |
| 已装插件 | `agent2api-wasm-workbuddy` **0.1.11**、`agent2api-wasm-workbuddy-intl` **0.1.10**、`agent2api-wasm-raccoon` **0.1.11**、`agent2api-wasm-trae` **0.1.12**、`scnet-agent2api` **0.1.14**（官方签名）；`agent2api-wasm-phanthy` **0.1.13**（本地安装，fork 自 `1720609125/phanthywork-agent2api`：合入上游 0.1.13 内置窗口手机号登录，保留 0.1.11 用量换算、0.1.12 refresh_guard 续期防护）；社区插件 dashscope 0.5.0、astudio 0.1.5、alysis 0.4.1 |
| 局域网 IP | `192.168.1.5` |
| 调试抓包 | `debugMode` 开着时上游报文进 `debug_traffic`（含对话正文），排查完要关并清表 |

### 账号状态

- Phanthy 三个账号（`6eb3b9…` / `226795…` / `1e6989…`）：**2026-12-25 23:23 被用户在面板批量禁用**（日志：`批量修改 3 个账号（启用状态 → 禁用）`）。凭证本身正常，仍在每 20 分钟自动刷新成功；12-26 的流量走 `workbuddy-intl`。
- 2026-12-24 的掉线事故：`+86 192****8412` 因 refresh_token 轮换丢票失效，重新登录后恢复（详见 `phanthy-刷新掉线-排查.md`）。

### 未决事项

1. 修云同步快照范围：把 `account_limiter_events` / `api_key_usage_events` 从 `SYNCED_TABLES` 移除并调大默认间隔（见 `cloud-sync-流量排查.md`）
2. 开机自启 / 防杀后台（`termux-wake-lock`）
3. Phanthy 0.1.11 的用量修复 PR（#4）是否被上游合并；0.1.12 未提上游 PR
4. 是否把 `docs/fork/scripts/` 和本地 `~/a2abuild` 保持同步（当前一致）
5. GitHub Actions 被禁用（`Actions has been disabled for this repository`，仓库 `actions/permissions` 显示 enabled=true、其它仓库正常，疑似 GitHub 平台限制，待用户查 GitHub 邮箱/设置）；恢复前升级用本地编译
6. WorkBuddy 国内版 401/12153 批量掉号（上游 Issue #1156 OPEN，无官方修复；3.7.7 的单账号换号容错不解决吊销）

### 本地编译（GitHub Actions 不可用时的替代，2026-12-27 实测 10 分钟）

- 安装 `gcc-glibc`（Termux `glibc` 仓库；需同时装 `libmpc-glibc`/`libmpfr-glibc`/`libisl-glibc`，本次因 apt 镜像同步失败改为手动下 deb `dpkg -i`）
- 下载官方 Rust 1.100.1 glibc 工具链（`rustc`/`cargo`/`rust-std` 的 `aarch64-unknown-linux-gnu` 包，rsproxy 镜像），解到 `~/tmp_ai/a2a-377/toolchain/official`
- 关键坑：`glibc-runner` 脚本会把参数拼成一行 `bash -c` 导致 cargo 的 `--check-cfg=cfg(feature,values(...))` 被拆坏 → 包装脚本直接 exec `/data/data/com.termux/files/usr/glibc/lib/ld-linux-aarch64.so.1 --library-path ...`；`ar`/`ranlib` 用 glibc 的 `ar`/`ranlib`（没有 `aarch64-linux-gnu-ar`）；cargo 需 `SSL_CERT_FILE`/`CARGO_HTTP_CAINFO` 指向 Termux `etc/tls/cert.pem`；编译时 PATH 前置 glibc/bin 让 gcc 找到 glibc 的 `ld`
- 编译脚本：`~/tmp_ai/a2a-377/build.sh`，产物 `~/tmp_ai/a2a-377/target/release/agent2api-server`；旧 3.7.6 备份在 `~/tmp_ai/a2a-377/backup/`
