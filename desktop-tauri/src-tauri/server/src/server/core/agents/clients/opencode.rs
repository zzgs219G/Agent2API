//! OpenCode 客户端适配器（同时支持 v1 的 `provider` 与 v2 的 `providers` 两种配置形态）。
//!
//! ── 两代格式的差别 ──────────────────────────────────────────
//!
//! | | v1（≤1.x） | v2（≥2.0） |
//! |---|---|---|
//! | 顶层容器 | `provider`（单数） | `providers`（复数） |
//! | SDK 包 | `npm: "@ai-sdk/openai-compatible"` | `package: "@opencode/ai/providers/openai-compatible"` |
//! | 端点 / 密钥 | `options.baseURL` / `options.apiKey` | `settings.baseURL` / `settings.apiKey` |
//! | 工具开关 | `tool_call` | `capabilities.tools` |
//! | 输入模态 | `modalities.input` | `capabilities.input` |
//! | 思考能力 | `reasoning: bool` + `variants` | `capabilities.reasoning: {supported, effort[]}` |
//! | 模型 id | 键就是 id | 键是 id，另有 `modelID` 字段 |
//!
//! 两代的 `models` / `limit.context` / `limit.output` 形状一致，这两处共用实现。
//!
//! ── 怎么判定用哪一代 ────────────────────────────────────────
//! 看顶层有没有 `providers`（对象）：有就是 v2。**不再因为见到 `providers`
//! 就拒绝读写** —— 那正是本模块此前对 v2 用户「已停止写入」的由来。
//!
//! 写入时**沿用原配置的代数**（v2 配置写回 v2 字段、v1 配置写回 v1 字段），
//! 不做跨代迁移：在用户的配置文件里悄悄换结构会让他自己打开 OpenCode 时
//! 认不出自己的配置。

use serde_json::{json, Value};

use super::super::Profile;
use super::{model, native_entry, native_id, remove, set, string};

/// 配置是 v2 形态吗？判据只是顶层有没有 `providers` 对象。
fn is_v2(value: &Value) -> bool {
    value.get("providers").is_some_and(Value::is_object)
}

/// v1 的 `npm` 与 v2 的 `package` 都映射到网关的 protocol 口径。
fn protocol_of(package: &str) -> &'static str {
    if package.contains("anthropic") {
        "anthropic"
    } else if package.ends_with("/openai") || package.contains("openai/responses") {
        "responses"
    } else {
        "openai_chat"
    }
}

/// 网关 protocol → v1 的 npm 包名。
fn npm_of(protocol: &str) -> &'static str {
    match protocol {
        "anthropic" => "@ai-sdk/anthropic",
        "responses" => "@ai-sdk/openai",
        _ => "@ai-sdk/openai-compatible",
    }
}

/// 网关 protocol → v2 的 package 名。
///
/// v2 的包名形如 `@opencode/ai/providers/<name>`（见用户配置与本机实测）。
/// anthropic / openai 沿用官方包名口径；其它一律走 openai-compatible。
fn package_of(protocol: &str) -> &'static str {
    match protocol {
        "anthropic" => "@opencode/ai/providers/anthropic",
        "responses" => "@opencode/ai/providers/openai",
        _ => "@opencode/ai/providers/openai-compatible",
    }
}

/// 取某个 provider 条目的「端点 / 密钥 / 模型开关」这几个差异字段，按代数分派。
struct View<'a> {
    /// 端点 / 密钥所在的对象键（v1 = `options`，v2 = `settings`）
    settings_key: &'static str,
    entry: &'a Value,
}

impl<'a> View<'a> {
    fn new(entry: &'a Value, v2: bool) -> Self {
        Self { settings_key: if v2 { "settings" } else { "options" }, entry }
    }
    fn pointer(&self, field: &str) -> Option<&'a Value> {
        self.entry.get(self.settings_key).and_then(|object| object.get(field))
    }
    fn base(&self) -> String {
        self.pointer("baseURL").and_then(Value::as_str).unwrap_or("").to_string()
    }
    fn api_key(&self) -> String {
        self.pointer("apiKey").and_then(Value::as_str).unwrap_or("").to_string()
    }
    /// 工具开关：v1 在顶层 `tool_call`，v2 在 `capabilities.tools`。
    fn tools(&self, v2: bool) -> Option<bool> {
        if v2 {
            self.entry.pointer("/capabilities/tools").and_then(Value::as_bool)
        } else {
            self.entry.get("tool_call").and_then(Value::as_bool)
        }
    }
    /// 输入模态里的 image / video：v1 在 `modalities.input`，v2 在 `capabilities.input`。
    fn inputs(&self, v2: bool) -> Option<Vec<String>> {
        let at = if v2 { "/capabilities/input" } else { "/modalities/input" };
        self.entry.pointer(at).and_then(Value::as_array).map(|items| {
            items.iter().filter_map(Value::as_str).map(str::to_string).collect()
        })
    }
    /// 思考：v1 是顶层 `reasoning: bool`；v2 是 `capabilities.reasoning.supported`。
    fn reasoning(&self, v2: bool) -> Option<bool> {
        if v2 {
            self.entry.pointer("/capabilities/reasoning/supported").and_then(Value::as_bool)
        } else {
            self.entry.get("reasoning").and_then(Value::as_bool)
        }
    }
    /// 思考档位：v2 直接给 `capabilities.reasoning.effort[]`；v1 从 `variants` 里收集。
    fn efforts(&self, v2: bool, protocol: &str) -> Vec<String> {
        if v2 {
            return self
                .entry
                .pointer("/capabilities/reasoning/effort")
                .and_then(Value::as_array)
                .map(|items| items.iter().filter_map(Value::as_str).map(str::to_string).collect())
                .unwrap_or_default();
        }
        let effort_key = if protocol == "anthropic" { "effort" } else { "reasoningEffort" };
        self.entry
            .get("variants")
            .and_then(Value::as_object)
            .map(|variants| {
                variants
                    .values()
                    .filter(|variant| variant.get("disabled").and_then(Value::as_bool) != Some(true))
                    .filter_map(|variant| {
                        if protocol == "anthropic"
                            && variant.pointer("/thinking/type").and_then(Value::as_str) == Some("disabled")
                        {
                            Some("none".to_string())
                        } else {
                            variant.get(effort_key).and_then(Value::as_str).map(str::to_string)
                        }
                    })
                    .collect()
            })
            .unwrap_or_default()
    }
}

pub fn read(value: &Value) -> Result<Vec<Profile>, String> {
    if !value.is_object() {
        return Err("OpenCode 配置必须是对象".into());
    }
    let v2 = is_v2(value);
    let container = if v2 { "providers" } else { "provider" };
    let selected = string(value, "model");
    let (active, active_model) = selected.split_once('/').unwrap_or(("", ""));
    let mut profiles = Vec::new();
    if let Some(providers) = value.get(container).and_then(Value::as_object) {
        for (id, entry) in providers {
            let view = View::new(entry, v2);
            let base = view.base();
            if base.is_empty() {
                continue;
            }
            let package = if v2 { string(entry, "package") } else { string(entry, "npm") };
            let protocol = protocol_of(&package);
            let name = string(entry, "name");
            let mut profile = Profile::new(id, if name.is_empty() { id } else { &name }, protocol, &base);
            profile.enabled = id == active;
            profile.default = profile.enabled;
            profile.native.entry = entry.clone();
            profile.api_key = view.api_key();
            if let Some(env) = profile.api_key.strip_prefix("{env:").and_then(|key| key.strip_suffix('}')) {
                profile.env_key = env.into();
                profile.api_key.clear();
                profile.auth_mode = "env".into();
            }
            if let Some(models) = entry.get("models").and_then(Value::as_object) {
                for (id, entry) in models {
                    let mut model = model(id, entry);
                    model.context_window = entry.pointer("/limit/context").and_then(Value::as_u64);
                    model.max_output_tokens = entry.pointer("/limit/output").and_then(Value::as_u64);
                    let inner = View::new(entry, v2);
                    // 模型级的能力开关：v2 走 `capabilities.*`，v1 走顶层与大写的 modalities。
                    model.supports_tools = inner.tools(v2);
                    if let Some(inputs) = inner.inputs(v2) {
                        model.supports_images = Some(inputs.iter().any(|value| value == "image"));
                        model.supports_video = Some(inputs.iter().any(|value| value == "video"));
                    }
                    model.supports_reasoning = inner.reasoning(v2);
                    let levels = inner.efforts(v2, protocol);
                    if !levels.is_empty() {
                        model.reasoning_levels = levels;
                    }
                    // v1 的 effort 取值：anthropic 走 `options.effort`，其余走 `options.reasoningEffort`
                    let effort_key = if protocol == "anthropic" { "effort" } else { "reasoningEffort" };
                    model.effort = if protocol == "anthropic"
                        && entry.pointer("/options/thinking/type").and_then(Value::as_str) == Some("disabled")
                    {
                        "none".into()
                    } else {
                        entry
                            .pointer("/options")
                            .and_then(|options| options.get(effort_key))
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string()
                    };
                    if !model.effort.is_empty() && !model.reasoning_levels.contains(&model.effort) {
                        model.reasoning_levels.push(model.effort.clone());
                    }
                    profile.models.push(model);
                }
            }
            profile.model = if profile.enabled {
                active_model.into()
            } else {
                profile.models.first().map(|model| model.id.clone()).unwrap_or_default()
            };
            profiles.push(profile);
        }
    }
    if !selected.is_empty() && !profiles.iter().any(|profile| profile.enabled) {
        let mut profile = Profile::new(active, "OpenCode 内置模型", "openai_chat", "");
        profile.model = active_model.into();
        profile.native.settings = json!({ "model": selected });
        profiles.push(profile);
    }
    Ok(profiles)
}

fn write_effort(value: &mut Value, effort: &str, anthropic: bool) -> Result<(), String> {
    if !anthropic {
        return set(value, &["reasoningEffort"], json!(effort));
    }
    remove(value, &["reasoningEffort"]);
    if matches!(effort, "none" | "off" | "disabled") {
        set(value, &["thinking"], json!({ "type": "disabled" }))?;
        remove(value, &["effort"]);
    } else {
        if !matches!(value.pointer("/thinking/type").and_then(Value::as_str), Some("enabled" | "adaptive")) {
            set(value, &["thinking"], json!({ "type": "adaptive" }))?;
        }
        set(value, &["effort"], json!(effort))?;
    }
    Ok(())
}

/// 把一条模型写进 provider 条目的 `models`（两代形状一致：`limit` / 能力字段的位置不同）。
fn write_model(entry: &mut Value, profile: &Profile, v2: bool, model: &super::super::Model) -> Result<(), String> {
    let mut item = entry
        .get("models")
        .and_then(|value| value.get(&model.id))
        .cloned()
        .unwrap_or_else(|| json!({}));
    set(
        &mut item,
        &["name"],
        json!(if model.name.is_empty() { &model.id } else { &model.name }),
    )?;
    if let Some(value) = model.context_window {
        set(&mut item, &["limit", "context"], json!(value))?;
    }
    if let Some(value) = model.max_output_tokens {
        set(&mut item, &["limit", "output"], json!(value))?;
    }
    if v2 {
        // v2：能力开关全部收进 `capabilities`。
        if let Some(value) = model.supports_tools {
            set(&mut item, &["capabilities", "tools"], json!(value))?;
        }
        if model.supports_images.is_some() || model.supports_video.is_some() {
            let mut input = item
                .pointer("/capabilities/input")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_else(|| vec![json!("text")]);
            for (name, flag) in [("image", model.supports_images), ("video", model.supports_video)] {
                if let Some(flag) = flag {
                    input.retain(|value| value != name);
                    if flag {
                        input.push(json!(name));
                    }
                }
            }
            set(&mut item, &["capabilities", "input"], json!(input))?;
        }
        if let Some(value) = model.supports_reasoning {
            set(&mut item, &["capabilities", "reasoning", "supported"], json!(value))?;
        }
        if !model.reasoning_levels.is_empty() && model.supports_reasoning != Some(false) {
            set(
                &mut item,
                &["capabilities", "reasoning", "effort"],
                json!(model.reasoning_levels),
            )?;
        }
        if model.effort.is_empty() || model.effort == "default" {
            let had = item.pointer("/capabilities/reasoning/effort").is_some();
            if model.supports_reasoning == Some(false) && !had {
                remove(&mut item, &["capabilities", "reasoning", "effort"]);
            }
        }
        // 模型 id 的显式字段（v2 才有）：只在缺省时补，不覆盖用户手写的值。
        if item.get("modelID").is_none() {
            set(&mut item, &["modelID"], json!(model.id))?;
        }
    } else {
        // v1：能力开关在顶层。
        if let Some(value) = model.supports_tools {
            set(&mut item, &["tool_call"], json!(value))?;
        }
        if model.supports_images.is_some() || model.supports_video.is_some() {
            let mut input = item
                .pointer("/modalities/input")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_else(|| vec![json!("text")]);
            for (name, flag) in [("image", model.supports_images), ("video", model.supports_video)] {
                if let Some(flag) = flag {
                    input.retain(|value| value != name);
                    if flag {
                        input.push(json!(name));
                    }
                }
            }
            set(&mut item, &["modalities", "input"], json!(input))?;
        }
        if let Some(value) = model.supports_reasoning {
            set(&mut item, &["reasoning"], json!(value))?;
        }
        if !model.reasoning_levels.is_empty() && model.supports_reasoning != Some(false) {
            for level in &model.reasoning_levels {
                let mut variant = item
                    .get("variants")
                    .and_then(|variants| variants.get(level))
                    .cloned()
                    .unwrap_or_else(|| json!({}));
                write_effort(&mut variant, level, profile.protocol == "anthropic")?;
                remove(&mut variant, &["disabled"]);
                set(&mut item, &["variants", level], variant)?;
            }
        }
        if model.supports_reasoning == Some(false) {
            if let Some(variants) = item.get_mut("variants").and_then(Value::as_object_mut) {
                variants.retain(|_, variant| {
                    variant.get("reasoningEffort").is_none()
                        && variant.get("effort").is_none()
                        && variant.get("thinking").is_none()
                });
            }
        }
        if model.supports_reasoning == Some(false)
            || model.effort.is_empty()
            || model.effort == "default"
        {
            let had_effort = item.pointer("/options/effort").is_some();
            for key in ["reasoningEffort", "effort"] {
                remove(&mut item, &["options", key]);
            }
            if had_effort || model.supports_reasoning == Some(false) {
                remove(&mut item, &["options", "thinking"]);
            }
        } else {
            let mut options = item.get("options").cloned().unwrap_or_else(|| json!({}));
            write_effort(&mut options, &model.effort, profile.protocol == "anthropic")?;
            set(&mut item, &["options"], options)?;
        }
    }
    set(&mut entry, &["models", &model.id], item)?;
    Ok(())
}

pub fn write(value: &mut Value, profile: &Profile, operation: &str) -> Result<(), String> {
    let v2 = is_v2(value);
    let container = if v2 { "providers" } else { "provider" };
    let settings_key = if v2 { "settings" } else { "options" };
    let id = native_id(profile);
    let mut entry = native_entry(
        value.get(container).and_then(|v| v.get(&id)),
        &profile.native.entry,
    )?;
    set(&mut entry, &["name"], json!(profile.name))?;
    if v2 {
        set(&mut entry, &["package"], json!(package_of(&profile.protocol)))?;
    } else {
        set(&mut entry, &["npm"], json!(npm_of(&profile.protocol)))?;
    }
    set(&mut entry, &[settings_key, "baseURL"], json!(profile.base_url))?;
    if profile.auth_mode == "env" {
        set(
            &mut entry,
            &[settings_key, "apiKey"],
            json!(format!("{{env:{}}}", profile.env_key)),
        )?;
    } else {
        super::apply_credential(&mut entry, &[settings_key, "apiKey"], profile)?;
    }
    for model in &profile.models {
        write_model(&mut entry, profile, v2, model)?;
    }
    set(value, &[container, &id], entry)?;
    if operation == "default" {
        for key in ["disabled_providers"] {
            if let Some(providers) = value.get_mut(key).and_then(Value::as_array_mut) {
                providers.retain(|provider| provider != &id);
            }
        }
        if let Some(providers) = value.get_mut("enabled_providers").and_then(Value::as_array_mut) {
            if !providers.iter().any(|provider| provider == &id) {
                providers.push(json!(id));
            }
        }
        if let Some(provider) = value
            .get_mut(container)
            .and_then(|providers| providers.get_mut(&id))
        {
            if let Some(blacklist) = provider.get_mut("blacklist").and_then(Value::as_array_mut) {
                blacklist.retain(|id| !profile.models.iter().any(|model| id == &model.id));
            }
            if let Some(whitelist) = provider.get_mut("whitelist").and_then(Value::as_array_mut) {
                for model in &profile.models {
                    if !whitelist.iter().any(|id| id == &model.id) {
                        whitelist.push(json!(model.id));
                    }
                }
            }
        }
        set(value, &["model"], json!(format!("{id}/{}", profile.model)))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::core::agents::Model;

    fn v1_doc() -> Value {
        json!({
            "model": "local/auto",
            "provider": {
                "local": {
                    "name": "本地自定义服务商",
                    "npm": "@ai-sdk/openai-compatible",
                    "options": { "baseURL": "http://127.0.0.1:8788/v1", "apiKey": "sk-local" },
                    "models": { "auto": { "name": "Auto", "limit": { "context": 256000, "output": 32000 } } }
                }
            }
        })
    }

    fn v2_doc() -> Value {
        json!({
            "model": "local/auto",
            "providers": {
                "local": {
                    "name": "本地自定义服务商",
                    "package": "@opencode/ai/providers/openai-compatible",
                    "settings": { "baseURL": "http://127.0.0.1:8788/v1", "apiKey": "sk-local" },
                    "models": {
                        "auto": {
                            "name": "Auto",
                            "modelID": "auto",
                            "limit": { "context": 256000, "output": 32000 },
                            "capabilities": { "reasoning": { "supported": true, "effort": ["high"] } }
                        }
                    }
                }
            }
        })
    }

    /// v1 与 v2 的配置都能读出同一条 profile（端点 / 密钥 / 模型 / 容量）。
    #[test]
    fn reads_both_generations() {
        for (label, doc) in [("v1", v1_doc()), ("v2", v2_doc())] {
            let profiles = read(&doc).unwrap_or_else(|error| panic!("{label} 读取失败：{error}"));
            assert_eq!(profiles.len(), 1, "{label}");
            let profile = &profiles[0];
            assert_eq!(profile.id, "local", "{label}");
            assert_eq!(profile.name, "本地自定义服务商", "{label}");
            assert_eq!(profile.base_url, "http://127.0.0.1:8788/v1", "{label}");
            assert_eq!(profile.api_key, "sk-local", "{label}");
            assert_eq!(profile.protocol, "openai_chat", "{label}");
            assert!(profile.enabled, "{label} 当前 model 指向它 → 应启用");
            assert_eq!(profile.model, "auto", "{label}");
            let model = &profile.models[0];
            assert_eq!(model.id, "auto", "{label}");
            assert_eq!(model.context_window, Some(256_000), "{label}");
            assert_eq!(model.max_output_tokens, Some(32_000), "{label}");
        }
    }

    /// v2 的 `capabilities.*` 要映射到统一能力字段；v1 的顶层字段同理。
    #[test]
    fn maps_v2_capabilities() {
        let profiles = read(&v2_doc()).unwrap();
        let model = &profiles[0].models[0];
        assert_eq!(model.supports_reasoning, Some(true));
        assert_eq!(model.reasoning_levels, vec!["high".to_string()]);
    }

    /// provider / 模型的写入沿用配置原本那一代的字段名，不做跨代改写。
    #[test]
    fn writes_back_in_the_same_generation() {
        let mut profile = Profile::new("local", "本地自定义服务商", "openai_chat", "http://127.0.0.1:3065/v1");
        profile.id = "local".into();
        profile.auth_mode = "key".into();
        profile.api_key = "sk-gateway".into();
        profile.native.source_id = "local".into();
        profile.model = "auto".into();
        profile.models = vec![Model {
            id: "auto".into(),
            name: "Auto".into(),
            context_window: Some(128_000),
            max_output_tokens: Some(8_000),
            supports_tools: Some(true),
            supports_images: Some(true),
            supports_video: None,
            supports_reasoning: Some(true),
            reasoning_levels: vec!["high".into()],
            effort: "high".into(),
        }];

        let mut v2 = v2_doc();
        write(&mut v2, &profile, "save").unwrap();
        // v2 写 v2 字段：providers / settings / package / capabilities
        assert!(v2.get("providers").is_some(), "v2 应写进 providers");
        assert!(v2.get("provider").is_none(), "v2 不应新增 provider（单数）");
        let entry = &v2["providers"]["local"];
        assert_eq!(entry["settings"]["baseURL"], "http://127.0.0.1:3065/v1");
        assert_eq!(entry["settings"]["apiKey"], "sk-gateway");
        assert!(entry["package"].as_str().unwrap().contains("openai-compatible"));
        assert_eq!(entry["models"]["auto"]["limit"]["context"], 128_000);
        assert_eq!(entry["models"]["auto"]["capabilities"]["tools"], true);
        assert_eq!(entry["models"]["auto"]["capabilities"]["reasoning"]["supported"], true);

        let mut v1 = v1_doc();
        write(&mut v1, &profile, "save").unwrap();
        // v1 写 v1 字段：provider / options / npm / 顶层能力开关
        assert!(v1.get("provider").is_some(), "v1 应写进 provider");
        assert!(v1.get("providers").is_none(), "v1 不应新增 providers（复数）");
        let entry = &v1["provider"]["local"];
        assert_eq!(entry["options"]["baseURL"], "http://127.0.0.1:3065/v1");
        assert_eq!(entry["options"]["apiKey"], "sk-gateway");
        assert_eq!(entry["npm"], "@ai-sdk/openai-compatible");
        assert_eq!(entry["models"]["auto"]["tool_call"], true);
    }

    /// 空配置（既无 provider 也无 providers）按 v1 处理 —— 新用户第一次写入。
    #[test]
    fn empty_config_is_v1() {
        let mut doc = json!({});
        let mut profile = Profile::new("local", "本地", "openai_chat", "http://127.0.0.1:3065/v1");
        profile.native.source_id = "local".into();
        profile.auth_mode = "key".into();
        profile.api_key = "sk-gateway".into();
        write(&mut doc, &profile, "save").unwrap();
        assert!(doc.get("provider").is_some());
        assert!(doc.get("providers").is_none());
    }
}
