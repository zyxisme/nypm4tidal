use crate::components::Icon;
use crate::store::AppCtx;
use leptos::prelude::*;
use leptos::task::spawn_local;
use leptos_router::components::A;
use leptos_router::hooks::use_navigate;

/// The audio qualities the user can choose from: value, name and meaning.
const QUALITIES: [(&str, &str, &str); 4] = [
    ("low", "标准", "AAC 96kbps"),
    ("high", "较高", "AAC 320kbps"),
    ("lossless", "无损", "FLAC 16bit / 44.1kHz"),
    ("hires", "Hi-Res", "FLAC 24bit · 需要 Hi-Res 登录"),
];

/// Download summary for the settings page: size / count, in-flight progress
/// and a link to the full download manager page.
#[component]
fn DownloadsPanel(ctx: AppCtx) -> impl IntoView {
    let downloads = RwSignal::new(Vec::<i64>::new());
    let total_bytes = RwSignal::new(0u64);

    // Reload whenever the download index changes (initial load + after each
    // completed / removed download).
    Effect::new({
        let ctx = ctx.clone();
        move |_| {
            ctx.downloaded_ids.get();
            spawn_local(async move {
                match crate::cache::list_downloads().await {
                    Ok(list) => {
                        let audio_bytes = list.iter().map(|m| m.size).sum();
                        downloads.try_set(list.into_iter().map(|m| m.id).collect());
                        let usage = crate::cache::storage_usage(audio_bytes)
                            .await
                            .unwrap_or(audio_bytes);
                        total_bytes.try_set(usage);
                    }
                    Err(e) => ctx.toast(format!("读取下载列表失败：{e}")),
                }
            });
        }
    });

    let clear_all = {
        let ctx = ctx.clone();
        move |_| {
            let confirmed = web_sys::window()
                .and_then(|w| {
                    w.confirm_with_message("停止所有下载并删除本机所有已下载歌曲？")
                        .ok()
                })
                .unwrap_or(false);
            if confirmed {
                crate::downloads::clear_downloads(&ctx);
            }
        }
    };

    view! {
        <div class="item lyric-backfill">
            <div class="left">
                <div class="title">"已下载歌曲的歌词"</div>
                <div class="description">"下载和补下都会查询全部歌词源，向第三方发送歌名和歌手名。补下只查缺失的来源，不重新下载音频。"</div>
            </div>
            <div class="right">
                <button
                    disabled=move || downloads.with(Vec::is_empty) || ctx.lyric_backfill.get().is_some()
                    on:click=move |_| crate::downloads::backfill_lyrics(ctx, downloads.get_untracked())
                >
                    {move || match ctx.lyric_backfill.get() {
                        Some((done, total)) => format!("补下中 {done}/{total}"),
                        None => "一键补下歌词".to_string(),
                    }}
                </button>
            </div>
        </div>
        <div class="downloads-panel">
            <div class="downloads-summary">
                <span>
                    {move || format!("已下载 {} 首 · {}", downloads.with(Vec::len), crate::cache::human_bytes(total_bytes.get()))}
                    {move || crate::downloads::queue_label(&ctx)}
                </span>
                <span class="buttons">
                    <Show when=move || !downloads.with(Vec::is_empty)>
                        <A href="/downloads">"管理"</A>
                    </Show>
                    <Show when=move || !downloads.with(Vec::is_empty) || !ctx.download_tasks.with(Vec::is_empty) || ctx.download_queue.with(|q| !q.is_empty())>
                        <button on:click=clear_all>"清空下载"</button>
                    </Show>
                </span>
            </div>
            <Show when=move || !ctx.download_tasks.get().is_empty()>
                <div class="downloads-active">
                    {move || ctx.download_tasks.get().into_iter().map(|task| {
                        let failed = task.error.is_some();
                        let name = task.name.clone();
                        let progress_text = task.progress_text();
                        let error = task.error.clone().unwrap_or_default();
                        let progress = task.progress;
                        let song_id = task.song_id;
                        let ctx_row = ctx.clone();
                        view! {
                            <div class="download-task" class:failed=failed>
                                <div class="info">
                                    <div class="name">{name}</div>
                                    <div class="artist">
                                        <Show when=move || failed fallback=move || view! { {progress_text.clone()} }>
                                            <span class="error-text">{error.clone()}</span>
                                        </Show>
                                    </div>
                                    <Show when=move || !failed>
                                        <div class="bar"><div class="fill" style=format!("width:{progress}%")></div></div>
                                    </Show>
                                </div>
                                <div class="row-actions">
                                    <Show when=move || failed>
                                        <button title="重试" on:click=move |_| crate::downloads::retry_download(&ctx_row, song_id)>
                                            <Icon name="refresh" />
                                        </button>
                                    </Show>
                                    <button title=move || if failed { "移除" } else { "取消下载" } on:click=move |_| crate::downloads::cancel_download(&ctx_row, song_id)>
                                        <Icon name="x" text=if failed { "移除" } else { "取消" } />
                                    </button>
                                </div>
                            </div>
                        }
                    }).collect_view()}
                </div>
            </Show>
        </div>
    }
}

/// One TIDAL login: what it does, whether it exists, and how to add or
/// remove it.
#[component]
fn LoginRow(
    ctx: AppCtx,
    kind: &'static str,
    title: &'static str,
    description: &'static str,
    login_path: &'static str,
) -> impl IntoView {
    let navigate = use_navigate();
    view! {
        <div class="item">
            <div class="left">
                <div class="title">{title}</div>
                <div class="description">{description}</div>
            </div>
            <div class="right">
                {move || match ctx.account.get() {
                    None => view! { <span></span> }.into_any(),
                    Some(account) if account.has_login(kind) => {
                        let ctx_logout = ctx;
                        view! {
                            <button on:click=move |_| {
                                let confirmed = web_sys::window()
                                    .and_then(|w| w.confirm_with_message("确定要退出这个登录吗？").ok())
                                    .unwrap_or(false);
                                if confirmed {
                                    ctx_logout.logout(Some(kind));
                                }
                            }>"登出"</button>
                        }.into_any()
                    }
                    Some(account) if kind == "official" && !account.can_official_login => {
                        view! { <span>"未配置"</span> }.into_any()
                    }
                    Some(_) => {
                        let navigate = navigate.clone();
                        view! {
                            <button on:click=move |_| navigate(login_path, Default::default())>"登录"</button>
                        }.into_any()
                    }
                }}
            </div>
        </div>
    }
}

/// TIDAL subscription name as the user card shows it.
fn subscription_label(account: Option<&crate::api::Account>) -> String {
    account
        .and_then(|account| account.user.as_ref())
        .and_then(|user| user.subscription.as_ref())
        .and_then(|subscription| subscription.kind.as_deref())
        .map(|kind| match kind {
            "HIFI_PLUS" => "TIDAL HiFi Plus".to_string(),
            "HIFI" => "TIDAL HiFi".to_string(),
            "FREE_TRIAL" => "TIDAL 免费试用".to_string(),
            other => format!("TIDAL {other}"),
        })
        .unwrap_or_else(|| "TIDAL".to_string())
}

#[component]
fn LyricPriorityList() -> impl IntoView {
    let settings = expect_context::<AppCtx>().settings;
    let order = Memo::new(move |_| settings.with(|s| s.lyric_source_priority));
    let len = shared::LyricSource::PROVIDERS.len();
    view! {
        <div class="item lyric-priority">
            <div class="left">
                <div class="title">"歌词源优先级"</div>
                <div class="description">"从上到下依次查找，找到歌词后停止。离线时只查找已下载的版本。"</div>
            </div>
            <ol aria-label="歌词源优先级">
                {(0..len).map(|i| {
                    let source = move || order.get()[i];
                    view! {
                        <li data-source=move || source().key()>
                            <span class="priority-number">{i + 1}</span>
                            <span>{move || source().label()}</span>
                            <button class="move-up" title="上移" disabled=i == 0
                                aria-label=move || format!("上移{}", source().label())
                                on:click=move |_| settings.update(|s| s.lyric_source_priority.swap(i, i - 1))
                            >"↑"</button>
                            <button class="move-down" title="下移" disabled=i + 1 == len
                                aria-label=move || format!("下移{}", source().label())
                                on:click=move |_| settings.update(|s| s.lyric_source_priority.swap(i, i + 1))
                            >"↓"</button>
                        </li>
                    }
                }).collect_view()}
            </ol>
        </div>
    }
}

#[component]
pub fn SettingsPage() -> impl IntoView {
    let app = use_context::<AppCtx>().expect("AppCtx");
    let settings = app.settings;
    let user = app.user;
    let text_only = app.text_only;
    let ctx_sv = StoredValue::new(app);
    let navigate = use_navigate();

    let appearance_change = move |ev| settings.update(|s| s.appearance = event_target_value(&ev));
    let theme_change = move |ev| settings.update(|s| s.theme_color = event_target_value(&ev));
    let lang_change = move |ev| settings.update(|s| s.lang = event_target_value(&ev));
    let quality_change = move |ev| settings.update(|s| s.music_quality = event_target_value(&ev));
    let download_quality_change =
        move |ev| settings.update(|s| s.download_quality = event_target_value(&ev));
    let lyrics_bg_change =
        move |ev| settings.update(|s| s.lyrics_background = event_target_value(&ev));
    let font_change = move |ev| {
        settings.update(|s| s.lyric_font_size = event_target_value(&ev).parse().unwrap_or(28));
    };
    let playback_target_change =
        move |ev| settings.update(|s| s.playback_target = event_target_value(&ev));
    let playback_proxy_change = move |ev| {
        let input = event_target::<web_sys::HtmlInputElement>(&ev);
        let value = input.value();
        let value = value.trim().trim_end_matches('/');
        if !value.is_empty() && !shared::preferences::valid_playback_proxy(value) {
            input.set_value(&settings.with_untracked(|s| s.playback_proxy_url.clone()));
            app.toast("请输入不含凭据、查询参数或片段的 HTTP(S) 代理地址");
            return;
        }
        settings.update(|s| s.playback_proxy_url = value.to_string());
    };
    let playback_key_change = move |ev| {
        let input = event_target::<web_sys::HtmlInputElement>(&ev);
        let endpoint = settings.with_untracked(|s| s.playback_proxy_url.clone());
        if endpoint.is_empty() {
            app.toast("请先填写代理地址");
        } else {
            crate::remote::set_key(&endpoint, input.value());
            app.toast("已更新当前页面的代理控制密钥");
        }
        input.set_value("");
    };
    view! {
        <div class="settings-page">
            <div class="container">
                {move || user.get().map(|user| {
                    let avatar = user.avatar(512);
                    let nickname = user.nickname.clone();
                    let plan = subscription_label(app.account.get().as_ref());
                    let nav_logout = navigate.clone();
                    view! {
                        <div class="user">
                            <div class="left">
                                <img class="avatar" src=app.artwork(avatar) on:error=crate::util::avatar_error loading="lazy" alt="" />
                                <div class="info">
                                    <div class="nickname">{nickname}</div>
                                    <div class="extra-info">
                                        <span class="text">{plan}</span>
                                    </div>
                                </div>
                            </div>
                            <div class="right">
                                <button on:click=move |_| {
                                    let confirmed = web_sys::window()
                                        .and_then(|w| w.confirm_with_message("确定要退出全部登录吗？").ok())
                                        .unwrap_or(false);
                                    if confirmed {
                                        ctx_sv.with_value(|ctx| ctx.logout(None));
                                        nav_logout("/", Default::default());
                                    }
                                }>
                                    <Icon name="logout" />"登出"
                                </button>
                            </div>
                        </div>
                    }
                })}

                <h3>"TIDAL 账号"</h3>
                <div class="item">
                    <div class="left"><div class="title">"当前状态"</div></div>
                    <div class="right">
                        {move || {
                            let account = app.account.get();
                            let text = match account {
                                None => "正在获取…".to_string(),
                                Some(account) if !account.logged_in => "未登录".to_string(),
                                Some(account) if account.can_play => "已登录 · 可以播放".to_string(),
                                Some(_) => "已登录 · 需要兼容播放或 Hi-Res 登录才能播放".to_string(),
                            };
                            view! { <span>{text}</span> }.into_any()
                        }}
                    </div>
                </div>
                {move || {
                    let ctx_rows = ctx_sv.with_value(|ctx| *ctx);
                    view! {
                        <>
                            <LoginRow
                                ctx=ctx_rows
                                kind="official"
                                title="TIDAL 官方账号登录"
                                description="浏览、搜索与收藏；服务器需配置官方应用"
                                login_path="/login"
                            />
                            <LoginRow
                                ctx=ctx_rows
                                kind="device"
                                title="兼容播放登录"
                                description="设备码登录，可播放至无损音质"
                                login_path="/login/device"
                            />
                            <LoginRow
                                ctx=ctx_rows
                                kind="hires"
                                title="Hi-Res 登录"
                                description="可播放 Hi-Res 无损音质"
                                login_path="/login/hires"
                            />
                        </>
                    }.into_any()
                }}

                <div class="item">
                    <div class="left"><div class="title">"语言"</div></div>
                    <div class="right">
                        <select
                            prop:value=move || settings.get().lang
                            on:change=lang_change
                        >
                            <option value="en">{move || if text_only.get() { "English" } else { "🇬🇧 English" }}</option>
                            <option value="tr">{move || if text_only.get() { "Türkçe" } else { "🇹🇷 Türkçe" }}</option>
                            <option value="zh-CN">{move || if text_only.get() { "简体中文" } else { "🇨🇳 简体中文" }}</option>
                            <option value="zh-TW">"繁體中文"</option>
                        </select>
                    </div>
                </div>

                <div class="item">
                    <div class="left"><div class="title">"外观"</div></div>
                    <div class="right">
                        <select
                            aria-label="外观"
                            prop:value=move || settings.get().appearance
                            on:change=appearance_change
                        >
                            <option value="auto">"自动"</option>
                            <option value="light">{move || if text_only.get() { "浅色" } else { "🌞 浅色" }}</option>
                            <option value="dark">{move || if text_only.get() { "深色" } else { "🌚 深色" }}</option>
                            <option value="text-light">"纯文字 · 白底黑字"</option>
                            <option value="text-dark">"纯文字 · 黑底白字"</option>
                        </select>
                    </div>
                </div>

                <div class="item graphics-only">
                    <div class="left"><div class="title">"主题颜色"</div></div>
                    <div class="right">
                        <select
                            prop:value=move || settings.get().theme_color
                            on:change=theme_change
                        >
                            <option value="default">"原始颜色"</option>
                            <option value="sunset">"日落渐变"</option>
                            <option value="ocean">"海洋渐变"</option>
                            <option value="forest">"森林渐变"</option>
                        </select>
                    </div>
                </div>

                <div class="item">
                    <div class="left"><div class="title">"音质选择"</div></div>
                    <div class="right">
                        <select
                            prop:value=move || settings.get().music_quality
                            on:change=quality_change
                        >
                            {QUALITIES.iter().map(|(value, name, detail)| {
                                view! { <option value=*value>{format!("{name} - {detail}")}</option> }
                            }).collect_view()}
                        </select>
                    </div>
                </div>

                <h3>"播放设备"</h3>
                <div class="item">
                    <div class="left">
                        <div class="title">"播放位置"</div>
                        <div class="description">"选择浏览器本地播放，或让 LuCI Rust 代理在树莓派上通过 MPD / 蓝牙播放。"</div>
                    </div>
                    <div class="right">
                        <select
                            aria-label="播放位置"
                            prop:value=move || settings.get().playback_target
                            on:change=playback_target_change
                        >
                            <option value="browser">"当前浏览器"</option>
                            <option value="proxy">"LuCI 播放代理"</option>
                        </select>
                    </div>
                </div>
                <div class="item">
                    <div class="left">
                        <div class="title">"LuCI 代理地址"</div>
                    <div class="description">"填写浏览器可访问的代理地址。代理仅播放在线单文件音源，从已下载页面播放仍使用本机。"</div>
                    </div>
                    <div class="right">
                        <input
                            aria-label="LuCI 代理地址"
                            prop:value=move || settings.get().playback_proxy_url
                        on:change=playback_proxy_change
                        type="url" autocomplete="off"
                    />
                </div>
            </div>
            <div class="item">
                <div class="left">
                    <div class="title">"代理控制密钥"</div>
                    <div class="description">"仅在当前页面使用，不随设置保存。刷新页面后需重新输入。"</div>
                </div>
                <div class="right">
                    <input aria-label="代理控制密钥" type="password" autocomplete="off"
                        on:change=playback_key_change />
                </div>
            </div>

            <h3>"歌词"</h3>
                <LyricPriorityList />
                <div class="item">
                    <div class="left"><div class="title">"显示歌词翻译"</div></div>
                    <div class="right">
                        <div class="toggle">
                            <input id="show-lyrics-translation" aria-label="显示歌词翻译" type="checkbox"
                                prop:checked=move || settings.with(|s| s.show_lyrics_translation)
                                on:change=move |ev| settings.update(|s| s.show_lyrics_translation = event_target_checked(&ev))
                            />
                            <label for="show-lyrics-translation"></label>
                        </div>
                    </div>
                </div>
                <div class="item">
                    <div class="left"><div class="title">"显示日语注音（罗马音）"</div></div>
                    <div class="right">
                        <div class="toggle">
                            <input id="show-lyrics-romaji" aria-label="显示日语注音" type="checkbox"
                                prop:checked=move || settings.with(|s| s.show_lyrics_romaji)
                                on:change=move |ev| settings.update(|s| s.show_lyrics_romaji = event_target_checked(&ev))
                            />
                            <label for="show-lyrics-romaji"></label>
                        </div>
                    </div>
                </div>
                <div class="item graphics-only">
                    <div class="left"><div class="title">"显示歌词背景"</div></div>
                    <div class="right">
                        <select
                            prop:value=move || settings.get().lyrics_background
                            on:change=lyrics_bg_change
                        >
                            <option value="off">"关闭"</option>
                            <option value="on">"打开"</option>
                            <option value="blur">"模糊封面"</option>
                            <option value="dynamic">"动态（GPU 占用较高）"</option>
                        </select>
                    </div>
                </div>
                <div class="item">
                    <div class="left"><div class="title">"显示当前时间"</div></div>
                    <div class="right">
                        <div class="toggle">
                            <input
                                id="show-lyrics-time"
                                type="checkbox"
                                prop:checked=move || settings.get().show_lyrics_time
                                on:change=move |ev| settings.update(|s| s.show_lyrics_time = event_target_checked(&ev))
                            />
                            <label for="show-lyrics-time"></label>
                        </div>
                    </div>
                </div>
                <div class="item">
                    <div class="left"><div class="title">"歌词字体大小"</div></div>
                    <div class="right">
                        <select
                            prop:value=move || settings.get().lyric_font_size.to_string()
                            on:change=font_change
                        >
                            <option value="16">"小 - 16px"</option>
                            <option value="22">"中 - 22px"</option>
                            <option value="28">"大（默认） - 28px"</option>
                            <option value="36">"超大 - 36px"</option>
                        </select>
                    </div>
                </div>

                <h3>"其他"</h3>
                <div class="item">
                    <div class="left"><div class="title">"歌曲显示版本信息"</div></div>
                    <div class="right">
                        <div class="toggle">
                            <input
                                id="sub-title-default"
                                type="checkbox"
                                prop:checked=move || settings.get().sub_title_default
                                on:change=move |ev| settings.update(|s| s.sub_title_default = event_target_checked(&ev))
                            />
                            <label for="sub-title-default"></label>
                        </div>
                    </div>
                </div>
                <div class="item">
                    <div class="left"><div class="title">"启用倒序播放功能 (实验性功能)"</div></div>
                    <div class="right">
                        <div class="toggle">
                            <input
                                id="enable-reversed-mode"
                                type="checkbox"
                                prop:checked=move || settings.get().enable_reversed_mode
                                on:change=move |ev| {
                                    let checked = event_target_checked(&ev);
                                    settings.update(|s| s.enable_reversed_mode = checked);
                                    if !checked {
                                        app.player.update(|p| p.reversed = false);
                                    }
                                }
                            />
                            <label for="enable-reversed-mode"></label>
                        </div>
                    </div>
                </div>
                <div class="item graphics-only">
                    <div class="left"><div class="title" style="transform: scaleX(-1);">"🐈️ 🏳️‍🌈"</div></div>
                    <div class="right">
                        <div class="toggle">
                            <input
                                id="nyancat-style"
                                type="checkbox"
                                prop:checked=move || settings.get().nyancat_style
                                on:change=move |ev| settings.update(|s| s.nyancat_style = event_target_checked(&ev))
                            />
                            <label for="nyancat-style"></label>
                        </div>
                    </div>
                </div>

                <h3>"下载"</h3>
                <div class="item">
                    <div class="left"><div class="title">"下载默认音质"</div></div>
                    <div class="right">
                        <select
                            prop:value=move || settings.get().download_quality
                            on:change=download_quality_change
                        >
                            {QUALITIES.iter().map(|(value, name, detail)| {
                                view! { <option value=*value>{format!("{name} - {detail}")}</option> }
                            }).collect_view()}
                        </select>
                    </div>
                </div>
                <div class="item">
                    <div class="left"><div class="title">"同时下载歌曲数"</div></div>
                    <div class="right">
                        <select
                            id="download-concurrency"
                            prop:value=move || settings.with(|s| s.download_concurrency.to_string())
                            on:change=move |ev| {
                                if let Ok(limit @ 1..=shared::preferences::MAX_DOWNLOAD_CONCURRENCY) = event_target_value(&ev).parse() {
                                    settings.update(|s| s.download_concurrency = limit);
                                }
                            }
                        >
                            {(1..=shared::preferences::MAX_DOWNLOAD_CONCURRENCY).map(|n| {
                                view! { <option value=n.to_string()>{format!("{n} 首")}</option> }
                            }).collect_view()}
                        </select>
                    </div>
                </div>
                <div class="item">
                    <div class="left">
                        <div class="title">"优先播放已下载的歌曲"</div>
                    </div>
                    <div class="right">
                        <div class="toggle">
                            <input
                                id="cache-enabled"
                                type="checkbox"
                                prop:checked=move || settings.get().cache_enabled
                                on:change=move |ev| settings.update(|s| s.cache_enabled = event_target_checked(&ev))
                            />
                            <label for="cache-enabled"></label>
                        </div>
                    </div>
                </div>
                {move || {
                    let ctx_dl = ctx_sv.with_value(|ctx| *ctx);
                    view! { <DownloadsPanel ctx=ctx_dl /> }.into_any()
                }}

                <div class="footer">
                    <p class="author">"MADE BY "<a href="http://github.com/qier222" target="_blank" rel="noreferrer">"QIER222"</a></p>
                    <p class="version">{format!("nypm4tidal v{}", env!("CARGO_PKG_VERSION"))}</p>
                </div>
            </div>
        </div>
    }
}
