# Phanthy 账号「刷新后掉线」排查（refresh_token 轮换丢票）—— 已加防护

状态：**已定位并加固**（2026-12-24 排查，插件 0.1.12 加固）。属于**推断**（基于本地证据），
没有向上游插件仓库提 PR。

## 症状

2026-12-24 晚，Phanthy 账号 `+86 192****8412`（`phanthy-account-6eb3b9…`，当天 13:30 网页登录添加）
在 18:59 之后所有请求返回：

```
Phanthy 上游错误（HTTP 400）：Refresh token is invalid or expired.
```

面板里查余额同样报 400；但重新网页登录一次后立刻恢复。

## 结论（一句话）

`refresh_token` 是一次性轮换凭据。18:49 自动续期时请求 **30 秒超时**（`durationMs=30015`，
正好是插件 `open_raw_timeout(..., 30_000)` 的时限），上游可能已经处理并轮换了 refresh_token，
但新票在响应里丢了；本地仍留着旧票，18:59 再刷新就被上游判 `invalid_grant`。

不是用量大、不是模型限额、不是封号：余额 19:11 仍有 7961 积分，400 发生在 `/oauth/token`
换票接口而不是 `/v1/messages`；重新登录换新票即恢复。

## 时间线（`~/.agent2api/agent2api.db` 的 `logs` / `requests`）

| 时间 | 事件 |
|---|---|
| 13:30:29 | 网页登录添加账号 |
| 14:26 ～ 18:28 | 每 ~20 分钟自动刷新一次，**全部成功** |
| 18:48:47 | 检测到 2 个临期账号，开始自动刷新；先刷 `6eb3b9…` |
| 18:49:17 | ❌ `换票响应缺少 access_token`，`durationMs=30015`（30s 超时；响应为空导致 `access_token` 缺失） |
| 18:49:19 | 另一个账号刷新成功 |
| 18:50:07 | 网关重启；前后日志有 `Connection reset by peer`、`EasyClash 出口不可用`（网络抖动） |
| 18:53:22 | 该账号最后一次正常转发成功（旧 access_token 仍有效） |
| 18:59:24 | 再刷新 → 上游 HTTP 400 `invalid_grant`（`Refresh token is invalid or expired.`） |
| 19:00:43～19:01:09 | 3 次请求落到它 → 400；随后用户在面板禁用该账号 |
| 19:10:30～19:11:45 | 用户重新网页登录 → 账号恢复，重新启用 |

## 根因（插件侧，`agent2api-wasm-phanthy` 0.1.10/0.1.11）

`src/account.rs` 的 `ensure()`：

1. 刷新请求超时/断连/5xx 等「不知道上游有没有处理」的失败**没有留任何标记**，下次继续拿旧
   `refresh_token` 重试 → 必 `invalid_grant`；
2. 上游明确 `invalid_grant` 时，错误码原样透传（`invalid_grant`），网关
   `is_relogin_refresh_error` 不认，不打 `needsRelogin`、后台每轮继续重刷；
3. 没有用 SDK 现成的 `sdk::refresh_guard::Reservation`（qoder / qwenwork / kiro 等插件都在用）。

## 修复（插件 0.1.12）

仓库 fork：<https://github.com/zzgs219G/phanthywork-agent2api>（分支 `fix/refresh-guard`，提交 `6aef6dd`）
Release：<https://github.com/zzgs219G/phanthywork-agent2api/releases/tag/v0.1.12>

- `ensure()` 发换票请求前 `refresh_guard::Reservation::acquire("credential-refresh", refresh)` 登记旧票
  stamp；**成功保存新 secret 后才 `complete()`**；
- 超时/断连/5xx 等未确认失败保留预约 → 下次直接报 `refresh_result_unconfirmed`（SDK 文案：
  「上次续期结果尚未确认，不会重复消耗原刷新凭据；请重新登录并更新凭据」），不再消耗旧票；
- 上游明确 `invalid_grant` → 映射为 `refresh_token_expired`（网关认这个码 → 打 `needsRelogin` 标记、
  停止重试）并清掉预约；重新登录换新 refresh_token 后自动恢复；
- `token.expiring` 对未确认账号返回 false，自动维护不再重复刷新；
- 单测 2 个 + E2E 9 条断言（5xx 未确认后再次刷新被拦、`invalid_grant` 归类、换新票恢复）。

**没有给上游提 PR**（这只是基于本地证据的推断）。之前 0.1.11 的 Anthropic 用量修复仍保留 PR #4。

## 附带发现

- 代理连通性测试默认打 `https://www.google.com/generate_204`，本机网络对 google 被 reset
  （`curl` 也复现）；`https://www.gstatic.com/generate_204` 正常 204。可在面板「网络代理 → 设置」
  改测试网址。
- 上游 Agent2API `fbeb874f`（2026-12-24）已统一识别 `refresh_result_unconfirmed` 等未确认码；
  本机网关目前是旧版（合并上游前），所以插件对 `invalid_grant` 额外映射成旧网关认识的
  `refresh_token_expired` 兜底。

## 相关文件

| 文件 | 作用 |
|---|---|
| `~/tmp_ai/phanthywork-agent2api/src/account.rs` | `ensure()` / `exchange_refresh()` / `is_refresh_token_rejected()` / `clear_refresh_guard()` |
| `~/tmp_ai/phanthy-build/` | Termux 上的 wasm 交叉编译环境（官方 glibc rustc 1.100.1 + wasm32 std + Termux clang 包装器） |
| `~/tmp_ai/phanthy-release/` | 打包产物（0.1.11 / 0.1.12 zip） |
