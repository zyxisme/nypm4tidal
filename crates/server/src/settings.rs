//! One settings file per instance, independent of TIDAL authorization.
use serde_json::{Map, Value};
use shared::preferences::{ClientState, Progress};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use tidal_api::{ApiError, Result};

type Params = HashMap<String, String>;

pub struct Store {
    file: PathBuf,
    lock: Mutex<()>,
}

fn storage_error(err: impl std::fmt::Display) -> ApiError {
    tracing::error!("读写客户端设置失败：{err}");
    ApiError::new(500, "settings_io", "无法读写服务端设置")
}

fn invalid(_: serde_json::Error) -> ApiError {
    ApiError::bad_request("设置或播放状态格式错误")
}

impl Store {
    pub fn new(dir: &Path) -> Self {
        Self {
            file: dir.join("settings.json"),
            lock: Mutex::new(()),
        }
    }

    // The whole read/merge/rename runs under one lock, even if the requesting
    // page closes. A failed read must never turn into a write of defaults.
    pub async fn access(self: Arc<Self>, update: Option<(Params, bool)>) -> Result<ClientState> {
        tokio::task::spawn_blocking(move || {
            let _guard = self.lock.lock().map_err(storage_error)?;
            let mut state = self.read()?;
            if let Some((params, initialize)) = update
                && !(initialize && state.initialized)
                && apply(&mut state, params)?
            {
                state.initialized = true;
                let tmp = self.file.with_extension("json.tmp");
                let bytes = serde_json::to_vec(&state).map_err(storage_error)?;
                if let Err(e) = fs::write(&tmp, bytes).and_then(|_| fs::rename(&tmp, &self.file)) {
                    let _ = fs::remove_file(tmp);
                    return Err(storage_error(e));
                }
            }
            Ok(state)
        })
        .await
        .map_err(storage_error)?
    }

    fn read(&self) -> Result<ClientState> {
        let bytes = match fs::read(&self.file) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(ClientState::default()),
            Err(e) => return Err(storage_error(e)),
        };
        let state: ClientState = serde_json::from_slice(&bytes).map_err(storage_error)?;
        if !state.settings.is_valid() || !state.player.is_valid() {
            return Err(storage_error("settings.json 内容无效"));
        }
        Ok(state)
    }
}

fn apply(state: &mut ClientState, params: Params) -> Result<bool> {
    let mut changed = false;
    if let Some(raw) = params.get("settings") {
        // Only replace fields edited on this device. Another browser may have
        // changed the others since this page was opened.
        let patch: Map<String, Value> = serde_json::from_str(raw).map_err(invalid)?;
        let mut settings = serde_json::to_value(&state.settings).map_err(invalid)?;
        if patch
            .get("lyricSourcePriority")
            .is_some_and(|v| !v.is_array())
        {
            return Err(ApiError::bad_request("歌词优先级必须是来源列表"));
        }
        // 旧客户端提交单选项时，不能同时保留其新字段，否则 serde 会检测到重复字段。
        if patch.contains_key("lyricSource")
            && let Some(fields) = settings.as_object_mut()
        {
            fields.remove("lyricSourcePriority");
        }
        for (key, value) in patch {
            settings[key] = value;
        }
        state.settings = serde_json::from_value(settings).map_err(invalid)?;
        changed = true;
    }
    if let Some(raw) = params.get("player") {
        state.player = serde_json::from_str(raw).map_err(invalid)?;
        changed = true;
    } else if let Some(raw) = params.get("progress") {
        let progress: Progress = serde_json::from_str(raw).map_err(invalid)?;
        // A background tab playing an older track cannot replace a newer queue.
        if state.player.current.as_ref().map(|t| t.id) == Some(progress.id) {
            state.player.time = progress.time;
            state.player.duration = progress.duration;
            changed = true;
        }
    } else if !changed {
        return Err(ApiError::bad_request("缺少设置或播放状态"));
    }
    if !state.settings.is_valid() || !state.player.is_valid() {
        return Err(ApiError::bad_request("无效的设置或播放状态"));
    }
    Ok(changed)
}
