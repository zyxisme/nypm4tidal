//! The official OpenAPI (developer app) as a fallback for the user's
//! collection when only the official login exists. It is cursor-paginated
//! and its list entries carry no details, so entries are read here as ids
//! and hydrated from the anonymous catalog.

use futures::stream::{self, StreamExt};
use reqwest::Method;
use serde_json::{Value, json};
use shared::{ItemsPage, LikedIds, PageItem, Playlist};

use crate::client::{Auth, TidalClient};
use crate::error::Result;
use crate::normalize::{self, iso_to_epoch_ms};
use crate::v1::LikedKind;

/// Collection lists are refetched at most this often.
const COLLECTION_TTL_MS: i64 = 60_000;
/// Upper bound on pages followed per list.
const MAX_PAGES: usize = 400;

fn collection_path(kind: LikedKind) -> String {
    format!(
        "/userCollection{}/me/relationships/items",
        kind.v2_collection()
    )
}

/// Cursor of the next page, from `links.next`.
fn next_cursor(body: &Value) -> Option<String> {
    let next = body.pointer("/links/next")?.as_str()?;
    let query = next.split_once('?')?.1;
    url::form_urlencoded::parse(query.as_bytes())
        .find(|(key, _)| key == "page[cursor]")
        .map(|(_, value)| value.into_owned())
}

impl TidalClient {
    /// `(id, addedAt)` of every entry of one collection list, newest first.
    async fn official_collection(&self, kind: LikedKind) -> Result<Vec<(String, String)>> {
        let generation = self.official.generation();
        let cache_key = format!("official-collection/{generation}/{}", kind.v2_collection());
        if let Some(cached) = self.cache.get(&cache_key) {
            return Ok(serde_json::from_value(cached).unwrap_or_default());
        }
        let path = collection_path(kind);
        let mut entries: Vec<(String, String)> = Vec::new();
        let mut cursor: Option<String> = None;
        for _ in 0..MAX_PAGES {
            let mut params: Vec<(&str, String)> = Vec::new();
            if let Some(cursor) = &cursor {
                params.push(("page[cursor]", cursor.clone()));
            }
            let body = self.v2(Method::GET, &path, &params, None).await?;
            if generation != self.official.generation() {
                return Err(crate::error::ApiError::login_required());
            }
            let before = entries.len();
            for entry in body
                .get("data")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                let id = normalize::str_or(entry, "id");
                if id.is_empty() {
                    continue;
                }
                let added = entry
                    .pointer("/meta/addedAt")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                entries.push((id, added));
            }
            cursor = next_cursor(&body);
            if cursor.is_none() || entries.len() == before {
                break;
            }
        }
        self.cache
            .set(&cache_key, json!(entries), COLLECTION_TTL_MS);
        Ok(entries)
    }

    pub(crate) async fn official_liked_ids(&self) -> Result<LikedIds> {
        let mut ids = LikedIds::default();
        for kind in [
            LikedKind::Track,
            LikedKind::Album,
            LikedKind::Artist,
            LikedKind::Playlist,
            LikedKind::Video,
        ] {
            let entries = self.official_collection(kind).await?;
            match kind {
                LikedKind::Track => ids.tracks = numeric_ids(entries),
                LikedKind::Album => ids.albums = numeric_ids(entries),
                LikedKind::Artist => ids.artists = numeric_ids(entries),
                LikedKind::Video => ids.videos = numeric_ids(entries),
                LikedKind::Playlist => {
                    ids.playlists = entries.into_iter().map(|(id, _)| id).collect()
                }
            }
        }
        Ok(ids)
    }

    /// Details of one collection entry from the anonymous catalog.
    async fn hydrate_one(&self, kind: LikedKind, id: String) -> Option<PageItem> {
        let id = id.as_str();
        let auth = Auth::Anonymous;
        let page_item = match kind {
            LikedKind::Track => {
                let value = self
                    .cached_v1_get(auth, &format!("/tracks/{id}"), &[])
                    .await
                    .ok()?;
                PageItem::Track(normalize::track(&value, None))
            }
            LikedKind::Album => {
                let value = self
                    .cached_v1_get(auth, &format!("/albums/{id}"), &[])
                    .await
                    .ok()?;
                PageItem::Album(normalize::album(&value))
            }
            LikedKind::Artist => {
                let value = self
                    .cached_v1_get(auth, &format!("/artists/{id}"), &[])
                    .await
                    .ok()?;
                PageItem::Artist(normalize::artist(&value))
            }
            LikedKind::Video => {
                let value = self
                    .cached_v1_get(auth, &format!("/videos/{id}"), &[])
                    .await
                    .ok()?;
                PageItem::Video(normalize::video(&value))
            }
            LikedKind::Playlist => {
                let value = self
                    .cached_v1_get(auth, &format!("/playlists/{}", validate_uuid(id)?), &[])
                    .await
                    .ok()?;
                PageItem::Playlist(normalize::playlist(&value))
            }
        };
        Some(page_item)
    }

    async fn hydrate(&self, kind: LikedKind, entries: &[(String, String)]) -> Vec<PageItem> {
        stream::iter(entries.to_vec())
            .map(|(id, added)| async move {
                let mut item = self.hydrate_one(kind, id).await?;
                if let PageItem::Playlist(playlist) = &mut item {
                    playlist.created_time = iso_to_epoch_ms(&added).or(playlist.created_time);
                    playlist.subscribed = true;
                }
                Some(item)
            })
            .buffered(6)
            .filter_map(futures::future::ready)
            .collect()
            .await
    }

    pub(crate) async fn official_liked(
        &self,
        kind: LikedKind,
        limit: i64,
        offset: i64,
    ) -> Result<ItemsPage<PageItem>> {
        let entries = self.official_collection(kind).await?;
        let total = entries.len() as i64;
        let start = offset.clamp(0, total) as usize;
        let end = offset.saturating_add(limit).clamp(start as i64, total) as usize;
        let items = self.hydrate(kind, &entries[start..end]).await;
        Ok(ItemsPage {
            items,
            loaded_items: end - start,
            total,
            limit,
            offset,
        })
    }

    pub(crate) async fn official_playlists(
        &self,
        limit: i64,
        offset: i64,
    ) -> Result<ItemsPage<Playlist>> {
        let page = self
            .official_liked(LikedKind::Playlist, limit, offset)
            .await?;
        let items = page
            .items
            .into_iter()
            .filter_map(|item| match item {
                PageItem::Playlist(playlist) => Some(playlist),
                _ => None,
            })
            .collect();
        Ok(ItemsPage {
            items,
            loaded_items: page.loaded_items,
            total: page.total,
            limit,
            offset,
        })
    }

    pub(crate) async fn official_set_liked(
        &self,
        kind: LikedKind,
        id: &str,
        liked: bool,
    ) -> Result<()> {
        if id.is_empty() || id.len() > 128 {
            return Err(crate::error::ApiError::bad_request("无效的 ID"));
        }
        let body = json!({"data": [{"id": id, "type": kind.v2_type()}]});
        let method = if liked { Method::POST } else { Method::DELETE };
        self.v2(method, &collection_path(kind), &[], Some(&body))
            .await?;
        self.cache.invalidate_prefix("official-collection/");
        Ok(())
    }
}

fn numeric_ids(entries: Vec<(String, String)>) -> Vec<i64> {
    entries
        .into_iter()
        .filter_map(|(id, _)| id.parse().ok())
        .collect()
}

fn validate_uuid(uuid: &str) -> Option<&str> {
    let valid = (8..=64).contains(&uuid.len())
        && uuid.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
    valid.then_some(uuid)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Config, auth::TokenResponse, session::SlotKind};

    #[tokio::test]
    async fn collection_keeps_uuids_dates_and_source_offsets() {
        let client = TidalClient::new(Config {
            data_dir: std::env::temp_dir().join(crate::auth::random_hex(12)),
            ..Default::default()
        });
        for kind in ["Tracks", "Albums", "Artists", "Videos"] {
            client.cache.set(
                &format!("official-collection/0/{kind}"),
                json!([["42", ""]]),
                COLLECTION_TTL_MS,
            );
        }
        let id = "edf3b7d2-cb42-41d7-93c0-afa2a395521b";
        let date = "2025-01-02T00:00:00Z";
        client.cache.set(
            "official-collection/0/Playlists",
            json!([["invalid", ""], [id, date]]),
            COLLECTION_TTL_MS,
        );
        client.cache.set(
            &format!("/playlists/{id}?"),
            json!({"uuid":id}),
            COLLECTION_TTL_MS,
        );
        let ids = client.official_liked_ids().await.unwrap();
        assert_eq!(ids.tracks, vec![42]);
        assert_eq!(ids.playlists, vec!["invalid", id]);
        let first = client.official_playlists(1, 0).await.unwrap();
        assert!(first.items.is_empty());
        assert!(first.has_more());
        assert_eq!(first.source_len(), 1);
        let all = client.official_playlists(2, 0).await.unwrap();
        assert!(!all.has_more());
        assert_eq!(all.items.len(), 1);
        assert_eq!(all.items[0].created_time, iso_to_epoch_ms(date));
        std::fs::remove_dir(&client.config.data_dir).unwrap();
    }

    #[test]
    fn late_profile_cannot_restore_or_overwrite_a_login() {
        let client = TidalClient::new(Config {
            data_dir: std::env::temp_dir().join(crate::auth::random_hex(12)),
            ..Default::default()
        });
        let token = TokenResponse {
            refresh_token: Some("test".into()),
            ..Default::default()
        };
        let old = client.official.store_login(&token).unwrap();
        client.official.clear().unwrap();
        assert!(
            !client
                .official
                .update_stored(old, |_| panic!("stale profile"))
        );
        assert!(client.store.session(SlotKind::Official).is_none());
        let new = client.official.store_login(&token).unwrap();
        assert!(
            !client
                .official
                .update_stored(old, |_| panic!("stale profile"))
        );
        client
            .official
            .clear_if_current(old, || panic!("stale logout"))
            .unwrap();
        assert!(client.official.update_stored(new, |s| s.user_id = Some(9)));
        assert_eq!(
            client.store.session(SlotKind::Official).unwrap().user_id,
            Some(9)
        );
        std::fs::remove_file(client.config.data_dir.join("sessions.json")).unwrap();
        std::fs::remove_dir(&client.config.data_dir).unwrap();
    }
}
