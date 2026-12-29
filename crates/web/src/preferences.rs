//! Server-owned preferences with a local, offline-only fallback.
//! The fallback is never a migration source or a pending server patch.
use crate::{api, store::AppCtx};
use gloo_timers::callback::Timeout;
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde_json::Value;
use shared::preferences::{ClientState, PlayerUi, Progress, Settings};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use wasm_bindgen::{JsCast, closure::Closure};

const OLD_SETTINGS: &str = "nypm4tidal.settings";
const OLD_PLAYER: &str = "nypm4tidal.player";
const SETTINGS_CACHE: &str = "nypm4tidal.settings.cache.v1";

fn storage() -> Option<web_sys::Storage> {
    web_sys::window()?.local_storage().ok().flatten()
}

pub fn cached_settings() -> Option<Settings> {
    let raw = storage()?.get_item(SETTINGS_CACHE).ok()??;
    serde_json::from_str::<Settings>(&raw)
        .ok()
        .filter(Settings::is_valid)
}

fn cache_settings(settings: &Settings) {
    if settings.is_valid()
        && let Some(storage) = storage()
        && let Ok(raw) = serde_json::to_string(settings)
    {
        let _ = storage.set_item(SETTINGS_CACHE, &raw);
    }
}

/// A retired option or one malformed value must not discard the rest of a
/// legacy record. Validate each known field against the shared defaults.
fn import_settings(mut raw: Value) -> Option<Settings> {
    let fields = raw.as_object_mut()?;
    fields.retain(|key, value| {
        let single = serde_json::json!({ (key): value });
        serde_json::from_value::<Settings>(single).is_ok_and(|s| s.is_valid())
    });
    if fields.is_empty() {
        return None;
    }
    serde_json::from_value(raw).ok()
}

async fn fetch_state(params: &[(&str, String)]) -> Option<ClientState> {
    let state: ClientState = api::parse(api::settings(params).await.ok()?).ok()?;
    state.settings.is_valid().then_some(state)
}

pub async fn load() -> Option<ClientState> {
    let mut state = fetch_state(&[]).await?;
    let Some(storage) = storage() else {
        return Some(state);
    };
    if !state.initialized {
        let read = |key| {
            storage
                .get_item(key)
                .ok()
                .flatten()
                .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
        };
        let mut settings = read(OLD_SETTINGS).and_then(import_settings);
        let old_player = read(OLD_PLAYER);
        // Earlier clients only updated the slider in the player snapshot.
        if let Some(raw) = &old_player
            && let Some(volume) = raw["volume"].as_f64().filter(|v| (0.0..=1.0).contains(v))
        {
            let s = settings.get_or_insert_with(Settings::default);
            s.volume = volume;
            s.volume_before_mute = raw["volume_before_mute"]
                .as_f64()
                .filter(|v| *v > 0.0 && *v <= 1.0)
                .unwrap_or(if volume > 0.0 { volume } else { 1.0 });
        }
        let player = old_player
            .and_then(|p| serde_json::from_value::<PlayerUi>(p).ok())
            .filter(PlayerUi::is_valid);
        let mut params = Vec::new();
        if let Some(s) = settings {
            params.push(("settings", serde_json::json!(s).to_string()));
        }
        if let Some(p) = player {
            params.push(("player", serde_json::json!(p).to_string()));
        }
        if !params.is_empty() {
            // The server checks this again under its write lock.
            params.push(("initialize", "true".into()));
            state = fetch_state(&params).await?;
        }
    }
    // A failed read/import returns above, leaving the old data for another try.
    let _ = storage.remove_item(OLD_SETTINGS);
    let _ = storage.remove_item(OLD_PLAYER);
    Some(state)
}

/// A timeupdate or loading indicator should never cause a queue upload.
fn same_queue(a: &PlayerUi, b: &PlayerUi) -> bool {
    a.index == b.index
        && a.shuffled_index == b.shuffled_index
        && a.repeat_mode == b.repeat_mode
        && a.shuffle == b.shuffle
        && a.reversed == b.reversed
        && a.is_personal_fm == b.is_personal_fm
        && a.current == b.current
        && a.playlist_source == b.playlist_source
        && a.play_next_list == b.play_next_list
        && a.list == b.list
        && a.shuffled_list == b.shuffled_list
        && a.shuffled_positions == b.shuffled_positions
}

fn settings_patch(old: &Settings, new: &Settings) -> String {
    let before = serde_json::json!(old);
    let mut patch = serde_json::json!(new);
    if let Some(fields) = patch.as_object_mut() {
        fields.retain(|key, value| before[key] != *value);
    }
    patch.to_string()
}

/// Serialize requests and compare against the last acknowledged values. While
/// one save is in flight the signals already hold the latest pending edits.
struct Writer {
    ctx: AppCtx,
    settings: RefCell<Settings>,
    player: RefCell<PlayerUi>,
    busy: Cell<bool>,
    flush: Cell<bool>,
    failed: Cell<bool>,
    needs_refresh: Cell<bool>,
    retry: RefCell<Option<Timeout>>,
}

impl Writer {
    fn retry_later(self: &Rc<Self>) {
        let writer = self.clone();
        self.retry.replace(Some(Timeout::new(5000, move || {
            writer.retry.take();
            writer.save();
        })));
    }

    fn apply_settings(&self, settings: Settings) {
        // Update the diff baseline first so server changes never generate a POST.
        self.settings.replace(settings.clone());
        if let Some(audio) = crate::player::audio() {
            audio.set_volume(settings.volume);
        }
        self.ctx.settings.set(settings);
    }

    fn refresh(self: &Rc<Self>) {
        self.busy.set(true);
        let writer = self.clone();
        spawn_local(async move {
            if let Some(state) = load().await {
                writer.needs_refresh.set(false);
                writer.apply_settings(state.settings);
                writer.failed.set(false);
            } else {
                writer.retry_later();
            }
            writer.busy.set(false);
            writer.save();
        });
    }

    fn save(self: &Rc<Self>) {
        if self.busy.get() || self.retry.borrow().is_some() {
            return;
        }
        if !window().navigator().on_line() {
            self.needs_refresh.set(true);
        } else if self.needs_refresh.get() {
            self.refresh();
            return;
        }
        let force = self.flush.take();
        let settings = self.ctx.settings.with_untracked(|s| {
            (!self.needs_refresh.get() && *self.settings.borrow() != *s).then(|| s.clone())
        });
        let (queue, progress) = self.ctx.player.with_untracked(|p| {
            let old = self.player.borrow();
            if !same_queue(&old, p) {
                return (Some(p.clone()), None);
            }
            let delta = (p.time - old.time).abs();
            let progress = p
                .current
                .as_ref()
                .filter(|_| delta > 0.0 && (force || (!p.playing && !p.loading) || delta >= 10.0))
                .map(|t| Progress {
                    id: t.id,
                    time: p.time,
                    duration: p.duration,
                });
            (None, progress)
        });
        let mut params = Vec::new();
        if let Some(s) = &settings {
            params.push(("settings", settings_patch(&self.settings.borrow(), s)));
        }
        if let Some(p) = &queue {
            params.push(("player", serde_json::json!(p).to_string()));
        }
        if let Some(p) = &progress {
            params.push(("progress", serde_json::json!(p).to_string()));
        }
        if params.is_empty() {
            return;
        }
        self.busy.set(true);
        let writer = self.clone();
        spawn_local(async move {
            match api::settings(&params).await {
                Ok(mut reply) => {
                    if let Some(sent) = settings {
                        // Another device may have changed unrelated fields. If there
                        // are newer edits, let the next patch retrieve the merged state.
                        if !writer.needs_refresh.get()
                            && writer.ctx.settings.with_untracked(|s| *s == sent)
                            && let Some(raw) = reply.get_mut("settings")
                            && let Ok(merged) = api::parse::<Settings>(raw.take())
                            && merged.is_valid()
                            && merged != sent
                        {
                            writer.apply_settings(merged);
                        } else {
                            writer.settings.replace(sent);
                        }
                    }
                    if let Some(queue) = queue {
                        writer.player.replace(queue);
                    }
                    if let Some(p) = progress {
                        let mut player = writer.player.borrow_mut();
                        player.time = p.time;
                        player.duration = p.duration;
                    }
                    writer.failed.set(false);
                }
                Err(error) => {
                    if matches!(error, api::SettingsError::Unreachable) {
                        writer.needs_refresh.set(true);
                    }
                    if !writer.failed.replace(true) {
                        if writer.needs_refresh.get() {
                            writer.ctx.toast("连接中断，恢复后将使用服务端设置");
                        } else {
                            writer.ctx.toast("设置或播放状态未保存，将在本页重试");
                        }
                    }
                    writer.retry_later();
                }
            }
            writer.busy.set(false);
            writer.save();
        });
    }
}

pub fn watch(ctx: AppCtx, offline: bool) {
    // Never serialize the queue, or touch storage on playback ticks.
    Effect::watch(
        move || ctx.settings.get(),
        |s, _, _| cache_settings(s),
        !offline,
    );
    let writer = Rc::new(Writer {
        ctx,
        settings: RefCell::new(ctx.settings.get_untracked()),
        player: RefCell::new(ctx.player.get_untracked()),
        busy: Cell::new(false),
        flush: Cell::new(false),
        failed: Cell::new(false),
        needs_refresh: Cell::new(offline),
        retry: RefCell::new(None),
    });
    if let Some(window) = web_sys::window() {
        if offline && window.navigator().on_line() {
            writer.retry_later();
        }
        let sync = writer.clone();
        let online = Closure::<dyn FnMut()>::new(move || {
            sync.needs_refresh.set(true);
            sync.retry.take();
            sync.save();
        });
        let _ = window.add_event_listener_with_callback("online", online.as_ref().unchecked_ref());
        online.forget();

        let save = writer.clone();
        let flush = Closure::<dyn FnMut()>::new(move || {
            save.flush.set(true);
            save.save();
        });
        let _ = window.add_event_listener_with_callback("pagehide", flush.as_ref().unchecked_ref());
        flush.forget();
    }
    Effect::new(move |_| {
        ctx.settings.track();
        ctx.player.track();
        writer.save();
    });
}
