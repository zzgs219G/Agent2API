# OpenCode 底部「上下文」数字乱跳（20.7K → 600）—— 排查记录

状态：**根因已定位到链路，最后一环（哪一行把 `cache_read` 写成与 `prompt` 同值）未钉死**。
未改动任何代码。

## 症状（用户 2026-12-24 反馈）

OpenCode TUI 底部：

```
⬝⬝⬝⬝⬝⬝⬝⬝ esc interrupt      20.7K (2%) · 100% cache
```

- 显示的上下文量 **20.7K**，而实际请求体已经是 **100 万字节量级**（`~/.agent2api/debug/last-request.meta.txt`
  记过一次 `661584B`、一次 `973538B`，messages 数 213～215）。
- 过一会儿这个数字会**掉到 600 多**，像是"上下文被清零重算"。
- `100% cache` 一直是 100%。

## 结论（一句话）

网关回给 OpenCode 的 chat `usage` 里，**`prompt_tokens` 只等于上游 Anthropic 口径中
"未命中缓存的那部分"**，而 `prompt_tokens_details.cached_tokens` 又被写成了和
`prompt_tokens` 相同的值。于是：

- OpenCode 用它算上下文 → 只看到几百（`20.7K`、`600` 这种数字）
- 再经 `usage.rs` 的 anthropic 换算公式 `input_tokens = prompt - cache_read - cache_creation`
  → 两边相等相减，**`input_tokens` 恒为 0** → 底部"清零"跳动

## 证据链

### 1) 上游原始报文（`debug_traffic`，从 `~/.agent2api/agent2api.db` 导出）

`content[0].usage` 的 `message_delta` 帧（抓包 `aedea8e0`，17:11:12）：

```json
{"input_tokens": 366, "cache_read_input_tokens": 199936, "output_tokens": 1781,
 "billing_usage": {"openai_usage": {
     "prompt_tokens": 200302, "cached_tokens": 199936, "completion_tokens": 1781,
     "total_tokens": 202083, "semantic": "openai", "source": "oai_chat"}}}
```

Anthropic 口径：`input_tokens` **不含**缓存，真实上下文 = `366 + 199936 = 200302`。
上游自己也在 `billing_usage.openai_usage.prompt_tokens` 给了全量 200302。

同一响应的 `message_start` 帧里 `input_tokens` 是另一个数（该条抓包是 211131），
说明两帧是互补上报，需要按字段吸收（`anthropic_outbound.rs:750` 的 `absorb_usage` 已按此实现）。

多条对照（按 `upstream_request_id` 精确匹配到 `requests` 表）：

| 抓包 | 时间 | 上游 delta `input_tokens` | 上游 delta `cache_read` | 网关 DB `prompt_tokens` | 网关 DB `cache_read_tokens` |
|---|---|---|---|---|---|
| aedea8e0 | 17:11:12 | 366 | 199936 | 366 | **366** |
| d9872dbd | 17:08:53 | 1274 | 195584 | 1274 | **1274** |
| 63e079e2 | 17:29:43 | 521 | 208000 | 521 | **521** |

→ **DB 的 `prompt` 等于上游 `input_tokens`（未命中部分），`cache_read` 被写成了同值。**

### 2) 下游实际发出的帧（`request_raw.response_body`）

```
17:29:43  {"usage":{"completion_tokens":73,"prompt_tokens":521,
                    "prompt_tokens_details":{"cached_tokens":521},"total_tokens":594}}
17:38:01  {"usage":{"completion_tokens":339,"prompt_tokens":644,
                    "prompt_tokens_details":{"cached_tokens":644},...}}
```

`cached_tokens == prompt_tokens`，且都只有几百 —— 客户端看到的就是这个。

### 3) OpenCode 侧落库（`~/.local/share/opencode/opencode.db`，`session_message.type='assistant'`）

```
seq 940  {"input": 0, "output": 1467, "cache": {"read": 550}}
seq 953  {"input": 0, "output": 4038, "cache": {"read": 833}}
seq 969  {"input": 0, "output": 2439, "cache": {"read": 1252}}
seq 989  {"input": 0, "output": 2170, "cache": {"read": 987}}
```

- `input` **恒为 0**；只有 `cache.read` 有值，而且值就是上面那些几百的数。
- 统计：用 `agent2api-*` 这个 provider 的两个会话，79 条里只有 2 条 `input > 0`，
  76 条里只有 3 条 —— 而用 `local` provider 的会话 16505 条**全部** `input > 0`（最大 83 万）。
  → **问题只出在走 phanthy 这条线上**，不是 OpenCode 本身。

### 4) 换算公式（`desktop-tauri/src-tauri/server/src/server/core/protocol/usage.rs:113-123`）

```rust
pub fn anthropic(&self) -> Value {
    let cache_read = self.cache_read.unwrap_or(0);
    let cache_creation = self.cache_creation.unwrap_or(0);
    json!({
        "input_tokens": self.prompt.unwrap_or(0)
            .saturating_sub(cache_read).saturating_sub(cache_creation).max(0),
        ...
    })
}
```

因为 `prompt == cache_read`，`prompt - cache_read == 0` → **`input_tokens` 恒为 0**
→ OpenCode 底部按 `input` 算上下文，于是显示 0 / 几百，再"重置"。

## 尚未钉死的一环

`cache_read_input_tokens: 199936` 是在哪一步变成 `366` 的，还没定位到确切代码行：

- 候选 A：**`agent2api-wasm-phanthy` 0.1.10 插件**（第三方社区插件，`signed: false`，
  仓库 `1720609125/phanthywork-agent2api`）在 wasm 内把 Anthropic 响应转成 chat 帧时，
  把 `prompt_tokens` 填成未命中部分、`cached_tokens` 又填成同一个值。
  依据：`phanthy.wasm` 里**没有** `protocol.open/push`（不走网关的协议转换器），
  但有 `chat.completion.chunk` / `prompt_tokens` / `prompt_tokens_details` / `cached_tokens` /
  `cache_read_input_tokens` 这些字符串 → 响应是**插件自己拼的**。
- 候选 B：网关侧 `plugin_host/stream.rs:168`（`chunk.get("usage")` → `telemetry.report_usage`）
  到 `upstream/usage.rs` 的别名提取（`PROMPT_KEYS` / `CACHE_READ_KEYS` / `preferred_count`
  "取第一个正数"）把嵌套与顶层两项取串了。

要区分 A/B，只需一眼：插件吐出的那个 chat 帧的 `usage` 原样长什么样。
（本轮把这件事拖太久，用户叫停。）

## 相关文件（都在 `~/克隆仓库x/Agent2API/desktop-tauri/src-tauri/`）

| 文件 | 作用 |
|---|---|
| `server/src/server/core/protocol/anthropic_outbound.rs:750` | 上游 Anthropic SSE → chat 帧；`absorb_usage` 按字段吸收两帧 usage |
| `server/src/server/core/protocol/anthropic_outbound.rs:799` | `prompt_tokens = input + cache_read + cache_creation`（这里是**对**的） |
| `server/src/server/core/protocol/usage.rs:113` | `anthropic()` 反算 `input_tokens`（`prompt == cache_read` 时得 0） |
| `server/src/server/core/plugin_host/stream.rs:168` | 插件流里读 `usage` → `telemetry.report_usage` |
| `server/src/server/core/upstream/usage.rs:111` | `extract_usage` → `TokenUsage::from_chat`，别名表在 `usage.rs:5-20` |

## 排查时用的方法（可复用）

- 打开调试抓包：`PUT /api/debug {"debugMode":true}`（面板令牌见 `kv.panelAccessSessions`）→
  上游原始报文进 `debug_traffic` 表，**含 `message_delta` 帧**（关键）。
- 下游实际发出的字节在 `request_raw.response_body`。
- OpenCode 自己的用量在 `~/.local/share/opencode/opencode.db` 的 `session_message` 表
  （`type='assistant'` 的 `data.tokens`）。
- 三方按 `requests.upstream_request_id`（`x-request-id: xxx`）精确对齐，不要按时间戳配
  （并发请求会配错）。

## 收尾提醒

- 本轮**没有改任何代码**；调试模式（`debugMode`）目前是**开着**的，`debug_traffic`
  里已积了一批含真实对话内容的上游报文 —— 排查完记得关掉并清表。
- 临时面板令牌 `usage-probe` 还在 `kv.panelAccessSessions` 里，排查完要删并重启网关。
