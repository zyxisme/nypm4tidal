//! Browser fetch wrapper + typed TIDAL API calls.
//! All requests are same-origin against `/api/*` served by the embedded server.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use shared::{
    Album, Artist, ItemsPage, LikedIds, LyricPayload, Page, PageData, PageItem, PageLinkGroup,
    Playlist, Track, UserProfile, Video,
};
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;
use web_sys::{Headers, Request, RequestInit, Response};

pub fn encode_component(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(*byte as char)
            }
            b' ' => out.push_str("%20"),
            other => out.push_str(&format!("%{other:02X}")),
        }
    }
    out
}

fn build_query(params: &[(&str, String)]) -> String {
    params
        .iter()
        .filter(|(_, v)| !v.is_empty())
        .map(|(k, v)| format!("{}={}", encode_component(k), encode_component(v)))
        .collect::<Vec<_>>()
        .join("&")
}

/// The server answers every failure as `{"code", "message"}`; show that text.
fn error_message(text: &str, status: u16) -> String {
    serde_json::from_str::<Value>(text)
        .ok()
        .and_then(|v| {
            v.get("message")
                .and_then(|m| m.as_str())
                .map(str::to_string)
        })
        .filter(|m| !m.is_empty())
        .unwrap_or_else(|| format!("请求失败 (HTTP {status})"))
}

async fn read_response(response_value: JsValue) -> Result<Value, String> {
    let response: Response = response_value
        .dyn_into()
        .map_err(|_| "响应转换失败".to_string())?;
    let status = response.status();
    let text_promise = response.text().map_err(|e| format!("{e:?}"))?;
    let text_value = JsFuture::from(text_promise)
        .await
        .map_err(|e| format!("网络错误: {e:?}"))?;
    let text = text_value.as_string().unwrap_or_default();
    if !(200..300).contains(&status) {
        return Err(error_message(&text, status));
    }
    serde_json::from_str::<Value>(&text).map_err(|_| {
        if text.is_empty() {
            format!("接口返回空响应 (HTTP {status})")
        } else {
            text.chars().take(200).collect::<String>()
        }
    })
}

async fn get_response(url: &str, signal: Option<&web_sys::AbortSignal>) -> Result<JsValue, String> {
    let window = web_sys::window().ok_or_else(|| "无窗口对象".to_string())?;
    let promise = if let Some(signal) = signal {
        let options = RequestInit::new();
        options.set_signal(Some(signal));
        window.fetch_with_str_and_init(url, &options)
    } else {
        window.fetch_with_str(url)
    };
    JsFuture::from(promise)
        .await
        .map_err(|_| "无法连接到 nypm4tidal 服务".to_string())
}

pub async fn api(path: &str, params: &[(&str, String)]) -> Result<Value, String> {
    api_with_signal(path, params, None).await
}

async fn api_with_signal(
    path: &str,
    params: &[(&str, String)],
    signal: Option<&web_sys::AbortSignal>,
) -> Result<Value, String> {
    let query = build_query(params);
    let url = if query.is_empty() {
        format!("/api{path}")
    } else {
        format!("/api{path}?{query}")
    };
    read_response(get_response(&url, signal).await?).await
}

/// The server only accepts form changes with its marker header.
fn post_options(body: &str) -> Result<RequestInit, String> {
    let opts = RequestInit::new();
    opts.set_method("POST");
    let headers = Headers::new().map_err(|e| format!("{e:?}"))?;
    headers
        .set("Content-Type", "application/x-www-form-urlencoded")
        .map_err(|e| format!("{e:?}"))?;
    headers
        .set("x-nypm4tidal", "1")
        .map_err(|e| format!("{e:?}"))?;
    opts.set_headers(&headers);
    opts.set_body(&JsValue::from_str(body));
    Ok(opts)
}

pub async fn api_post(path: &str, params: &[(&str, String)]) -> Result<Value, String> {
    read_response(send_request(path, post_options(&build_query(params))?).await?).await
}

async fn send_request(path: &str, opts: RequestInit) -> Result<JsValue, String> {
    let window = web_sys::window().ok_or_else(|| "无窗口对象".to_string())?;
    let request = Request::new_with_str_and_init(&format!("/api{path}"), &opts)
        .map_err(|e| format!("{e:?}"))?;
    let promise = window.fetch_with_request(&request);
    JsFuture::from(promise)
        .await
        .map_err(|_| "无法连接到 nypm4tidal 服务".to_string())
}

pub enum SettingsError {
    Unreachable,
    Rejected,
}

/// A stalled settings request must not block access to offline downloads.
pub async fn settings(params: &[(&str, String)]) -> Result<Value, SettingsError> {
    let opts = if params.is_empty() {
        RequestInit::new()
    } else {
        let body = build_query(params);
        let opts = post_options(&body).map_err(|_| SettingsError::Rejected)?;
        // Keep small edits alive through navigation. Large queues can exceed
        // the browser's 64 KiB keepalive budget.
        if body.len() < 60_000 {
            let _ = js_sys::Reflect::set(&opts, &"keepalive".into(), &JsValue::TRUE);
        }
        opts
    };
    let controller = web_sys::AbortController::new().map_err(|_| SettingsError::Unreachable)?;
    opts.set_signal(Some(&controller.signal()));
    let _timeout = gloo_timers::callback::Timeout::new(4000, move || controller.abort());
    let response = send_request("/settings", opts)
        .await
        .map_err(|_| SettingsError::Unreachable)?;
    read_response(response)
        .await
        .map_err(|_| SettingsError::Rejected)
}

pub fn parse<T: DeserializeOwned>(value: Value) -> Result<T, String> {
    serde_json::from_value(value).map_err(|e| format!("数据解析失败: {e}"))
}

pub fn now_ms() -> u64 {
    js_sys::Date::now() as u64
}

// ---------- item helpers ----------

/// Pick everything of one kind out of a mixed list.
macro_rules! pick {
    ($name:ident, $item:ident, $ty:ty) => {
        pub fn $name(items: &[PageItem]) -> Vec<$ty> {
            items
                .iter()
                .filter_map(|item| match item {
                    PageItem::$item(value) => Some(value.clone()),
                    _ => None,
                })
                .collect()
        }
    };
}

pick!(playlists, Playlist, Playlist);
pick!(albums, Album, Album);
pick!(tracks, Track, Track);
pick!(artists, Artist, Artist);
pick!(videos, Video, Video);

// ---------- account & logins ----------

/// The server-wide account, as the backend reports it.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Account {
    #[serde(default)]
    pub logged_in: bool,
    /// Streaming works: a device-code or Hi-Res login exists.
    #[serde(default)]
    pub can_play: bool,
    #[serde(default)]
    pub user: Option<UserProfile>,
    /// Names of the logins that exist: `official`, `device`, `hires`.
    #[serde(default)]
    pub logins: Vec<String>,
    /// The official OAuth login is configured on this server.
    #[serde(default)]
    pub can_official_login: bool,
}

impl Account {
    pub fn has_login(&self, login: &str) -> bool {
        self.logins.iter().any(|name| name == login)
    }
}

pub async fn fetch_account() -> Result<Account, String> {
    parse(api("/account", &[]).await?)
}

/// Log out one login (`official`, `device`, `hires`), or all of them.
pub async fn logout(login: Option<&str>) -> Result<Account, String> {
    let params = login
        .map(|login| vec![("login", login.to_string())])
        .unwrap_or_default();
    parse(api_post("/auth/logout", &params).await?)
}

/// Where the browser is sent for the official OAuth login.
pub const OFFICIAL_LOGIN_PATH: &str = "/api/auth/login";

/// A started device-code login.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceLogin {
    pub id: String,
    pub user_code: String,
    pub verification_uri: String,
    pub verification_uri_complete: String,
    pub expires_in: i64,
    pub interval: i64,
}

/// One poll of the device-code login.
#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum DevicePoll {
    Pending {
        #[serde(default)]
        interval: i64,
    },
    SlowDown {
        #[serde(default)]
        interval: i64,
    },
    Expired,
    Denied {
        #[serde(default)]
        error: String,
    },
    Done {
        #[serde(default)]
        account: Box<Account>,
    },
}

pub async fn device_login_start() -> Result<DeviceLogin, String> {
    parse(api_post("/auth/device/start", &[]).await?)
}

pub async fn device_login_poll(id: &str) -> Result<DevicePoll, String> {
    parse(api("/auth/device/poll", &[("id", id.to_string())]).await?)
}

/// A started Hi-Res login: the browser opens `loginUrl`, and the page it
/// lands on is handed back as `redirectUrl`.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HiresLogin {
    pub id: String,
    pub login_url: String,
}

pub async fn hires_login_start() -> Result<HiresLogin, String> {
    parse(api_post("/auth/hires/start", &[]).await?)
}

pub async fn hires_login_complete(id: &str, redirect_url: &str) -> Result<Account, String> {
    parse(
        api_post(
            "/auth/hires/complete",
            &[
                ("id", id.to_string()),
                ("redirectUrl", redirect_url.to_string()),
            ],
        )
        .await?,
    )
}

// ---------- discovery / home ----------

/// An editorial page: `pages/home`, `pages/genre_pop` …
pub async fn fetch_page(name: &str) -> Result<Page, String> {
    parse(api("/page", &[("name", name.to_string())]).await?)
}

/// Further items of a module, by its `dataPath`.
pub async fn fetch_page_data(path: &str, limit: u32, offset: u32) -> Result<PageData, String> {
    parse(
        api(
            "/page/data",
            &[
                ("path", path.to_string()),
                ("limit", limit.to_string()),
                ("offset", offset.to_string()),
            ],
        )
        .await?,
    )
}

/// The editorial pages listed on the explore page, grouped and in Chinese.
pub async fn fetch_explore_links() -> Result<Vec<PageLinkGroup>, String> {
    parse(api("/explore/links", &[]).await?)
}

/// Playlist modules of a page, in order.
pub fn playlist_modules(page: &Page) -> Vec<&shared::PageModule> {
    page.modules
        .iter()
        .filter(|module| module.kind.starts_with("PLAYLIST_LIST") || module.kind == "MIX_LIST")
        .collect()
}

/// `pages/home`: "From our editors".
pub async fn fetch_personalized(limit: u32) -> Result<Vec<Playlist>, String> {
    let page = fetch_page("pages/home").await?;
    let module = page
        .modules
        .iter()
        .find(|module| module.title == "From our editors")
        .or_else(|| playlist_modules(&page).last().copied());
    Ok(module
        .map(|module| playlists(&module.items))
        .unwrap_or_default()
        .into_iter()
        .take(limit as usize)
        .collect())
}

/// `pages/home` "New Albums".
pub async fn fetch_new_albums(limit: u32) -> Result<Vec<Album>, String> {
    let page = fetch_page("pages/home").await?;
    let module = page
        .modules
        .iter()
        .find(|module| module.kind.starts_with("ALBUM_LIST"));
    let Some(module) = module else {
        return Ok(Vec::new());
    };
    let mut list = albums(&module.items);
    let mut seen = std::collections::HashSet::new();
    list.retain(|a| seen.insert(a.id));
    let mut offset = module.items.len() as u32;
    while (list.len() as u32) < limit
        && i64::from(offset) < module.total
        && let Some(path) = module.data_path.as_deref()
        && let Ok(data) = fetch_page_data(path, limit, offset).await
    {
        if data.offset != i64::from(offset) || data.items.is_empty() {
            break;
        }
        offset += data.items.len() as u32;
        list.extend(
            albums(&data.items)
                .into_iter()
                .filter(|a| seen.insert(a.id)),
        );
        if i64::from(offset) >= data.total {
            break;
        }
    }
    Ok(list.into_iter().take(limit as usize).collect())
}

/// `pages/explore_top_music` "Top playlists": the charts.
pub async fn fetch_toplist() -> Result<Vec<Playlist>, String> {
    let page = fetch_page("pages/explore_top_music").await?;
    Ok(page
        .modules
        .iter()
        .find(|module| module.title == "Top playlists")
        .or_else(|| playlist_modules(&page).first().copied())
        .map(|module| playlists(&module.items))
        .unwrap_or_default())
}

thread_local! {
    /// Flattened playlists of an explore category, so that scrolling only
    /// loads the page once.
    static CATEGORY_PAGES: RefCell<HashMap<String, Rc<CategoryPage>>> =
        RefCell::new(HashMap::new());
}

struct CategoryPage {
    playlists: Vec<Playlist>,
    // Each dataPath is indexed within its own module, not the flattened page.
    modules: Vec<(String, u32)>,
}

#[derive(Clone, Copy, Default)]
pub struct CategoryCursor {
    inline: usize,
    module: usize,
    consumed: u32,
}

/// Playlists of an editorial page (`pages/genre_pop` …) as one list.
pub async fn fetch_top_playlists(
    cat: &str,
    mut cursor: CategoryCursor,
    limit: u32,
) -> Result<(Vec<Playlist>, Option<CategoryCursor>), String> {
    let cached = CATEGORY_PAGES.with(|pages| pages.borrow().get(cat).cloned());
    let page = match cached {
        Some(page) => page,
        None => {
            let loaded = fetch_page(cat).await?;
            let mut list = Vec::new();
            let mut modules = Vec::new();
            let mut seen = std::collections::HashSet::new();
            for module in playlist_modules(&loaded) {
                if let Some(path) = &module.data_path
                    && module.total > module.items.len() as i64
                {
                    modules.push((path.clone(), module.items.len() as u32));
                }
                list.extend(
                    playlists(&module.items)
                        .into_iter()
                        .filter(|p| seen.insert(p.id.clone())),
                );
            }
            let page = Rc::new(CategoryPage {
                playlists: list,
                modules,
            });
            CATEGORY_PAGES.with(|pages| pages.borrow_mut().insert(cat.to_string(), page.clone()));
            page
        }
    };
    let list = if cursor.inline < page.playlists.len() {
        let start = cursor.inline;
        cursor.inline = (start + limit as usize).min(page.playlists.len());
        page.playlists[start..cursor.inline].to_vec()
    } else if let Some((path, embedded)) = page.modules.get(cursor.module) {
        let offset = embedded.saturating_add(cursor.consumed);
        let data = fetch_page_data(path, limit, offset).await?;
        if data.offset != i64::from(offset) {
            return Err("发现分页位置异常，请刷新后重试".into());
        }
        let used = data.items.len() as u32;
        if used == 0 || i64::from(offset) + i64::from(used) >= data.total {
            cursor.module += 1;
            cursor.consumed = 0;
        } else {
            cursor.consumed += used;
        }
        playlists(&data.items)
    } else {
        Vec::new()
    };
    let more = cursor.inline < page.playlists.len() || cursor.module < page.modules.len();
    Ok((list, more.then_some(cursor)))
}

// ---------- tracks / lyrics / videos ----------

/// One fMP4 segment of a DASH stream.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Segment {
    pub url: String,
}

/// What the browser needs to play a track, every URL behind the media proxy.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Playback {
    /// `file` (one audio file) or `dash` (init segment plus media segments).
    pub kind: String,
    pub audio_quality: String,
    pub bit_depth: Option<i64>,
    pub sample_rate: Option<i64>,
    pub url: Option<String>,
    /// `file`: the container type. `dash`: the MSE source buffer type.
    pub mime: String,
    pub codecs: String,
    pub init: Option<String>,
    #[serde(default)]
    pub segments: Vec<Segment>,
}

impl Playback {
    pub fn is_dash(&self) -> bool {
        self.kind == "dash"
    }

    /// Container name for a download, e.g. `flac`, `m4a`, `mp4`.
    pub fn format(&self) -> String {
        if self.is_dash() {
            return "m4a".to_string();
        }
        let mime = self.mime.to_ascii_lowercase();
        if mime.contains("flac") {
            "flac".to_string()
        } else if mime.contains("mp4") || mime.contains("aac") || mime.contains("m4a") {
            "m4a".to_string()
        } else if mime.contains("mpeg") {
            "mp3".to_string()
        } else {
            "m4a".to_string()
        }
    }
}

pub async fn fetch_playback(id: i64, quality: &str) -> Result<Playback, String> {
    fetch_playback_with_signal(id, quality, None).await
}

pub async fn fetch_playback_with_signal(
    id: i64,
    quality: &str,
    signal: Option<&web_sys::AbortSignal>,
) -> Result<Playback, String> {
    parse(
        api_with_signal(
            "/playback",
            &[("id", id.to_string()), ("quality", quality.to_string())],
            signal,
        )
        .await?,
    )
}

pub async fn fetch_track(id: i64) -> Result<Track, String> {
    parse(api("/track", &[("id", id.to_string())]).await?)
}

pub async fn fetch_songs_detail(ids: &[i64]) -> Result<Vec<Track>, String> {
    fetch_songs_detail_with_signal(ids, None).await
}

pub async fn fetch_songs_detail_with_signal(
    ids: &[i64],
    signal: Option<&web_sys::AbortSignal>,
) -> Result<Vec<Track>, String> {
    let mut result = Vec::new();
    for chunk in ids.chunks(500) {
        let joined = chunk
            .iter()
            .map(|i| i.to_string())
            .collect::<Vec<_>>()
            .join(",");
        let value = api_with_signal("/tracks", &[("ids", joined)], signal).await?;
        let mut part: Vec<Track> = parse(value)?;
        for track in &mut part {
            if track.name.is_empty() {
                track.name = "未知歌曲".to_string();
            }
        }
        result.extend(part);
    }
    Ok(result)
}

pub async fn fetch_lyric_full(
    id: i64,
    source: shared::LyricSource,
) -> Result<LyricPayload, String> {
    fetch_lyric_full_with_signal(id, source, None).await
}

pub async fn fetch_lyric_full_with_signal(
    id: i64,
    source: shared::LyricSource,
    signal: Option<&web_sys::AbortSignal>,
) -> Result<LyricPayload, String> {
    parse(
        api_with_signal(
            "/lyric",
            &[("id", id.to_string()), ("source", source.key().into())],
            signal,
        )
        .await?,
    )
}

pub async fn fetch_mv_detail(id: i64) -> Result<Video, String> {
    parse(api("/video", &[("id", id.to_string())]).await?)
}

/// HLS master playlist of a video, behind the HLS proxy.
pub async fn fetch_mv_url(id: i64) -> Result<String, String> {
    let v = api("/video/url", &[("id", id.to_string())]).await?;
    Ok(v.get("url")
        .and_then(|u| u.as_str())
        .map(str::to_string)
        .unwrap_or_default())
}

/// Other videos of the video's main artist.
pub async fn fetch_similar_mvs(id: i64) -> Result<Vec<Video>, String> {
    let video = fetch_mv_detail(id).await?;
    let (artist_id, _) = video.artist();
    if artist_id == 0 {
        return Ok(Vec::new());
    }
    let value = api(
        "/artist/videos",
        &[
            ("id", artist_id.to_string()),
            ("limit", "30".to_string()),
            ("offset", "0".to_string()),
        ],
    )
    .await?;
    let page: ItemsPage<PageItem> = parse(value)?;
    Ok(videos(&page.items)
        .into_iter()
        .filter(|mv| mv.id != id)
        .collect())
}

// ---------- collection ----------

/// Add or remove one item of the collection (`track`, `album`, `artist`,
/// `playlist`, `video`).
pub async fn set_liked(kind: &str, id: &str, like: bool) -> Result<(), String> {
    api_post(
        "/like",
        &[
            ("kind", kind.to_string()),
            ("id", id.to_string()),
            ("like", like.to_string()),
        ],
    )
    .await?;
    Ok(())
}

pub async fn like_song(id: i64, like: bool) -> Result<(), String> {
    set_liked("track", &id.to_string(), like).await
}

pub async fn like_album(id: i64, like: bool) -> Result<(), String> {
    set_liked("album", &id.to_string(), like).await
}

pub async fn follow_artist(id: i64, follow: bool) -> Result<(), String> {
    set_liked("artist", &id.to_string(), follow).await
}

pub async fn like_mv(id: i64, like: bool) -> Result<(), String> {
    set_liked("video", &id.to_string(), like).await
}

pub async fn subscribe_playlist(id: &str, subscribe: bool) -> Result<(), String> {
    set_liked("playlist", id, subscribe).await
}

pub async fn fetch_likelist() -> Result<LikedIds, String> {
    parse(api("/liked/ids", &[]).await?)
}

/// One page of a favorites list: `track`, `album`, `artist`, `playlist` or
/// `video`.
pub async fn fetch_liked(
    kind: &str,
    offset: u32,
    limit: u32,
) -> Result<ItemsPage<PageItem>, String> {
    parse(
        api(
            "/liked",
            &[
                ("kind", kind.to_string()),
                ("offset", offset.to_string()),
                ("limit", limit.to_string()),
            ],
        )
        .await?,
    )
}

/// Advance by consumed source entries even when a page contains unavailable items.
async fn collect_pages<T, F>(fetch: impl Fn(u32) -> F) -> Result<Vec<T>, String>
where
    F: Future<Output = Result<ItemsPage<T>, String>>,
{
    let mut items = Vec::new();
    let mut offset = 0_u32;
    for _ in 0..400 {
        let page = fetch(offset).await?;
        let used = page.source_len();
        let more = page.has_more();
        if page.offset != i64::from(offset) || (more && used == 0) {
            return Err("音乐库分页位置异常，请刷新后重试".to_string());
        }
        items.extend(page.items);
        if !more {
            return Ok(items);
        }
        offset = offset
            .checked_add(used as u32)
            .ok_or("音乐库分页位置过大")?;
    }
    Err("音乐库超出分页上限".to_string())
}

pub async fn fetch_all_liked(kind: &str) -> Result<Vec<PageItem>, String> {
    collect_pages(|offset| fetch_liked(kind, offset, 100)).await
}

pub async fn fetch_all_user_playlists() -> Result<Vec<Playlist>, String> {
    collect_pages(|offset| fetch_user_playlists(offset, 50)).await
}

/// The user's own and saved playlists, newest first.
pub async fn fetch_user_playlists(offset: u32, limit: u32) -> Result<ItemsPage<Playlist>, String> {
    parse(
        api(
            "/user/playlists",
            &[("offset", offset.to_string()), ("limit", limit.to_string())],
        )
        .await?,
    )
}

// ---------- mixes ----------

thread_local! {
    static MIX_GENERATION: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    static MIXES: RefCell<Option<(u64, Rc<Vec<Playlist>>)>> = const { RefCell::new(None) };
}

pub fn clear_mix_cache() {
    MIX_GENERATION.with(|g| g.set(g.get().wrapping_add(1)));
    MIXES.with(|mixes| *mixes.borrow_mut() = None);
}

/// The user's mixes; cached for ten minutes.
pub async fn fetch_mixes() -> Result<Rc<Vec<Playlist>>, String> {
    let cached = MIXES.with(|mixes| {
        mixes
            .borrow()
            .as_ref()
            .filter(|(at, _)| now_ms().saturating_sub(*at) < 600_000)
            .map(|(_, list)| list.clone())
    });
    if let Some(list) = cached {
        return Ok(list);
    }
    let generation = MIX_GENERATION.with(|g| g.get());
    let list = Rc::new(parse::<Vec<Playlist>>(api("/mixes", &[]).await?)?);
    if MIX_GENERATION.with(|g| g.get()) != generation {
        return Err("登录状态已变化".to_string());
    }
    MIXES.with(|mixes| *mixes.borrow_mut() = Some((now_ms(), list.clone())));
    Ok(list)
}

async fn mix_tracks(id: &str, limit: u32, skip_missing: bool) -> Result<Vec<Track>, String> {
    let query = build_query(&[
        ("id", id.to_string()),
        ("offset", "0".to_string()),
        ("limit", limit.to_string()),
    ]);
    let response = get_response(&format!("/api/mix/items?{query}"), None).await?;
    // The personal Mix directory can retain expired entries. Skip only those
    // when building FM, keeping errors visible for the requested daily Mix.
    if skip_missing
        && response
            .dyn_ref::<Response>()
            .is_some_and(|r| r.status() == 404)
    {
        return Ok(Vec::new());
    }
    let page: ItemsPage<PageItem> = parse(read_response(response).await?)?;
    Ok(tracks(&page.items))
}

/// "My Daily Discovery": the daily recommendation mix.
pub async fn fetch_daily_songs() -> Result<Vec<Track>, String> {
    let mixes = fetch_mixes().await?;
    let daily = mixes
        .iter()
        .find(|mix| mix.name.eq_ignore_ascii_case("My Daily Discovery"))
        .cloned();
    match daily {
        Some(mix) => mix_tracks(&mix.id, 100, false).await,
        None => Ok(Vec::new()),
    }
}

/// Tracks for the personal FM: a shuffled mix of the user's mixes.
pub async fn fetch_personal_fm() -> Result<Vec<Track>, String> {
    let mixes = fetch_mixes().await?;
    if mixes.is_empty() {
        return Ok(Vec::new());
    }
    let generation = MIX_GENERATION.with(|g| g.get());
    let seed = (js_sys::Math::random() * mixes.len() as f64) as usize;
    let mut out = Vec::new();
    for mix in mixes.iter().cycle().skip(seed).take(mixes.len()) {
        if mix.name.eq_ignore_ascii_case("My Daily Discovery") && mixes.len() > 1 {
            continue;
        }
        let mut list = mix_tracks(&mix.id, 50, true).await?;
        if MIX_GENERATION.with(|g| g.get()) != generation {
            return Err("登录状态已变化".to_string());
        }
        if list.is_empty() {
            continue;
        }
        // Start somewhere else every time so the FM does not repeat itself.
        let start = (js_sys::Math::random() * list.len() as f64) as usize;
        list.rotate_left(start);
        out.extend(list.into_iter().take(12));
        if out.len() >= 24 {
            break;
        }
    }
    Ok(out)
}

/// The "heart mode" radio of a track: its mix, or TIDAL's track radio.
pub async fn fetch_track_radio(id: i64) -> Result<Vec<Track>, String> {
    if let Ok(mix) = api("/track/mix", &[("id", id.to_string())]).await {
        if let Ok(mix) = parse::<Playlist>(mix) {
            let mut list = mix_tracks(&mix.id, 100, false).await?;
            // The seed track opens the radio.
            if let Ok(track) = fetch_track(id).await {
                list.retain(|t| t.id != id);
                list.insert(0, track);
            }
            return Ok(list);
        }
    }
    let value = api(
        "/track/radio",
        &[("id", id.to_string()), ("limit", "100".to_string())],
    )
    .await?;
    Ok(parse::<Vec<Track>>(value)?)
}

// ---------- playlist / album / artist ----------

pub async fn fetch_playlist(id: &str) -> Result<Playlist, String> {
    parse(api("/playlist", &[("id", id.to_string())]).await?)
}

/// Tracks and videos beyond the first page of a long playlist.
pub async fn fetch_playlist_items(
    id: &str,
    offset: u32,
    limit: u32,
) -> Result<ItemsPage<PageItem>, String> {
    parse(
        api(
            "/playlist/items",
            &[
                ("id", id.to_string()),
                ("offset", offset.to_string()),
                ("limit", limit.to_string()),
            ],
        )
        .await?,
    )
}

/// Keep source positions until the selected occurrence has been resolved.
pub async fn playlist_queue(
    id: &str,
    selection: Option<(i64, Option<i64>)>,
) -> Result<(Vec<i64>, usize), String> {
    if id == crate::store::LIKED_PLAYLIST_ID {
        let ids = fetch_likelist().await?.tracks;
        let start = selection
            .and_then(|(id, _)| ids.iter().position(|x| *x == id))
            .unwrap_or(0);
        return Ok((ids, start));
    }
    let playlist = fetch_playlist(id).await?;
    let mut offset = playlist.loaded_items.max(playlist.tracks.len() as i64);
    let mut more = offset < playlist.total;
    let mut ids = Vec::new();
    let mut start = None;
    let mut append = |track: Track| {
        if let Some((id, position)) = selection
            && start.is_none()
            && track.id == id
            && (position.is_none() || position == track.index)
        {
            start = Some(ids.len());
        }
        ids.push(track.id);
    };
    playlist.tracks.into_iter().for_each(&mut append);
    while more {
        let page = fetch_playlist_items(id, offset as u32, 100).await?;
        if page.offset != offset || (page.has_more() && page.source_len() == 0) {
            return Err("歌单分页位置异常，请刷新后重试".to_string());
        }
        offset += page.source_len() as i64;
        more = page.has_more();
        for item in page.items {
            if let PageItem::Track(track) = item {
                append(track);
            }
        }
    }
    if selection.is_some() && start.is_none() {
        return Err("歌单已变化，请刷新后重试".to_string());
    }
    Ok((ids, start.unwrap_or(0)))
}

pub async fn playlist_track_ids(id: &str) -> Result<Vec<i64>, String> {
    playlist_queue(id, None).await.map(|(ids, _)| ids)
}

pub async fn delete_playlist(id: &str) -> Result<(), String> {
    api_post("/playlist/delete", &[("id", id.to_string())]).await?;
    Ok(())
}

pub async fn create_playlist(name: &str, track_ids: &[i64]) -> Result<Playlist, String> {
    let ids = track_ids
        .iter()
        .map(|i| i.to_string())
        .collect::<Vec<_>>()
        .join(",");
    parse(
        api_post(
            "/playlist/create",
            &[("name", name.to_string()), ("trackIds", ids)],
        )
        .await?,
    )
}

pub async fn playlist_add_tracks(pid: &str, track_ids: &[i64]) -> Result<(), String> {
    let ids = track_ids
        .iter()
        .map(|i| i.to_string())
        .collect::<Vec<_>>()
        .join(",");
    api_post(
        "/playlist/tracks",
        &[("id", pid.to_string()), ("trackIds", ids)],
    )
    .await?;
    Ok(())
}

/// Remove one track after the server checks its current position and ID.
pub async fn playlist_remove_tracks(pid: &str, index: i64, track_id: i64) -> Result<(), String> {
    api_post(
        "/playlist/tracks/remove",
        &[
            ("id", pid.to_string()),
            ("index", index.to_string()),
            ("trackId", track_id.to_string()),
        ],
    )
    .await?;
    Ok(())
}

pub async fn fetch_album(id: i64) -> Result<Album, String> {
    fetch_album_with_signal(id, None).await
}

pub async fn fetch_album_with_signal(
    id: i64,
    signal: Option<&web_sys::AbortSignal>,
) -> Result<Album, String> {
    parse(api_with_signal("/album", &[("id", id.to_string())], signal).await?)
}

pub async fn fetch_artist(id: i64) -> Result<Artist, String> {
    parse(api("/artist", &[("id", id.to_string())]).await?)
}

/// The artist's popular tracks.
pub async fn fetch_artist_top_tracks(
    id: i64,
    offset: u32,
    limit: u32,
) -> Result<(Vec<Track>, bool), String> {
    let page: ItemsPage<Track> = parse(
        api(
            "/artist/top-tracks",
            &[
                ("id", id.to_string()),
                ("offset", offset.to_string()),
                ("limit", limit.to_string()),
            ],
        )
        .await?,
    )?;
    let more = page.has_more();
    Ok((page.items, more))
}

/// The artist's albums, singles and EPs.
pub async fn fetch_artist_albums(
    id: i64,
    offset: u32,
    limit: u32,
) -> Result<(Vec<Album>, bool), String> {
    let page: ItemsPage<Album> = parse(
        api(
            "/artist/albums",
            &[
                ("id", id.to_string()),
                ("offset", offset.to_string()),
                ("limit", limit.to_string()),
            ],
        )
        .await?,
    )?;
    let more = page.has_more();
    Ok((page.items, more))
}

pub async fn fetch_artist_mvs(
    id: i64,
    offset: u32,
    limit: u32,
) -> Result<(Vec<Video>, bool), String> {
    let page: ItemsPage<Video> = parse(
        api(
            "/artist/videos",
            &[
                ("id", id.to_string()),
                ("offset", offset.to_string()),
                ("limit", limit.to_string()),
            ],
        )
        .await?,
    )?;
    let more = page.has_more();
    Ok((page.items, more))
}

pub async fn fetch_similar_artists(id: i64) -> Result<Vec<Artist>, String> {
    parse(api("/artist/similar", &[("id", id.to_string())]).await?)
}

// ---------- search ----------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchKind {
    Tracks,
    Albums,
    Artists,
    Playlists,
    MusicVideos,
}

impl SearchKind {
    pub fn from_slug(slug: &str) -> Option<Self> {
        match slug {
            "tracks" => Some(Self::Tracks),
            "albums" => Some(Self::Albums),
            "artists" => Some(Self::Artists),
            "playlists" => Some(Self::Playlists),
            "music-videos" => Some(Self::MusicVideos),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Tracks => "track",
            Self::Albums => "album",
            Self::Artists => "artist",
            Self::Playlists => "playlist",
            Self::MusicVideos => "video",
        }
    }
}

/// One page of search results, mixed kinds.
pub async fn search(
    keywords: &str,
    kind: SearchKind,
    limit: u32,
    offset: u32,
) -> Result<ItemsPage<PageItem>, String> {
    parse(
        api(
            "/search",
            &[
                ("keywords", keywords.to_string()),
                ("kind", kind.as_str().to_string()),
                ("limit", limit.to_string()),
                ("offset", offset.to_string()),
            ],
        )
        .await?,
    )
}

async fn search_kind<T, F>(
    keywords: &str,
    kind: SearchKind,
    limit: u32,
    offset: u32,
    pick: F,
) -> Result<(Vec<T>, bool), String>
where
    F: Fn(&[PageItem]) -> Vec<T>,
{
    let page = search(keywords, kind, limit, offset).await?;
    let list = pick(&page.items);
    let has_more = (offset as i64 + list.len() as i64) < page.total;
    Ok((list, has_more))
}

pub async fn search_tracks(
    keywords: &str,
    limit: u32,
    offset: u32,
) -> Result<(Vec<Track>, bool), String> {
    search_kind(keywords, SearchKind::Tracks, limit, offset, tracks).await
}

pub async fn search_albums(
    keywords: &str,
    limit: u32,
    offset: u32,
) -> Result<(Vec<Album>, bool), String> {
    search_kind(keywords, SearchKind::Albums, limit, offset, albums).await
}

pub async fn search_artists(
    keywords: &str,
    limit: u32,
    offset: u32,
) -> Result<(Vec<Artist>, bool), String> {
    search_kind(keywords, SearchKind::Artists, limit, offset, artists).await
}

pub async fn search_playlists(
    keywords: &str,
    limit: u32,
    offset: u32,
) -> Result<(Vec<Playlist>, bool), String> {
    search_kind(keywords, SearchKind::Playlists, limit, offset, playlists).await
}

pub async fn search_mvs(
    keywords: &str,
    limit: u32,
    offset: u32,
) -> Result<(Vec<Video>, bool), String> {
    search_kind(keywords, SearchKind::MusicVideos, limit, offset, videos).await
}
