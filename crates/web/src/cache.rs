//! Client-side "download" cache backed by IndexedDB.
//!
//! Stores audio files plus song metadata, lyrics and cover art so playback
//! works offline and does not re-hit TIDAL. The database name is a fixed
//! constant (`nypm4tidal`) with no build version baked in: app upgrades do
//! not delete user downloads, mirroring native client behaviour.
//!
//! The service worker only evicts its own Cache Storage (`nypm4tidal-shell-*`)
//! on activate; IndexedDB is a separate storage area and is never touched.

use std::cell::RefCell;
use std::pin::pin;
use std::rc::Rc;

use futures::future::{Either, select};
use gloo_timers::future::TimeoutFuture;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use shared::{LyricPayload, LyricSource};
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;
use web_sys::IdbTransactionMode;

pub const DB_NAME: &str = "nypm4tidal";
/// Bumped only for schema migrations; never to invalidate downloads.
pub const DB_VERSION: u32 = 1;
/// Object store holding raw audio bytes keyed by song id.
pub const STORE_AUDIO: &str = "audio";
/// Object store holding [`SongMeta`] JSON keyed by song id.
pub const STORE_META: &str = "meta";
/// Object store holding lyric JSON keyed by song id.
pub const STORE_LYRICS: &str = "lyrics";
/// Object store holding cover image bytes keyed by album id.
pub const STORE_COVERS: &str = "covers";
/// Object store holding unfinished download tasks keyed by song id.
pub const STORE_TASKS: &str = "tasks";
/// Object store holding other images (artist avatars) keyed by image key.
pub const STORE_IMAGES: &str = "images";

const ALL_STORES: [&str; 6] = [
    STORE_AUDIO,
    STORE_META,
    STORE_LYRICS,
    STORE_COVERS,
    STORE_TASKS,
    STORE_IMAGES,
];

/// Upper bound for one stored image. Full-size album art is a few hundred
/// KiB; anything larger is rejected and the thumbnail is used instead.
const MAX_IMAGE_BYTES: usize = 4 * 1024 * 1024;
/// Descriptive metadata stored alongside each download.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SongMeta {
    pub id: i64,
    pub name: String,
    pub artists: String,
    pub album: String,
    pub album_id: i64,
    /// Quality as the download list shows it: `FLAC`, `Hi-Res`, `AAC 320k`.
    pub quality: String,
    /// Bit depth and sample rate in Hz of lossless downloads.
    #[serde(default)]
    pub bit_depth: Option<u32>,
    #[serde(default)]
    pub sample_rate: Option<u32>,
    pub size: u64,
    /// Container: `FLAC` (one FLAC file) or `M4A` (AAC, and the segmented
    /// FLAC / Hi-Res streams, which are fragmented MP4).
    pub format: String,
    /// Epoch milliseconds when the download completed.
    pub downloaded_at: u64,
    /// Artist ids in credit order, so the download list can link to artists
    /// even when `track` is a minimal rebuilt record.
    #[serde(default)]
    pub artist_ids: Vec<i64>,
    /// Full track record so the download list can be rebuilt with no network
    /// access (title, artists, album, duration, cover URL).
    #[serde(default)]
    pub track: shared::Track,
    /// Album details captured at download time (release date, description,
    /// label) so the album page can be opened offline.
    #[serde(default)]
    pub album_info: Option<shared::Album>,
}

impl SongMeta {
    /// Human readable size, e.g. `8.3 MB`.
    pub fn size_human(&self) -> String {
        human_bytes(self.size)
    }

    /// Track duration as `m:ss`; `--:--` for records that never stored it.
    pub fn duration_human(&self) -> String {
        let ms = self.track.duration_ms();
        if ms > 0 {
            shared::format_duration(ms)
        } else {
            "--:--".to_string()
        }
    }

    pub fn quality_detail(&self) -> String {
        let label = if self.quality.is_empty() {
            &self.format
        } else {
            &self.quality
        };
        shared::audio_quality_detail(
            Some(label),
            self.bit_depth.map(i64::from),
            self.sample_rate.map(i64::from),
        )
    }

    /// Local date/time of the download, e.g. `2026-12-19 14:03`.
    pub fn downloaded_at_human(&self) -> String {
        crate::util::format_datetime_ms(self.downloaded_at as i64)
    }
}

pub fn human_bytes(bytes: u64) -> String {
    let kb = bytes as f64 / 1024.0;
    if kb < 1024.0 {
        return format!("{kb:.1} KB");
    }
    let mb = kb / 1024.0;
    if mb < 1024.0 {
        format!("{mb:.1} MB")
    } else {
        format!("{:.2} GB", mb / 1024.0)
    }
}

fn err(e: JsValue) -> String {
    let text = js_sys::Error::unchecked_from_js(e)
        .to_string()
        .as_string()
        .unwrap_or_default();
    if text.is_empty() {
        "IndexedDB 操作失败".to_string()
    } else {
        text
    }
}

// ---------- low-level helpers ----------

thread_local! {
    /// Memoized open database per page load.
    static DB: RefCell<Option<Rc<web_sys::IdbDatabase>>> = const { RefCell::new(None) };
    /// The open request currently in flight. Startup calls into the cache
    /// from several places at once; without this each caller would open its
    /// own connection and all but one would leak (a leaked connection can
    /// never be closed, so it would block upgrades from other tabs).
    static OPENING: RefCell<Option<web_sys::IdbOpenDbRequest>> = const { RefCell::new(None) };
}

/// Drop the memoized connection (used after clearing everything).
pub fn close_db() {
    DB.with(|slot| {
        if let Some(db) = slot.borrow_mut().take() {
            db.close();
        }
    });
}

/// Bridge an `IDBRequest` (or `IDBOpenDBRequest`) to a future.
///
/// `IDBRequest` is not a real thenable: `Promise.resolve(request)` settles
/// immediately, so `success` / `error` events have to be bridged manually.
/// `Closure::once_into_js` hands ownership of the handler to the JS side, so
/// no Rust value has to outlive this call.
fn request_promise<R>(request: &R) -> js_sys::Promise
where
    R: wasm_bindgen::JsCast + Clone + 'static,
{
    let req = request.clone();
    let mut resolve_slot: Option<js_sys::Function> = None;
    let mut reject_slot: Option<js_sys::Function> = None;
    let promise = js_sys::Promise::new(&mut |resolve, reject| {
        resolve_slot = Some(resolve);
        reject_slot = Some(reject);
    });
    let (Some(resolve), Some(reject)) = (resolve_slot, reject_slot) else {
        return js_sys::Promise::reject(&js_sys::Error::new("promise init failed"));
    };

    let req_success = req.clone();
    let on_success = wasm_bindgen::closure::Closure::<dyn FnMut(web_sys::Event)>::once_into_js(
        move |_event: web_sys::Event| {
            let value = req_success
                .dyn_ref::<web_sys::IdbRequest>()
                .map(|r| r.result().unwrap_or(JsValue::UNDEFINED))
                .unwrap_or(JsValue::UNDEFINED);
            resolve.call1(&JsValue::NULL, &value).ok();
        },
    );
    let on_error = wasm_bindgen::closure::Closure::<dyn FnMut(web_sys::Event)>::once_into_js(
        move |_event: web_sys::Event| {
            let message = req
                .dyn_ref::<web_sys::IdbRequest>()
                .and_then(|r| r.error().ok().flatten())
                .map(|e| e.message())
                .filter(|m| !m.is_empty())
                .unwrap_or_else(|| "IndexedDB 操作失败".to_string());
            reject
                .call1(&JsValue::NULL, &js_sys::Error::new(&message).into())
                .ok();
        },
    );
    if let Some(target) = request.dyn_ref::<web_sys::EventTarget>() {
        let _ = target.add_event_listener_with_callback("success", on_success.unchecked_ref());
        let _ = target.add_event_listener_with_callback("error", on_error.unchecked_ref());
    }
    promise
}

async fn await_request(request: web_sys::IdbRequest) -> Result<JsValue, String> {
    JsFuture::from(request_promise(&request)).await.map_err(err)
}

/// Open (and create on first use) the app database.
async fn open_db() -> Result<Rc<web_sys::IdbDatabase>, String> {
    let hit = DB.with(|slot| slot.borrow().as_ref().map(Rc::clone));
    if let Some(db) = hit {
        return Ok(db);
    }
    // Join an open that is already in flight instead of starting another.
    if let Some(pending) = OPENING.with(|slot| slot.borrow().clone()) {
        return finish_open(await_request_open(&pending).await?);
    }
    let window = web_sys::window().ok_or_else(|| "无窗口对象".to_string())?;
    let factory = window
        .indexed_db()
        .map_err(err)?
        .ok_or_else(|| "浏览器不支持 IndexedDB".to_string())?;
    let request = factory.open_with_u32(DB_NAME, DB_VERSION).map_err(err)?;
    OPENING.with(|slot| *slot.borrow_mut() = Some(request.clone()));

    // Schema creation only runs when the database is new or the version is
    // lower than `DB_VERSION`. The closure hands ownership to JS, so it stays
    // alive until the event fires.
    let upgrade_req = request.clone();
    let on_upgrade =
        wasm_bindgen::closure::Closure::<dyn FnMut(web_sys::IdbVersionChangeEvent)>::once_into_js(
            move |_event: web_sys::IdbVersionChangeEvent| {
                let db: web_sys::IdbDatabase = upgrade_req
                    .result()
                    .unwrap_or(JsValue::UNDEFINED)
                    .unchecked_into();
                for name in ALL_STORES {
                    if db.object_store_names().contains(name) {
                        continue;
                    }
                    let _ = db.create_object_store(name);
                }
                // Nothing else: an upgrade must leave every
                // existing download byte-for-byte intact. If an exception
                // were thrown here the whole upgrade transaction would abort
                // and the open would fail, so failures are ignored above and
                // the missing store surfaces as an error on first use.
            },
        );
    request
        .add_event_listener_with_callback("upgradeneeded", on_upgrade.unchecked_ref())
        .map_err(err)?;

    // Clear the in-flight marker on failure too, otherwise every later
    // caller would wait on a request that already failed.
    let result = match await_request_open(&request).await {
        Ok(result) => result,
        Err(e) => {
            OPENING.with(|slot| slot.borrow_mut().take());
            return Err(e);
        }
    };
    OPENING.with(|slot| slot.borrow_mut().take());
    finish_open(result)
}

/// Wrap an opened connection, arm `versionchange`, and remember it.
fn finish_open(result: JsValue) -> Result<Rc<web_sys::IdbDatabase>, String> {
    let db: web_sys::IdbDatabase = result
        .dyn_into()
        .map_err(|_| "IndexedDB 打开失败".to_string())?;
    let db = Rc::new(db);
    // Another tab asking to upgrade or delete the database fires
    // `versionchange` on every open connection and then waits for those
    // connections to close. A tab left open on an older build would
    // otherwise block the upgrade everywhere until it times out, so close
    // our connection as soon as that happens; the next access reopens it.
    let on_version_change = wasm_bindgen::closure::Closure::<
        dyn FnMut(web_sys::IdbVersionChangeEvent),
    >::once_into_js(move |_event: web_sys::IdbVersionChangeEvent| {
        close_db();
    });
    db.add_event_listener_with_callback("versionchange", on_version_change.unchecked_ref())
        .map_err(err)?;
    DB.with(|slot| *slot.borrow_mut() = Some(Rc::clone(&db)));
    Ok(db)
}

/// Like [`await_request`], but for `IDBOpenDBRequest` whose `result` is the
/// database itself.
async fn await_request_open(request: &web_sys::IdbOpenDbRequest) -> Result<JsValue, String> {
    let promise = request_promise(request);
    JsFuture::from(promise).await.map_err(err)
}

fn tx_for(
    db: &web_sys::IdbDatabase,
    store: &str,
    mode: IdbTransactionMode,
) -> Result<web_sys::IdbTransaction, String> {
    db.transaction_with_str_and_mode(store, mode).map_err(err)
}

async fn get_bytes_in(
    db: &web_sys::IdbDatabase,
    store: &str,
    key: &str,
) -> Result<Option<Vec<u8>>, String> {
    let tx = tx_for(db, store, IdbTransactionMode::Readonly)?;
    let os = tx.object_store(store).map_err(err)?;
    let request = os.get(&JsValue::from_str(key)).map_err(err)?;
    let value = await_request(request).await?;
    if value.is_null() || value.is_undefined() {
        return Ok(None);
    }
    let array: js_sys::Uint8Array = value
        .dyn_into()
        .map_err(|_| "缓存数据格式错误".to_string())?;
    Ok(Some(array.to_vec()))
}

async fn put_bytes_in(
    db: &web_sys::IdbDatabase,
    store: &str,
    key: &str,
    value: js_sys::Uint8Array,
) -> Result<(), String> {
    let tx = tx_for(db, store, IdbTransactionMode::Readwrite)?;
    let os = tx.object_store(store).map_err(err)?;
    let request = os
        .put_with_key(value.as_ref(), &JsValue::from_str(key))
        .map_err(err)?;
    await_request(request).await?;
    Ok(())
}

fn transaction(
    db: &web_sys::IdbDatabase,
    names: &[&str],
    mode: IdbTransactionMode,
) -> Result<web_sys::IdbTransaction, String> {
    let stores = names
        .iter()
        .map(|name| JsValue::from_str(name))
        .collect::<js_sys::Array>();
    db.transaction_with_str_sequence_and_mode(&stores, mode)
        .map_err(err)
}

/// Queue all operations synchronously. A synchronous exception on a later put
/// does not roll back earlier requests unless we explicitly abort the transaction.
async fn write_transaction(
    db: &web_sys::IdbDatabase,
    names: &[&str],
    signal: Option<&web_sys::AbortSignal>,
    queue: impl FnOnce(&web_sys::IdbTransaction) -> Result<(), JsValue>,
) -> Result<(), String> {
    if signal.is_some_and(|s| s.aborted()) {
        return Err("已取消".into());
    }
    let tx = transaction(db, names, IdbTransactionMode::Readwrite)?;
    if let Err(e) = queue(&tx) {
        let _ = tx.abort();
        return Err(err(e));
    }
    // Unhandled request errors abort the transaction. Success of an individual
    // request does not guarantee success of the commit (e.g. a quota error).
    let promise = js_sys::Promise::new(&mut |resolve, reject| {
        tx.set_oncomplete(Some(&resolve));
        tx.set_onabort(Some(&reject));
        // Request errors bubble before the abort event, when tx.error may
        // not have been set yet. Let IndexedDB roll the transaction back.
    });
    let pending = tx.clone();
    let cancel = wasm_bindgen::closure::Closure::<dyn FnMut()>::new(move || {
        let _ = pending.abort();
    });
    if let Some(signal) = signal {
        signal.set_onabort(Some(cancel.as_ref().unchecked_ref()));
    }
    let finish = async {
        JsFuture::from(promise)
            .await
            .map(|_| ())
            .map_err(|_| match tx.error() {
                Some(e) if e.name() == "QuotaExceededError" => {
                    "本机存储空间不足，请释放空间后重试".into()
                }
                Some(e) if !e.message().is_empty() => e.message(),
                _ => "本地存储事务已中止".into(),
            })
    };
    let Some(signal) = signal else {
        return finish.await;
    };
    // Do not report success until oncomplete, even if all put requests succeeded.
    let result = match select(pin!(finish), TimeoutFuture::new(30_000)).await {
        Either::Left((result, _)) => result,
        Either::Right(_) => {
            if tx.abort().is_ok() {
                Err("本机保存超时，请重试".into())
            } else {
                Err("无法确认保存结果，请刷新后查看已下载".into())
            }
        }
    };
    signal.set_onabort(None);
    result
}

/// Keep the best version at the old top level, so a single-source record
/// needs no migration and older clients can still read the primary lyrics.
#[derive(Default, Serialize, Deserialize)]
pub struct CachedLyrics {
    #[serde(flatten)]
    best: LyricPayload,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    alternatives: Vec<LyricPayload>,
}

impl CachedLyrics {
    pub fn get(&self, source: LyricSource) -> Option<&LyricPayload> {
        std::iter::once(&self.best)
            .chain(&self.alternatives)
            .find(|p| {
                p.lrc.as_ref().is_some_and(|l| !l.lyric.trim().is_empty())
                    && (source == LyricSource::Auto
                        || p.source.unwrap_or(LyricSource::Tidal) == source)
            })
    }

    pub fn missing(&self) -> impl Iterator<Item = LyricSource> + '_ {
        LyricSource::ALL
            .into_iter()
            .filter(|&s| s != LyricSource::Auto && self.get(s).is_none())
    }

    pub fn insert(&mut self, mut payload: LyricPayload) -> bool {
        let Some(source) = payload.source else {
            return false;
        };
        if source == LyricSource::Auto || self.get(source).is_some() {
            return false;
        }
        let score = payload.rank();
        if !score.0 {
            return false;
        }
        if score > self.best.rank() {
            std::mem::swap(&mut self.best, &mut payload);
        }
        if payload.lrc.is_some() {
            self.alternatives.push(payload);
        }
        true
    }
}

/// A song is only complete once the audio and metadata commit together.
pub async fn put_download(
    audio: &[u8],
    meta: &SongMeta,
    lyric: Option<&CachedLyrics>,
    signal: Option<&web_sys::AbortSignal>,
) -> Result<(), String> {
    let json = serde_json::to_string(meta).map_err(|e| e.to_string())?;
    let lyric_json = lyric
        .map(serde_json::to_string)
        .transpose()
        .map_err(|e| e.to_string())?;
    let db = open_db().await?;
    let key = JsValue::from_str(&meta.id.to_string());
    // Keep the lyric with the audio and metadata in the same commit. A
    // separate request can succeed before its transaction is committed, or
    // be skipped after cancellation, leaving a download without its lyrics.
    write_transaction(
        &db,
        &[STORE_AUDIO, STORE_META, STORE_LYRICS],
        signal,
        |tx| {
            tx.object_store(STORE_AUDIO)?
                .put_with_key(&js_sys::Uint8Array::from(audio), &key)?;
            tx.object_store(STORE_META)?
                .put_with_key(&JsValue::from_str(&json), &key)?;
            if let Some(lyric_json) = lyric_json.as_deref() {
                tx.object_store(STORE_LYRICS)?
                    .put_with_key(&JsValue::from_str(lyric_json), &key)?;
            }
            Ok(())
        },
    )
    .await
}

async fn put_json_in<T: Serialize>(
    db: &web_sys::IdbDatabase,
    store: &str,
    key: &str,
    value: &T,
) -> Result<(), String> {
    let json = serde_json::to_string(value).map_err(|e| e.to_string())?;
    let tx = tx_for(db, store, IdbTransactionMode::Readwrite)?;
    let os = tx.object_store(store).map_err(err)?;
    let request = os
        .put_with_key(&JsValue::from_str(&json), &JsValue::from_str(key))
        .map_err(err)?;
    await_request(request).await?;
    Ok(())
}

async fn get_json_in<T: DeserializeOwned>(
    db: &web_sys::IdbDatabase,
    store: &str,
    key: &str,
) -> Result<Option<T>, String> {
    let tx = tx_for(db, store, IdbTransactionMode::Readonly)?;
    let os = tx.object_store(store).map_err(err)?;
    let request = os.get(&JsValue::from_str(key)).map_err(err)?;
    let value = await_request(request).await?;
    if value.is_null() || value.is_undefined() {
        return Ok(None);
    }
    let json = value
        .as_string()
        .ok_or_else(|| "缓存数据格式错误".to_string())?;
    Ok(Some(
        serde_json::from_str(&json).map_err(|e| format!("缓存解析失败: {e}"))?,
    ))
}

async fn delete_key_in(db: &web_sys::IdbDatabase, store: &str, key: &str) -> Result<(), String> {
    let tx = tx_for(db, store, IdbTransactionMode::Readwrite)?;
    let os = tx.object_store(store).map_err(err)?;
    let request = os.delete(&JsValue::from_str(key)).map_err(err)?;
    await_request(request).await?;
    Ok(())
}

// ---------- typed accessors ----------

pub async fn get_audio(id: i64) -> Result<Option<Vec<u8>>, String> {
    let db = open_db().await?;
    get_bytes_in(&db, STORE_AUDIO, &id.to_string()).await
}

pub async fn get_lyric(id: i64) -> Result<Option<CachedLyrics>, String> {
    let db = open_db().await?;
    get_json_in(&db, STORE_LYRICS, &id.to_string()).await
}

/// Re-read inside the write transaction: another tab may have added a
/// version or removed the download while the network requests were in flight.
pub async fn merge_lyrics(
    id: i64,
    additions: Vec<LyricPayload>,
    signal: &web_sys::AbortSignal,
) -> Result<usize, String> {
    let db = open_db().await?;
    let key = JsValue::from_str(&id.to_string());
    let added = Rc::new(std::cell::Cell::new(0));
    let count = added.clone();
    let mut on_read = None;
    write_transaction(
        &db,
        &[STORE_AUDIO, STORE_META, STORE_LYRICS],
        Some(signal),
        |tx| {
            let audio = tx.object_store(STORE_AUDIO)?.count_with_key(&key)?;
            let meta = tx.object_store(STORE_META)?.count_with_key(&key)?;
            let store = tx.object_store(STORE_LYRICS)?;
            let request = store.get(&key)?;
            let read = request.clone();
            let tx = tx.clone();
            // Requests run in order. Queue the put synchronously on the last
            // success event, before IndexedDB can auto-commit.
            let callback = wasm_bindgen::closure::Closure::<dyn FnMut()>::once(move || {
                let merge = || -> Result<(), JsValue> {
                    if audio.result()?.as_f64() != Some(1.0) || meta.result()?.as_f64() != Some(1.0)
                    {
                        return Ok(());
                    }
                    let value = read.result()?;
                    let mut saved = if value.is_undefined() {
                        CachedLyrics::default()
                    } else {
                        serde_json::from_str(&value.as_string().ok_or(JsValue::NULL)?)
                            .map_err(|_| JsValue::NULL)?
                    };
                    for payload in additions {
                        if saved.insert(payload) {
                            count.set(count.get() + 1);
                        }
                    }
                    if count.get() > 0 {
                        let json = serde_json::to_string(&saved).map_err(|_| JsValue::NULL)?;
                        store.put_with_key(&JsValue::from_str(&json), &key)?;
                    }
                    Ok(())
                };
                if merge().is_err() {
                    let _ = tx.abort();
                }
            });
            request.set_onsuccess(Some(callback.as_ref().unchecked_ref()));
            on_read = Some(callback);
            Ok(())
        },
    )
    .await?;
    Ok(added.get())
}

pub async fn get_cover(album_id: i64) -> Result<Option<Vec<u8>>, String> {
    let db = open_db().await?;
    get_bytes_in(&db, STORE_COVERS, &album_id.to_string()).await
}

pub async fn put_cover(album_id: i64, bytes: &[u8]) -> Result<(), String> {
    // Covers are keyed by album so tracks of one album share a blob; songs
    // without an album would all collide on key "0" and could never be
    // cleaned up individually, so they are simply not stored.
    if album_id == 0 || bytes.is_empty() || bytes.len() > MAX_IMAGE_BYTES {
        return Ok(());
    }
    let db = open_db().await?;
    put_bytes_in(
        &db,
        STORE_COVERS,
        &album_id.to_string(),
        js_sys::Uint8Array::from(bytes),
    )
    .await
}

pub async fn get_meta(id: i64) -> Result<Option<SongMeta>, String> {
    let db = open_db().await?;
    let mut meta = get_json_in(&db, STORE_META, &id.to_string()).await?;
    if let Some(song) = &mut meta {
        normalize_meta(song);
    }
    Ok(meta)
}

/// All download records sorted by completion time (oldest first).
pub async fn list_downloads() -> Result<Vec<SongMeta>, String> {
    let db = open_db().await?;
    // One consistent snapshot. Only read the audio keys, not a library's
    // worth of large audio buffers, when refreshing the download grid.
    let tx = transaction(
        &db,
        &[STORE_META, STORE_AUDIO],
        IdbTransactionMode::Readonly,
    )?;
    let meta = tx
        .object_store(STORE_META)
        .map_err(err)?
        .get_all()
        .map_err(err)?;
    let audio = tx
        .object_store(STORE_AUDIO)
        .map_err(err)?
        .get_all_keys()
        .map_err(err)?;
    let reads = js_sys::Array::of2(&request_promise(&meta), &request_promise(&audio));
    let results = JsFuture::from(js_sys::Promise::all(&reads))
        .await
        .map_err(err)?;
    let results = js_sys::Array::from(&results);
    let value = results.get(0);
    let keys = js_sys::Array::from(&results.get(1))
        .iter()
        .filter_map(|v| v.as_string())
        .collect::<std::collections::HashSet<_>>();
    let array: js_sys::Array = value
        .dyn_into()
        .map_err(|_| "缓存数据格式错误".to_string())?;
    let mut list = Vec::new();
    for item in array.iter() {
        let Some(json) = item.as_string() else {
            continue;
        };
        if let Ok(mut meta) = serde_json::from_str::<SongMeta>(&json)
            && meta.size > 0
            && keys.contains(&meta.id.to_string())
        {
            normalize_meta(&mut meta);
            list.push(meta);
        }
    }
    list.sort_by_key(|m| m.downloaded_at);
    Ok(list)
}

/// Fill in what a record may not have stored, in memory only.
fn normalize_meta(meta: &mut SongMeta) {
    // Early records predate the nested track. Rebuild it for the local
    // library and the player without replacing the user's stored metadata.
    if !meta.quality.is_empty() {
        meta.track.audio_quality = Some(meta.quality.clone());
    }
    meta.track.bit_depth = meta.bit_depth.map(i64::from);
    meta.track.sample_rate = meta.sample_rate.map(i64::from);
    if meta.track.id == 0 {
        meta.track.id = meta.id;
    }
    if meta.track.name.is_empty() {
        meta.track.name.clone_from(&meta.name);
    }
    if meta.track.artists.is_empty() && !meta.artists.trim().is_empty() {
        meta.track.artists = meta
            .artists
            .split(" / ")
            .enumerate()
            .map(|(i, name)| shared::Artist {
                id: meta.artist_ids.get(i).copied().unwrap_or_default(),
                name: name.to_string(),
                ..Default::default()
            })
            .collect();
    }
    if meta.artist_ids.is_empty() {
        meta.artist_ids = meta.track.artist_ids();
    }
    if meta.album_id == 0 {
        meta.album_id = meta.track.album_id();
        if meta.album_id == 0
            && let Some(album) = &meta.album_info
        {
            meta.album_id = album.id;
        }
    }
    if meta.track.album.is_none() && (meta.album_id != 0 || !meta.album.is_empty()) {
        meta.track.album = Some(shared::AlbumRef {
            id: meta.album_id,
            name: meta.album.clone(),
            cover: meta.album_info.as_ref().and_then(|a| a.cover.clone()),
            ..Default::default()
        });
    }
}

/// Remove audio, metadata and lyrics for one song.
pub async fn remove_download(id: i64) -> Result<(), String> {
    let db = open_db().await?;
    let key = JsValue::from_str(&id.to_string());
    let stores = [STORE_AUDIO, STORE_META, STORE_LYRICS, STORE_TASKS];
    write_transaction(&db, &stores, None, |tx| {
        for store in stores {
            tx.object_store(store)?.delete(&key)?;
        }
        Ok(())
    })
    .await
}

pub async fn remove_cover(album_id: i64) -> Result<(), String> {
    let db = open_db().await?;
    delete_key_in(&db, STORE_COVERS, &album_id.to_string()).await
}

/// Delete every download (audio, meta, lyrics, covers).
pub async fn clear_all() -> Result<(), String> {
    let db = open_db().await?;
    write_transaction(&db, &ALL_STORES, None, |tx| {
        for store in ALL_STORES {
            tx.object_store(store)?.clear()?;
        }
        Ok(())
    })
    .await?;
    close_db();
    Ok(())
}

// ---------- storage usage ----------

/// Bytes held in one store, summing every record's value. Walks the store
/// with a cursor: the `success` event fires once per record on the same
/// request, so a persistent (non-`once`) closure advances it until the
/// cursor is exhausted.
async fn store_bytes(db: &web_sys::IdbDatabase, store: &str) -> Result<u64, String> {
    let tx = tx_for(db, store, IdbTransactionMode::Readonly)?;
    let os = tx.object_store(store).map_err(err)?;
    let request = os.open_cursor().map_err(err)?;

    let total = Rc::new(std::cell::Cell::new(0u64));
    let mut resolve_slot: Option<js_sys::Function> = None;
    let mut reject_slot: Option<js_sys::Function> = None;
    let promise = js_sys::Promise::new(&mut |resolve, reject| {
        resolve_slot = Some(resolve);
        reject_slot = Some(reject);
    });
    let (Some(resolve), Some(reject)) = (resolve_slot, reject_slot) else {
        return Err("promise init failed".to_string());
    };

    let total_cell = Rc::clone(&total);
    let resolve_done = resolve.clone();
    let on_success = wasm_bindgen::closure::Closure::<dyn FnMut(web_sys::Event)>::new(
        move |event: web_sys::Event| {
            let Some(request) = event
                .target()
                .and_then(|t| t.dyn_into::<web_sys::IdbRequest>().ok())
            else {
                resolve_done.call0(&JsValue::NULL).ok();
                return;
            };
            let Some(cursor) = request
                .result()
                .ok()
                .and_then(|r| r.dyn_into::<web_sys::IdbCursorWithValue>().ok())
            else {
                // Cursor exhausted: no more records.
                resolve_done.call0(&JsValue::NULL).ok();
                return;
            };
            if let Ok(value) = cursor.value() {
                total_cell.set(total_cell.get() + value_size(&value));
            }
            let _ = cursor.continue_();
        },
    );
    request
        .add_event_listener_with_callback("success", on_success.as_ref().unchecked_ref())
        .map_err(err)?;
    let on_error = wasm_bindgen::closure::Closure::<dyn FnMut(web_sys::Event)>::once_into_js(
        move |_event: web_sys::Event| {
            reject
                .call1(
                    &JsValue::NULL,
                    &js_sys::Error::new("IndexedDB 读取失败").into(),
                )
                .ok();
        },
    );
    request
        .add_event_listener_with_callback("error", on_error.unchecked_ref())
        .map_err(err)?;

    JsFuture::from(promise).await.map_err(err)?;
    Ok(total.get())
}

/// Approximate serialized size in bytes of a stored value.
fn value_size(value: &JsValue) -> u64 {
    if let Some(array) = value.dyn_ref::<js_sys::Uint8Array>() {
        return array.length() as u64;
    }
    if let Some(text) = value.as_string() {
        return text.len() as u64;
    }
    JsValue::from_str(&format!("{value:?}"))
        .as_string()
        .map_or(0, |s| s.len() as u64)
}

/// The verified download list already has audio sizes. Do not read every
/// audio blob merely to refresh the settings summary after a lyric pass.
pub async fn storage_usage(audio_bytes: u64) -> Result<u64, String> {
    let db = open_db().await?;
    let mut total = audio_bytes;
    for store in [STORE_LYRICS, STORE_COVERS, STORE_IMAGES] {
        total += store_bytes(&db, store).await?;
    }
    Ok(total)
}

// ---------- download tasks (persisted queue) ----------

/// An unfinished download task stored so it survives reloads and upgrades.
/// Removed once the song is fully downloaded.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PersistedTask {
    pub song_id: i64,
    pub name: String,
    pub artists: String,
    /// 0–100, as last observed.
    pub progress: u8,
    /// Set when the last attempt failed; the task can then be retried.
    #[serde(default)]
    pub error: Option<String>,
    /// Epoch ms of the last state change, used to order the task list.
    pub updated_at: u64,
    /// Random id of the tab that owns the task. A task whose owner is not
    /// alive any more (closed tab, crashed page) is offered for retry.
    #[serde(default)]
    pub owner: String,
}

pub async fn list_tasks() -> Result<Vec<PersistedTask>, String> {
    let db = open_db().await?;
    let tx = tx_for(&db, STORE_TASKS, IdbTransactionMode::Readonly)?;
    let os = tx.object_store(STORE_TASKS).map_err(err)?;
    let request = os.get_all().map_err(err)?;
    let value = await_request(request).await?;
    let array: js_sys::Array = value
        .dyn_into()
        .map_err(|_| "缓存数据格式错误".to_string())?;
    let mut list = Vec::new();
    for item in array.iter() {
        let Some(json) = item.as_string() else {
            continue;
        };
        if let Ok(task) = serde_json::from_str::<PersistedTask>(&json) {
            list.push(task);
        }
    }
    list.sort_by_key(|t| t.updated_at);
    Ok(list)
}

pub async fn put_task(task: &PersistedTask) -> Result<(), String> {
    let db = open_db().await?;
    put_json_in(&db, STORE_TASKS, &task.song_id.to_string(), task).await
}

pub async fn remove_task(song_id: i64) -> Result<(), String> {
    let db = open_db().await?;
    delete_key_in(&db, STORE_TASKS, &song_id.to_string()).await
}

// ---------- artist images ----------

/// Key of an artist avatar in the `images` store.
pub fn artist_image_key(artist_id: i64) -> String {
    format!("artist:{artist_id}")
}

pub async fn get_image(key: &str) -> Result<Option<Vec<u8>>, String> {
    let db = open_db().await?;
    get_bytes_in(&db, STORE_IMAGES, key).await
}

pub async fn put_image(key: &str, bytes: &[u8]) -> Result<(), String> {
    if bytes.is_empty() || bytes.len() > MAX_IMAGE_BYTES {
        return Ok(());
    }
    let db = open_db().await?;
    put_bytes_in(&db, STORE_IMAGES, key, js_sys::Uint8Array::from(bytes)).await
}

pub async fn remove_image(key: &str) -> Result<(), String> {
    let db = open_db().await?;
    delete_key_in(&db, STORE_IMAGES, key).await
}
