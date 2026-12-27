//! The TIDAL client, one per server: the anonymous app token, the
//! server-wide logins and the request plumbing for TIDAL's APIs. The calls
//! the HTTP API needs live in [`crate::v1`] and [`crate::v2`].

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use reqwest::Method;
use reqwest::header::{ACCEPT, HeaderMap};
use serde::Serialize;
use serde_json::Value;
use shared::UserProfile;

use crate::auth::{self, DevicePoll, TokenResponse};
use crate::config::{Config, DEVICE_SCOPE, PKCE_SCOPE};
use crate::error::{ApiError, Result};
use crate::manifest::{self, Manifest, Playback, Segment};
use crate::normalize::{self, opt_i64, opt_str, str_or};
use crate::session::{
    PENDING_LOGIN_TTL_MS, PendingDevice, PendingPkce, SlotKind, Store, TokenSlot, now_ms,
};

pub const V1_BASE: &str = "https://api.tidal.com/v1";
pub const V2_BASE: &str = "https://openapi.tidal.com/v2";
/// Legacy API key every native client sends.
pub const X_TIDAL_TOKEN: &str = "_DSTon1kC8pABnTw";
const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0.0.0 Safari/537.36";

/// The two logins that use native clients and can stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LegacyKind {
    /// Device-code login ("兼容播放登录"): lossless as a single file.
    Device,
    /// Hi-Res login through the Android client: up to 24 bit DASH.
    Hires,
}

impl LegacyKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Device => "device",
            Self::Hires => "hires",
        }
    }

    fn slot(self) -> SlotKind {
        match self {
            Self::Device => SlotKind::Device,
            Self::Hires => SlotKind::Hires,
        }
    }
}

/// Details of a native-client login, from `GET /sessions`.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionInfo {
    pub session_id: Option<String>,
    pub country_code: Option<String>,
    pub user_id: Option<i64>,
}

pub struct LegacySession {
    pub kind: LegacyKind,
    pub token: TokenSlot,
    info: Mutex<SessionInfo>,
}

impl LegacySession {
    fn new(kind: LegacyKind, http: reqwest::Client, config: &Config, store: Arc<Store>) -> Self {
        let (client_id, client_secret, scope) = match kind {
            LegacyKind::Device => (
                config.device_client_id.clone(),
                config.device_client_secret.clone(),
                DEVICE_SCOPE,
            ),
            LegacyKind::Hires => (
                config.pkce_client_id.clone(),
                config.pkce_client_secret.clone(),
                PKCE_SCOPE,
            ),
        };
        let info = store
            .session(kind.slot())
            .map(|stored| SessionInfo {
                session_id: stored.session_id,
                country_code: stored.country_code,
                user_id: stored.user_id,
            })
            .unwrap_or_default();
        let token = TokenSlot::new(kind.slot(), http, &client_id, &client_secret, scope, store);
        Self {
            kind,
            token,
            info: Mutex::new(info),
        }
    }

    pub fn info(&self) -> SessionInfo {
        lock(&self.info).clone()
    }

    /// Change the stored details both in memory and on disk.
    fn update_info(&self, generation: u64, change: impl FnOnce(&mut SessionInfo)) {
        self.token.update_stored(generation, |stored| {
            let mut info = lock(&self.info);
            change(&mut info);
            stored.session_id = info.session_id.clone();
            stored.country_code = info.country_code.clone();
            stored.user_id = info.user_id;
        });
    }
}

/// Which token a request is sent with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Auth {
    Anonymous,
    Official,
    Legacy(LegacyKind),
}

/// The server-wide account, as the frontend shows it.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountStatus {
    /// A profile is known through one of the logins.
    pub logged_in: bool,
    /// Streaming works (one of the native-client logins exists).
    pub can_play: bool,
    pub user: Option<UserProfile>,
    /// Names of the logins that exist: `official`, `device`, `hires`.
    pub logins: Vec<&'static str>,
    /// The official OAuth login is configured on this server.
    pub can_official_login: bool,
    pub country_code: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceLoginStart {
    pub id: String,
    pub user_code: String,
    pub verification_uri: String,
    pub verification_uri_complete: String,
    pub expires_in: i64,
    pub interval: i64,
}

/// One poll of the device-code login.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum DeviceLoginPoll {
    Pending { interval: i64 },
    SlowDown { interval: i64 },
    Expired,
    Denied { error: String },
    Done { account: Box<AccountStatus> },
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PkceLoginStart {
    pub id: String,
    pub login_url: String,
    pub redirect_uri: String,
    pub expires_in: i64,
}

/// Audio quality the user asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Quality {
    Low,
    High,
    Lossless,
    Hires,
}

impl Quality {
    pub fn parse(text: &str) -> Self {
        match text {
            "low" => Self::Low,
            "lossless" => Self::Lossless,
            "hires" => Self::Hires,
            _ => Self::High,
        }
    }
}

/// HLS master playlist of a video, behind the HLS proxy.
pub struct VideoPlayback {
    pub url: String,
}

/// Small TTL cache for answers that do not depend on the account.
#[derive(Default)]
pub(crate) struct TtlCache {
    entries: Mutex<HashMap<String, (i64, Value)>>,
}

impl TtlCache {
    pub(crate) fn get(&self, key: &str) -> Option<Value> {
        let mut entries = lock(&self.entries);
        match entries.get(key) {
            Some((expires_at, value)) if *expires_at > now_ms() => Some(value.clone()),
            Some(_) => {
                entries.remove(key);
                None
            }
            None => None,
        }
    }

    /// Drop every entry whose key starts with `prefix`.
    pub(crate) fn invalidate_prefix(&self, prefix: &str) {
        lock(&self.entries).retain(|key, _| !key.starts_with(prefix));
    }

    pub(crate) fn set(&self, key: &str, value: Value, ttl_ms: i64) {
        let mut entries = lock(&self.entries);
        if entries.len() > 512 {
            entries.clear();
        }
        entries.insert(key.to_string(), (now_ms() + ttl_ms, value));
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

pub struct TidalClient {
    pub config: Config,
    pub(crate) http: reqwest::Client,
    pub(crate) v1_base: String,
    pub(crate) store: Arc<Store>,
    anonymous: TokenSlot,
    pub(crate) official: TokenSlot,
    official_user: Mutex<Option<Value>>,
    pub device: LegacySession,
    pub hires: LegacySession,
    pub(crate) cache: TtlCache,
}

impl TidalClient {
    pub fn new(config: Config) -> Self {
        let store = Arc::new(Store::new(&config.data_dir));
        let http = reqwest::Client::builder()
            .user_agent(USER_AGENT)
            .timeout(Duration::from_secs(20))
            .build()
            .expect("reqwest client");
        let anonymous = TokenSlot::new(
            SlotKind::Anonymous,
            http.clone(),
            &config.device_client_id,
            &config.device_client_secret,
            "",
            store.clone(),
        );
        let official = TokenSlot::new(
            SlotKind::Official,
            http.clone(),
            &config.client_id,
            &config.client_secret,
            &config.scope_string(),
            store.clone(),
        );
        let official_user = Mutex::new(
            store
                .session(SlotKind::Official)
                .and_then(|stored| stored.user),
        );
        let device = LegacySession::new(LegacyKind::Device, http.clone(), &config, store.clone());
        let hires = LegacySession::new(LegacyKind::Hires, http.clone(), &config, store.clone());
        Self {
            config,
            http,
            v1_base: V1_BASE.to_string(),
            store,
            anonymous,
            official,
            official_user,
            device,
            hires,
            cache: TtlCache::default(),
        }
    }

    pub(crate) fn legacy(&self, kind: LegacyKind) -> &LegacySession {
        match kind {
            LegacyKind::Device => &self.device,
            LegacyKind::Hires => &self.hires,
        }
    }

    pub(crate) fn has_legacy(&self) -> bool {
        self.device.token.has_session() || self.hires.token.has_session()
    }

    /// Catalog requests go through a logged-in native client when there is
    /// one (it reflects the account's streaming rights), else anonymously.
    pub(crate) fn catalog_auth(&self) -> Auth {
        if self.device.token.has_session() {
            Auth::Legacy(LegacyKind::Device)
        } else if self.hires.token.has_session() {
            Auth::Legacy(LegacyKind::Hires)
        } else {
            Auth::Anonymous
        }
    }

    /// The account's native-client session, device login first.
    pub(crate) fn legacy_auth(&self) -> Result<Auth> {
        if self.device.token.has_session() {
            Ok(Auth::Legacy(LegacyKind::Device))
        } else if self.hires.token.has_session() {
            Ok(Auth::Legacy(LegacyKind::Hires))
        } else {
            Err(ApiError::playback_login_required())
        }
    }

    /// The account to use for the user's collection: a native client when
    /// logged in with one, else the official developer-app session.
    pub(crate) fn user_auth(&self) -> Result<Auth> {
        if let Ok(auth) = self.legacy_auth() {
            return Ok(auth);
        }
        if self.official.has_session() {
            Ok(Auth::Official)
        } else {
            Err(ApiError::login_required())
        }
    }

    // ---------------- request plumbing ----------------

    fn country_for(&self, auth: Auth) -> String {
        match auth {
            Auth::Legacy(kind) => self
                .legacy(kind)
                .info()
                .country_code
                .unwrap_or_else(|| self.config.country_code.clone()),
            _ => self.config.country_code.clone(),
        }
    }

    async fn token_for(&self, auth: Auth, force: bool) -> Result<String> {
        match auth {
            Auth::Anonymous => self.anonymous.access_token(force).await,
            Auth::Official => self.official.access_token(force).await,
            Auth::Legacy(kind) => self.legacy(kind).token.access_token(force).await,
        }
    }

    /// One request to the legacy API, returning response headers as well.
    // Keep the request pieces explicit: callers need to pass distinct query, form,
    // and conditional-header data for playlist edits. The `force` flag controls
    // only token refresh and is not part of the HTTP request itself.
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn send_v1_with_headers(
        &self,
        auth: Auth,
        method: Method,
        path: &str,
        params: &[(&str, String)],
        form: Option<&[(&str, &str)]>,
        headers: &HeaderMap,
        force: bool,
    ) -> Result<(u16, HeaderMap, Value)> {
        let token = self.token_for(auth, force).await?;
        let mut query: Vec<(&str, String)> = vec![("countryCode", self.country_for(auth))];
        for (key, value) in params {
            if *key == "countryCode" {
                query[0].1 = value.clone();
            } else {
                query.push((key, value.clone()));
            }
        }
        let mut request = self
            .http
            .request(method, format!("{}{path}", self.v1_base))
            .query(&query)
            .headers(headers.clone())
            .header("x-tidal-token", X_TIDAL_TOKEN)
            .header(ACCEPT, "application/json")
            .bearer_auth(&token);
        if let Some(form) = form {
            request = request.form(form);
        }
        let response = request.send().await.map_err(ApiError::unreachable)?;
        let status = response.status().as_u16();
        let response_headers = response.headers().clone();
        let text = response.text().await.map_err(ApiError::unreachable)?;
        let body = serde_json::from_str(&text).unwrap_or(Value::Null);
        Ok((status, response_headers, body))
    }

    /// Call the legacy API and expect JSON, retaining response headers.
    pub(crate) async fn v1_with_headers(
        &self,
        auth: Auth,
        method: Method,
        path: &str,
        params: &[(&str, String)],
        form: Option<&[(&str, &str)]>,
        headers: &HeaderMap,
    ) -> Result<(HeaderMap, Value)> {
        let (mut status, mut response_headers, mut body) = self
            .send_v1_with_headers(auth, method.clone(), path, params, form, headers, false)
            .await?;
        if status == 401 {
            (status, response_headers, body) = self
                .send_v1_with_headers(auth, method, path, params, form, headers, true)
                .await?;
        }
        // Playlist edits are the only conditional writes. Report the same
        // conflict whether the position changed before or after our read.
        if status == 412 && headers.contains_key(reqwest::header::IF_NONE_MATCH) {
            return Err(ApiError::conflict("歌单已变化，请刷新后重试"));
        }
        if !(200..300).contains(&status) {
            return Err(self.map_error(status, &body));
        }
        Ok((response_headers, body))
    }

    /// Call the legacy API and expect JSON. A 401 is retried once with a
    /// freshly refreshed token.
    pub(crate) async fn v1(
        &self,
        auth: Auth,
        method: Method,
        path: &str,
        params: &[(&str, String)],
        form: Option<&[(&str, &str)]>,
    ) -> Result<Value> {
        self.v1_with_headers(auth, method, path, params, form, &HeaderMap::new())
            .await
            .map(|(_, body)| body)
    }

    pub(crate) async fn v1_get(
        &self,
        auth: Auth,
        path: &str,
        params: &[(&str, String)],
    ) -> Result<Value> {
        self.v1(auth, Method::GET, path, params, None).await
    }

    /// Call the official OpenAPI with the developer-app session.
    pub(crate) async fn v2(
        &self,
        method: Method,
        path: &str,
        params: &[(&str, String)],
        body: Option<&Value>,
    ) -> Result<Value> {
        let token = self.official.access_token(false).await?;
        let json_type = "application/vnd.api+json";
        let mut request = self
            .http
            .request(method.clone(), format!("{V2_BASE}{path}"))
            .query(params)
            .header(ACCEPT, json_type)
            .bearer_auth(&token);
        if let Some(body) = body {
            request = request
                .header(reqwest::header::CONTENT_TYPE, json_type)
                .body(body.to_string());
        }
        let mut response = request.send().await.map_err(ApiError::unreachable)?;
        if response.status().as_u16() == 401 {
            let token = self.official.access_token(true).await?;
            let mut retry = self
                .http
                .request(method, format!("{V2_BASE}{path}"))
                .query(params)
                .header(ACCEPT, json_type)
                .bearer_auth(token);
            if let Some(body) = body {
                retry = retry
                    .header(reqwest::header::CONTENT_TYPE, json_type)
                    .body(body.to_string());
            }
            response = retry.send().await.map_err(ApiError::unreachable)?;
        }
        let status = response.status().as_u16();
        let text = response.text().await.map_err(ApiError::unreachable)?;
        let body = serde_json::from_str(&text).unwrap_or(Value::Null);
        if !(200..300).contains(&status) {
            return Err(self.map_error(status, &body));
        }
        Ok(body)
    }

    pub(crate) fn map_error(&self, status: u16, body: &Value) -> ApiError {
        let mut err = ApiError::from_body(status, body, &format!("TIDAL 返回了 HTTP {status}"));
        match body.get("subStatus").and_then(Value::as_i64) {
            Some(4033) => err.message = format!("需要有效的 TIDAL 订阅：{}", err.message),
            Some(4032 | 4035) => err.message = format!("当前地区不可用：{}", err.message),
            Some(4010) => err.message = format!("已达到 TIDAL 播放配额：{}", err.message),
            _ => {}
        }
        if status == 429 {
            err = ApiError::new(429, "rate_limited", "TIDAL 请求过于频繁，请稍后再试");
        } else if status >= 500 {
            err.status = 502;
        }
        err
    }

    /// Cached anonymous page answer; editorial pages rarely change.
    pub(crate) async fn cached_v1_get(
        &self,
        auth: Auth,
        path: &str,
        params: &[(&str, String)],
    ) -> Result<Value> {
        if auth != Auth::Anonymous {
            return self.v1_get(auth, path, params).await;
        }
        let key = format!(
            "{path}?{}",
            params
                .iter()
                .map(|(k, v)| format!("{k}={v}"))
                .collect::<Vec<_>>()
                .join("&")
        );
        if let Some(value) = self.cache.get(&key) {
            return Ok(value);
        }
        let value = self.v1_get(auth, path, params).await?;
        self.cache.set(&key, value.clone(), 5 * 60 * 1000);
        Ok(value)
    }

    // ---------------- account ----------------

    /// Fetch the tokens that are needed right away: the anonymous catalog
    /// token, and the logins' tokens when they expired while the server was
    /// down. Errors are for the caller to log.
    pub async fn warm_up(&self) -> Result<()> {
        self.anonymous.access_token(false).await?;
        for session in [&self.device, &self.hires] {
            if session.token.has_session() {
                let _ = session.token.access_token(false).await;
            }
        }
        Ok(())
    }

    /// Whether any login exists.
    pub fn logged_in(&self) -> bool {
        self.has_legacy() || self.official.has_session()
    }

    pub async fn account_status(&self) -> AccountStatus {
        let can_play = self.has_legacy();
        let mut logins = Vec::new();
        if self.official.has_session() {
            logins.push("official");
        }
        if self.device.token.has_session() {
            logins.push("device");
        }
        if self.hires.token.has_session() {
            logins.push("hires");
        }
        let user = if self.device.token.has_session() {
            self.legacy_profile(LegacyKind::Device).await
        } else if self.hires.token.has_session() {
            self.legacy_profile(LegacyKind::Hires).await
        } else if self.official.has_session() {
            self.official_profile().await
        } else {
            None
        };
        let country_code = user
            .as_ref()
            .and_then(|user| user.country.clone())
            .unwrap_or_else(|| self.config.country_code.clone());
        AccountStatus {
            logged_in: user.is_some(),
            can_play,
            user,
            logins,
            can_official_login: self.config.has_official_app(),
            country_code,
        }
    }

    /// Profile of a native-client login.
    pub async fn legacy_profile(&self, kind: LegacyKind) -> Option<UserProfile> {
        let session = self.legacy(kind);
        let user_id = session.info().user_id?;
        let auth = Auth::Legacy(kind);
        let user = self
            .v1_get(auth, &format!("/users/{user_id}"), &[])
            .await
            .ok()?;
        let subscription = self
            .v1_get(auth, &format!("/users/{user_id}/subscription"), &[])
            .await
            .ok()
            .map(|value| normalize::subscription(&value));
        Some(normalize::user_profile(&user, subscription))
    }

    /// Profile of the developer-app session (`/users/me`, cached).
    pub async fn official_profile(&self) -> Option<UserProfile> {
        if let Some(user) = lock(&self.official_user).clone() {
            return Some(normalize::user_profile(&user, None));
        }
        let generation = self.official.generation();
        let token = self.official.access_token(false).await.ok()?;
        let response = self
            .http
            .get(format!("{V2_BASE}/users/me"))
            .header(ACCEPT, "application/vnd.api+json")
            .bearer_auth(token)
            .send()
            .await
            .ok()?;
        if !response.status().is_success() {
            return None;
        }
        let body: Value = response.json().await.ok()?;
        let attributes = body.pointer("/data/attributes")?.clone();
        if !self.official.update_stored(generation, |stored| {
            *lock(&self.official_user) = Some(attributes.clone());
            stored.user = Some(attributes.clone());
        }) {
            return None;
        }
        Some(normalize::user_profile(&attributes, None))
    }

    /// Forget one login; `None` forgets all of them.
    pub async fn logout(&self, login: Option<&str>) -> Result<AccountStatus> {
        match login {
            Some("official") => self.logout_official(),
            Some("device") => self.logout_legacy(LegacyKind::Device).await,
            Some("hires") => self.logout_legacy(LegacyKind::Hires).await,
            Some("all") | None => {
                // Clear every in-memory slot even when the directory is unwritable.
                let official = self.logout_official();
                let device = self.logout_legacy(LegacyKind::Device).await;
                let hires = self.logout_legacy(LegacyKind::Hires).await;
                official.and(device).and(hires)
            }
            Some(other) => return Err(ApiError::bad_request(format!("未知的登录方式：{other}"))),
        }?;
        Ok(self.account_status().await)
    }

    fn logout_official(&self) -> Result<()> {
        let result = self.official.clear();
        self.cache.invalidate_prefix("official-collection/");
        *lock(&self.official_user) = None;
        result
    }

    async fn logout_legacy(&self, kind: LegacyKind) -> Result<()> {
        let session = self.legacy(kind);
        if !session.token.has_session() {
            return Ok(());
        }
        let generation = session.token.generation();
        // Tell TIDAL, best effort; the local session goes either way.
        if let Ok(token) = session.token.access_token(false).await {
            let _ = self
                .http
                .post(format!("{V1_BASE}/logout"))
                .bearer_auth(token)
                .timeout(Duration::from_secs(5))
                .send()
                .await;
        }
        session.token.clear_if_current(generation, || {
            *lock(&session.info) = SessionInfo::default();
        })
    }

    // ---------------- logins ----------------

    /// Start the device-code login.
    pub async fn device_login_start(&self) -> Result<DeviceLoginStart> {
        let auth =
            auth::device_authorization(&self.http, &self.config.device_client_id, DEVICE_SCOPE)
                .await?;
        let id = auth::random_token(16);
        let expires_in = auth.expires_in.unwrap_or(300).max(30);
        let interval = auth.interval.unwrap_or(5).clamp(2, 30);
        let verification_uri = auth::with_scheme(&auth.verification_uri);
        let verification_uri_complete = auth
            .verification_uri_complete
            .as_deref()
            .map(auth::with_scheme)
            .unwrap_or_else(|| verification_uri.clone());
        self.store.update_pending(|pending| {
            pending.device.insert(
                id.clone(),
                PendingDevice {
                    device_code: auth.device_code.clone(),
                    expires_at: now_ms() + expires_in * 1000,
                    interval,
                },
            );
        })?;
        Ok(DeviceLoginStart {
            id,
            user_code: auth.user_code,
            verification_uri,
            verification_uri_complete,
            expires_in,
            interval,
        })
    }

    /// Ask TIDAL whether the device-code login finished.
    pub async fn device_login_poll(&self, id: &str) -> Result<DeviceLoginPoll> {
        let Some(pending) = self.store.pending().device.get(id).cloned() else {
            return Ok(DeviceLoginPoll::Expired);
        };
        if pending.expires_at < now_ms() {
            self.remove_pending_device(id)?;
            return Ok(DeviceLoginPoll::Expired);
        }
        let poll = auth::poll_device(
            &self.http,
            &self.config.device_client_id,
            &self.config.device_client_secret,
            &pending.device_code,
            DEVICE_SCOPE,
        )
        .await?;
        Ok(match poll {
            DevicePoll::Pending => DeviceLoginPoll::Pending {
                interval: pending.interval,
            },
            DevicePoll::SlowDown => {
                let interval = (pending.interval + 5).min(30);
                self.store.update_pending(|logins| {
                    if let Some(entry) = logins.device.get_mut(id) {
                        entry.interval = interval;
                    }
                })?;
                DeviceLoginPoll::SlowDown { interval }
            }
            DevicePoll::Expired => {
                self.remove_pending_device(id)?;
                DeviceLoginPoll::Expired
            }
            DevicePoll::Denied(error) => {
                self.remove_pending_device(id)?;
                DeviceLoginPoll::Denied { error }
            }
            DevicePoll::Done(token) => {
                self.complete_legacy_login(LegacyKind::Device, &token)
                    .await?;
                self.remove_pending_device(id)?;
                DeviceLoginPoll::Done {
                    account: Box::new(self.account_status().await),
                }
            }
        })
    }

    fn remove_pending_device(&self, id: &str) -> Result<()> {
        self.store.update_pending(|pending| {
            pending.device.remove(id);
        })
    }

    /// Start the Hi-Res login: the user opens `login_url`, logs in on
    /// tidal.com and pastes the address of the page they land on back.
    pub fn hires_login_start(&self) -> Result<PkceLoginStart> {
        let id = auth::random_token(16);
        let verifier = auth::random_token(64);
        let client_unique_key = auth::random_hex(8);
        let challenge = auth::pkce_challenge(&verifier);
        let login_url = auth::authorize_url(&[
            ("response_type", "code"),
            ("redirect_uri", auth::LEGACY_PKCE_REDIRECT_URI),
            ("client_id", &self.config.pkce_client_id),
            ("lang", "EN"),
            ("appMode", "android"),
            ("client_unique_key", &client_unique_key),
            ("code_challenge", challenge.as_str()),
            ("code_challenge_method", "S256"),
            ("restrict_signup", "true"),
        ]);
        self.store.update_pending(|pending| {
            pending.hires.insert(
                id.clone(),
                PendingPkce {
                    verifier,
                    client_unique_key,
                    redirect_uri: auth::LEGACY_PKCE_REDIRECT_URI.to_string(),
                    expires_at: now_ms() + PENDING_LOGIN_TTL_MS,
                },
            );
        })?;
        Ok(PkceLoginStart {
            id,
            login_url,
            redirect_uri: auth::LEGACY_PKCE_REDIRECT_URI.to_string(),
            expires_in: PENDING_LOGIN_TTL_MS / 1000,
        })
    }

    /// Finish the Hi-Res login with the redirect URL the user pasted.
    pub async fn hires_login_complete(
        &self,
        id: &str,
        redirect_url: &str,
    ) -> Result<AccountStatus> {
        let pending = self
            .store
            .pending()
            .hires
            .get(id)
            .cloned()
            .filter(|pending| pending.expires_at > now_ms())
            .ok_or_else(|| ApiError::bad_request("登录链接已过期或不存在，请重新生成"))?;
        let code = auth::extract_pkce_code(redirect_url).map_err(ApiError::bad_request)?;
        let token = auth::token_request(
            &self.http,
            &self.config.pkce_client_id,
            &self.config.pkce_client_secret,
            &[
                ("code", code.as_str()),
                ("grant_type", "authorization_code"),
                ("redirect_uri", pending.redirect_uri.as_str()),
                ("scope", PKCE_SCOPE),
                ("code_verifier", pending.verifier.as_str()),
                ("client_unique_key", pending.client_unique_key.as_str()),
            ],
        )
        .await?;
        self.complete_legacy_login(LegacyKind::Hires, &token)
            .await?;
        self.store.update_pending(|pending| {
            pending.hires.remove(id);
        })?;
        Ok(self.account_status().await)
    }

    async fn complete_legacy_login(&self, kind: LegacyKind, token: &TokenResponse) -> Result<()> {
        let session = self.legacy(kind);
        let generation = session.token.store_login(token)?;
        let user_id = token
            .user_id
            .or_else(|| token.user.as_ref().and_then(|u| opt_i64(u, "userId")));
        let country = token
            .user
            .as_ref()
            .and_then(|u| opt_str(u, "countryCode"))
            .map(|c| c.to_ascii_uppercase());
        session.update_info(generation, |info| {
            *info = SessionInfo {
                user_id,
                country_code: country,
                session_id: None,
            };
        });
        // `GET /sessions` has the session id the playback endpoint wants.
        let Ok(access) = session.token.access_token(false).await else {
            return Ok(());
        };
        for url in [
            format!("{V1_BASE}/sessions"),
            auth::LOGIN_ME_URL.to_string(),
        ] {
            let Ok(response) = self
                .http
                .get(&url)
                .header(ACCEPT, "application/json")
                .header("x-tidal-token", X_TIDAL_TOKEN)
                .bearer_auth(&access)
                .send()
                .await
            else {
                continue;
            };
            if !response.status().is_success() {
                continue;
            }
            let Ok(body) = response.json::<Value>().await else {
                continue;
            };
            session.update_info(generation, |info| {
                if let Some(session_id) = opt_str(&body, "sessionId") {
                    info.session_id = Some(session_id);
                }
                let country = opt_str(&body, "countryCode").map(|c| c.to_ascii_uppercase());
                if country.is_some() {
                    info.country_code = country;
                }
                let user_id = opt_i64(&body, "userId");
                if user_id.is_some() {
                    info.user_id = user_id;
                }
            });
            break;
        }
        Ok(())
    }

    /// Start the official OAuth login: returns the URL to send the browser to.
    pub fn official_login_start(&self, redirect_uri: &str) -> Result<(String, String)> {
        if !self.config.has_official_app() {
            return Err(ApiError::not_configured(
                "服务端未配置 TIDAL 开发者应用（NYPMTIDAL_CLIENT_ID）",
            ));
        }
        let state = auth::random_token(24);
        let verifier = auth::random_token(64);
        let challenge = auth::pkce_challenge(&verifier);
        let scope = self.config.scope_string();
        self.store.update_pending(|pending| {
            pending.official.insert(
                state.clone(),
                PendingPkce {
                    verifier,
                    client_unique_key: String::new(),
                    redirect_uri: redirect_uri.to_string(),
                    expires_at: now_ms() + PENDING_LOGIN_TTL_MS,
                },
            );
        })?;
        let url = auth::authorize_url(&[
            ("response_type", "code"),
            ("client_id", self.config.client_id.as_str()),
            ("redirect_uri", redirect_uri),
            ("scope", scope.as_str()),
            ("code_challenge_method", "S256"),
            ("code_challenge", challenge.as_str()),
            ("state", state.as_str()),
        ]);
        Ok((url, state))
    }

    /// Finish the official OAuth login with the callback query.
    pub async fn official_login_callback(&self, code: &str, state: &str) -> Result<AccountStatus> {
        let pending = self
            .store
            .pending()
            .official
            .get(state)
            .cloned()
            .filter(|pending| pending.expires_at > now_ms());
        self.store.update_pending(|pending| {
            pending.official.remove(state);
        })?;
        let pending =
            pending.ok_or_else(|| ApiError::bad_request("登录回调无效或已过期，请重试"))?;
        let scope = self.config.scope_string();
        let token = auth::token_request(
            &self.http,
            &self.config.client_id,
            &self.config.client_secret,
            &[
                ("grant_type", "authorization_code"),
                ("code", code),
                ("redirect_uri", pending.redirect_uri.as_str()),
                ("code_verifier", pending.verifier.as_str()),
                ("scope", scope.as_str()),
            ],
        )
        .await?;
        self.official.store_login(&token)?;
        self.cache.invalidate_prefix("official-collection/");
        *lock(&self.official_user) = None;
        self.official_profile().await;
        Ok(self.account_status().await)
    }

    // ---------------- playback ----------------

    /// Playback info for a track, choosing a login and quality that TIDAL
    /// answers with an unencrypted stream.
    pub async fn playback(&self, track_id: i64, quality: Quality) -> Result<Playback> {
        if !self.has_legacy() {
            return Err(ApiError::playback_login_required());
        }
        let attempts: &[Attempt] = match quality {
            Quality::Low => &[
                Attempt::new("LOW", LegacyKind::Hires),
                Attempt::new("LOSSLESS", LegacyKind::Device),
                Attempt::new("LOSSLESS", LegacyKind::Hires),
            ],
            Quality::High => &[
                Attempt::new("HIGH", LegacyKind::Hires),
                Attempt::new("LOSSLESS", LegacyKind::Device),
                Attempt::new("LOSSLESS", LegacyKind::Hires),
            ],
            Quality::Lossless => &[
                Attempt::new("LOSSLESS", LegacyKind::Device),
                Attempt::new("LOSSLESS", LegacyKind::Hires),
            ],
            Quality::Hires => &[
                Attempt::hi_res("HI_RES_LOSSLESS", LegacyKind::Hires),
                Attempt::hi_res("HI_RES", LegacyKind::Hires),
                Attempt::new("LOSSLESS", LegacyKind::Device),
                Attempt::new("LOSSLESS", LegacyKind::Hires),
            ],
        };
        let mut degraded: Option<(Manifest, Value)> = None;
        let mut encrypted: Option<String> = None;
        let mut last_error: Option<ApiError> = None;
        for attempt in attempts {
            if !self.legacy(attempt.kind).token.has_session() {
                continue;
            }
            let info = match self.playback_info(track_id, attempt).await {
                Ok(info) => info,
                Err(err) if err.status == 429 => return Err(err),
                Err(err) => {
                    last_error = Some(err);
                    continue;
                }
            };
            let parsed = manifest::parse(
                &str_or(&info, "manifestMimeType"),
                &str_or(&info, "manifest"),
            );
            match parsed {
                Ok(Manifest::Encrypted(reason)) => encrypted = Some(reason),
                Ok(stream) => {
                    let hi_res = str_or(&info, "audioQuality").contains("HI_RES");
                    if attempt.require_hi_res && !hi_res {
                        // The account or the track has no Hi-Res: TIDAL
                        // downgraded. Keep it as a fallback, prefer a single
                        // file below.
                        if degraded.is_none() {
                            degraded = Some((stream, info));
                        }
                        continue;
                    }
                    return Ok(build_playback(stream, &info, attempt.kind));
                }
                Err(err) => last_error = Some(err),
            }
        }
        if let Some((stream, info)) = degraded {
            return Ok(build_playback(stream, &info, LegacyKind::Hires));
        }
        if let Some(reason) = encrypted {
            return Err(ApiError::upstream(
                502,
                format!("TIDAL 只提供了加密音频流（{reason}），当前登录无法播放这首歌"),
            ));
        }
        Err(last_error.unwrap_or_else(ApiError::playback_login_required))
    }

    async fn playback_info(&self, track_id: i64, attempt: &Attempt) -> Result<Value> {
        let session = self.legacy(attempt.kind);
        let mut params: Vec<(&str, String)> = vec![
            ("audioquality", attempt.quality.to_string()),
            ("playbackmode", "STREAM".to_string()),
            ("assetpresentation", "FULL".to_string()),
            ("immersiveaudio", "false".to_string()),
        ];
        if let Some(session_id) = session.info().session_id {
            params.push(("sessionId", session_id));
        }
        self.v1(
            Auth::Legacy(attempt.kind),
            Method::GET,
            &format!("/tracks/{track_id}/playbackinfopostpaywall"),
            &params,
            None,
        )
        .await
    }

    /// HLS master playlist of a video, behind the HLS proxy.
    pub async fn video_url(&self, video_id: i64) -> Result<VideoPlayback> {
        let auth = self.legacy_auth()?;
        let info = self
            .v1(
                auth,
                Method::GET,
                &format!("/videos/{video_id}/playbackinfopostpaywall"),
                &[
                    ("videoquality", "HIGH".to_string()),
                    ("playbackmode", "STREAM".to_string()),
                    ("assetpresentation", "FULL".to_string()),
                ],
                None,
            )
            .await?;
        match manifest::parse(
            &str_or(&info, "manifestMimeType"),
            &str_or(&info, "manifest"),
        )? {
            Manifest::Video { url } => Ok(VideoPlayback {
                url: shared::hls_url(&url),
            }),
            Manifest::Encrypted(reason) => Err(ApiError::upstream(
                502,
                format!("TIDAL 视频流已加密（{reason}）"),
            )),
            _ => Err(ApiError::upstream(502, "TIDAL 返回了无法播放的视频清单")),
        }
    }
}

struct Attempt {
    quality: &'static str,
    kind: LegacyKind,
    /// TIDAL downgrades when Hi-Res is not available; such an answer is only
    /// a fallback.
    require_hi_res: bool,
}

impl Attempt {
    const fn new(quality: &'static str, kind: LegacyKind) -> Self {
        Self {
            quality,
            kind,
            require_hi_res: false,
        }
    }

    const fn hi_res(quality: &'static str, kind: LegacyKind) -> Self {
        Self {
            quality,
            kind,
            require_hi_res: true,
        }
    }
}

fn build_playback(stream: Manifest, info: &Value, kind: LegacyKind) -> Playback {
    let base = Playback {
        kind: "file",
        source: kind.as_str(),
        audio_quality: str_or(info, "audioQuality"),
        bit_depth: opt_i64(info, "bitDepth"),
        sample_rate: opt_i64(info, "sampleRate"),
        url: None,
        mime: String::new(),
        codecs: String::new(),
        init: None,
        segments: Vec::new(),
        duration_ms: 0,
    };
    match stream {
        Manifest::File { url, mime, codecs } => Playback {
            kind: "file",
            url: Some(shared::media_url(&url)),
            mime,
            codecs,
            ..base
        },
        Manifest::Dash {
            codecs,
            init,
            segments,
            duration_ms,
            ..
        } => Playback {
            kind: "dash",
            mime: format!("audio/mp4; codecs=\"{codecs}\""),
            codecs,
            init: Some(shared::media_url(&init)),
            segments: segments
                .into_iter()
                .map(|segment| Segment {
                    url: shared::media_url(&segment.url),
                    ..segment
                })
                .collect(),
            duration_ms,
            ..base
        },
        // Videos never come out of a track's playback info.
        Manifest::Video { .. } | Manifest::Encrypted(_) => base,
    }
}
