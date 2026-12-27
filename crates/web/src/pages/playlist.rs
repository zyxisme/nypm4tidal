use crate::api;
use crate::components::{Cover, ErrorView, Icon, PageLoading, TrackList};
use crate::player;
use crate::store::{AppCtx, LIKED_PLAYLIST_ID, MenuState, MenuTarget};
use crate::util;
use gloo_timers::future::TimeoutFuture;
use leptos::prelude::*;
use leptos::task::spawn_local;
use leptos_router::components::A;
use leptos_router::hooks::{use_params_map, use_query_map};
use shared::{Playlist, Track};

/// The detail of a playlist, or of the user's liked tracks.
async fn fetch_detail(ctx: &AppCtx, liked: bool, id: &str) -> Result<Playlist, String> {
    if !liked {
        return api::fetch_playlist(id).await;
    }
    if !ctx.is_logged_in() {
        return Err("登录后查看我喜欢的音乐".to_string());
    }
    let page = api::fetch_liked("track", 0, 100).await?;
    Ok(Playlist {
        id: LIKED_PLAYLIST_ID.to_string(),
        name: "我喜欢的音乐".to_string(),
        tracks: api::tracks(&page.items),
        total: page.total,
        loaded_items: page.source_len() as i64,
        number_of_tracks: page.total,
        ..Playlist::default()
    })
}

/// Items of the list beyond the ones already loaded: the tracks among them,
/// how many list positions they took, and whether more follow.
async fn load_tracks(
    liked: bool,
    id: &str,
    offset: u32,
    limit: u32,
) -> Result<(Vec<Track>, usize, bool), String> {
    let page = if liked {
        api::fetch_liked("track", offset, limit).await?
    } else {
        api::fetch_playlist_items(id, offset, limit).await?
    };
    if page.offset != i64::from(offset) {
        return Err("歌单分页位置异常，请刷新后重试".to_string());
    }
    Ok((api::tracks(&page.items), page.source_len(), page.has_more()))
}

async fn load_more_chunks(
    ctx: AppCtx,
    playlist_state: RwSignal<Option<Playlist>>,
    tracks: RwSignal<Vec<Track>>,
    loaded_count: RwSignal<usize>,
    has_more: RwSignal<bool>,
    loading_more: RwSignal<bool>,
    max_add: usize,
) {
    if loading_more.try_get_untracked() != Some(false) || !has_more.get_untracked() {
        return;
    }
    let revision = ctx.reload_bump.get_untracked();
    loading_more.set(true);
    let mut added = 0usize;
    while added < max_add {
        let Some(pl) = playlist_state.get_untracked() else {
            break;
        };
        let liked = pl.id == LIKED_PLAYLIST_ID;
        let start = loaded_count.get_untracked();
        let take = 100usize.min(max_add - added);
        let result = load_tracks(liked, &pl.id, start as u32, take as u32).await;
        if ctx.reload_bump.get_untracked() != revision
            || !playlist_state
                .try_with_untracked(|p| p.as_ref().is_some_and(|p| p.id == pl.id))
                .unwrap_or(false)
        {
            return;
        }
        match result {
            Ok((new_tracks, used, more)) => {
                tracks.update(|all| all.extend(new_tracks));
                loaded_count.set(start + used);
                added += take;
                has_more.set(more && used > 0);
                if !more || used == 0 {
                    break;
                }
            }
            Err(e) => {
                ctx.toast(format!("加载更多失败：{e}"));
                break;
            }
        }
    }
    loading_more.set(false);
}

#[component]
pub fn PlaylistPage() -> impl IntoView {
    view! { <PlaylistDetail liked=false /> }
}

#[component]
pub fn LikedSongsPage() -> impl IntoView {
    view! { <PlaylistDetail liked=true /> }
}

#[component]
fn PlaylistDetail(liked: bool) -> impl IntoView {
    let ctx = use_context::<AppCtx>().expect("AppCtx");
    let params = use_params_map();
    let query = use_query_map();
    let bump = ctx.reload_bump;

    let playlist_id = Memo::new(move |_| {
        if liked {
            LIKED_PLAYLIST_ID.to_string()
        } else {
            params.get().get("id").unwrap_or_default()
        }
    });

    let saved = Memo::new(move |_| {
        let id = playlist_id.get();
        ctx.liked.with(|state| state.ids.playlists.contains(&id))
    });

    let detail = LocalResource::new(move || {
        let id = playlist_id.get();
        let _bump = bump.get();
        let ctx = ctx.clone();
        async move {
            if id.is_empty() {
                return Err("无效的歌单 ID".to_string());
            }
            fetch_detail(&ctx, liked, &id).await
        }
    });

    let playlist_state = RwSignal::new(None::<Playlist>);
    let tracks = RwSignal::new(Vec::<Track>::new());
    let loaded_count = RwSignal::new(0usize);
    let has_more = RwSignal::new(false);
    let loading_more = RwSignal::new(false);
    let show_desc = RwSignal::new(false);
    let search_open = RwSignal::new(query.get_untracked().get("search").as_deref() == Some("1"));
    let search_input = RwSignal::new(String::new());
    let search_keyword = RwSignal::new(String::new());
    let search_seq = RwSignal::new(0u64);
    let input_focus = RwSignal::new(false);
    let search_input_ref = NodeRef::<leptos::html::Input>::new();
    Effect::new(move |_| {
        if search_open.get() {
            spawn_local(async move {
                TimeoutFuture::new(50).await;
                if let Some(input) = search_input_ref.get() {
                    let _ = input.focus();
                }
            });
        }
    });

    Effect::new(move |_| {
        let want = query.get().get("search").as_deref() == Some("1");
        if want {
            search_open.set(true);
        } else if search_open.get_untracked() {
            search_open.set(false);
            search_input.set(String::new());
            search_keyword.set(String::new());
            search_seq.update(|n| *n += 1);
        }
    });

    // Like upstream `searchInPlaylist`: opening search preloads up to 500 tracks.
    Effect::new(move |_| {
        if search_open.get() && playlist_state.get().is_some() && !loading_more.get_untracked() {
            let ctx_search = ctx.clone();
            spawn_local(async move {
                load_more_chunks(
                    ctx_search,
                    playlist_state,
                    tracks,
                    loaded_count,
                    has_more,
                    loading_more,
                    500,
                )
                .await;
            });
        }
    });

    // Lock background scrolling while the description modal is open.
    Effect::new(move |_| {
        crate::util::lock_main_scroll(show_desc.get());
    });
    on_cleanup(move || crate::util::lock_main_scroll(false));

    Effect::new(move |_| {
        let current_id = playlist_id.get();
        if let Some(Ok(pl)) = detail.get()
            && pl.id == current_id
        {
            loading_more.set(false);
            let loaded = pl.loaded_items.max(pl.tracks.len() as i64).max(0) as usize;
            loaded_count.set(loaded);
            has_more.set(pl.total > loaded as i64);
            tracks.set(pl.tracks.clone());
            playlist_state.set(Some(pl));
        } else {
            playlist_state.set(None);
            tracks.set(Vec::new());
            has_more.set(false);
            loading_more.set(false);
        }
    });

    let filtered_tracks = Memo::new(move |_| {
        let kw = search_keyword.get().trim().to_lowercase();
        let list = tracks.get();
        if kw.is_empty() {
            return list;
        }
        list.into_iter()
            .filter(|t| {
                t.name.to_lowercase().contains(&kw)
                    || t.album_name().to_lowercase().contains(&kw)
                    || t.artist_refs()
                        .iter()
                        .any(|a| a.name.to_lowercase().contains(&kw))
            })
            .collect()
    });

    let on_search_input = move |ev| {
        let value = event_target_value(&ev);
        search_input.set(value.clone());
        let seq = search_seq.get_untracked() + 1;
        search_seq.set(seq);
        spawn_local(async move {
            TimeoutFuture::new(500).await;
            if search_seq.try_get_untracked() == Some(seq) {
                search_keyword.set(value);
            }
        });
    };

    view! {
        <div class="page-playlist">
            {move || match detail.get() {
                None => view! { <PageLoading /> }.into_any(),
                Some(Err(e)) => {
                    if liked && !ctx.is_logged_in() {
                        view! {
                            <div class="empty-card">
                                <h2>"登录后查看我喜欢的音乐"</h2>
                                <p>"登录 TIDAL 帐号后同步你喜欢的音乐。"</p>
                                <A href="/login" attr:class="button-two-tone blue">"去登录"</A>
                            </div>
                        }.into_any()
                    } else {
                        view! { <ErrorView message=e /> }.into_any()
                    }
                }
                Some(Ok(_)) => {
                    let Some(pl) = playlist_state.get() else {
                        return view! { <PageLoading /> }.into_any();
                    };
                    let pid = pl.id.clone();
                    let is_liked_page = liked;
                    let user_id = ctx.user.get().map(|u| u.id).unwrap_or(0);
                    let is_own = !liked && pl.creator_id() != 0 && pl.creator_id() == user_id;
                    let subscribed = saved.get();
                    let show_subscribe = !liked && pl.creator_id() != user_id;
                    let pname = pl.name.clone();
                    let pname_attr = pl.name.clone();
                    let cover = pl.cover_or_default(1024);
                    let creator_name = pl.creator_name();
                    let count = pl.count();
                    let desc = pl.description.clone().unwrap_or_default();
                    let desc_attr = desc.clone();
                    let update_time = pl.update_time.or(pl.created_time).unwrap_or(0);
                    let is_private = pl.is_private();
                    let source_path = if liked {
                        "/library/liked-songs".to_string()
                    } else {
                        format!("/playlist/{pid}")
                    };

                    let ctx_menu = ctx.clone();
                    let pname_for_menu = pl.name.clone();
                    let pid_for_menu = pid.clone();
                    let open_menu = move |ev: web_sys::MouseEvent| {
                        ev.prevent_default();
                        ctx_menu.menu.set(Some(MenuState {
                            x: ev.client_x(),
                            y: ev.client_y(),
                            target: MenuTarget::Playlist {
                                id: pid_for_menu.clone(),
                                name: pname_for_menu.clone(),
                                subscribed,
                                is_own,
                            },
                        }));
                    };
                    let open_menu_btn = open_menu.clone();
                    let play_ctx = ctx.clone();
                    let pid_for_play = pid.clone();
                    let play_playlist = move |_| {
                        player::play_playlist(&play_ctx, &pid_for_play, None, is_liked_page);
                    };
                    let dl_ctx = ctx.clone();
                    let pid_for_download = pid.clone();
                    let download_all = move |_| {
                        crate::downloads::download_playlist(&dl_ctx, &pid_for_download);
                    };
                    let sub_ctx = ctx.clone();
                    let pid_for_sub = pid.clone();
                    let toggle_sub = move |_| {
                        if !sub_ctx.is_logged_in() {
                            sub_ctx.toast("此操作需要登录 TIDAL 帐号");
                            return;
                        }
                        let ctx2 = sub_ctx.clone();
                        let pid = pid_for_sub.clone();
                        let epoch = ctx2.session_epoch.get_untracked();
                        spawn_local(async move {
                            let result = api::subscribe_playlist(&pid, !subscribed).await;
                            if !ctx2.session_active(epoch) { return; }
                            match result {
                                Ok(_) => {
                                    ctx2.update_membership(|ids| &mut ids.playlists, pid, !subscribed);
                                    ctx2.toast(if subscribed {
                                        "已从音乐库删除"
                                    } else {
                                        "已保存到音乐库"
                                    });
                                    ctx2.reload_bump.update(|n| *n += 1);
                                }
                                Err(e) => ctx2.toast(format!("操作失败：{e}")),
                            }
                        });
                    };

                    let header = if is_liked_page {
                        let (avatar, nickname) = match ctx.user.get() {
                            Some(user) => (user.avatar(512), user.nickname.clone()),
                            None => (String::new(), "我".to_string()),
                        };
                        view! {
                            <div class="user-info">
                                <h1>
                                    <img class="avatar" src=ctx.artwork(avatar) on:error=crate::util::avatar_error loading="lazy" alt="" />
                                    {format!("{nickname}喜欢的音乐")}
                                </h1>
                                <div class="search-box-likepage" on:click=move |_| search_open.set(true)>
                                    <div class="container" class:active=move || input_focus.get()>
                                        <Icon name="search" />
                                        <div class="input" style=move || if search_open.get() { "width:172px;" } else { "width:0px;" }>
                                            <Show when=move || search_open.get()>
                                                <input
                                                    node_ref=search_input_ref
                                                    type="search"
                                                    placeholder=move || if input_focus.get() { "" } else { "搜索歌单音乐" }
                                                    prop:value=search_input
                                                    on:input=on_search_input
                                                    on:focus=move |_| input_focus.set(true)
                                                    on:blur=move |_| input_focus.set(false)
                                                />
                                            </Show>
                                        </div>
                                    </div>
                                </div>
                            </div>
                        }.into_any()
                    } else {
                        view! {
                            <div class="playlist-info" on:contextmenu=open_menu.clone()>
                                <Cover
                                    id=pid.clone()
                                    kind="playlist".to_string()
                                    image_url=cover
                                    fixed_size=288
                                    play_button_size=18
                                    always_show_shadow=true
                                    click_cover_to_play=true
                                    cover_hover=false
                                />
                                <div class="info">
                                    <div class="title" title=pname_attr.clone()>
                                        {is_private.then(|| view! { <span class="lock-icon"><Icon name="lock" /></span> })}
                                        {pname.clone()}
                                    </div>
                                    <div class="artist">
                                        <span>"Playlist by "</span>
                                        <span style="font-weight:600;">{creator_name}</span>
                                    </div>
                                    <div class="date-and-count">
                                        {if update_time > 0 {
                                            format!(
                                                "最后更新于 {} · {} 首歌",
                                                util::format_date_ms(update_time),
                                                count
                                            )
                                        } else {
                                            format!("{} 首歌", count)
                                        }}
                                    </div>
                                    {(!desc.is_empty()).then(|| view! {
                                        <div
                                            class="description"
                                            on:click=move |_| show_desc.set(true)
                                        >{desc.clone()}</div>
                                    })}
                                    <div class="buttons">
                                        <button class="button-two-tone blue" on:click=play_playlist.clone()>
                                            <Icon name="play" text="" />"播放"
                                        </button>
                                        {if show_subscribe {
                                            view! {
                                                <button
                                                    class="button-two-tone grey"
                                                    style=if subscribed { "color: var(--color-primary); background: var(--color-secondary-bg); width:38px; padding:8px 0;" } else { "width:38px; padding:8px 0;" }
                                                    on:click=toggle_sub.clone()
                                                >
                                                    <Icon name=if subscribed { "heart-solid" } else { "heart" } text=if subscribed { "已收藏" } else { "收藏" } />
                                                </button>
                                            }.into_any()
                                        } else {
                                            view! { <span></span> }.into_any()
                                        }}
                                        <button
                                            class="button-two-tone grey"
                                            style="width:38px; padding:8px 0;"
                                            title="下载全部"
                                            on:click=download_all.clone()
                                        >
                                            <Icon name="download" />
                                        </button>
                                        <button
                                            class="button-two-tone grey"
                                            style="width:38px; padding:8px 0;"
                                            on:click=open_menu_btn.clone()
                                        >
                                            <Icon name="more" />
                                        </button>
                                    </div>
                                </div>
                                <Show when=move || search_open.get()>
                                    <div class="search-box">
                                        <div class="container" class:active=move || input_focus.get()>
                                            <Icon name="search" />
                                            <div class="input">
                                                <input
                                                    node_ref=search_input_ref
                                                    type="search"
                                                    placeholder=move || if input_focus.get() { "" } else { "搜索歌单音乐" }
                                                    prop:value=search_input
                                                    on:input=on_search_input
                                                    on:focus=move |_| input_focus.set(true)
                                                    on:blur=move |_| input_focus.set(false)
                                                />
                                            </div>
                                        </div>
                                    </div>
                                </Show>
                            </div>
                        }.into_any()
                    };

                    view! {
                        <div class="playlist">
                            {header}
                            {move || {
                                let list = filtered_tracks.get();
                                if list.is_empty() && !search_keyword.get().trim().is_empty() {
                                    view! { <div class="empty-view">"没有找到匹配的歌曲"</div> }.into_any()
                                } else {
                                    view! {
                                        <TrackList
                                            tracks=list
                                            kind="playlist".to_string()
                                            playlist_id=pid.clone()
                                            removable_playlist=is_own && !liked
                                            source_kind="playlist".to_string()
                                            source_id=pid.clone()
                                            source_path=source_path.clone()
                                            play_mode="playlist".to_string()
                                        />
                                    }.into_any()
                                }
                            }}
                            <div class="load-more">
                                <Show when=move || has_more.get() && search_keyword.get_trimmed_empty()>
                                    <button
                                        class="button-two-tone grey"
                                        disabled=move || loading_more.get()
                                        on:click=move |_| {
                                            let ctx_more = ctx.clone();
                                            spawn_local(async move {
                                                load_more_chunks(
                                                    ctx_more,
                                                    playlist_state,
                                                    tracks,
                                                    loaded_count,
                                                    has_more,
                                                    loading_more,
                                                    100,
                                                )
                                                .await;
                                            });
                                        }
                                    >
                                        {move || if loading_more.get() { "加载中..." } else { "加载更多" }}
                                    </button>
                                </Show>
                            </div>
                        </div>

                        <Show when=move || show_desc.get()>
                            <div class="shade" on:click=move |_| show_desc.set(false)>
                                <div class="modal" style="width:50vw;" on:click=|ev| ev.stop_propagation()>
                                    <div class="header">
                                        <div class="title">"歌单介绍"</div>
                                        <button class="close" on:click=move |_| show_desc.set(false)>
                                            <Icon name="x" />
                                        </button>
                                    </div>
                                    <div class="content">
                                        <p class="description-fulltext">{desc_attr.clone()}</p>
                                    </div>
                                </div>
                            </div>
                        </Show>
                    }.into_any()
                }
            }}
        </div>
    }
}

trait StrExt {
    fn get_trimmed_empty(&self) -> bool;
}

impl StrExt for RwSignal<String> {
    fn get_trimmed_empty(&self) -> bool {
        self.with(|s| s.trim().is_empty())
    }
}
