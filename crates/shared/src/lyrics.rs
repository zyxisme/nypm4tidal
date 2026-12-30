use crate::{LyricPayload, LyricText};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum LyricSource {
    #[default]
    Auto,
    Tidal,
    Netease,
    Qq,
    Lrclib,
}

pub type LyricPriority = [LyricSource; 4];

impl LyricSource {
    pub const PROVIDERS: LyricPriority = [Self::Tidal, Self::Netease, Self::Qq, Self::Lrclib];

    pub fn key(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Tidal => "tidal",
            Self::Netease => "netease",
            Self::Qq => "qq",
            Self::Lrclib => "lrclib",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "自动",
            Self::Tidal => "TIDAL",
            Self::Netease => "网易云音乐",
            Self::Qq => "QQ 音乐",
            Self::Lrclib => "LRCLIB",
        }
    }

    pub fn parse(key: &str) -> Option<Self> {
        std::iter::once(Self::Auto)
            .chain(Self::PROVIDERS)
            .find(|s| s.key() == key)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Line {
    pub time_ms: Option<u32>,
    pub content: String,
    pub translation: Option<String>,
    pub romaji: Option<String>,
}

fn timestamp(tag: &str) -> Option<u32> {
    let (minutes, rest) = tag.split_once(':')?;
    let (seconds, fraction) = rest.split_once(['.', ':']).unwrap_or((rest, ""));
    let seconds = seconds.parse::<u32>().ok()?;
    if seconds >= 60 || !fraction.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let mut digits = fraction.bytes().chain(std::iter::repeat(b'0'));
    let millis = (0..3).fold(0, |n, _| n * 10 + u32::from(digits.next().unwrap() - b'0'));
    minutes
        .parse::<u32>()
        .ok()?
        .checked_mul(60_000)?
        .checked_add(seconds * 1000 + millis)
}

/// Preserve text-only lyrics without assigning made-up seek positions.
pub fn parse(input: &str) -> Vec<Line> {
    let mut timed = Vec::new();
    let mut plain = Vec::new();
    for raw in input.trim_start_matches('\u{feff}').lines() {
        let mut rest = raw.trim();
        let mut times = Vec::new();
        while let Some((tag, text)) = rest.strip_prefix('[').and_then(|s| s.split_once(']')) {
            if let Some(ms) = timestamp(tag) {
                times.push(ms);
                rest = text.trim_start();
            } else {
                break;
            }
        }
        if rest.is_empty() {
            continue;
        }
        if times.is_empty() {
            if rest.starts_with('[') && rest.ends_with(']') && rest.contains(':') {
                continue;
            }
            plain.push(Line {
                content: rest.into(),
                ..Default::default()
            });
        } else {
            // Bound expansion of repeated timestamp tags on untrusted input.
            for ms in times.into_iter().take(64) {
                timed.push(Line {
                    time_ms: Some(ms),
                    content: rest.into(),
                    ..Default::default()
                });
            }
        }
    }
    if timed.is_empty() {
        return plain;
    }
    timed.sort_by_key(|l| l.time_ms);
    timed
}

fn align(lines: &mut [Line], extra: &Option<LyricText>, set: fn(&mut Line, String)) {
    let Some(text) = extra else { return };
    let mut extras = parse(&text.lyric);
    let timed = lines.first().is_some_and(|l| l.time_ms.is_some())
        && extras.first().is_some_and(|l| l.time_ms.is_some());
    if !timed && extras.len() != lines.len() {
        return;
    }
    for (i, line) in lines.iter_mut().enumerate() {
        let index = if timed {
            let ms = line.time_ms.unwrap();
            let pos = extras.partition_point(|l| l.time_ms.unwrap() < ms);
            [Some(pos), pos.checked_sub(1)]
                .into_iter()
                .flatten()
                .filter(|&idx| extras.get(idx).is_some_and(|e| !e.content.is_empty()))
                .min_by_key(|&idx| extras[idx].time_ms.unwrap().abs_diff(ms))
                .filter(|&idx| extras[idx].time_ms.unwrap().abs_diff(ms) <= 100)
        } else {
            Some(i)
        };
        if let Some(idx) = index {
            let content = std::mem::take(&mut extras[idx].content);
            if content != line.content && content != "//" {
                set(line, content);
            }
        }
    }
}

impl LyricPayload {
    /// 缺少原文、只有时间标签或元数据时，继续尝试下一个来源。
    pub fn has_lyrics(&self) -> bool {
        self.lrc
            .as_ref()
            .is_some_and(|text| !parse(&text.lyric).is_empty())
    }

    /// 仅决定兼容旧下载格式的顶层版本，不参与播放时的优先级选择。
    pub fn rank(&self) -> (bool, u8, bool, u8) {
        let lines = self.lines();
        let synced = lines.first().is_some_and(|l| l.time_ms.is_some());
        let extras = u8::from(lines.iter().any(|l| l.translation.is_some()))
            + u8::from(lines.iter().any(|l| l.romaji.is_some()));
        let priority = match self.source {
            Some(LyricSource::Tidal) => 3,
            Some(LyricSource::Netease) => 2,
            Some(LyricSource::Qq) => 1,
            _ => 0,
        };
        (!lines.is_empty(), extras, synced, priority)
    }

    pub fn lines(&self) -> Vec<Line> {
        let Some(original) = &self.lrc else {
            return Vec::new();
        };
        let mut lines = parse(&original.lyric);
        align(&mut lines, &self.tlyric, |l, text| {
            l.translation = Some(text)
        });
        align(&mut lines, &self.romalrc, |l, text| l.romaji = Some(text));
        lines
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn aligns_by_time_and_skips_missing_lines() {
        let payload: LyricPayload = serde_json::from_value(json!({
            "lrc":{"lyric":"[ar:Test]\n[00:02.5][00:08:50]駅\n[00:04]時計\n[00:05.00]  "},
            "tlyric":{"lyric":"[00:08.500]车站\n[00:02.51]车站"},
            "romalrc":{"lyric":"[00:04.000]tokei"}
        }))
        .unwrap();
        let lines = payload.lines();
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0].time_ms, Some(2500));
        assert_eq!(lines[0].translation.as_deref(), Some("车站"));
        assert_eq!(lines[1].translation, None);
        assert_eq!(lines[1].romaji.as_deref(), Some("tokei"));
        assert_eq!(lines[2].time_ms, Some(8500));
        assert_eq!(lines[2].translation.as_deref(), Some("车站"));
    }

    #[test]
    fn old_downloads_and_untimed_text_remain_readable() {
        let mut payload: LyricPayload = serde_json::from_value(json!({
            "lrc":{"lyric":"[ti:Test]\n駅\n\n時計"}
        }))
        .unwrap();
        let lines = payload.lines();
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[1].content, "時計");
        assert_eq!(lines[1].time_ms, None);
        payload.tlyric = Some(LyricText {
            lyric: "车站\n时钟".into(),
        });
        assert_eq!(payload.lines()[1].translation.as_deref(), Some("时钟"));
        payload.tlyric = Some(LyricText {
            lyric: "时钟".into(),
        });
        assert_eq!(payload.lines()[0].translation, None);
    }
}
