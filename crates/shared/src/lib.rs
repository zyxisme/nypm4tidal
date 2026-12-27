//! Shared serde models between the API server and the WASM frontend.
//!
//! The server normalizes TIDAL's JSON (the legacy v1 shapes; the few v2
//! fallbacks are mapped onto the same shapes first) into these models, so the
//! frontend only ever sees one set of structs.

pub mod preferences;

use serde::{Deserialize, Deserializer, Serialize};

/// TIDAL occasionally sends integer counts as floats or strings; accept all
/// of them.
pub fn de_opt_i64<'de, D>(deserializer: D) -> Result<Option<i64>, D::Error>
where
    D: Deserializer<'de>,
{
    let value = Option::<serde_json::Value>::deserialize(deserializer)?;
    Ok(match value {
        None | Some(serde_json::Value::Null) => None,
        Some(serde_json::Value::Number(n)) => {
            n.as_i64().or_else(|| n.as_f64().map(|f| f.round() as i64))
        }
        Some(serde_json::Value::String(s)) => s
            .trim()
            .parse::<i64>()
            .ok()
            .or_else(|| s.trim().parse::<f64>().ok().map(|f| f.round() as i64)),
        _ => None,
    })
}

/// Treat `null` as an empty list.
pub fn de_vec_default<'de, D, T>(deserializer: D) -> Result<Vec<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Ok(Option::<Vec<T>>::deserialize(deserializer)?.unwrap_or_default())
}

pub fn de_i64_default<'de, D>(deserializer: D) -> Result<i64, D::Error>
where
    D: Deserializer<'de>,
{
    Ok(de_opt_i64(deserializer)?.unwrap_or(0))
}

pub fn de_bool_default<'de, D>(deserializer: D) -> Result<bool, D::Error>
where
    D: Deserializer<'de>,
{
    let value = Option::<serde_json::Value>::deserialize(deserializer)?;
    Ok(match value {
        None | Some(serde_json::Value::Null) => false,
        Some(serde_json::Value::Bool(b)) => b,
        Some(serde_json::Value::Number(n)) => n.as_i64().unwrap_or(0) != 0,
        Some(serde_json::Value::String(s)) => s == "true" || s == "1",
        _ => false,
    })
}

// ---------------- artwork ----------------

/// TIDAL's image CDN only serves a fixed set of sizes per aspect ratio and
/// answers anything else with 403, so a requested size is rounded up to the
/// next one that exists.
const SQUARE_SIZES: [u32; 7] = [80, 160, 320, 640, 750, 1080, 1280];
const WIDE_SIZES: [(u32, u32); 4] = [(160, 107), (480, 320), (750, 500), (1080, 720)];

/// Local placeholder shown for items without artwork.
pub const DEFAULT_COVER: &str = "/img/default-cover.svg";
/// Local placeholder shown for users without a profile picture.
pub const DEFAULT_AVATAR: &str = "/img/default-avatar.svg";

/// Square album and playlist covers. Artist pictures use a different size set.
pub fn image_url(uuid: &str, size: u32) -> String {
    let side = SQUARE_SIZES
        .into_iter()
        .find(|s| *s >= size)
        .unwrap_or(1280);
    square_image_url(uuid, side)
}

fn square_image_url(uuid: &str, side: u32) -> String {
    if uuid.is_empty() {
        return String::new();
    }
    format!(
        "https://resources.tidal.com/images/{}/{side}x{side}.jpg",
        uuid.replace('-', "/")
    )
}

/// 3:2 artwork URL for an image UUID (wide playlist covers, video thumbnails).
pub fn wide_image_url(uuid: &str, width: u32) -> String {
    if uuid.is_empty() {
        return String::new();
    }
    let (w, h) = WIDE_SIZES
        .into_iter()
        .find(|(w, _)| *w >= width)
        .unwrap_or(WIDE_SIZES[3]);
    format!(
        "https://resources.tidal.com/images/{}/{w}x{h}.jpg",
        uuid.replace('-', "/")
    )
}

/// One smaller rendition for a failed CDN image, never a retry loop.
pub fn smaller_image_url(url: &str) -> Option<String> {
    let (base, file) = url.rsplit_once('/')?;
    base.strip_prefix("https://resources.tidal.com/images/")?;
    let smaller = match file {
        "480x480.jpg" | "640x640.jpg" | "750x750.jpg" | "1080x1080.jpg" | "1280x1280.jpg" => {
            "320x320.jpg"
        }
        "480x320.jpg" | "750x500.jpg" | "1080x720.jpg" => "160x107.jpg",
        _ => return None,
    };
    Some(format!("{base}/{smaller}"))
}

// ---------------- proxy URLs ----------------

/// Same-origin proxy for a TIDAL media file (the CDNs send no CORS headers).
pub fn media_url(raw: &str) -> String {
    format!("/api/media?url={}", encode_query(raw))
}

/// Same-origin HLS proxy for a video playlist; it rewrites the URIs inside
/// the playlists so the browser never talks to TIDAL's video CDNs.
pub fn hls_url(raw: &str) -> String {
    format!("/api/video/hls?url={}", encode_query(raw))
}

/// Percent-encode a value for a query string (`application/x-www-form-urlencoded`).
pub fn encode_query(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'*' | b'-' | b'.' | b'_' => {
                out.push(byte as char)
            }
            b' ' => out.push_str("%20"),
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

// ---------------- artists ----------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Artist {
    #[serde(default, deserialize_with = "de_i64_default")]
    pub id: i64,
    #[serde(default)]
    pub name: String,
    /// Artwork UUID; `None` when the artist has no picture.
    #[serde(default)]
    pub picture: Option<String>,
    /// Credit type on a track or album: `MAIN`, `FEATURED`, `CONTRIBUTOR`.
    #[serde(default, rename = "type")]
    pub role: Option<String>,
    #[serde(default)]
    pub artist_types: Vec<String>,
    #[serde(default, deserialize_with = "de_opt_i64")]
    pub popularity: Option<i64>,
    /// Filled by the server for a logged-in user: artist is followed.
    #[serde(default)]
    pub followed: bool,
    /// Counts shown in the artist page header, filled by the server.
    #[serde(default, deserialize_with = "de_opt_i64")]
    pub music_size: Option<i64>,
    #[serde(default, deserialize_with = "de_opt_i64")]
    pub album_size: Option<i64>,
    #[serde(default, deserialize_with = "de_opt_i64")]
    pub mv_size: Option<i64>,
    /// Biography text, filled by the artist detail endpoint.
    #[serde(default)]
    pub brief_desc: Option<String>,
}

impl Artist {
    /// Square artist picture at about `size` pixels; empty without artwork.
    pub fn image(&self, size: u32) -> String {
        // Album sizes such as 640 and 1080 return 403 on many portraits.
        let side = match size {
            ..=320 => 320,
            321..=480 => 480,
            _ => 750,
        };
        square_image_url(self.picture.as_deref().unwrap_or(""), side)
    }

    pub fn image_or_default(&self, size: u32) -> String {
        non_empty_or(self.image(size), DEFAULT_AVATAR)
    }

    pub fn brief_desc(&self) -> String {
        self.brief_desc.clone().unwrap_or_default()
    }
}

// ---------------- albums ----------------

/// Album as embedded in a track.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct AlbumRef {
    #[serde(default, deserialize_with = "de_i64_default")]
    pub id: i64,
    #[serde(default, rename = "title")]
    pub name: String,
    #[serde(default)]
    pub cover: Option<String>,
    /// Epoch milliseconds of the release date.
    #[serde(default, deserialize_with = "de_opt_i64")]
    pub release_date: Option<i64>,
}

impl AlbumRef {
    pub fn cover(&self, size: u32) -> String {
        image_url(self.cover.as_deref().unwrap_or(""), size)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Album {
    #[serde(default, deserialize_with = "de_i64_default")]
    pub id: i64,
    #[serde(default, rename = "title")]
    pub name: String,
    #[serde(default)]
    pub cover: Option<String>,
    /// Total running time in seconds.
    #[serde(default, deserialize_with = "de_i64_default")]
    pub duration: i64,
    #[serde(default, deserialize_with = "de_i64_default")]
    pub number_of_tracks: i64,
    #[serde(default, deserialize_with = "de_i64_default")]
    pub number_of_videos: i64,
    /// Number of discs.
    #[serde(default, deserialize_with = "de_i64_default")]
    pub number_of_volumes: i64,
    /// Epoch milliseconds of the release date.
    #[serde(default, deserialize_with = "de_opt_i64")]
    pub publish_time: Option<i64>,
    #[serde(default)]
    pub copyright: Option<String>,
    #[serde(default)]
    pub label: Option<String>,
    /// `ALBUM`, `EP`, `SINGLE`, `EP/Single` (unknown which of the two) or
    /// empty when the listing did not say.
    #[serde(default, rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub explicit: bool,
    #[serde(default)]
    pub allow_streaming: bool,
    #[serde(default)]
    pub stream_ready: bool,
    #[serde(default)]
    pub audio_quality: Option<String>,
    #[serde(default, deserialize_with = "de_vec_default")]
    pub artists: Vec<Artist>,
    /// Only filled by the album detail endpoint.
    #[serde(default)]
    pub songs: Vec<Track>,
    /// Review text, when TIDAL has one.
    #[serde(default)]
    pub description: Option<String>,
    /// Filled by the server for a logged-in user: album is in the collection.
    #[serde(default)]
    pub subscribed: bool,
}

impl Album {
    pub fn cover(&self, size: u32) -> String {
        image_url(self.cover.as_deref().unwrap_or(""), size)
    }

    pub fn cover_or_default(&self, size: u32) -> String {
        non_empty_or(self.cover(size), DEFAULT_COVER)
    }

    pub fn artist_name(&self) -> String {
        join_names(self.artists.iter().map(|a| a.name.as_str()))
    }

    pub fn artist_id(&self) -> i64 {
        self.artists.first().map(|a| a.id).unwrap_or(0)
    }

    /// Human readable release type for cards and headers.
    pub fn display_type(&self) -> String {
        match self.kind.as_str() {
            "EP" => "EP".to_string(),
            "SINGLE" => "Single".to_string(),
            "EP/Single" => {
                if self.number_of_tracks <= 1 {
                    "Single".to_string()
                } else {
                    "EP".to_string()
                }
            }
            _ => "Album".to_string(),
        }
    }

    pub fn is_explicit(&self) -> bool {
        self.explicit
    }
}

// ---------------- tracks ----------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Track {
    #[serde(default, deserialize_with = "de_i64_default")]
    pub id: i64,
    #[serde(default, rename = "title")]
    pub name: String,
    /// Edition note such as `Remastered` or `Live`.
    #[serde(default)]
    pub version: Option<String>,
    /// Running time in seconds.
    #[serde(default, deserialize_with = "de_i64_default")]
    pub duration: i64,
    #[serde(default, deserialize_with = "de_bool_default")]
    pub explicit: bool,
    #[serde(default, deserialize_with = "de_bool_default")]
    pub allow_streaming: bool,
    #[serde(default, deserialize_with = "de_bool_default")]
    pub stream_ready: bool,
    #[serde(default, deserialize_with = "de_bool_default")]
    pub premium_only: bool,
    #[serde(default, deserialize_with = "de_opt_i64")]
    pub track_number: Option<i64>,
    /// Disc number.
    #[serde(default, deserialize_with = "de_opt_i64")]
    pub volume_number: Option<i64>,
    #[serde(default)]
    pub audio_quality: Option<String>,
    #[serde(
        default,
        deserialize_with = "de_opt_i64",
        skip_serializing_if = "Option::is_none"
    )]
    pub bit_depth: Option<i64>,
    #[serde(
        default,
        deserialize_with = "de_opt_i64",
        skip_serializing_if = "Option::is_none"
    )]
    pub sample_rate: Option<i64>,
    #[serde(default, deserialize_with = "de_vec_default")]
    pub artists: Vec<Artist>,
    #[serde(default)]
    pub album: Option<AlbumRef>,
    #[serde(default, deserialize_with = "de_opt_i64")]
    pub popularity: Option<i64>,
    #[serde(default)]
    pub isrc: Option<String>,
    #[serde(default)]
    pub copyright: Option<String>,
    /// Position inside the list the track was loaded from, when known.
    #[serde(default, deserialize_with = "de_opt_i64")]
    pub index: Option<i64>,
}

impl Track {
    pub fn artist_refs(&self) -> &[Artist] {
        &self.artists
    }

    pub fn artist_names(&self) -> String {
        join_names(self.artists.iter().map(|a| a.name.as_str()))
    }

    pub fn artist_ids(&self) -> Vec<i64> {
        self.artists.iter().map(|a| a.id).collect()
    }

    pub fn album_ref(&self) -> Option<&AlbumRef> {
        self.album.as_ref()
    }

    pub fn album_name(&self) -> String {
        self.album
            .as_ref()
            .map(|a| a.name.clone())
            .unwrap_or_default()
    }

    pub fn album_id(&self) -> i64 {
        self.album.as_ref().map(|a| a.id).unwrap_or(0)
    }

    pub fn cover(&self, size: u32) -> String {
        self.album
            .as_ref()
            .map(|a| a.cover(size))
            .unwrap_or_default()
    }

    pub fn cover_or_default(&self, size: u32) -> String {
        non_empty_or(self.cover(size), DEFAULT_COVER)
    }

    pub fn duration_ms(&self) -> i64 {
        self.duration * 1000
    }

    pub fn explicit(&self) -> bool {
        self.explicit
    }

    /// Disc the track belongs to; albums always have at least disc 1.
    pub fn disc(&self) -> i64 {
        self.volume_number.filter(|d| *d > 0).unwrap_or(1)
    }

    /// The edition note, when there is one.
    pub fn sub_title(&self) -> String {
        self.version
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .unwrap_or_default()
            .to_string()
    }

    /// A track can only be streamed with a playback-capable login and when
    /// TIDAL allows streaming it at all.
    pub fn is_playable(&self, can_stream: bool) -> bool {
        can_stream && self.allow_streaming && self.stream_ready
    }

    pub fn unplayable_reason(&self) -> &'static str {
        if !self.allow_streaming || !self.stream_ready {
            "暂不可用"
        } else {
            "登录后播放"
        }
    }

    /// Detailed catalog quality.  The catalog normally exposes the tier only;
    /// exact bit depth and sample rate are filled in by a playback manifest.
    pub fn quality_detail(&self) -> String {
        audio_quality_detail(
            self.audio_quality.as_deref(),
            self.bit_depth,
            self.sample_rate,
        )
    }
}

fn join_names<'a>(names: impl Iterator<Item = &'a str>) -> String {
    let names: Vec<String> = names
        .map(|n| n.trim().to_string())
        .filter(|n| !n.is_empty())
        .collect();
    if names.is_empty() {
        "未知歌手".to_string()
    } else {
        names.join(" / ")
    }
}

fn non_empty_or(value: String, fallback: &str) -> String {
    if value.is_empty() {
        fallback.to_string()
    } else {
        value
    }
}

// ---------------- playlists & mixes ----------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct PlaylistCreator {
    #[serde(default, deserialize_with = "de_i64_default")]
    pub id: i64,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub picture: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Playlist {
    /// Playlist UUID, or the mix id for mixes.
    #[serde(default)]
    pub id: String,
    #[serde(default, rename = "title")]
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
    /// Short second line (mix subtitle or promoted artists).
    #[serde(default)]
    pub subtitle: Option<String>,
    /// Square artwork UUID.
    #[serde(default)]
    pub cover: Option<String>,
    /// 3:2 artwork UUID.
    #[serde(default)]
    pub wide_image: Option<String>,
    /// Ready-made artwork URL (mixes); wins over the UUIDs when present.
    #[serde(default)]
    pub image_url: Option<String>,
    #[serde(default, deserialize_with = "de_i64_default")]
    pub number_of_tracks: i64,
    #[serde(default, deserialize_with = "de_i64_default")]
    pub number_of_videos: i64,
    /// Total running time in seconds.
    #[serde(default, deserialize_with = "de_i64_default")]
    pub duration: i64,
    #[serde(default)]
    pub creator: Option<PlaylistCreator>,
    /// Epoch milliseconds of the creation / last change.
    #[serde(default, deserialize_with = "de_opt_i64")]
    pub created_time: Option<i64>,
    #[serde(default, deserialize_with = "de_opt_i64")]
    pub update_time: Option<i64>,
    /// `EDITORIAL`, `USER`, `ARTIST` …
    #[serde(default, rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub public: bool,
    /// First page of tracks, filled by the detail endpoint.
    #[serde(default)]
    pub tracks: Vec<Track>,
    /// Number of source-list entries represented by `tracks` and omitted videos.
    #[serde(default, deserialize_with = "de_i64_default")]
    pub loaded_items: i64,
    /// Number of items in the whole list.
    #[serde(default, deserialize_with = "de_i64_default")]
    pub total: i64,
    /// Filled by the server for a logged-in user.
    #[serde(default)]
    pub subscribed: bool,
    /// TIDAL "mix" (personalized radio) rather than a regular playlist.
    #[serde(default)]
    pub is_mix: bool,
}

impl Playlist {
    /// Playlist artwork at about `size` pixels, preferring the square crop.
    pub fn cover(&self, size: u32) -> String {
        if let Some(url) = self.image_url.as_deref().filter(|u| !u.is_empty()) {
            return url.to_string();
        }
        if let Some(uuid) = self.cover.as_deref().filter(|u| !u.is_empty()) {
            return image_url(uuid, size);
        }
        wide_image_url(self.wide_image.as_deref().unwrap_or(""), size)
    }

    pub fn cover_or_default(&self, size: u32) -> String {
        non_empty_or(self.cover(size), DEFAULT_COVER)
    }

    pub fn count(&self) -> i64 {
        if self.number_of_tracks > 0 {
            self.number_of_tracks
        } else {
            self.total
        }
    }

    pub fn creator_name(&self) -> String {
        match self.creator.as_ref().map(|c| c.name.trim()) {
            Some(name) if !name.is_empty() => name.to_string(),
            _ => "TIDAL".to_string(),
        }
    }

    /// TIDAL user id of the creator; `0` for TIDAL's own editorial playlists.
    pub fn creator_id(&self) -> i64 {
        self.creator.as_ref().map(|c| c.id).unwrap_or(0)
    }

    pub fn is_private(&self) -> bool {
        self.kind == "USER" && !self.public
    }
}

// ---------------- videos ----------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Video {
    #[serde(default, deserialize_with = "de_i64_default")]
    pub id: i64,
    #[serde(default, rename = "title")]
    pub name: String,
    #[serde(default)]
    pub image_id: Option<String>,
    /// Running time in seconds.
    #[serde(default, deserialize_with = "de_i64_default")]
    pub duration: i64,
    /// Epoch milliseconds of the release date.
    #[serde(default, deserialize_with = "de_opt_i64")]
    pub publish_time: Option<i64>,
    #[serde(default)]
    pub quality: Option<String>,
    #[serde(default, deserialize_with = "de_bool_default")]
    pub explicit: bool,
    #[serde(default, deserialize_with = "de_bool_default")]
    pub stream_ready: bool,
    #[serde(default, deserialize_with = "de_bool_default")]
    pub allow_streaming: bool,
    #[serde(default, deserialize_with = "de_vec_default")]
    pub artists: Vec<Artist>,
    #[serde(default)]
    pub album: Option<AlbumRef>,
    /// e.g. `Music Video`
    #[serde(default, rename = "type")]
    pub kind: Option<String>,
    /// Filled by the server for a logged-in user: video is in the collection.
    #[serde(default)]
    pub liked: bool,
}

impl Video {
    pub fn display_name(&self) -> String {
        self.name.clone()
    }

    /// 3:2 thumbnail at about `size` pixels wide.
    pub fn cover_url(&self, size: u32) -> String {
        wide_image_url(self.image_id.as_deref().unwrap_or(""), size)
    }

    /// 3:2 thumbnail, or the placeholder when the video has none.
    pub fn cover_or_default(&self, size: u32) -> String {
        non_empty_or(self.cover_url(size), DEFAULT_COVER)
    }

    /// Release date as `YYYY年MM月DD日`; empty when unknown.
    pub fn publish_date(&self) -> String {
        self.publish_time
            .filter(|ms| *ms > 0)
            .map(crate::format_date_ms)
            .unwrap_or_default()
    }

    /// `(artist id, artist names)` of the main artist.
    pub fn artist(&self) -> (i64, String) {
        let first = self.artists.first();
        (
            first.map(|a| a.id).unwrap_or(0),
            join_names(self.artists.iter().map(|a| a.name.as_str())),
        )
    }
}

// ---------------- users ----------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Subscription {
    /// e.g. `HIFI_PLUS`, `HIFI`, `FREE_TRIAL`
    #[serde(default, rename = "type")]
    pub kind: Option<String>,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub expires: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct UserProfile {
    #[serde(default, deserialize_with = "de_i64_default")]
    pub id: i64,
    /// Display name: username, else first and last name.
    #[serde(default)]
    pub nickname: String,
    #[serde(default)]
    pub username: Option<String>,
    #[serde(default)]
    pub picture: Option<String>,
    #[serde(default)]
    pub email: Option<String>,
    #[serde(default)]
    pub country: Option<String>,
    #[serde(default)]
    pub subscription: Option<Subscription>,
}

impl UserProfile {
    /// Profile picture at about `size` pixels.
    pub fn avatar(&self, size: u32) -> String {
        non_empty_or(
            image_url(self.picture.as_deref().unwrap_or(""), size),
            DEFAULT_AVATAR,
        )
    }
}

// ---------------- lyrics ----------------

pub mod lyrics;
pub use lyrics::LyricSource;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct LyricPayload {
    pub source: Option<LyricSource>,
    pub lrc: Option<LyricText>,
    pub tlyric: Option<LyricText>,
    pub romalrc: Option<LyricText>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct LyricText {
    #[serde(default)]
    pub lyric: String,
}

// ---------------- editorial pages ----------------

/// One item of an editorial module.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PageItem {
    Playlist(Playlist),
    Album(Album),
    Track(Track),
    Artist(Artist),
    Video(Video),
    /// Link to another editorial page (genres, moods, decades …).
    Link(PageLink),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct PageLink {
    pub title: String,
    /// Path of the linked page, e.g. `pages/genre_pop`.
    pub path: String,
    /// Artwork UUID, when the link has one.
    #[serde(default)]
    pub image: Option<String>,
}

/// One group of the explore page's links: 流派, 心情与场景, 年代 …
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct PageLinkGroup {
    pub title: String,
    pub links: Vec<PageLink>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct PageModule {
    /// TIDAL module type, e.g. `PLAYLIST_LIST`, `ALBUM_LIST`.
    pub kind: String,
    pub title: String,
    pub items: Vec<PageItem>,
    /// Number of items in the whole module.
    pub total: i64,
    /// Paging endpoint for the rest of this module's items.
    #[serde(default)]
    pub data_path: Option<String>,
    /// Page holding the full module, when TIDAL offers a "view all".
    #[serde(default)]
    pub more_path: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Page {
    pub title: String,
    pub modules: Vec<PageModule>,
}

/// A page of a module's items, as returned by the paging endpoint.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct PageData {
    pub items: Vec<PageItem>,
    pub total: i64,
    pub limit: i64,
    pub offset: i64,
}

// ---------------- collection ----------------

/// Ids of everything in the user's collection.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct LikedIds {
    #[serde(default)]
    pub tracks: Vec<i64>,
    #[serde(default)]
    pub albums: Vec<i64>,
    #[serde(default)]
    pub artists: Vec<i64>,
    #[serde(default)]
    pub videos: Vec<i64>,
    #[serde(default)]
    pub playlists: Vec<String>,
}

// ---------------- genres ----------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Genre {
    pub name: String,
    /// Path segment used by the genre listings, e.g. `Hiphop`.
    pub path: String,
    #[serde(default)]
    pub image: Option<String>,
    #[serde(default)]
    pub has_playlists: bool,
    #[serde(default)]
    pub has_albums: bool,
    #[serde(default)]
    pub has_tracks: bool,
    #[serde(default)]
    pub has_videos: bool,
}

// ---------------- search ----------------

/// One page of a list endpoint.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ItemsPage<T> {
    pub items: Vec<T>,
    /// Source positions consumed when some entries could not be hydrated.
    #[serde(default)]
    pub loaded_items: usize,
    pub total: i64,
    pub limit: i64,
    pub offset: i64,
}

impl<T> ItemsPage<T> {
    pub fn source_len(&self) -> usize {
        self.loaded_items.max(self.items.len())
    }

    /// Whether another page follows this one.
    pub fn has_more(&self) -> bool {
        self.offset.saturating_add(self.source_len() as i64) < self.total
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct SearchResults {
    #[serde(default)]
    pub tracks: ItemsPage<Track>,
    #[serde(default)]
    pub albums: ItemsPage<Album>,
    #[serde(default)]
    pub artists: ItemsPage<Artist>,
    #[serde(default)]
    pub playlists: ItemsPage<Playlist>,
    #[serde(default)]
    pub videos: ItemsPage<Video>,
}

// ---------------- formatting ----------------

pub fn format_duration(ms: i64) -> String {
    if ms <= 0 {
        return String::new();
    }
    let total = (ms / 1000) as u64;
    let hours = total / 3600;
    let minutes = (total % 3600) / 60;
    let seconds = total % 60;
    if hours != 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

/// Only show a resolution supplied by the catalog, stream or download.
/// Older downloads used short names rather than TIDAL's enum values.
pub fn audio_quality_detail(
    value: Option<&str>,
    bit_depth: Option<i64>,
    sample_rate: Option<i64>,
) -> String {
    let raw = value.unwrap_or_default().trim();
    let mut parts = Vec::new();
    if !raw.is_empty() {
        parts.push(match raw.to_ascii_uppercase().as_str() {
            "HI_RES_LOSSLESS" | "HI-RES" => "Hi-Res Lossless".to_string(),
            "LOSSLESS" => "Lossless".to_string(),
            "HIGH" | "AAC 320K" => "High · AAC 320 kbps".to_string(),
            "LOW" | "AAC 96K" => "Low · AAC 96 kbps".to_string(),
            "DOLBY_ATMOS" | "ATMOS" => "Dolby Atmos".to_string(),
            _ => raw.replace('_', " "),
        });
    }
    if let Some(bits) = bit_depth.filter(|&v| v > 0) {
        parts.push(format!("{bits} bit"));
    }
    if let Some(rate) = sample_rate.filter(|&v| v > 0) {
        parts.push(format!("{} kHz", rate as f64 / 1000.0));
    }
    if parts.is_empty() {
        "音质未知".into()
    } else {
        parts.join(" · ")
    }
}

#[cfg(test)]
#[test]
fn quality_uses_only_known_resolution() {
    let track: Track = serde_json::from_str(r#"{"title":"legacy"}"#).unwrap();
    assert_eq!(track.quality_detail(), "音质未知");
    assert_eq!(
        audio_quality_detail(Some("LOSSLESS"), None, None),
        "Lossless"
    );
    assert_eq!(
        audio_quality_detail(Some("HI_RES_LOSSLESS"), Some(24), Some(96000)),
        "Hi-Res Lossless · 24 bit · 96 kHz"
    );
    assert_eq!(
        audio_quality_detail(Some("FLAC"), Some(0), Some(44100)),
        "FLAC · 44.1 kHz"
    );
}

pub fn format_track_time(seconds: f64) -> String {
    if seconds <= 0.0 {
        return String::new();
    }
    let total = seconds as u64;
    format!("{}:{:02}", total / 60, total % 60)
}

/// `YYYY年MM月DD日` (UTC); empty for a missing date.
pub fn format_date_ms(ms: i64) -> String {
    if ms <= 0 {
        return String::new();
    }
    let (year, month, day) = civil_from_days(ms.div_euclid(86_400_000));
    format!("{year}年{month:02}月{day:02}日")
}

/// Days since 1970-01-01 to a proleptic Gregorian date.
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if month <= 2 { year + 1 } else { year }, month, day)
}

#[cfg(test)]
mod artwork_tests {
    use super::*;

    #[test]
    fn artists_use_portrait_sizes_without_changing_album_covers() {
        let artist = Artist {
            picture: Some("aa-bb".into()),
            ..Artist::default()
        };
        for (requested, side) in [(320, 320), (450, 480), (512, 750), (1024, 750)] {
            assert_eq!(
                artist.image(requested),
                format!("https://resources.tidal.com/images/aa/bb/{side}x{side}.jpg")
            );
        }
        assert_eq!(Artist::default().image_or_default(512), DEFAULT_AVATAR);
        assert!(image_url("aa-bb", 512).ends_with("/640x640.jpg"));
        assert!(image_url("aa-bb", 1024).ends_with("/1080x1080.jpg"));
    }

    #[test]
    fn artwork_retries_are_bounded_and_keep_the_aspect_ratio() {
        for (src, retry) in [
            (image_url("aa-bb", 640), image_url("aa-bb", 320)),
            (image_url("aa-bb", 750), image_url("aa-bb", 320)),
            (wide_image_url("aa-bb", 480), wide_image_url("aa-bb", 160)),
        ] {
            assert_eq!(smaller_image_url(&src), Some(retry.clone()));
            assert_eq!(smaller_image_url(&retry), None);
        }
        for src in [
            DEFAULT_AVATAR,
            DEFAULT_COVER,
            "blob:test",
            "https://example.org/640x640.jpg",
        ] {
            assert_eq!(smaller_image_url(src), None);
        }
    }
}
