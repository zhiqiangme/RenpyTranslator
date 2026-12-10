use std::collections::HashSet;
use std::net::IpAddr;
use std::time::Duration;

use reqwest::header::{AUTHORIZATION, CONTENT_TYPE};
use reqwest::redirect::Policy;
use serde_json::{Map, Value, json};
use url::Url;

use crate::config::{manager_version, normalize_key, read_bool, read_string};
use crate::local_model::{LOCAL_MODEL_ID, gateway::MANAGED_CHAT_TIMEOUT_SECS};
use crate::catalog_http::read_bounded_utf8;
use crate::magpie;
use crate::secret;
use crate::{CoreError, CoreResult};

const MAX_MODELS_RESPONSE_BYTES: usize = 4 * 1024 * 1024;
const MAX_CHAT_RESPONSE_BYTES: usize = 4 * 1024 * 1024;
const THINKING_HOSTS: [&str; 2] = ["api.deepseek.com", "open.bigmodel.cn"];
const THINKING_HOST_SUFFIX: &str = ".volces.com";
const ANTHROPIC_HOST: &str = "api.anthropic.com";
const ANTHROPIC_VERSION: &str = "2023-06-01";
const API_ADDRESS_CHANGED: &str =
    "API 地址已变更，请填写新地址的 API Key，或勾选清除已保存的密钥。";

const CONTENT_MODERATION_MARKERS: [&str; 11] = [
    "content exists risk",
    "content_policy_violation",
    "content policy",
    "content_filter",
    "datainspectionfailed",
    "inappropriate content",
    "sensitive content",
    "敏感内容",
    "内容安全",
    "违规内容",
    "审核未通过",
];

pub fn is_loopback_url(uri: &Url) -> bool {
    match uri.host_str() {
        Some(host) => {
            if host.eq_ignore_ascii_case("localhost") {
                return true;
            }
            let stripped = host.trim_start_matches('[').trim_end_matches(']');
            stripped.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback())
        }
        None => false,
    }
}

pub fn validate_api_base_url(raw_base_url: &str) -> CoreResult<String> {
    let text = raw_base_url.trim();
    let uri = Url::parse(text).map_err(|_| {
        CoreError::user(
            "API 地址需使用 HTTPS；本机服务可使用 HTTP。地址不能包含账号、查询参数或片段。",
        )
    })?;
    let scheme_ok =
        uri.scheme() == "https" || (uri.scheme() == "http" && is_loopback_url(&uri));
    if !scheme_ok
        || uri.host_str().is_none()
        || !uri.username().is_empty()
        || uri.password().is_some()
        || uri.query().is_some()
        || uri.fragment().is_some()
    {
        return Err(CoreError::user(
            "API 地址需使用 HTTPS；本机服务可使用 HTTP。地址不能包含账号、查询参数或片段。",
        ));
    }
    Ok(text.trim_end_matches('/').to_string())
}

pub fn is_anthropic(host: &str) -> bool {
    host.eq_ignore_ascii_case(ANTHROPIC_HOST)
}

fn is_opencode_console(url: &Url) -> bool {
    url.host_str() == Some("opencode.ai")
        && matches!(
            url.path(),
            "/inference/openai/v1" | "/inference/openai/v1/models" | "/inference/openai/v1/chat/completions"
        )
}

pub fn endpoint(base_url: &str) -> CoreResult<String> {
    let url = base_url.trim().trim_end_matches('/');
    let parsed = Url::parse(url).map_err(|_| CoreError::user("API 地址无效。"))?;
    let host = parsed.host_str().unwrap_or("");
    let suffix = if is_anthropic(host) {
        "/messages"
    } else {
        "/chat/completions"
    };
    if url.ends_with(suffix) {
        Ok(url.to_string())
    } else {
        Ok(format!("{url}{suffix}"))
    }
}

pub fn models_endpoint(base_url: &str) -> CoreResult<String> {
    let mut url = validate_api_base_url(base_url)?;
    for suffix in ["/chat/completions", "/messages"] {
        if url.to_ascii_lowercase().ends_with(suffix) {
            let new_len = url.len() - suffix.len();
            url.truncate(new_len);
            break;
        }
    }
    if url.to_ascii_lowercase().ends_with("/models") {
        Ok(url)
    } else {
        Ok(format!("{url}/models"))
    }
}

/// 按服务商调整请求字段，规则与游戏模组 _live_translator_apply_provider_options 保持一致。
pub fn apply_provider_options(payload: &mut Map<String, Value>, host: &str, thinking_enabled: bool) {
    let lower = host.to_ascii_lowercase();
    if lower == "api.openai.com" {
        if let Some(max_tokens) = payload.remove("max_tokens") {
            payload.insert("max_completion_tokens".into(), max_tokens);
        }
        payload.remove("temperature");
        return;
    }
    if THINKING_HOSTS.contains(&lower.as_str())
        || lower.ends_with(THINKING_HOST_SUFFIX)
        || thinking_enabled
    {
        payload.insert(
            "thinking".into(),
            json!({ "type": if thinking_enabled { "enabled" } else { "disabled" } }),
        );
    }
}

/// 从服务商错误响应 JSON 中提取精简诊断并识别内容审查拦截；同步脱敏已发送的密钥。
pub fn extract_error_detail(raw_body: &str, api_key: &str) -> (String, bool) {
    if raw_body.trim().is_empty() {
        return (String::new(), false);
    }
    let Ok(Value::Object(obj)) = serde_json::from_str::<Value>(raw_body) else {
        return (String::new(), false);
    };

    let mut parts = Vec::<String>::new();
    let mut message = String::new();

    match obj.get("error") {
        Some(Value::Object(err_obj)) => {
            for key in ["code", "type", "message"] {
                if let Some(text) = err_obj.get(key).and_then(Value::as_str) {
                    let trimmed = text.trim();
                    if !trimmed.is_empty() {
                        parts.push(trimmed.to_string());
                        if key == "message" {
                            message = trimmed.to_string();
                        }
                    }
                }
            }
        }
        Some(Value::String(err_text)) => {
            let trimmed = err_text.trim();
            if !trimmed.is_empty() {
                message = trimmed.to_string();
                parts.push(trimmed.to_string());
            }
        }
        _ => {}
    }

    if message.is_empty() {
        for key in ["message", "detail"] {
            if let Some(text) = obj.get(key).and_then(Value::as_str) {
                let trimmed = text.trim();
                if !trimmed.is_empty() {
                    message = trimmed.to_string();
                    parts.push(trimmed.to_string());
                    break;
                }
            }
        }
    }

    let combined = parts.join(" ");
    let chosen = if message.is_empty() {
        combined.as_str()
    } else {
        message.as_str()
    };
    let mut detail = chosen.split_whitespace().collect::<Vec<_>>().join(" ");

    let trimmed_key = api_key.trim();
    if !trimmed_key.is_empty() && detail.contains(trimmed_key) {
        detail = detail.replace(trimmed_key, "***");
    }

    if detail.chars().count() > 200 {
        let truncated: String = detail.chars().take(200).collect();
        detail = format!("{}…", truncated.trim_end());
    }

    let lowered = combined.to_lowercase();
    let blocked = CONTENT_MODERATION_MARKERS
        .iter()
        .any(|marker| lowered.contains(marker));

    (detail, blocked)
}

pub fn parse_models_response(json_text: &str) -> CoreResult<Vec<String>> {
    parse_model_list(json_text, false)
}

fn parse_model_list(json_text: &str, opencode: bool) -> CoreResult<Vec<String>> {
    let root: Value = serde_json::from_str(json_text)
        .map_err(|_| CoreError::user("服务商返回的模型列表不是有效的 JSON。"))?;
    let entries = match &root {
        Value::Object(obj) => obj
            .get("data")
            .and_then(Value::as_array)
            .or_else(|| obj.get("models").and_then(Value::as_array)),
        Value::Array(arr) => Some(arr),
        _ => None,
    }
    .ok_or_else(|| CoreError::user("服务商返回的模型列表格式无法识别。"))?;

    let mut seen = HashSet::<String>::new();
    let mut ids = Vec::<String>::new();
    for item in entries {
        if opencode {
            // OpenCode 的免费聊天档限定在官方客户端使用，目录里仍会列出这些模型。
            let text_cost = &item["cost"]["text"];
            let free = text_cost["input"]["price"].as_f64() == Some(0.0)
                && text_cost["output"]["price"].as_f64() == Some(0.0);
            if free || item.get("type").and_then(Value::as_str) != Some("chat") {
                continue;
            }
        }
        let id = match item {
            Value::String(s) => s.trim().to_string(),
            Value::Object(obj) => obj
                .get("id")
                .and_then(Value::as_str)
                .or_else(|| obj.get("name").and_then(Value::as_str))
                .map(|s| s.trim().to_string())
                .unwrap_or_default(),
            _ => String::new(),
        };
        if !id.is_empty() && seen.insert(id.clone()) {
            ids.push(id);
        }
    }
    if ids.is_empty() {
        return Err(CoreError::user("服务商返回成功，但未找到可用模型。"));
    }
    ids.sort_by_key(|s| s.to_ascii_lowercase());
    Ok(ids)
}

fn same_api_address(saved: &str, requested: &str) -> bool {
    // URL 解析会规范化主机名和默认端口，同时保留路径的大小写。
    let saved = Url::parse(saved.trim().trim_end_matches('/'));
    let requested = Url::parse(requested.trim().trim_end_matches('/'));
    matches!((saved, requested), (Ok(left), Ok(right)) if left == right)
}

#[derive(Debug, Clone, serde::Deserialize)]
pub struct ApiKeyDraft {
    pub address: String,
    pub value: String,
}

impl ApiKeyDraft {
    /// 输入时即绑定地址，避免过期表单将新密钥提交给另一个端点。
    pub fn for_address(&self, requested: &str) -> CoreResult<&str> {
        if !self.value.trim().is_empty() && !same_api_address(&self.address, requested) {
            return Err(CoreError::user(API_ADDRESS_CHANGED));
        }
        Ok(&self.value)
    }
}

/// 同时更新地址和密钥，避免把已保存的密钥带到其他 API 端点。
pub fn set_api_credentials(
    config: &mut Map<String, Value>,
    address: &str,
    entered_key: &str,
    clear_key: bool,
) -> CoreResult<()> {
    let address = validate_api_base_url(address)?;
    if !clear_key && entered_key.trim().is_empty() {
        let encrypted = read_string(config, "api_key_encrypted")?;
        let legacy = read_string(config, "api_key")?;
        let has_saved_key = (!encrypted.is_empty() && !encrypted.contains("请勿"))
            || (!legacy.is_empty() && !legacy.contains('填'));
        if has_saved_key && !same_api_address(&read_string(config, "base_url")?, &address) {
            return Err(CoreError::user(API_ADDRESS_CHANGED));
        }
    }
    normalize_key(config, entered_key, clear_key)?;
    config.insert("base_url".into(), Value::String(address));
    Ok(())
}

/// 仅当新地址与已保存配置一致时才复用加密密钥，防止把旧服务商密钥误发给新填写的地址。
pub fn resolve_api_key_for_url(
    saved_config: &Map<String, Value>,
    normalized_base_url: &str,
    entered_key: &str,
    clear_key: bool,
) -> CoreResult<String> {
    if clear_key {
        return Ok(String::new());
    }
    let entered = entered_key.trim();
    if !entered.is_empty() {
        return Ok(entered.to_string());
    }
    let encrypted = read_string(saved_config, "api_key_encrypted")?;
    if encrypted.is_empty() || encrypted.contains("请勿") {
        return Ok(String::new());
    }
    if same_api_address(&read_string(saved_config, "base_url")?, normalized_base_url) {
        return secret::unprotect(&encrypted);
    }
    if Url::parse(normalized_base_url)
        .ok()
        .is_some_and(|u| is_loopback_url(&u) || is_opencode_console(&u))
    {
        return Ok(String::new());
    }
    Err(CoreError::user(API_ADDRESS_CHANGED))
}

pub async fn fetch_models(
    base_url: &str,
    api_key: &str,
    timeout_seconds: u64,
) -> CoreResult<Vec<String>> {
    let url = models_endpoint(base_url)?;
    let parsed = Url::parse(&url).map_err(|_| CoreError::user("API 地址无效。"))?;
    let host = parsed.host_str().unwrap_or("");
    let anthropic = is_anthropic(host);
    let opencode = is_opencode_console(&parsed);
    // OpenCode 公开目录允许免密钥读取，并混有 Embedding、图像及决策模型。
    if api_key.trim().is_empty() && !is_loopback_url(&parsed) && !opencode {
        return Err(CoreError::user("请先填写或保存 API Key，再获取可用模型。"));
    }

    let mut client_builder = reqwest::Client::builder()
        .redirect(Policy::none())
        .timeout(Duration::from_secs(timeout_seconds.clamp(5, 60)))
        .user_agent(format!("RenpyTranslator/{}", manager_version()));
    if is_loopback_url(&parsed) {
        // 本机回环请求绕过系统代理，避免 Clash/v2rayN 等全局代理拦截 127.0.0.1。
        client_builder = client_builder.no_proxy();
    }
    let client = client_builder.build()?;

    let mut req = client.get(&url);
    if anthropic {
        req = req
            .header("x-api-key", api_key.trim())
            .header("anthropic-version", ANTHROPIC_VERSION);
    } else if !api_key.trim().is_empty() {
        req = req.header(AUTHORIZATION, format!("Bearer {}", api_key.trim()));
    }

    let resp = req.send().await?;
    let status = resp.status();
    let code = status.as_u16();
    if !status.is_success() {
        return Err(match code {
            401 | 403 => CoreError::user(format!(
                "获取模型列表失败（HTTP {code}）：鉴权失败或无权查看模型列表，请检查 API Key。"
            )),
            404 => CoreError::user(
                "该服务商未提供 /models 接口（HTTP 404），请直接手动填写模型名称。",
            ),
            429 => CoreError::user("请求过于频繁或配额受限（HTTP 429），请稍后再试。"),
            300..=399 => CoreError::user(format!(
                "接口返回重定向（HTTP {code}），为保护密钥已中止，请核对 API 地址。"
            )),
            _ => CoreError::user(format!("获取模型列表失败，服务商返回 HTTP {code}。")),
        });
    }

    let text = read_bounded_utf8(
        resp,
        MAX_MODELS_RESPONSE_BYTES,
        "服务商返回的模型列表体积过大，无法解析。",
    )
    .await?;
    parse_model_list(&text, opencode)
}

/// Claude 请求体，规则与游戏模组 _live_translator_anthropic_payload 保持一致。
pub fn anthropic_payload(config: &Map<String, Value>, user_content: &str) -> CoreResult<Map<String, Value>> {
    let mut payload = Map::new();
    payload.insert("model".into(), Value::String(read_string(config, "model")?));
    if let Some(max_tokens) = config.get("max_output_tokens") {
        payload.insert("max_tokens".into(), max_tokens.clone());
    }
    payload.insert(
        "system".into(),
        Value::String(read_string(config, "system_prompt")?),
    );
    payload.insert(
        "messages".into(),
        json!([{ "role": "user", "content": user_content }]),
    );

    let mut output_config = Map::new();
    if !read_bool(config, "thinking_enabled")? {
        output_config.insert("effort".into(), Value::String("low".into()));
    }
    if read_bool(config, "json_response_format")? {
        output_config.insert(
            "format".into(),
            json!({
                "type": "json_schema",
                "schema": {
                    "type": "object",
                    "properties": {
                        "translations": {
                            "type": "array",
                            "items": { "type": "string" }
                        }
                    },
                    "required": ["translations"],
                    "additionalProperties": false
                }
            }),
        );
    }
    if !output_config.is_empty() {
        payload.insert("output_config".into(), Value::Object(output_config));
    }
    Ok(payload)
}

/// 取出 Claude 回复正文：忽略 thinking 块只拼接 text 块；被拒绝时给出明确中文提示。
pub fn anthropic_text(response: &Value) -> CoreResult<String> {
    if response.get("stop_reason").and_then(Value::as_str) == Some("refusal") {
        return Err(CoreError::user("连接成功，但 Claude 拒绝了这次测试翻译。"));
    }
    let mut out = String::new();
    if let Some(blocks) = response.get("content").and_then(Value::as_array) {
        for block in blocks {
            if block.get("type").and_then(Value::as_str) == Some("text")
                && let Some(text) = block.get("text").and_then(Value::as_str)
            {
                out.push_str(text);
            }
        }
    }
    Ok(out)
}

/// 取出 OpenAI 兼容接口回复正文，优先识别内容审查与模型拒答。
pub fn openai_text(response: &Value) -> CoreResult<String> {
    let choice = response
        .get("choices")
        .and_then(Value::as_array)
        .and_then(|arr| arr.first())
        .and_then(Value::as_object)
        .ok_or_else(|| CoreError::Other("missing choices".into()))?;

    if choice.get("finish_reason").and_then(Value::as_str) == Some("content_filter") {
        return Err(CoreError::user(
            "连接成功，但服务商因内容审查拦截了这次测试翻译。",
        ));
    }
    let message = choice
        .get("message")
        .and_then(Value::as_object)
        .ok_or_else(|| CoreError::Other("missing message".into()))?;

    if let Some(refusal) = message.get("refusal").and_then(Value::as_str)
        && !refusal.trim().is_empty()
    {
        return Err(CoreError::user("连接成功，但模型拒绝了这次测试翻译。"));
    }

    let content = message
        .get("content")
        .ok_or_else(|| CoreError::Other("missing content".into()))?;

    let text = match content {
        Value::String(s) => s.clone(),
        Value::Array(blocks) => blocks
            .iter()
            .filter_map(|b| b.get("text").and_then(Value::as_str))
            .collect::<String>(),
        _ => return Err(CoreError::Other("invalid content".into())),
    };

    if text.trim().is_empty() {
        return Err(CoreError::Other("empty content".into()));
    }
    Ok(text)
}

fn chat_timeout_seconds(config: &Map<String, Value>, loopback: bool) -> u64 {
    let configured = config
        .get("request_timeout_seconds")
        .and_then(Value::as_u64)
        .unwrap_or(60);
    if loopback && config.get("model").and_then(Value::as_str) == Some(LOCAL_MODEL_ID) {
        // 与桌面设置允许的最大秒数一致，并保留用户为慢速机器设置的更长等待时间。
        configured.clamp(MANAGED_CHAT_TIMEOUT_SECS, 100_000)
    } else {
        configured.clamp(1, 300)
    }
}

/// 向已配置的翻译接口批量发送文本数组，返回与输入等长的译文数组。
/// 同时兼容 Anthropic `/messages`、OpenAI 兼容 `/chat/completions` 以及本机回环免密钥网关。
pub async fn translate_texts_batch(
    config: &Map<String, Value>,
    texts: &[String],
) -> CoreResult<Vec<String>> {
    if texts.is_empty() {
        return Ok(Vec::new());
    }
    let validated_base = validate_api_base_url(&read_string(config, "base_url")?)?;
    let url = endpoint(&validated_base)?;
    let parsed = Url::parse(&url).map_err(|_| CoreError::user("API 地址无效。"))?;
    let host = parsed.host_str().unwrap_or("");
    let anthropic = is_anthropic(host);
    let loopback = is_loopback_url(&parsed);
    let model = read_string(config, "model")?;
    if model.trim().is_empty() {
        return Err(CoreError::user("请先选择或填写翻译模型。"));
    }
    let uses_magpie = config.get("use_magpie").and_then(Value::as_bool) == Some(true);
    if uses_magpie {
        magpie::validate_base_url(&validated_base)?;
    }

    let secret_b64 = read_string(config, "api_key_encrypted")?;
    let api_key = if secret_b64.is_empty() {
        if !loopback {
            return Err(CoreError::user("请填写 API Key。"));
        }
        if uses_magpie {
            magpie::CLIENT_KEY.to_owned()
        } else {
            String::new()
        }
    } else {
        secret::unprotect(&secret_b64)?
    };

    let timeout = chat_timeout_seconds(config, loopback);

    let mut client_builder = reqwest::Client::builder()
        .redirect(Policy::none())
        .timeout(Duration::from_secs(timeout))
        .user_agent(format!("RenpyTranslator/{}", manager_version()));
    if loopback {
        // 本机回环请求绕过系统代理，避免系统代理接管 127.0.0.1 导致超时或 502。
        client_builder = client_builder.no_proxy();
    }
    let client = client_builder.build()?;

    let user_content = serde_json::to_string(&json!({ "texts": texts }))
        .map_err(|e| CoreError::Other(e.to_string()))?;
    let mut req = client
        .post(&url)
        .header(CONTENT_TYPE, "application/json");

    let payload = if anthropic {
        req = req
            .header("x-api-key", &api_key)
            .header("anthropic-version", ANTHROPIC_VERSION);
        anthropic_payload(config, &user_content)?
    } else {
        if !api_key.trim().is_empty() {
            req = req.header(AUTHORIZATION, format!("Bearer {api_key}"));
        }
        let mut p = Map::new();
        p.insert("model".into(), Value::String(model));
        p.insert(
            "messages".into(),
            json!([
                { "role": "system", "content": read_string(config, "system_prompt")? },
                { "role": "user", "content": user_content }
            ]),
        );
        if let Some(temp) = config.get("temperature") {
            p.insert("temperature".into(), temp.clone());
        }
        if let Some(max_t) = config.get("max_output_tokens") {
            p.insert("max_tokens".into(), max_t.clone());
        }
        if read_bool(config, "json_response_format")? {
            p.insert("response_format".into(), json!({ "type": "json_object" }));
        }
        apply_provider_options(&mut p, host, read_bool(config, "thinking_enabled")?);
        p
    };

    let resp = req.json(&Value::Object(payload)).send().await?;
    let status = resp.status();
    let body_result = read_bounded_utf8(
        resp,
        MAX_CHAT_RESPONSE_BYTES,
        "接口返回响应体积过大，无法解析。",
    )
    .await;
    if !status.is_success() {
        let code = status.as_u16();
        let (detail, blocked) = extract_error_detail(&body_result.unwrap_or_default(), &api_key);
        let detail_suffix = if detail.is_empty() {
            String::new()
        } else {
            format!("（服务商返回：{detail}）")
        };
        let message = if matches!(code, 400 | 422) && blocked {
            format!("API 返回 HTTP {code}，触发服务商内容审查{detail_suffix}。")
        } else {
            format!(
                "API 返回 HTTP {code}{detail_suffix}。400：参数或内容被拒；401/403：鉴权或权限；404：地址或模型；429：配额或限流。请核对服务商控制台。"
            )
        };
        return Err(CoreError::TranslationHttp { status, message });
    }

    let raw_body = body_result.map_err(|err| match err {
        CoreError::User(msg) => CoreError::TranslationResponse(msg),
        other => other,
    })?;
    let format_err = || {
        CoreError::TranslationResponse(
            "连接成功，但响应不是模组要求的 translations JSON 数组。".into(),
        )
    };
    let body: Value = serde_json::from_str(&raw_body).map_err(|_| format_err())?;

    let content = match if anthropic {
        anthropic_text(&body)
    } else {
        openai_text(&body)
    } {
        Ok(text) => text,
        Err(CoreError::User(msg)) => return Err(CoreError::TranslationResponse(msg)),
        Err(_) => return Err(format_err()),
    };

    let stripped = strip_think_blocks(&content);
    let start = stripped.find('{').ok_or_else(format_err)?;
    let end = stripped.rfind('}').ok_or_else(format_err)?;
    if end < start {
        return Err(format_err());
    }
    let parsed_inner: Value =
        serde_json::from_str(&stripped[start..=end]).map_err(|_| format_err())?;
    let translations = parsed_inner
        .get("translations")
        .and_then(Value::as_array)
        .ok_or_else(format_err)?;
    if translations.len() != texts.len() {
        return Err(format_err());
    }

    let mut out = Vec::with_capacity(texts.len());
    for item in translations {
        let s = item
            .as_str()
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .ok_or_else(format_err)?;
        out.push(s.to_string());
    }
    Ok(out)
}

pub fn is_fatal_batch_error(err: &CoreError) -> bool {
    match err {
        CoreError::TranslationResponse(_) => false,
        // 400/422 也可能只拒绝批次中的个别文本，允许逐条重试。
        CoreError::TranslationHttp { status, .. } => !matches!(status.as_u16(), 400 | 422),
        _ => true,
    }
}

/// 剥离推理模型可能附带的 `<think>...</think>` 思考段，防止其中的 `{}` 干扰 JSON 提取。
fn strip_think_blocks(raw: &str) -> String {
    let mut out = raw.to_string();
    loop {
        let lower = out.to_ascii_lowercase();
        let Some(start) = lower.find("<think>") else {
            break;
        };
        if let Some(rel_end) = lower[start + 7..].find("</think>") {
            let end = start + 7 + rel_end + 8;
            out.replace_range(start..end, "");
        } else {
            out.truncate(start);
            break;
        }
    }
    out
}

/// 发送一条 Hello 翻译测试请求，验证服务商连接、鉴权与模组要求的 JSON 响应格式，并返回测试译文。
pub async fn test_connection(config: &Map<String, Value>) -> CoreResult<String> {
    let mut results = translate_texts_batch(config, &[String::from("Hello")]).await?;
    results
        .pop()
        .ok_or_else(|| CoreError::user("连接成功，但响应不是模组要求的 translations JSON 数组。"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opencode_models_exclude_free_and_non_chat_entries() {
        let models = r#"{"data":[
            {"id":"chat","type":"chat","cost":{"text":{"input":{"price":0.1},"output":{"price":0.2}}}},
            {"id":"free","type":"chat","cost":{"text":{"input":{"price":0},"output":{"price":0}}}},
            {"id":"embed","type":"embedding"}
        ]}"#;
        assert_eq!(parse_model_list(models, true).unwrap(), ["chat"]);
        assert_eq!(parse_models_response(models).unwrap(), ["chat", "embed", "free"]);
    }

    #[test]
    fn only_managed_loopback_chats_receive_a_cold_start_budget() {
        let mut config = Map::new();
        config.insert("request_timeout_seconds".into(), json!(15));
        config.insert("model".into(), json!(LOCAL_MODEL_ID));
        assert_eq!(chat_timeout_seconds(&config, true), 630);
        assert_eq!(chat_timeout_seconds(&config, false), 15);
        config.insert("model".into(), json!("other-local-model"));
        assert_eq!(chat_timeout_seconds(&config, true), 15);
        config.insert("model".into(), json!(LOCAL_MODEL_ID));
        config.insert("request_timeout_seconds".into(), json!(900));
        assert_eq!(chat_timeout_seconds(&config, true), 900);
    }
}
