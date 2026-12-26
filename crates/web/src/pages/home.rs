use crate::api;
use crate::components::{CoverRow, DailyTracksCard, ErrorView, FMCard, PageLoading, RowItem};
use leptos::prelude::*;
use leptos_router::components::A;
use shared::{Album, Artist, Page, PageItem, Playlist};
use std::collections::HashSet;

fn top_artists(page: &Page) -> Vec<Artist> {
    let valid = |a: &Artist| a.id > 0 && !a.name.trim().is_empty();
    let mut list: Vec<_> = page
        .modules
        .iter()
        .filter(|m| m.kind.starts_with("ARTIST_LIST"))
        .flat_map(|m| api::artists(&m.items))
        .filter(valid)
        .collect();
    // Some regions return "Top Artists" as playlists. Use actual artist
    // credits from this chart instead of guessing IDs from playlist titles.
    if list.is_empty() {
        for item in page.modules.iter().flat_map(|m| &m.items) {
            let credits = match item {
                PageItem::Track(track) => &track.artists,
                PageItem::Album(album) => &album.artists,
                _ => continue,
            };
            list.extend(credits.iter().filter(|a| valid(a)).cloned());
        }
    }
    // Prefer a pictured credit when the same artist occurs more than once.
    let has_picture = |a: &Artist| a.picture.as_deref().is_some_and(|s| !s.is_empty());
    list.sort_by_key(|a| !has_picture(a));
    let mut seen = HashSet::new();
    list.retain(|a| seen.insert(a.id));

    let mut picked = Vec::new();
    while !list.is_empty() && picked.len() < 6 {
        let pictured = list.partition_point(has_picture);
        let count = if pictured > 0 { pictured } else { list.len() };
        let idx = (js_sys::Math::random() * count as f64) as usize;
        picked.push(list.remove(idx));
    }
    picked
}

#[component]
pub fn HomePage() -> impl IntoView {
    let recommended = LocalResource::new(|| async { api::fetch_personalized(10).await });

    let new_albums = LocalResource::new(|| async { api::fetch_new_albums(10).await });

    // TIDAL's current top artists; six of them, in a new order every time.
    let artists = LocalResource::new(|| async {
        let page = api::fetch_page("pages/explore_top_music").await?;
        Ok::<_, String>(top_artists(&page))
    });

    let toplists = LocalResource::new(|| async {
        let all: Vec<Playlist> = api::fetch_toplist().await?;
        Ok::<_, String>(all.into_iter().take(5).collect::<Vec<Playlist>>())
    });

    view! {
        <div class="home">
            <div class="index-row">
                <div class="title">
                    <span>"推荐歌单"</span>
                    <A href="/explore?category=pages%2Fhome">"查看全部"</A>
                </div>
                {move || match recommended.get() {
                    None => view! { <PageLoading /> }.into_any(),
                    Some(Err(e)) => view! { <ErrorView message=e /> }.into_any(),
                    Some(Ok(list)) => {
                        let items: Vec<RowItem> = list
                            .iter()
                            .map(|p| RowItem::playlist(p, "copywriter"))
                            .collect();
                        view! { <CoverRow items=items kind="playlist".to_string() column_number=5 /> }.into_any()
                    }
                }}
            </div>

            <div class="index-row">
                <div class="title">" For You "</div>
                <div class="for-you-row">
                    <DailyTracksCard />
                    <FMCard />
                </div>
            </div>

            <Show when=move || !matches!(artists.get(), Some(Ok(list)) if list.is_empty())>
                <div class="index-row">
                    <div class="title">"推荐艺人"</div>
                    {move || match artists.get() {
                        None => view! { <PageLoading /> }.into_any(),
                        Some(Err(e)) => view! { <ErrorView message=e /> }.into_any(),
                        Some(Ok(list)) => {
                            let items: Vec<RowItem> = list.iter().map(RowItem::artist).collect();
                            view! { <CoverRow items=items kind="artist".to_string() column_number=6 /> }.into_any()
                        }
                    }}
                </div>
            </Show>

            <div class="index-row">
                <div class="title">
                    <span>"新专速递"</span>
                    <A href="/new-album">"查看全部"</A>
                </div>
                {move || match new_albums.get() {
                    None => view! { <PageLoading /> }.into_any(),
                    Some(Err(e)) => view! { <ErrorView message=e /> }.into_any(),
                    Some(Ok(list)) => {
                        let items: Vec<RowItem> = list
                            .iter()
                            .map(|a: &Album| RowItem::album(a, "artist"))
                            .collect();
                        view! { <CoverRow items=items kind="album".to_string() column_number=5 /> }.into_any()
                    }
                }}
            </div>

            <div class="index-row">
                <div class="title">
                    <span>"排行榜"</span>
                    <A href="/explore?category=pages%2Fexplore_top_music">"查看全部"</A>
                </div>
                {move || match toplists.get() {
                    None => view! { <PageLoading /> }.into_any(),
                    Some(Err(e)) => view! { <ErrorView message=e /> }.into_any(),
                    Some(Ok(list)) => {
                        let items: Vec<RowItem> = list
                            .iter()
                            .map(|p| RowItem::playlist(p, "trackCount"))
                            .collect();
                        view! { <CoverRow items=items kind="playlist".to_string() column_number=5 /> }.into_any()
                    }
                }}
            </div>
        </div>
    }
}
