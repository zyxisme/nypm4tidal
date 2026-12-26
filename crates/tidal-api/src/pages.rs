//! TIDAL's editorial pages (`pages/home`, `pages/explore`, genre pages,
//! mixes …) into the shared `Page` model. Only modules the frontend can show
//! are kept; banners, text blocks and headers are dropped.

use serde_json::Value;
use shared::{Page, PageData, PageItem, PageLink, PageModule};

use crate::normalize::{self, opt_i64, opt_str, str_or};

/// Kinds whose `pagedList.items` are the items themselves.
const LIST_KINDS: [&str; 10] = [
    "PLAYLIST_LIST",
    "ALBUM_LIST",
    "TRACK_LIST",
    "VIDEO_LIST",
    "ARTIST_LIST",
    "MIX_LIST",
    "ITEM_LIST",
    "MIXED_TYPES_LIST",
    "ITEM_LIST_WITH_ROLES",
    "HIGHLIGHT_MODULE",
];

/// Kinds whose items are links to other pages.
const LINK_KINDS: [&str; 4] = [
    "PAGE_LINKS",
    "PAGE_LINKS_CLOUD",
    "SHORTCUT_LIST",
    "HORIZONTAL_LIST",
];

fn rows_modules(v: &Value) -> Vec<&Value> {
    let mut modules = Vec::new();
    if let Some(rows) = v.get("rows").and_then(Value::as_array) {
        for row in rows {
            if let Some(list) = row.get("modules").and_then(Value::as_array) {
                modules.extend(list);
            }
        }
    } else if let Some(items) = v.get("items").and_then(Value::as_array) {
        modules.extend(items);
    }
    modules
}

/// Guess what an unwrapped item is from its fields.
fn infer(v: &Value) -> Option<PageItem> {
    if !v.is_object() {
        return None;
    }
    if v.get("uuid").is_some() {
        return Some(PageItem::Playlist(normalize::playlist(v)));
    }
    if v.get("mixType").is_some() || v.pointer("/images/LARGE").is_some() {
        return Some(PageItem::Playlist(normalize::mix(v)));
    }
    if v.get("imageId").is_some() {
        return Some(PageItem::Video(normalize::video(v)));
    }
    if v.get("numberOfTracks").is_some() || v.get("numberOfVideos").is_some() {
        return Some(PageItem::Album(normalize::album(v)));
    }
    if v.get("artistTypes").is_some() {
        return Some(PageItem::Artist(normalize::artist(v)));
    }
    if v.get("duration").is_some() && (v.get("album").is_some() || v.get("trackNumber").is_some()) {
        return Some(PageItem::Track(normalize::track(v, None)));
    }
    None
}

/// Map one module item. `kind` is the module type (empty when unknown).
pub fn page_item(v: &Value, kind: &str) -> Option<PageItem> {
    if let Some(item) = v.get("item").filter(|item| item.is_object()) {
        return match str_or(v, "type").to_ascii_uppercase().as_str() {
            "TRACK" => Some(PageItem::Track(normalize::track(item, opt_i64(v, "index")))),
            "VIDEO" => Some(PageItem::Video(normalize::video(item))),
            "ALBUM" => Some(PageItem::Album(normalize::album(item))),
            "ARTIST" => Some(PageItem::Artist(normalize::artist(item))),
            "PLAYLIST" => Some(PageItem::Playlist(normalize::playlist(item))),
            "MIX" => Some(PageItem::Playlist(normalize::mix(item))),
            _ => infer(item),
        };
    }
    match kind {
        "PLAYLIST_LIST" => Some(PageItem::Playlist(normalize::playlist(v))),
        "MIX_LIST" => Some(PageItem::Playlist(normalize::mix(v))),
        "ALBUM_LIST" => Some(PageItem::Album(normalize::album(v))),
        "TRACK_LIST" => Some(PageItem::Track(normalize::track(v, None))),
        "VIDEO_LIST" => Some(PageItem::Video(normalize::video(v))),
        "ARTIST_LIST" => Some(PageItem::Artist(normalize::artist(v))),
        _ => infer(v),
    }
}

/// Promotions and links: `{title, apiPath, imageId}` or
/// `{header, shortHeader, artifactId, imageId}`.
fn link(v: &Value) -> Option<PageLink> {
    let title = opt_str(v, "title")
        .or_else(|| opt_str(v, "shortHeader"))
        .or_else(|| opt_str(v, "header"))?;
    let path = opt_str(v, "apiPath")
        .or_else(|| opt_str(v, "artifactId"))
        .unwrap_or_default();
    let image = opt_str(v, "imageId").or_else(|| opt_str(v, "icon"));
    Some(PageLink { title, path, image })
}

fn module(v: &Value) -> Option<PageModule> {
    let kind = str_or(v, "type");
    let title = str_or(v, "title");
    let paged = v.get("pagedList");
    let items: Vec<Value> = paged
        .and_then(|p| p.get("items"))
        .or_else(|| v.get("items"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let total = paged
        .and_then(|p| opt_i64(p, "totalNumberOfItems"))
        .unwrap_or(items.len() as i64);
    let data_path = paged.and_then(|p| opt_str(p, "dataApiPath"));
    let more_path = v
        .get("showMore")
        .and_then(|more| opt_str(more, "apiPath"))
        .or_else(|| v.get("showMore").and_then(|more| opt_str(more, "title")));
    let (kind, items): (String, Vec<PageItem>) = if LINK_KINDS.contains(&kind.as_str())
        || kind.ends_with("_PROMOTIONS")
        || kind == "MULTIPLE_TOP_PROMOTIONS"
    {
        (
            kind,
            items
                .iter()
                .filter_map(|item| link(item).map(PageItem::Link))
                .collect(),
        )
    } else if LIST_KINDS.contains(&kind.as_str()) {
        (
            kind.clone(),
            items
                .iter()
                .filter_map(|item| page_item(item, &kind))
                .collect(),
        )
    } else {
        return None;
    };
    Some(PageModule {
        kind,
        title,
        items,
        total,
        data_path,
        more_path,
    })
}

/// Parse a page document.
pub fn page(v: &Value) -> Page {
    Page {
        title: str_or(v, "title"),
        modules: rows_modules(v).into_iter().filter_map(module).collect(),
    }
}

/// Parse one page of a module's items (`pages/data/<id>`).
pub fn page_data(v: &Value) -> PageData {
    let items: Vec<PageItem> = v
        .get("items")
        .and_then(Value::as_array)
        .map(|list| list.iter().filter_map(|item| page_item(item, "")).collect())
        .unwrap_or_default();
    PageData {
        total: opt_i64(v, "totalNumberOfItems")
            .or_else(|| opt_i64(v, "total"))
            .unwrap_or(items.len() as i64),
        limit: opt_i64(v, "limit").unwrap_or(items.len() as i64),
        offset: opt_i64(v, "offset").unwrap_or(0),
        items,
    }
}

/// The `mix` object of a page's `MIX_HEADER` module.
pub fn mix_header(v: &Value) -> Option<Value> {
    rows_modules(v)
        .into_iter()
        .find(|module| module.get("type").and_then(Value::as_str) == Some("MIX_HEADER"))
        .and_then(|module| module.get("mix"))
        .cloned()
}

/// All links of a page, flattened.
pub fn links(v: &Value) -> Vec<PageLink> {
    page(v)
        .modules
        .into_iter()
        .flat_map(|module| module.items)
        .filter_map(|item| match item {
            PageItem::Link(link) => Some(link),
            _ => None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn keeps_lists_and_links_only() {
        let v = json!({
            "title": "Home",
            "rows": [{"modules": [
                {"type": "PLAYLIST_LIST", "title": "The Hits", "pagedList": {"totalNumberOfItems": 10, "dataApiPath": "pages/data/x",
                    "items": [{"uuid": "u1", "title": "Hits", "type": "EDITORIAL", "numberOfTracks": 20}]}, "showMore": {"title": "View all", "apiPath": "pages/single-module-page/1/2/3/1"}},
                {"type": "TEXT_BLOCK", "title": "Ad", "text": "hello"},
                {"type": "PAGE_LINKS", "title": "", "pagedList": {"totalNumberOfItems": 2, "items": [{"title": "Pop", "apiPath": "pages/genre_pop", "imageId": "i1"}]}}
            ]}]
        });
        let p = page(&v);
        assert_eq!(p.title, "Home");
        assert_eq!(p.modules.len(), 2);
        assert_eq!(p.modules[0].data_path.as_deref(), Some("pages/data/x"));
        assert_eq!(
            p.modules[0].more_path.as_deref(),
            Some("pages/single-module-page/1/2/3/1")
        );
        assert!(matches!(&p.modules[0].items[0], PageItem::Playlist(pl) if pl.id == "u1"));
        assert!(matches!(&p.modules[1].items[0], PageItem::Link(l) if l.path == "pages/genre_pop"));
    }

    #[test]
    fn wrapped_items_follow_their_type() {
        let v = json!({"items": [
            {"type": "track", "index": 100000, "item": {"id": 1, "title": "A", "duration": 10}},
            {"type": "video", "item": {"id": 2, "title": "V", "imageId": "x", "duration": 100}},
            {"id": 3, "title": "Plain", "duration": 5, "trackNumber": 1, "album": {"id": 9, "title": "Al"}}
        ], "totalNumberOfItems": 3, "limit": 10, "offset": 0});
        let d = page_data(&v);
        assert_eq!(d.items.len(), 3);
        assert!(matches!(&d.items[0], PageItem::Track(t) if t.index == Some(100_000)));
        assert!(matches!(&d.items[1], PageItem::Video(_)));
        assert!(matches!(&d.items[2], PageItem::Track(t) if t.id == 3));
    }
}
