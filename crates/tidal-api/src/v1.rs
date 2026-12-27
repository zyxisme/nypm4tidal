//! Catalog and collection calls on the legacy v1 API.

use futures::stream::{self, StreamExt};
use reqwest::Method;
use reqwest::header::{ETAG, HeaderMap, HeaderValue, IF_NONE_MATCH};
use serde_json::Value;
use shared::{
    Album, Artist, ItemsPage, LikedIds, LyricPayload, LyricText, Page, PageData, PageItem,
    Playlist, Track, Video,
};

use crate::client::{Auth, TidalClient};
use crate::error::{ApiError, Result};
use crate::normalize::{self, iso_to_epoch_ms, opt_i64, opt_str, str_or};
use crate::pages;

/// `deviceType` and `locale` every `pages/*` call needs.
fn page_params() -> Vec<(&'static str, String)> {
    vec![
        ("deviceType", "BROWSER".to_string()),
        ("locale", "en_US".to_string()),
    ]
}

/// Which collection a list call is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LikedKind {
    Track,
    Album,
    Artist,
    Playlist,
    Video,
}

impl LikedKind {
    /// Path segment of the legacy favorites endpoints.
    fn favorites_path(self) -> &'static str {
        match self {
            Self::Track => "tracks",
            Self::Album => "albums",
            Self::Artist => "artists",
            Self::Playlist => "playlists",
            Self::Video => "videos",
        }
    }

    /// Form field the legacy "add" call takes the id in.
    fn add_field(self) -> &'static str {
        match self {
            Self::Track => "trackId",
            Self::Album => "albumId",
            Self::Artist => "artistId",
            Self::Playlist => "uuids",
            Self::Video => "videoIds",
        }
    }

    /// Resource type of the official OpenAPI.
    pub fn v2_collection(self) -> &'static str {
        match self {
            Self::Track => "Tracks",
            Self::Album => "Albums",
            Self::Artist => "Artists",
            Self::Playlist => "Playlists",
            Self::Video => "Videos",
        }
    }

    pub fn v2_type(self) -> &'static str {
        match self {
            Self::Track => "tracks",
            Self::Album => "albums",
            Self::Artist => "artists",
            Self::Playlist => "playlists",
            Self::Video => "videos",
        }
    }

    fn item(self, entry: &Value) -> PageItem {
        let item = entry.get("item").unwrap_or(entry);
        match self {
            Self::Track => PageItem::Track(normalize::track(item, None)),
            Self::Album => PageItem::Album(normalize::album(item)),
            Self::Artist => PageItem::Artist(normalize::artist(item)),
            Self::Playlist => PageItem::Playlist(user_playlist(entry)),
            Self::Video => PageItem::Video(normalize::video(item)),
        }
    }
}

/// One of the five search lists.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchKind {
    Track,
    Album,
    Artist,
    Playlist,
    Video,
}

impl SearchKind {
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "track" | "song" => Some(Self::Track),
            "album" => Some(Self::Album),
            "artist" => Some(Self::Artist),
            "playlist" => Some(Self::Playlist),
            "video" | "mv" => Some(Self::Video),
            _ => None,
        }
    }

    fn types(self) -> &'static str {
        match self {
            Self::Track => "TRACKS",
            Self::Album => "ALBUMS",
            Self::Artist => "ARTISTS",
            Self::Playlist => "PLAYLISTS",
            Self::Video => "VIDEOS",
        }
    }

    fn key(self) -> &'static str {
        match self {
            Self::Track => "tracks",
            Self::Album => "albums",
            Self::Artist => "artists",
            Self::Playlist => "playlists",
            Self::Video => "videos",
        }
    }

    fn like(self) -> LikedKind {
        match self {
            Self::Track => LikedKind::Track,
            Self::Album => LikedKind::Album,
            Self::Artist => LikedKind::Artist,
            Self::Playlist => LikedKind::Playlist,
            Self::Video => LikedKind::Video,
        }
    }
}

/// An entry of `playlistsAndFavoritePlaylists`: `{created, playlist}`.
fn user_playlist(entry: &Value) -> Playlist {
    let item = entry
        .get("playlist")
        .filter(|p| p.is_object())
        .unwrap_or(entry);
    let mut playlist = normalize::playlist(item);
    if playlist.created_time.is_none() {
        playlist.created_time = opt_str(entry, "created").and_then(|d| iso_to_epoch_ms(&d));
    }
    playlist
}

/// Playlist item entries are `{type: "track" | "video", item, index}`.
fn playlist_item_at(entry: &Value, index: i64) -> PageItem {
    let kind = str_or(entry, "type").to_ascii_lowercase();
    match kind.as_str() {
        "video" => PageItem::Video(normalize::video(entry)),
        _ => PageItem::Track(normalize::track(entry, Some(index))),
    }
}

/// Normalize playlist pages with positions from the source list, not TIDAL's
/// internal sort key in each item wrapper.
fn playlist_items_page(
    body: &Value,
    requested_offset: i64,
    requested_limit: i64,
) -> ItemsPage<PageItem> {
    let items = body
        .get("items")
        .unwrap_or(body)
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let offset = opt_i64(body, "offset").unwrap_or(requested_offset);
    let limit = opt_i64(body, "limit").unwrap_or(requested_limit);
    // A full page without a total needs one more request to detect the end.
    let total = opt_i64(body, "totalNumberOfItems")
        .or_else(|| opt_i64(body, "total"))
        .unwrap_or_else(|| {
            let len = items.len() as i64;
            offset
                .saturating_add(len)
                .saturating_add(i64::from(len == limit && len > 0))
        });
    ItemsPage {
        loaded_items: items.len(),
        items: items
            .iter()
            .enumerate()
            .map(|(local, item)| playlist_item_at(item, offset.saturating_add(local as i64)))
            .collect(),
        total,
        limit,
        offset,
    }
}

fn if_none_match(etag: &str) -> Result<HeaderMap> {
    let value = HeaderValue::from_str(etag)
        .map_err(|_| ApiError::upstream(502, "TIDAL 返回了无效的歌单版本"))?;
    let mut headers = HeaderMap::new();
    headers.insert(IF_NONE_MATCH, value);
    Ok(headers)
}

fn response_etag(headers: &HeaderMap) -> Result<String> {
    headers
        .get(ETAG)
        .and_then(|value| value.to_str().ok())
        .map(str::to_string)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| ApiError::upstream(502, "TIDAL 未返回歌单版本，请刷新后重试"))
}

fn verify_playlist_track(
    page: &ItemsPage<PageItem>,
    index: i64,
    expected_track_id: i64,
) -> Result<()> {
    let local = index
        .checked_sub(page.offset)
        .filter(|local| *local >= 0)
        .and_then(|local| usize::try_from(local).ok())
        .ok_or_else(|| ApiError::conflict("歌单已变化，请刷新后重试"))?;
    let Some(item) = page.items.get(local) else {
        return Err(ApiError::conflict("歌单已变化，请刷新后重试"));
    };
    if matches!(item, PageItem::Track(track) if track.id == expected_track_id) {
        Ok(())
    } else {
        Err(ApiError::conflict("歌单已变化，请刷新后重试"))
    }
}

/// Biography text without TIDAL's `[wimpLink …]` and HTML markup.
fn clean_bio(body: &Value) -> String {
    let text = opt_str(body, "text")
        .or_else(|| opt_str(body, "summary"))
        .unwrap_or_default();
    let mut out = String::with_capacity(text.len());
    let mut rest = text.as_str();
    while let Some(start) = rest.find(['[', '<']) {
        out.push_str(&rest[..start]);
        let close = if rest[start..].starts_with('[') {
            ']'
        } else {
            '>'
        };
        let Some(end) = rest[start..].find(close) else {
            out.push_str(&rest[start..]);
            rest = "";
            break;
        };
        let tag = &rest[start + 1..start + end];
        rest = &rest[start + end + 1..];
        let lower = tag.trim().to_ascii_lowercase();
        if lower == "br" || lower.starts_with("br ") || lower == "br/" {
            out.push('\n');
        } else if lower.starts_with("wimplink") {
            // [wimpLink artistId="…"]Name[/wimpLink]: keep the name only.
            if let Some(close) = rest.find("[/wimpLink]") {
                out.push_str(&rest[..close]);
                rest = &rest[close + "[/wimpLink]".len()..];
            }
        }
    }
    out.push_str(rest);
    out.replace("&amp;", "&")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&nbsp;", " ")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .trim()
        .to_string()
}

/// Ids in `{"TRACK": [...], "ALBUM": [...]}` shapes.
fn id_list(body: &Value, key: &str) -> Vec<i64> {
    body.get(key)
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(|v| {
                    v.as_i64()
                        .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
                })
                .collect()
        })
        .unwrap_or_default()
}

fn id_strings(body: &Value, key: &str) -> Vec<String> {
    body.get(key)
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(|v| {
                    v.as_str()
                        .map(str::to_string)
                        .or_else(|| v.as_i64().map(|i| i.to_string()))
                })
                .collect()
        })
        .unwrap_or_default()
}

/// A page path made only of safe segments (`pages/data/<id>`).
fn safe_page_path(path: &str) -> Result<&str> {
    let valid = path.len() < 200
        && path
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-/?=&:".contains(&b));
    if valid && !path.contains("..") {
        Ok(path)
    } else {
        Err(ApiError::bad_request("无效的页面路径"))
    }
}

/// A playlist UUID.
fn safe_uuid(uuid: &str) -> Result<&str> {
    let valid = (8..=64).contains(&uuid.len())
        && uuid.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
    if valid {
        Ok(uuid)
    } else {
        Err(ApiError::bad_request("无效的歌单 ID"))
    }
}

/// Whether a link target is a plain editorial page (`pages/genre_pop`), not
/// a promotion to an artist, an article or a sub-view.
fn is_page_link(path: &str) -> bool {
    path.strip_prefix("pages/").is_some_and(|rest| {
        !rest.is_empty()
            && rest
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
    })
}

fn clamp_page(limit: i64, offset: i64, max: i64) -> (i64, i64) {
    (limit.clamp(1, max), offset.max(0))
}

impl TidalClient {
    fn user_id(&self, auth: Auth) -> Result<i64> {
        match auth {
            Auth::Legacy(kind) => self
                .legacy(kind)
                .info()
                .user_id
                .ok_or_else(ApiError::login_required),
            _ => Err(ApiError::login_required()),
        }
    }

    // ---------------- catalog ----------------

    pub async fn search(
        &self,
        kind: SearchKind,
        query: &str,
        limit: i64,
        offset: i64,
    ) -> Result<ItemsPage<PageItem>> {
        let query = query.trim();
        let (limit, offset) = clamp_page(limit, offset, 100);
        if query.is_empty() {
            return Ok(ItemsPage {
                items: Vec::new(),
                loaded_items: 0,
                total: 0,
                limit,
                offset,
            });
        }
        let body = self
            .v1_get(
                self.catalog_auth(),
                "/search",
                &[
                    ("query", query.to_string()),
                    ("types", kind.types().to_string()),
                    ("limit", limit.to_string()),
                    ("offset", offset.to_string()),
                ],
            )
            .await?;
        let list = body.get(kind.key()).cloned().unwrap_or(Value::Null);
        let page = normalize::items_page(&list, |item| kind.like().item(item));
        // Plain arrays carry no total: assume another page while this one is full.
        let full = list.is_array() && page.items.len() as i64 == limit;
        Ok(ItemsPage {
            total: if full {
                offset + limit + 1
            } else {
                offset + page.items.len() as i64
            },
            ..page
        })
    }

    pub async fn track(&self, id: i64) -> Result<Track> {
        let body = self
            .cached_v1_get(self.catalog_auth(), &format!("/tracks/{id}"), &[])
            .await?;
        Ok(normalize::track(&body, None))
    }

    /// Several tracks at once. v1 has no batch call, so they are fetched in
    /// parallel; tracks that are gone are skipped.
    pub async fn tracks(&self, ids: &[i64]) -> Vec<Track> {
        stream::iter(ids.iter().copied())
            .map(|id| async move { self.track(id).await.ok() })
            .buffered(8)
            .filter_map(|track| async move { track })
            .collect()
            .await
    }

    pub async fn album(&self, id: i64) -> Result<Album> {
        let auth = self.catalog_auth();
        let info = self
            .cached_v1_get(auth, &format!("/albums/{id}"), &[])
            .await?;
        let tracks = self
            .v1_get(auth, &format!("/albums/{id}/tracks"), &[])
            .await?;
        let mut album = normalize::album(&info);
        album.songs = normalize::items_page(&tracks, |t| normalize::track(t, None)).items;
        if let Ok(review) = self
            .v1_get(auth, &format!("/albums/{id}/review"), &[])
            .await
        {
            album.description = opt_str(&review, "text");
        }
        Ok(album)
    }

    pub async fn artist(&self, id: i64) -> Result<Artist> {
        let auth = self.catalog_auth();
        let body = self
            .cached_v1_get(auth, &format!("/artists/{id}"), &[])
            .await?;
        let mut artist = normalize::artist(&body);
        let one = [("limit", "1".to_string())];
        let albums = [("limit", "1".to_string()), ("filter", "ALBUMS".to_string())];
        let singles = [
            ("limit", "1".to_string()),
            ("filter", "EPSANDSINGLES".to_string()),
        ];
        let bio_path = format!("/artists/{id}/bio");
        let albums_path = format!("/artists/{id}/albums");
        let videos_path = format!("/artists/{id}/videos");
        let top_path = format!("/artists/{id}/toptracks");
        let (bio, albums, singles, videos, top) = tokio::join!(
            self.v1_get(auth, &bio_path, &[]),
            self.v1_get(auth, &albums_path, &albums),
            self.v1_get(auth, &albums_path, &singles),
            self.v1_get(auth, &videos_path, &one),
            self.v1_get(auth, &top_path, &one),
        );
        if let Ok(bio) = bio {
            artist.brief_desc = Some(clean_bio(&bio));
        }
        let count =
            |value: Result<Value>| value.ok().and_then(|v| opt_i64(&v, "totalNumberOfItems"));
        artist.album_size = Some(count(albums).unwrap_or(0) + count(singles).unwrap_or(0));
        artist.mv_size = count(videos);
        artist.music_size = count(top);
        Ok(artist)
    }

    /// `filter` is `ALBUMS`, `EPSANDSINGLES`, `COMPILATIONS` or empty for all.
    pub async fn artist_albums(
        &self,
        id: i64,
        filter: &str,
        limit: i64,
        offset: i64,
    ) -> Result<ItemsPage<Album>> {
        let (limit, offset) = clamp_page(limit, offset, 100);
        let mut params = vec![("limit", limit.to_string()), ("offset", offset.to_string())];
        if matches!(filter, "ALBUMS" | "EPSANDSINGLES" | "COMPILATIONS") {
            params.push(("filter", filter.to_string()));
        }
        let body = self
            .v1_get(
                self.catalog_auth(),
                &format!("/artists/{id}/albums"),
                &params,
            )
            .await?;
        Ok(normalize::items_page(&body, normalize::album))
    }

    pub async fn artist_top_tracks(
        &self,
        id: i64,
        limit: i64,
        offset: i64,
    ) -> Result<ItemsPage<Track>> {
        let (limit, offset) = clamp_page(limit, offset, 100);
        let body = self
            .v1_get(
                self.catalog_auth(),
                &format!("/artists/{id}/toptracks"),
                &[("limit", limit.to_string()), ("offset", offset.to_string())],
            )
            .await?;
        Ok(normalize::items_page(&body, |t| normalize::track(t, None)))
    }

    pub async fn artist_videos(
        &self,
        id: i64,
        limit: i64,
        offset: i64,
    ) -> Result<ItemsPage<Video>> {
        let (limit, offset) = clamp_page(limit, offset, 100);
        let body = self
            .v1_get(
                self.catalog_auth(),
                &format!("/artists/{id}/videos"),
                &[("limit", limit.to_string()), ("offset", offset.to_string())],
            )
            .await?;
        Ok(normalize::items_page(&body, normalize::video))
    }

    pub async fn artist_similar(&self, id: i64) -> Vec<Artist> {
        self.v1_get(self.catalog_auth(), &format!("/artists/{id}/similar"), &[])
            .await
            .map(|body| normalize::items_page(&body, normalize::artist).items)
            .unwrap_or_default()
    }

    /// Radio for an artist: up to `limit` tracks.
    pub async fn artist_radio(&self, id: i64, limit: i64) -> Result<Vec<Track>> {
        let body = self
            .v1_get(
                self.catalog_auth(),
                &format!("/artists/{id}/radio"),
                &[("limit", limit.clamp(1, 100).to_string())],
            )
            .await?;
        Ok(normalize::items_page(&body, |t| normalize::track(t, None)).items)
    }

    /// Radio for a track: up to `limit` tracks.
    pub async fn track_radio(&self, id: i64, limit: i64) -> Result<Vec<Track>> {
        let body = self
            .v1_get(
                self.catalog_auth(),
                &format!("/tracks/{id}/radio"),
                &[("limit", limit.clamp(1, 100).to_string())],
            )
            .await?;
        Ok(normalize::items_page(&body, |t| normalize::track(t, None)).items)
    }

    /// The mix TIDAL builds around a track.
    pub async fn track_mix(&self, id: i64) -> Result<Playlist> {
        let body = self
            .v1_get(self.catalog_auth(), &format!("/tracks/{id}/mix"), &[])
            .await?;
        let mix_id =
            opt_str(&body, "id").ok_or_else(|| ApiError::not_found("这首歌没有对应的 Mix"))?;
        self.mix(&mix_id).await
    }

    pub async fn playlist(&self, uuid: &str) -> Result<Playlist> {
        let uuid = safe_uuid(uuid)?;
        let auth = self.catalog_auth();
        let body = self
            .cached_v1_get(auth, &format!("/playlists/{uuid}"), &[])
            .await?;
        let mut playlist = normalize::playlist(&body);
        let items = self
            .v1_get(
                auth,
                &format!("/playlists/{uuid}/items"),
                &[("limit", "100".to_string()), ("offset", "0".to_string())],
            )
            .await?;
        let page = playlist_items_page(&items, 0, 100);
        playlist.total = page.total;
        playlist.loaded_items = page.items.len() as i64;
        playlist.tracks = page
            .items
            .into_iter()
            .filter_map(|item| match item {
                PageItem::Track(track) => Some(track),
                _ => None,
            })
            .collect();
        Ok(playlist)
    }

    pub async fn playlist_items(
        &self,
        uuid: &str,
        limit: i64,
        offset: i64,
    ) -> Result<ItemsPage<PageItem>> {
        let uuid = safe_uuid(uuid)?;
        let (limit, offset) = clamp_page(limit, offset, 100);
        let body = self
            .v1_get(
                self.catalog_auth(),
                &format!("/playlists/{uuid}/items"),
                &[("limit", limit.to_string()), ("offset", offset.to_string())],
            )
            .await?;
        Ok(playlist_items_page(&body, offset, limit))
    }

    /// A mix: header from `pages/mix`, tracks from `mixes/{id}/items`.
    pub async fn mix(&self, id: &str) -> Result<Playlist> {
        let id = safe_uuid(id)?;
        let body = self
            .cached_v1_get(
                self.catalog_auth(),
                "/pages/mix",
                &[
                    ("mixId", id.to_string()),
                    ("deviceType", "DESKTOP".to_string()),
                    ("locale", "en_US".to_string()),
                ],
            )
            .await?;
        let header = pages::mix_header(&body).unwrap_or(Value::Null);
        let mut playlist = normalize::mix(&header);
        let items = self.mix_items(id, 100, 0).await?;
        playlist.total = items.total;
        playlist.loaded_items = items.items.len() as i64;
        playlist.tracks = items
            .items
            .into_iter()
            .filter_map(|item| match item {
                PageItem::Track(track) => Some(track),
                _ => None,
            })
            .collect();
        Ok(playlist)
    }

    pub async fn mix_items(
        &self,
        id: &str,
        limit: i64,
        offset: i64,
    ) -> Result<ItemsPage<PageItem>> {
        let id = safe_uuid(id)?;
        let (limit, offset) = clamp_page(limit, offset, 100);
        let body = self
            .v1_get(
                self.catalog_auth(),
                &format!("/mixes/{id}/items"),
                &[("limit", limit.to_string()), ("offset", offset.to_string())],
            )
            .await?;
        Ok(playlist_items_page(&body, offset, limit))
    }

    /// The account's mixes (My Mix 1–8, Daily Discovery …).
    pub async fn mixes(&self) -> Result<Vec<Playlist>> {
        let auth = self.user_auth()?;
        let body = self
            .v1_get(
                auth,
                "/pages/my_collection_my_mixes",
                &[
                    ("deviceType", "DESKTOP".to_string()),
                    ("locale", "en_US".to_string()),
                ],
            )
            .await?;
        let page = pages::page(&body);
        Ok(page
            .modules
            .into_iter()
            .flat_map(|module| module.items)
            .filter_map(|item| match item {
                PageItem::Playlist(mix) if mix.is_mix => Some(mix),
                _ => None,
            })
            .collect())
    }

    /// An editorial page such as `pages/home`.
    pub async fn page(&self, name: &str) -> Result<Page> {
        let name = safe_page_path(name)?;
        if !name.starts_with("pages/") {
            return Err(ApiError::bad_request("无效的页面路径"));
        }
        let body = self
            .cached_v1_get(self.catalog_auth(), &format!("/{name}"), &page_params())
            .await?;
        Ok(pages::page(&body))
    }

    /// One page of a module's items; `data_path` is the module's `dataApiPath`.
    pub async fn page_data(&self, data_path: &str, limit: i64, offset: i64) -> Result<PageData> {
        let (path, query) = match data_path.split_once('?') {
            Some((path, query)) => (path, Some(query)),
            None => (data_path, None),
        };
        let path = safe_page_path(path)?;
        if !path.starts_with("pages/data/") {
            return Err(ApiError::bad_request("无效的页面数据路径"));
        }
        let (limit, offset) = clamp_page(limit, offset, 100);
        let mut params = page_params();
        params.push(("limit", limit.to_string()));
        params.push(("offset", offset.to_string()));
        let suffix = query.map(|query| format!("?{query}")).unwrap_or_default();
        let body = self
            .cached_v1_get(self.catalog_auth(), &format!("/{path}{suffix}"), &params)
            .await?;
        Ok(pages::page_data(&body))
    }

    /// Links to the genre, mood and decade pages (`pages/explore`), in the
    /// groups TIDAL shows them in.
    pub async fn explore_links(&self) -> Result<Vec<shared::PageLinkGroup>> {
        let page = self.page("pages/explore").await?;
        Ok(page
            .modules
            .into_iter()
            .filter(|module| module.kind.starts_with("PAGE_LINKS"))
            .map(|module| shared::PageLinkGroup {
                title: module.title,
                links: module
                    .items
                    .into_iter()
                    .filter_map(|item| match item {
                        PageItem::Link(link) => Some(link),
                        _ => None,
                    })
                    .filter(|link| is_page_link(&link.path))
                    .collect(),
            })
            .filter(|group| !group.links.is_empty())
            .collect())
    }

    /// Time-synced lyrics in LRC form, plain text when that is all TIDAL has.
    pub async fn lyric(&self, track_id: i64) -> LyricPayload {
        let Ok(body) = self
            .cached_v1_get(
                self.catalog_auth(),
                &format!("/tracks/{track_id}/lyrics"),
                &[],
            )
            .await
        else {
            return LyricPayload::default();
        };
        let synced = str_or(&body, "subtitles");
        let plain = str_or(&body, "lyrics");
        let lyric = if synced.contains('[') { synced } else { plain };
        LyricPayload {
            source: Some(shared::LyricSource::Tidal),
            lrc: (!lyric.trim().is_empty()).then_some(LyricText { lyric }),
            ..Default::default()
        }
    }

    pub async fn video(&self, id: i64) -> Result<Video> {
        let body = self
            .cached_v1_get(self.catalog_auth(), &format!("/videos/{id}"), &[])
            .await?;
        Ok(normalize::video(&body))
    }

    // ---------------- collection ----------------

    /// Ids of everything in the user's collection.
    pub async fn liked_ids(&self) -> Result<LikedIds> {
        let auth = self.user_auth()?;
        if auth == Auth::Official {
            return self.official_liked_ids().await;
        }
        let user_id = self.user_id(auth)?;
        let body = self
            .v1_get(auth, &format!("/users/{user_id}/favorites/ids"), &[])
            .await?;
        Ok(LikedIds {
            tracks: id_list(&body, "TRACK"),
            albums: id_list(&body, "ALBUM"),
            artists: id_list(&body, "ARTIST"),
            videos: id_list(&body, "VIDEO"),
            playlists: id_strings(&body, "PLAYLIST"),
        })
    }

    /// One page of a favorites list, newest first.
    pub async fn liked(
        &self,
        kind: LikedKind,
        limit: i64,
        offset: i64,
    ) -> Result<ItemsPage<PageItem>> {
        let auth = self.user_auth()?;
        if auth == Auth::Official {
            return self.official_liked(kind, limit, offset).await;
        }
        let user_id = self.user_id(auth)?;
        let (limit, offset) = clamp_page(limit, offset, 100);
        let body = self
            .v1_get(
                auth,
                &format!("/users/{user_id}/favorites/{}", kind.favorites_path()),
                &[
                    ("limit", limit.to_string()),
                    ("offset", offset.to_string()),
                    ("order", "DATE".to_string()),
                    ("orderDirection", "DESC".to_string()),
                ],
            )
            .await?;
        Ok(normalize::items_page(&body, |entry| kind.item(entry)))
    }

    /// The user's own and saved playlists, newest first.
    pub async fn user_playlists(&self, limit: i64, offset: i64) -> Result<ItemsPage<Playlist>> {
        let auth = self.user_auth()?;
        if auth == Auth::Official {
            return self.official_playlists(limit, offset).await;
        }
        let user_id = self.user_id(auth)?;
        let (limit, offset) = clamp_page(limit, offset, 50);
        let body = self
            .v1_get(
                auth,
                &format!("/users/{user_id}/playlistsAndFavoritePlaylists"),
                &[
                    ("limit", limit.to_string()),
                    ("offset", offset.to_string()),
                    ("order", "DATE".to_string()),
                    ("orderDirection", "DESC".to_string()),
                ],
            )
            .await?;
        Ok(normalize::items_page(&body, user_playlist))
    }

    /// Add or remove one item of the collection.
    pub async fn set_liked(&self, kind: LikedKind, id: &str, liked: bool) -> Result<()> {
        let auth = self.user_auth()?;
        if auth == Auth::Official {
            return self.official_set_liked(kind, id, liked).await;
        }
        let user_id = self.user_id(auth)?;
        let base = format!("/users/{user_id}/favorites/{}", kind.favorites_path());
        if liked {
            let value = id.to_string();
            let field = kind.add_field();
            self.v1(
                auth,
                Method::POST,
                &base,
                &[],
                Some(&[(field, value.as_str())]),
            )
            .await?;
        } else {
            self.v1(auth, Method::DELETE, &format!("{base}/{id}"), &[], None)
                .await?;
        }
        Ok(())
    }

    // ---------------- playlists (need a native-client login) ----------------

    pub async fn create_playlist(
        &self,
        name: &str,
        description: &str,
        track_ids: &[i64],
    ) -> Result<Playlist> {
        let auth = self.legacy_auth()?;
        let user_id = self.user_id(auth)?;
        let name = name.trim();
        if name.is_empty() {
            return Err(ApiError::bad_request("歌单名称不能为空"));
        }
        let body = self
            .v1(
                auth,
                Method::POST,
                &format!("/users/{user_id}/playlists"),
                &[],
                Some(&[("title", name), ("description", description)]),
            )
            .await?;
        let mut playlist = normalize::playlist(&body);
        if playlist.id.is_empty() {
            return Err(ApiError::upstream(502, "TIDAL 未返回新建歌单的 ID"));
        }
        if !track_ids.is_empty() {
            let ids = playlist.id.clone();
            self.playlist_add_tracks(&ids, track_ids, None).await?;
            playlist.number_of_tracks = track_ids.len() as i64;
        }
        playlist.total = playlist.number_of_tracks;
        Ok(playlist)
    }

    pub async fn delete_playlist(&self, uuid: &str) -> Result<()> {
        let auth = self.legacy_auth()?;
        self.v1(
            auth,
            Method::DELETE,
            &format!("/playlists/{}", safe_uuid(uuid)?),
            &[],
            None,
        )
        .await?;
        Ok(())
    }

    async fn playlist_page_with_etag(
        &self,
        auth: Auth,
        uuid: &str,
        limit: i64,
        offset: i64,
    ) -> Result<(ItemsPage<PageItem>, String)> {
        let (limit, offset) = clamp_page(limit, offset, 100);
        let (headers, body) = self
            .v1_with_headers(
                auth,
                Method::GET,
                &format!("/playlists/{uuid}/items"),
                &[("limit", limit.to_string()), ("offset", offset.to_string())],
                None,
                &HeaderMap::new(),
            )
            .await?;
        Ok((
            playlist_items_page(&body, offset, limit),
            response_etag(&headers)?,
        ))
    }

    /// Append tracks (or insert at `to_index`) against the current version.
    pub async fn playlist_add_tracks(
        &self,
        uuid: &str,
        track_ids: &[i64],
        to_index: Option<i64>,
    ) -> Result<()> {
        let auth = self.legacy_auth()?;
        let uuid = safe_uuid(uuid)?;
        if track_ids.is_empty() {
            return Ok(());
        }
        let etag = self.playlist_page_with_etag(auth, uuid, 1, 0).await?.1;
        let ids = track_ids
            .iter()
            .map(i64::to_string)
            .collect::<Vec<_>>()
            .join(",");
        let mut form: Vec<(&str, &str)> = vec![
            ("trackIds", ids.as_str()),
            ("onDupes", "ADD"),
            ("onArtifactNotFound", "SKIP"),
        ];
        let index = to_index.map(|i| i.max(0).to_string());
        if let Some(index) = index.as_deref() {
            form.push(("toIndex", index));
        }
        let headers = if_none_match(&etag)?;
        self.v1_with_headers(
            auth,
            Method::POST,
            &format!("/playlists/{uuid}/items"),
            &[],
            Some(&form),
            &headers,
        )
        .await?;
        Ok(())
    }

    /// Remove one track after checking its current position and version.
    pub async fn playlist_remove_tracks(
        &self,
        uuid: &str,
        index: i64,
        expected_track_id: i64,
    ) -> Result<()> {
        let auth = self.legacy_auth()?;
        let uuid = safe_uuid(uuid)?;
        if index < 0 || expected_track_id <= 0 {
            return Err(ApiError::bad_request("无效的歌单曲目"));
        }
        let (page, etag) = self.playlist_page_with_etag(auth, uuid, 1, index).await?;
        verify_playlist_track(&page, index, expected_track_id)?;
        let headers = if_none_match(&etag)?;
        self.v1_with_headers(
            auth,
            Method::DELETE,
            &format!("/playlists/{uuid}/items/{index}"),
            &[
                ("order", "INDEX".to_string()),
                ("orderDirection", "ASC".to_string()),
            ],
            None,
            &headers,
        )
        .await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Config;
    use crate::auth::TokenResponse;

    fn isolated_client() -> TidalClient {
        TidalClient::new(Config {
            data_dir: std::env::temp_dir()
                .join(format!("nypm-playlist-{}", crate::auth::random_hex(12))),
            ..Config::default()
        })
    }

    #[tokio::test]
    #[ignore = "requires access to the public TIDAL catalog"]
    async fn public_playlist_items_include_a_version() {
        let client = isolated_client();
        let id = "edf3b7d2-cb42-41d7-93c0-afa2a395521b";
        let first = client
            .playlist_page_with_etag(Auth::Anonymous, id, 1, 0)
            .await;
        let second = client
            .playlist_page_with_etag(Auth::Anonymous, id, 1, 1)
            .await;
        std::fs::remove_dir(&client.config.data_dir).unwrap();
        let (page, version) = first.unwrap();
        assert_eq!(page.items.len(), 1);
        let (page, next_version) = second.unwrap();
        assert_eq!(page.offset, 1);
        assert!(version == next_version, "version differs by offset");
    }

    #[tokio::test]
    async fn playlist_edits_check_version_and_position_over_http() {
        use axum::Router;
        use axum::http::{StatusCode, Uri};
        use axum::response::IntoResponse;
        use std::sync::{Arc, Mutex};
        let requests = Arc::new(Mutex::new(Vec::new()));
        let log = requests.clone();
        let router = Router::new().fallback(move |method: Method, uri: Uri, headers: HeaderMap, body: String| {
            let log = log.clone();
            async move {
                let tag = headers.get(IF_NONE_MATCH).cloned();
                log.lock().unwrap().push((method.clone(), uri.clone(), tag, body));
                if method == Method::GET {
                    if uri.path().contains("no-version") {
                        return "{}".into_response();
                    }
                    let page = r#"{"items":[{"type":"track","item":{"id":7}}],"totalNumberOfItems":105}"#;
                    return ([(ETAG, "\"revision-2\"")], page).into_response();
                }
                StatusCode::PRECONDITION_FAILED.into_response()
            }
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut client = isolated_client();
        client.v1_base = format!("http://{}", listener.local_addr().unwrap());
        client.http = reqwest::Client::builder().no_proxy().build().unwrap();
        client
            .device
            .token
            .store_login(&TokenResponse {
                access_token: "local-test".into(),
                refresh_token: Some("local-test".into()),
                ..Default::default()
            })
            .unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let add = client
            .playlist_add_tracks("playlist-1", &[7, 7], Some(2))
            .await
            .unwrap_err();
        let remove = client
            .playlist_remove_tracks("playlist-1", 102, 7)
            .await
            .unwrap_err();
        let mismatch = client
            .playlist_remove_tracks("playlist-1", 102, 8)
            .await
            .unwrap_err();
        let missing = client
            .playlist_add_tracks("no-version", &[7], None)
            .await
            .unwrap_err();
        server.abort();
        std::fs::remove_file(client.config.data_dir.join("sessions.json")).unwrap();
        std::fs::remove_dir(&client.config.data_dir).unwrap();

        let requests = requests.lock().unwrap();
        assert_eq!(requests.len(), 6);
        for i in [0, 2, 4, 5] {
            assert_eq!(requests[i].0, Method::GET);
            assert!(requests[i].2.is_none());
        }
        assert!(requests[0].1.query().unwrap().contains("offset=0"));
        assert_eq!(requests[1].0, Method::POST);
        assert_eq!(requests[1].1.path(), "/playlists/playlist-1/items");
        assert!(requests[1].3.contains("trackIds=7%2C7"));
        assert!(requests[1].3.contains("toIndex=2"));
        assert!(requests[2].1.query().unwrap().contains("offset=102"));
        assert_eq!(requests[3].0, Method::DELETE);
        assert_eq!(requests[3].1.path(), "/playlists/playlist-1/items/102");
        for i in [1, 3] {
            assert_eq!(requests[i].2.as_ref().unwrap(), "\"revision-2\"");
        }
        assert_eq!(missing.status, 502);
        for error in [mismatch, add, remove] {
            assert_eq!(error.status, 409);
            assert_eq!(error.code, "conflict");
        }
    }

    #[test]
    fn bios_lose_markup() {
        let body = serde_json::json!({"source": "TiVo", "text": "[wimpLink artistId=\"3966408\"]Meek Mill[/wimpLink]<br/>Rapper &amp; mogul <b>from Philly</b>"});
        assert_eq!(clean_bio(&body), "Meek Mill\nRapper & mogul from Philly");
    }

    #[test]
    fn playlist_pages_use_source_positions_and_keep_videos() {
        let body = serde_json::json!({
            "items": [
                {"type": "track", "index": 100000, "item": {"id": 11, "title": "First"}},
                {"type": "video", "index": 100001, "item": {"id": 99, "title": "Video"}},
                {"type": "track", "index": 100002, "item": {"id": 11, "title": "Repeat"}}
            ],
            "totalNumberOfItems": 203,
            "limit": 3,
            "offset": 100
        });
        let page = playlist_items_page(&body, 100, 3);
        assert_eq!(page.total, 203);
        assert_eq!(page.offset, 100);
        assert_eq!(page.items.len(), 3);
        assert!(matches!(
            &page.items[0],
            PageItem::Track(track) if track.id == 11 && track.index == Some(100)
        ));
        assert!(matches!(&page.items[1], PageItem::Video(video) if video.id == 99));
        assert!(matches!(
            &page.items[2],
            PageItem::Track(track) if track.id == 11 && track.index == Some(102)
        ));
        assert!(verify_playlist_track(&page, 102, 11).is_ok());
        assert_eq!(
            verify_playlist_track(&page, 101, 11).unwrap_err().status,
            409
        );
    }

    #[test]
    fn playlist_mutations_use_if_none_match() {
        let headers = if_none_match("\"playlist-version\"").unwrap();
        assert_eq!(
            headers
                .get(IF_NONE_MATCH)
                .and_then(|value| value.to_str().ok()),
            Some("\"playlist-version\"")
        );
        assert!(headers.get("if-match").is_none());
    }

    #[test]
    fn bare_playlist_page_uses_requested_offset() {
        let page = playlist_items_page(
            &serde_json::json!([
                {"type": "track", "item": {"id": 7}},
                {"type": "track", "item": {"id": 8}}
            ]),
            200,
            2,
        );
        assert!(page.has_more());
        assert!(!playlist_items_page(&serde_json::json!([]), 202, 2).has_more());
        assert_eq!(page.offset, 200);
        assert_eq!(
            page.items[0],
            PageItem::Track(normalize::track(&serde_json::json!({"id": 7}), Some(200),))
        );
        assert!(verify_playlist_track(&page, 201, 8).is_ok());
    }
}
