//! Download browsing uses only local metadata. A collaboration can belong to
//! several artist cards, which all share the same underlying song.
use crate::cache::{self, SongMeta};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

pub(super) type Song = Arc<SongMeta>;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ViewMode {
    Albums,
    Songs,
    Artists,
}

impl ViewMode {
    pub const ALL: [Self; 3] = [Self::Albums, Self::Songs, Self::Artists];

    pub fn label(self) -> &'static str {
        match self {
            Self::Albums => "专辑",
            Self::Songs => "单曲",
            Self::Artists => "艺人",
        }
    }

    pub fn path(self) -> &'static str {
        match self {
            Self::Albums => "/downloads",
            Self::Songs => "/downloads?view=songs",
            Self::Artists => "/downloads?view=artists",
        }
    }

    pub fn group_path(self, key: &str) -> String {
        let separator = if self == Self::Artists { '&' } else { '?' };
        format!(
            "{}{separator}group={}",
            self.path(),
            crate::api::encode_component(key)
        )
    }

    pub fn sort_keys(self) -> &'static [SortKey] {
        use SortKey::*;
        match self {
            Self::Albums => &[Date, Album, Artist, Size],
            Self::Songs => &[Date, Title, Artist, Album, Size],
            Self::Artists => &[Date, Artist, Size],
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum SortKey {
    Date,
    Title,
    Artist,
    Album,
    Size,
}

impl SortKey {
    pub fn label(self) -> &'static str {
        match self {
            Self::Date => "下载时间",
            Self::Title => "歌曲名",
            Self::Artist => "艺人",
            Self::Album => "专辑名",
            Self::Size => "文件大小",
        }
    }
}

#[derive(Clone, PartialEq, Default)]
pub(super) struct Group {
    pub key: String,
    pub name: String,
    pub artist: String,
    pub image: String,
    pub songs: Vec<Song>,
    total: i64,
    latest: u64,
    size: u64,
}

impl Group {
    pub fn summary(&self) -> String {
        let count = self.songs.len();
        let size = cache::human_bytes(self.size);
        if self.total > count as i64 {
            format!("{count} / {} 首 · {size}", self.total)
        } else {
            format!("{count} 首 · {size}")
        }
    }

    fn add(&mut self, song: &Song) {
        // All credits for a track are processed together.
        if self.songs.last().is_some_and(|s| s.id == song.id) {
            return;
        }
        self.latest = self.latest.max(song.downloaded_at);
        self.size += song.size;
        self.songs.push(song.clone());
    }
}

pub(super) fn group_key(id: i64, name: &str) -> String {
    if id != 0 {
        id.to_string()
    } else {
        format!("name-{}", name.trim().to_lowercase())
    }
}

pub(super) fn album_key(song: &SongMeta) -> String {
    if song.album_id != 0 {
        song.album_id.to_string()
    } else {
        group_key(0, &format!("{} / {}", song.album, song.artists))
    }
}

fn add_album(groups: &mut HashMap<String, Group>, song: &Song) {
    let title = if song.album.trim().is_empty() {
        "未知专辑"
    } else {
        &song.album
    };
    let key = album_key(song);
    let group = groups.entry(key.clone()).or_insert_with(|| Group {
        key,
        name: title.to_string(),
        artist: song.artists.clone(),
        image: song.track.cover(640),
        ..Default::default()
    });
    if let Some(album) = &song.album_info {
        group.total = group.total.max(album.number_of_tracks);
        if !album.artists.is_empty() {
            group.artist = album.artist_name();
        }
        if !album.name.is_empty() {
            group.name.clone_from(&album.name);
        }
        if group.image.is_empty() {
            group.image = album.cover(640);
        }
    }
    if group.image.is_empty() {
        group.image = song.track.cover(640);
    }
    group.add(song);
}

fn add_artists(groups: &mut HashMap<String, Group>, song: &Song) {
    let mut add = |id, name: &str, image: String| {
        let name = if name.trim().is_empty() {
            "未知艺人"
        } else {
            name
        };
        let key = group_key(id, name);
        let group = groups.entry(key.clone()).or_insert_with(|| Group {
            key,
            name: name.into(),
            ..Default::default()
        });
        if group.image.is_empty() {
            group.image = image;
        }
        group.add(song);
    };
    if song.track.artists.is_empty() {
        add(0, &song.artists, String::new());
    } else {
        for artist in song.track.artist_refs() {
            add(artist.id, &artist.name, artist.image(480));
        }
    }
}

fn matches(song: &Song, query: &str, include_artists: bool) -> bool {
    song.name.to_lowercase().contains(query)
        || song.album.to_lowercase().contains(query)
        || (include_artists && song.artists.to_lowercase().contains(query))
}

/// Keep every album in disc/track order, independent of how the cards are sorted.
pub(super) fn groups_for(items: &[Song], mode: ViewMode) -> Vec<Group> {
    let mut groups = HashMap::new();
    for song in items {
        match mode {
            ViewMode::Albums => add_album(&mut groups, song),
            ViewMode::Artists => add_artists(&mut groups, song),
            ViewMode::Songs => return Vec::new(),
        }
    }
    let mut groups: Vec<_> = groups.into_values().collect();
    for group in &mut groups {
        group.songs.sort_by_key(|s| {
            let t = &s.track;
            (
                t.disc(),
                t.track_number.filter(|n| *n > 0).unwrap_or(i64::MAX),
                s.id,
            )
        });
        if mode == ViewMode::Artists {
            group
                .songs
                .sort_by_cached_key(|s| (s.album.to_lowercase(), s.album_id));
        }
    }
    groups
}

pub(super) fn filter_groups(
    groups: &[Group],
    mode: ViewMode,
    query: &str,
    key: SortKey,
    ascending: bool,
) -> Vec<Group> {
    let query = query.trim().to_lowercase();
    let mut groups: Vec<_> = groups
        .iter()
        .filter(|g| {
            query.is_empty()
                || g.name.to_lowercase().contains(&query)
                || g.artist.to_lowercase().contains(&query)
                || g.songs
                    .iter()
                    .any(|s| matches(s, &query, mode == ViewMode::Albums))
        })
        .cloned()
        .collect();
    groups.sort_by_cached_key(|g| (g.name.to_lowercase(), g.key.clone()));
    match key {
        SortKey::Date => groups.sort_by_key(|g| g.latest),
        SortKey::Size => groups.sort_by_key(|g| g.size),
        SortKey::Artist if mode == ViewMode::Albums => {
            groups.sort_by_cached_key(|g| g.artist.to_lowercase())
        }
        _ => {}
    }
    if !ascending {
        groups.reverse();
    }
    groups
}

pub(super) fn unique_songs(groups: &[Group]) -> Vec<Song> {
    let mut seen = HashSet::new();
    groups
        .iter()
        .flat_map(|g| &g.songs)
        .filter(|s| seen.insert(s.id))
        .cloned()
        .collect()
}

pub(super) fn filter_songs(
    items: &[Song],
    query: &str,
    key: SortKey,
    ascending: bool,
) -> Vec<Song> {
    let query = query.trim().to_lowercase();
    let mut songs: Vec<_> = items
        .iter()
        .filter(|s| query.is_empty() || matches(s, &query, true))
        .cloned()
        .collect();
    match key {
        SortKey::Date => songs.sort_by_key(|s| s.downloaded_at),
        SortKey::Title => songs.sort_by_cached_key(|s| s.name.to_lowercase()),
        SortKey::Artist => songs.sort_by_cached_key(|s| s.artists.to_lowercase()),
        SortKey::Album => songs.sort_by_cached_key(|s| s.album.to_lowercase()),
        SortKey::Size => songs.sort_by_key(|s| s.size),
    }
    if !ascending {
        songs.reverse();
    }
    songs
}
