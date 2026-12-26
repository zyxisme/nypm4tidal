use crate::components::TrackList;
use crate::player;
use crate::store::AppCtx;
use leptos::prelude::*;
use leptos::task::spawn_local;
use shared::Track;

#[component]
pub fn NextPage() -> impl IntoView {
    let ctx = use_context::<AppCtx>().expect("AppCtx");
    let current = Memo::new(move |_| ctx.player.get().current.clone());
    let play_next_ids = Memo::new(move |_| ctx.player.get().play_next_list.clone());
    let upcoming_ids = Memo::new(move |_| {
        let state = ctx.player.get();
        let list = state.active_list().to_vec();
        let idx = state.active_index();
        list.into_iter()
            .skip(idx + 1)
            .take(100)
            .collect::<Vec<i64>>()
    });
    let all_ids = Memo::new(move |_| {
        let mut ids = play_next_ids.get();
        ids.extend(upcoming_ids.get());
        ids
    });
    let cache = RwSignal::new(Vec::<Track>::new());

    Effect::new(move |_| {
        let wanted = all_ids.get();
        let known = cache.get_untracked();
        let mut missing: Vec<i64> = wanted
            .iter()
            .copied()
            .filter(|id| !known.iter().any(|t| t.id == *id))
            .collect();
        if missing.is_empty() {
            return;
        }
        let has_local = ctx
            .downloaded_ids
            .with(|ids| missing.iter().any(|id| ids.binary_search(id).is_ok()));
        spawn_local(async move {
            let remember = move |tracks: Vec<Track>| {
                cache.update(|all| {
                    for track in tracks {
                        if !all.iter().any(|t| t.id == track.id) {
                            all.push(track);
                        }
                    }
                });
            };
            if has_local && let Ok(downloads) = crate::cache::list_downloads().await {
                let local: std::collections::HashMap<_, _> =
                    downloads.into_iter().map(|m| (m.id, m.track)).collect();
                let tracks = missing
                    .iter()
                    .filter_map(|id| local.get(id).cloned())
                    .collect();
                missing.retain(|id| !local.contains_key(id));
                remember(tracks);
            }
            if !missing.is_empty()
                && let Ok(tracks) = crate::api::fetch_songs_detail(&missing).await
            {
                remember(tracks);
            }
        });
    });

    let tracks_for_ids = move |ids: Vec<i64>, start: usize| -> Vec<Track> {
        let known = cache.get();
        ids.into_iter()
            .enumerate()
            .filter_map(|(index, id)| {
                let mut track = known.iter().find(|t| t.id == id)?.clone();
                track.index = Some((start + index) as i64);
                Some(track)
            })
            .collect()
    };

    view! {
        <div class="next-tracks">
            <h1>"正在播放"</h1>
            {move || {
                let list: Vec<Track> = current.get().into_iter().collect();
                view! {
                    <TrackList
                        tracks=list
                        kind="playlist".to_string()
                        source_kind="artist".to_string()

                        source_path="".to_string()
                        no_dblclick=true
                    />
                }
            }}

            {move || {
                let ids = play_next_ids.get();
                if ids.is_empty() {
                    return view! { <div></div> }.into_any();
                }
                let tracks = tracks_for_ids(ids, 0);
                let ctx_clear = ctx.clone();
                view! {
                    <>
                        <h1>
                            <span>"插队播放"</span>
                            <button on:click=move |_| player::clear_play_next(&ctx_clear)>"清除队列"</button>
                        </h1>
                        <TrackList
                            tracks=tracks
                            kind="playlist".to_string()
                            highlight_playing=false
                            queue_mode=true
                            queue_play=true
                            source_kind="artist".to_string()

                            source_path="".to_string()
                        />
                    </>
                }.into_any()
            }}

            <h1>"即将播放"</h1>
            {move || {
                let ids = upcoming_ids.get();
                let tracks = tracks_for_ids(ids, ctx.player.with(|p| p.active_index() + 1));
                view! {
                    <TrackList
                        tracks=tracks
                        kind="playlist".to_string()
                        highlight_playing=false
                        queue_play=true
                        source_kind="artist".to_string()

                        source_path="".to_string()
                    />
                }
            }}
        </div>
    }
}
