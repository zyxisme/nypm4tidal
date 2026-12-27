use crate::api;
use crate::components::{CoverRow, Icon, MvRow, PageLoading, RowItem, TrackList};
use crate::player;
use crate::store::{AppCtx, LIKED_PLAYLIST_ID};
use leptos::prelude::*;
use leptos::task::spawn_local;
use leptos_router::hooks::use_navigate;
use shared::{Album, Artist, Playlist, Track, Video};

fn pick_lyric_lines(lrc: &str) -> Vec<String> {
    let lines: Vec<String> = shared::lyrics::parse(lrc)
        .into_iter()
        .map(|l| l.content)
        .filter(|c| {
            let c = c.trim();
            !c.is_empty() && !c.contains("作词") && !c.contains("作曲") && !c.contains("编曲")
        })
        .collect();
    if lines.is_empty() {
        return Vec::new();
    }
    let take = lines.len().min(3);
    let max_start = lines.len().saturating_sub(take);
    let start = if max_start == 0 {
        0
    } else {
        (js_sys::Math::random() * (max_start as f64 + 1.0)) as usize % (max_start + 1)
    };
    lines.into_iter().skip(start).take(take).collect()
}

#[component]
pub fn LibraryPage() -> impl IntoView {
    let ctx = use_context::<AppCtx>().expect("AppCtx");
    let navigate = use_navigate();
    let logged = Memo::new(move |_| ctx.is_logged_in());

    let playlists = RwSignal::new(Vec::<Playlist>::new());
    let albums = RwSignal::new(Vec::<Album>::new());
    let artists = RwSignal::new(Vec::<Artist>::new());
    let mvs = RwSignal::new(Vec::<Video>::new());
    let liked_details = RwSignal::new(Vec::<Track>::new());
    let picked_lyric = RwSignal::new(Vec::<String>::new());
    let current_tab = RwSignal::new("playlists".to_string());
    let playlist_filter = Memo::new(move |_| ctx.settings.with(|s| s.playlist_filter.clone()));
    let filter_menu = RwSignal::new(None::<(i32, i32)>);
    let play_menu = RwSignal::new(None::<(i32, i32)>);

    Effect::new({
        let navigate = navigate.clone();
        move |_| {
            let ready = ctx.account_ready.get();
            let is_logged = logged.get();
            if !ready {
                return;
            }
            if !is_logged {
                navigate("/login", Default::default());
            }
        }
    });

    Effect::new({
        let ctx = ctx.clone();
        move |_| {
            let revision = ctx.reload_bump.get();
            let epoch = ctx.session_epoch.get();
            if !ctx.liked_ready.get() || !logged.get() {
                playlists.set(Vec::new());
                albums.set(Vec::new());
                artists.set(Vec::new());
                mvs.set(Vec::new());
                liked_details.set(Vec::new());
                picked_lyric.set(Vec::new());
                return;
            }
            let active = move || {
                ctx.session_active(epoch)
                    && ctx.reload_bump.get_untracked() == revision
                    && !playlists.is_disposed()
            };
            // Playlists
            {
                let ctx2 = ctx.clone();
                spawn_local(async move {
                    if let Ok(list) = api::fetch_all_user_playlists().await
                        && active()
                    {
                        ctx2.liked.update(|l| l.playlists = list.clone());
                        playlists.set(list);
                    }
                });
            }
            // Albums, artists, videos
            {
                let ctx2 = ctx.clone();
                spawn_local(async move {
                    if let Ok(items) = api::fetch_all_liked("album").await
                        && active()
                    {
                        let list = api::albums(&items);
                        ctx2.liked.update(|l| l.albums = list.clone());
                        albums.set(list);
                    }
                });
            }
            {
                let ctx2 = ctx.clone();
                spawn_local(async move {
                    if let Ok(items) = api::fetch_all_liked("artist").await
                        && active()
                    {
                        let list = api::artists(&items);
                        ctx2.liked.update(|l| l.artists = list.clone());
                        artists.set(list);
                    }
                });
            }
            {
                let ctx2 = ctx.clone();
                spawn_local(async move {
                    if let Ok(items) = api::fetch_all_liked("video").await
                        && active()
                    {
                        let list = api::videos(&items);
                        ctx2.liked.update(|l| l.mvs = list.clone());
                        mvs.set(list);
                    }
                });
            }
            // The first liked songs and a few lyric lines of a random one
            {
                let ctx2 = ctx.clone();
                spawn_local(async move {
                    let ids = ctx2.liked.with_untracked(|l| l.song_ids.clone());
                    let head: Vec<i64> = ids.iter().take(12).copied().collect();
                    if let Ok(tracks) = api::fetch_songs_detail(&head).await
                        && active()
                    {
                        ctx2.liked.update(|l| l.songs_with_details = tracks.clone());
                        liked_details.set(tracks);
                    }
                    if !active() {
                        return;
                    }
                    if !ids.is_empty() {
                        let pick =
                            ids[(js_sys::Math::random() * ids.len() as f64) as usize % ids.len()];
                        // A random library preview should not send listening history to other providers.
                        if let Ok(payload) =
                            api::fetch_lyric_full(pick, shared::LyricSource::Tidal).await
                            && active()
                            && let Some(lrc) = payload.lrc
                        {
                            let lines = pick_lyric_lines(&lrc.lyric);
                            if !lines.is_empty() {
                                picked_lyric.set(lines);
                            }
                        }
                    }
                });
            }
        }
    });

    let filtered_playlists = Memo::new(move |_| {
        let list = playlists.get();
        let uid = ctx.user.get().map(|u| u.id).unwrap_or(0);
        let filter = playlist_filter.get();
        list.into_iter()
            .filter(|p| match filter.as_str() {
                "mine" => p.creator_id() != 0 && p.creator_id() == uid,
                "liked" => p.creator_id() == 0 || p.creator_id() != uid,
                _ => true,
            })
            .collect::<Vec<_>>()
    });

    view! {
        <div class="library-page">
            {move || {
                if !ctx.account_ready.get() || !logged.get() {
                    return view! { <PageLoading /> }.into_any();
                }
                let user = ctx.user.get().unwrap_or_default();
                let nickname = user.nickname.clone();
                let avatar = user.avatar(512);
                let liked_count = ctx.liked.get().song_ids.len();
                let filter_label = match playlist_filter.get().as_str() {
                    "mine" => "创建的歌单",
                    "liked" => "收藏的歌单",
                    _ => "全部歌单",
                };
                let ctx_albums = ctx.clone();
                let ctx_artists = ctx.clone();
                let ctx_mvs = ctx.clone();
                let ctx_new_btn = ctx.clone();
                let nav_liked = navigate.clone();

                view! {
                    <h1>
                        <img class="avatar" src=ctx.artwork(avatar) on:error=crate::util::avatar_error loading="lazy" alt="" />
                        {format!("{nickname}的音乐库")}
                    </h1>

                    <div class="section-one">
                        <div
                            class="liked-songs"
                            on:click=move |_| nav_liked("/library/liked-songs", Default::default())
                        >
                            <div class="top">
                                <p>
                                    {move || {
                                        picked_lyric.get().into_iter().map(|line| view! {
                                            <span>{line}<br /></span>
                                        }).collect_view()
                                    }}
                                </p>
                            </div>
                            <div class="bottom">
                                <div class="titles">
                                    <div class="title">"我喜欢的音乐"</div>
                                    <div class="sub-title">{format!("{liked_count} 首歌")}</div>
                                </div>
                                <button on:click=move |ev: web_sys::MouseEvent| {
                                    ev.stop_propagation();
                                    play_menu.set(Some((ev.client_x(), ev.client_y())));
                                }>
                                    <Icon name="play" />
                                </button>
                            </div>
                        </div>
                        <div class="songs">
                            {move || view! {
                                <TrackList
                                    tracks=liked_details.get()
                                    kind="tracklist".to_string()
                                    column_number=3
                                    source_kind="playlist".to_string()
                                    source_id=LIKED_PLAYLIST_ID.to_string()
                                    source_path="/library/liked-songs".to_string()
                                    play_mode="playlist".to_string()
                                />
                            }}
                        </div>
                    </div>

                    <div class="section-two">
                        <div class="tabs-row">
                            <div class="tabs">
                                <div
                                    class="tab dropdown"
                                    class:active=move || current_tab.get() == "playlists"
                                    on:click=move |_| current_tab.set("playlists".to_string())
                                >
                                    <span class="text">{filter_label}</span>
                                    <span class="icon" on:click=move |ev: web_sys::MouseEvent| {
                                        ev.stop_propagation();
                                        filter_menu.set(Some((ev.client_x(), ev.client_y())));
                                    }>
                                        <Icon name="dropdown" />
                                    </span>
                                </div>
                                <div
                                    class="tab"
                                    class:active=move || current_tab.get() == "albums"
                                    on:click=move |_| {
                                        if !ctx_albums.is_logged_in() {
                                            ctx_albums.toast("此操作需要登录 TIDAL 帐号");
                                            return;
                                        }
                                        current_tab.set("albums".to_string());
                                    }
                                >"专辑"</div>
                                <div
                                    class="tab"
                                    class:active=move || current_tab.get() == "artists"
                                    on:click=move |_| {
                                        if !ctx_artists.is_logged_in() {
                                            ctx_artists.toast("此操作需要登录 TIDAL 帐号");
                                            return;
                                        }
                                        current_tab.set("artists".to_string());
                                    }
                                >"艺人"</div>
                                <div
                                    class="tab"
                                    class:active=move || current_tab.get() == "mvs"
                                    on:click=move |_| {
                                        if !ctx_mvs.is_logged_in() {
                                            ctx_mvs.toast("此操作需要登录 TIDAL 帐号");
                                            return;
                                        }
                                        current_tab.set("mvs".to_string());
                                    }
                                >"MV"</div>
                            </div>
                            <Show when=move || current_tab.get() == "playlists">
                                <button class="tab-button" on:click={
                                    let ctx = ctx_new_btn.clone();
                                    move |_| {
                                        if !ctx.is_logged_in() {
                                            ctx.toast("此操作需要登录 TIDAL 帐号");
                                            return;
                                        }
                                        ctx.modals.update(|m| {
                                            m.after_create_add_track_id = 0;
                                            m.new_playlist_show = true;
                                        });
                                    }
                                }>
                                    <Icon name="plus" />"新建歌单"
                                </button>
                            </Show>
                        </div>

                        <Show when=move || current_tab.get() == "playlists">
                            <div>
                                {move || {
                                    if playlists.with(Vec::is_empty) {
                                        return view! { <div></div> }.into_any();
                                    }
                                    let items: Vec<RowItem> = filtered_playlists
                                        .get()
                                        .iter()
                                        .map(|p| RowItem::playlist(p, "creator"))
                                        .collect();
                                    view! { <CoverRow items=items kind="playlist".to_string() /> }.into_any()
                                }}
                            </div>
                        </Show>

                        <Show when=move || current_tab.get() == "albums">
                            <div>
                                {move || {
                                    let items: Vec<RowItem> = albums
                                        .get()
                                        .iter()
                                        .map(|a| RowItem::album(a, "artist"))
                                        .collect();
                                    view! { <CoverRow items=items kind="album".to_string() /> }
                                }}
                            </div>
                        </Show>

                        <Show when=move || current_tab.get() == "artists">
                            <div>
                                {move || {
                                    let items: Vec<RowItem> =
                                        artists.get().iter().map(RowItem::artist).collect();
                                    view! { <CoverRow items=items kind="artist".to_string() /> }
                                }}
                            </div>
                        </Show>

                        <Show when=move || current_tab.get() == "mvs">
                            <div>
                                {move || view! { <MvRow mvs=mvs.get() /> }}
                            </div>
                        </Show>
                    </div>

                    // Playlist filter dropdown
                    {move || filter_menu.get().map(|(x, y)| {
                        let left = x.min(1100).max(0);
                        let top = y.min(700).max(0);
                        view! {
                            <div class="menu-backdrop" on:mousedown=move |_| filter_menu.set(None)>
                                <div class="menu" style=format!("top:{top}px;left:{left}px;") on:mousedown=|ev| ev.stop_propagation()>
                                    <div class="item" on:click=move |_| {
                                        ctx.settings.update(|s| s.playlist_filter = "all".into());
                                        filter_menu.set(None);
                                    }>"全部歌单"</div>
                                    <hr />
                                    <div class="item" on:click=move |_| {
                                        ctx.settings.update(|s| s.playlist_filter = "mine".into());
                                        filter_menu.set(None);
                                    }>"创建的歌单"</div>
                                    <div class="item" on:click=move |_| {
                                        ctx.settings.update(|s| s.playlist_filter = "liked".into());
                                        filter_menu.set(None);
                                    }>"收藏的歌单"</div>
                                </div>
                            </div>
                        }
                    })}

                    // Liked songs play mode menu
                    {move || {
                        let coords = play_menu.get();
                        let c_liked = ctx.clone();
                        let c_intel = ctx.clone();
                        coords.map(|(x, y)| {
                            let left = x.min(1100).max(0);
                            let top = y.min(700).max(0);
                            view! {
                                <div class="menu-backdrop" on:mousedown=move |_| play_menu.set(None)>
                                    <div class="menu" style=format!("top:{top}px;left:{left}px;") on:mousedown=|ev| ev.stop_propagation()>
                                        <div class="item" on:click=move |_| {
                                            play_menu.set(None);
                                            player::play_playlist(&c_liked, LIKED_PLAYLIST_ID, None, true);
                                        }>"我喜欢的音乐"</div>
                                        <hr />
                                        <div class="item" on:click=move |_| {
                                            play_menu.set(None);
                                            player::play_intelligence_list(&c_intel, LIKED_PLAYLIST_ID);
                                        }>"心动模式"</div>
                                    </div>
                                </div>
                            }
                        })
                    }}
                }.into_any()
            }}
        </div>
    }
}
