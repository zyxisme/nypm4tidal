mod catalog;

use self::catalog::{Group, Song, SortKey, ViewMode};
use crate::cache;
use crate::components::{Icon, PageLoading};
use crate::downloads;
use crate::player;
use crate::store::{AppCtx, MenuState, MenuTarget, TrackContext};
use leptos::prelude::Track as _;
use leptos::prelude::*;
use leptos::task::spawn_local;
use leptos_router::components::A;
use leptos_router::hooks::{use_navigate, use_query_map};
use shared::Track;
use std::collections::HashSet;
use std::rc::Rc;
use std::sync::Arc;

fn source() -> crate::store::PlaylistSource {
    crate::store::PlaylistSource {
        kind: "downloads".to_string(),
        id: "downloads".to_string(),
        path: "/downloads".to_string(),
    }
}

// ---------- in-flight / failed tasks ----------

/// One download task row: progress bar while running, error + actions once
/// it failed. Reads from the shared `download_tasks` signal so the same
/// entry is shown here and on the settings page.
#[component]
fn TaskRow(ctx: AppCtx, task: downloads::DownloadTask) -> impl IntoView {
    let song_id = task.song_id;
    let failed = task.error.is_some();
    let progress = task.progress as f64;
    let name = task.name.clone();
    let progress_text = task.progress_text();
    let error = task.error.clone().unwrap_or_default();
    let running = !failed;
    view! {
        <div class="download-task-row" class:failed=failed>
            <div class="status-icon">
                <Show when=move || running fallback=|| view! { <Icon name="x" text="失败" /> }>
                    <span class="spinner"></span>
                </Show>
            </div>
            <div class="info">
                <div class="name">{name}</div>
                <div class="artist">
                    <Show when=move || failed fallback=move || view! { {progress_text.clone()} }>
                        <span class="error-text">{error.clone()}</span>
                    </Show>
                </div>
                <Show when=move || running>
                    <div class="bar"><div class="fill" style=format!("width:{progress:.0}%")></div></div>
                </Show>
            </div>
            <div class="actions">
                <Show when=move || failed>
                    <button title="重试" on:click=move |_| downloads::retry_download(&ctx, song_id)>
                        <Icon name="refresh" />
                    </button>
                </Show>
                <button title=move || if failed { "移除" } else { "取消下载" } on:click=move |_| downloads::cancel_download(&ctx, song_id)>
                    <Icon name="x" text=if failed { "移除" } else { "取消" } />
                </button>
            </div>
        </div>
    }
}

/// Section listing every unfinished download above the finished list.
#[component]
fn TasksSection(ctx: AppCtx) -> impl IntoView {
    view! {
        <Show when=move || !ctx.download_tasks.with(Vec::is_empty) || ctx.download_queue.with(|q| !q.is_empty())>
            <div class="downloads-tasks">
                <h2 class="section-title">"正在下载"{move || downloads::queue_label(&ctx)}</h2>
                {move || {
                    ctx.download_tasks
                        .get()
                        .into_iter()
                        .map(|task| view! { <TaskRow ctx task /> }.into_any())
                        .collect_view()
                }}
            </div>
        </Show>
    }
}

// ---------- downloaded albums and artists ----------

#[derive(Clone, Copy)]
struct Selection {
    active: RwSignal<bool>,
    ids: RwSignal<HashSet<i64>>,
}

impl Selection {
    fn toggle(self, ids: &[i64]) {
        self.ids.update(|selected| {
            if ids.iter().all(|id| selected.contains(id)) {
                for id in ids {
                    selected.remove(id);
                }
            } else {
                selected.extend(ids);
            }
        });
    }
}

fn play_songs(ctx: &AppCtx, songs: &[Song]) {
    player::play_tracks(
        ctx,
        songs.iter().map(|s| s.track.clone()).collect(),
        0,
        source(),
    );
}

#[component]
fn GroupArtwork(group: Group, artist: bool) -> impl IntoView {
    let text_only = expect_context::<AppCtx>().text_only;
    let id = group.key.parse().unwrap_or(0);
    let mut image = group.image;
    let (src, on_error) = if artist {
        if image.is_empty() {
            image = shared::DEFAULT_AVATAR.to_string();
        }
        (
            downloads::local_artist_image_source(id, image),
            crate::util::avatar_error as fn(_),
        )
    } else {
        if image.is_empty() {
            image = shared::DEFAULT_COVER.to_string();
        }
        (
            downloads::local_cover_source(id, image),
            crate::util::cover_error as fn(_),
        )
    };
    view! {
        <span class="cover" class:artist=artist>
            <span class="cover-container">
                <span class="cover-shade"></span>
                <img src=move || (!text_only.get()).then(|| src.get()) on:error=on_error on:load=crate::util::sync_cover_shadow loading="lazy" alt="" />
                <span class="shadow"></span>
            </span>
        </span>
    }
}

#[component]
fn GroupCard(ctx: AppCtx, group: Group, mode: ViewMode, selection: Selection) -> impl IntoView {
    let artist = mode == ViewMode::Artists;
    let navigate = use_navigate();
    let path = mode.group_path(&group.key);
    let ids: Vec<_> = group.songs.iter().map(|s| s.id).collect();
    let count = ids.len();
    let picked = Memo::new({
        let ids = ids.clone();
        move |_| {
            selection
                .ids
                .with(|set| ids.iter().filter(|id| set.contains(id)).count())
        }
    });
    let open = move |_| {
        if selection.active.get_untracked() {
            selection.toggle(&ids);
        } else {
            navigate(&path, Default::default());
        }
    };
    let summary = group.summary();
    let play_label = format!("播放{}", group.name);
    let title = group.name.clone();
    let name = group.name.clone();
    let byline = group.artist.clone();
    let songs = group.songs.clone();
    view! {
        <div class="item" class:artist=artist class:selected=move || picked.get() == count>
            <button class="open-group" on:click=open title=title
                aria-pressed=move || selection.active.get().then(|| if picked.get() == count { "true" } else if picked.get() == 0 { "false" } else { "mixed" })>
                <GroupArtwork group artist />
                <span class="text">
                    <span class="title">{name}</span>
                    {(!byline.is_empty()).then(|| view! { <span class="info">{byline}</span> })}
                    <span class="info">{summary}</span>
                </span>
            </button>
            <Show when=move || selection.active.get()>
                <input type="checkbox" tabindex="-1" aria-hidden="true"
                    prop:checked=move || picked.get() == count
                    prop:indeterminate=move || (1..count).contains(&picked.get()) />
            </Show>
            <button class="group-play" title=play_label.clone() aria-label=play_label
                hidden=move || selection.active.get()
                on:click=move |_| play_songs(&ctx, &songs)>
                <Icon name="play" />
            </button>
        </div>
    }
}

// ---------- page ----------

#[component]
pub fn DownloadsPage() -> impl IntoView {
    let ctx = use_context::<AppCtx>().expect("AppCtx");
    let items = RwSignal::new(Vec::<Song>::new());
    let loaded = RwSignal::new(false);
    let read_error = RwSignal::new(None::<String>);
    let params = use_query_map();
    let mode = Memo::new(move |_| match params.get().get("view").as_deref() {
        Some("songs") => ViewMode::Songs,
        Some("artists") => ViewMode::Artists,
        _ => ViewMode::Albums,
    });
    let group_key = Memo::new(move |_| params.get().get("group"));
    // Changing views must not erase a saved sort key that only applies to songs.
    let sort = Memo::new(move |_| {
        let keys = mode.get().sort_keys();
        ctx.settings.with(|s| {
            if keys.contains(&s.download_sort) {
                (s.download_sort, s.download_ascending)
            } else {
                (SortKey::Date, false)
            }
        })
    });
    let query = RwSignal::new(String::new());
    let search_focus = RwSignal::new(false);
    let selecting = RwSignal::new(false);
    let selected = RwSignal::new(HashSet::<i64>::new());
    let selection = Selection {
        active: selecting,
        ids: selected,
    };

    Effect::new(move |_| {
        mode.track();
        group_key.get();
        selecting.set(false);
        selected.write().clear();
        if let Some(main) = document().get_element_by_id("main") {
            main.set_scroll_top(0);
        }
    });

    // Only read metadata, never scan the audio files to build the grid.
    Effect::new(move |_| {
        ctx.downloaded_ids.track();
        spawn_local(async move {
            let result = cache::list_downloads().await;
            if loaded.is_disposed() {
                return;
            }
            match result {
                Ok(list) => {
                    let ids: HashSet<_> = list.iter().map(|m| m.id).collect();
                    selected.update(|set| set.retain(|id| ids.contains(id)));
                    items.set(list.into_iter().map(Arc::new).collect());
                    read_error.set(None);
                }
                Err(e) => read_error.set(Some(format!("无法读取本机下载：{e}"))),
            }
            loaded.set(true);
        });
    });

    let groups = Memo::new(move |_| items.with(|list| catalog::groups_for(list, mode.get())));
    let detail = Memo::new(move |_| {
        let key = group_key.get()?;
        groups.with(|list| list.iter().find(|g| g.key == key).cloned())
    });
    // A deleted album or artist should not reopen when new songs arrive.
    let navigate = use_navigate();
    Effect::new(move |_| {
        if loaded.get()
            && read_error.with(Option::is_none)
            && group_key.with(Option::is_some)
            && detail.with(Option::is_none)
        {
            navigate(
                mode.get().path(),
                leptos_router::NavigateOptions {
                    replace: true,
                    ..Default::default()
                },
            );
        }
    });
    let cards = Memo::new(move |_| {
        groups.with(|list| {
            let (key, ascending) = sort.get();
            catalog::filter_groups(list, mode.get(), &query.get(), key, ascending)
        })
    });
    // A card always acts on its full set of downloads, even when a song
    // title matched the search. The song view filters individual tracks.
    let visible = Memo::new(move |_| {
        if let Some(group) = detail.get() {
            group.songs
        } else if mode.get() == ViewMode::Songs {
            items.with(|list| {
                let (key, ascending) = sort.get();
                catalog::filter_songs(list, &query.get(), key, ascending)
            })
        } else {
            cards.with(|list| catalog::unique_songs(list))
        }
    });
    let summary = move || {
        if let Some(group) = detail.get() {
            return group.summary();
        }
        let count = match mode.get() {
            ViewMode::Albums => format!("{} 张专辑 · ", cards.with(Vec::len)),
            ViewMode::Artists => format!("{} 位艺人 · ", cards.with(Vec::len)),
            ViewMode::Songs => String::new(),
        };
        let bytes = visible.with(|songs| songs.iter().map(|s| s.size).sum());
        format!(
            "{count}{} 首 · {}",
            visible.with(Vec::len),
            cache::human_bytes(bytes)
        )
    };
    let change_sort = move |ev| {
        let value = event_target_value(&ev);
        if let Some(&key) = mode
            .get_untracked()
            .sort_keys()
            .iter()
            .find(|&&k| catalog::sort_label(k) == value)
        {
            ctx.settings.update(|s| {
                s.download_sort = key;
                s.download_ascending = !matches!(key, SortKey::Date | SortKey::Size);
            });
        }
    };
    let toggle_selecting = move |_| {
        selecting.update(|s| *s = !*s);
        selected.write().clear();
    };
    let select_all_visible = move |_| {
        let ids: Vec<_> = visible.with_untracked(|l| l.iter().map(|m| m.id).collect());
        selection.toggle(&ids);
    };
    let remove_selected = move |_| {
        let ids: Vec<_> = selected.with_untracked(|s| s.iter().copied().collect());
        if ids.is_empty() {
            return;
        }
        let confirmed = web_sys::window()
            .and_then(|w| {
                w.confirm_with_message(&format!("确定要删除选中的 {} 首已下载歌曲吗？", ids.len()))
                    .ok()
            })
            .unwrap_or(false);
        if confirmed {
            downloads::remove_downloads(&ctx, ids);
            selected.write().clear();
        }
    };
    let add_selected_to_queue = move |_| {
        // Push the ids directly: `add_to_play_next` toasts once per song.
        let ids: Vec<i64> = visible.with(|l| {
            l.iter()
                .filter(|m| selected.with(|s| s.contains(&m.id)))
                .map(|m| m.id)
                .collect()
        });
        if ids.is_empty() {
            return;
        }
        ctx.player
            .update(|p| p.play_next_list.extend(ids.iter().copied()));
        ctx.toast(format!("已添加 {} 首到队列", ids.len()));
        selected.write().clear();
    };
    let selected_count = Memo::new(move |_| selected.with(HashSet::len));
    let all_visible_selected = Memo::new(move |_| {
        selected_count.get() != 0 && selected_count.get() == visible.with(Vec::len)
    });
    let play_all = move |_| visible.with_untracked(|songs| play_songs(&ctx, songs));
    let remove_album = move |_| {
        if let Some(group) = detail.get_untracked() {
            let message = format!(
                "确定要删除《{}》中已下载的 {} 首歌曲吗？",
                group.name,
                group.songs.len()
            );
            if window().confirm_with_message(&message).unwrap_or(false) {
                downloads::remove_downloads(&ctx, group.songs.iter().map(|s| s.id).collect());
            }
        }
    };
    let search_input = move |ev| {
        selected.write().clear();
        query.set(event_target_value(&ev));
    };

    view! {
        <div class="downloads-page">
            {move || if let Some(group) = detail.get() {
                let artist = mode.get() == ViewMode::Artists;
                view! {
                    <A href=mode.get().path() attr:class="back-to-downloads">
                        <Icon name="arrow-left" />{format!("返回{}", mode.get().label())}
                    </A>
                    <div class="download-heading">
                        <GroupArtwork group=group.clone() artist />
                        <div>
                            <h1>{group.name}</h1>
                            {(!group.artist.is_empty()).then(|| view! { <div class="byline">{group.artist}</div> })}
                        </div>
                    </div>
                }.into_any()
            } else {
                view! { <h1>"已下载"</h1> }.into_any()
            }}
            <div class="downloads-toolbar">
                <span class="summary" title="音频文件大小，不含封面和歌词">
                    {summary}
                </span>
                <span class="buttons">
                    <button
                        class="button-two-tone blue"
                        disabled=move || visible.with(Vec::is_empty)
                        on:click=play_all
                    >
                        <Icon name="play" text="" />"播放全部"
                    </button>
                    <button class="button-two-tone grey" on:click=toggle_selecting
                        disabled=move || !selecting.get() && visible.with(Vec::is_empty)>
                        {move || if selecting.get() { "完成" } else { "多选" }}
                    </button>
                    <Show when=move || mode.get() == ViewMode::Albums && detail.with(Option::is_some) && !selecting.get()>
                        <button class="button-two-tone grey remove-album" on:click=remove_album>
                            "删除专辑下载"
                        </button>
                    </Show>
                </span>
            </div>

            {(!window().is_secure_context()).then(|| view! {
                <p role="status">"当前地址不支持断网重开。请保持本页打开；离线启动需使用 HTTPS 或本机 localhost。不同地址的下载不互通。"</p>
            })}
            {move || read_error.get().map(|message| view! { <p role="alert">{message}</p> })}
            <TasksSection ctx />

            <Show when=move || selecting.get()>
                <div class="downloads-batch">
                    <label class="select-all">
                        <input type="checkbox" prop:checked=all_visible_selected on:change=select_all_visible />
                        <span>"全选"</span>
                    </label>
                    <span class="count">{move || format!("已选 {} 首", selected_count.get())}</span>
                    <span class="buttons">
                        <button
                            class="button-two-tone grey"
                            disabled=move || selected_count.get() == 0
                            on:click=add_selected_to_queue
                        >"添加到队列"</button>
                        <button
                            class="button-two-tone grey"
                            disabled=move || selected_count.get() == 0
                            on:click=remove_selected
                        >"删除"</button>
                    </span>
                </div>
            </Show>

            <Show when=move || detail.with(Option::is_none)>
                <div class="tabs-row">
                    <div class="tabs" role="group" aria-label="查看已下载">
                        {ViewMode::ALL.into_iter().map(|tab| {
                            let navigate = use_navigate();
                            let active = move || mode.get() == tab;
                            view! {
                                <button class="tab" class:active=active aria-pressed=active
                                    on:click=move |_| navigate(tab.path(), Default::default())>
                                    {tab.label()}
                                </button>
                            }
                        }).collect_view()}
                    </div>
                    <div class="download-sort">
                        <select aria-label="排序方式" on:change=change_sort>
                            {move || mode.get().sort_keys().iter().copied().map(|key| {
                                view! {
                                    <option value=catalog::sort_label(key) prop:selected=move || sort.get().0 == key>
                                        {catalog::sort_label(key)}
                                    </option>
                                }
                            }).collect_view()}
                        </select>
                        <button title=move || if sort.get().1 { "切换为降序" } else { "切换为升序" }
                            on:click=move |_| {
                                let (key, ascending) = sort.get_untracked();
                                ctx.settings.update(|s| {
                                    s.download_sort = key;
                                    s.download_ascending = !ascending;
                                });
                            }>
                            {move || if sort.get().1 { "↑" } else { "↓" }}
                        </button>
                    </div>
                    <div class="search-box">
                        <div class="container" class:active=move || search_focus.get()>
                            <Icon name="search" />
                            <div class="input">
                                <input type="search" aria-label="搜索已下载"
                                    placeholder="搜索专辑、单曲或艺人"
                                    prop:value=query
                                    on:input=search_input
                                    on:focus=move |_| search_focus.set(true)
                                    on:blur=move |_| search_focus.set(false)
                                />
                            </div>
                        </div>
                    </div>
                </div>
            </Show>

            <Show when=move || !loaded.get()>
                <PageLoading />
            </Show>

            <Show when=move || loaded.get() && read_error.with(Option::is_none) && visible.with(Vec::is_empty) && query.with(|q| q.trim().is_empty())>
                <div class="empty-view">
                    "还没有下载的歌曲。在任意歌曲上右键选择“下载”，即可离线播放。"
                </div>
            </Show>
            <Show when=move || loaded.get() && read_error.with(Option::is_none) && visible.with(Vec::is_empty) && !query.with(|q| q.trim().is_empty())>
                <div class="empty-view">"没有找到匹配的下载"</div>
            </Show>

            {move || {
                let mode = mode.get();
                if mode != ViewMode::Songs && detail.with(Option::is_none) {
                    view! {
                        <div class="cover-row download-grid">
                            {cards.get().into_iter().map(|group| view! {
                                <GroupCard ctx group mode selection />
                            }).collect_view()}
                        </div>
                    }.into_any()
                } else {
                    let songs = visible.get();
                    let queue: Rc<Vec<Track>> = Rc::new(songs.iter().map(|m| m.track.clone()).collect());
                    let multi_disc = songs.iter().any(|s| s.track.disc() > 1);
                    view! {
                        <div class="track-list">
                            <div class="downloads-list" class:selecting=move || selecting.get()>
                                {songs.into_iter().enumerate().map(|(index, meta)| {
                                    let number = (mode == ViewMode::Albums).then(|| {
                                        let n = meta.track.track_number.unwrap_or(0);
                                        if n <= 0 { "–".to_string() }
                                        else if multi_disc { format!("{}-{n:02}", meta.track.disc()) }
                                        else { n.to_string() }
                                    });
                                    view! { <TrackRow ctx meta index queue=queue.clone() selection number /> }
                                }).collect_view()}
                            </div>
                        </div>
                    }.into_any()
                }
            }}
        </div>
    }
}

/// One downloaded song, styled like the upstream playlist track row
/// (`TrackListItem.vue`). Keeps the regular track context menu, like button
/// and multi-select checkbox; extra download details sit inline with the
/// artist line so the row columns stay identical to the original design.
#[component]
fn TrackRow(
    ctx: AppCtx,
    meta: Song,
    index: usize,
    queue: Rc<Vec<Track>>,
    selection: Selection,
    number: Option<String>,
) -> impl IntoView {
    let Selection {
        active: selecting,
        ids: selected,
    } = selection;
    let id = meta.id;
    let track = meta.track.clone();
    let name = if track.name.is_empty() {
        meta.name.clone()
    } else {
        track.name.clone()
    };
    let artists = track
        .artist_refs()
        .iter()
        .enumerate()
        .map(|(i, artist)| {
            let key = catalog::group_key(artist.id, &artist.name);
            let name = artist.name.clone();
            view! {
                {(i != 0).then_some(" / ")}
                <A href=ViewMode::Artists.group_path(&key)>{name}</A>
            }
        })
        .collect_view();
    let album = meta.album.clone();
    let duration = meta.duration_human();
    let quality = meta.quality_detail();
    let format = meta.format.to_uppercase();
    let size = meta.size_human();
    let downloaded_at = meta.downloaded_at_human();
    let meta_title = format!("{quality} · {format} · {size} · {downloaded_at}");
    let meta_inline = format!(" · {quality} · {size} · {downloaded_at}");

    let is_playing = Memo::new(move |_| {
        ctx.player
            .with(|p| p.current.as_ref().is_some_and(|t| t.id == id))
    });
    let is_selected = Memo::new(move |_| selected.with(|s| s.contains(&id)));
    let likes = ctx.liked;
    let is_liked = Memo::new(move |_| likes.with(|l| l.song_ids.contains(&id)));
    let hover = RwSignal::new(false);

    let play = Rc::new({
        let ctx = ctx.clone();
        move || {
            player::play_tracks(&ctx, (*queue).clone(), index, source());
        }
    });
    let open_menu = Rc::new({
        let ctx = ctx.clone();
        let track = track.clone();
        move |ev: web_sys::MouseEvent| {
            ev.prevent_default();
            ev.stop_propagation();
            ctx.menu.set(Some(MenuState {
                x: ev.client_x(),
                y: ev.client_y(),
                target: MenuTarget::Track {
                    track: track.clone(),
                    context: TrackContext {
                        source_type: "downloads".to_string(),
                        ..Default::default()
                    },
                },
            }));
        }
    });
    let album_path = ViewMode::Albums.group_path(&catalog::album_key(&meta));
    let album_detail = number.is_some();
    let ctx_like = ctx;
    let like_click = {
        let ctx_like = ctx_like;
        move |ev: web_sys::MouseEvent| {
            ev.stop_propagation();
            player::toggle_like(&ctx_like, id);
        }
    };
    let remove_name = name.clone();
    let remove_click = move |ev: web_sys::MouseEvent| {
        ev.stop_propagation();
        if downloads::confirm_remove_download(&remove_name) {
            downloads::remove_download(&ctx_like, id);
        }
    };

    view! {
        <div
            class="track playlist downloads"
            class:playing=is_playing
            class:focus=move || hover.get()
            class:selected=is_selected
            on:mouseenter=move |_| hover.set(true)
            on:mouseleave=move |_| hover.set(false)
            on:dblclick={
                let play = Rc::clone(&play);
                move |_| {
                    if !selecting.get_untracked() {
                        play();
                    }
                }
            }
            on:contextmenu={
                let open_menu = Rc::clone(&open_menu);
                move |ev| open_menu(ev)
            }
        >
            <div class="select-box">
                <input
                    type="checkbox"
                    prop:checked=is_selected
                    on:click=move |ev| ev.stop_propagation()
                    on:change=move |_| selection.toggle(&[id])
                />
            </div>
            {if let Some(number) = number {
                view! { <span class="track-number">{number}</span> }.into_any()
            } else {
                let cover = downloads::local_cover_source(meta.album_id, track.cover_or_default(224));
                view! {
                    <A href=album_path.clone()>
                        <img src=move || (!ctx.text_only.get()).then(|| cover.get()) on:error=crate::util::cover_error loading="lazy"
                            class:hover=move || hover.get() alt="" />
                    </A>
                }.into_any()
            }}
            <div class="title-and-artist">
                <div class="container">
                    <div class="title">{name}</div>
                    <div class="artist" title=meta_title.clone()>
                        {artists}
                        <span class="download-meta">{meta_inline.clone()}</span>
                    </div>
                </div>
                <div></div>
            </div>
            {(!album_detail).then(|| view! {
                <div class="album">
                    <A href=album_path>{album}</A>
                </div>
            })}
            <div class="actions">
                <button
                    title=move || if is_liked.get() { "取消喜欢" } else { "喜欢" }
                    on:click=like_click
                >
                    <Show when=move || (ctx.text_only.get() || hover.get()) && !is_liked.get()>
                        <Icon name="heart" />
                    </Show>
                    <Show when=move || is_liked.get()>
                        <Icon name="heart-solid" />
                    </Show>
                </button>
                <button title="删除下载" class="remove" on:click=remove_click>
                    <Icon name="x" text="删除" />
                </button>
            </div>
            <div class="time">{duration}</div>
        </div>
    }
}
