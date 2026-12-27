//! Conversions from TIDAL's legacy v1 JSON into the shared models.

use serde_json::Value;
use shared::{
    Album, AlbumRef, Artist, ItemsPage, Playlist, PlaylistCreator, Track, UserProfile, Video,
};

/// Integer field that may also arrive as a float or a numeric string.
pub fn opt_i64(v: &Value, key: &str) -> Option<i64> {
    match v.get(key) {
        Some(Value::Number(n)) => n.as_i64().or_else(|| n.as_f64().map(|f| f.round() as i64)),
        Some(Value::String(s)) => s
            .trim()
            .parse::<i64>()
            .ok()
            .or_else(|| s.trim().parse::<f64>().ok().map(|f| f.round() as i64)),
        _ => None,
    }
}

pub fn i64_or(v: &Value, key: &str) -> i64 {
    opt_i64(v, key).unwrap_or(0)
}

pub fn bool_or(v: &Value, key: &str) -> bool {
    match v.get(key) {
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_i64().unwrap_or(0) != 0,
        Some(Value::String(s)) => s == "true" || s == "1",
        _ => false,
    }
}

/// Non-empty string field.
pub fn opt_str(v: &Value, key: &str) -> Option<String> {
    v.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_string)
}

pub fn str_or(v: &Value, key: &str) -> String {
    opt_str(v, key).unwrap_or_default()
}

pub fn strings(v: &Value, key: &str) -> Vec<String> {
    v.get(key)
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

fn array<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    v.get(key)
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[])
}

/// Epoch milliseconds of an ISO 8601 date (`2025-01-15` or
/// `2025-01-15T10:20:30.000+0000`); `None` when it is not one.
pub fn iso_to_epoch_ms(text: &str) -> Option<i64> {
    let text = text.trim();
    let bytes = text.as_bytes();
    if bytes.len() < 10 || bytes[4] != b'-' || bytes[7] != b'-' {
        return None;
    }
    let number = |from: usize, to: usize| text.get(from..to)?.parse::<i64>().ok();
    let year = number(0, 4)?;
    let month = number(5, 7)?;
    let day = number(8, 10)?;
    let mut hour = 0;
    let mut minute = 0;
    let mut second = 0;
    let mut millis = 0;
    let mut offset_ms = 0;
    if let Some(time) = text
        .get(10..)
        .map(|rest| rest.trim_start_matches(['T', ' ', 't']))
    {
        if time.len() >= 5 {
            hour = number(11, 13).unwrap_or(0).max(0);
            minute = number(14, 16).unwrap_or(0).max(0);
        }
        if time.len() >= 8 {
            second = number(17, 19).unwrap_or(0).max(0);
        }
        let mut rest = time;
        if let Some(start) = rest.find('.') {
            let fraction: String = rest[start + 1..]
                .chars()
                .take_while(char::is_ascii_digit)
                .collect();
            millis = match fraction.len() {
                0 => 0,
                1 => fraction.parse::<i64>().unwrap_or(0) * 100,
                2 => fraction.parse::<i64>().unwrap_or(0) * 10,
                _ => fraction[..3].parse::<i64>().unwrap_or(0),
            };
            rest = &rest[start + 1..];
            rest = rest.trim_start_matches(|c: char| c.is_ascii_digit());
        }
        if let Some(sign) = rest.find(['+', '-']) {
            let zone = &rest[sign..];
            let digits: String = zone[1..]
                .chars()
                .take_while(|c| c.is_ascii_digit())
                .collect();
            if digits.len() >= 4 {
                let hours = digits[0..2].parse::<i64>().unwrap_or(0);
                let minutes = digits[2..4].parse::<i64>().unwrap_or(0);
                offset_ms = (hours * 3600 + minutes * 60) * 1000;
                if zone.starts_with('-') {
                    offset_ms = -offset_ms;
                }
            }
        }
    }
    let days = days_from_civil(year, month, day);
    Some((days * 86_400 + hour * 3600 + minute * 60 + second) * 1000 + millis - offset_ms)
}

/// Days since 1970-01-01 of a proleptic Gregorian date.
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let year_of_era = year - era * 400;
    let day_of_year = (153 * (if month > 2 { month - 3 } else { month + 9 }) + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

pub fn artist(v: &Value) -> Artist {
    Artist {
        id: i64_or(v, "id"),
        name: str_or(v, "name"),
        picture: opt_str(v, "picture"),
        role: opt_str(v, "type"),
        artist_types: strings(v, "artistTypes"),
        popularity: opt_i64(v, "popularity"),
        ..Artist::default()
    }
}

pub fn artists(v: &Value) -> Vec<Artist> {
    array(v, "artists").iter().map(artist).collect()
}

pub fn album_ref(v: &Value) -> Option<AlbumRef> {
    let album = v
        .get("item")
        .unwrap_or(v)
        .get("album")
        .filter(|a| a.is_object())?;
    Some(AlbumRef {
        id: i64_or(album, "id"),
        name: str_or(album, "title"),
        cover: opt_str(album, "cover"),
        release_date: opt_str(album, "releaseDate").and_then(|d| iso_to_epoch_ms(&d)),
    })
}

pub fn track(v: &Value, index: Option<i64>) -> Track {
    // The position, when the caller did not pass one, is on the wrapper
    // (`{index, item}`), not on the track itself.
    let index = index.or_else(|| opt_i64(v, "index"));
    let v = v.get("item").filter(|i| i.is_object()).unwrap_or(v);
    Track {
        id: i64_or(v, "id"),
        name: str_or(v, "title"),
        version: opt_str(v, "version"),
        duration: i64_or(v, "duration"),
        explicit: bool_or(v, "explicit"),
        allow_streaming: bool_or(v, "allowStreaming"),
        stream_ready: bool_or(v, "streamReady"),
        premium_only: bool_or(v, "premiumStreamingOnly"),
        track_number: opt_i64(v, "trackNumber"),
        volume_number: opt_i64(v, "volumeNumber"),
        audio_quality: opt_str(v, "audioQuality"),
        bit_depth: opt_i64(v, "bitDepth"),
        sample_rate: opt_i64(v, "sampleRate"),
        artists: artists(v),
        album: album_ref(v),
        popularity: opt_i64(v, "popularity"),
        isrc: opt_str(v, "isrc"),
        copyright: opt_str(v, "copyright"),
        index,
    }
}

pub fn album(v: &Value) -> Album {
    Album {
        id: i64_or(v, "id"),
        name: str_or(v, "title"),
        cover: opt_str(v, "cover"),
        duration: i64_or(v, "duration"),
        number_of_tracks: i64_or(v, "numberOfTracks"),
        number_of_videos: i64_or(v, "numberOfVideos"),
        number_of_volumes: i64_or(v, "numberOfVolumes"),
        publish_time: opt_str(v, "releaseDate").and_then(|d| iso_to_epoch_ms(&d)),
        copyright: opt_str(v, "copyright"),
        label: opt_str(v, "label"),
        kind: str_or(v, "type"),
        version: opt_str(v, "version"),
        explicit: bool_or(v, "explicit"),
        allow_streaming: bool_or(v, "allowStreaming"),
        stream_ready: bool_or(v, "streamReady"),
        audio_quality: opt_str(v, "audioQuality"),
        artists: artists(v),
        ..Album::default()
    }
}

pub fn playlist(v: &Value) -> Playlist {
    let v = v.get("item").filter(|i| i.is_object()).unwrap_or(v);
    let creator = v
        .get("creator")
        .filter(|c| c.is_object())
        .map(|c| PlaylistCreator {
            id: i64_or(c, "id"),
            name: str_or(c, "name"),
            picture: opt_str(c, "picture"),
        });
    let promoted: Vec<String> = array(v, "promotedArtists")
        .iter()
        .filter_map(|a| opt_str(a, "name"))
        .collect();
    Playlist {
        id: opt_str(v, "uuid").unwrap_or_default(),
        name: str_or(v, "title"),
        description: opt_str(v, "description"),
        subtitle: (!promoted.is_empty()).then(|| promoted.join(" / ")),
        cover: opt_str(v, "squareImage"),
        wide_image: opt_str(v, "image"),
        number_of_tracks: i64_or(v, "numberOfTracks"),
        number_of_videos: i64_or(v, "numberOfVideos"),
        duration: i64_or(v, "duration"),
        creator,
        created_time: opt_str(v, "created")
            .or_else(|| opt_str(v, "dateAdded"))
            .and_then(|d| iso_to_epoch_ms(&d)),
        update_time: opt_str(v, "lastUpdated").and_then(|d| iso_to_epoch_ms(&d)),
        kind: str_or(v, "type"),
        public: bool_or(v, "publicPlaylist"),
        ..Playlist::default()
    }
}

/// A mix (personalized radio) as a playlist: `pages` carry them with
/// ready-made artwork and no track count.
pub fn mix(v: &Value) -> Playlist {
    let v = v.get("mix").filter(|m| m.is_object()).unwrap_or(v);
    let large = v
        .pointer("/images/LARGE/url")
        .or_else(|| v.pointer("/images/MEDIUM/url"))
        .or_else(|| v.pointer("/images/SMALL/url"))
        .and_then(Value::as_str)
        .map(str::to_string);
    let cover = v
        .pointer("/images/LARGE/url")
        .and_then(Value::as_str)
        .and_then(image_uuid_of);
    Playlist {
        id: opt_str(v, "id").unwrap_or_default(),
        name: str_or(v, "title"),
        description: opt_str(v, "description"),
        subtitle: opt_str(v, "subTitle"),
        cover,
        image_url: large,
        kind: "MIX".to_string(),
        public: true,
        is_mix: true,
        ..Playlist::default()
    }
}

/// The image UUID inside a `resources.tidal.com/images/<uuid>/…` URL.
fn image_uuid_of(url: &str) -> Option<String> {
    let rest = url.split("/images/").nth(1)?;
    let mut parts: Vec<&str> = rest.split('/').collect();
    parts.pop();
    let uuid = parts.join("-");
    (!uuid.is_empty()).then_some(uuid)
}

pub fn video(v: &Value) -> Video {
    let v = v.get("item").filter(|i| i.is_object()).unwrap_or(v);
    Video {
        id: i64_or(v, "id"),
        name: str_or(v, "title"),
        image_id: opt_str(v, "imageId"),
        duration: i64_or(v, "duration"),
        publish_time: opt_str(v, "releaseDate").and_then(|d| iso_to_epoch_ms(&d)),
        quality: opt_str(v, "quality"),
        explicit: bool_or(v, "explicit"),
        stream_ready: bool_or(v, "streamReady"),
        allow_streaming: bool_or(v, "allowStreaming"),
        artists: artists(v),
        album: album_ref(v),
        kind: opt_str(v, "type"),
        ..Video::default()
    }
}

/// A user's subscription, as far as TIDAL tells.
pub fn subscription(v: &Value) -> shared::Subscription {
    shared::Subscription {
        kind: opt_str(v, "type"),
        status: opt_str(v, "status"),
        expires: opt_str(v, "expires"),
    }
}

/// Profile from a user object: the legacy shape (`firstName`, `lastName`,
/// `countryCode`, `picture`) or the official `/users/me` attributes.
pub fn user_profile(v: &Value, subscription: Option<shared::Subscription>) -> UserProfile {
    let username = opt_str(v, "username");
    let full_name = [opt_str(v, "firstName"), opt_str(v, "lastName")]
        .map(|part| part.unwrap_or_default())
        .join(" ")
        .trim()
        .to_string();
    UserProfile {
        id: i64_or(v, "id"),
        nickname: username
            .clone()
            .or_else(|| (!full_name.is_empty()).then_some(full_name))
            .unwrap_or_else(|| "TIDAL 用户".to_string()),
        username,
        picture: opt_str(v, "picture").or_else(|| opt_str(v, "imageId")),
        email: opt_str(v, "email"),
        country: opt_str(v, "countryCode")
            .or_else(|| opt_str(v, "country"))
            .map(|country| country.to_ascii_uppercase()),
        subscription,
    }
}

/// Read a paged list: `{items, totalNumberOfItems, limit, offset}` or a bare
/// array. `map` receives the list entries (for favorites that is the entry
/// with `{created, item}`, not the item itself).
pub fn items_page<T>(v: &Value, map: impl Fn(&Value) -> T) -> ItemsPage<T> {
    let (items, total, limit, offset) = match v {
        Value::Array(list) => (list.as_slice(), list.len() as i64, list.len() as i64, 0),
        _ => {
            let items = array(v, "items");
            let total = opt_i64(v, "totalNumberOfItems")
                .or_else(|| opt_i64(v, "total"))
                .unwrap_or(items.len() as i64);
            (
                items,
                total,
                opt_i64(v, "limit").unwrap_or(items.len() as i64),
                opt_i64(v, "offset").unwrap_or(0),
            )
        }
    };
    ItemsPage {
        items: items.iter().map(map).collect(),
        loaded_items: items.len(),
        total,
        limit,
        offset,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_iso_dates() {
        assert_eq!(iso_to_epoch_ms("2026-12-22"), Some(1_797_897_600_000));
        assert_eq!(
            iso_to_epoch_ms("2025-01-15T10:20:30.500+0000"),
            iso_to_epoch_ms("2025-01-15").map(|ms| ms + 37_230_500)
        );
        assert_eq!(
            iso_to_epoch_ms("2025-01-15T10:20:30+0200"),
            iso_to_epoch_ms("2025-01-15").map(|ms| ms + 8 * 3_600_000 + 20 * 60_000 + 30_000)
        );
        assert_eq!(iso_to_epoch_ms("yesterday"), None);
    }

    #[test]
    fn reads_tracks_and_wrapped_items() {
        let v = json!({"id": 7, "title": "Song", "duration": 180, "allowStreaming": true, "streamReady": true,
            "artists": [{"id": 1, "name": "A"}], "album": {"id": 2, "title": "Al", "cover": "c-1", "releaseDate": "2026-12-22"}});
        let t = track(&v, Some(3));
        assert_eq!(t.id, 7);
        assert_eq!(t.name, "Song");
        assert_eq!(t.album.as_ref().unwrap().name, "Al");
        assert_eq!(
            t.album.as_ref().unwrap().release_date,
            Some(1_797_897_600_000)
        );
        assert_eq!(t.index, Some(3));
        let wrapped = json!({"item": v, "type": "track", "index": 100000});
        assert_eq!(track(&wrapped, None).id, 7);
        assert_eq!(track(&wrapped, None).index, Some(100_000));
    }

    #[test]
    fn paged_lists_accept_arrays() {
        let page = items_page(&json!([{"id": 1}, {"id": 2}]), |v| i64_or(v, "id"));
        assert_eq!(page.items, vec![1, 2]);
        assert_eq!(page.total, 2);
        let page = items_page(
            &json!({"items": [{"id": 1}], "totalNumberOfItems": 40, "limit": 30, "offset": 0}),
            |v| i64_or(v, "id"),
        );
        assert_eq!(page.total, 40);
        assert!(page.has_more());
    }

    #[test]
    fn mixes_carry_their_artwork() {
        let v = json!({"id": "abc", "title": "My Mix 1", "subTitle": "mix", "mixType": "DAILY_MIX",
            "images": {"LARGE": {"url": "https://resources.tidal.com/images/aa/bb/cc/dd/ee/750x750.jpg", "width": 750}}});
        let m = mix(&v);
        assert!(m.is_mix);
        assert_eq!(m.id, "abc");
        assert!(
            m.cover(512)
                .starts_with("https://resources.tidal.com/images/")
        );
    }
}
