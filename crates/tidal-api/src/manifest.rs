//! Playback manifests: BTS (one ready-made file), DASH MPD (fMP4 segments)
//! and EMU (an HLS master playlist for videos). Encrypted streams are
//! recognised and reported, never played.

use base64::Engine;
use base64::engine::general_purpose::{STANDARD, URL_SAFE};
use serde::Serialize;
use serde_json::Value;

use crate::error::{ApiError, Result};
use crate::xml::{self, XmlNode};

/// One fMP4 segment of a DASH stream, `start_ms` into the track.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Segment {
    pub url: String,
    pub start_ms: i64,
    pub duration_ms: i64,
}

#[derive(Debug, Clone)]
pub enum Manifest {
    /// A ready-made file that the browser plays straight from the proxy.
    File {
        url: String,
        mime: String,
        codecs: String,
    },
    /// Unencrypted DASH: an init segment plus fMP4 media segments.
    Dash {
        codecs: String,
        bandwidth: i64,
        init: String,
        segments: Vec<Segment>,
        duration_ms: i64,
    },
    /// Master HLS playlist of a video.
    Video { url: String },
    /// The stream is protected; the reason names the protection.
    Encrypted(String),
}

/// What the browser needs to play a track, every URL behind the media proxy.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Playback {
    /// `file` or `dash`.
    pub kind: &'static str,
    /// Login whose client produced the stream: `device` or `hires`.
    pub source: &'static str,
    pub audio_quality: String,
    pub bit_depth: Option<i64>,
    pub sample_rate: Option<i64>,
    /// `file` only.
    pub url: Option<String>,
    /// `file`: the container type. `dash`: the MSE source buffer type.
    pub mime: String,
    pub codecs: String,
    /// `dash` only.
    pub init: Option<String>,
    /// `dash` only.
    pub segments: Vec<Segment>,
    pub duration_ms: i64,
}

/// Whether a host belongs to TIDAL; the media proxy only forwards there.
pub fn is_tidal_host(host: &str) -> bool {
    host == "tidal.com" || host.ends_with(".tidal.com")
}

/// Decode the base64 manifest field (standard or URL-safe alphabet).
fn decode_manifest(encoded: &str) -> Result<Vec<u8>> {
    let cleaned: String = encoded.chars().filter(|c| !c.is_whitespace()).collect();
    let padded = match cleaned.len() % 4 {
        2 => format!("{cleaned}=="),
        3 => format!("{cleaned}="),
        _ => cleaned,
    };
    STANDARD
        .decode(&padded)
        .or_else(|_| URL_SAFE.decode(padded.as_bytes()))
        .map_err(|_| ApiError::upstream(502, "TIDAL 播放清单解码失败"))
}

/// TIDAL media URLs only; `http` is upgraded since the same files are also
/// served over TLS.
fn tidal_media_url(raw: &str) -> Option<String> {
    let mut url = url::Url::parse(raw.trim()).ok()?;
    if url.scheme() == "http" {
        let _ = url.set_scheme("https");
    }
    let host = url.host_str()?;
    (url.scheme() == "https" && is_tidal_host(host)).then(|| url.to_string())
}

fn resolve_url(base: &str, relative: &str) -> String {
    url::Url::parse(base)
        .and_then(|base| base.join(relative))
        .map(|url| url.to_string())
        .unwrap_or_else(|_| relative.to_string())
}

/// What the playback info answer of `mime_type` contains.
pub fn parse(mime_type: &str, manifest: &str) -> Result<Manifest> {
    match mime_type {
        "application/vnd.tidal.bts" => parse_bts(&decode_manifest(manifest)?),
        "application/dash+xml" => {
            let text = String::from_utf8(decode_manifest(manifest)?)
                .map_err(|_| ApiError::upstream(502, "TIDAL 播放清单不是文本"))?;
            parse_mpd(&text)
        }
        "application/vnd.tidal.emu" => {
            let json: Value = serde_json::from_slice(&decode_manifest(manifest)?)
                .map_err(|_| ApiError::upstream(502, "TIDAL 视频清单解析失败"))?;
            let urls = json
                .get("urls")
                .and_then(Value::as_array)
                .ok_or_else(|| ApiError::upstream(502, "TIDAL 视频清单没有地址"))?;
            urls.iter()
                .filter_map(Value::as_str)
                .find_map(tidal_media_url)
                .map(|url| Manifest::Video { url })
                .ok_or_else(|| ApiError::upstream(502, "TIDAL 视频清单中没有可用的地址"))
        }
        other => Err(ApiError::upstream(
            502,
            format!("不支持的播放清单格式：{other}"),
        )),
    }
}

fn str_of(json: &Value, key: &str) -> String {
    json.get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_string()
}

fn parse_bts(bytes: &[u8]) -> Result<Manifest> {
    let json: Value = serde_json::from_slice(bytes)
        .map_err(|_| ApiError::upstream(502, "TIDAL BTS 播放清单解析失败"))?;
    let encryption = str_of(&json, "encryptionType").to_ascii_uppercase();
    if !encryption.is_empty() && encryption != "NONE" {
        return Ok(Manifest::Encrypted(encryption));
    }
    let urls = json
        .get("urls")
        .and_then(Value::as_array)
        .ok_or_else(|| ApiError::upstream(502, "TIDAL 播放清单没有地址"))?;
    let url = urls
        .iter()
        .filter_map(Value::as_str)
        .find_map(tidal_media_url)
        .ok_or_else(|| ApiError::upstream(502, "TIDAL 播放清单中没有可用的音频地址"))?;
    let codecs = str_of(&json, "codecs");
    let mime = guess_audio_mime(&codecs, &str_of(&json, "mimeType"));
    Ok(Manifest::File { url, mime, codecs })
}

/// Container type of a BTS manifest, falling back to the codec string.
fn guess_audio_mime(codecs: &str, fallback: &str) -> String {
    let fallback = fallback
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_string();
    if !fallback.is_empty() {
        return fallback;
    }
    let codecs = codecs.to_ascii_lowercase();
    if codecs.contains("flac") {
        "audio/flac".to_string()
    } else if codecs.contains("mp3") {
        "audio/mpeg".to_string()
    } else {
        "audio/mp4".to_string()
    }
}

struct Candidate<'a> {
    representation: &'a XmlNode,
    adaptation_set: &'a XmlNode,
    base: String,
    codecs: String,
    bandwidth: i64,
}

fn base_url(node: &XmlNode, parent: &str) -> String {
    match node
        .first("BaseURL")
        .map(|base| base.text.trim())
        .filter(|text| !text.is_empty())
    {
        Some(relative) => resolve_url(parent, relative),
        None => parent.to_string(),
    }
}

fn parse_mpd(text: &str) -> Result<Manifest> {
    if text.to_ascii_lowercase().contains("contentprotection") {
        return Ok(Manifest::Encrypted("DASH ContentProtection".to_string()));
    }
    let root =
        xml::parse(text).ok_or_else(|| ApiError::upstream(502, "TIDAL DASH 清单解析失败"))?;
    parse_mpd_root(&root)
}

fn parse_mpd_root(root: &XmlNode) -> Result<Manifest> {
    let mpd_duration_ms =
        parse_duration(root.attr("mediaPresentationDuration").unwrap_or_default());
    let mpd_base = base_url(root, "");
    let period = root
        .children_named("Period")
        .into_iter()
        .find(|p| !p.children_named("AdaptationSet").is_empty())
        .ok_or_else(|| ApiError::upstream(502, "TIDAL DASH 清单没有 Period"))?;
    let period_base = base_url(period, &mpd_base);
    let period_duration_ms = match parse_duration(period.attr("duration").unwrap_or_default()) {
        0 => mpd_duration_ms,
        value => value,
    };

    let mut candidates: Vec<Candidate> = Vec::new();
    for set in period.children_named("AdaptationSet") {
        let set_base = base_url(set, &period_base);
        let set_mime = set.attr("mimeType").unwrap_or_default();
        let set_codecs = set.attr("codecs").unwrap_or_default().to_string();
        let is_audio_set = set
            .attr("contentType")
            .is_some_and(|c| c.eq_ignore_ascii_case("audio"))
            || set_mime.starts_with("audio/")
            || set_codecs.is_empty();
        for rep in set.children_named("Representation") {
            let mime = rep.attr("mimeType").unwrap_or(set_mime);
            let codecs = rep
                .attr("codecs")
                .or(set.attr("codecs"))
                .unwrap_or_default()
                .to_string();
            let lower = codecs.to_ascii_lowercase();
            let is_audio = is_audio_set
                || mime.starts_with("audio/")
                || ["mp4a", "flac", "opus", "ac-3", "ec-3"]
                    .iter()
                    .any(|codec| lower.contains(codec));
            if !is_audio {
                continue;
            }
            candidates.push(Candidate {
                representation: rep,
                adaptation_set: set,
                base: base_url(rep, &set_base),
                codecs,
                bandwidth: rep
                    .attr("bandwidth")
                    .and_then(|b| b.parse().ok())
                    .unwrap_or(0),
            });
        }
    }
    if candidates.is_empty() {
        return Err(ApiError::upstream(502, "TIDAL DASH 清单中没有音频轨道"));
    }

    // FLAC (lossless, Hi-Res) over AAC; among equals the higher bandwidth
    // wins. A browser that cannot append FLAC asks for a lower quality, so
    // the single representation TIDAL sends back is already the right one.
    let rank = |codecs: &str| {
        let codecs = codecs.to_ascii_lowercase();
        if codecs.contains("flac") {
            3
        } else if codecs.contains("mp4a.40.2") {
            2
        } else {
            1
        }
    };
    candidates.sort_by(|a, b| {
        rank(&b.codecs)
            .cmp(&rank(&a.codecs))
            .then(b.bandwidth.cmp(&a.bandwidth))
    });
    let chosen = &candidates[0];

    // SegmentTemplate attributes may sit on any of the four levels; for each
    // attribute the nearest template that has it wins.
    let chain = [chosen.representation, chosen.adaptation_set, period, root];
    let templates: Vec<&XmlNode> = chain
        .iter()
        .filter_map(|node| node.first("SegmentTemplate"))
        .collect();
    let template_attr = |name: &str| {
        templates
            .iter()
            .find_map(|template| template.attr(name))
            .unwrap_or_default()
            .to_string()
    };
    let media = template_attr("media");
    if media.is_empty() {
        return Err(ApiError::upstream(502, "TIDAL DASH 清单没有分片模板"));
    }
    let initialization = template_attr("initialization");
    let timescale: i64 = template_attr("timescale").parse().unwrap_or(1).max(1);
    let start_number: i64 = template_attr("startNumber").parse().unwrap_or(1);
    let fixed_duration: i64 = template_attr("duration").parse().unwrap_or(0);
    let time_offset: i64 = template_attr("presentationTimeOffset").parse().unwrap_or(0);
    let rep_id = chosen.representation.attr("id").unwrap_or("1");
    let make_url = |template: &str, number: i64, time: i64| -> String {
        let filled = fill_template(template, rep_id, chosen.bandwidth, number, time);
        resolve_url(&chosen.base, &filled)
    };
    let to_ms = |ticks: i64| ticks * 1000 / timescale;

    let mut segments: Vec<Segment> = Vec::new();
    let timeline = templates
        .iter()
        .find_map(|template| template.first("SegmentTimeline"));
    if let Some(timeline) = timeline {
        let mut number = start_number;
        let mut next_time = 0i64;
        for entry in timeline.children_named("S") {
            let start = entry
                .attr("t")
                .and_then(|v| v.parse().ok())
                .unwrap_or(next_time);
            let duration = entry.attr("d").and_then(|v| v.parse().ok()).unwrap_or(0);
            if duration <= 0 {
                continue;
            }
            let repeat = entry.attr("r").and_then(|v| v.parse().ok()).unwrap_or(0);
            let count = if repeat < 0 {
                let end = period_duration_ms * timescale / 1000;
                ((end - start).max(0) + duration - 1) / duration
            } else {
                repeat + 1
            };
            for index in 0..count {
                let time = start + index * duration;
                segments.push(Segment {
                    url: make_url(&media, number, time),
                    start_ms: to_ms(time - time_offset),
                    duration_ms: to_ms(duration),
                });
                number += 1;
            }
            next_time = start + count * duration;
        }
    } else if fixed_duration > 0 && period_duration_ms > 0 {
        let count = (period_duration_ms * timescale + to_ms(fixed_duration) - 1)
            / to_ms(fixed_duration).max(1);
        for index in 0..count {
            let time = index * fixed_duration;
            segments.push(Segment {
                url: make_url(&media, start_number + index, time),
                start_ms: to_ms(time - time_offset),
                duration_ms: to_ms(fixed_duration),
            });
        }
    }
    if segments.is_empty() {
        return Err(ApiError::upstream(
            502,
            "无法从 TIDAL DASH 清单生成分片列表",
        ));
    }
    let init = if initialization.is_empty() {
        String::new()
    } else {
        make_url(&initialization, start_number, 0)
    };
    let duration_ms = if period_duration_ms > 0 {
        period_duration_ms
    } else {
        segments
            .last()
            .map(|s| s.start_ms + s.duration_ms)
            .unwrap_or(0)
    };
    Ok(Manifest::Dash {
        codecs: chosen.codecs.clone(),
        bandwidth: chosen.bandwidth,
        init,
        segments,
        duration_ms,
    })
}

/// Replace `$Number$`-style identifiers in a segment URL template.
pub fn fill_template(
    template: &str,
    rep_id: &str,
    bandwidth: i64,
    number: i64,
    time: i64,
) -> String {
    let mut out = String::new();
    let mut rest = template;
    while let Some(start) = rest.find('$') {
        out.push_str(&rest[..start]);
        rest = &rest[start + 1..];
        let Some(end) = rest.find('$') else {
            out.push_str(rest);
            return out;
        };
        let token = &rest[..end];
        rest = &rest[end + 1..];
        if token.is_empty() {
            out.push('$');
            continue;
        }
        let (name, width) = match token.find("%0") {
            Some(index) => (
                &token[..index],
                token[index + 2..]
                    .trim_end_matches('d')
                    .parse::<usize>()
                    .ok(),
            ),
            None => (token, None),
        };
        let value = match name {
            "RepresentationID" => rep_id.to_string(),
            "Bandwidth" => bandwidth.to_string(),
            "Number" => number.to_string(),
            "Time" => time.to_string(),
            other => format!("${other}$"),
        };
        match width {
            Some(width) => out.push_str(&format!("{value:0>width$}")),
            None => out.push_str(&value),
        }
    }
    out.push_str(rest);
    out
}

/// ISO 8601 duration (`PT2M3.5S`) in milliseconds; `0` when unparsable.
pub fn parse_duration(text: &str) -> i64 {
    let Some(body) = text.strip_prefix('P') else {
        return 0;
    };
    let mut millis = 0.0;
    let mut number = String::new();
    let mut in_time = false;
    for c in body.chars() {
        match c {
            '0'..='9' | '.' => number.push(c),
            'T' => in_time = true,
            'H' | 'M' | 'S' | 'D' | 'W' if !number.is_empty() => {
                let value: f64 = number.parse().unwrap_or(0.0);
                let unit_ms = match (in_time, c) {
                    (_, 'W') => 7.0 * 24.0 * 3600.0,
                    (false, 'D') => 24.0 * 3600.0,
                    (true, 'H') => 3600.0,
                    (true, 'M') => 60.0,
                    (true, 'S') => 1.0,
                    _ => 0.0,
                };
                millis += value * unit_ms * 1000.0;
                number.clear();
            }
            _ => {}
        }
    }
    millis.round() as i64
}

#[cfg(test)]
mod tests {
    use super::*;

    const MPD: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<MPD xmlns="urn:mpeg:dash:schema:mpd:2011" type="static" mediaPresentationDuration="PT9.6S">
  <BaseURL>https://sp-ad-fa.audio.tidal.com/segments/</BaseURL>
  <Period id="1">
    <AdaptationSet id="1" mimeType="audio/mp4" contentType="audio" segmentAlignment="true">
      <Representation id="FLAC_HIRES,48000,16" bandwidth="1138" codecs="flac" audioSamplingRate="48000">
        <SegmentTemplate timescale="48000" initialization="0.mp4" media="$Number$.mp4" startNumber="1">
          <SegmentTimeline><S t="0" d="192000" r="1"/></SegmentTimeline>
        </SegmentTemplate>
      </Representation>
    </AdaptationSet>
  </Period>
</MPD>"#;

    #[test]
    fn parses_timeline_segments() {
        let manifest = parse_mpd(MPD).unwrap();
        let Manifest::Dash {
            init,
            segments,
            duration_ms,
            ..
        } = manifest
        else {
            panic!("expected DASH");
        };
        assert_eq!(init, "https://sp-ad-fa.audio.tidal.com/segments/0.mp4");
        assert_eq!(segments.len(), 2);
        assert_eq!(segments[0].start_ms, 0);
        assert_eq!(segments[0].duration_ms, 4000);
        assert_eq!(segments[1].start_ms, 4000);
        assert_eq!(
            segments[1].url,
            "https://sp-ad-fa.audio.tidal.com/segments/2.mp4"
        );
        assert_eq!(duration_ms, 9600);
    }

    #[test]
    fn prefers_flac_over_aac() {
        let mpd = MPD.replace(
            "</AdaptationSet>",
            r#"<Representation id="AAC,44100,2" bandwidth="320" codecs="mp4a.40.2"><SegmentTemplate timescale="48000" initialization="0.m4a" media="$Number$.m4a" duration="192000"/></Representation></AdaptationSet>"#,
        );
        let manifest = parse_mpd(&mpd).unwrap();
        assert!(matches!(manifest, Manifest::Dash { ref codecs, .. } if codecs == "flac"));
    }

    #[test]
    fn rejects_protected_manifests() {
        let protected = MPD.replace(
            "<Representation",
            "<ContentProtection schemeIdUri=\"urn:uuid:edef8ba9-79d6-4ace-a3c8-27dcd51d21ed\"/><Representation",
        );
        assert!(matches!(
            parse_mpd(&protected).unwrap(),
            Manifest::Encrypted(_)
        ));
    }

    #[test]
    fn bts_manifest_becomes_a_file() {
        let json = br#"{"mimeType":"audio/flac","codecs":"flac","encryptionType":"NONE","urls":["http://sp-ad-flac.audio.tidal.com/a.flac?token=1"]}"#;
        let manifest = parse("application/vnd.tidal.bts", &STANDARD.encode(json)).unwrap();
        let Manifest::File { url, mime, codecs } = manifest else {
            panic!("expected a file");
        };
        assert_eq!(url, "https://sp-ad-flac.audio.tidal.com/a.flac?token=1");
        assert_eq!(mime, "audio/flac");
        assert_eq!(codecs, "flac");

        let encrypted =
            br#"{"codecs":"aac","encryptionType":"WIDEVINE","urls":["https://x.tidal.com/a.m4a"]}"#;
        assert!(matches!(
            parse("application/vnd.tidal.bts", &STANDARD.encode(encrypted)).unwrap(),
            Manifest::Encrypted(_)
        ));
    }

    #[test]
    fn emu_manifest_becomes_a_video() {
        let json = br#"{"mimeType":"application/vnd.apple.mpegurl","urls":["http://im-fa.manifest.tidal.com/x.m3u8?sig=1"]}"#;
        let manifest = parse("application/vnd.tidal.emu", &STANDARD.encode(json)).unwrap();
        assert!(matches!(manifest, Manifest::Video { .. }));
    }

    #[test]
    fn fills_number_templates() {
        assert_eq!(fill_template("$Number$.mp4", "r", 1, 7, 0), "7.mp4");
        assert_eq!(
            fill_template("$RepresentationID$/$Number%05d$.m4s", "A", 128, 42, 0),
            "A/00042.m4s"
        );
        assert_eq!(fill_template("a$$b.mp4", "A", 1, 1, 0), "a$b.mp4");
    }

    #[test]
    fn parses_iso_durations() {
        assert_eq!(parse_duration("PT2M3.5S"), 123_500);
        assert_eq!(parse_duration("PT1H"), 3_600_000);
        assert_eq!(parse_duration("P1DT0.5S"), 86_400_500);
        assert_eq!(parse_duration(""), 0);
    }
}
