//! The video page. TIDAL serves videos as HLS, which Chrome only plays
//! through MediaSource, so the stream is handed to Shaka Player (loaded on
//! first use); browsers with native HLS play it directly.

use crate::api;
use crate::components::{ErrorView, Icon, MvRow, PageLoading};
use crate::player;
use crate::store::{AppCtx, MenuState, MenuTarget};
use gloo_timers::future::TimeoutFuture;
use leptos::prelude::*;
use leptos::task::spawn_local;
use leptos_router::components::A;
use leptos_router::hooks::{use_params_map, use_query_map};
use std::cell::RefCell;
use wasm_bindgen::closure::Closure;
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;

thread_local! {
    /// Shaka Player while it is loading, so the script is only fetched once.
    static SHAKA: RefCell<Option<js_sys::Promise>> = const { RefCell::new(None) };
    /// The player attached to the `<video>`; torn down with the page.
    static VIDEO_PLAYER: RefCell<Option<js_sys::Object>> = const { RefCell::new(None) };
}

/// A property of a JS object, when it exists.
fn get(object: &JsValue, name: &str) -> Option<JsValue> {
    js_sys::Reflect::get(object, &JsValue::from_str(name))
        .ok()
        .filter(|value| !value.is_undefined() && !value.is_null())
}

/// Call a method of a JS object.
fn call(object: &JsValue, name: &str, args: &[JsValue]) -> Result<JsValue, JsValue> {
    let method =
        js_sys::Reflect::get(object, &JsValue::from_str(name))?.dyn_into::<js_sys::Function>()?;
    js_sys::Reflect::apply(
        &method,
        object,
        &js_sys::Array::from_iter(args.iter().cloned()),
    )
}

/// Message of a JS error, including Shaka's error objects.
fn js_message(error: &JsValue) -> String {
    error
        .as_string()
        .or_else(|| get(error, "message").and_then(|m| m.as_string()))
        .filter(|m| !m.is_empty())
        .unwrap_or_else(|| "未知错误".to_string())
}

/// Load Shaka Player from `/vendor/shaka-player.compiled.js`, once per page.
async fn ensure_shaka() -> Result<JsValue, String> {
    let window = web_sys::window().ok_or_else(|| "无窗口对象".to_string())?;
    if let Some(shaka) = get(&window, "shaka") {
        return Ok(shaka);
    }
    let promise = SHAKA.with(|slot| slot.borrow().clone()).unwrap_or_else(|| {
        let window = window.clone();
        let promise = js_sys::Promise::new(&mut move |resolve, reject| {
            let Some(document) = window.document() else {
                let _ = reject.call1(&JsValue::NULL, &js_sys::Error::new("无文档对象").into());
                return;
            };
            let script = document
                .create_element("script")
                .ok()
                .and_then(|script| script.dyn_into::<web_sys::HtmlScriptElement>().ok());
            let Some(script) = script else {
                let _ = reject.call1(&JsValue::NULL, &js_sys::Error::new("无法创建脚本").into());
                return;
            };
            script.set_src("/vendor/shaka-player.compiled.js");
            script.set_async(true);
            let resolve_load = resolve.clone();
            let reject_load = reject.clone();
            let on_load = Closure::once_into_js(move |_event: JsValue| {
                let shaka = web_sys::window().and_then(|window| get(&window, "shaka"));
                let Some(shaka) = shaka else {
                    let _ = reject_load.call1(
                        &JsValue::NULL,
                        &js_sys::Error::new("Shaka Player 未正确加载").into(),
                    );
                    return;
                };
                if let Ok(polyfill) = js_sys::Reflect::get(&shaka, &JsValue::from_str("polyfill")) {
                    let _ = call(&polyfill, "installAll", &[]);
                }
                let _ = resolve_load.call0(&JsValue::NULL);
            });
            script.set_onload(Some(on_load.unchecked_ref()));
            let on_error = Closure::once_into_js(move |_event: JsValue| {
                let _ = reject.call1(
                    &JsValue::NULL,
                    &js_sys::Error::new("Shaka Player 加载失败").into(),
                );
            });
            script.set_onerror(Some(on_error.unchecked_ref()));
            if let Some(head) = document.head() {
                let _ = head.append_child(&script);
            }
        });
        SHAKA.with(|slot| *slot.borrow_mut() = Some(promise.clone()));
        promise
    });
    JsFuture::from(promise).await.map_err(|error| {
        // Let a later visit try the script again.
        SHAKA.with(|slot| *slot.borrow_mut() = None);
        js_message(&error)
    })
}

/// Tear down the player of the page that is being left.
fn destroy_video_player() {
    let player = VIDEO_PLAYER.with(|slot| slot.borrow_mut().take());
    if let Some(player) = player {
        let _ = call(&player, "destroy", &[]);
    }
}

/// Play an HLS master playlist in the element: natively where the browser
/// can, through Shaka Player elsewhere.
async fn attach_video(
    video: web_sys::HtmlVideoElement,
    url: &str,
    autoplay: bool,
) -> Result<(), String> {
    let native = get(&video, "canPlayType")
        .and_then(|f| f.dyn_into::<js_sys::Function>().ok())
        .and_then(|f| {
            f.call1(&video, &JsValue::from_str("application/vnd.apple.mpegurl"))
                .ok()
        })
        .and_then(|v| v.as_string())
        .is_some_and(|type_| !type_.is_empty());
    if native {
        video.set_src(url);
        if autoplay {
            let _ = video.play();
        }
        return Ok(());
    }
    let shaka = ensure_shaka().await?;
    let supported = get(&shaka, "Player")
        .and_then(|player| get(&player, "isBrowserSupported"))
        .and_then(|f| f.dyn_into::<js_sys::Function>().ok())
        .and_then(|f| f.call0(&JsValue::UNDEFINED).ok())
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    if !supported {
        return Err("当前浏览器不支持播放视频".to_string());
    }
    let ctor = get(&shaka, "Player")
        .and_then(|player| player.dyn_into::<js_sys::Function>().ok())
        .ok_or_else(|| "Shaka Player 未正确加载".to_string())?;
    let player = js_sys::Reflect::construct(&ctor, &js_sys::Array::of1(&video.clone().into()))
        .map_err(|error| js_message(&error))?;
    VIDEO_PLAYER.with(|slot| *slot.borrow_mut() = Some(player.clone().unchecked_into()));
    let load = call(&player, "load", &[JsValue::from_str(url)])
        .and_then(|load| load.dyn_into::<js_sys::Promise>())
        .map_err(|error| js_message(&error))?;
    JsFuture::from(load)
        .await
        .map_err(|error| js_message(&error))?;
    if autoplay {
        let _ = video.play();
    }
    Ok(())
}

#[component]
pub fn MvPage() -> impl IntoView {
    let ctx = use_context::<AppCtx>().expect("AppCtx");
    let params = use_params_map();
    let query = use_query_map();
    let id = Memo::new(move |_| {
        params
            .get()
            .get("id")
            .and_then(|s| s.parse::<i64>().ok())
            .unwrap_or(0)
    });
    let autoplay = query.get_untracked().get("autoplay").as_deref() == Some("true");

    let detail = LocalResource::new(move || {
        let id = id.get();
        async move {
            if id == 0 {
                Err("无效的 MV ID".to_string())
            } else {
                api::fetch_mv_detail(id).await
            }
        }
    });
    let url_res = LocalResource::new(move || {
        let id = id.get();
        let text_only = ctx.text_only.get();
        async move {
            if text_only {
                Err("纯文字模式不播放 MV，请在「设置 → 外观」切回普通模式观看。".to_string())
            } else if id == 0 {
                Err("无效的 MV ID".to_string())
            } else {
                api::fetch_mv_url(id).await
            }
        }
    });
    let simi = LocalResource::new(move || {
        let id = id.get();
        async move {
            if id == 0 {
                Ok::<_, String>(Vec::new())
            } else {
                api::fetch_similar_mvs(id).await
            }
        }
    });
    let subed = Memo::new(move |_| {
        let current = id.get();
        ctx.liked.with(|state| state.ids.videos.contains(&current))
    });
    // Hand the stream to the <video> once the URL and the element exist.
    let video_ref = NodeRef::<leptos::html::Video>::new();
    let video_error = RwSignal::new(String::new());
    {
        let ctx_attach = ctx.clone();
        Effect::new(move |_| {
            let Some(Ok(url)) = url_res.get() else {
                return;
            };
            spawn_local(async move {
                // The element is created by the same update that shows the
                // URL; give the renderer a moment.
                let mut element = None;
                for _ in 0..20 {
                    if let Some(video) = video_ref.get() {
                        element = Some(video);
                        break;
                    }
                    TimeoutFuture::new(50).await;
                }
                let Some(video) = element else {
                    return;
                };
                destroy_video_player();
                if let Err(e) = attach_video(video, &url, autoplay).await {
                    video_error.set(e.clone());
                    ctx_attach.toast(format!("视频播放失败：{e}"));
                }
            });
        });
    }
    on_cleanup(destroy_video_player);

    view! {
        <div class="mv-page">
            {move || match detail.get() {
                None => view! { <PageLoading /> }.into_any(),
                Some(Err(e)) => view! { <ErrorView message=e /> }.into_any(),
                Some(Ok(mv)) => {
                    let mv_id = mv.id;
                    let name = mv.display_name();
                    let cover = mv.cover_or_default(464);
                    let (artist_id, artist_name) = mv.artist();
                    let publish = mv.publish_date();
                    let ctx_sub = ctx.clone();
                    let toggle_sub = move |_| {
                        if !ctx_sub.is_logged_in() {
                            ctx_sub.toast("此操作需要登录 TIDAL 帐号");
                            return;
                        }
                        let ctx2 = ctx_sub.clone();
                        let epoch = ctx2.session_epoch.get_untracked();
                        let now = !subed.get_untracked();
                        spawn_local(async move {
                            let result = api::like_mv(mv_id, now).await;
                            if !ctx2.session_active(epoch) { return; }
                            match result {
                                Ok(_) => ctx2.update_membership(|ids| &mut ids.videos, mv_id, now),
                                Err(e) => ctx2.toast(format!("操作失败：{e}")),
                            }
                        });
                    };
                    let ctx_menu = ctx.clone();
                    let open_menu = move |ev: web_sys::MouseEvent| {
                        ev.stop_propagation();
                        ctx_menu.menu.set(Some(MenuState {
                            x: ev.client_x(),
                            y: ev.client_y(),
                            target: MenuTarget::Mv { id: mv_id },
                        }));
                    };
                    let ctx_player = ctx.clone();
                    let on_video_play = move |_| player::pause(&ctx_player);

                    view! {
                        <div class="current-video">
                            <div class="video">
                                {move || match url_res.get() {
                                    None => view! { <div class="mv-loading">"加载视频中..."</div> }.into_any(),
                                    Some(Err(e)) => view! { <div class="mv-error">{e}</div> }.into_any(),
                                    Some(Ok(_)) => {
                                        let error = video_error.get();
                                        if !error.is_empty() {
                                            return view! { <div class="mv-error">{error}</div> }.into_any();
                                        }
                                        view! {
                                            <video
                                                class="mv-video"
                                                node_ref=video_ref
                                                controls=true
                                                poster=cover.clone()
                                                on:play=on_video_play.clone()
                                            ></video>
                                        }.into_any()
                                    }
                                }}
                            </div>
                            <div class="video-info">
                                <div class="title">
                                    {if artist_id != 0 {
                                        view! {
                                            <A href=format!("/artist/{artist_id}")>{artist_name.clone()}</A>
                                        }.into_any()
                                    } else {
                                        view! { <span>{artist_name.clone()}</span> }.into_any()
                                    }}
                                    " - "
                                    {name.clone()}
                                    <div class="buttons">
                                        <button class="button-icon" on:click=toggle_sub.clone()>
                                            {move || if subed.get() {
                                                view! { <Icon name="heart-solid" /> }.into_any()
                                            } else {
                                                view! { <Icon name="heart" /> }.into_any()
                                            }}
                                        </button>
                                        <button class="button-icon" on:click=open_menu.clone()>
                                            <Icon name="more" />
                                        </button>
                                    </div>
                                </div>
                                <div class="info">
                                    {publish}
                                </div>
                            </div>
                        </div>
                        <div class="more-video">
                            <div class="section-title">"更多视频"</div>
                            {move || {
                                let list = simi.get().and_then(|r| r.ok()).unwrap_or_default();
                                view! { <MvRow mvs=list /> }
                            }}
                        </div>
                    }.into_any()
                }
            }}
        </div>
    }
}
