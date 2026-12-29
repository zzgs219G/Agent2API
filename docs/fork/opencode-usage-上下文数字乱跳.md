# OpenCode 底部「上下文」数字乱跳（20.7K → 600）—— 已定位并修复

状态：**已修复**（2026-12-24）。根因在第三方插件 `agent2api-wasm-phanthy` 的 Anthropic → Chat 用量换算。
网关侧（Agent2API 本体）无 bug、未改动。

## 症状

OpenCode TUI 底部：

```
⬝⬝⬝⬝⬝⬝⬝⬝ esc interrupt      20.7K (2%) · 100% cache
```

- 显示的上下文量只有几百～20.7K，而实际请求体已是 100 万字节量级（messages 数 200+）。
- 过一会儿数字会掉到 600 多，像是「上下文被清零重算」。
- `100% cache` 一直是 100%。
- 网关「请求日志」页同样如此：每行 `↑335·↓170 / 缓存 335 (100.0%)`，即
  `prompt_tokens == cache_read_tokens`，且只有几百。

## 根因

`agent2api-wasm-phanthy` 插件（v0.1.10，第三方社区插件，`signed: false`，
仓库 `1720609125/phanthywork-agent2api`）在 `src/chat.rs` 里自己把上游
`/v1/messages`（Anthropic 口径）的 SSE 转成 chat 帧，`usage_frame()` 写错了：

- Anthropic 的 `input_tokens` **不含**缓存读写，真实上下文 =
  `input_tokens + cache_read_input_tokens + cache_creation_input_tokens`
- 插件直接把 `input_tokens` 当 `prompt_tokens` 全量，`cached_tokens` 又被
  `clamp(0, prompt)` 截成同值

于是下游看到 `prompt == cached == 几百`；网关再按
`protocol/usage.rs` 的 `anthropic()` 反算 `input_tokens = prompt - cache_read - cache_creation`
恒得 0 → OpenCode 底部按 `input` 算上下文 → 0 / 几百 → 「乱跳」。

## 证据链（修复前）

### 1) 上游原始报文（`debug_traffic`，`/v1/messages`）

`message_start` 帧 `input_tokens: 79478`（占位，`cache_read: 0`），
`message_delta` 帧才是真实读数：

```json
{"type":"message_delta","usage":{
  "billing_usage":{"openai_usage":{
    "prompt_tokens":73071,"prompt_tokens_details":{"cached_tokens":72320},
    "completion_tokens":531,"total_tokens":73602}},
  "input_tokens":751,"cache_read_input_tokens":72320,
  "cache_creation_input_tokens":0,"output_tokens":531}}
```

多条对照（`message_delta` 帧）：

| 抓包 | 时间 | delta `input_tokens` | delta `cache_read` | 真实上下文 | 修复前网关 DB `prompt` / `cache_read` |
|---|---|---|---|---|---|
| aedea8e0 | 17:11:12 | 366 | 199936 | 200302 | 366 / **366** |
| d9872dbd | 17:08:53 | 1274 | 195584 | 196858 | 1274 / **1274** |
| 63e079e2 | 17:29:43 | 521 | 208000 | 208521 | 521 / **521** |
| c066ab53 | 18:25:07 | 751 | 72320 | 73071 | 751 / **751** |

### 2) 修复前下游实际发出的帧（`request_raw.response_body`）

```
{"usage":{"completion_tokens":531,"prompt_tokens":751,
          "prompt_tokens_details":{"cached_tokens":751},"total_tokens":1282}}
```

### 3) OpenCode 侧落库（`opencode.db`，`session_message.type='assistant'`）

```
{"input": 0, "output": 1467, "cache": {"read": 550}}
{"input": 0, "output": 4038, "cache": {"read": 833}}
```

`input` 恒为 0，只有 `cache.read` 是几百的错值。

### 4) 为什么不是网关的协议转换器

网关自带的 `protocol/anthropic_outbound.rs` 的 `complete()` 写法是对的
（`prompt = input + cache_read + cache_creation`，还会带 `cache_creation_input_tokens` /
`magpie_cache_unknown` 字段）。而实际下发的 chat 帧里没有这些字段、且走的是
「会话式转发」→ `plugin_host/stream.rs` 直接读插件吐出的 `chunk.usage`，
说明帧是插件自己拼的（`phanthy.wasm` 里也含 `chat.completion.chunk` 等字符串）。

## 修复

插件 `1720609125/phanthywork-agent2api` fork 到 `zzgs219G/phanthywork-agent2api`，
版本 0.1.10 → **0.1.11**：

- `src/chat.rs`：新增 `anthropic_usage_frame()`，`message_start` / `message_delta`
  两帧共用；`prompt = input + cache_read + cache_creation`，`cached_tokens = cache_read`
- 单测 3 个（含线上实测 751 + 72320 = 73071）、mock / E2E 改为带缓存命中的 Anthropic
  usage 形态并加断言
- fork Release：<https://github.com/zzgs219G/phanthywork-agent2api/releases/tag/v0.1.11>
  （附件 `agent2api-wasm-phanthy-0.1.11-wasm32-unknown-unknown.zip`，sha256 `3d516397…0a910`）
- 上游 PR：<https://github.com/1720609125/phanthywork-agent2api/pull/4>

本机安装：面板「插件 → 安装本地插件」选 zip，或 `POST /api/plugins/install`。

### 修复后实测（同一网关，插件 0.1.11）

```
18:39:31  prompt=195730  cache_read=195456  completion=96
18:39:34  prompt=196023  cache_read=187648  completion=120
```

下游帧：

```json
{"usage":{"completion_tokens":120,"prompt_tokens":196023,
          "prompt_tokens_details":{"cached_tokens":187648},"total_tokens":196143}}
```

请求日志页恢复真实上下文量与命中率，OpenCode 底部数字正常。

## 换手机 / 重装时

不要从社区源装 0.1.10（仍是坏版本），用 fork Release 的 **0.1.13** zip（包含 0.1.11 的用量修复与 0.1.12 的 refresh_guard 加固）；
若上游合并了 PR #4 并发了新版本，再切回官方源即可。

## 排查时用的方法（可复用）

- 打开调试抓包：`PUT /api/debug {"debugMode":true}` → 上游原始报文进
  `debug_traffic` 表（含 `message_delta` 帧）。排查完记得关掉并清表。
- 下游实际发出的字节在 `request_raw.response_body`。
- OpenCode 自己的用量在 `~/.local/share/opencode/opencode.db` 的 `session_message` 表。
- 三方按 `requests.upstream_request_id` 精确对齐，不要按时间戳配（并发会配错）。
- 本机 wasm 交叉编译环境（Termux 无 wasm32 std）：`~/tmp_ai/phanthy-build/`
  （官方 glibc rustc 1.100.1 + aarch64/wasm32 std + Termux clang 包装器），
  源码 `~/tmp_ai/phanthywork-agent2api/`。
