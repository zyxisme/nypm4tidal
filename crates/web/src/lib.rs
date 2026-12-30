//! nypm4tidal frontend (Leptos 0.8 CSR + WASM, Chrome 99 target).
//! UI design mirrors YesPlayMusic v0.4.x; the music comes from TIDAL.

mod api;
mod cache;
mod components;
mod downloads;
mod lyrics;
mod mse;
mod pages;
mod player;
mod preferences;
mod remote;
mod store;
mod util;

use crate::components::{ContextMenuHost, ModalsHost, Navbar, PlayerBar, Scrollbar, ToastHost};
use leptos::prelude::*;
use leptos_router::components::{Route, Router, Routes};
use leptos_router::hooks::use_location;
use leptos_router::path;
use lyrics::LyricsPage;
use pages::*;
use store::AppCtx;
use wasm_bindgen::closure::Closure;
use wasm_bindgen::{JsCast, JsValue};

#[wasm_bindgen::prelude::wasm_bindgen(start)]
pub fn main() {
    console_error_panic_hook::set_once();
    wasm_bindgen_futures::spawn_local(async {
        let state = preferences::load().await;
        if let Some(document) = web_sys::window().and_then(|w| w.document())
            && let Some(splash) = document.get_element_by_id("app")
        {
            splash.remove();
        }
        leptos::mount::mount_to_body(move || app(state));
    });
}

fn app(state: Option<shared::preferences::ClientState>) -> impl IntoView {
    let offline = state.is_none();
    let cached = offline.then(preferences::cached_settings).flatten();
    let has_cache = cached.is_some();
    let ctx = AppCtx::new(state.unwrap_or_else(|| shared::preferences::ClientState {
        settings: cached.unwrap_or_default(),
        ..Default::default()
    }));
    if offline {
        ctx.toast(if has_cache {
            "暂时无法读取服务端设置，已使用本机缓存"
        } else {
            "暂时无法读取服务端设置，已使用默认设置"
        });
    }
    preferences::watch(ctx, offline);
    provide_context(ctx.clone());
    player::init_audio(&ctx);
    player::spawn_ticker(ctx.clone());
    ctx.refresh_account();
    ctx.load_explore_categories();
    ctx.refresh_downloaded_ids();
    downloads::watch_concurrency(ctx);
    // Downloads interrupted by a reload or a closed tab come back as
    // retryable entries on the downloads page.
    let ctx_recover = ctx.clone();
    leptos::task::spawn_local(async move {
        downloads::recover_tasks(&ctx_recover).await;
    });
    // Ask the browser to exempt the download cache from eviction under
    // storage pressure. Downloads must survive upgrades and must not be
    // treated as disposable cache.
    request_persistent_storage();

    // Manual choices win over system appearance changes.
    let settings = ctx.settings;
    Effect::new(move |_| {
        settings.with(store::apply_theme);
    });
    if let Some(query) =
        web_sys::window().and_then(|w| w.match_media(store::DARK_MEDIA_QUERY).ok().flatten())
    {
        let on_change = Closure::<dyn FnMut()>::new(move || {
            settings.with_untracked(|s| {
                if s.appearance == "auto" {
                    store::apply_theme(s);
                }
            });
        });
        query.set_onchange(Some(on_change.as_ref().unchecked_ref()));
        on_change.forget();
    }

    // Keyboard shortcuts matching upstream: Space toggles play/pause (unless
    // typing in an input or on the MV page); media keys control playback.
    let ctx_keyboard = ctx.clone();
    let key_closure =
        Closure::<dyn FnMut(web_sys::KeyboardEvent)>::new(move |ev: web_sys::KeyboardEvent| {
            let pathname = web_sys::window()
                .and_then(|w| w.location().pathname().ok())
                .unwrap_or_default();
            match ev.code().as_str() {
                "Space" => {
                    if let Some(target) = ev.target() {
                        if let Ok(el) = target.dyn_into::<web_sys::HtmlElement>() {
                            let tag = el.tag_name();
                            if tag == "INPUT"
                                || tag == "TEXTAREA"
                                || tag == "SELECT"
                                || tag == "BUTTON"
                                || el.is_content_editable()
                            {
                                return;
                            }
                        }
                    }
                    if pathname.starts_with("/mv") && !ctx_keyboard.text_only.get_untracked() {
                        return;
                    }
                    ev.prevent_default();
                    player::toggle_play(&ctx_keyboard);
                }
                "MediaPlayPause" => player::toggle_play(&ctx_keyboard),
                "MediaTrackPrevious" => player::play_prev(&ctx_keyboard),
                "MediaTrackNext" => player::play_next(&ctx_keyboard, true),
                _ => {}
            }
        });
    if let Some(window) = web_sys::window() {
        let _ = window
            .add_event_listener_with_callback("keydown", key_closure.as_ref().unchecked_ref());
    }
    key_closure.forget();

    view! {
        <Router>
            <AppShell />
        </Router>
    }
}

#[component]
fn AppShell() -> impl IntoView {
    let ctx = use_context::<AppCtx>().expect("AppCtx");
    let location = use_location();

    // Close context menus on navigation.
    Effect::new(move |_| {
        let _path = location.pathname.get();
        ctx.close_menu();
    });

    view! {
        <div id="app">
            <Scrollbar />
            <Navbar />
            <main id="main">
                <Routes fallback=NotFoundPage>
                    <Route path=path!("/") view=HomePage />
                    <Route path=path!("/explore") view=ExplorePage />
                    <Route path=path!("/search") view=SearchPage />
                    <Route path=path!("/search/:keywords") view=SearchPage />
                    <Route path=path!("/search/:keywords/:type") view=SearchTypePage />
                    <Route path=path!("/playlist/:id") view=PlaylistPage />
                    <Route path=path!("/album/:id") view=AlbumPage />
                    <Route path=path!("/artist/:id") view=ArtistPage />
                    <Route path=path!("/artist/:id/mv") view=ArtistMvPage />
                    <Route path=path!("/mv/:id") view=MvPage />
                    <Route path=path!("/next") view=NextPage />
                    <Route path=path!("/new-album") view=NewAlbumPage />
                    <Route path=path!("/library") view=LibraryPage />
                    <Route path=path!("/downloads") view=DownloadsPage />
                    <Route path=path!("/library/liked-songs") view=LikedSongsPage />
                    <Route path=path!("/daily") view=DailyPage />
                    <Route path=path!("/login") view=LoginPage />
                    <Route path=path!("/login/device") view=LoginDevicePage />
                    <Route path=path!("/login/hires") view=LoginHiresPage />
                    <Route path=path!("/settings") view=SettingsPage />
                </Routes>
            </main>
            <PlayerBar />
            <LyricsPage />
            <ToastHost />
            <ContextMenuHost />
            <ModalsHost />
        </div>
    }
}

// Keep JsValue import used by wasm-bindgen glue in some configurations.
#[allow(dead_code)]
fn _js_value_marker(_: JsValue) {}

/// Request `navigator.storage.persist()` so IndexedDB downloads are not
/// evicted when the browser runs low on space. Silently ignores refusal;
/// the data stays usable either way.
fn request_persistent_storage() {
    let Some(storage) = web_sys::window()
        .filter(|w| w.is_secure_context())
        .map(|w| w.navigator().storage())
    else {
        return;
    };
    wasm_bindgen_futures::spawn_local(async move {
        let Ok(persisted) = storage.persisted() else {
            return;
        };
        if wasm_bindgen_futures::JsFuture::from(persisted)
            .await
            .unwrap_or(JsValue::FALSE)
            == JsValue::TRUE
        {
            return;
        }
        if let Ok(promise) = storage.persist() {
            let _ = wasm_bindgen_futures::JsFuture::from(promise).await;
        }
    });
}
