use crate::api;
use crate::components::{CoverRow, DailyTracksCard, ErrorView, FMCard, PageLoading, RowItem};
use leptos::prelude::*;
use leptos_router::components::A;
use shared::{Album, Artist, Playlist};

#[component]
pub fn HomePage() -> impl IntoView {
    let recommended = LocalResource::new(|| async { api::fetch_personalized(10).await });

    let new_albums = LocalResource::new(|| async { api::fetch_new_albums(10).await });

    // TIDAL's current top artists; six of them, in a new order every time.
    let artists = LocalResource::new(|| async {
        let page = api::fetch_page("pages/explore_top_music").await?;
        let mut list: Vec<Artist> = page
            .modules
            .iter()
            .find(|module| module.kind.starts_with("ARTIST_LIST"))
            .map(|module| api::artists(&module.items))
            .unwrap_or_default();
        let mut picked = Vec::new();
        while !list.is_empty() && picked.len() < 6 {
            let idx = (js_sys::Math::random() * list.len() as f64) as usize % list.len();
            picked.push(list.remove(idx));
        }
        Ok::<_, String>(picked)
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
