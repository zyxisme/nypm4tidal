//! Access tokens with a single-flight refresh, plus the on-disk store for
//! the server-wide sessions and the logins that are still in progress.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;

use crate::auth::{self, TokenResponse};
use crate::error::{ApiError, Result};

/// Refresh this long before a token really expires.
const EXPIRY_MARGIN_MS: i64 = 60_000;
/// Pending logins only stay valid for this long.
pub const PENDING_LOGIN_TTL_MS: i64 = 10 * 60 * 1000;

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Which login a token belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SlotKind {
    /// App token of the native client: anonymous catalog browsing.
    Anonymous,
    /// TIDAL developer app, user session from the OAuth redirect login.
    Official,
    /// Device-code login ("兼容播放登录").
    Device,
    /// Hi-Res login through the Android client (PKCE).
    Hires,
}

// ---------------- on-disk store ----------------

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoredSession {
    #[serde(default)]
    pub refresh_token: String,
    #[serde(default)]
    pub access_token: String,
    #[serde(default)]
    pub expires_at: i64,
    /// Legacy sessions: answer of `GET /sessions`.
    #[serde(default)]
    pub session_id: Option<String>,
    #[serde(default)]
    pub country_code: Option<String>,
    #[serde(default)]
    pub user_id: Option<i64>,
    /// Cached account of the official login (attributes of `/users/me`).
    #[serde(default)]
    pub user: Option<Value>,
    #[serde(default)]
    pub created_at: i64,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct StoredSessions {
    #[serde(default)]
    official: Option<StoredSession>,
    #[serde(default)]
    device: Option<StoredSession>,
    #[serde(default)]
    hires: Option<StoredSession>,
}

impl StoredSessions {
    fn slot(&mut self, kind: SlotKind) -> Option<&mut Option<StoredSession>> {
        match kind {
            SlotKind::Anonymous => None,
            SlotKind::Official => Some(&mut self.official),
            SlotKind::Device => Some(&mut self.device),
            SlotKind::Hires => Some(&mut self.hires),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingDevice {
    pub device_code: String,
    pub expires_at: i64,
    pub interval: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingPkce {
    pub verifier: String,
    pub client_unique_key: String,
    pub redirect_uri: String,
    pub expires_at: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingLogins {
    #[serde(default)]
    pub device: HashMap<String, PendingDevice>,
    #[serde(default)]
    pub hires: HashMap<String, PendingPkce>,
    #[serde(default)]
    pub official: HashMap<String, PendingPkce>,
}

impl PendingLogins {
    fn prune(&mut self, now: i64) {
        self.device.retain(|_, p| p.expires_at > now);
        self.hires.retain(|_, p| p.expires_at > now);
        self.official.retain(|_, p| p.expires_at > now);
    }
}

/// `sessions.json` and `pending-logins.json` in the data directory. Every
/// change is written straight away: TIDAL rotates refresh tokens, so the one
/// on disk must never be older than the last refresh.
pub struct Store {
    file: PathBuf,
    pending_file: PathBuf,
    sessions: Mutex<StoredSessions>,
    pending: Mutex<PendingLogins>,
    /// Last persistence error, retained for diagnostics instead of silently
    /// pretending an in-memory login was durable.
    io_error: Mutex<Option<String>>,
}

impl Store {
    pub fn new(data_dir: &Path) -> Self {
        let mut startup_error = std::fs::create_dir_all(data_dir)
            .err()
            .map(|e| format!("创建会话目录失败: {e}"));
        let file = data_dir.join("sessions.json");
        let pending_file = data_dir.join("pending-logins.json");
        let sessions = match read_json(&file) {
            Ok(Some(value)) => value,
            Ok(None) => StoredSessions::default(),
            Err(error) => {
                startup_error.get_or_insert(error);
                StoredSessions::default()
            }
        };
        let mut pending: PendingLogins = match read_json(&pending_file) {
            Ok(Some(value)) => value,
            Ok(None) => PendingLogins::default(),
            Err(error) => {
                startup_error.get_or_insert(error);
                PendingLogins::default()
            }
        };
        pending.prune(now_ms());
        if let Some(error) = &startup_error {
            tracing::error!("会话持久化初始化失败: {error}");
        }
        Self {
            file,
            pending_file,
            sessions: Mutex::new(sessions),
            pending: Mutex::new(pending),
            io_error: Mutex::new(startup_error),
        }
    }

    pub fn session(&self, kind: SlotKind) -> Option<StoredSession> {
        match kind {
            SlotKind::Anonymous => None,
            SlotKind::Official => lock(&self.sessions).official.clone(),
            SlotKind::Device => lock(&self.sessions).device.clone(),
            SlotKind::Hires => lock(&self.sessions).hires.clone(),
        }
    }

    /// Hold the per-file lock through the rename so concurrent updates cannot
    /// overwrite a newer snapshot or race on the same temporary file.
    pub fn update_session(
        &self,
        kind: SlotKind,
        change: impl FnOnce(&mut StoredSession),
    ) -> Result<()> {
        let mut sessions = lock(&self.sessions);
        let Some(slot) = sessions.slot(kind) else {
            return Ok(());
        };
        let session = slot.get_or_insert_with(StoredSession::default);
        if session.created_at == 0 {
            session.created_at = now_ms();
        }
        change(session);
        self.persist(&self.file, &*sessions)
    }

    fn save_login(&self, kind: SlotKind, login: StoredSession) -> Result<()> {
        let mut sessions = lock(&self.sessions);
        let Some(slot) = sessions.slot(kind) else {
            return Ok(());
        };
        let prior = slot.replace(login);
        if let Err(error) = self.persist(&self.file, &*sessions) {
            *sessions.slot(kind).unwrap() = prior;
            return Err(error);
        }
        Ok(())
    }

    pub fn remove_session(&self, kind: SlotKind) -> Result<()> {
        let mut sessions = lock(&self.sessions);
        if let Some(slot) = sessions.slot(kind) {
            *slot = None;
        }
        self.persist(&self.file, &*sessions).map_err(|_| {
            ApiError::new(
                500,
                "session_storage_error",
                "本次运行已清除登录，但保存失败，重启后可能恢复，请检查数据目录",
            )
        })
    }

    pub fn pending(&self) -> PendingLogins {
        lock(&self.pending).clone()
    }

    pub fn update_pending(&self, change: impl FnOnce(&mut PendingLogins)) -> Result<()> {
        let mut pending = lock(&self.pending);
        pending.prune(now_ms());
        change(&mut pending);
        self.persist(&self.pending_file, &*pending)
    }

    fn persist(&self, path: &Path, value: &impl Serialize) -> Result<()> {
        write_json(path, value).map_err(|error| {
            tracing::error!("会话持久化失败: {error}");
            *lock(&self.io_error) = Some(error);
            ApiError::new(
                500,
                "session_storage_error",
                "登录状态保存失败，请检查服务端数据目录",
            )
        })
    }

    /// Exposed for health/diagnostic callers; a failed write is not hidden.
    pub fn persistence_error(&self) -> Option<String> {
        lock(&self.io_error).clone()
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn read_json<T: DeserializeOwned>(path: &Path) -> std::result::Result<Option<T>, String> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("读取 {} 失败: {error}", path.display())),
    };
    serde_json::from_str(&text).map(Some).map_err(|error| {
        format!(
            "解析 {} 失败（第 {} 行，第 {} 列）",
            path.display(),
            error.line(),
            error.column()
        )
    })
}

fn write_json(path: &Path, value: &impl Serialize) -> std::result::Result<(), String> {
    let tmp = path.with_extension("json.tmp");
    let body = match serde_json::to_vec_pretty(value) {
        Ok(body) => body,
        Err(error) => return Err(format!("序列化 {} 失败: {error}", path.display())),
    };
    std::fs::write(&tmp, body)
        .and_then(|_| std::fs::rename(&tmp, path))
        .map_err(|error| {
            let _ = std::fs::remove_file(&tmp);
            format!("写入 {} 失败: {error}", path.display())
        })
}

// ---------------- token slot ----------------

#[derive(Debug, Default, Clone)]
struct TokenState {
    generation: u64,
    access_token: String,
    expires_at: i64,
    refresh_token: Option<String>,
}

/// One login's access token. Concurrent callers all wait for the same
/// refresh instead of racing each other.
pub struct TokenSlot {
    kind: SlotKind,
    http: reqwest::Client,
    client_id: String,
    client_secret: String,
    scope: String,
    store: Arc<Store>,
    state: Mutex<TokenState>,
    refresh_lock: tokio::sync::Mutex<()>,
}

impl TokenSlot {
    pub fn new(
        kind: SlotKind,
        http: reqwest::Client,
        client_id: &str,
        client_secret: &str,
        scope: &str,
        store: Arc<Store>,
    ) -> Self {
        let slot = Self {
            kind,
            http,
            client_id: client_id.to_string(),
            client_secret: client_secret.to_string(),
            scope: scope.to_string(),
            store,
            state: Mutex::new(TokenState::default()),
            refresh_lock: tokio::sync::Mutex::new(()),
        };
        if let Some(stored) = slot.store.session(kind) {
            let state = TokenState {
                generation: 0,
                access_token: stored.access_token,
                expires_at: stored.expires_at,
                refresh_token: (!stored.refresh_token.is_empty()).then_some(stored.refresh_token),
            };
            *lock(&slot.state) = state;
        }
        slot
    }

    pub fn kind(&self) -> SlotKind {
        self.kind
    }

    /// Whether a login is stored. The anonymous slot is always "logged in".
    pub fn has_session(&self) -> bool {
        self.kind == SlotKind::Anonymous || lock(&self.state).refresh_token.is_some()
    }

    pub(crate) fn generation(&self) -> u64 {
        lock(&self.state).generation
    }

    /// Keep the tokens of a finished login. Never inherit a previous user's details.
    pub fn store_login(&self, token: &TokenResponse) -> Result<u64> {
        let mut state = lock(&self.state);
        let expires_at = now_ms() + token.expires_in.unwrap_or(3600).max(0) * 1000;
        let refresh_token = token.refresh_token.clone().filter(|t| !t.is_empty());
        self.store.save_login(
            self.kind,
            StoredSession {
                access_token: token.access_token.clone(),
                expires_at,
                refresh_token: refresh_token.clone().unwrap_or_default(),
                created_at: now_ms(),
                ..Default::default()
            },
        )?;
        state.generation = state.generation.wrapping_add(1);
        state.access_token = token.access_token.clone();
        state.expires_at = expires_at;
        state.refresh_token = refresh_token;
        Ok(state.generation)
    }

    pub(crate) fn update_stored(
        &self,
        generation: u64,
        change: impl FnOnce(&mut StoredSession),
    ) -> bool {
        let state = lock(&self.state);
        if state.generation != generation {
            return false;
        }
        self.store.update_session(self.kind, change).is_ok()
    }

    pub fn clear(&self) -> Result<()> {
        let mut state = lock(&self.state);
        self.clear_locked(&mut state)
    }

    pub(crate) fn clear_if_current(&self, generation: u64, after: impl FnOnce()) -> Result<()> {
        let mut state = lock(&self.state);
        if state.generation == generation {
            let result = self.clear_locked(&mut state);
            after();
            return result;
        }
        Ok(())
    }

    fn clear_locked(&self, state: &mut TokenState) -> Result<()> {
        *state = TokenState {
            generation: state.generation.wrapping_add(1),
            ..Default::default()
        };
        self.store.remove_session(self.kind)
    }

    fn valid_token(&self) -> Option<String> {
        let state = lock(&self.state);
        (state.expires_at > now_ms() + EXPIRY_MARGIN_MS)
            .then(|| state.access_token.clone())
            .filter(|token| !token.is_empty())
    }

    /// A usable access token, refreshing it first when needed. `force`
    /// refreshes even when the current token looks fine.
    pub async fn access_token(&self, force: bool) -> Result<String> {
        if !force && let Some(token) = self.valid_token() {
            return Ok(token);
        }
        let _refreshing = self.refresh_lock.lock().await;
        if !force && let Some(token) = self.valid_token() {
            return Ok(token);
        }
        self.refresh().await
    }

    async fn refresh(&self) -> Result<String> {
        let generation = self.generation();
        let mut form: Vec<(&str, &str)> = Vec::new();
        let refresh_token: String;
        if self.kind == SlotKind::Anonymous {
            form.push(("grant_type", "client_credentials"));
        } else {
            refresh_token = lock(&self.state)
                .refresh_token
                .clone()
                .filter(|token| !token.is_empty())
                .ok_or_else(|| self.login_error())?;
            form.push(("grant_type", "refresh_token"));
            form.push(("refresh_token", refresh_token.as_str()));
        }
        let used_refresh_token = self.kind != SlotKind::Anonymous;
        if !self.scope.is_empty() {
            form.push(("scope", &self.scope));
        }
        let result =
            auth::token_request(&self.http, &self.client_id, &self.client_secret, &form).await;
        let mut state = lock(&self.state);
        if state.generation != generation {
            return Err(self.login_error());
        }
        let token = match result {
            Ok(token) => token,
            Err(err) if used_refresh_token && err.code == "session_expired" => {
                // TIDAL rejected the refresh token for good; the login is gone.
                self.clear_locked(&mut state)?;
                return Err(self.login_error());
            }
            Err(err) => return Err(err),
        };
        let rotated = token.refresh_token.clone().filter(|t| !t.is_empty());
        let expires_at = now_ms() + token.expires_in.unwrap_or(3600).max(0) * 1000;
        state.access_token = token.access_token.clone();
        state.expires_at = expires_at;
        if rotated.is_some() {
            state.refresh_token = rotated.clone();
        }
        self.store.update_session(self.kind, |stored| {
            stored.access_token = token.access_token.clone();
            stored.expires_at = expires_at;
            if let Some(refresh) = rotated {
                stored.refresh_token = refresh;
            }
        })?;
        Ok(token.access_token)
    }

    fn login_error(&self) -> ApiError {
        match self.kind {
            SlotKind::Official => ApiError::login_required(),
            SlotKind::Device => ApiError::playback_login_required(),
            SlotKind::Hires => {
                ApiError::new(401, "hires_login_required", "播放需要完成「Hi-Res 登录」")
            }
            SlotKind::Anonymous => ApiError::login_required(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pending_updates_are_serialized_across_restart() {
        let dir = std::env::temp_dir().join(auth::random_hex(12));
        let store = Store::new(&dir);
        std::thread::scope(|scope| {
            for i in 0..8 {
                let store = &store;
                scope.spawn(move || {
                    store
                        .update_pending(|logins| {
                            logins.device.insert(
                                i.to_string(),
                                PendingDevice {
                                    device_code: String::new(),
                                    expires_at: now_ms() + PENDING_LOGIN_TTL_MS,
                                    interval: 5,
                                },
                            );
                        })
                        .unwrap();
                });
            }
        });
        assert_eq!(Store::new(&dir).pending().device.len(), 8);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn corrupt_and_unwritable_stores_report_failure_without_exposing_contents() {
        let dir = std::env::temp_dir().join(auth::random_hex(12));
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(
            dir.join("sessions.json"),
            r#"{"device":"invalid-test-value"}"#,
        )
        .unwrap();
        let store = Store::new(&dir);
        assert!(
            !store
                .persistence_error()
                .unwrap()
                .contains("invalid-test-value")
        );
        std::fs::create_dir(dir.join("sessions.json.tmp")).unwrap();
        assert!(
            store
                .save_login(SlotKind::Device, StoredSession::default())
                .is_err()
        );
        assert!(store.session(SlotKind::Device).is_none());
        assert!(store.remove_session(SlotKind::Device).is_err());
        std::fs::create_dir(dir.join("pending-logins.json")).unwrap();
        assert!(store.update_pending(|_| {}).is_err());
        assert!(!dir.join("pending-logins.json.tmp").exists());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
