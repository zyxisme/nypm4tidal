//! Lyrics only. Requests use fixed origins and the credential-free HTTP client.
use crate::AppState;
use base64::{Engine, engine::general_purpose::STANDARD};
use reqwest::{Client, RequestBuilder};
use serde_json::{Value, json};
use shared::{LyricPayload, LyricSource as Source, LyricText, Track};
use std::time::Duration;
use tidal_api::{ApiError, Result};
use tokio::time::timeout;

const NETEASE: &str = "https://music.163.com/api";
const QQ: &str = "https://u.y.qq.com/cgi-bin/musicu.fcg";
const LRCLIB: &str = "https://lrclib.net/api/search";

fn unavailable() -> ApiError {
    ApiError::upstream(502, "歌词源暂时不可用，请切换来源或重试")
}

async fn request(builder: RequestBuilder) -> Result<Value> {
    let mut response = builder
        .header(
            "User-Agent",
            concat!(
                "nypm4tidal/",
                env!("CARGO_PKG_VERSION"),
                " (https://github.com/zyxisme/nypm4tidal)"
            ),
        )
        .timeout(Duration::from_secs(4))
        .send()
        .await
        .map_err(|_| unavailable())?;
    if !response.status().is_success() {
        return Err(unavailable());
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| unavailable())? {
        if body.len() + chunk.len() > 2 * 1024 * 1024 {
            return Err(unavailable());
        }
        body.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&body).map_err(|_| unavailable())
}

fn normalize(text: &str) -> String {
    text.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

struct Song<'a> {
    title: &'a str,
    artist: &'a str,
    duration: i64,
}

impl<'a> Song<'a> {
    fn from_track(track: &'a Track) -> Option<Self> {
        let title = track.name.trim();
        let artist = track.artists.first()?.name.trim();
        if normalize(title).is_empty() || normalize(artist).is_empty() {
            return None;
        }
        Some(Self {
            title,
            artist,
            duration: track.duration,
        })
    }

    fn query(&self) -> String {
        format!("{} {}", self.title, self.artist)
    }

    /// Cross-service IDs are unrelated. Never use the first result blindly.
    fn best<'b>(&self, source: Source, rows: &'b Value) -> Option<&'b Value> {
        let title = normalize(self.title);
        let artist = normalize(self.artist);
        rows.as_array()?
            .iter()
            .filter_map(|row| {
                let (name, credits, seconds) = match source {
                    Source::Netease => (
                        &row["name"],
                        &row["artists"],
                        row["duration"].as_f64()? / 1000.0,
                    ),
                    Source::Qq => (&row["name"], &row["singer"], row["interval"].as_f64()?),
                    Source::Lrclib => (
                        &row["trackName"],
                        &row["artistName"],
                        row["duration"].as_f64()?,
                    ),
                    _ => return None,
                };
                let same_artist = match credits {
                    Value::Array(artists) => artists
                        .iter()
                        .any(|a| a["name"].as_str().is_some_and(|n| normalize(n) == artist)),
                    Value::String(names) => {
                        normalize(names) == artist
                            || names.split([',', '&', ';']).any(|n| normalize(n) == artist)
                    }
                    _ => false,
                };
                let diff = (seconds - self.duration as f64).abs();
                if !same_artist
                    || normalize(name.as_str()?) != title
                    || (self.duration > 0 && diff > 4.0)
                {
                    return None;
                }
                Some((row, diff))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(row, _)| row)
    }
}

fn text(value: &Value) -> Option<LyricText> {
    let lyric = value.as_str()?.trim();
    (!lyric.is_empty() && lyric.len() <= 256 * 1024).then(|| LyricText {
        lyric: lyric.into(),
    })
}

async fn netease(http: &Client, base: &str, song: &Song<'_>) -> Result<LyricPayload> {
    let get = |path: &str| {
        http.get(format!("{base}/{path}"))
            .header("Referer", "https://music.163.com/")
    };
    let search = request(get("search/get/web").query(&[
        ("s", song.query().as_str()),
        ("type", "1"),
        ("limit", "10"),
        ("offset", "0"),
    ]))
    .await?;
    if search["code"] != 200 {
        return Err(unavailable());
    }
    let Some(row) = song.best(Source::Netease, &search["result"]["songs"]) else {
        return Ok(LyricPayload::default());
    };
    let id = row["id"].as_u64().ok_or_else(unavailable)?;
    let data = request(get("song/lyric").query(&[
        ("id", id.to_string().as_str()),
        ("lv", "-1"),
        ("tv", "-1"),
        ("rv", "-1"),
    ]))
    .await?;
    if data["code"] != 200 {
        return Err(unavailable());
    }
    Ok(LyricPayload {
        source: Some(Source::Netease),
        lrc: text(&data["lrc"]["lyric"]),
        tlyric: text(&data["tlyric"]["lyric"]),
        romalrc: text(&data["romalrc"]["lyric"]),
    })
}

async fn qq_api(
    http: &Client,
    url: &str,
    module: &str,
    method: &str,
    param: Value,
) -> Result<Value> {
    let body = json!({
        "comm": {"ct":19, "cv":1845, "format":"json"},
        "req_0": {"module":module, "method":method, "param":param}
    });
    let mut response = request(
        http.get(url)
            .header("Referer", "https://y.qq.com/")
            .query(&[("format", "json"), ("data", body.to_string().as_str())]),
    )
    .await?;
    if response["code"] != 0 || response["req_0"]["code"] != 0 {
        return Err(unavailable());
    }
    Ok(response["req_0"]["data"].take())
}

fn qq_text(value: &Value) -> Option<LyricText> {
    let raw = value.as_str()?.trim();
    if raw.starts_with('[') {
        return text(value);
    }
    let decoded = String::from_utf8(STANDARD.decode(raw).ok()?).ok()?;
    text(&Value::String(decoded))
}

async fn qq(http: &Client, url: &str, song: &Song<'_>) -> Result<LyricPayload> {
    let search = qq_api(
        http,
        url,
        "music.search.SearchCgiService",
        "DoSearchForQQMusicDesktop",
        json!({"query":song.query(), "num_per_page":10, "page_num":1, "search_type":0}),
    )
    .await?;
    let Some(row) = song.best(Source::Qq, &search["body"]["song"]["list"]) else {
        return Ok(LyricPayload::default());
    };
    let mid = row["mid"].as_str().ok_or_else(unavailable)?;
    let data = qq_api(
        http,
        url,
        "music.musichallSong.PlayLyricInfo",
        "GetPlayLyricInfo",
        json!({"songmid":mid, "songtype":0, "format":"json", "nobase64":1,
               "trans":1, "trans_t":0, "roma":1}),
    )
    .await?;
    Ok(LyricPayload {
        source: Some(Source::Qq),
        lrc: qq_text(&data["lyric"]),
        tlyric: qq_text(&data["trans"]),
        romalrc: qq_text(&data["roma"]),
    })
}

async fn lrclib(http: &Client, url: &str, song: &Song<'_>) -> Result<LyricPayload> {
    let list = request(
        http.get(url)
            .query(&[("track_name", song.title), ("artist_name", song.artist)]),
    )
    .await?;
    let Some(row) = song.best(Source::Lrclib, &list) else {
        return Ok(LyricPayload::default());
    };
    Ok(LyricPayload {
        source: Some(Source::Lrclib),
        lrc: text(&row["syncedLyrics"]).or_else(|| text(&row["plainLyrics"])),
        ..Default::default()
    })
}

// Score complete sets from a single provider. Combining versions from different
// releases can put every translation on the wrong line.
fn rank(payload: &LyricPayload) -> (bool, u8, bool, u8) {
    let lines = payload.lines();
    let synced = lines.first().is_some_and(|l| l.time_ms.is_some());
    let extras = u8::from(lines.iter().any(|l| l.translation.is_some()))
        + u8::from(lines.iter().any(|l| l.romaji.is_some()));
    let priority = match payload.source {
        Some(Source::Tidal) => 3,
        Some(Source::Netease) => 2,
        Some(Source::Qq) => 1,
        _ => 0,
    };
    (!lines.is_empty(), extras, synced, priority)
}

pub async fn lookup(state: &AppState, id: i64, source: Source) -> Result<LyricPayload> {
    use futures::{StreamExt, stream};
    let metadata = tokio::sync::OnceCell::new();
    let fetch = |provider| {
        let metadata = &metadata;
        async move {
            if provider == Source::Tidal {
                return Ok(state.client.lyric(id).await);
            }
            let track = metadata.get_or_init(|| state.client.track(id)).await;
            let Some(song) = Song::from_track(track.as_ref().map_err(Clone::clone)?) else {
                return Ok(LyricPayload::default());
            };
            let http = &state.media;
            match provider {
                Source::Netease => netease(http, NETEASE, &song).await,
                Source::Qq => qq(http, QQ, &song).await,
                Source::Lrclib => lrclib(http, LRCLIB, &song).await,
                _ => unreachable!(),
            }
        }
    };
    let deadline = Duration::from_secs(8);
    if source != Source::Auto {
        return timeout(deadline, fetch(source))
            .await
            .map_err(|_| unavailable())?;
    }

    // A timeout keeps the best complete response received so far. LRCLIB
    // supplies originals, so only consult it if we still need synced text.
    let mut best = LyricPayload::default();
    let mut score = rank(&best);
    let _ = timeout(deadline, async {
        let mut replies = stream::iter([Source::Tidal, Source::Netease, Source::Qq])
            .map(fetch)
            .buffer_unordered(3);
        while let Some(result) = replies.next().await {
            let Ok(candidate) = result else { continue };
            let new_score = rank(&candidate);
            if new_score.0 && new_score > score {
                best = candidate;
                score = new_score;
            }
            if best.source == Some(Source::Netease) && score.1 == 2 && score.2 {
                return;
            }
        }
        if score.1 == 0
            && !score.2
            && let Ok(candidate) = fetch(Source::Lrclib).await
            && candidate.lrc.is_some()
            && rank(&candidate) > score
        {
            best = candidate;
        }
    })
    .await;
    Ok(best)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        Json, Router,
        extract::Query,
        http::{HeaderMap, Uri},
    };
    use std::collections::HashMap;

    #[test]
    fn rejects_wrong_artist_title_and_recording_length() {
        let song = Song {
            title: "Test",
            artist: "Example",
            duration: 120,
        };
        let wrong = json!([
            {"name":"Test", "artists":[{"name":"Other"}], "duration":120000},
            {"name":"Test (Live)", "artists":[{"name":"Example"}], "duration":120000},
            {"name":"Test", "artists":[{"name":"Example"}], "duration":127000}
        ]);
        assert!(song.best(Source::Netease, &wrong).is_none());
    }

    #[tokio::test]
    async fn providers_match_before_fetching_and_preserve_aligned_extras() {
        let router = Router::new().fallback(|uri: Uri, headers: HeaderMap, Query(q): Query<HashMap<String, String>>| async move {
            assert!(!headers.contains_key("authorization") && !headers.contains_key("cookie"));
            Json(match uri.path() {
                "/search/get/web" => {
                    assert_eq!(q["s"], "Test 駅 A & B");
                    json!({"code":200,"result":{"songs":[
                        {"id":1,"name":"Test 駅","artists":[{"name":"A & B"}],"duration":103000},
                        {"id":2,"name":"test 駅","artists":[{"name":"A & B"}],"duration":100250}
                    ]}})
                }
                "/song/lyric" => {
                    assert_eq!((&q["id"][..], &q["tv"][..], &q["rv"][..]), ("2","-1","-1"));
                    json!({"code":200,"lrc":{"lyric":"[00:01]駅です"},
                        "tlyric":{"lyric":"[00:01.0]是车站"},"romalrc":{"lyric":"[00:01.00]eki desu"}})
                }
                "/qq" => {
                    let request: Value = serde_json::from_str(&q["data"]).unwrap();
                    let req = &request["req_0"];
                    let data = match req["method"].as_str().unwrap() {
                        "DoSearchForQQMusicDesktop" => json!({"body":{"song":{"list":[
                            {"mid":"matched","name":"Test 駅","singer":[{"name":"A&B"}],"interval":100}
                        ]}}}),
                        "GetPlayLyricInfo" => {
                            assert_eq!(req["param"]["songmid"], "matched");
                            assert_eq!(req["param"]["trans"], 1);
                            assert_eq!(req["param"]["roma"], 1);
                            json!({"lyric":STANDARD.encode("[00:01]駅です"), "trans":"[00:01]是车站", "roma":""})
                        }
                        _ => unreachable!(),
                    };
                    json!({"code":0, "req_0":{"code":0, "data":data}})
                }
                "/lrclib" => {
                    assert_eq!(q["artist_name"], "A & B");
                    json!([{"trackName":"Test 駅","artistName":"A & B","duration":100.0,
                        "plainLyrics":"駅です", "syncedLyrics":"[00:01]駅です"}])
                }
                _ => unreachable!(),
            })
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let http = Client::builder().no_proxy().build().unwrap();
        let song = Song {
            title: "Test 駅",
            artist: "A & B",
            duration: 100,
        };
        let n = netease(&http, &url, &song).await.unwrap();
        let q = qq(&http, &format!("{url}/qq"), &song).await.unwrap();
        let l = lrclib(&http, &format!("{url}/lrclib"), &song)
            .await
            .unwrap();
        server.abort();
        assert_eq!(n.lines()[0].translation.as_deref(), Some("是车站"));
        assert_eq!(n.lines()[0].romaji.as_deref(), Some("eki desu"));
        assert_eq!(q.lines()[0].content, "駅です");
        assert_eq!(q.lines()[0].translation.as_deref(), Some("是车站"));
        assert_eq!(l.lines()[0].time_ms, Some(1000));
        assert!(rank(&n) > rank(&q) && rank(&q) > rank(&l));
    }
}
