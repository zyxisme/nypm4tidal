//! Instance-wide preferences and the last playback queue. Audio stays in the browser.
use crate::{LyricSource, Track, lyrics::LyricPriority};
use serde::{Deserialize, Serialize};

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct ClientState {
    pub initialized: bool,
    pub settings: Settings,
    pub player: PlayerUi,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Progress {
    pub id: i64,
    pub time: f64,
    pub duration: f64,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Debug, Default)]
pub enum RepeatMode {
    #[default]
    Off,
    On,
    One,
}

impl RepeatMode {
    pub fn next(&self) -> Self {
        match self {
            Self::Off => Self::On,
            Self::On => Self::One,
            Self::One => Self::Off,
        }
    }
}

#[derive(Clone, PartialEq, Serialize, Deserialize, Debug, Default)]
#[serde(default)]
pub struct PlaylistSource {
    pub kind: String,
    pub id: String,
    pub path: String,
}

#[derive(Clone, PartialEq, Serialize, Deserialize, Debug, Default)]
#[serde(default)]
pub struct PlayerUi {
    pub current: Option<Track>,
    pub list: Vec<i64>,
    pub index: usize,
    pub shuffled_list: Vec<i64>,
    pub shuffled_index: usize,
    /// Original queue index of each shuffled occurrence, including repeats.
    pub shuffled_positions: Vec<usize>,
    pub play_next_list: Vec<i64>,
    #[serde(skip)]
    pub playing: bool,
    #[serde(skip)]
    pub loading: bool,
    pub time: f64,
    pub duration: f64,
    pub repeat_mode: RepeatMode,
    pub shuffle: bool,
    pub reversed: bool,
    pub is_personal_fm: bool,
    pub playlist_source: PlaylistSource,
}

impl PlayerUi {
    pub fn active_list(&self) -> &[i64] {
        if self.shuffle && !self.shuffled_list.is_empty() {
            &self.shuffled_list
        } else {
            &self.list
        }
    }

    pub fn active_index(&self) -> usize {
        if self.shuffle && !self.shuffled_list.is_empty() {
            self.shuffled_index
        } else {
            self.index
        }
    }

    /// Next regular queue position, also used by the queue preview.
    pub fn next_index(&self, current: usize) -> Option<usize> {
        let len = self.active_list().len();
        if current >= len {
            return None;
        }
        let wrap = self.repeat_mode == RepeatMode::On;
        if self.reversed {
            current.checked_sub(1).or_else(|| wrap.then_some(len - 1))
        } else if current + 1 < len {
            Some(current + 1)
        } else {
            wrap.then_some(0)
        }
    }

    pub fn set_active_index(&mut self, index: usize) {
        if self.shuffle && !self.shuffled_list.is_empty() {
            self.shuffled_index = index;
            if let Some(original) = self.shuffled_positions.get(index) {
                self.index = *original;
            } else if let Some(id) = self.shuffled_list.get(index)
                && let Some(original) = self.list.iter().position(|item| item == id)
            {
                self.index = original;
            }
        } else {
            self.index = index;
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Debug)]
#[serde(rename_all = "lowercase")]
pub enum DownloadSort {
    Date,
    Title,
    Artist,
    Album,
    Size,
}

pub const MAX_DOWNLOAD_CONCURRENCY: u8 = 5;

// 旧设置只有一个来源；保留首选，其余来源按默认顺序补齐。
fn lyric_priority<'de, D: serde::Deserializer<'de>>(d: D) -> Result<LyricPriority, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Preference {
        Order(LyricPriority),
        Legacy(LyricSource),
    }
    Ok(match Preference::deserialize(d)? {
        Preference::Order(order) => order,
        Preference::Legacy(source) => {
            let mut order = LyricSource::PROVIDERS;
            if let Some(i) = order.iter().position(|s| *s == source) {
                order[..=i].rotate_right(1);
            }
            order
        }
    })
}

#[derive(Clone, PartialEq, Serialize, Deserialize, Debug)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Settings {
    pub lang: String,
    pub appearance: String,
    pub theme_color: String,
    /// Playback quality: `low`, `high`, `lossless` or `hires`.
    pub music_quality: String,
    /// Quality used when downloading songs for offline playback.
    pub download_quality: String,
    /// Per-tab limit shared by individual downloads, retries and batches.
    pub download_concurrency: u8,
    pub lyric_font_size: u32,
    #[serde(alias = "lyricSource", deserialize_with = "lyric_priority")]
    pub lyric_source_priority: LyricPriority,
    pub show_lyrics: bool,
    pub show_lyrics_translation: bool,
    pub show_lyrics_romaji: bool,
    pub sub_title_default: bool,
    pub enable_reversed_mode: bool,
    pub nyancat_style: bool,
    pub lyrics_background: String,
    pub show_lyrics_time: bool,
    /// Explore categories (page paths) that are switched on; empty means
    /// the default selection.
    pub enabled_playlist_categories: Vec<String>,
    pub playlist_filter: String,
    pub download_sort: DownloadSort,
    pub download_ascending: bool,
    pub volume: f64,
    pub volume_before_mute: f64,
    /// Client-side download cache (audio + metadata + lyrics in IndexedDB).
    pub cache_enabled: bool,
    /// Playback target: the browser audio element or a LuCI Rust proxy.
    pub playback_target: String,
    /// HTTP(S) address of the LuCI Rust playback proxy.
    pub playback_proxy_url: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            lang: "zh-CN".into(),
            appearance: "auto".into(),
            theme_color: "default".into(),
            music_quality: "high".into(),
            download_quality: "high".into(),
            download_concurrency: 3,
            lyric_font_size: 28,
            lyric_source_priority: LyricSource::PROVIDERS,
            show_lyrics: true,
            show_lyrics_translation: true,
            show_lyrics_romaji: true,
            sub_title_default: false,
            enable_reversed_mode: false,
            nyancat_style: false,
            lyrics_background: "on".into(),
            show_lyrics_time: false,
            enabled_playlist_categories: Vec::new(),
            playlist_filter: "all".into(),
            download_sort: DownloadSort::Date,
            download_ascending: false,
            volume: 1.0,
            volume_before_mute: 1.0,
            cache_enabled: true,
            playback_target: "browser".into(),
            playback_proxy_url: String::new(),
        }
    }
}

impl Settings {
    pub fn text_only(&self) -> bool {
        matches!(self.appearance.as_str(), "text-light" | "text-dark")
    }

    pub fn is_valid(&self) -> bool {
        let quality = |s: &str| matches!(s, "low" | "high" | "lossless" | "hires");
        quality(&self.music_quality)
            && quality(&self.download_quality)
            && (1..=MAX_DOWNLOAD_CONCURRENCY).contains(&self.download_concurrency)
            && matches!(self.playlist_filter.as_str(), "all" | "mine" | "liked")
            && matches!(self.lang.as_str(), "zh-CN" | "zh-TW" | "en" | "tr")
            && (self.text_only() || matches!(self.appearance.as_str(), "auto" | "light" | "dark"))
            && matches!(
                self.theme_color.as_str(),
                "default" | "ocean" | "sunset" | "forest"
            )
            && matches!(
                self.lyrics_background.as_str(),
                "on" | "off" | "blur" | "dynamic"
            )
            && LyricSource::PROVIDERS
                .iter()
                .all(|s| self.lyric_source_priority.contains(s))
            && matches!(self.lyric_font_size, 16 | 22 | 28 | 36)
            && (0.0..=1.0).contains(&self.volume)
            && (0.0..=1.0).contains(&self.volume_before_mute)
            && matches!(self.playback_target.as_str(), "browser" | "proxy")
            && (self.playback_proxy_url.is_empty()
                || valid_playback_proxy(&self.playback_proxy_url))
    }
}

/// Only a base URL belongs in synced settings. A control key never does.
pub fn valid_playback_proxy(value: &str) -> bool {
    value.len() <= 512
        && !value.contains(['@', '\\', '?', '#'])
        && !value.chars().any(|c| c.is_control() || c.is_whitespace())
        && value.split_once("://").is_some_and(|(scheme, rest)| {
            matches!(scheme, "http" | "https") && !rest.starts_with('/')
        })
        && url::Url::parse(value).is_ok_and(|url| {
            url.host_str().is_some() && url.username().is_empty() && url.password().is_none()
        })
}

impl PlayerUi {
    pub fn is_valid(&self) -> bool {
        let path = &self.playlist_source.path;
        (path.is_empty()
            || (path.starts_with('/')
                && !path.starts_with("//")
                && !path.contains('\\')
                && !path.contains(char::is_control)))
            && self.index < self.list.len().max(1)
            && self.shuffled_index < self.shuffled_list.len().max(1)
            && self.shuffled_positions.iter().all(|&i| i < self.list.len())
            && self.time >= 0.0
            && self.duration >= 0.0
    }
}
