//! OAuth flows against TIDAL's authorization servers: the token endpoint,
//! the device-code login and the PKCE authorize URLs.

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use rand::RngCore;
use serde::Deserialize;
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::error::{ApiError, Result};

pub const TOKEN_URL: &str = "https://auth.tidal.com/v1/oauth2/token";
pub const DEVICE_AUTHORIZATION_URL: &str = "https://auth.tidal.com/v1/oauth2/device_authorization";
pub const AUTHORIZE_URL: &str = "https://login.tidal.com/authorize";
pub const LOGIN_ME_URL: &str = "https://login.tidal.com/oauth2/me";
/// Redirect URI of the Android client that the Hi-Res login impersonates.
pub const LEGACY_PKCE_REDIRECT_URI: &str = "https://tidal.com/android/login/auth";
pub const DEVICE_CODE_GRANT: &str = "urn:ietf:params:oauth:grant-type:device_code";

/// Answer of the token endpoint. Which fields are present depends on the
/// grant: `refresh_token` only comes back on a login or when TIDAL rotates it.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct TokenResponse {
    #[serde(default, rename = "access_token")]
    pub access_token: String,
    #[serde(default, rename = "refresh_token")]
    pub refresh_token: Option<String>,
    #[serde(default, rename = "expires_in")]
    pub expires_in: Option<i64>,
    #[serde(default)]
    pub scope: Option<String>,
    #[serde(default, rename = "user_id")]
    pub user_id: Option<i64>,
    /// Account details, on a login with one of the native clients.
    #[serde(default)]
    pub user: Option<Value>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct DeviceAuthorization {
    #[serde(default, rename = "deviceCode")]
    pub device_code: String,
    #[serde(default, rename = "userCode")]
    pub user_code: String,
    #[serde(default, rename = "verificationUri")]
    pub verification_uri: String,
    #[serde(default, rename = "verificationUriComplete")]
    pub verification_uri_complete: Option<String>,
    #[serde(default, rename = "expiresIn")]
    pub expires_in: Option<i64>,
    #[serde(default, rename = "interval")]
    pub interval: Option<i64>,
}

/// Outcome of one poll of the device-code flow.
#[derive(Debug)]
pub enum DevicePoll {
    Pending,
    SlowDown,
    Expired,
    Denied(String),
    Done(TokenResponse),
}

/// Random URL-safe string; used for states, verifiers and pending-login ids.
pub fn random_token(bytes: usize) -> String {
    let mut buffer = vec![0u8; bytes];
    rand::thread_rng().fill_bytes(&mut buffer);
    URL_SAFE_NO_PAD.encode(buffer)
}

/// PKCE code challenge (S256) of a verifier.
pub fn pkce_challenge(verifier: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
}

/// A random hexadecimal id, like the Android client's `client_unique_key`.
pub fn random_hex(bytes: usize) -> String {
    let mut buffer = vec![0u8; bytes];
    rand::thread_rng().fill_bytes(&mut buffer);
    buffer.iter().map(|b| format!("{b:02x}")).collect()
}

/// Add `https://` to a URL that TIDAL returned without a scheme.
pub fn with_scheme(url: &str) -> String {
    let url = url.trim();
    if url.starts_with("http://") || url.starts_with("https://") {
        url.to_string()
    } else {
        format!("https://{url}")
    }
}

/// Build an authorize URL.
pub fn authorize_url(params: &[(&str, &str)]) -> String {
    match url::Url::parse_with_params(AUTHORIZE_URL, params) {
        // Spaces in the scope list must stay `%20`.
        Ok(url) => url.to_string().replace('+', "%20"),
        Err(_) => AUTHORIZE_URL.to_string(),
    }
}

async fn post_form(
    http: &reqwest::Client,
    url: &str,
    params: &[(&str, &str)],
) -> Result<(u16, Value)> {
    let response = http
        .post(url)
        .header(reqwest::header::ACCEPT, "application/json")
        .form(params)
        .send()
        .await
        .map_err(ApiError::unreachable)?;
    let status = response.status().as_u16();
    let text = response.text().await.map_err(ApiError::unreachable)?;
    let body = serde_json::from_str(&text).unwrap_or(Value::Null);
    Ok((status, body))
}

/// Turn a token endpoint error into an [`ApiError`]. `invalid_grant` and
/// friends mean the login is gone for good; everything else is transient.
pub fn token_error(status: u16, body: &Value) -> ApiError {
    let error = body
        .get("error")
        .and_then(Value::as_str)
        .unwrap_or_default();
    match error {
        "invalid_client" | "unauthorized_client" => {
            ApiError::not_configured("TIDAL 拒绝了客户端凭据，请检查服务端配置")
        }
        "invalid_grant" | "expired_token" | "invalid_token" => {
            ApiError::new(401, "session_expired", "TIDAL 登录已失效，请重新登录")
        }
        _ => {
            let detail = body
                .get("error_description")
                .or_else(|| body.get("userMessage"))
                .and_then(Value::as_str)
                .filter(|text| !text.trim().is_empty())
                .unwrap_or("TIDAL 授权服务返回了错误");
            ApiError::new(
                if status >= 500 { 502 } else { status },
                "auth_failed",
                format!("{detail}（HTTP {status}）"),
            )
        }
    }
}

/// Call the token endpoint with a client's credentials in the form body.
/// Native clients are "confidential" (secret required); a developer app may
/// be public, in which case `client_secret` is left out.
pub async fn token_request<'a>(
    http: &reqwest::Client,
    client_id: &'a str,
    client_secret: &'a str,
    params: &[(&'a str, &'a str)],
) -> Result<TokenResponse> {
    let mut form: Vec<(&str, &str)> = vec![("client_id", client_id)];
    if !client_secret.is_empty() {
        form.push(("client_secret", client_secret));
    }
    form.extend_from_slice(params);
    let (status, body) = post_form(http, TOKEN_URL, &form).await?;
    if !(200..300).contains(&status) {
        return Err(token_error(status, &body));
    }
    serde_json::from_value(body).map_err(|_| ApiError::upstream(502, "TIDAL 令牌响应无法解析"))
}

/// Start a device-code login.
pub async fn device_authorization(
    http: &reqwest::Client,
    client_id: &str,
    scope: &str,
) -> Result<DeviceAuthorization> {
    let (status, body) = post_form(
        http,
        DEVICE_AUTHORIZATION_URL,
        &[("client_id", client_id), ("scope", scope)],
    )
    .await?;
    if !(200..300).contains(&status) {
        return Err(ApiError::new(
            502,
            "device_auth_failed",
            ApiError::from_body(status, &body, "TIDAL 设备授权失败").message,
        ));
    }
    let auth: DeviceAuthorization = serde_json::from_value(body)
        .map_err(|_| ApiError::upstream(502, "TIDAL 设备授权响应无法解析"))?;
    if auth.device_code.is_empty() || auth.user_code.is_empty() {
        return Err(ApiError::upstream(502, "TIDAL 未返回设备码"));
    }
    Ok(auth)
}

/// Ask once whether the user finished the device-code login.
pub async fn poll_device(
    http: &reqwest::Client,
    client_id: &str,
    client_secret: &str,
    device_code: &str,
    scope: &str,
) -> Result<DevicePoll> {
    let (status, body) = post_form(
        http,
        TOKEN_URL,
        &[
            ("client_id", client_id),
            ("client_secret", client_secret),
            ("grant_type", DEVICE_CODE_GRANT),
            ("device_code", device_code),
            ("scope", scope),
        ],
    )
    .await?;
    if (200..300).contains(&status) {
        return serde_json::from_value(body)
            .map(DevicePoll::Done)
            .map_err(|_| ApiError::upstream(502, "TIDAL 令牌响应无法解析"));
    }
    let description = || {
        body.get("error_description")
            .and_then(Value::as_str)
            .unwrap_or("用户拒绝了授权")
            .to_string()
    };
    match body
        .get("error")
        .and_then(Value::as_str)
        .unwrap_or_default()
    {
        "authorization_pending" => Ok(DevicePoll::Pending),
        "slow_down" => Ok(DevicePoll::SlowDown),
        "expired_token" => Ok(DevicePoll::Expired),
        "access_denied" => Ok(DevicePoll::Denied(description())),
        _ => Err(token_error(status, &body)),
    }
}

/// Pull the authorization code out of what the user pasted back: the URL of
/// the page TIDAL redirected to, a bare `code=…` query, or just the code.
pub fn extract_pkce_code(raw: &str) -> std::result::Result<String, String> {
    let text = raw.trim();
    if text.is_empty() {
        return Err("请粘贴登录后跳转的地址栏 URL".to_string());
    }
    let mut code = String::new();
    let mut error = String::new();
    fn read(code: &mut String, error: &mut String, query: &str) {
        for (key, value) in url::form_urlencoded::parse(query.as_bytes()) {
            match key.as_ref() {
                "code" if code.is_empty() => *code = value.into_owned(),
                "error" | "error_description" if error.is_empty() => *error = value.into_owned(),
                _ => {}
            }
        }
    }
    if text.starts_with("http://") || text.starts_with("https://") {
        let Ok(url) = url::Url::parse(text) else {
            return Err("无法解析这个 URL".to_string());
        };
        read(&mut code, &mut error, url.query().unwrap_or_default());
        if code.is_empty() {
            read(&mut code, &mut error, url.fragment().unwrap_or_default());
        }
    } else if text.contains("code=") || text.contains("error=") {
        let query = match text.find('?') {
            Some(index) => &text[index + 1..],
            None => text,
        };
        read(&mut code, &mut error, query.trim_start_matches('#'));
    } else {
        code = text.to_string();
    }
    if !error.is_empty() {
        return Err(error);
    }
    if code.is_empty() {
        return Err("这个 URL 里没有登录 code，请确认复制的是登录后跳转页面的完整地址".to_string());
    }
    let valid = code.len() >= 8
        && code.len() <= 4096
        && code
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".-_~".contains(&b));
    if !valid {
        return Err("登录 code 格式不正确".to_string());
    }
    Ok(code)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pkce_code_from_url_and_fragment() {
        assert_eq!(
            extract_pkce_code("https://tidal.com/android/login/auth?code=abc_123-456").unwrap(),
            "abc_123-456"
        );
        assert_eq!(
            extract_pkce_code("https://tidal.com/android/login/auth#code=xyz789xyz").unwrap(),
            "xyz789xyz"
        );
        assert_eq!(
            extract_pkce_code(" code=abc_123-456 ").unwrap(),
            "abc_123-456"
        );
        assert!(
            extract_pkce_code("https://tidal.com/android/login/auth?error=access_denied").is_err()
        );
        assert!(extract_pkce_code("https://tidal.com/android/login/auth").is_err());
        assert!(extract_pkce_code("short").is_err());
    }

    #[test]
    fn challenge_is_base64url_sha256() {
        assert_eq!(
            pkce_challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
    }

    #[test]
    fn permanent_token_errors_are_recognized() {
        let body = serde_json::json!({"error": "invalid_grant", "error_description": "x"});
        assert_eq!(token_error(401, &body).code, "session_expired");
        let body = serde_json::json!({"error": "server_error"});
        assert_eq!(token_error(500, &body).status, 502);
    }
}
