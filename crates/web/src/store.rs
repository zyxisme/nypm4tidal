//! Global reactive application state, mirroring YesPlayMusic's Vuex store.

use crate::{api, util};
use gloo_timers::future::TimeoutFuture;
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde::{Deserialize, Serialize};
use shared::{Artist, LikedIds, Playlist, Track, UserProfile, Video};
use std::sync::atomic::{AtomicU64, Ordering};

pub const DARK_MEDIA_QUERY: &str = "(prefers-color-scheme: dark)";

/// Pseudo playlist id of the user's liked tracks on the library page.
pub const LIKED_PLAYLIST_ID: &str = "liked";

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
pub struct PlaylistSource {
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub path: String,
}

#[derive(Clone, PartialEq, Serialize, Deserialize, Debug)]
pub struct PlayerUi {
    #[serde(default)]
    pub current: Option<Track>,
    #[serde(default)]
    pub list: Vec<i64>,
    #[serde(default)]
    pub index: usize,
    #[serde(default)]
    pub shuffled_list: Vec<i64>,
    #[serde(default)]
    pub shuffled_index: usize,
    /// Original queue index of each shuffled occurrence, including repeats.
    #[serde(default)]
    pub shuffled_positions: Vec<usize>,
    #[serde(default)]
    pub play_next_list: Vec<i64>,
    #[serde(default)]
    pub playing: bool,
    #[serde(default)]
    pub loading: bool,
    #[serde(default)]
    pub time: f64,
    #[serde(default)]
    pub duration: f64,
    #[serde(default = "default_volume")]
    pub volume: f64,
    #[serde(default = "default_volume")]
    pub volume_before_mute: f64,
    #[serde(default)]
    pub muted: bool,
    #[serde(default)]
    pub repeat_mode: RepeatMode,
    #[serde(default)]
    pub shuffle: bool,
    #[serde(default)]
    pub reversed: bool,
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub is_personal_fm: bool,
    #[serde(default)]
    pub playlist_source: PlaylistSource,
}

fn default_volume() -> f64 {
    1.0
}

impl Default for PlayerUi {
    fn default() -> Self {
        Self {
            current: None,
            list: Vec::new(),
            index: 0,
            shuffled_list: Vec::new(),
            shuffled_index: 0,
            shuffled_positions: Vec::new(),
            play_next_list: Vec::new(),
            playing: false,
            loading: false,
            time: 0.0,
            duration: 0.0,
            volume: default_volume(),
            volume_before_mute: default_volume(),
            muted: false,
            repeat_mode: RepeatMode::Off,
            shuffle: false,
            reversed: false,
            enabled: false,
            is_personal_fm: false,
            playlist_source: PlaylistSource::default(),
        }
    }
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

#[derive(Clone, PartialEq, Serialize, Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    #[serde(default = "default_lang")]
    pub lang: String,
    #[serde(default = "default_appearance")]
    pub appearance: String,
    #[serde(default = "default_theme_color")]
    pub theme_color: String,
    /// Playback quality: `low`, `high`, `lossless` or `hires`.
    #[serde(default = "default_quality")]
    pub music_quality: String,
    /// Quality used when downloading songs for offline playback.
    #[serde(default = "default_quality")]
    pub download_quality: String,
    #[serde(default = "default_lyric_font_size")]
    pub lyric_font_size: u32,
    #[serde(default)]
    pub sub_title_default: bool,
    #[serde(default)]
    pub enable_reversed_mode: bool,
    #[serde(default)]
    pub nyancat_style: bool,
    #[serde(default = "default_lyrics_background")]
    pub lyrics_background: String,
    #[serde(default)]
    pub show_lyrics_time: bool,
    /// Explore categories (page paths) that are switched on; empty means
    /// the default selection.
    #[serde(default)]
    pub enabled_playlist_categories: Vec<String>,
    #[serde(default = "default_volume")]
    pub volume: f64,
    /// Client-side download cache (audio + metadata + lyrics in IndexedDB).
    #[serde(default = "default_true")]
    pub cache_enabled: bool,
}

fn default_lang() -> String {
    "zh-CN".to_string()
}
fn default_appearance() -> String {
    "auto".to_string()
}
fn default_theme_color() -> String {
    "default".to_string()
}
fn default_quality() -> String {
    "high".to_string()
}
fn default_lyric_font_size() -> u32 {
    28
}
fn default_true() -> bool {
    true
}
fn default_lyrics_background() -> String {
    "on".to_string()
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            lang: default_lang(),
            appearance: default_appearance(),
            theme_color: default_theme_color(),
            music_quality: default_quality(),
            download_quality: default_quality(),
            lyric_font_size: default_lyric_font_size(),
            sub_title_default: false,
            enable_reversed_mode: false,
            nyancat_style: false,
            lyrics_background: default_lyrics_background(),
            show_lyrics_time: false,
            enabled_playlist_categories: Vec::new(),
            volume: default_volume(),
            cache_enabled: true,
        }
    }
}

/// One entry of the explore page's category list: an editorial page.
#[derive(Clone, PartialEq, Debug)]
pub struct PlaylistCategory {
    pub name: String,
    /// Editorial page the category lists, e.g. `pages/genre_pop`.
    pub path: String,
    /// Group name: `static`, 流派, 心情与场景, 年代 …
    pub big_cat: String,
}

/// The categories that do not depend on what TIDAL lists.
pub fn static_categories() -> Vec<PlaylistCategory> {
    vec![
        PlaylistCategory {
            name: "全部".to_string(),
            path: "pages/home".to_string(),
            big_cat: "static".to_string(),
        },
        PlaylistCategory {
            name: "推荐歌单".to_string(),
            path: "pages/explore_new_music".to_string(),
            big_cat: "static".to_string(),
        },
    ]
}

/// Whether a category is switched on before the user picks any.
pub fn category_enabled_by_default(category: &PlaylistCategory) -> bool {
    category.big_cat == "static"
        || category.big_cat == "流派"
        || category.big_cat == "年代"
        || matches!(
            category.name.as_str(),
            "派对" | "健身" | "专注" | "舒缓" | "睡眠" | "运动"
        )
}

impl Settings {
    /// Load settings; anything missing falls back to its default.
    pub fn load() -> Self {
        let mut settings = util::storage_get("settings")
            .and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok())
            .and_then(|value| serde_json::from_value::<Settings>(value).ok())
            .unwrap_or_default();
        settings.music_quality = util::normalize_quality(&settings.music_quality).to_string();
        settings.download_quality = util::normalize_quality(&settings.download_quality).to_string();
        if !matches!(settings.lyrics_background.as_str(), "on" | "off") {
            settings.lyrics_background = default_lyrics_background();
        }
        settings.apply_theme();
        settings.save();
        settings
    }

    pub fn save(&self) {
        if let Ok(raw) = serde_json::to_string(self) {
            util::storage_set("settings", &raw);
        }
    }

    pub fn resolved_appearance(&self) -> &'static str {
        match self.appearance.as_str() {
            "light" => "light",
            "dark" => "dark",
            _ => {
                let prefers_dark = web_sys::window()
                    .and_then(|w| w.match_media(DARK_MEDIA_QUERY).ok().flatten())
                    .map(|m| m.matches())
                    .unwrap_or(false);
                if prefers_dark { "dark" } else { "light" }
            }
        }
    }

    pub fn apply_theme(&self) {
        let Some(window) = web_sys::window() else {
            return;
        };
        let Some(document) = window.document() else {
            return;
        };
        let dark = self.resolved_appearance() == "dark";
        if let Some(body) = document.body() {
            let _ = body.set_attribute("data-theme", if dark { "dark" } else { "light" });
            if let Some(root) = document.document_element() {
                let _ = root.set_attribute("data-theme", if dark { "dark" } else { "light" });
            }
            let (primary, primary_bg, primary_bg_t, primary_gradient) =
                theme_preset(&self.theme_color, dark);
            let style = body.style();
            let _ = style.set_property("--color-primary", primary);
            let _ = style.set_property("--color-primary-bg", primary_bg);
            let _ = style.set_property("--color-primary-bg-for-transparent", primary_bg_t);
            let _ = style.set_property("--color-primary-gradient", primary_gradient);
            // Theme colors used by CSS variable presets.
            let _ = style.set_property("-webkit-tap-highlight-color", "transparent");
        }
        if let Some(meta) = document
            .query_selector("meta[name=theme-color]")
            .ok()
            .flatten()
        {
            let _ = meta.set_attribute("content", if dark { "#222" } else { "#fff" });
        }
    }
}

fn theme_preset(
    theme: &str,
    dark: bool,
) -> (&'static str, &'static str, &'static str, &'static str) {
    match (theme, dark) {
        ("sunset", false) => (
            "#dd2476",
            "#ffe1ed",
            "rgba(221, 36, 118, 0.2)",
            "linear-gradient(135deg, #ff512f 0%, #dd2476 100%)",
        ),
        ("sunset", true) => (
            "#ff6fa5",
            "#3d182b",
            "rgba(255, 111, 165, 0.24)",
            "linear-gradient(135deg, #ff512f 0%, #dd2476 100%)",
        ),
        ("ocean", false) => (
            "#0072ff",
            "#e0f2ff",
            "rgba(0, 114, 255, 0.18)",
            "linear-gradient(135deg, #00c6ff 0%, #0072ff 100%)",
        ),
        ("ocean", true) => (
            "#5aa2ff",
            "#15233a",
            "rgba(90, 162, 255, 0.24)",
            "linear-gradient(135deg, #00c6ff 0%, #0072ff 100%)",
        ),
        ("forest", false) => (
            "#56ab2f",
            "#e6f7da",
            "rgba(86, 171, 47, 0.18)",
            "linear-gradient(135deg, #56ab2f 0%, #a8e063 100%)",
        ),
        ("forest", true) => (
            "#7cd957",
            "#1b3020",
            "rgba(124, 217, 87, 0.24)",
            "linear-gradient(135deg, #56ab2f 0%, #a8e063 100%)",
        ),
        (_, false) => ("#335eea", "#eaeffd", "rgba(189, 207, 255, 0.28)", "#335eea"),
        (_, true) => ("#335eea", "#bbcdff", "rgba(255, 255, 255, 0.12)", "#335eea"),
    }
}

#[derive(Clone, PartialEq, Debug, Default)]
pub struct LikedState {
    pub song_ids: Vec<i64>,
    pub songs_with_details: Vec<Track>,
    pub playlists: Vec<Playlist>,
    pub albums: Vec<shared::Album>,
    pub artists: Vec<Artist>,
    pub mvs: Vec<Video>,
    /// Every collection id; `song_ids` mirrors `ids.tracks`.
    pub ids: LikedIds,
}

#[derive(Clone, PartialEq, Debug, Default)]
pub struct LyricState {
    pub lrc: String,
}

#[derive(Clone, PartialEq, Debug, Default)]
pub struct Modals {
    pub add_track_playlist_show: bool,
    pub add_track_id: i64,
    pub new_playlist_show: bool,
    pub after_create_add_track_id: i64,
}

#[derive(Clone, PartialEq, Debug)]
pub struct MenuState {
    pub x: i32,
    pub y: i32,
    pub target: MenuTarget,
}

#[derive(Clone, PartialEq, Debug)]
pub enum MenuTarget {
    Navbar,
    Track {
        track: Track,
        context: TrackContext,
    },
    Playlist {
        id: String,
        name: String,
        subscribed: bool,
        is_own: bool,
    },
    Album {
        id: i64,
        subscribed: bool,
    },
    Artist {
        id: i64,
    },
    Mv {
        id: i64,
    },
    Lyric {
        text: String,
    },
}

#[derive(Clone, PartialEq, Debug, Default)]
pub struct TrackContext {
    pub source_type: String,
    pub playlist_id: String,
    pub album_artist: String,
    pub removable_playlist: bool,
    /// Position of the track in that playlist, needed to remove it.
    pub playlist_index: Option<i64>,
    pub queue_index: Option<usize>,
}

#[derive(Clone, PartialEq, Debug)]
pub struct ToastItem {
    pub id: u64,
    pub text: String,
}

#[derive(Clone, Copy)]
pub struct AppCtx {
    pub user: RwSignal<Option<UserProfile>>,
    /// The server-wide account; `None` until the server answered once.
    pub account: RwSignal<Option<api::Account>>,
    pub account_ready: RwSignal<bool>,
    pub session_epoch: RwSignal<u64>,
    pub player: RwSignal<PlayerUi>,
    pub settings: RwSignal<Settings>,
    pub toasts: RwSignal<Vec<ToastItem>>,
    pub lyrics: RwSignal<LyricState>,
    pub liked: RwSignal<LikedState>,
    pub liked_ready: RwSignal<bool>,
    pub daily_tracks: RwSignal<Vec<Track>>,
    pub daily_loading: RwSignal<bool>,
    pub daily_loaded: RwSignal<bool>,
    pub daily_error: RwSignal<Option<String>>,
    pub personal_fm: RwSignal<Vec<Track>>,
    pub modals: RwSignal<Modals>,
    pub menu: RwSignal<Option<MenuState>>,
    pub show_lyrics: RwSignal<bool>,
    pub reload_bump: RwSignal<u32>,
    /// The explore page's categories, fixed ones plus TIDAL's editorial pages.
    pub explore_categories: RwSignal<Vec<PlaylistCategory>>,
    /// Songs currently being downloaded (progress for the settings manager).
    pub download_tasks: RwSignal<Vec<crate::downloads::DownloadTask>>,
    /// IDs of fully downloaded songs, mirrored from IndexedDB at startup.
    pub downloaded_ids: RwSignal<Vec<i64>>,
}

static TOAST_SEQ: AtomicU64 = AtomicU64::new(1);

impl AppCtx {
    pub fn new() -> Self {
        let settings = Settings::load();
        let mut player_ui = PlayerUi::default();
        player_ui.volume = settings.volume;
        Self {
            user: RwSignal::new(None),
            account: RwSignal::new(None),
            account_ready: RwSignal::new(false),
            session_epoch: RwSignal::new(0),
            player: RwSignal::new(player_ui),
            settings: RwSignal::new(settings),
            toasts: RwSignal::new(Vec::new()),
            lyrics: RwSignal::new(LyricState::default()),
            liked: RwSignal::new(LikedState::default()),
            liked_ready: RwSignal::new(false),
            daily_tracks: RwSignal::new(Vec::new()),
            daily_loading: RwSignal::new(false),
            daily_loaded: RwSignal::new(false),
            daily_error: RwSignal::new(None),
            personal_fm: RwSignal::new(Vec::new()),
            modals: RwSignal::new(Modals::default()),
            menu: RwSignal::new(None),
            show_lyrics: RwSignal::new(false),
            reload_bump: RwSignal::new(0),
            explore_categories: RwSignal::new(static_categories()),
            download_tasks: RwSignal::new(Vec::new()),
            downloaded_ids: RwSignal::new(Vec::new()),
        }
    }

    /// True when the song's audio is stored locally in IndexedDB.
    pub fn is_downloaded(&self, id: i64) -> bool {
        self.downloaded_ids
            .with(|list| list.binary_search(&id).is_ok())
    }

    /// Refresh the downloaded-id index from IndexedDB (sorted for bsearch).
    pub fn refresh_downloaded_ids(&self) {
        let ctx = self.clone();
        spawn_local(async move {
            let ids = match crate::cache::list_downloads().await {
                Ok(list) => {
                    let mut ids: Vec<i64> = list.iter().map(|m| m.id).collect();
                    ids.sort_unstable();
                    ids
                }
                Err(_) => Vec::new(),
            };
            ctx.downloaded_ids.set(ids);
        });
    }

    pub fn toast(&self, message: impl Into<String>) {
        let id = TOAST_SEQ.fetch_add(1, Ordering::Relaxed);
        let text = message.into();
        self.toasts.update(|list| list.push(ToastItem { id, text }));
        let toasts = self.toasts;
        spawn_local(async move {
            TimeoutFuture::new(3200).await;
            toasts.update(|list| list.retain(|t| t.id != id));
        });
    }

    /// Reflect a successful non-track collection change across pages and menus.
    pub fn update_membership<T: PartialEq>(
        &self,
        select: impl FnOnce(&mut LikedIds) -> &mut Vec<T>,
        id: T,
        liked: bool,
    ) {
        self.liked.update(|state| {
            let ids = select(&mut state.ids);
            ids.retain(|item| *item != id);
            if liked {
                ids.push(id);
            }
        });
    }

    pub fn is_liked(&self, id: i64) -> bool {
        self.liked.with(|l| l.song_ids.contains(&id))
    }

    /// Whether any TIDAL login exists on the server.
    pub fn is_logged_in(&self) -> bool {
        self.account
            .with(|a| a.as_ref().is_some_and(|a| a.logged_in))
    }

    /// Whether streaming works: a device-code or Hi-Res login exists.
    pub fn can_play(&self) -> bool {
        self.account
            .get_untracked()
            .as_ref()
            .is_some_and(|account| account.can_play)
    }

    pub fn session_active(&self, epoch: u64) -> bool {
        self.session_epoch.get_untracked() == epoch
            && self
                .account
                .with_untracked(|a| a.as_ref().is_some_and(|a| a.logged_in))
    }

    /// Ask the server who is logged in; the logins live there, not here.
    pub fn refresh_account(&self) {
        let ctx = self.clone();
        let epoch = self.session_epoch.get_untracked();
        spawn_local(async move {
            if let Ok(account) = api::fetch_account().await
                && ctx.session_epoch.get_untracked() == epoch
            {
                ctx.apply_account(account);
            }
            ctx.account_ready.set(true);
        });
    }

    /// Adopt the account the server reports after a login or logout.
    pub fn apply_account(&self, account: api::Account) {
        api::clear_mix_cache();
        self.account_ready.set(true);
        self.close_menu();
        self.modals.set(Modals::default());
        self.liked.set(LikedState::default());
        self.daily_tracks.set(Vec::new());
        self.personal_fm.set(Vec::new());
        self.account.set(Some(account.clone()));
        self.user.set(account.user.clone());
        self.session_epoch
            .update(|epoch| *epoch = epoch.wrapping_add(1));
        self.reload_bump.update(|n| *n += 1);
        self.liked_ready.set(false);
        self.daily_loading.set(false);
        self.daily_loaded.set(false);
        self.daily_error.set(None);
        if account.logged_in {
            self.refresh_likelist();
            self.load_daily_tracks();
            self.refresh_personal_fm();
        }
    }

    /// Log out one login (`official`, `device`, `hires`), or every login.
    pub fn logout(&self, login: Option<&str>) {
        let ctx = self.clone();
        let epoch = self.session_epoch.get_untracked();
        let login = login.map(str::to_string);
        spawn_local(async move {
            let result = api::logout(login.as_deref()).await;
            if ctx.session_epoch.get_untracked() != epoch {
                return;
            }
            match result {
                Ok(account) => ctx.apply_account(account),
                Err(e) => ctx.toast(format!("退出登录失败：{e}")),
            }
        });
    }

    pub fn refresh_likelist(&self) {
        let ctx = self.clone();
        let epoch = ctx.session_epoch.get_untracked();
        spawn_local(async move {
            let result = api::fetch_likelist().await;
            if !ctx.session_active(epoch) {
                return;
            }
            if let Ok(ids) = result {
                let tracks = ids.tracks.clone();
                ctx.liked.update(|l| {
                    l.song_ids = tracks;
                    l.ids = ids;
                });
            }
            ctx.liked_ready.set(true);
        });
    }

    pub fn load_daily_tracks(&self) {
        if !self.is_logged_in()
            || self.daily_loading.get_untracked()
            || self.daily_loaded.get_untracked()
        {
            return;
        }
        self.daily_loading.set(true);
        self.daily_error.set(None);
        let ctx = self.clone();
        let epoch = ctx.session_epoch.get_untracked();
        spawn_local(async move {
            let result = api::fetch_daily_songs().await;
            if !ctx.session_active(epoch) {
                return;
            }
            match result {
                Ok(tracks) => ctx.daily_tracks.set(tracks),
                Err(error) => ctx.daily_error.set(Some(error)),
            }
            ctx.daily_loading.set(false);
            ctx.daily_loaded.set(true);
        });
    }

    pub fn refresh_personal_fm(&self) {
        if !self.is_logged_in() {
            return;
        }
        let ctx = self.clone();
        let epoch = ctx.session_epoch.get_untracked();
        spawn_local(async move {
            if let Ok(tracks) = api::fetch_personal_fm().await
                && ctx.session_active(epoch)
            {
                ctx.personal_fm.set(tracks);
            }
        });
    }

    /// The explore page's categories: the fixed ones plus TIDAL's pages.
    pub fn load_explore_categories(&self) {
        let ctx = self.clone();
        spawn_local(async move {
            let mut list = static_categories();
            if let Ok(groups) = api::fetch_explore_links().await {
                for group in groups {
                    for link in group.links {
                        if list.iter().any(|category| category.path == link.path) {
                            continue;
                        }
                        list.push(PlaylistCategory {
                            name: link.title,
                            path: link.path,
                            big_cat: group.title.clone(),
                        });
                    }
                }
            }
            ctx.explore_categories.set(list);
        });
    }

    pub fn is_category_enabled(&self, category: &PlaylistCategory) -> bool {
        let enabled = self
            .settings
            .with(|settings| settings.enabled_playlist_categories.clone());
        if enabled.is_empty() {
            category_enabled_by_default(category)
        } else {
            enabled.iter().any(|path| path == &category.path)
        }
    }

    /// Switch a category on or off; the first change fixes the whole list.
    pub fn toggle_category(&self, category: &PlaylistCategory) {
        let mut enabled: Vec<String> = self
            .explore_categories
            .get_untracked()
            .iter()
            .filter(|category| self.is_category_enabled(category))
            .map(|category| category.path.clone())
            .collect();
        match enabled.iter().position(|path| path == &category.path) {
            Some(index) => {
                enabled.remove(index);
            }
            None => enabled.push(category.path.clone()),
        }
        self.settings.update(|settings| {
            settings.enabled_playlist_categories = enabled;
            settings.save();
        });
    }

    pub fn close_menu(&self) {
        self.menu.set(None);
    }
}
