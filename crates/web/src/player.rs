//! Audio playback controller, queue management and lyrics fetching.
//! Mirrors YesPlayMusic's Player semantics (repeat off/on/one, shuffle,
//! reversed mode, play-next queue, personal FM, playlist sources).

use crate::store::{AppCtx, PlaylistSource, RepeatMode};
use crate::{api, cache, util};
use gloo_timers::future::TimeoutFuture;
use leptos::prelude::*;
use leptos::task::spawn_local;
use shared::Track;
use std::cell::{Cell, RefCell};
use wasm_bindgen::closure::Closure;
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;
use web_sys::HtmlAudioElement;

const APP_NAME: &str = "nypm4tidal";

thread_local! {
    static AUDIO: RefCell<Option<HtmlAudioElement>> = const { RefCell::new(None) };
    static GENERATION: Cell<u64> = const { Cell::new(0) };
    static KEEPALIVE: RefCell<Vec<Box<dyn std::any::Any>>> = const { RefCell::new(Vec::new()) };
    static FM_LOADING: Cell<Option<u64>> = const { Cell::new(None) };
}

pub fn audio() -> Option<HtmlAudioElement> {
    AUDIO.with(|a| a.borrow().clone())
}

fn next_generation() -> u64 {
    GENERATION.with(|g| {
        let next = g.get().wrapping_add(1);
        g.set(next);
        next
    })
}

fn is_current_generation(generation: u64) -> bool {
    GENERATION.with(|g| g.get() == generation)
}

/// Create the shared `<audio>` element and attach ended/error listeners.
pub fn init_audio(ctx: &AppCtx) {
    let Some(window) = web_sys::window() else {
        return;
    };
    let Some(document) = window.document() else {
        return;
    };
    let Ok(element) = document.create_element("audio") else {
        return;
    };
    let Ok(player_el) = element.dyn_into::<HtmlAudioElement>() else {
        return;
    };
    player_el.set_preload("auto");
    AUDIO.with(|a| *a.borrow_mut() = Some(player_el.clone()));

    // ended -> advance queue
    {
        let ctx = ctx.clone();
        let ended = Closure::<dyn FnMut()>::new(move || {
            let state = ctx.player.get_untracked();
            if state.is_personal_fm {
                play_next_fm(&ctx);
            } else if state.repeat_mode == RepeatMode::One {
                if let Some(a) = audio() {
                    a.set_current_time(0.0);
                    resume(&ctx);
                }
            } else {
                play_next(&ctx, false);
            }
        });
        player_el.set_onended(Some(ended.as_ref().unchecked_ref()));
        KEEPALIVE.with(|k| k.borrow_mut().push(Box::new(ended)));
    }
    // error -> report once
    {
        let ctx = ctx.clone();
        let error_cb = Closure::<dyn FnMut()>::new(move || {
            let state = ctx.player.get_untracked();
            if state.loading {
                return;
            }
            ctx.player.update(|p| {
                p.playing = false;
                p.loading = false;
            });
            ctx.toast("音频加载失败，可能受版权或网络限制");
        });
        player_el.set_onerror(Some(error_cb.as_ref().unchecked_ref()));
        KEEPALIVE.with(|k| k.borrow_mut().push(Box::new(error_cb)));
    }
    // timeupdate -> keep progress in sync (in addition to the ticker)
    {
        let ctx = ctx.clone();
        let tick = Closure::<dyn FnMut()>::new(move || {
            if let Some(a) = audio() {
                let time = a.current_time();
                let duration = a.duration();
                ctx.player.update(|p| {
                    if p.current.is_some() {
                        p.time = if time.is_finite() { time } else { 0.0 };
                        if duration.is_finite() && duration > 0.0 {
                            p.duration = duration;
                        }
                    }
                });
            }
        });
        player_el.set_ontimeupdate(Some(tick.as_ref().unchecked_ref()));
        KEEPALIVE.with(|k| k.borrow_mut().push(Box::new(tick)));
    }
    let settings = ctx.settings.get_untracked();
    player_el.set_volume(settings.volume.clamp(0.0, 1.0));
    init_media_session(ctx);
}

fn media_session() -> Option<JsValue> {
    let navigator = web_sys::window()?.navigator();
    let session = js_sys::Reflect::get(&navigator, &JsValue::from_str("mediaSession")).ok()?;
    if session.is_undefined() || session.is_null() {
        return None;
    }
    Some(session)
}

#[derive(Clone, Copy)]
enum MediaAction {
    Play,
    Pause,
    Stop,
    Prev,
    Next,
    SeekTo,
    SeekBackward,
    SeekForward,
}

/// Register OS media-key handlers (upstream `_initMediaSession`).
fn init_media_session(ctx: &AppCtx) {
    let Some(session) = media_session() else {
        return;
    };
    let Ok(set_handler) = js_sys::Reflect::get(&session, &JsValue::from_str("setActionHandler"))
        .and_then(|f| f.dyn_into::<js_sys::Function>())
    else {
        return;
    };
    let register = |action: &str, kind: MediaAction, ctx: AppCtx| {
        let cb = Closure::<dyn FnMut(JsValue)>::new(move |details: JsValue| match kind {
            MediaAction::Play => resume(&ctx),
            MediaAction::Pause | MediaAction::Stop => pause(&ctx),
            MediaAction::Prev => play_prev(&ctx),
            MediaAction::Next => play_next(&ctx, true),
            MediaAction::SeekTo => {
                let t = js_sys::Reflect::get(&details, &JsValue::from_str("seekTime"))
                    .ok()
                    .and_then(|v| v.as_f64());
                if let Some(t) = t {
                    seek(&ctx, t);
                }
            }
            MediaAction::SeekBackward => {
                let offset = js_sys::Reflect::get(&details, &JsValue::from_str("seekOffset"))
                    .ok()
                    .and_then(|v| v.as_f64())
                    .unwrap_or(10.0);
                let now = ctx.player.get_untracked().time;
                seek(&ctx, now - offset);
            }
            MediaAction::SeekForward => {
                let offset = js_sys::Reflect::get(&details, &JsValue::from_str("seekOffset"))
                    .ok()
                    .and_then(|v| v.as_f64())
                    .unwrap_or(10.0);
                let now = ctx.player.get_untracked().time;
                seek(&ctx, now + offset);
            }
        });
        let cb_js: &JsValue = cb.as_ref().unchecked_ref();
        let args = js_sys::Array::of2(&JsValue::from_str(action), cb_js);
        let _ = js_sys::Reflect::apply(&set_handler, &session, &args);
        cb.forget();
    };
    register("play", MediaAction::Play, ctx.clone());
    register("pause", MediaAction::Pause, ctx.clone());
    register("stop", MediaAction::Stop, ctx.clone());
    register("previoustrack", MediaAction::Prev, ctx.clone());
    register("nexttrack", MediaAction::Next, ctx.clone());
    register("seekto", MediaAction::SeekTo, ctx.clone());
    register("seekbackward", MediaAction::SeekBackward, ctx.clone());
    register("seekforward", MediaAction::SeekForward, ctx.clone());
}

fn update_media_session(ctx: &AppCtx, track: &Track, playing: bool) {
    let Some(window) = web_sys::window() else {
        return;
    };
    let navigator = window.navigator();
    let session = js_sys::Reflect::get(&navigator, &JsValue::from_str("mediaSession"))
        .ok()
        .filter(|v| !v.is_undefined() && !v.is_null());
    let Some(session) = session else { return };
    let metadata = js_sys::Object::new();
    let set = |obj: &js_sys::Object, key: &str, value: &JsValue| {
        let _ = js_sys::Reflect::set(obj, &JsValue::from_str(key), value);
    };
    let cover = track.cover_or_default(512);
    let artwork_item = js_sys::Object::new();
    set(&artwork_item, "src", &JsValue::from_str(&cover));
    let artwork = js_sys::Array::of1(&artwork_item);
    set(&metadata, "title", &JsValue::from_str(&track.name));
    set(
        &metadata,
        "artist",
        &JsValue::from_str(&track.artist_names()),
    );
    set(&metadata, "album", &JsValue::from_str(&track.album_name()));
    let duration = track.duration_ms() as f64 / 1000.0;
    if duration > 0.0 {
        set(&metadata, "length", &JsValue::from_f64(duration));
    }
    set(&metadata, "artwork", &artwork);
    let _ = js_sys::Reflect::set(&session, &JsValue::from_str("metadata"), &metadata);
    let state = if playing { "playing" } else { "paused" };
    let _ = js_sys::Reflect::set(
        &session,
        &JsValue::from_str("playbackState"),
        &JsValue::from_str(state),
    );
    let player_state = ctx.player.get_untracked();
    let actual_duration = if player_state.duration > 0.0 {
        player_state.duration
    } else {
        duration
    };
    if actual_duration > 0.0 {
        let pos = js_sys::Object::new();
        set(&pos, "duration", &JsValue::from_f64(actual_duration));
        set(&pos, "playbackRate", &JsValue::from_f64(1.0));
        set(
            &pos,
            "position",
            &JsValue::from_f64(player_state.time.clamp(0.0, actual_duration)),
        );
        if let Ok(func) = js_sys::Reflect::get(&session, &JsValue::from_str("setPositionState"))
            && func.is_function()
        {
            if let Ok(func) = func.dyn_into::<js_sys::Function>() {
                let _ = js_sys::Reflect::apply(
                    &func,
                    &session,
                    &js_sys::Array::of1(&JsValue::from(pos)),
                );
            }
        }
    }
}

pub fn restore_player(ctx: &AppCtx) {
    let mut restored = false;
    if let Some(raw) = util::storage_get("player") {
        if let Ok(value) = serde_json::from_str::<serde_json::Value>(&raw) {
            if value.get("current").map(|c| !c.is_null()).unwrap_or(false) {
                if let Ok(mut ui) = serde_json::from_value::<crate::store::PlayerUi>(value) {
                    ui.playing = false;
                    ui.loading = false;
                    ctx.player.update(|p| *p = ui);
                    restored = true;
                }
            }
        }
    }
    if restored {
        let settings = ctx.settings.get_untracked();
        ctx.player.update(|p| {
            p.volume = settings.volume;
            p.enabled = true;
        });
        util::set_document_title(APP_NAME);
    }
}

fn save_player_state(ctx: &AppCtx) {
    let state = ctx.player.get_untracked();
    if let Ok(value) = serde_json::to_value(state) {
        util::storage_set_json("player", &value);
    }
}

/// Point the audio element at a playable URL and start it.
fn attach_source(ctx: &AppCtx, generation: u64, url: &str, autoplay: bool) {
    let Some(a) = audio() else {
        return;
    };
    a.set_src(url);
    a.set_volume(ctx.settings.get_untracked().volume.clamp(0.0, 1.0));
    a.set_muted(false);
    a.load();
    if !autoplay {
        ctx.player.update(|p| p.loading = false);
        return;
    }
    match a.play() {
        Ok(promise) => {
            let ctx = ctx.clone();
            spawn_local(async move {
                match JsFuture::from(promise).await {
                    Ok(_) => {
                        if is_current_generation(generation) {
                            ctx.player.update(|p| {
                                p.playing = true;
                                p.loading = false;
                            });
                            if let Some(t) = ctx.player.get_untracked().current {
                                update_media_session(&ctx, &t, true);
                            }
                        }
                    }
                    Err(_) => {
                        if is_current_generation(generation) {
                            ctx.player.update(|p| {
                                p.playing = false;
                                p.loading = false;
                            });
                        }
                    }
                }
            });
        }
        Err(_) => {
            ctx.player.update(|p| {
                p.playing = false;
                p.loading = false;
            });
            ctx.toast("无法开始播放，请检查音源");
        }
    }
}

/// The current track cannot be played: report it and move on, so a broken
/// track does not stall the queue.
fn fail_track(ctx: &AppCtx, generation: u64, message: String) {
    if !is_current_generation(generation) {
        return;
    }
    ctx.player.update(|p| {
        p.playing = false;
        p.loading = false;
    });
    ctx.toast(message);
    let ctx = ctx.clone();
    spawn_local(async move {
        TimeoutFuture::new(1200).await;
        if is_current_generation(generation) {
            if ctx.player.get_untracked().is_personal_fm {
                play_next_fm(&ctx);
            } else {
                play_next(&ctx, false);
            }
        }
    });
}

/// Start playing an already-resolved track.
pub fn start_track(ctx: &AppCtx, track: Track, autoplay: bool) {
    let generation = next_generation();
    ctx.player.update(|p| {
        p.current = Some(track.clone());
        p.playing = false;
        p.loading = true;
        p.time = 0.0;
        p.duration = track.duration_ms() as f64 / 1000.0;
        p.enabled = true;
        p.muted = false;
    });
    ctx.lyrics.set(crate::store::LyricState::default());
    save_player_state(ctx);
    update_media_session(ctx, &track, false);
    if autoplay {
        util::set_document_title(&format!(
            "{} · {} - {APP_NAME}",
            track.name,
            track.artist_names()
        ));
    } else {
        util::set_document_title(APP_NAME);
    }
    // Detach the previous track even if resolving this one fails.
    if let Some(a) = audio() {
        let _ = a.pause();
        let src = a.src();
        let _ = a.remove_attribute("src");
        a.load();
        if src.starts_with("blob:") {
            let _ = web_sys::Url::revoke_object_url(&src);
        }
    }
    crate::mse::close();

    let ctx = ctx.clone();
    spawn_local(async move {
        let id = track.id;

        // Prefer the local download cache; fall back to the network.
        let cached_audio = if ctx.settings.get_untracked().cache_enabled {
            cache::get_audio(id).await.unwrap_or(None)
        } else {
            None
        };
        if !is_current_generation(generation) {
            return;
        }
        // A missing login applies to the whole queue, not just this track.
        if cached_audio.is_none() && ctx.account_ready.get_untracked() && !ctx.can_play() {
            stop_playback(&ctx);
            ctx.toast("请先使用兼容播放或 Hi-Res 登录 TIDAL");
            return;
        }
        let has_cached_lyric = cached_audio.is_some();

        // Fetch lyric in parallel (best effort); downloaded songs read the
        // lyric that was stored alongside the audio.
        let lctx = ctx.clone();
        spawn_local(async move {
            let state = if has_cached_lyric {
                crate::downloads::lyric_from_download(id).await
            } else {
                api::fetch_lyric_full(id)
                    .await
                    .map(crate::downloads::lyric_state)
            };
            if let Ok(state) = state {
                if is_current_generation(generation) {
                    lctx.lyrics.set(state);
                }
            }
        });

        if let Some(bytes) = cached_audio {
            // Offline playback from the IndexedDB download cache.
            if !is_current_generation(generation) {
                return;
            }
            // Label the blob with the real container type (M4A / FLAC …)
            // from the download record.
            let format = cache::get_meta(id)
                .await
                .ok()
                .flatten()
                .map(|m| m.format)
                .unwrap_or_else(|| "M4A".to_string());
            if !is_current_generation(generation) {
                return;
            }
            let Some(object_url) = crate::downloads::audio_object_url_for(&bytes, &format) else {
                ctx.player.update(|p| {
                    p.playing = false;
                    p.loading = false;
                });
                ctx.toast("本地缓存读取失败");
                return;
            };
            attach_source(&ctx, generation, &object_url, autoplay);
            return;
        }

        let quality = ctx.settings.get_untracked().music_quality.clone();
        let mut playback = match api::fetch_playback(id, &quality).await {
            Ok(playback) => playback,
            Err(message) => {
                fail_track(
                    &ctx,
                    generation,
                    format!("无法播放 {}：{message}", track.name),
                );
                return;
            }
        };
        if !is_current_generation(generation) {
            return;
        }
        // Segmented streams need MediaSource; a browser without it gets
        // the plain AAC file instead.
        if playback.is_dash() && !crate::mse::supported(&playback) {
            if let Ok(high) = api::fetch_playback(id, "high").await {
                playback = high;
            }
            if !is_current_generation(generation) {
                return;
            }
            if playback.is_dash() && !crate::mse::supported(&playback) {
                fail_track(&ctx, generation, "浏览器不支持此音频格式".to_string());
                return;
            }
        }
        if playback.is_dash() {
            let name = track.name.clone();
            let ctx2 = ctx.clone();
            let name_for_open = name.clone();
            let opened = crate::mse::open(
                &playback,
                move || is_current_generation(generation),
                move |message| {
                    fail_track(
                        &ctx2,
                        generation,
                        format!("无法播放 {name_for_open}：{message}"),
                    )
                },
            );
            match opened {
                Ok(url) => attach_source(&ctx, generation, &url, autoplay),
                Err(message) => fail_track(&ctx, generation, format!("无法播放 {name}：{message}")),
            }
        } else if let Some(url) = playback.url {
            attach_source(&ctx, generation, &url, autoplay);
        } else {
            fail_track(&ctx, generation, format!("{} 暂无可用音源", track.name));
        }
    });
}

fn prepare_list(player: &mut crate::store::PlayerUi, ids: Vec<i64>, start: usize) {
    player.list = ids;
    player.index = start;
    rebuild_shuffle(player);
}

fn rebuild_shuffle(player: &mut crate::store::PlayerUi) {
    player.shuffled_index = 0;
    player.shuffled_positions.clear();
    player.shuffled_list.clear();
    if !player.shuffle || player.list.is_empty() {
        return;
    }
    // Shuffle positions so equal track IDs stay distinct, including the current one.
    let order = &mut player.shuffled_positions;
    order.extend(0..player.list.len());
    order.swap(0, player.index.min(player.list.len() - 1));
    for i in (2..order.len()).rev() {
        let j = 1 + (js_sys::Math::random() * i as f64) as usize;
        order.swap(i, j);
    }
    player
        .shuffled_list
        .extend(order.iter().map(|&i| player.list[i]));
}

/// Play a list of loaded tracks starting at `index`.
pub fn play_tracks(ctx: &AppCtx, tracks: Vec<Track>, index: usize, source: PlaylistSource) {
    let Some(track) = tracks.get(index).cloned() else {
        return;
    };
    let ids: Vec<i64> = tracks.iter().map(|t| t.id).collect();
    ctx.player.update(|p| {
        p.is_personal_fm = false;
        p.playlist_source = source;
        prepare_list(p, ids, index);
    });
    start_track(ctx, track, true);
}

/// Play a raw list of track IDs (e.g. from playlist.trackIds) starting at `start_id`.
pub fn play_ids(ctx: &AppCtx, ids: Vec<i64>, start_id: Option<i64>, source: PlaylistSource) {
    if ids.is_empty() {
        return;
    }
    let start = start_id
        .and_then(|id| ids.iter().position(|x| *x == id))
        .unwrap_or(0);
    play_ids_at(ctx, ids, start, source);
}

fn play_ids_at(ctx: &AppCtx, ids: Vec<i64>, start: usize, source: PlaylistSource) {
    ctx.player.update(|p| {
        p.is_personal_fm = false;
        p.playlist_source = source;
        prepare_list(p, ids, start);
    });
    play_current_from_list(ctx);
}

/// Play the track at the current active queue position (fetching details if needed).
fn play_current_from_list(ctx: &AppCtx) {
    let state = ctx.player.get_untracked();
    let list = state.active_list().to_vec();
    let idx = state.active_index();
    let Some(&id) = list.get(idx) else {
        return;
    };
    let existing = state.current.clone().filter(|t| t.id == id);
    if let Some(track) = existing {
        start_track(ctx, track, true);
        return;
    }
    let ctx2 = ctx.clone();
    spawn_local(async move {
        // Songs that were downloaded carry their track record in IndexedDB,
        // so the queue keeps advancing with no network at all.
        if let Ok(Some(meta)) = cache::get_meta(id).await
            && meta.track.id != 0
        {
            let still_same = {
                let p = ctx2.player.get_untracked();
                p.active_list().get(p.active_index()).copied() == Some(id)
            };
            if still_same {
                start_track(&ctx2, meta.track, true);
            }
            return;
        }
        match api::fetch_songs_detail(&[id]).await {
            Ok(mut tracks) if !tracks.is_empty() => {
                let track = tracks.remove(0);
                let still_same = {
                    let p = ctx2.player.get_untracked();
                    p.active_list().get(p.active_index()).copied() == Some(id)
                };
                if still_same {
                    start_track(&ctx2, track, true);
                }
            }
            Ok(_) => ctx2.toast("歌曲不存在"),
            Err(e) => ctx2.toast(format!("获取歌曲详情失败：{e}")),
        }
    });
}

pub fn play_playlist(
    ctx: &AppCtx,
    id: &str,
    selection: Option<(i64, Option<i64>)>,
    liked_path: bool,
) {
    let ctx = ctx.clone();
    let id = id.to_string();
    let epoch = ctx.session_epoch.get_untracked();
    spawn_local(async move {
        let result = api::playlist_queue(&id, selection).await;
        if ctx.session_epoch.get_untracked() != epoch {
            return;
        }
        match result {
            Ok((ids, start)) => {
                let source = PlaylistSource {
                    kind: "playlist".to_string(),
                    path: if liked_path {
                        "/library/liked-songs".to_string()
                    } else {
                        format!("/playlist/{id}")
                    },
                    id,
                };
                if ids.is_empty() {
                    ctx.toast("歌单中还没有歌曲");
                } else {
                    play_ids_at(&ctx, ids, start, source);
                }
            }
            Err(e) => ctx.toast(format!("播放歌单失败：{e}")),
        }
    });
}

pub fn play_album(ctx: &AppCtx, id: i64, track_id: Option<i64>) {
    let ctx = ctx.clone();
    spawn_local(async move {
        match api::fetch_album(id).await {
            Ok(album) => {
                let ids: Vec<i64> = album.songs.iter().map(|t| t.id).collect();
                let source = PlaylistSource {
                    kind: "album".to_string(),
                    id: album.id.to_string(),
                    path: format!("/album/{}", album.id),
                };
                if let Some(tid) = track_id {
                    play_ids(&ctx, ids, Some(tid), source);
                } else {
                    play_ids(&ctx, ids, None, source);
                }
            }
            Err(e) => ctx.toast(format!("播放专辑失败：{e}")),
        }
    });
}

pub fn play_artist(ctx: &AppCtx, id: i64, track_id: Option<i64>) {
    let ctx = ctx.clone();
    spawn_local(async move {
        match api::fetch_artist_top_tracks(id, 0, 100).await {
            Ok((songs, _)) => {
                let ids: Vec<i64> = songs.iter().map(|t| t.id).collect();
                let source = PlaylistSource {
                    kind: "artist".to_string(),
                    id: id.to_string(),
                    path: format!("/artist/{id}"),
                };
                if let Some(tid) = track_id {
                    play_ids(&ctx, ids, Some(tid), source);
                } else {
                    play_ids(&ctx, ids, None, source);
                }
            }
            Err(e) => ctx.toast(format!("播放歌手歌曲失败：{e}")),
        }
    });
}

pub fn play_daily(ctx: &AppCtx) {
    let tracks = ctx.daily_tracks.get_untracked();
    if tracks.is_empty() {
        if let Some(error) = ctx.daily_error.get_untracked() {
            ctx.toast(error);
        } else if ctx.daily_loaded.get_untracked() {
            ctx.toast("今天暂无每日推荐");
        } else {
            ctx.load_daily_tracks();
            ctx.toast("每日推荐加载中");
        }
        return;
    }
    play_tracks(ctx, tracks, 0, daily_source());
}

fn daily_source() -> PlaylistSource {
    PlaylistSource {
        kind: "url".to_string(),
        id: "daily".to_string(),
        path: "/daily".to_string(),
    }
}

/// "Heart mode": a radio built from a track of the playlist.
pub fn play_intelligence_list(ctx: &AppCtx, playlist_id: &str) {
    if !ctx.can_play() {
        ctx.toast("此操作需要登录 TIDAL 帐号");
        return;
    }
    let ctx = ctx.clone();
    let playlist_id = playlist_id.to_string();
    let epoch = ctx.session_epoch.get_untracked();
    spawn_local(async move {
        let Ok(ids) = api::playlist_track_ids(&playlist_id).await else {
            ctx.toast("获取歌单失败");
            return;
        };
        if ids.is_empty() {
            ctx.toast("歌单为空");
            return;
        }
        let pick = ids[(js_sys::Math::random() * ids.len() as f64) as usize % ids.len()];
        let radio = api::fetch_track_radio(pick).await;
        if !ctx.session_active(epoch) {
            return;
        }
        match radio {
            Ok(tracks) if !tracks.is_empty() => {
                let ids: Vec<Track> = tracks;
                let source = PlaylistSource {
                    kind: "playlist".to_string(),
                    id: playlist_id.clone(),
                    path: format!("/playlist/{playlist_id}"),
                };
                play_tracks(&ctx, ids, 0, source);
            }
            _ => ctx.toast("获取心动模式失败"),
        }
    });
}

fn replay_current(ctx: &AppCtx) {
    if let Some(a) = audio() {
        a.set_current_time(0.0);
    }
    ctx.player.update(|p| p.time = 0.0);
    resume(ctx);
}

fn stop_playback(ctx: &AppCtx) {
    if let Some(a) = audio() {
        let _ = a.pause();
    }
    ctx.player.update(|p| {
        p.playing = false;
        p.loading = false;
    });
}

pub fn play_next(ctx: &AppCtx, user_initiated: bool) {
    let state = ctx.player.get_untracked();
    if state.is_personal_fm {
        play_next_fm(ctx);
        return;
    }
    if !state.play_next_list.is_empty() {
        let mut next_id = 0;
        ctx.player.update(|p| {
            if !p.play_next_list.is_empty() {
                next_id = p.play_next_list.remove(0);
            }
        });
        if next_id != 0 {
            let ctx2 = ctx.clone();
            spawn_local(async move {
                match api::fetch_songs_detail(&[next_id]).await {
                    Ok(mut tracks) if !tracks.is_empty() => {
                        start_track(&ctx2, tracks.remove(0), true);
                    }
                    _ => ctx2.toast("无法播放队列中的歌曲"),
                }
            });
            return;
        }
    }
    if state.repeat_mode == RepeatMode::One && !user_initiated {
        replay_current(ctx);
        return;
    }
    let list = state.active_list().to_vec();
    if list.is_empty() {
        return;
    }
    let current = state.active_index();
    let next: isize = if state.reversed {
        current as isize - 1
    } else {
        current as isize + 1
    };
    let next_idx = if next < 0 {
        if state.repeat_mode == RepeatMode::On {
            Some(list.len() - 1)
        } else {
            None
        }
    } else if next as usize >= list.len() {
        if state.repeat_mode == RepeatMode::On {
            Some(0)
        } else {
            None
        }
    } else {
        Some(next as usize)
    };
    let Some(next_idx) = next_idx else {
        stop_playback(ctx);
        return;
    };
    ctx.player.update(|p| p.set_active_index(next_idx));
    play_current_from_list(ctx);
}

pub fn play_prev(ctx: &AppCtx) {
    let state = ctx.player.get_untracked();
    if state.is_personal_fm {
        return;
    }
    let list = state.active_list().to_vec();
    if list.is_empty() {
        return;
    }
    let current = state.active_index();
    let prev: isize = if state.reversed {
        current as isize + 1
    } else {
        current as isize - 1
    };
    let prev_idx = if prev < 0 {
        if state.repeat_mode == RepeatMode::On {
            Some(list.len() - 1)
        } else {
            None
        }
    } else if prev as usize >= list.len() {
        if state.repeat_mode == RepeatMode::On {
            Some(0)
        } else {
            None
        }
    } else {
        Some(prev as usize)
    };
    let Some(prev_idx) = prev_idx else {
        return;
    };
    ctx.player.update(|p| p.set_active_index(prev_idx));
    play_current_from_list(ctx);
}

/// The same ID can occur in both queues and more than once in either.
pub fn play_queued_track(ctx: &AppCtx, id: i64, index: usize, inserted: bool) {
    let state = ctx.player.get_untracked();
    if inserted {
        if state.play_next_list.get(index) != Some(&id) {
            return;
        }
        ctx.player.update(|p| {
            p.play_next_list.remove(index);
            p.is_personal_fm = false;
        });
        let ctx2 = ctx.clone();
        spawn_local(async move {
            match api::fetch_songs_detail(&[id]).await {
                Ok(mut tracks) if !tracks.is_empty() => {
                    start_track(&ctx2, tracks.remove(0), true);
                }
                _ => ctx2.toast("无法播放队列中的歌曲"),
            }
        });
    } else {
        if state.active_list().get(index) != Some(&id) {
            return;
        }
        ctx.player.update(|p| p.set_active_index(index));
        play_current_from_list(ctx);
    }
}

pub fn pause(ctx: &AppCtx) {
    if let Some(a) = audio() {
        let _ = a.pause();
    }
    ctx.player.update(|p| p.playing = false);
    util::set_document_title(APP_NAME);
    if let Some(track) = ctx.player.get_untracked().current {
        update_media_session(ctx, &track, false);
    }
}

pub fn resume(ctx: &AppCtx) {
    let Some(a) = audio() else {
        return;
    };
    if a.src().is_empty() {
        if let Some(track) = ctx.player.get_untracked().current {
            start_track(ctx, track, true);
        }
        return;
    }
    let _ = a.set_volume(ctx.settings.get_untracked().volume.clamp(0.0, 1.0));
    match a.play() {
        Ok(promise) => {
            let ctx = ctx.clone();
            spawn_local(async move {
                if JsFuture::from(promise).await.is_ok() {
                    ctx.player.update(|p| {
                        p.playing = true;
                        p.enabled = true;
                    });
                    if let Some(track) = ctx.player.get_untracked().current {
                        util::set_document_title(&format!(
                            "{} · {} - {APP_NAME}",
                            track.name,
                            track.artist_names()
                        ));
                        update_media_session(&ctx, &track, true);
                    }
                }
            });
        }
        Err(_) => ctx.toast("播放失败"),
    }
}

pub fn toggle_play(ctx: &AppCtx) {
    let state = ctx.player.get_untracked();
    if state.current.is_none() {
        return;
    }
    if state.playing {
        pause(ctx);
    } else {
        resume(ctx);
    }
}

pub fn seek(ctx: &AppCtx, seconds: f64) {
    if let Some(a) = audio() {
        let clamped = seconds.max(0.0);
        a.set_current_time(clamped);
        ctx.player.update(|p| p.time = clamped);
    }
}

pub fn set_volume(ctx: &AppCtx, volume: f64) {
    let v = volume.clamp(0.0, 1.0);
    if let Some(a) = audio() {
        a.set_volume(v);
        a.set_muted(false);
    }
    ctx.player.update(|p| {
        p.volume = v;
        p.muted = false;
        if v > 0.0 {
            p.volume_before_mute = v;
        }
    });
}

pub fn toggle_mute(ctx: &AppCtx) {
    let state = ctx.player.get_untracked();
    let new_volume = if state.volume == 0.0 {
        if state.volume_before_mute > 0.0 {
            state.volume_before_mute
        } else {
            1.0
        }
    } else {
        0.0
    };
    if let Some(a) = audio() {
        a.set_volume(new_volume);
    }
    ctx.player.update(|p| {
        if new_volume == 0.0 && p.volume > 0.0 {
            p.volume_before_mute = p.volume;
        }
        p.volume = new_volume;
        p.muted = new_volume == 0.0;
    });
}

pub fn cycle_repeat(ctx: &AppCtx) {
    let next = ctx.player.get_untracked().repeat_mode.next();
    ctx.player.update(|p| p.repeat_mode = next);
}

pub fn switch_shuffle(ctx: &AppCtx) {
    ctx.player.update(|p| {
        p.shuffle = !p.shuffle;
        rebuild_shuffle(p);
    });
}

pub fn switch_reversed(ctx: &AppCtx) {
    ctx.player.update(|p| p.reversed = !p.reversed);
}

pub fn toggle_like(ctx: &AppCtx, id: i64) {
    if id == 0 {
        return;
    }
    if !ctx.is_logged_in() {
        ctx.toast("此操作需要登录 TIDAL 帐号");
        return;
    }
    let epoch = ctx.session_epoch.get_untracked();
    let was_liked = ctx.is_liked(id);
    let ctx = *ctx;
    let set_liked = move |liked: bool| {
        ctx.liked.update(|l| {
            l.song_ids.retain(|x| *x != id);
            l.ids.tracks.retain(|x| *x != id);
            if liked {
                l.song_ids.push(id);
                l.ids.tracks.push(id);
            }
        });
    };
    set_liked(!was_liked);
    let ctx2 = ctx.clone();
    spawn_local(async move {
        let result = api::like_song(id, !was_liked).await;
        if !ctx2.session_active(epoch) {
            return;
        }
        if let Err(e) = result {
            set_liked(was_liked);
            ctx2.toast(format!("操作失败：{e}"));
        } else {
            ctx2.toast(if was_liked {
                "已从喜欢的音乐中删除"
            } else {
                "已添加到我喜欢的音乐"
            });
            ctx2.reload_bump.update(|n| *n += 1);
        }
    });
}

fn ensure_fm_tracks(ctx: &AppCtx, play: bool) {
    let ctx = *ctx;
    let epoch = ctx.session_epoch.get_untracked();
    if !ctx.session_active(epoch) || (!play && FM_LOADING.with(|f| f.get() == Some(epoch))) {
        return;
    }
    FM_LOADING.with(|f| f.set(Some(epoch)));
    spawn_local(async move {
        let result = api::fetch_personal_fm().await;
        if !ctx.session_active(epoch) {
            return;
        }
        FM_LOADING.with(|f| f.set(None));
        if let Ok(tracks) = result {
            ctx.personal_fm.update(|list| {
                for track in tracks {
                    if !list.iter().any(|x| x.id == track.id) {
                        list.push(track);
                    }
                }
            });
        }
        if play {
            if ctx.personal_fm.with_untracked(Vec::is_empty) {
                ctx.toast("获取私人 FM 失败");
            } else {
                play_personal_fm(&ctx);
            }
        }
    });
}

/// Start (or toggle) personal FM using the FMCard's current track.
pub fn play_personal_fm(ctx: &AppCtx) {
    if ctx.personal_fm.with_untracked(Vec::is_empty) {
        ensure_fm_tracks(ctx, true);
        return;
    }
    let state = ctx.player.get_untracked();
    let fm_track = ctx.personal_fm.get_untracked()[0].clone();
    if state.is_personal_fm && state.current.as_ref().map(|t| t.id) == Some(fm_track.id) {
        toggle_play(ctx);
        return;
    }
    ctx.player.update(|p| {
        p.is_personal_fm = true;
        p.playlist_source = PlaylistSource::default();
        p.repeat_mode = RepeatMode::Off;
    });
    start_track(ctx, fm_track, true);
}

pub fn play_next_fm(ctx: &AppCtx) {
    let tracks = ctx.personal_fm.get_untracked();
    let ctx = ctx.clone();
    if tracks.len() < 2 {
        ctx.personal_fm.set(Vec::new());
        ensure_fm_tracks(&ctx, true);
        return;
    }
    let next = tracks[1].clone();
    let short_id = next.id;
    ctx.personal_fm.update(|list| {
        if !list.is_empty() {
            list.remove(0);
        }
    });
    // If the same track is still queued next, avoid infinite loop.
    let still_same = ctx.player.get_untracked().current.as_ref().map(|t| t.id) == Some(short_id);
    if !still_same {
        ctx.player.update(|p| p.is_personal_fm = true);
        start_track(&ctx, next, true);
    }
    ensure_fm_tracks(&ctx, false);
}

/// Skip the FM track; TIDAL has no "trash", the list just moves on.
pub fn move_to_fm_trash(ctx: &AppCtx) {
    play_next_fm(ctx);
}

pub fn add_to_play_next(ctx: &AppCtx, id: i64) {
    if id != 0 {
        ctx.player.update(|p| p.play_next_list.push(id));
        ctx.toast("已添加到播放队列");
    }
}

pub fn play_now(ctx: &AppCtx, track: Track) {
    let state = ctx.player.get_untracked();
    if state.current.is_none() && state.list.is_empty() {
        let id = track.id.to_string();
        play_tracks(
            ctx,
            vec![track],
            0,
            PlaylistSource {
                kind: "artist".to_string(),
                id,
                path: String::new(),
            },
        );
        return;
    }
    ctx.player.update(|p| {
        p.is_personal_fm = false;
        p.play_next_list.push(track.id);
    });
    play_next(ctx, true);
}

pub fn remove_play_next(ctx: &AppCtx, index: usize) {
    ctx.player.update(|p| {
        if index < p.play_next_list.len() {
            p.play_next_list.remove(index);
        }
    });
}

pub fn clear_play_next(ctx: &AppCtx) {
    ctx.player.update(|p| p.play_next_list.clear());
}

/// Spawn the periodic progress sync loop.
pub fn spawn_ticker(ctx: AppCtx) {
    spawn_local(async move {
        loop {
            TimeoutFuture::new(250).await;
            if let Some(a) = audio() {
                let state = ctx.player.get_untracked();
                if state.current.is_some() {
                    let time = a.current_time();
                    let duration = a.duration();
                    if state.playing {
                        ctx.player.update(|p| {
                            p.time = if time.is_finite() { time } else { 0.0 };
                            if duration.is_finite() && duration > 0.0 {
                                p.duration = duration;
                            }
                        });
                    }
                }
            }
        }
    });
}
