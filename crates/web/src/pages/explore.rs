use crate::api;
use crate::components::{CoverRow, Icon, RowItem};
use crate::store::AppCtx;
use leptos::prelude::*;
use leptos::task::spawn_local;
use leptos_router::hooks::{use_navigate, use_query_map};
use shared::Playlist;

/// Group name of the two fixed categories, as the category panel shows it.
const STATIC_GROUP: &str = "推荐";

/// The category in the URL is the path of its editorial page.
fn category_path(query_value: Option<String>) -> String {
    query_value
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "pages/home".to_string())
}

#[component]
pub fn ExplorePage() -> impl IntoView {
    let ctx = use_context::<AppCtx>().expect("AppCtx");
    let query = use_query_map();
    let navigate = use_navigate();
    let category = Memo::new(move |_| category_path(query.get().get("category")));
    let playlists = RwSignal::new(Vec::<Playlist>::new());
    let next = RwSignal::new(None::<api::CategoryCursor>);
    let loading_more = RwSignal::new(false);
    let show_cat_options = RwSignal::new(false);
    let request_seq = RwSignal::new(0u64);

    // Reload when the active category changes.
    Effect::new(move |_| {
        let cat = category.get();
        let ctx = ctx.clone();
        let seq = request_seq.get_untracked() + 1;
        request_seq.set(seq);
        playlists.set(Vec::new());
        next.set(None);
        loading_more.set(true);
        spawn_local(async move {
            let result = api::fetch_top_playlists(&cat, Default::default(), 50).await;
            // The page owner can be disposed while the request is in flight.
            // Reading a disposed signal panics in WASM, so treat that as a
            // stale response just like a newer request.
            if request_seq.try_get_untracked() != Some(seq) {
                return;
            }
            loading_more.set(false);
            match result {
                Ok((list, more)) => {
                    playlists.set(list);
                    next.set(more);
                }
                Err(e) => {
                    ctx.toast(format!("加载歌单失败：{e}"));
                }
            }
        });
    });

    let load_more = {
        move |_| {
            if loading_more.get_untracked() {
                return;
            }
            let cat = category.get_untracked();
            let Some(off) = next.get_untracked() else {
                return;
            };
            let seq = request_seq.get_untracked();
            let ctx = ctx.clone();
            loading_more.set(true);
            spawn_local(async move {
                let result = api::fetch_top_playlists(&cat, off, 50).await;
                if request_seq.try_get_untracked() != Some(seq) {
                    return;
                }
                loading_more.set(false);
                match result {
                    Ok((list, more)) => {
                        playlists.update(|all| {
                            let mut seen: std::collections::HashSet<_> =
                                all.iter().map(|p| p.id.clone()).collect();
                            all.extend(list.into_iter().filter(|p| seen.insert(p.id.clone())));
                        });
                        next.set(more);
                    }
                    Err(e) => ctx.toast(format!("加载更多失败：{e}")),
                }
            });
        }
    };

    view! {
        <div class="explore-page">
            <h1>"发现"</h1>
            <div class="buttons">
                {move || {
                    let current = category.get();
                    let showing_options = show_cat_options.get();
                    let nav = navigate.clone();
                    ctx.explore_categories
                        .get()
                        .into_iter()
                        .filter(|category| ctx.is_category_enabled(category))
                        .map(|category| {
                            let path = category.path.clone();
                            let name = category.name.clone();
                            let nav = nav.clone();
                            let active = path == current && !showing_options;
                            view! {
                                <div
                                    class="button"
                                    class:active=active
                                    on:click=move |_| {
                                        show_cat_options.set(false);
                                        nav(
                                            &format!("/explore?category={}", api::encode_component(&path)),
                                            Default::default(),
                                        );
                                    }
                                >{name}</div>
                            }
                        })
                        .collect_view()
                }}
                <div
                    class="button more"
                    class:active=move || show_cat_options.get()
                    on:click=move |_| show_cat_options.update(|v| *v = !*v)
                >
                    <Icon name="more" />
                </div>
            </div>

            <Show when=move || show_cat_options.get()>
                <div class="panel">
                    {move || {
                        // The categories come grouped; keep the groups in the
                        // order they were listed.
                        let categories = ctx.explore_categories.get();
                        let mut groups: Vec<String> = Vec::new();
                        for category in &categories {
                            if !groups.contains(&category.big_cat) {
                                groups.push(category.big_cat.clone());
                            }
                        }
                        groups
                            .into_iter()
                            .map(|big_cat| {
                                let title = if big_cat == "static" {
                                    STATIC_GROUP.to_string()
                                } else {
                                    big_cat.clone()
                                };
                                let items: Vec<_> = categories
                                    .iter()
                                    .filter(|category| category.big_cat == big_cat)
                                    .cloned()
                                    .collect();
                                view! {
                                    <div class="big-cat">
                                        <div class="name">{title}</div>
                                        <div class="cats">
                                            {items
                                                .into_iter()
                                                .map(|category| {
                                                    let name = category.name.clone();
                                                    let active = ctx.is_category_enabled(&category);
                                                    let ctx_toggle = ctx;
                                                    view! {
                                                        <div class="cat" class:active=active>
                                                            <span on:click=move |_| ctx_toggle.toggle_category(&category)>{name}</span>
                                                        </div>
                                                    }
                                                })
                                                .collect_view()}
                                        </div>
                                    </div>
                                }
                            })
                            .collect_view()
                    }}
                </div>
            </Show>

            <div class="playlists">
                {move || {
                    let items: Vec<RowItem> = playlists
                        .get()
                        .iter()
                        .map(|p| RowItem::playlist(p, "trackCount"))
                        .collect();
                    if items.is_empty() {
                        if loading_more.get() {
                            view! { <div class="empty-view">"加载中..."</div> }.into_any()
                        } else {
                            view! { <div class="empty-view">"暂无歌单"</div> }.into_any()
                        }
                    } else {
                        view! {
                            <CoverRow items=items kind="playlist".to_string() column_number=5 />
                        }.into_any()
                    }
                }}
            </div>

            <Show when=move || next.get().is_some()>
                <div class="load-more">
                    <button class="button-two-tone grey" disabled=move || loading_more.get() on:click=load_more.clone()>
                        {move || if loading_more.get() { "加载中..." } else { "加载更多" }}
                    </button>
                </div>
            </Show>
        </div>
    }
}
