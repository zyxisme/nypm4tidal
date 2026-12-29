//! `/api/*` handlers. A success is the plain JSON model; a failure is
//! `{"code", "message"}` with a matching HTTP status.

use std::collections::HashMap;

use axum::{
    Form, Json,
    extract::{Query, State},
    http::{StatusCode, header},
    response::{IntoResponse, Redirect, Response},
};
use serde::Serialize;
use serde_json::json;
use shared::{PageLink, PageLinkGroup};
use tidal_api::{ApiError, LikedKind, Quality, SearchKind};

use crate::AppState;

type Params = HashMap<String, String>;

/// Chinese names of TIDAL's editorial pages, keyed by page path.
const PAGE_NAMES_ZH: &[(&str, &str)] = &[
    ("pages/explore_new_music", "新歌速递"),
    ("pages/explore_top_music", "排行榜"),
    ("pages/videos", "视频"),
    ("pages/hires", "Hi-Res"),
    ("pages/clean_content", "无露骨内容"),
    ("pages/genre_hip_hop", "嘻哈"),
    ("pages/genre_pop", "流行"),
    ("pages/genre_rnb", "R&B / 灵魂"),
    ("pages/genre_country", "乡村"),
    ("pages/genre_latin", "拉丁"),
    ("pages/genre_indierock", "摇滚 / 独立"),
    ("pages/genre_dance_electronic", "舞曲 / 电子"),
    ("pages/genre_jazz", "爵士"),
    ("pages/rising", "新星"),
    ("pages/genre_classical", "古典"),
    ("pages/genre_reggae", "雷鬼 / 舞厅"),
    ("pages/genre_kpop", "K-Pop"),
    ("pages/genre_gospel", "福音 / 基督"),
    ("pages/genre_metal", "金属"),
    ("pages/genre_soundtrack", "影视原声"),
    ("pages/genre_kids", "儿童"),
    ("pages/genre_blues", "蓝调"),
    ("pages/genre_americana", "民谣 / 美式"),
    ("pages/genre_retro", "怀旧经典"),
    ("pages/genre_world", "全球音乐"),
    ("pages/genre_holiday", "节日"),
    ("pages/best_of_2026", "2026 年度精选"),
    ("pages/genre_winter", "冬日"),
    ("pages/mood_djselector", "DJ 专属"),
    ("pages/tidal_magazine", "TIDAL 杂志"),
    ("pages/record_labels", "唱片公司"),
    ("pages/artist_experiences", "艺人特辑"),
    ("pages/genre_autumn", "秋日"),
    ("pages/mood_sleep", "睡眠"),
    ("pages/sports", "运动"),
    ("pages/self_care", "放松身心"),
    ("pages/credits", "创作者"),
    ("pages/mixtapes", "Mixtape"),
    ("pages/m_celebration", "庆典"),
    ("pages/social_justice", "平权"),
    ("pages/mood_party", "派对"),
    ("pages/mood_workout", "健身"),
    ("pages/mood_focus", "专注"),
    ("pages/m_happy", "快乐"),
    ("pages/mood_love", "浪漫"),
    ("pages/mood_relax", "舒缓"),
    ("pages/music_school", "音乐学院"),
    ("pages/genre_pride", "骄傲月"),
    ("pages/best_of", "精选合辑"),
    ("pages/m_1950s", "50 年代"),
    ("pages/m_1960s", "60 年代"),
    ("pages/m_1970s", "70 年代"),
    ("pages/m_1980s", "80 年代"),
    ("pages/m_1990s", "90 年代"),
    ("pages/m_2000s", "00 年代"),
    ("pages/m_2010s", "10 年代"),
];

fn ok<T: Serialize>(value: &T) -> Response {
    (
        StatusCode::OK,
        [(header::CACHE_CONTROL, "no-store")],
        Json(value),
    )
        .into_response()
}

fn fail(err: ApiError) -> Response {
    let status = StatusCode::from_u16(err.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    (
        status,
        [(header::CACHE_CONTROL, "no-store")],
        Json(json!({ "code": err.code, "message": err.message })),
    )
        .into_response()
}

fn respond<T: Serialize>(result: tidal_api::Result<T>) -> Response {
    match result {
        Ok(value) => ok(&value),
        Err(err) => fail(err),
    }
}

fn required<'a>(params: &'a Params, key: &str) -> tidal_api::Result<&'a str> {
    params
        .get(key)
        .map(String::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| ApiError::bad_request(format!("缺少参数：{key}")))
}

fn number<T: std::str::FromStr>(params: &Params, key: &str, default: T) -> tidal_api::Result<T> {
    match params.get(key).map(|v| v.trim()) {
        Some("") | None => Ok(default),
        Some(raw) => raw
            .parse::<T>()
            .map_err(|_| ApiError::bad_request(format!("参数格式错误：{key}"))),
    }
}

fn id_of(params: &Params, key: &str) -> tidal_api::Result<i64> {
    required(params, key)?
        .parse::<i64>()
        .map_err(|_| ApiError::bad_request("无效的 ID"))
}

/// `limit` / `offset` of a list call.
fn paging(params: &Params, default_limit: i64, max_limit: i64) -> tidal_api::Result<(i64, i64)> {
    let limit = number(params, "limit", default_limit)?.clamp(1, max_limit);
    let offset = number(params, "offset", 0)?.max(0);
    Ok((limit, offset))
}

/// Mutations must carry a marker header: a cross-site form cannot set it,
/// so no other page can act on the server-wide TIDAL account.
fn require_marker(headers: &axum::http::HeaderMap) -> tidal_api::Result<()> {
    let marked = headers
        .get("x-nypm4tidal")
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value == "1");
    if marked {
        Ok(())
    } else {
        Err(ApiError::new(403, "forbidden", "缺少请求标记"))
    }
}

fn flag(params: &Params, key: &str) -> bool {
    matches!(
        params.get(key).map(String::as_str),
        Some("true") | Some("1") | Some("on") | Some("yes")
    )
}

fn id_list(raw: &str) -> Vec<i64> {
    raw.split([',', ' '])
        .filter_map(|part| part.trim().parse().ok())
        .collect()
}

fn liked_kind(raw: &str) -> tidal_api::Result<LikedKind> {
    match raw {
        "track" | "song" => Ok(LikedKind::Track),
        "album" => Ok(LikedKind::Album),
        "artist" => Ok(LikedKind::Artist),
        "playlist" => Ok(LikedKind::Playlist),
        "video" | "mv" => Ok(LikedKind::Video),
        _ => Err(ApiError::bad_request("无效的收藏类型")),
    }
}

fn search_kind(raw: &str) -> tidal_api::Result<SearchKind> {
    SearchKind::parse(raw).ok_or_else(|| ApiError::bad_request("无效的搜索类型"))
}

fn callback_uri(state: &AppState, headers: &axum::http::HeaderMap) -> String {
    if let Some(uri) = &state.client.config.redirect_uri {
        return uri.clone();
    }
    let scheme = headers
        .get("x-forwarded-proto")
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or(if state.tls { "https" } else { "http" });
    let host = headers
        .get(header::HOST)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("localhost");
    format!("{scheme}://{host}/api/auth/callback")
}

fn redirect_to_login(error: &str) -> Response {
    Redirect::to(&format!(
        "/login?auth_error={}",
        shared::encode_query(error)
    ))
    .into_response()
}

// ---------------- system ----------------

pub async fn settings(State(state): State<AppState>) -> Response {
    respond(state.settings.access(None).await)
}

pub async fn save_settings(
    State(state): State<AppState>,
    headers: axum::http::HeaderMap,
    Form(params): Form<Params>,
) -> Response {
    if let Err(err) = require_marker(&headers) {
        return fail(err);
    }
    let initialize = flag(&params, "initialize");
    let update_settings = params.contains_key("settings");
    match state.settings.access(Some((params, initialize))).await {
        Ok(snapshot) if initialize => ok(&snapshot),
        // Include the merged preferences, not the potentially large playback queue.
        Ok(snapshot) if update_settings => {
            ok(&json!({"saved": true, "settings": snapshot.settings}))
        }
        Ok(_) => ok(&json!({"saved": true})),
        Err(err) => fail(err),
    }
}

pub async fn health() -> Response {
    ok(&json!({
        "status": "ok",
        "service": "nypm4tidal",
        "version": crate::VERSION,
    }))
}

pub async fn config(State(state): State<AppState>) -> Response {
    ok(&json!({
        "version": crate::VERSION,
        "hasOfficialApp": state.client.config.has_official_app(),
        "countryCode": state.client.config.country_code,
        "logins": ["official", "device", "hires"],
    }))
}

pub async fn not_found() -> Response {
    fail(ApiError::new(404, "not_found", "接口不存在"))
}

// ---------------- account & logins ----------------

pub async fn account(State(state): State<AppState>) -> Response {
    ok(&state.client.account_status().await)
}

/// Official OAuth login: send the browser to TIDAL's consent page.
pub async fn auth_login(State(state): State<AppState>, headers: axum::http::HeaderMap) -> Response {
    let redirect_uri = callback_uri(&state, &headers);
    match state.client.official_login_start(&redirect_uri) {
        Ok((url, _)) => Redirect::temporary(&url).into_response(),
        Err(err) => redirect_to_login(&err.message),
    }
}

pub async fn auth_callback(
    State(state): State<AppState>,
    Query(params): Query<Params>,
) -> Response {
    if let Some(error) = params.get("error") {
        let reason = params
            .get("error_description")
            .or(Some(error))
            .map(String::as_str)
            .unwrap_or_default();
        return redirect_to_login(&format!("TIDAL 授权失败：{reason}"));
    }
    let (Ok(code), Ok(state_param)) = (required(&params, "code"), required(&params, "state"))
    else {
        return redirect_to_login("登录回调无效或已过期，请重试");
    };
    match state
        .client
        .official_login_callback(code, state_param)
        .await
    {
        Ok(_) => Redirect::to("/").into_response(),
        Err(err) => redirect_to_login(&format!("TIDAL 登录失败：{}", err.message)),
    }
}

pub async fn auth_logout(
    State(state): State<AppState>,
    headers: axum::http::HeaderMap,
    Form(params): Form<Params>,
) -> Response {
    if let Err(err) = require_marker(&headers) {
        return fail(err);
    }
    let login = params.get("login").map(String::as_str);
    respond(state.client.logout(login).await)
}

pub async fn device_start(
    State(state): State<AppState>,
    headers: axum::http::HeaderMap,
) -> Response {
    if let Err(err) = require_marker(&headers) {
        return fail(err);
    }
    respond(state.client.device_login_start().await)
}

pub async fn device_poll(State(state): State<AppState>, Query(params): Query<Params>) -> Response {
    let id = required(&params, "id");
    match id {
        Ok(id) => respond(state.client.device_login_poll(id).await),
        Err(err) => fail(err),
    }
}

pub async fn hires_start(
    State(state): State<AppState>,
    headers: axum::http::HeaderMap,
) -> Response {
    if let Err(err) = require_marker(&headers) {
        return fail(err);
    }
    respond(state.client.hires_login_start())
}

pub async fn hires_complete(
    State(state): State<AppState>,
    headers: axum::http::HeaderMap,
    Form(params): Form<Params>,
) -> Response {
    if let Err(err) = require_marker(&headers) {
        return fail(err);
    }
    let id = required(&params, "id");
    let redirect_url = params
        .get("redirectUrl")
        .or_else(|| params.get("url"))
        .or_else(|| params.get("code"))
        .map(String::as_str)
        .unwrap_or_default();
    match id {
        Ok(id) => respond(state.client.hires_login_complete(id, redirect_url).await),
        Err(err) => fail(err),
    }
}

// ---------------- catalog ----------------

pub async fn search(State(state): State<AppState>, Query(params): Query<Params>) -> Response {
    let run = async {
        let kind = search_kind(required(&params, "kind")?)?;
        let keywords = required(&params, "keywords")?;
        let (limit, offset) = paging(&params, 30, 100)?;
        state.client.search(kind, keywords, limit, offset).await
    };
    respond(run.await)
}

pub async fn track(State(state): State<AppState>, Query(params): Query<Params>) -> Response {
    let id = id_of(&params, "id");
    match id {
        Ok(id) => respond(state.client.track(id).await),
        Err(err) => fail(err),
    }
}

pub async fn tracks(State(state): State<AppState>, Query(params): Query<Params>) -> Response {
    let ids = match required(&params, "ids") {
        Ok(raw) => id_list(raw),
        Err(err) => return fail(err),
    };
    if ids.len() > 500 {
        return fail(ApiError::bad_request("一次最多查询 500 首歌曲"));
    }
    ok(&state.client.tracks(&ids).await)
}

pub async fn track_radio(State(state): State<AppState>, Query(params): Query<Params>) -> Response {
    let run = async {
        let id = id_of(&params, "id")?;
        let limit = number(&params, "limit", 100_i64)?.clamp(1, 100);
        state.client.track_radio(id, limit).await
    };
    respond(run.await)
}

pub async fn track_mix(State(state): State<AppState>, Query(params): Query<Params>) -> Response {
    match id_of(&params, "id") {
        Ok(id) => respond(state.client.track_mix(id).await),
        Err(err) => fail(err),
    }
}

pub async fn album(State(state): State<AppState>, Query(params): Query<Params>) -> Response {
    match id_of(&params, "id") {
        Ok(id) => respond(state.client.album(id).await),
        Err(err) => fail(err),
    }
}

pub async fn artist(State(state): State<AppState>, Query(params): Query<Params>) -> Response {
    match id_of(&params, "id") {
        Ok(id) => respond(state.client.artist(id).await),
        Err(err) => fail(err),
    }
}

pub async fn artist_albums(
    State(state): State<AppState>,
    Query(params): Query<Params>,
) -> Response {
    let run = async {
        let id = id_of(&params, "id")?;
        let filter = params.get("filter").map(String::as_str).unwrap_or_default();
        let (limit, offset) = paging(&params, 30, 100)?;
        state.client.artist_albums(id, filter, limit, offset).await
    };
    respond(run.await)
}

pub async fn artist_top_tracks(
    State(state): State<AppState>,
    Query(params): Query<Params>,
) -> Response {
    let run = async {
        let id = id_of(&params, "id")?;
        let (limit, offset) = paging(&params, 20, 100)?;
        state.client.artist_top_tracks(id, limit, offset).await
    };
    respond(run.await)
}

pub async fn artist_videos(
    State(state): State<AppState>,
    Query(params): Query<Params>,
) -> Response {
    let run = async {
        let id = id_of(&params, "id")?;
        let (limit, offset) = paging(&params, 30, 100)?;
        state.client.artist_videos(id, limit, offset).await
    };
    respond(run.await)
}

pub async fn artist_similar(
    State(state): State<AppState>,
    Query(params): Query<Params>,
) -> Response {
    match id_of(&params, "id") {
        Ok(id) => ok(&state.client.artist_similar(id).await),
        Err(err) => fail(err),
    }
}

pub async fn artist_radio(State(state): State<AppState>, Query(params): Query<Params>) -> Response {
    let run = async {
        let id = id_of(&params, "id")?;
        let limit = number(&params, "limit", 100_i64)?.clamp(1, 100);
        state.client.artist_radio(id, limit).await
    };
    respond(run.await)
}

pub async fn playlist(State(state): State<AppState>, Query(params): Query<Params>) -> Response {
    match required(&params, "id") {
        Ok(id) => respond(state.client.playlist(id).await),
        Err(err) => fail(err),
    }
}

pub async fn playlist_items(
    State(state): State<AppState>,
    Query(params): Query<Params>,
) -> Response {
    let run = async {
        let id = required(&params, "id")?;
        let (limit, offset) = paging(&params, 100, 100)?;
        state.client.playlist_items(id, limit, offset).await
    };
    respond(run.await)
}

pub async fn mix(State(state): State<AppState>, Query(params): Query<Params>) -> Response {
    match required(&params, "id") {
        Ok(id) => respond(state.client.mix(id).await),
        Err(err) => fail(err),
    }
}

pub async fn mix_items(State(state): State<AppState>, Query(params): Query<Params>) -> Response {
    let run = async {
        let id = required(&params, "id")?;
        let (limit, offset) = paging(&params, 50, 100)?;
        state.client.mix_items(id, limit, offset).await
    };
    respond(run.await)
}

pub async fn mixes(State(state): State<AppState>) -> Response {
    respond(state.client.mixes().await)
}

pub async fn page(State(state): State<AppState>, Query(params): Query<Params>) -> Response {
    let run = async {
        let name = required(&params, "name")?;
        state.client.page(name).await
    };
    respond(run.await)
}

pub async fn page_data(State(state): State<AppState>, Query(params): Query<Params>) -> Response {
    let run = async {
        let path = required(&params, "path")?;
        let (limit, offset) = paging(&params, 30, 100)?;
        state.client.page_data(path, limit, offset).await
    };
    respond(run.await)
}

/// Links to the editorial pages shown on the explore page, grouped and in
/// Chinese.
pub async fn explore_links(State(state): State<AppState>) -> Response {
    let links = state.client.explore_links().await;
    match links {
        Ok(groups) => {
            let groups: Vec<PageLinkGroup> = groups
                .into_iter()
                .map(|group| PageLinkGroup {
                    title: group_name_zh(&group.title),
                    links: group
                        .links
                        .into_iter()
                        .map(|link| PageLink {
                            title: page_name_zh(&link.path, &link.title),
                            ..link
                        })
                        .collect(),
                })
                .collect();
            ok(&groups)
        }
        Err(err) => fail(err),
    }
}

fn group_name_zh(title: &str) -> String {
    match title {
        "Genres" => "流派",
        "Moods & Activities" => "心情与场景",
        "Decades" => "年代",
        _ => "更多",
    }
    .to_string()
}

fn page_name_zh(path: &str, fallback: &str) -> String {
    PAGE_NAMES_ZH
        .iter()
        .find(|(known, _)| *known == path)
        .map(|(_, name)| name.to_string())
        .unwrap_or_else(|| fallback.to_string())
}

pub async fn lyric(State(state): State<AppState>, Query(params): Query<Params>) -> Response {
    // Keep unqualified requests from older clients TIDAL-only.
    let key = params.get("source").map(String::as_str).unwrap_or("tidal");
    let Some(source) = shared::LyricSource::parse(key) else {
        return fail(ApiError::bad_request("未知歌词源"));
    };
    match id_of(&params, "id") {
        Ok(id) => respond(crate::lyrics::lookup(&state, id, source).await),
        Err(err) => fail(err),
    }
}

pub async fn video(State(state): State<AppState>, Query(params): Query<Params>) -> Response {
    match id_of(&params, "id") {
        Ok(id) => respond(state.client.video(id).await),
        Err(err) => fail(err),
    }
}

pub async fn video_url(State(state): State<AppState>, Query(params): Query<Params>) -> Response {
    match id_of(&params, "id") {
        Ok(id) => match state.client.video_url(id).await {
            Ok(playback) => ok(&json!({ "url": playback.url, "type": "hls" })),
            Err(err) => fail(err),
        },
        Err(err) => fail(err),
    }
}

pub async fn playback(State(state): State<AppState>, Query(params): Query<Params>) -> Response {
    let run = async {
        let id = id_of(&params, "id")?;
        let quality = Quality::parse(params.get("quality").map(String::as_str).unwrap_or("high"));
        state.client.playback(id, quality).await
    };
    respond(run.await)
}

// ---------------- collection ----------------

pub async fn liked_ids(State(state): State<AppState>) -> Response {
    respond(state.client.liked_ids().await)
}

pub async fn liked(State(state): State<AppState>, Query(params): Query<Params>) -> Response {
    let run = async {
        let kind = liked_kind(required(&params, "kind")?)?;
        let (limit, offset) = paging(&params, 50, 100)?;
        state.client.liked(kind, limit, offset).await
    };
    respond(run.await)
}

pub async fn user_playlists(
    State(state): State<AppState>,
    Query(params): Query<Params>,
) -> Response {
    let run = async {
        let (limit, offset) = paging(&params, 50, 50)?;
        state.client.user_playlists(limit, offset).await
    };
    respond(run.await)
}

pub async fn set_liked(
    State(state): State<AppState>,
    headers: axum::http::HeaderMap,
    Form(params): Form<Params>,
) -> Response {
    if let Err(err) = require_marker(&headers) {
        return fail(err);
    }
    let run = async {
        let kind = liked_kind(required(&params, "kind")?)?;
        let id = required(&params, "id")?;
        state
            .client
            .set_liked(kind, id, flag(&params, "like"))
            .await
    };
    respond(run.await)
}

// ---------------- playlists ----------------

pub async fn playlist_create(
    State(state): State<AppState>,
    headers: axum::http::HeaderMap,
    Form(params): Form<Params>,
) -> Response {
    if let Err(err) = require_marker(&headers) {
        return fail(err);
    }
    let run = async {
        let name = required(&params, "name")?;
        let description = params
            .get("description")
            .map(String::as_str)
            .unwrap_or_default();
        let track_ids = params
            .get("trackIds")
            .map(|s| id_list(s))
            .unwrap_or_default();
        state
            .client
            .create_playlist(name, description, &track_ids)
            .await
    };
    respond(run.await)
}

pub async fn playlist_delete(
    State(state): State<AppState>,
    headers: axum::http::HeaderMap,
    Form(params): Form<Params>,
) -> Response {
    if let Err(err) = require_marker(&headers) {
        return fail(err);
    }
    match required(&params, "id") {
        Ok(id) => respond(state.client.delete_playlist(id).await),
        Err(err) => fail(err),
    }
}

pub async fn playlist_add_tracks(
    State(state): State<AppState>,
    headers: axum::http::HeaderMap,
    Form(params): Form<Params>,
) -> Response {
    if let Err(err) = require_marker(&headers) {
        return fail(err);
    }
    let run = async {
        let id = required(&params, "id")?;
        let track_ids = id_list(required(&params, "trackIds")?);
        if track_ids.is_empty() {
            return Err(ApiError::bad_request("没有要添加的歌曲"));
        }
        let to_index = match params.get("toIndex").map(|s| s.trim()) {
            Some("") | None => None,
            Some(raw) => Some(
                raw.parse::<i64>()
                    .map_err(|_| ApiError::bad_request("参数格式错误：toIndex"))?,
            ),
        };
        state
            .client
            .playlist_add_tracks(id, &track_ids, to_index)
            .await
    };
    respond(run.await)
}

pub async fn playlist_remove_tracks(
    State(state): State<AppState>,
    headers: axum::http::HeaderMap,
    Form(params): Form<Params>,
) -> Response {
    if let Err(err) = require_marker(&headers) {
        return fail(err);
    }
    let run = async {
        let id = required(&params, "id")?;
        let index = number(&params, "index", -1_i64)?;
        let track_id = id_of(&params, "trackId")?;
        if index < 0 {
            return Err(ApiError::bad_request("无效的歌单位置"));
        }
        state
            .client
            .playlist_remove_tracks(id, index, track_id)
            .await
    };
    respond(run.await)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_names_have_chinese_titles() {
        assert_eq!(page_name_zh("pages/genre_pop", "Pop"), "流行");
        assert_eq!(page_name_zh("pages/unknown_page", "Whatever"), "Whatever");
    }

    #[test]
    fn ids_and_flags_parse_leniently() {
        assert_eq!(id_list("1, 2,3 4,x"), vec![1, 2, 3, 4]);
        let params: Params = [("like".to_string(), "true".to_string())]
            .into_iter()
            .collect();
        assert!(flag(&params, "like"));
        assert!(!flag(&params, "other"));
    }
}
