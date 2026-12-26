//! Same-origin proxies for TIDAL media: audio files and DASH segments
//! (`/api/media`) and the HLS playlists and segments of videos
//! (`/api/video/hls`). The browser never talks to TIDAL's CDNs itself; they
//! send no CORS headers, and the video segments are plain `http://`.

use axum::{
    body::Body,
    extract::{OriginalUri, State},
    http::{HeaderMap, Method, StatusCode, header},
    response::Response,
};
use futures::StreamExt;
use url::Url;

use crate::AppState;

/// A TIDAL media URL: `http` or `https` on tidal.com or a subdomain.
fn tidal_target(raw: &str) -> Option<Url> {
    let url = Url::parse(raw.trim()).ok()?;
    let host = url.host_str()?;
    let allowed =
        matches!(url.scheme(), "http" | "https") && tidal_api::manifest::is_tidal_host(host);
    allowed.then_some(url)
}

const MAX_HOPS: usize = 4;
const MAX_PLAYLIST_BYTES: usize = 1024 * 1024;

fn error(status: u16, code: &str) -> Response {
    Response::builder()
        .status(StatusCode::from_u16(status).unwrap_or(StatusCode::BAD_GATEWAY))
        .header(header::CONTENT_TYPE, "application/json; charset=utf-8")
        .header(header::CACHE_CONTROL, "no-store")
        .body(Body::from(format!(
            "{{\"code\":\"{code}\",\"message\":\"媒体代理请求失败\"}}"
        )))
        .unwrap()
}

/// The upstream URL behind a proxy request.
fn target_of(query: Option<&str>) -> Result<Url, Response> {
    let raw = query.and_then(|query| {
        url::form_urlencoded::parse(query.as_bytes())
            .find(|(key, _)| key == "url")
            .map(|(_, value)| value.into_owned())
    });
    tidal_target(raw.as_deref().unwrap_or_default()).ok_or_else(|| error(400, "bad_media_url"))
}

/// Fetch `target`, following redirects by hand so that every hop stays on
/// TIDAL's hosts. `Range` requests pass through.
async fn fetch(
    state: &AppState,
    method: &Method,
    mut target: Url,
    headers: &HeaderMap,
) -> Result<reqwest::Response, Response> {
    let range = headers.get(header::RANGE).cloned();
    for _ in 0..MAX_HOPS {
        let mut request = state
            .media
            .request(method.clone(), target.clone())
            .header(header::ACCEPT, "*/*");
        if let Some(range) = &range {
            request = request.header(header::RANGE, range.clone());
        }
        let response = request
            .send()
            .await
            .map_err(|_| error(502, "media_fetch_failed"))?;
        if response.status().is_redirection() {
            let location = response
                .headers()
                .get(header::LOCATION)
                .and_then(|value| value.to_str().ok())
                .and_then(|location| target.join(location).ok())
                .ok_or_else(|| error(502, "media_redirect_not_allowed"))?;
            target = tidal_target(location.as_str())
                .ok_or_else(|| error(502, "media_redirect_not_allowed"))?;
            continue;
        }
        return Ok(response);
    }
    Err(error(502, "media_too_many_redirects"))
}

fn method_check(method: &Method) -> Result<(), Response> {
    if *method == Method::GET || *method == Method::HEAD {
        Ok(())
    } else {
        Err(error(405, "method_not_allowed"))
    }
}

/// Pass an upstream answer through as a stream.
fn stream(response: reqwest::Response, method: &Method, content_type: Option<&str>) -> Response {
    let status =
        StatusCode::from_u16(response.status().as_u16()).unwrap_or(StatusCode::BAD_GATEWAY);
    let mut builder = Response::builder()
        .status(status)
        .header(header::CACHE_CONTROL, "no-store")
        .header("x-content-type-options", "nosniff");
    for name in [
        &header::CONTENT_TYPE,
        &header::ACCEPT_RANGES,
        &header::CONTENT_LENGTH,
        &header::CONTENT_RANGE,
    ] {
        if let Some(value) = response.headers().get(name) {
            builder = builder.header(name, value.clone());
        }
    }
    if let Some(content_type) = content_type {
        builder = builder.header(header::CONTENT_TYPE, content_type);
    }
    if *method == Method::HEAD {
        return builder.body(Body::empty()).unwrap();
    }
    builder
        .body(Body::from_stream(response.bytes_stream()))
        .unwrap()
}

/// `GET|HEAD /api/media?url=<tidal media url>`
pub async fn media(
    State(state): State<AppState>,
    OriginalUri(uri): OriginalUri,
    method: Method,
    headers: HeaderMap,
) -> Response {
    if let Err(response) = method_check(&method) {
        return response;
    }
    let target = match target_of(uri.query()) {
        Ok(target) => target,
        Err(response) => return response,
    };
    match fetch(&state, &method, target, &headers).await {
        Ok(response) => stream(response, &method, None),
        Err(response) => response,
    }
}

/// `GET|HEAD /api/video/hls?url=<playlist or segment url>`
///
/// Playlists are rewritten so that every URI inside points back at this
/// proxy; segments stream through unchanged.
pub async fn hls(
    State(state): State<AppState>,
    OriginalUri(uri): OriginalUri,
    method: Method,
    headers: HeaderMap,
) -> Response {
    if let Err(response) = method_check(&method) {
        return response;
    }
    let target = match target_of(uri.query()) {
        Ok(target) => target,
        Err(response) => return response,
    };
    let response = match fetch(&state, &method, target.clone(), &headers).await {
        Ok(response) => response,
        Err(response) => return response,
    };
    let content_type = response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let length = response
        .headers()
        .get(header::CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<usize>().ok());
    let maybe_playlist = length.is_none_or(|len| len <= MAX_PLAYLIST_BYTES)
        && (content_type.contains("mpegurl")
            || content_type.contains("m3u")
            || content_type.is_empty()
            || content_type.contains("octet-stream")
            || content_type.contains("text/plain"));
    if !maybe_playlist {
        return stream(response, &method, None);
    }
    // Playlists are tiny; read them whole, and hand anything else back as it
    // came (bounded by the limit above).
    let status = response.status().as_u16();
    let response_headers = response.headers().clone();
    let mut body = Vec::new();
    {
        let mut stream = response.bytes_stream();
        while let Some(chunk) = stream.next().await {
            let chunk = match chunk {
                Ok(chunk) => chunk,
                Err(_) => return error(502, "media_fetch_failed"),
            };
            body.extend_from_slice(&chunk);
            if body.len() > MAX_PLAYLIST_BYTES {
                return binary(body, &method, status, &content_type, &response_headers);
            }
        }
    }
    let text = String::from_utf8_lossy(&body);
    if text.trim_start().starts_with("#EXTM3U") {
        return Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, "application/vnd.apple.mpegurl")
            .header(header::CACHE_CONTROL, "no-store")
            .body(Body::from(rewrite_playlist(&text, &target)))
            .unwrap();
    }
    binary(body, &method, status, &content_type, &response_headers)
}

/// A buffered upstream answer, handed back with its own headers.
fn binary(
    body: Vec<u8>,
    method: &Method,
    status: u16,
    content_type: &str,
    headers: &HeaderMap,
) -> Response {
    let mut builder = Response::builder()
        .status(StatusCode::from_u16(status).unwrap_or(StatusCode::BAD_GATEWAY))
        .header(header::CACHE_CONTROL, "no-store")
        .header("x-content-type-options", "nosniff");
    for name in [&header::ACCEPT_RANGES, &header::CONTENT_RANGE] {
        if let Some(value) = headers.get(name) {
            builder = builder.header(name, value.clone());
        }
    }
    if !content_type.is_empty() {
        builder = builder.header(header::CONTENT_TYPE, content_type);
    }
    if *method == Method::HEAD {
        return builder.body(Body::empty()).unwrap();
    }
    builder.body(Body::from(body)).unwrap()
}

/// Point every URI of a playlist at the HLS proxy.
fn rewrite_playlist(text: &str, base: &Url) -> String {
    let mut out = String::with_capacity(text.len() + 256);
    for line in text.split('\n') {
        let trimmed = line.trim_end_matches('\r');
        let bare = trimmed.trim();
        if bare.is_empty() {
            out.push('\n');
        } else if bare.starts_with('#') {
            out.push_str(&rewrite_uri_attributes(trimmed, base));
            out.push('\n');
        } else {
            out.push_str(&proxy_url(
                &base.join(bare).unwrap_or_else(|_| base.clone()),
            ));
            out.push('\n');
        }
    }
    // Keep the original trailing-newline shape.
    if text.ends_with('\n') {
        out
    } else {
        out.pop();
        out
    }
}

/// `URI="…"` attributes of `#EXT-X-KEY`, `#EXT-X-MAP` and `#EXT-X-MEDIA`.
fn rewrite_uri_attributes(line: &str, base: &Url) -> String {
    const MARK: &str = "URI=\"";
    let mut out = String::with_capacity(line.len() + 128);
    let mut rest = line;
    while let Some(start) = rest.find(MARK) {
        out.push_str(&rest[..start + MARK.len()]);
        rest = &rest[start + MARK.len()..];
        match rest.find('"') {
            Some(end) => {
                let uri = &rest[..end];
                out.push_str(&proxy_url(&base.join(uri).unwrap_or_else(|_| base.clone())));
                rest = &rest[end..];
            }
            None => {
                out.push_str(rest);
                return out;
            }
        }
    }
    out.push_str(rest);
    out
}

fn proxy_url(url: &Url) -> String {
    format!("/api/video/hls?url={}", shared::encode_query(url.as_str()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn playlists_are_rewritten() {
        let base = Url::parse("https://im-fa.manifest.tidal.com/x/master.m3u8?sig=1").unwrap();
        let playlist = "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=4000000,CODECS=\"avc1.640028,mp4a.40.2\"\nhttps://vmz-ad-cf.video.tidal.com/hi/index.m3u8?token=a\n#EXT-X-STREAM-INF:BANDWIDTH=1000\nlo/index.m3u8\n";
        let out = rewrite_playlist(playlist, &base);
        let lines: Vec<&str> = out.lines().collect();
        assert_eq!(lines[0], "#EXTM3U");
        assert_eq!(
            lines[1],
            "#EXT-X-STREAM-INF:BANDWIDTH=4000000,CODECS=\"avc1.640028,mp4a.40.2\""
        );
        assert!(lines[2].starts_with("/api/video/hls?url=https%3A%2F%2Fvmz-ad-cf.video.tidal.com%2Fhi%2Findex.m3u8%3Ftoken%3Da"));
        assert!(lines[4].starts_with(
            "/api/video/hls?url=https%3A%2F%2Fim-fa.manifest.tidal.com%2Fx%2Flo%2Findex.m3u8"
        ));
        assert!(out.ends_with('\n'));
    }

    #[test]
    fn key_uris_are_rewritten() {
        let base = Url::parse("https://x.tidal.com/a/b.m3u8").unwrap();
        let out = rewrite_uri_attributes("#EXT-X-KEY:METHOD=AES-128,URI=\"key.key\",IV=0x1", &base);
        assert_eq!(
            out,
            "#EXT-X-KEY:METHOD=AES-128,URI=\"/api/video/hls?url=https%3A%2F%2Fx.tidal.com%2Fa%2Fkey.key\",IV=0x1"
        );
    }

    #[test]
    fn only_tidal_urls_are_proxied() {
        assert!(tidal_target("https://sp-ad.audio.tidal.com/a.flac").is_some());
        assert!(tidal_target("http://vmz-ad-cf.video.tidal.com/s/1.ts").is_some());
        assert!(tidal_target("https://evil.example.com/a.flac").is_none());
        assert!(tidal_target("file:///etc/passwd").is_none());
        assert!(tidal_target("https://tidal.com.evil.example/a").is_none());
    }
}
