//! Error type shared by every TIDAL call.

use serde_json::Value;

/// An error surfaced to the browser as `{"code", "message"}` with `status`.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
#[error("{message}")]
pub struct ApiError {
    pub status: u16,
    /// Machine readable code, e.g. `login_required`.
    pub code: String,
    pub message: String,
}

pub type Result<T> = std::result::Result<T, ApiError>;

impl ApiError {
    pub fn new(status: u16, code: &str, message: impl Into<String>) -> Self {
        Self {
            status,
            code: code.to_string(),
            message: message.into(),
        }
    }

    pub fn bad_request(message: impl Into<String>) -> Self {
        Self::new(400, "bad_request", message)
    }

    pub fn not_found(message: impl Into<String>) -> Self {
        Self::new(404, "not_found", message)
    }

    pub fn conflict(message: impl Into<String>) -> Self {
        Self::new(409, "conflict", message)
    }

    pub fn login_required() -> Self {
        Self::new(401, "login_required", "需要登录 TIDAL 账号")
    }

    /// Streaming needs one of the native-client logins: the official
    /// developer login cannot request the `playback` scope.
    pub fn playback_login_required() -> Self {
        Self::new(
            401,
            "playback_login_required",
            "播放需要完成「兼容播放登录」（设备码登录）",
        )
    }

    pub fn not_configured(message: impl Into<String>) -> Self {
        Self::new(503, "not_configured", message)
    }

    /// TIDAL answered, but not with what was asked for.
    pub fn upstream(status: u16, message: impl Into<String>) -> Self {
        Self::new(status, "upstream_error", message)
    }

    /// The request could not reach TIDAL at all.
    pub fn unreachable(message: impl std::fmt::Display) -> Self {
        Self::new(
            502,
            "upstream_unreachable",
            format!("无法连接 TIDAL：{message}"),
        )
    }

    /// Build an error from a TIDAL error body. Shapes seen in the wild:
    /// `{"status":400,"subStatus":1002,"userMessage":"..."}` (v1),
    /// `{"errors":[{"code","detail"}]}` (OpenAPI v2) and
    /// `{"error","error_description"}` (OAuth).
    pub fn from_body(status: u16, body: &Value, fallback: &str) -> Self {
        let mut code = String::new();
        let mut message = String::new();
        if let Some(list) = body.get("errors").and_then(Value::as_array) {
            let parts: Vec<String> = list
                .iter()
                .filter_map(|e| {
                    let detail = e
                        .get("detail")
                        .or_else(|| e.get("title"))
                        .and_then(Value::as_str)?;
                    Some(match e.get("code").and_then(Value::as_str) {
                        Some(c) => format!("{c}: {detail}"),
                        None => detail.to_string(),
                    })
                })
                .collect();
            message = parts.join("；");
            code = list
                .first()
                .and_then(|e| e.get("code"))
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
        }
        for key in ["userMessage", "error_description", "detail", "error"] {
            if message.is_empty()
                && let Some(text) = body.get(key).and_then(Value::as_str)
                && !text.trim().is_empty()
                && text != "missing_scope"
            {
                message = text.to_string();
            }
        }
        for key in ["error", "subStatus"] {
            if code.is_empty()
                && let Some(value) = body.get(key)
                && !value.is_null()
            {
                code = match value {
                    Value::String(s) => s.clone(),
                    other => other.to_string(),
                };
            }
        }
        if message.is_empty() {
            message = fallback.to_string();
        }
        if message == "missing_scope" {
            message = fallback.to_string();
        }
        if message.starts_with("The token has expired") {
            return Self::new(401, "token_expired", "登录已过期，请重新登录");
        }
        Self::new(status, &code, message)
    }
}
