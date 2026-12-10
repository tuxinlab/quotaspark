//! 激活引擎：直接向供应商 API 发送最小请求（max_tokens=1 的 "hi"）。
//! 注意：只有上一窗口已过期时，请求才会点燃新的五小时窗口；窗口内的请求
//! 只会被算进旧窗口（HTTP 200 但不点亮新窗口），定时触发据此推迟发送
//! （scheduler::scheduled_delay_ms）。额度查询在 quota.rs。

use crate::net_err;
use crate::store::ProviderConfig;
use std::sync::OnceLock;
use std::time::Duration;

/// 激活点燃的滚动窗口时长：5 小时（毫秒）。调度推迟与激活后的窗口确认均以此为基准。
pub(crate) const WINDOW_MS: i64 = 5 * 3600 * 1000;

pub(crate) fn client() -> &'static reqwest::Client {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .timeout(Duration::from_secs(60))
            .build()
            .expect("failed to build http client")
    })
}

pub(crate) fn truncate(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        s.chars().take(n).collect::<String>() + "…"
    }
}

fn trim_url(u: &str) -> String {
    u.trim().trim_end_matches('/').to_string()
}

/// Anthropic 兼容端点：base_url + /v1/messages。
/// 兼容三种写法：.../anthropic、.../v1、.../v1/messages（含尾部斜杠）。
pub fn messages_url(base_url: &str) -> String {
    let b = trim_url(base_url);
    if b.ends_with("/messages") {
        b
    } else if b.ends_with("/v1") {
        format!("{b}/messages")
    } else {
        format!("{b}/v1/messages")
    }
}

/// OpenAI 兼容端点：base_url + /v1/chat/completions。
pub fn chat_url(base_url: &str) -> String {
    let b = trim_url(base_url);
    if b.ends_with("/chat/completions") {
        b
    } else if b.ends_with("/v1") {
        format!("{b}/chat/completions")
    } else {
        format!("{b}/v1/chat/completions")
    }
}

/// 剥掉 cc-switch 的 1M 上下文标记后缀（"glm-5.3-flash[1M]" → "glm-5.3-flash"）。
/// 该标记只用于声明 1M 上下文档位，不是真实模型名，发给上游会报"模型不存在"。
fn strip_context_marker(model: &str) -> String {
    let m = model.trim();
    match m.get(m.len().saturating_sub(4)..) {
        Some(tail) if tail.eq_ignore_ascii_case("[1m]") => m[..m.len() - 4].trim().to_string(),
        _ => m.to_string(),
    }
}

/// 上游是否为 OpenCode 网关（opencode.ai 及其子域名）。
///
/// 该网关（https://opencode.ai/v2/docs/console/go/#where-can-i-use-it）要求常规
/// 请求携带**稳定的 `x-opencode-session` 会话头**（用于路由与提示缓存，缺失直接
/// 400 MissingSessionID），且客户端应自报 User-Agent 而非通用 SDK 名。
fn is_opencode_upstream(base_url: &str) -> bool {
    let host = crate::quota::url_host(base_url);
    host == "opencode.ai" || host.ends_with(".opencode.ai")
}

/// OpenCode 网关的会话 ID：按 provider 稳定派生（激活请求 = 每个供应商一个固定
/// 会话，网关据此做上游路由与提示缓存，跨天激活保持同一会话命中缓存）。
fn opencode_session_id(seed: &str) -> String {
    use sha2::{Digest, Sha256};
    let hex = format!("{:x}", Sha256::digest(seed.as_bytes()));
    format!("qs-{}", &hex[..32])
}

/// 激活失败：附带三分结论，决定能否安全重试（借鉴 cc-switch PR #8420 的纪律）。
///
/// 超时或连接中断时请求可能已被上游受理并记账，此时重试会造成重复消耗，
/// 所以这类归为 [`AttemptOutcome::Unknown`]，调用方不得自动重试。
#[derive(Debug, Clone)]
pub struct ActivateError {
    pub detail: String,
    pub outcome: crate::activation::AttemptOutcome,
}

impl ActivateError {
    /// 本地即可判定的失败（缺 Key / 缺模型），肯定没发出去，可重试
    fn local(detail: impl Into<String>) -> Self {
        Self {
            detail: detail.into(),
            outcome: crate::activation::AttemptOutcome::Failed,
        }
    }
}

impl std::fmt::Display for ActivateError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.detail)
    }
}

/// 发送一次最小激活请求。HTTP 2xx 即视为上游已受理（是否真的点亮窗口，
/// 由 [`crate::activation::check_lit`] 事后重查额度确认）。
pub async fn activate(p: &ProviderConfig) -> Result<String, ActivateError> {
    if p.api_key.trim().is_empty() {
        return Err(ActivateError::local("未配置 API Key"));
    }
    let model = strip_context_marker(&p.model);
    if model.is_empty() {
        return Err(ActivateError::local("未配置模型名"));
    }
    let (url, body) = match p.format.as_str() {
        "openai" => (
            chat_url(&p.base_url),
            serde_json::json!({
                "model": model,
                "max_tokens": 1,
                "stream": false,
                "messages": [{"role": "user", "content": "hi"}]
            }),
        ),
        _ => (
            messages_url(&p.base_url),
            serde_json::json!({
                "model": model,
                "max_tokens": 1,
                "messages": [{"role": "user", "content": "hi"}]
            }),
        ),
    };

    let mut req = client().post(&url).json(&body);
    req = match p.format.as_str() {
        "openai" => req.bearer_auth(&p.api_key),
        // 同时携带 Bearer 与 x-api-key，兼容 AUTH_TOKEN 与 API_KEY 两种供应商
        _ => req
            .bearer_auth(&p.api_key)
            .header("x-api-key", &p.api_key)
            .header("anthropic-version", "2023-06-01"),
    };
    if is_opencode_upstream(&p.base_url) {
        // 会话种子：provider id 稳定；同步导入/重建后 id 不变，跨升级保持同一会话
        let seed = if p.id.trim().is_empty() {
            format!("{}|{}", p.base_url, model)
        } else {
            p.id.clone()
        };
        req = req
            .header("x-opencode-session", opencode_session_id(&seed))
            .header(
                "User-Agent",
                format!("quotaspark/{}", env!("CARGO_PKG_VERSION")),
            );
    }

    let started = std::time::Instant::now();
    let resp = match req.send().await {
        Ok(r) => r,
        Err(e) => {
            // 三分法：连接没建立（DNS/被拦/拒连）肯定没记账，可重试；
            // 超时与连接中断可能已受理，归为 Unknown，不自动重试
            let outcome = crate::activation::classify_network_failure(&net_err::classify(&e));
            return Err(ActivateError {
                detail: net_err::describe(e),
                outcome,
            });
        }
    };
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    let ms = started.elapsed().as_millis();

    if status.is_success() {
        Ok(format!("HTTP {status}，耗时 {ms}ms，窗口已激活"))
    } else {
        let outcome = crate::activation::classify_http_status(status.as_u16());
        Err(ActivateError {
            detail: format!("HTTP {status}，耗时 {ms}ms，响应：{}", truncate(&text, 300)),
            outcome,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_strip_context_marker() {
        assert_eq!(strip_context_marker("glm-5.3-flash[1M]"), "glm-5.3-flash");
        assert_eq!(strip_context_marker("glm-5.3-flash[1m]"), "glm-5.3-flash");
        assert_eq!(strip_context_marker("glm-5.3-flash"), "glm-5.3-flash");
        assert_eq!(
            strip_context_marker("  glm-5.3-flash [1M] "),
            "glm-5.3-flash"
        );
        assert_eq!(strip_context_marker("[1m]"), "");
        // 多字节字符结尾不能 panic
        assert_eq!(strip_context_marker("模型名上下"), "模型名上下");
    }

    #[test]
    fn test_is_opencode_upstream() {
        // 官方两个入口（旧 /zen/go 与现行文档地址 /inference/go）
        assert!(is_opencode_upstream("https://opencode.ai/zen/go"));
        assert!(is_opencode_upstream(
            "https://opencode.ai/inference/go/anthropic"
        ));
        assert!(is_opencode_upstream("HTTPS://OpenCode.AI/zen/go/v1"));
        // 子域名算；中转站路径里带官方域名、仿冒域名不算
        assert!(is_opencode_upstream("https://api.opencode.ai/v1"));
        assert!(!is_opencode_upstream(
            "https://relay.example.com/opencode.ai/zen/go"
        ));
        assert!(!is_opencode_upstream("https://opencode.ai.example.com/v1"));
        assert!(!is_opencode_upstream("https://open.opencodeai.com/v1"));
        // 本机 Ollama 等其他供应商不受影响
        assert!(!is_opencode_upstream("https://api.deepseek.com/anthropic"));
    }

    #[test]
    fn test_opencode_session_id() {
        // 稳定：同一 seed 派生同一会话 ID（跨天激活保持同一会话）
        assert_eq!(opencode_session_id("p_123"), opencode_session_id("p_123"));
        // 不同供应商不同会话；格式为 qs- + 32 位十六进制
        assert_ne!(opencode_session_id("p_123"), opencode_session_id("p_456"));
        for seed in ["p_123", "", "中文供应商"] {
            let id = opencode_session_id(seed);
            assert!(id.starts_with("qs-"), "{id}");
            assert_eq!(id.len(), 35, "{id}");
            assert!(id[3..].chars().all(|c| c.is_ascii_hexdigit()), "{id}");
        }
    }

    #[test]
    fn test_messages_url() {
        assert_eq!(
            messages_url("https://open.bigmodel.cn/api/anthropic"),
            "https://open.bigmodel.cn/api/anthropic/v1/messages"
        );
        assert_eq!(
            messages_url("https://api.kimi.com/coding/"),
            "https://api.kimi.com/coding/v1/messages"
        );
        assert_eq!(
            messages_url("https://x.example.com/v1/"),
            "https://x.example.com/v1/messages"
        );
        assert_eq!(
            messages_url("https://x.example.com/anthropic/v1/messages"),
            "https://x.example.com/anthropic/v1/messages"
        );
    }

    #[test]
    fn test_chat_url() {
        assert_eq!(
            chat_url("https://api.deepseek.com/anthropic"),
            "https://api.deepseek.com/anthropic/v1/chat/completions"
        );
        assert_eq!(
            chat_url("https://api.deepseek.com/v1/"),
            "https://api.deepseek.com/v1/chat/completions"
        );
        assert_eq!(
            chat_url("https://api.deepseek.com/v1/chat/completions"),
            "https://api.deepseek.com/v1/chat/completions"
        );
    }
}
