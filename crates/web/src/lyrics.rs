//! Full-screen lyrics page.

use crate::components::Icon;
use crate::player;
use crate::store::{AppCtx, MenuState, MenuTarget, RepeatMode};
use crate::util;
use gloo_timers::future::TimeoutFuture;
use leptos::prelude::*;
use leptos::task::spawn_local;
use leptos_router::components::A;
use leptos_router::hooks::use_navigate;
use shared::{LyricPayload, LyricSource, format_track_time};
use wasm_bindgen::JsCast;
use wasm_bindgen::closure::Closure;

#[component]
pub fn LyricSourceSelect(
    #[prop(optional)] actual: Option<Memo<Option<LyricSource>>>,
) -> impl IntoView {
    let settings = use_context::<AppCtx>().expect("AppCtx").settings;
    view! {
        <select class="lyric-source" aria-label="歌词源" title="歌词源"
            prop:value=move || settings.with(|s| s.lyric_source.key())
            on:change=move |ev| {
                if let Some(source) = LyricSource::parse(&event_target_value(&ev)) {
                    settings.update(|s| s.lyric_source = source);
                }
            }
        >
            <option value="auto">{move || match actual.and_then(|s| s.get()) {
                Some(source) if settings.with(|s| s.lyric_source == LyricSource::Auto) =>
                    format!("自动 · {}", source.label()),
                _ => "自动".into(),
            }}</option>
            {LyricSource::ALL.into_iter().skip(1).map(|source| view! {
                <option value=source.key()>{source.label()}</option>
            }).collect_view()}
        </select>
    }
}

fn clock_now() -> String {
    let date = js_sys::Date::new_0();
    format!(
        "{:02}:{:02}:{:02}",
        date.get_hours() % 24,
        date.get_minutes(),
        date.get_seconds()
    )
}

fn gradient_for(track: Option<&shared::Track>) -> String {
    let id = track.map(|t| t.id).unwrap_or(1).unsigned_abs();
    let hue = (id % 360) as i64;
    let hue2 = (hue + 42) % 360;
    let hue3 = (hue + 310) % 360;
    format!(
        "linear-gradient(to top left, hsl({hue}, 38%, 18%), hsl({hue2}, 46%, 40%), hsl({hue3}, 50%, 52%))"
    )
}

#[component]
pub fn LyricsPage() -> impl IntoView {
    let ctx = use_context::<AppCtx>().expect("AppCtx");
    let ctx_sv = StoredValue::new(ctx.clone());
    let navigate = use_navigate();
    let fullscreen = RwSignal::new(false);
    let date = RwSignal::new(clock_now());
    let alive = RwSignal::new(true);
    on_cleanup(move || alive.set(false));

    spawn_local(async move {
        loop {
            TimeoutFuture::new(1000).await;
            if !alive.get_untracked() {
                break;
            }
            date.set(clock_now());
        }
    });

    // Keep the cover and range inputs mounted during time updates and drags.
    let current_track = Memo::new(move |_| ctx.player.with(|p| p.current.clone()));
    let elapsed = Memo::new(move |_| ctx.player.with(|p| p.time));
    let playback = Memo::new(move |_| {
        ctx.player.with(|p| {
            (
                p.playlist_source.path.clone(),
                p.duration,
                p.playing,
                p.repeat_mode,
                p.shuffle,
                p.is_personal_fm,
            )
        })
    });
    let volume = Memo::new(move |_| ctx.settings.with(|s| s.volume));
    let show_time = Memo::new(move |_| ctx.settings.with(|s| s.show_lyrics_time));
    let font_size = Memo::new(move |_| ctx.settings.with(|s| s.lyric_font_size));
    let bg_gradient = RwSignal::new(String::new());
    let bg_token = RwSignal::new(0u64);
    let background = Memo::new(move |_| {
        ctx.settings.with(|s| {
            if s.text_only() {
                "off".to_owned()
            } else {
                s.lyrics_background.clone()
            }
        })
    });

    // The artwork, rotating layers and palette must all follow the same cached cover.
    let local_cover = Memo::new(move |_| {
        if ctx.text_only.get() {
            return None;
        }
        let album_id = current_track.with(|t| t.as_ref().map(|t| t.album_id()))?;
        ctx.downloaded_ids.track();
        Some(crate::downloads::local_cover_url(album_id))
    });
    let cover_url = move |size| {
        local_cover
            .get()
            .and_then(|url| url.get())
            .unwrap_or_else(|| {
                current_track.with(|t| {
                    t.as_ref()
                        .map(|t| t.cover_or_default(size))
                        .unwrap_or_default()
                })
            })
    };

    // Cover-derived gradient for the "on" lyrics background (upstream uses
    // Vibrant's DarkMuted palette).
    Effect::new(move |_| {
        let mode = background.get();
        let track = current_track.get();
        let token = bg_token.get_untracked() + 1;
        bg_token.set(token);
        if mode != "on" {
            bg_gradient.set(String::new());
            return;
        }
        let Some(track) = track else {
            bg_gradient.set(String::new());
            return;
        };
        let id = track.id;
        bg_gradient.set(format!("background:{};", gradient_for(Some(&track))));
        let cover = cover_url(256);
        spawn_local(async move {
            if let Some(palette) = crate::util::cover_palette(&cover).await {
                let still = current_track.get_untracked().map(|t| t.id).unwrap_or(0) == id;
                if still && bg_token.get_untracked() == token {
                    bg_gradient.set(format!(
                        "background:{};",
                        crate::util::gradient_from_base(palette.muted)
                    ));
                }
            }
        });
    });

    // Sync fullscreen state and support F11 like upstream.
    {
        if let Some(document) = web_sys::window().and_then(|w| w.document()) {
            let on_change = Closure::<dyn FnMut()>::new(move || {
                let is_fs = web_sys::window()
                    .and_then(|w| w.document())
                    .map(|d| d.fullscreen_element().is_some())
                    .unwrap_or(false);
                fullscreen.set(is_fs);
            });
            let _ = document.add_event_listener_with_callback(
                "fullscreenchange",
                on_change.as_ref().unchecked_ref(),
            );
            on_change.forget();
            let on_key = Closure::<dyn FnMut(web_sys::KeyboardEvent)>::new(
                move |ev: web_sys::KeyboardEvent| {
                    if ev.key() == "F11" {
                        ev.prevent_default();
                        toggle_fullscreen(fullscreen);
                    }
                },
            );
            let _ = document
                .add_event_listener_with_callback("keydown", on_key.as_ref().unchecked_ref());
            on_key.forget();
        }
    }

    // Leaving the lyrics page exits fullscreen (upstream watch showLyrics).
    Effect::new(move |_| {
        if !ctx.show_lyrics.get() {
            let is_fs = web_sys::window()
                .and_then(|w| w.document())
                .map(|d| d.fullscreen_element().is_some())
                .unwrap_or(false);
            if is_fs {
                let _ = js_sys::eval("document.exitFullscreen&&document.exitFullscreen()");
            }
            fullscreen.set(false);
        }
    });

    // Only an open lyrics page needs to search providers. Resuming a paused
    // queue or changing source must not restart the audio.
    let settings = ctx.settings;
    let visible = Memo::new(move |_| settings.with(|s| s.show_lyrics));
    let source = Memo::new(move |_| settings.with(|s| s.lyric_source));
    let track_id = Memo::new(move |_| current_track.with(|t| t.as_ref().map(|t| t.id)));
    let translation = Memo::new(move |_| settings.with(|s| s.show_lyrics_translation));
    let romaji = Memo::new(move |_| settings.with(|s| s.show_lyrics_romaji));
    let payload = RwSignal::new(LyricPayload::default());
    let actual = Memo::new(move |_| payload.with(|p| p.lrc.as_ref().and(p.source)));
    let lines = Memo::new(move |_| payload.with(LyricPayload::lines));
    let has_translation =
        Memo::new(move |_| lines.with(|list| list.iter().any(|l| l.translation.is_some())));
    let has_romaji = Memo::new(move |_| lines.with(|list| list.iter().any(|l| l.romaji.is_some())));
    let loading = RwSignal::new(false);
    let error = RwSignal::new(false);
    let retry = RwSignal::new(0u64);
    let generation = RwSignal::new(0u64);
    Effect::new(move |last: Option<Option<(i64, LyricSource, u64)>>| {
        let Some(id) = track_id.get() else {
            generation.update(|n| *n += 1);
            loading.set(false);
            error.set(false);
            payload.set(LyricPayload::default());
            return None;
        };
        let choice = source.get();
        let key = (id, choice, retry.get());
        if !ctx.show_lyrics.get() || !visible.get() {
            return last.flatten();
        }
        // Reuse a pending request or usable lyrics, not a previous empty/error result.
        if last == Some(Some(key))
            && (loading.get_untracked() || lines.with_untracked(|list| !list.is_empty()))
        {
            return last.flatten();
        }
        let token = generation.get_untracked() + 1;
        generation.set(token);
        loading.set(true);
        error.set(false);
        payload.set(LyricPayload::default());
        if let Some(container) = document().get_element_by_id("lyrics-container") {
            container.set_scroll_top(0);
        }
        let use_cache = ctx.prefer_downloads();
        spawn_local(async move {
            let result = crate::downloads::playback_lyrics(id, choice, use_cache).await;
            if generation.get_untracked() != token {
                return;
            }
            loading.set(false);
            match result {
                Ok(data) => payload.set(data),
                Err(_) => error.set(true),
            }
        });
        Some(key)
    });

    let active_index = Memo::new(move |_| {
        let ms = ((elapsed.get() + 0.08) * 1000.0) as u32;
        lines.with(|list| list.partition_point(|l| l.time_ms.is_some_and(|t| t <= ms)) as i32 - 1)
    });

    // Memo only notifies when the active index changes. Re-measure after
    // rendering, including when the same line changes height or is reopened.
    Effect::new(move |_| {
        if ctx.show_lyrics.get() && visible.get() {
            fullscreen.track();
            active_index.track();
            lines.track();
            translation.track();
            romaji.track();
            font_size.track();
            request_animation_frame(center_active_line);
        }
    });
    let resize = window_event_listener(leptos::ev::resize, move |_| {
        if ctx.show_lyrics.get_untracked() && visible.get_untracked() {
            center_active_line();
        }
    });
    on_cleanup(move || resize.remove());

    view! {
        <div
            class="lyrics-page"
            class:lyrics-hidden=move || !ctx.show_lyrics.get()
            class:cover-only=move || !visible.get()
            data-theme=move || {
                if background.get() == "on" {
                    "dark"
                } else {
                    "auto"
                }
            }
        >
            {move || {
                let mode = background.get();
                match mode.as_str() {
                    "blur" | "dynamic" => {
                        let img = cover_url(512);
                        let style = format!("background-image:url('{}');", img.replace('\'', "%27"));
                        let cls = if mode == "dynamic" {
                            "lyrics-background dynamic-background"
                        } else {
                            "lyrics-background"
                        };
                        view! {
                            <div class=cls>
                                <div class="top-right" style=style.clone()></div>
                                <div class="bottom-left" style=style></div>
                            </div>
                        }.into_any()
                    }
                    "on" => {
                        let style = bg_gradient.get();
                        view! { <div class="gradient-background" style=style></div> }.into_any()
                    }
                    _ => ().into_any(),
                }
            }}

            <div class="left-side">
                {move || {
                    let track_opt = current_track.get();
                    let Some(track) = track_opt else {
                        return view! { <div></div> }.into_any();
                    };
                    let (source_path, duration, playing, repeat_mode, shuffle, is_fm) = playback.get();
                    let track_id = track.id;
                    let title = track.name.clone();
                    let quality = track.quality_detail();
                    let show_cover = !ctx.text_only.get();
                    let artist = track.artist_refs().first().cloned();
                    let album = track.album_ref().cloned();
                    let liked = Memo::new({
                        let ctx_like = ctx.clone();
                        move |_| ctx_like.liked.get().song_ids.contains(&track_id)
                    });
                    let has_list = !is_fm && !source_path.is_empty();
                    let duration = if duration > 0.5 {
                        duration
                    } else {
                        track.duration_ms() as f64 / 1000.0
                    };
                    let duration = if duration > 0.0 { duration } else { 1.0 };
                    let progress = move || (elapsed.get() / duration).clamp(0.0, 1.0) * 100.0;

                    let nav_title = navigate.clone();
                    let ctx_play = ctx.clone();
                    let ctx_next = ctx.clone();
                    let ctx_repeat = ctx.clone();
                    let ctx_mute = ctx.clone();
                    let ctx_like = ctx.clone();
                    let ctx_plus = ctx.clone();
                    let ctx_close_lyrics = ctx.clone();

                    let on_seek = {
                        let ctx = ctx.clone();
                        move |ev| {
                            let value: f64 = event_target_value(&ev).parse().unwrap_or(0.0);
                            player::seek(&ctx, value);
                        }
                    };
                    let on_volume = {
                        let ctx = ctx.clone();
                        move |ev| {
                            let value: f64 = event_target_value(&ev).parse().unwrap_or(0.0);
                            player::set_volume(&ctx, value);
                        }
                    };
                    let volume_icon = move || if volume.get() == 0.0 {
                        "volume-mute"
                    } else if volume.get() <= 0.5 {
                        "volume-half"
                    } else {
                        "volume"
                    };
                    let repeat_icon = if repeat_mode == RepeatMode::One {
                        "repeat-1"
                    } else {
                        "repeat"
                    };

                    view! {
                        <div>
                            <Show when=move || show_time.get()>
                                <div class="date">{move || date.get()}</div>
                            </Show>
                            {show_cover.then(|| view! {
                                <div class="cover">
                                    <div class="cover-container">
                                        <img src=move || cover_url(1024) on:error=util::cover_error on:load=util::sync_cover_shadow loading="lazy" alt="" />
                                        <div class="shadow"></div>
                                    </div>
                                </div>
                            })}
                            <div class="controls">
                                <div class="top-part">
                                    <div class="track-info">
                                        <div class="title" title=title.clone()>
                                            {if has_list {
                                                let title_link = title.clone();
                                                view! {
                                                    <a href="#" on:click=move |ev: web_sys::MouseEvent| {
                                                        ev.prevent_default();
                                                        nav_title(&source_path, Default::default());
                                                        ctx_close_lyrics.show_lyrics.set(false);
                                                    }>{title_link}</a>
                                                }.into_any()
                                            } else {
                                                view! { <span>{title.clone()}</span> }.into_any()
                                            }}
                                        </div>
                                        <div class="subtitle" title=quality.clone()>
                                            <span class="quality-badge">{quality.clone()}</span>" "
                                            {if let Some(ar) = artist.clone() {
                                                if ar.id != 0 {
                                                    let name = ar.name.clone();
                                                    view! {
                                                        <A href=format!("/artist/{}", ar.id)>{name}</A>
                                                    }.into_any()
                                                } else {
                                                    view! { <span>{ar.name.clone()}</span> }.into_any()
                                                }
                                            } else {
                                                view! { <span>"未知歌手"</span> }.into_any()
                                            }}
                                            {album.clone().map(|al| {
                                                let album_name = al.name.clone();
                                                let album_id = al.id;
                                                view! {
                                                    <span>
                                                        " - "
                                                        {if album_id != 0 {
                                                            view! { <A href=format!("/album/{album_id}")>{album_name}</A> }.into_any()
                                                        } else {
                                                            view! { <span>{album_name}</span> }.into_any()
                                                        }}
                                                    </span>
                                                }
                                            })}
                                        </div>
                                    </div>
                                    <div class="top-right">
                                        <div class="volume-control">
                                            <button class="button-icon" title="静音" on:click=move |_| player::toggle_mute(&ctx_mute)>
                                                {move || view! { <Icon name=volume_icon() /> }}
                                            </button>
                                            <div class="volume-bar">
                                                <input
                                                    type="range"
                                                    class="range-slider volume-slider"
                                                    aria-label="音量"
                                                    min="0"
                                                    max="1"
                                                    step="0.01"
                                                    prop:value=move || format!("{:.2}", volume.get())
                                                    style=move || format!("--percent:{:.2}%", volume.get() * 100.0)
                                                    on:input=on_volume.clone()
                                                    on:change=on_volume.clone()
                                                />
                                            </div>
                                        </div>
                                        <div class="buttons">
                                            <button
                                                class="button-icon"
                                                title=move || if liked.get() { "取消喜欢" } else { "喜欢" }
                                                on:click=move |_| player::toggle_like(&ctx_like, track_id)
                                            >
                                                <Show when=move || liked.get() fallback=|| view! { <Icon name="heart" /> }>
                                                    <Icon name="heart-solid" />
                                                </Show>
                                            </button>
                                            <button class="button-icon" title="添加到歌单" on:click=move |_| {
                                                if !ctx_plus.is_logged_in() {
                                                    ctx_plus.toast("此操作需要登录 TIDAL 帐号");
                                                    return;
                                                }
                                                ctx_plus.modals.update(|m| {
                                                    m.add_track_id = track_id;
                                                    m.add_track_playlist_show = true;
                                                });
                                            }>
                                                <Icon name="plus" text="添加" />
                                            </button>
                                        </div>
                                    </div>
                                </div>
                                <div class="progress-bar">
                                    <span>{move || format_track_time(elapsed.get())}</span>
                                    <div class="slider">
                                        <input
                                            type="range"
                                            class="range-slider lyrics-slider"
                                            aria-label="播放进度"
                                            min="0"
                                            max=format!("{duration:.2}")
                                            step="0.1"
                                            prop:value=move || format!("{:.2}", elapsed.get())
                                            style=move || format!("--percent:{:.2}%", progress())
                                            on:input=on_seek.clone()
                                            on:change=on_seek.clone()
                                        />
                                    </div>
                                    <span>{format_track_time(duration)}</span>
                                </div>
                                <div class="media-controls">
                                    <Show when=move || !is_fm fallback=|| view! { <span></span> }>
                                        <button
                                            class="button-icon"
                                            class:active=repeat_mode != RepeatMode::Off
                                            title=if repeat_mode == RepeatMode::One { "单曲循环" } else { "循环播放" }
                                            on:click=move |_| player::cycle_repeat(&ctx_repeat)
                                        >
                                            <Icon name=repeat_icon />
                                        </button>
                                    </Show>
                                    <div class="middle">
                                        <Show
                                            when=move || !is_fm
                                            fallback=move || {
                                                let ctx_trash = ctx.clone();
                                                view! {
                                                    <button class="button-icon" title="不喜欢" on:click=move |_| player::move_to_fm_trash(&ctx_trash)>
                                                        <Icon name="thumbs-down" />
                                                    </button>
                                                }
                                            }
                                        >
                                            <button class="button-icon" title="上一首" on:click=move |_| ctx_sv.with_value(|ctx| player::play_prev(ctx))>
                                                <Icon name="previous" />
                                            </button>
                                        </Show>
                                        <button id="play" class="button-icon" title="播放/暂停" on:click=move |_| player::toggle_play(&ctx_play)>
                                            {if playing {
                                                view! { <Icon name="pause" /> }.into_any()
                                            } else {
                                                view! { <Icon name="play" /> }.into_any()
                                            }}
                                        </button>
                                        <button class="button-icon" title="下一首" on:click=move |_| player::play_next(&ctx_next, true)>
                                            <Icon name="next" />
                                        </button>
                                    </div>
                                    <Show when=move || !is_fm fallback=|| view! { <span></span> }>
                                        <button class="button-icon" class:active=shuffle title="随机播放" on:click=move |_| ctx_sv.with_value(|ctx| player::switch_shuffle(ctx))>
                                            <Icon name="shuffle" />
                                        </button>
                                    </Show>
                                </div>
                            </div>
                        </div>
                    }.into_any()
                }}
            </div>

            <div class="lyric-toolbar">
                <button class="toggle-lyrics" aria-label="显示歌词"
                    title=move || if visible.get() { "隐藏歌词" } else { "显示歌词" }
                    aria-pressed=move || visible.get().to_string()
                    on:click=move |_| settings.update(|s| s.show_lyrics = !s.show_lyrics)
                >"词"</button>
                <LyricSourceSelect actual=actual />
                <button class="toggle-translation" aria-label="显示歌词翻译"
                    title=move || if has_translation.get() { "显示歌词翻译" } else { "此版本无翻译，可切换歌词源" }
                    disabled=move || !has_translation.get()
                    aria-pressed=move || (has_translation.get() && translation.get()).to_string()
                    on:click=move |_| settings.update(|s| s.show_lyrics_translation = !s.show_lyrics_translation)
                >"译"</button>
                <button class="toggle-romaji" aria-label="显示日语注音"
                    title=move || if has_romaji.get() { "显示日语注音（罗马音）" } else { "此版本无注音，可切换歌词源" }
                    disabled=move || !has_romaji.get()
                    aria-pressed=move || (has_romaji.get() && romaji.get()).to_string()
                    on:click=move |_| settings.update(|s| s.show_lyrics_romaji = !s.show_lyrics_romaji)
                >"音"</button>
            </div>
            <div class="right-side">
                <Show when=move || loading.get()>
                    <div class="lyrics-loading" role="status">"正在查找歌词…"</div>
                </Show>
                <Show when=move || !loading.get() && lines.with(Vec::is_empty)>
                    <div class="lyrics-empty" role="status">
                        {move || if error.get() { "歌词加载失败" } else { "暂无匹配歌词，可切换歌词源" }}
                        <button on:click=move |_| retry.update(|n| *n += 1)>"重试"</button>
                    </div>
                </Show>
                <div id="lyrics-container" class="lyrics-container" style=move || format!("font-size:{}px;", font_size.get())>
                    <div id="line-1" class="line"></div>
                    {move || {
                        // Rebuild the visible rows from the retained payload on each open.
                        if !ctx.show_lyrics.get() {
                            return Vec::new();
                        }
                        let list = lines.get();
                        let show_translation = translation.get();
                        let show_romaji = romaji.get();
                        let pure_music = list.iter().any(|l| l.content.contains("纯音乐，请欣赏"));
                        let ctx_line = ctx.clone();
                        list.into_iter()
                            .enumerate()
                            .map(|(index, line)| {
                                let time = line.time_ms.map(|ms| f64::from(ms) / 1000.0);
                                let primary = line.content;
                                let ctx_click = ctx_line.clone();
                                let ctx_dbl = ctx_line.clone();
                                let ctx_menu = ctx_line.clone();
                                let primary_for_menu = primary.clone();
                                view! {
                                    <div
                                        id=format!("lyric-line-{index}")
                                        class="line"
                                        class:highlight=move || active_index.get() == index as i32
                                        class:untimed=time.is_none()
                                        on:click=move |_| {
                                            if let Some(time) = time && window_selection_empty() && !pure_music {
                                                player::seek(&ctx_click, time);
                                            }
                                        }
                                        on:dblclick=move |_| {
                                            if let Some(time) = time && !pure_music {
                                                player::seek(&ctx_dbl, time);
                                            }
                                            if !ctx_dbl.player.get_untracked().playing {
                                                player::resume(&ctx_dbl);
                                            }
                                        }
                                        on:contextmenu=move |ev: web_sys::MouseEvent| {
                                            ev.prevent_default();
                                            ctx_menu.menu.set(Some(MenuState {
                                                x: ev.client_x(),
                                                y: ev.client_y(),
                                                target: MenuTarget::Lyric {
                                                    text: primary_for_menu.clone(),
                                                },
                                            }));
                                        }
                                    >
                                        <div class="content">
                                            <span>{primary}</span>
                                            {line.romaji.filter(|_| show_romaji).map(|reading| view! {
                                                <span class="romaji" lang="ja-Latn">{reading}</span>
                                            })}
                                            {line.translation.filter(|_| show_translation).map(|text| view! {
                                                <span class="translation">{text}</span>
                                            })}
                                        </div>
                                    </div>
                                }
                            })
                            .collect_view()
                    }}
                    <div id="line-end" class="line"></div>
                </div>
            </div>

            <div class="close-button" on:click=move |_| ctx.show_lyrics.set(false)>
                <button aria-label="关闭歌词" title="关闭歌词">
                    <Icon name="arrow-down" />
                </button>
            </div>
            <div class="close-button fullscreen-button" on:click=move |_| toggle_fullscreen(fullscreen)>
                <button aria-label=move || if fullscreen.get() { "退出全屏" } else { "全屏" }>
                    {move || if fullscreen.get() {
                        view! { <Icon name="fullscreen-exit" /> }.into_any()
                    } else {
                        view! { <Icon name="fullscreen" /> }.into_any()
                    }}
                </button>
            </div>
        </div>
    }
}

fn center_active_line() {
    let Some(container) = document().get_element_by_id("lyrics-container") else {
        return;
    };
    let Ok(Some(line)) = container.query_selector(".line.highlight") else {
        return;
    };
    // Measure relative to the scrollport, not the page or the toolbar.
    let viewport = container.get_bounding_client_rect();
    let line = line.get_bounding_client_rect();
    let offset = line.top() - viewport.top() + (line.height() - viewport.height()) / 2.0;
    container.scroll_to_with_x_and_y(0.0, f64::from(container.scroll_top()) + offset);
}

fn window_selection_empty() -> bool {
    web_sys::window()
        .and_then(|w| w.get_selection().ok().flatten())
        .map(|s| s.to_string().length() == 0)
        .unwrap_or(true)
}

fn toggle_fullscreen(fullscreen: RwSignal<bool>) {
    let is_fs = web_sys::window()
        .and_then(|w| w.document())
        .map(|d| d.fullscreen_element().is_some())
        .unwrap_or(false);
    if is_fs {
        let _ = js_sys::eval("document.exitFullscreen&&document.exitFullscreen()");
        fullscreen.set(false);
    } else {
        let _ = js_sys::eval(
            "document.documentElement.requestFullscreen&&document.documentElement.requestFullscreen()",
        );
        fullscreen.set(true);
    }
}
