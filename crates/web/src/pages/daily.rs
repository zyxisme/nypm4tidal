use crate::components::{ErrorView, Icon, PageLoading, TrackList};
use crate::player;
use crate::store::AppCtx;
use leptos::prelude::*;
use leptos_router::hooks::use_navigate;

#[component]
pub fn DailyPage() -> impl IntoView {
    let ctx = use_context::<AppCtx>().expect("AppCtx");
    let navigate = use_navigate();
    let logged = Memo::new(move |_| ctx.is_logged_in());

    Effect::new({
        let ctx = ctx.clone();
        let navigate = navigate.clone();
        move |_| {
            let ready = ctx.account_ready.get();
            let is_logged = logged.get();
            if !ready {
                return;
            }
            if !is_logged {
                navigate("/login", Default::default());
                return;
            }
            ctx.load_daily_tracks();
        }
    });

    view! {
        <div class="daily-page">
            {move || {
                if !ctx.account_ready.get() {
                    return view! { <PageLoading /> }.into_any();
                }
                if !logged.get() {
                    return view! { <PageLoading /> }.into_any();
                }
                if ctx.daily_loading.get() && !ctx.daily_loaded.get() {
                    return view! { <PageLoading /> }.into_any();
                }
                if let Some(error) = ctx.daily_error.get() {
                    return view! { <ErrorView message=error /> }.into_any();
                }
                if ctx.daily_tracks.with(|l| l.is_empty()) {
                    return view! {
                        <div class="empty-card">
                            <h2>"今天暂无每日推荐"</h2>
                            <p>"TIDAL 暂时没有为这个帐号生成可播放的推荐歌曲。"</p>
                        </div>
                    }
                    .into_any();
                }
                let ctx_play = ctx.clone();
                view! {
                    <div class="special-playlist">
                        <div class="title gradient">"每日歌曲推荐"</div>
                        <div class="subtitle">"根据你的听歌口味生成的专属 Mix · 每天更新"</div>
                        <div class="buttons">
                            <button class="button-two-tone grey" on:click=move |_| player::play_daily(&ctx_play)>
                                <Icon name="play" text="" />"播放"
                            </button>
                        </div>
                    </div>
                    <TrackList
                        tracks=ctx.daily_tracks.get()
                        kind="playlist".to_string()
                        source_kind="url".to_string()

                        source_path="/daily".to_string()
                    />
                }.into_any()
            }}
        </div>
    }
}
