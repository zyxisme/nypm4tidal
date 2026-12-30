//! Download orchestration: fetch audio + cover + lyrics + metadata and put
//! everything into the IndexedDB download cache (`cache.rs`).

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::pin::pin;
use std::sync::atomic::{AtomicU64, Ordering};

use futures::channel::oneshot;
use futures::future::{Either, select};
use futures::stream::{FuturesUnordered, StreamExt};
use gloo_timers::future::TimeoutFuture;
use leptos::prelude::*;
use leptos::task::spawn_local;
use wasm_bindgen::JsCast;
use wasm_bindgen::JsValue;
use wasm_bindgen_futures::JsFuture;
use web_sys::{AbortSignal, Request, Response};

use crate::api;
use crate::cache::{self, SongMeta};
use crate::store::AppCtx;

static DOWNLOAD_SEQ: AtomicU64 = AtomicU64::new(1);

/// A song currently being downloaded (or waiting to be).
#[derive(Clone, Debug, PartialEq)]
pub struct DownloadTask {
    pub id: u64,
    pub song_id: i64,
    pub name: String,
    pub artists: String,
    /// 0–100 progress; audio download dominates the range (10–95).
    pub progress: u8,
    /// False while fetching metadata / cover / lyrics.
    pub audio_started: bool,
    pub error: Option<String>,
}

impl DownloadTask {
    pub fn progress_text(&self) -> String {
        let stage = match self.progress {
            0..=9 => "正在准备",
            10..=79 => "正在下载音频",
            80..=94 => "正在获取歌词和图片",
            95..=99 => "正在保存到本机",
            _ => "已保存",
        };
        if self.artists.is_empty() {
            format!("{stage} · {}%", self.progress)
        } else {
            format!("{stage} · {}% · {}", self.progress, self.artists)
        }
    }

    fn to_persisted(&self, owner: &str) -> cache::PersistedTask {
        cache::PersistedTask {
            song_id: self.song_id,
            name: self.name.clone(),
            artists: self.artists.clone(),
            progress: self.progress,
            error: self.error.clone(),
            updated_at: api::now_ms(),
            owner: owner.to_string(),
        }
    }
}

fn next_task_id() -> u64 {
    DOWNLOAD_SEQ.fetch_add(1, Ordering::Relaxed)
}

thread_local! {
    /// Identifies this tab. Persisted tasks carry it so another tab can tell
    /// whether the owner is still running.
    static TAB_ID: RefCell<String> = RefCell::new(String::new());
    static LYRIC_BACKFILL: RefCell<Option<web_sys::AbortController>> = const { RefCell::new(None) };
    static CLEAR_EPOCH: Cell<u64> = const { Cell::new(0) };
    /// Abort handles of running downloads, by song id.
    static RUNNING: RefCell<HashMap<i64, web_sys::AbortController>> = RefCell::new(HashMap::new());
}

fn tab_id() -> String {
    TAB_ID.with(|slot| {
        let mut slot = slot.borrow_mut();
        if slot.is_empty() {
            let a = (js_sys::Math::random() * 4294967296.0).floor() as u32;
            let b = (js_sys::Math::random() * 4294967296.0).floor() as u32;
            *slot = format!("{a:08x}{b:08x}");
        }
        slot.clone()
    })
}

/// Download failure kinds the UI treats differently.
#[derive(Debug, Clone, PartialEq)]
pub enum DownloadError {
    /// The user cancelled, or the tab went away.
    Cancelled,
    Other(String),
}

impl std::fmt::Display for DownloadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Cancelled => write!(f, "已取消"),
            Self::Other(message) => write!(f, "{message}"),
        }
    }
}
// Allow the server's eight-second lyric lookup to finish, but never wait for
// each optional provider/image in series. Audio uses an idle, not total, limit.
const EXTRAS_MS: u32 = 10_000;
const AUDIO_IDLE_MS: u32 = 60_000;

/// Each sequential network stage owns its own controller. Expiring it must
/// neither cancel the whole download nor let a late response resume the task.
async fn network_stage<T>(
    cancel: &AbortSignal,
    timeout_ms: u32,
    work: impl AsyncFnOnce(&AbortSignal, &Cell<u64>) -> T,
) -> Result<T, DownloadError> {
    if cancel.aborted() {
        return Err(DownloadError::Cancelled);
    }
    let controller = web_sys::AbortController::new()
        .map_err(|_| DownloadError::Other("无法创建下载请求".into()))?;
    let signal = controller.signal();
    let last_activity = Cell::new(api::now_ms());
    let idle = async {
        loop {
            let elapsed = api::now_ms().saturating_sub(last_activity.get());
            if elapsed >= u64::from(timeout_ms) {
                break;
            }
            TimeoutFuture::new(timeout_ms - elapsed as u32).await;
        }
    };
    let cancelled = JsFuture::from(js_sys::Promise::new(&mut |resolve, _| {
        cancel.set_onabort(Some(&resolve));
    }));
    let work = pin!(work(&signal, &last_activity));
    let idle = pin!(idle);
    let result = select(work, select(idle, cancelled)).await;
    cancel.set_onabort(None);
    match result {
        Either::Left((value, _)) => Ok(value),
        Either::Right(_) => {
            controller.abort();
            if cancel.aborted() {
                Err(DownloadError::Cancelled)
            } else {
                Err(DownloadError::Other("下载超时，请重试".into()))
            }
        }
    }
}

/// Fetch a binary resource and read the body as a stream so `on_progress`
/// can report how many bytes have arrived; the whole file is held in memory
/// before it is written to IDB. Audio comes same-origin through the media
/// proxy, TIDAL's image CDN allows any origin.
async fn fetch_binary(
    url: &str,
    signal: Option<&web_sys::AbortSignal>,
    mut on_progress: impl FnMut(u64, Option<u64>),
) -> Result<Vec<u8>, DownloadError> {
    let window = web_sys::window().ok_or_else(|| DownloadError::Other("无窗口对象".to_string()))?;
    let init = web_sys::RequestInit::new();
    init.set_signal(signal);
    let request = Request::new_with_str_and_init(url, &init)
        .map_err(|e| DownloadError::Other(format!("{e:?}")))?;
    let response_value = match JsFuture::from(window.fetch_with_request(&request)).await {
        Ok(value) => value,
        Err(e) => return Err(fetch_error(e, signal)),
    };
    let response: Response = response_value
        .dyn_into()
        .map_err(|_| DownloadError::Other("响应转换失败".to_string()))?;
    if !response.ok() {
        return Err(DownloadError::Other(format!(
            "下载失败 (HTTP {})",
            response.status()
        )));
    }
    let total = match response.headers().get("content-length") {
        Ok(Some(v)) => v.trim().parse::<u64>().ok(),
        _ => None,
    };
    let Some(body) = response.body() else {
        return Err(DownloadError::Other("下载失败：响应没有内容".to_string()));
    };
    let reader = body.get_reader();
    let mut out: Vec<u8> = Vec::new();
    on_progress(0, total);
    loop {
        let read = reader
            .dyn_ref::<web_sys::ReadableStreamDefaultReader>()
            .map_or_else(
                || js_sys::Promise::reject(&js_sys::Error::new("无法读取下载流")),
                |r| r.read(),
            );
        let chunk = match JsFuture::from(read).await {
            Ok(chunk) => chunk,
            Err(e) => return Err(fetch_error(e, signal)),
        };
        let done = js_sys::Reflect::get(&chunk, &JsValue::from_str("done"))
            .ok()
            .and_then(|v| v.as_bool())
            .unwrap_or(true);
        if done {
            break;
        }
        let value = js_sys::Reflect::get(&chunk, &JsValue::from_str("value"))
            .map_err(|e| DownloadError::Other(format!("下载中断: {e:?}")))?;
        let bytes = js_sys::Uint8Array::new(&value);
        let start = out.len();
        out.resize(start + bytes.length() as usize, 0);
        bytes.copy_to(&mut out[start..]);
        on_progress(out.len() as u64, total);
    }
    Ok(out)
}

/// The audio of a track as one byte string: the file itself, or for a DASH
/// stream the init segment followed by every media segment, which together
/// are a complete fragmented MP4. `on_progress` gets the fraction done.
async fn fetch_audio(
    playback: &api::Playback,
    signal: Option<&web_sys::AbortSignal>,
    mut on_progress: impl FnMut(f64),
) -> Result<Vec<u8>, DownloadError> {
    if let Some(url) = playback.url.as_deref().filter(|_| !playback.is_dash()) {
        return fetch_binary(url, signal, |received, total| {
            let fraction = match total {
                Some(total) if total > 0 => received as f64 / total as f64,
                // Unknown length: creep forward with a soft cap.
                _ => (received as f64 / 60_000_000.0).min(0.85),
            };
            on_progress(fraction);
        })
        .await;
    }
    let init = playback.init.clone().unwrap_or_default();
    let count = (playback.segments.len() + 1).max(1) as f64;
    let mut out = fetch_binary(&init, signal, |_, _| {}).await?;
    // Segments of one stream are about the same size; the first one that
    // arrived is the yardstick for the ones that follow.
    let mut yardstick = 0u64;
    on_progress(1.0 / count);
    for (index, segment) in playback.segments.iter().enumerate() {
        let bytes = fetch_binary(&segment.url, signal, |received, total| {
            let expected = total.filter(|total| *total > 0).or(if yardstick > 0 {
                Some(yardstick)
            } else {
                None
            });
            let part = expected
                .map(|expected| (received as f64 / expected as f64).min(1.0))
                .unwrap_or(0.0);
            on_progress((index as f64 + 1.0 + part) / count);
        })
        .await?;
        yardstick = bytes.len() as u64;
        out.extend_from_slice(&bytes);
    }
    on_progress(1.0);
    Ok(out)
}

/// Classify a rejected fetch as a cancellation when the abort signal fired.
fn fetch_error(e: JsValue, signal: Option<&web_sys::AbortSignal>) -> DownloadError {
    if signal.as_ref().is_some_and(|s| s.aborted()) {
        DownloadError::Cancelled
    } else {
        DownloadError::Other(format!("网络错误: {e:?}"))
    }
}

/// Fetch side resources (covers, avatars). Failures are not fatal to the
/// download, so they surface as `None`.
async fn fetch_optional(url: &str, signal: Option<&web_sys::AbortSignal>) -> Option<Vec<u8>> {
    if url.is_empty() {
        return None;
    }
    fetch_binary(url, signal, |_, _| {}).await.ok()
}

fn fallback_track(id: i64, name: &str, artists: &str) -> shared::Track {
    let artist_name = artists.split('/').next().unwrap_or("").trim().to_string();
    shared::Track {
        id,
        name: name.to_string(),
        artists: if artist_name.is_empty() {
            Vec::new()
        } else {
            vec![shared::Artist {
                name: artist_name,
                ..Default::default()
            }]
        },
        ..Default::default()
    }
}

/// MIME type for playing back a stored file, by its container.
fn audio_mime(format: &str) -> &'static str {
    match format.to_uppercase().as_str() {
        "FLAC" => "audio/flac",
        "AAC" | "M4A" | "MP4" => "audio/mp4",
        "MP3" => "audio/mpeg",
        _ => "audio/mp4",
    }
}

/// Look up the current track object from the player / queue state so the
/// download list can show its title immediately.
async fn lookup_meta(ctx: &AppCtx, song_id: i64, cancel: &AbortSignal) -> Option<shared::Track> {
    let player = ctx.player.get_untracked();
    if let Some(current) = player.current.clone().filter(|t| t.id == song_id) {
        return Some(current);
    }
    network_stage(cancel, EXTRAS_MS, async |signal, _| {
        api::fetch_songs_detail_with_signal(&[song_id], Some(signal)).await
    })
    .await
    .ok()?
    .ok()?
    .into_iter()
    .next()
}

async fn has_download(song_id: i64) -> bool {
    matches!(
        (cache::get_meta(song_id).await, cache::get_audio(song_id).await),
        (Ok(Some(_)), Ok(Some(bytes))) if !bytes.is_empty()
    )
}

/// Update the in-memory task list and mirror the change to IndexedDB so the
/// task survives a reload. `persist == false` skips the write while progress
/// is streaming (it would hammer the database); the record is written at the
/// meaningful state changes and periodically.
fn sync_task(ctx: &AppCtx, task_id: u64, persist: bool, f: impl FnOnce(&mut DownloadTask)) {
    let owner = tab_id();
    let mut snapshot: Option<cache::PersistedTask> = None;
    ctx.download_tasks.update(|list| {
        if let Some(t) = list.iter_mut().find(|t| t.id == task_id) {
            f(t);
            if persist {
                snapshot = Some(t.to_persisted(&owner));
            }
        }
    });
    if let Some(task) = snapshot {
        leptos::task::spawn_local(async move {
            let _ = cache::put_task(&task).await;
        });
    }
}

/// The scheduler owns the slot and controller until task cleanup finishes.
async fn download_song(
    ctx: &AppCtx,
    song_id: i64,
    abort: web_sys::AbortController,
) -> DownloadOutcome {
    let tasks = ctx.download_tasks;
    let task_id = next_task_id();
    let owner = tab_id();

    if has_download(song_id).await {
        return DownloadOutcome::Skipped;
    }
    let track_hint = lookup_meta(ctx, song_id, &abort.signal()).await;
    if abort.signal().aborted() {
        return DownloadOutcome::Cancelled;
    }
    let (name, artists) = track_hint
        .as_ref()
        .map(|t| (t.name.clone(), t.artist_names()))
        .unwrap_or_else(|| ("正在获取歌曲信息…".to_string(), String::new()));
    let initial = DownloadTask {
        id: task_id,
        song_id,
        name: name.clone(),
        artists: artists.clone(),
        progress: 5,
        audio_started: false,
        error: None,
    };
    tasks.update(|list| {
        list.retain(|t| t.song_id != song_id);
        list.push(initial.clone());
    });
    let _ = cache::put_task(&initial.to_persisted(&owner)).await;

    let result = perform_download(ctx, song_id, task_id, &name, &artists, track_hint, &abort).await;
    let result = if abort.signal().aborted() && result.is_err() {
        Err(DownloadError::Cancelled)
    } else {
        result
    };
    match result {
        Ok(()) => {
            tasks.update(|list| {
                if let Some(t) = list.iter_mut().find(|t| t.id == task_id) {
                    t.progress = 100;
                }
            });
            let _ = cache::remove_task(song_id).await;
            // Keep the 100% entry briefly so the user sees completion.
            leptos::task::spawn_local(async move {
                gloo_timers::future::TimeoutFuture::new(1200).await;
                tasks.update(|list| list.retain(|t| t.id != task_id));
            });
            COVER_MISS.with(|m| m.borrow_mut().clear());
            ctx.refresh_downloaded_ids();
            DownloadOutcome::Downloaded
        }
        // A cancellation is not a failure to retry, so it leaves no task.
        Err(DownloadError::Cancelled) => {
            let _ = cache::remove_task(song_id).await;
            tasks.update(|list| list.retain(|t| t.id != task_id));
            DownloadOutcome::Cancelled
        }
        Err(e) => {
            let mut failed = initial;
            failed.error = Some(e.to_string());
            let _ = cache::put_task(&failed.to_persisted(&owner)).await;
            tasks.update(|list| {
                if let Some(t) = list.iter_mut().find(|t| t.id == task_id) {
                    t.error = failed.error;
                }
            });
            DownloadOutcome::Failed(e.to_string())
        }
    }
}

async fn perform_download(
    ctx: &AppCtx,
    song_id: i64,
    task_id: u64,
    name: &str,
    artists: &str,
    track_hint: Option<shared::Track>,
    abort: &web_sys::AbortController,
) -> Result<(), DownloadError> {
    let signal = abort.signal();
    if signal.aborted() {
        return Err(DownloadError::Cancelled);
    }
    let quality = ctx.settings.get_untracked().download_quality.clone();
    let (playback, audio) = network_stage(&signal, AUDIO_IDLE_MS, async |request, activity| {
        let playback = api::fetch_playback_with_signal(song_id, &quality, Some(request))
            .await
            .map_err(DownloadError::Other)?;
        activity.set(api::now_ms());
        sync_task(ctx, task_id, true, |t| {
            t.audio_started = true;
            t.progress = 10;
        });
        let mut last_progress = 10;
        let audio = fetch_audio(&playback, Some(request), |fraction| {
            activity.set(api::now_ms());
            // A length estimate is not EOF. Reserve 80% for completed audio.
            let percent = (10.0 + fraction.clamp(0.0, 1.0) * 70.0).min(79.0) as u8;
            if percent > last_progress {
                last_progress = percent;
                sync_task(ctx, task_id, false, |t| t.progress = percent);
            }
        })
        .await?;
        Ok::<_, DownloadError>((playback, audio))
    })
    .await??;
    let audio_len = audio.len() as u64;
    if audio_len == 0 {
        return Err(DownloadError::Other("下载到空文件".to_string()));
    }
    if signal.aborted() {
        return Err(DownloadError::Cancelled);
    }
    sync_task(ctx, task_id, true, |t| t.progress = 80);

    // 2. Side resources. None of these is fatal: a song whose cover could
    //    not be fetched is still a complete download.
    let track: shared::Track = track_hint.unwrap_or_else(|| fallback_track(song_id, name, artists));
    let album_id = track.album_id();
    let mut lyrics = cache::CachedLyrics::default();
    let mut versions = Vec::new();
    let mut album_info = None;
    let mut cover_bytes = None;
    // Keep each completed result even if another branch never returns.
    // Dropping the pending futures on timeout also handles non-cooperative fetches.
    let _ = network_stage(&signal, EXTRAS_MS, async |request, _| {
        futures::join!(
            fetch_missing_lyrics(song_id, &lyrics, &mut versions, request),
            async {
                album_info = fetch_album_info(album_id, request).await;
            },
            async {
                cover_bytes = fetch_cover(&track, request).await;
            },
            download_artist_images(&track, Some(request)),
        );
    })
    .await;
    if signal.aborted() {
        return Err(DownloadError::Cancelled);
    }
    sync_task(ctx, task_id, true, |t| t.progress = 95);

    // 3. Commit everything to IDB. Downloads never expire and are never
    //    evicted automatically; only the user removes them.
    let meta = SongMeta {
        id: song_id,
        name: if track.name.is_empty() {
            name.to_string()
        } else {
            track.name.clone()
        },
        artists: if track.artist_names().is_empty() {
            artists.to_string()
        } else {
            track.artist_names()
        },
        album: track.album_name(),
        album_id,
        quality: playback.audio_quality.clone(),
        bit_depth: playback.bit_depth.and_then(|v| u32::try_from(v).ok()),
        sample_rate: playback.sample_rate.and_then(|v| u32::try_from(v).ok()),
        size: audio_len,
        format: playback.format().to_uppercase(),
        downloaded_at: api::now_ms(),
        artist_ids: track.artist_ids(),
        track,
        album_info,
    };
    let mut has_lyrics = false;
    for version in versions {
        has_lyrics |= lyrics.insert(version);
    }
    let saved = has_lyrics.then_some(&lyrics);
    if let Err(e) = cache::put_download(&audio, &meta, saved, Some(&signal)).await {
        return Err(DownloadError::Other(format!("写入下载缓存失败：{e}")));
    }
    if !signal.aborted()
        && let Some(bytes) = cover_bytes
    {
        // The audio transaction already committed; a blocked image store
        // must not keep the task at 95%.
        let _ = select(
            pin!(cache::put_cover(album_id, &bytes)),
            TimeoutFuture::new(2000),
        )
        .await;
    }
    Ok(())
}

/// Album record for the album page when opened offline. Returns `None` when
/// the album id is unknown or the request failed; the download still
/// succeeds without it.
async fn fetch_album_info(album_id: i64, signal: &AbortSignal) -> Option<shared::Album> {
    if album_id == 0 {
        return None;
    }
    match api::fetch_album_with_signal(album_id, Some(signal)).await {
        Ok(mut album) => {
            // The full album record includes its whole track list; drop it
            // because every song of the album is not necessarily downloaded
            // and it bloats every download record.
            album.songs = Vec::new();
            Some(album)
        }
        Err(_) => None,
    }
}

async fn fetch_cover(track: &shared::Track, signal: &AbortSignal) -> Option<Vec<u8>> {
    let full = track.album_ref().map(|a| a.cover(1280)).unwrap_or_default();
    if let Some(bytes) = fetch_optional(&full, Some(signal)).await {
        return Some(bytes);
    }
    fetch_optional(&track.cover(640), Some(signal)).await
}

/// Download every artist avatar that is not stored yet.
async fn download_artist_images(track: &shared::Track, signal: Option<&web_sys::AbortSignal>) {
    for artist in track.artist_refs() {
        if artist.id == 0 {
            continue;
        }
        let key = cache::artist_image_key(artist.id);
        if matches!(cache::get_image(&key).await, Ok(Some(_))) {
            continue;
        }
        let url = artist.image(512);
        let mut bytes = fetch_optional(&url, signal).await;
        if bytes.is_none()
            && let Some(smaller) = shared::smaller_image_url(&url)
        {
            bytes = fetch_optional(&smaller, signal).await;
        }
        if let Some(bytes) = bytes {
            let _ = cache::put_image(&key, &bytes).await;
        }
    }
}

// ---------- cached playback / lyric helpers ----------

/// Turn cached audio bytes into a playable object URL. The MIME type is
/// derived from the stored container so FLAC files are not mislabelled.
pub fn audio_object_url_for(bytes: &[u8], format: &str) -> Option<String> {
    let parts = js_sys::Array::new();
    parts.push(js_sys::Uint8Array::from(bytes).as_ref());
    let blob_options = web_sys::BlobPropertyBag::new();
    blob_options.set_type(audio_mime(format));
    let blob = web_sys::Blob::new_with_u8_array_sequence_and_options(&parts, &blob_options).ok()?;
    web_sys::Url::create_object_url_with_blob(&blob).ok()
}

#[derive(Debug, PartialEq)]
enum DownloadOutcome {
    Downloaded,
    /// Already stored; nothing was done.
    Skipped,
    Busy,
    Cancelled,
    Failed(String),
}

pub struct QueuedDownload {
    song_id: i64,
    done: oneshot::Sender<DownloadOutcome>,
}

pub fn is_queued(ctx: &AppCtx, song_id: i64) -> bool {
    ctx.download_queue
        .with(|queue| queue.iter().any(|job| job.song_id == song_id))
}

pub fn queue_label(ctx: &AppCtx) -> String {
    let count = ctx.download_queue.with(|q| q.len());
    if count == 0 {
        String::new()
    } else {
        format!(" · {count} 首排队中")
    }
}

/// Raising the limit starts waiting jobs immediately. Lowering it lets the
/// existing transfers finish without interrupting or restarting any of them.
pub fn watch_concurrency(ctx: AppCtx) {
    Effect::watch(
        move || ctx.settings.with(|s| s.download_concurrency),
        move |limit, previous, _| {
            if previous.is_some_and(|old| limit > old) {
                pump_queue(ctx);
            }
        },
        false,
    );
}

fn pump_queue(ctx: AppCtx) {
    let limit = ctx
        .settings
        .with_untracked(|s| usize::from(s.download_concurrency));
    let mut slots = RUNNING.with_borrow(|running| limit.saturating_sub(running.len()));
    if slots == 0 || ctx.download_queue.with_untracked(|q| q.is_empty()) {
        return;
    }

    ctx.download_queue.update(|queue| {
        while slots > 0 {
            let Some(QueuedDownload { song_id, done }) = queue.pop_front() else {
                break;
            };
            let Ok(abort) = web_sys::AbortController::new() else {
                let _ = done.send(DownloadOutcome::Failed("无法创建下载任务".into()));
                continue;
            };
            slots -= 1;
            // Reserve the song and its slot before the first asynchronous step.
            RUNNING.with_borrow_mut(|running| running.insert(song_id, abort.clone()));
            spawn_local(async move {
                let outcome = download_song(&ctx, song_id, abort).await;
                RUNNING.with_borrow_mut(|running| running.remove(&song_id));
                let _ = done.send(outcome);
                pump_queue(ctx);
            });
        }
    });
}

/// Every entry point shares this tab's FIFO. Only dispatched jobs fetch data
/// and get persisted; dropping a waiting job notifies its batch of cancellation.
async fn download_many(ctx: &AppCtx, ids: &[i64]) -> Vec<DownloadOutcome> {
    let mut outcomes = Vec::with_capacity(ids.len());
    let mut waiting = Vec::new();
    let mut busy: HashSet<_> = RUNNING.with_borrow(|running| running.keys().copied().collect());
    ctx.download_queue.update(|queue| {
        busy.extend(queue.iter().map(|job| job.song_id));
        for &song_id in ids {
            if ctx.is_downloaded(song_id) {
                outcomes.push(DownloadOutcome::Skipped);
            } else if !busy.insert(song_id) {
                outcomes.push(DownloadOutcome::Busy);
            } else {
                let (done, result) = oneshot::channel();
                queue.push_back(QueuedDownload { song_id, done });
                waiting.push(result);
            }
        }
    });
    pump_queue(*ctx);
    for result in waiting {
        outcomes.push(result.await.unwrap_or(DownloadOutcome::Cancelled));
    }
    outcomes
}

pub fn start_download(ctx: &AppCtx, song_id: i64) {
    let ctx = *ctx;
    leptos::task::spawn_local(async move {
        match download_many(&ctx, &[song_id]).await.pop() {
            Some(DownloadOutcome::Downloaded) => ctx.toast("歌曲已下载，可离线播放"),
            Some(DownloadOutcome::Failed(reason)) => ctx.toast(format!("下载失败：{reason}")),
            Some(DownloadOutcome::Busy) => ctx.toast("歌曲已在下载队列中"),
            _ => {}
        }
    });
}

/// Cancel only the selected job; completion of a running job frees its slot.
pub fn cancel_download(ctx: &AppCtx, song_id: i64) {
    let ctx = *ctx;
    let controller = RUNNING.with(|map| map.borrow().get(&song_id).cloned());
    match controller {
        Some(controller) => {
            controller.abort();
        }
        None => {
            ctx.download_queue
                .update(|queue| queue.retain(|job| job.song_id != song_id));
            leptos::task::spawn_local(async move {
                let _ = cache::remove_task(song_id).await;
                ctx.download_tasks
                    .update(|list| list.retain(|t| t.song_id != song_id));
            });
        }
    }
}

/// A dispatched retry replaces the previous task in the same store.
pub fn retry_download(ctx: &AppCtx, song_id: i64) {
    start_download(ctx, song_id);
}

/// Outcome of the startup recovery pass.
#[derive(Debug, Default, Clone, Copy)]
pub struct RecoverySummary {
    pub resumed: usize,
    pub failed: usize,
}

/// Called once at startup: turn tasks left in IndexedDB by a previous page
/// load (closed tab, crash, reload) into visible entries again.
///
/// A task that has an error stays as a retryable failed entry. A task with no
/// error was interrupted mid-download: it is shown as failed with a clear
/// reason so the user can retry with one click, instead of silently
/// resuming a fetch that may be stale.
pub async fn recover_tasks(ctx: &AppCtx) -> RecoverySummary {
    let tasks = match cache::list_tasks().await {
        Ok(tasks) => tasks,
        Err(_) => return RecoverySummary::default(),
    };
    let mut summary = RecoverySummary::default();
    for task in tasks {
        if ctx.is_downloaded(task.song_id) {
            let _ = cache::remove_task(task.song_id).await;
            continue;
        }
        summary.resumed += 1;
        if task.error.is_some() {
            summary.failed += 1;
        }
        let song_id = task.song_id;
        let error = task
            .error
            .clone()
            .unwrap_or_else(|| "下载被中断".to_string());
        let audio_started = task.progress >= 10;
        let progress = task.progress;
        let name = task.name.clone();
        let artists = task.artists.clone();
        ctx.download_tasks.update(|list| {
            if list.iter().any(|t| t.song_id == song_id) {
                return;
            }
            list.push(DownloadTask {
                id: next_task_id(),
                song_id,
                name,
                artists,
                progress,
                audio_started,
                error: Some(error.clone()),
            });
        });
        if task.error.is_none() {
            let _ = cache::put_task(&cache::PersistedTask {
                error: Some("下载被中断".to_string()),
                updated_at: api::now_ms(),
                ..task
            })
            .await;
        }
    }
    summary
}

/// Human summary for a batch download, e.g. `已下载 3 首，跳过 2 首，失败 1 首`.
fn batch_summary(outcomes: &[DownloadOutcome]) -> String {
    let downloaded = outcomes
        .iter()
        .filter(|o| **o == DownloadOutcome::Downloaded)
        .count();
    // A song that is already stored or being downloaded elsewhere is
    // skipped either way; both must show up so the counts add up.
    let skipped = outcomes
        .iter()
        .filter(|o| {
            matches!(
                o,
                DownloadOutcome::Skipped | DownloadOutcome::Busy | DownloadOutcome::Cancelled
            )
        })
        .count();
    let failed = outcomes
        .iter()
        .filter(|o| matches!(o, DownloadOutcome::Failed(_)))
        .count();
    let mut parts = Vec::new();
    if downloaded > 0 {
        parts.push(format!("已下载 {downloaded} 首"));
    }
    if skipped > 0 {
        parts.push(format!("跳过 {skipped} 首"));
    }
    if failed > 0 {
        parts.push(format!("失败 {failed} 首"));
    }
    if parts.is_empty() {
        return "没有需要下载的歌曲".to_string();
    }
    parts.join("，")
}

/// Remove downloaded songs from the cache, then drop every cover and artist
/// avatar no remaining download refers to.
pub fn remove_downloads(ctx: &AppCtx, song_ids: Vec<i64>) {
    let ctx = *ctx;
    leptos::task::spawn_local(async move {
        ctx.download_queue
            .update(|queue| queue.retain(|job| !song_ids.contains(&job.song_id)));
        RUNNING.with(|map| {
            let map = map.borrow();
            for id in &song_ids {
                if let Some(controller) = map.get(id) {
                    controller.abort();
                }
            }
        });
        let mut metas: Vec<cache::SongMeta> = Vec::new();
        for id in &song_ids {
            if let Ok(Some(meta)) = cache::get_meta(*id).await {
                metas.push(meta);
            }
        }
        let mut removed = 0usize;
        for id in &song_ids {
            match cache::remove_download(*id).await {
                Ok(()) => removed += 1,
                Err(e) => ctx.toast(format!("删除失败：{e}")),
            }
        }
        // Covers and avatars are shared between songs; only drop the ones no
        // remaining download refers to.
        if let Ok(remaining) = cache::list_downloads().await {
            let touched_albums: HashSet<i64> = metas
                .iter()
                .map(|m| m.album_id)
                .filter(|a| *a != 0)
                .collect();
            let touched_artists: HashSet<i64> = metas
                .iter()
                .flat_map(|m| m.artist_ids.iter().copied())
                .filter(|a| *a != 0)
                .collect();
            for album_id in touched_albums {
                if remaining.iter().any(|m| m.album_id == album_id) {
                    continue;
                }
                let _ = cache::remove_cover(album_id).await;
                forget_local_cover(album_id);
            }
            for artist_id in touched_artists {
                if remaining.iter().any(|m| {
                    m.artist_ids.contains(&artist_id) || m.track.artist_ids().contains(&artist_id)
                }) {
                    continue;
                }
                let _ = cache::remove_image(&cache::artist_image_key(artist_id)).await;
                forget_local_artist_image(artist_id);
            }
        }
        ctx.download_tasks
            .update(|list| list.retain(|t| !song_ids.contains(&t.song_id)));
        ctx.refresh_downloaded_ids();
        if removed > 0 {
            ctx.toast(if removed == 1 {
                "已删除下载".to_string()
            } else {
                format!("已删除 {removed} 首下载")
            });
        }
    });
}

/// Remove one downloaded song from the cache.
pub fn remove_download(ctx: &AppCtx, song_id: i64) {
    remove_downloads(ctx, vec![song_id]);
}

/// Ask the user before deleting one downloaded song (upstream confirm style).
pub fn confirm_remove_download(name: &str) -> bool {
    let message = if name.trim().is_empty() {
        "确定要删除这首已下载的歌曲吗？".to_string()
    } else {
        format!("确定要删除已下载的歌曲 {name}？")
    };
    web_sys::window()
        .and_then(|w| w.confirm_with_message(&message).ok())
        .unwrap_or(false)
}

/// Delete every downloaded song.
pub fn clear_downloads(ctx: &AppCtx) {
    LYRIC_BACKFILL.with_borrow(|active| {
        if let Some(controller) = active {
            controller.abort();
        }
    });
    CLEAR_EPOCH.with(|v| v.set(v.get().wrapping_add(1)));
    let ctx = *ctx;
    ctx.download_queue.update(|queue| queue.clear());
    RUNNING.with_borrow(|running| {
        for controller in running.values() {
            controller.abort();
        }
    });
    leptos::task::spawn_local(async move {
        match cache::clear_all().await {
            Ok(()) => {
                forget_all_local_images();
                COVER_MISS.with(|m| m.borrow_mut().clear());
                ctx.download_tasks.update(|list| list.clear());
                ctx.refresh_downloaded_ids();
                ctx.toast("已清空所有下载");
            }
            Err(e) => ctx.toast(format!("清空失败：{e}")),
        }
    });
}

/// Auto is a selection policy, not a provider. Keep results outside the
/// future so a slow provider cannot discard faster replies at the deadline.
async fn fetch_missing_lyrics(
    id: i64,
    saved: &cache::CachedLyrics,
    versions: &mut Vec<shared::LyricPayload>,
    signal: &AbortSignal,
) {
    let mut requests = saved
        .missing()
        .map(|source| async move {
            let payload = api::fetch_lyric_full_with_signal(id, source, Some(signal)).await;
            (source, payload)
        })
        .collect::<FuturesUnordered<_>>();
    while let Some((source, reply)) = requests.next().await {
        if let Ok(payload) = reply
            && payload.source == Some(source)
            && payload.lrc.is_some()
        {
            versions.push(payload);
        }
    }
}

async fn backfill_song(id: i64, signal: &AbortSignal) -> Result<(usize, bool), String> {
    let saved = cache::get_lyric(id).await?.unwrap_or_default();
    let missing = saved.missing().count();
    if missing == 0 {
        return Ok((0, false));
    }
    let mut versions = Vec::new();
    let _ = network_stage(signal, EXTRAS_MS, async |request, _| {
        fetch_missing_lyrics(id, &saved, &mut versions, request).await;
    })
    .await;
    if versions.is_empty() || signal.aborted() {
        return Ok((0, true));
    }
    let added = cache::merge_lyrics(id, versions, signal).await?;
    Ok((added, added < missing))
}

/// Process one song at a time, with at most one request per missing provider.
/// The job belongs to the tab, not the lifetime of the settings page.
pub fn backfill_lyrics(ctx: AppCtx, ids: Vec<i64>) {
    if ids.is_empty() || ctx.lyric_backfill.get_untracked().is_some() {
        return;
    }
    if !window().navigator().on_line() {
        ctx.toast("请联网后再补下歌词");
        return;
    }
    let Ok(controller) = web_sys::AbortController::new() else {
        ctx.toast("无法开始补下歌词");
        return;
    };
    let signal = controller.signal();
    LYRIC_BACKFILL.with_borrow_mut(|active| *active = Some(controller));
    let total = ids.len();
    ctx.lyric_backfill.set(Some((0, total)));
    spawn_local(async move {
        let (mut added, mut incomplete, mut failed) = (0, 0, 0);
        for (index, id) in ids.into_iter().enumerate() {
            if signal.aborted() || !window().navigator().on_line() {
                break;
            }
            match backfill_song(id, &signal).await {
                Ok((count, missing)) => {
                    added += count;
                    incomplete += usize::from(missing);
                }
                Err(_) => failed += 1,
            }
            ctx.lyric_backfill.set(Some((index + 1, total)));
        }
        LYRIC_BACKFILL.with_borrow_mut(|active| *active = None);
        ctx.lyric_backfill.set(None);
        if !signal.aborted() {
            if added > 0 {
                ctx.refresh_downloaded_ids();
            }
            if !window().navigator().on_line() {
                ctx.toast(format!("网络已断开，已补下 {added} 份歌词"));
            } else if failed > 0 {
                ctx.toast(format!("已补下 {added} 份歌词，{failed} 首读写失败"));
            } else if incomplete > 0 {
                ctx.toast(format!(
                    "已补下 {added} 份歌词，{incomplete} 首仍有未获取的来源"
                ));
            } else if added == 0 {
                ctx.toast("已下载歌曲的歌词来源已齐全");
            } else {
                ctx.toast(format!("已补齐全部来源，新增 {added} 份歌词"));
            }
        }
    });
}

/// 按来源逐一查找。优先本地时，同一来源命中缓存便无需联网；离线只查本地。
pub async fn playback_lyrics(
    id: i64,
    priority: shared::lyrics::LyricPriority,
    use_cache: bool,
    cancel: &AbortSignal,
) -> Result<shared::LyricPayload, ()> {
    let saved = if use_cache {
        cache::get_lyric(id).await.ok().flatten()
    } else {
        None
    };
    let mut failed = false;
    for source in priority {
        if cancel.aborted() {
            return Err(());
        }
        if let Some(payload) = saved.as_ref().and_then(|lyrics| lyrics.get(source)) {
            return Ok(payload.clone());
        }
        if !window().navigator().on_line() {
            continue;
        }
        let reply = network_stage(cancel, EXTRAS_MS, async |signal, _| {
            api::fetch_lyric_full_with_signal(id, source, Some(signal)).await
        })
        .await;
        match reply {
            Ok(Ok(payload)) if payload.source == Some(source) && payload.has_lyrics() => {
                return Ok(payload);
            }
            Ok(Ok(_)) => {}
            _ => failed = true,
        }
    }
    if failed {
        Err(())
    } else {
        Ok(shared::LyricPayload::default())
    }
}

// ---------- local cover art ----------

thread_local! {
    /// album id -> `blob:` URL for covers that were stored by a download.
    /// Object URLs are valid for the lifetime of the document, so one is
    /// created per album and reused.
    static COVER_URLS: RefCell<HashMap<i64, String>> = RefCell::new(HashMap::new());
    /// album ids known NOT to have a local cover (avoids repeated IDB reads).
    static COVER_MISS: RefCell<HashSet<i64>> = RefCell::new(HashSet::new());
}

/// Resolve a cover image source, preferring the copy stored in IndexedDB by a
/// download. `network` is what the page would use online. The signal settles
/// asynchronously: it starts as `network` and flips to the blob URL once the
/// local cover has been read.
pub fn local_cover_source(album_id: i64, network: String) -> Memo<String> {
    let local = local_cover_url(album_id);
    Memo::new(move |_| local.get().unwrap_or_else(|| network.clone()))
}

/// Share one local lookup between artwork variants with different network sizes.
pub(crate) fn local_cover_url(album_id: i64) -> ReadSignal<Option<String>> {
    let (local, set_local) = signal(None::<String>);
    let cached = COVER_URLS.with(|m| m.borrow().get(&album_id).cloned());
    match cached {
        Some(url) => set_local.set(Some(url)),
        None if album_id != 0 && !COVER_MISS.with(|m| m.borrow().contains(&album_id)) => {
            leptos::task::spawn_local(async move {
                let bytes = cache::get_cover(album_id).await.ok().flatten();
                let url = bytes
                    .as_deref()
                    .and_then(cover_object_url)
                    .filter(|u| !u.is_empty());
                match url {
                    Some(url) => {
                        COVER_URLS.with(|m| m.borrow_mut().insert(album_id, url.clone()));
                        set_local.set(Some(url));
                    }
                    None => {
                        COVER_MISS.with(|m| {
                            m.borrow_mut().insert(album_id);
                        });
                    }
                }
            });
        }
        None => {}
    }
    local
}

/// Drop the cached blob URL for an album (called when its cover is deleted).
pub fn forget_local_cover(album_id: i64) {
    COVER_MISS.with(|m| m.borrow_mut().remove(&album_id));
    if let Some(url) = COVER_URLS.with(|m| m.borrow_mut().remove(&album_id)) {
        let _ = web_sys::Url::revoke_object_url(&url);
    }
}

fn cover_object_url(bytes: &[u8]) -> Option<String> {
    let parts = js_sys::Array::new();
    parts.push(js_sys::Uint8Array::from(bytes).as_ref());
    let options = web_sys::BlobPropertyBag::new();
    options.set_type("image/jpeg");
    let blob = web_sys::Blob::new_with_u8_array_sequence_and_options(&parts, &options).ok()?;
    web_sys::Url::create_object_url_with_blob(&blob).ok()
}

// ---------- local artist images ----------

thread_local! {
    /// artist id -> `blob:` URL for avatars stored by a download.
    static ARTIST_IMAGE_URLS: RefCell<HashMap<i64, String>> = RefCell::new(HashMap::new());
    /// artist ids known NOT to have a local avatar.
    static ARTIST_IMAGE_MISS: RefCell<HashSet<i64>> = RefCell::new(HashSet::new());
}

/// Resolve an artist avatar, preferring the copy stored by a download.
/// Behaves like [`local_cover_source`].
pub fn local_artist_image_source(artist_id: i64, network: String) -> Memo<String> {
    let local = RwSignal::new(None::<String>);
    let cached = ARTIST_IMAGE_URLS.with(|m| m.borrow().get(&artist_id).cloned());
    match cached {
        Some(url) => local.set(Some(url)),
        None if artist_id != 0 && !ARTIST_IMAGE_MISS.with(|m| m.borrow().contains(&artist_id)) => {
            leptos::task::spawn_local(async move {
                let bytes = cache::get_image(&cache::artist_image_key(artist_id))
                    .await
                    .ok()
                    .flatten();
                let url = bytes
                    .as_deref()
                    .and_then(cover_object_url)
                    .filter(|u| !u.is_empty());
                match url {
                    Some(url) => {
                        ARTIST_IMAGE_URLS.with(|m| m.borrow_mut().insert(artist_id, url.clone()));
                        local.set(Some(url));
                    }
                    None => {
                        ARTIST_IMAGE_MISS.with(|m| m.borrow_mut().insert(artist_id));
                    }
                }
            });
        }
        None => {}
    }
    Memo::new(move |_| local.get().unwrap_or_else(|| network.clone()))
}

/// Drop the cached blob URL for an artist avatar.
pub fn forget_local_artist_image(artist_id: i64) {
    ARTIST_IMAGE_MISS.with(|m| m.borrow_mut().remove(&artist_id));
    if let Some(url) = ARTIST_IMAGE_URLS.with(|m| m.borrow_mut().remove(&artist_id)) {
        let _ = web_sys::Url::revoke_object_url(&url);
    }
}

/// Drop every cached cover and avatar blob URL (after "clear all").
pub fn forget_all_local_images() {
    COVER_MISS.with(|m| m.borrow_mut().clear());
    ARTIST_IMAGE_MISS.with(|m| m.borrow_mut().clear());
    let covers: Vec<String> = COVER_URLS.with(|m| m.borrow_mut().drain().map(|(_, u)| u).collect());
    let avatars: Vec<String> =
        ARTIST_IMAGE_URLS.with(|m| m.borrow_mut().drain().map(|(_, u)| u).collect());
    for url in covers.into_iter().chain(avatars) {
        let _ = web_sys::Url::revoke_object_url(&url);
    }
}

/// "Download all" for a playlist or album. Confirms the count first, then
/// queues every song (the whole playlist, including tracks that are not
/// loaded on the page yet) and reports a summary when done.
pub fn download_playlist(ctx: &AppCtx, playlist_id: &str) {
    let ctx = *ctx;
    let playlist_id = playlist_id.to_string();
    let epoch = CLEAR_EPOCH.with(Cell::get);
    spawn_local(async move {
        let mut ids = match api::playlist_track_ids(&playlist_id).await {
            Ok(ids) => ids,
            Err(e) => {
                ctx.toast(format!("获取歌单失败：{e}"));
                return;
            }
        };
        download_batch(&ctx, &mut ids, "歌单", epoch).await;
    });
}

/// [`download_playlist`] for an album.
pub fn download_album(ctx: &AppCtx, album_id: i64) {
    let ctx = *ctx;
    let epoch = CLEAR_EPOCH.with(Cell::get);
    spawn_local(async move {
        let album = match api::fetch_album(album_id).await {
            Ok(album) => album,
            Err(e) => {
                ctx.toast(format!("获取专辑失败：{e}"));
                return;
            }
        };
        let mut ids: Vec<i64> = album.songs.iter().map(|t| t.id).collect();
        download_batch(&ctx, &mut ids, "专辑", epoch).await;
    });
}

async fn download_batch(ctx: &AppCtx, ids: &mut Vec<i64>, kind: &str, epoch: u64) {
    let mut seen = HashSet::new();
    ids.retain(|id| *id > 0 && seen.insert(*id));
    if CLEAR_EPOCH.with(Cell::get) != epoch
        || !confirm_batch(ctx, ids, kind).await
        || CLEAR_EPOCH.with(Cell::get) != epoch
    {
        return;
    }
    let outcomes = download_many(ctx, ids).await;
    if CLEAR_EPOCH.with(Cell::get) == epoch {
        ctx.toast(batch_summary(&outcomes));
    }
}

/// Ask before queuing a batch. Returns false when there is nothing new.
///
/// Reads IndexedDB rather than the in-memory index: a download that finished
/// a moment ago may not be reflected in the index yet, and the confirmation
/// must agree with what the batch will actually skip.
async fn confirm_batch(ctx: &AppCtx, ids: &[i64], kind: &str) -> bool {
    let stored: HashSet<i64> = cache::list_downloads()
        .await
        .map(|list| list.into_iter().map(|m| m.id).collect())
        .unwrap_or_default();
    // Bring the index in line so the batch skips these without refetching.
    ctx.downloaded_ids.set({
        let mut all: Vec<i64> = stored.iter().copied().collect();
        all.sort_unstable();
        all
    });
    let new_count = ids.iter().filter(|id| !stored.contains(id)).count();
    if new_count == 0 {
        ctx.toast("这些歌曲都已下载");
        return false;
    }
    let total = ids.len();
    let message = if new_count == total {
        format!("确定要下载这{kind}里的 {total} 首歌曲吗？")
    } else {
        format!(
            "确定要下载这{kind}里的 {total} 首歌曲吗（其中 {} 首已下载，将跳过）？",
            total - new_count
        )
    };
    web_sys::window()
        .and_then(|w| w.confirm_with_message(&message).ok())
        .unwrap_or(false)
}

/// Keep the local origin with the resolved list, so even a 503 while online
/// does not make an offline album depend on a second network request.
pub(crate) async fn load_album(id: i64) -> Result<(shared::Album, bool), String> {
    let error = match api::fetch_album(id).await {
        Ok(album) => return Ok((album, false)),
        Err(error) => error,
    };
    let mut downloads = crate::cache::list_downloads().await?;
    downloads.retain(|m| m.album_id == id);
    let mut album = downloads
        .iter_mut()
        .find_map(|m| m.album_info.take())
        .ok_or(error)?;
    album.songs = downloads.into_iter().map(|m| m.track).collect();
    album
        .songs
        .sort_by_key(|t| (t.disc(), t.track_number.unwrap_or(i64::MAX)));
    Ok((album, true))
}
