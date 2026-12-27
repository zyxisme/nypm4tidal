//! The TIDAL logins: the landing page with one card per login, the
//! device-code login and the Hi-Res (PKCE) login. The official OAuth login
//! only sends the browser to the server, which redirects on to TIDAL.

use crate::api;
use crate::components::Icon;
use crate::store::AppCtx;
use gloo_timers::future::TimeoutFuture;
use leptos::prelude::*;
use leptos::task::spawn_local;
use leptos_router::hooks::{use_navigate, use_query_map};

/// Render a login URL as an SVG data URL, matching upstream's
/// blue-on-transparent QRCode.toString() output.
fn make_qr_svg(url: &str) -> Option<String> {
    use qrcode::render::svg;
    let code = qrcode::QrCode::new(url.as_bytes()).ok()?;
    let svg_xml = code
        .render::<svg::Color>()
        .min_dimensions(192, 192)
        .dark_color(svg::Color("#335eea"))
        .light_color(svg::Color("#00000000"))
        .quiet_zone(false)
        .build();
    Some(format!(
        "data:image/svg+xml;utf8,{}",
        api::encode_component(&svg_xml)
    ))
}

/// The logo row every login page starts with.
#[component]
fn LoginHeader() -> impl IntoView {
    let text_only = expect_context::<AppCtx>().text_only;
    view! {
        <div class="section-1">
            <Show when=move || !text_only.get() fallback=|| "nypm4tidal">
                <img src="/img/logos/yesplaymusic.png" alt="" />
                <Icon name="x" />
                <img src="/img/logos/tidal.svg" alt="" />
            </Show>
        </div>
    }
}

/// Adopt the account the server reports after a login and go to the library.
fn login_done(
    ctx: &AppCtx,
    navigate: &impl Fn(&str, leptos_router::NavigateOptions),
    account: api::Account,
) {
    ctx.apply_account(account);
    ctx.toast("登录成功");
    navigate("/library", Default::default());
}

#[component]
pub fn LoginPage() -> impl IntoView {
    let ctx = use_context::<AppCtx>().expect("AppCtx");
    let navigate = use_navigate();
    let query = use_query_map();
    let active_card = RwSignal::new(0u8);
    let n1 = navigate.clone();
    let n2 = navigate.clone();
    // The official OAuth login needs an app configured on the server.
    let official_configured = Memo::new(move |_| {
        ctx.account
            .get()
            .map(|a| a.can_official_login)
            .unwrap_or(false)
    });
    let error = Memo::new(move |_| {
        query
            .get()
            .get("auth_error")
            .filter(|e| !e.is_empty())
            .unwrap_or_default()
    });
    view! {
        <div class="login">
            <LoginHeader />
            <div class="section-2">
                <div
                    class="card"
                    on:mouseenter=move |_| active_card.set(1)
                    on:mouseleave=move |_| active_card.set(0)
                    on:click=move |_| {
                        if official_configured.get_untracked() {
                            if let Some(window) = web_sys::window() {
                                let _ = window.location().set_href(api::OFFICIAL_LOGIN_PATH);
                            }
                        } else {
                            ctx.toast("服务器未配置 TIDAL 官方应用，暂不可用");
                        }
                    }
                >
                    <div class="container" class:active=move || active_card.get() == 1>
                        <div class="title-info">
                            <div class="title">"TIDAL 官方账号登录"</div>
                            <div class="info">
                                {move || if official_configured.get() {
                                    "通过 TIDAL 授权登录，可浏览、搜索与收藏"
                                } else {
                                    "服务器未配置官方应用，暂不可用"
                                }}
                            </div>
                        </div>
                        <Icon name="arrow-right" />
                    </div>
                </div>
                <div
                    class="card"
                    on:mouseenter=move |_| active_card.set(2)
                    on:mouseleave=move |_| active_card.set(0)
                    on:click=move |_| n1("/login/device", Default::default())
                >
                    <div class="container" class:active=move || active_card.get() == 2>
                        <div class="title-info">
                            <div class="title">"兼容播放登录"</div>
                            <div class="info">"设备码登录，可播放至无损音质"</div>
                        </div>
                        <Icon name="arrow-right" />
                    </div>
                </div>
                <div
                    class="card"
                    on:mouseenter=move |_| active_card.set(3)
                    on:mouseleave=move |_| active_card.set(0)
                    on:click=move |_| n2("/login/hires", Default::default())
                >
                    <div class="container" class:active=move || active_card.get() == 3>
                        <div class="title-info">
                            <div class="title">"Hi-Res 登录"</div>
                            <div class="info">"可播放 Hi-Res 无损音质"</div>
                        </div>
                        <Icon name="arrow-right" />
                    </div>
                </div>
            </div>
            <Show when=move || !error.get().is_empty()>
                <div class="notice">{move || format!("TIDAL 登录失败：{}", error.get())}</div>
            </Show>
        </div>
    }
}

/// The device-code login: TIDAL shows a code to enter, the page polls until
/// the user approved it.
#[component]
pub fn LoginDevicePage() -> impl IntoView {
    let ctx = use_context::<AppCtx>().expect("AppCtx");
    let navigate = use_navigate();
    let qr_image = RwSignal::new(String::new());
    let info = RwSignal::new("正在获取设备码…".to_string());
    let verify_url = RwSignal::new(String::new());
    let alive = RwSignal::new(true);
    on_cleanup(move || alive.set(false));

    let navigate_done = navigate.clone();
    spawn_local(async move {
        let login = match api::device_login_start().await {
            Ok(login) => login,
            Err(e) => {
                info.set(format!("获取设备码失败：{e}"));
                return;
            }
        };
        if alive.try_get_untracked() != Some(true) {
            return;
        }
        if !ctx.text_only.get_untracked() {
            qr_image.set(make_qr_svg(&login.verification_uri_complete).unwrap_or_default());
        }
        verify_url.set(login.verification_uri.clone());
        info.set(format!(
            "在 {} 输入代码 {}{}",
            login.verification_uri,
            login.user_code,
            if qr_image.with_untracked(String::is_empty) {
                ""
            } else {
                "，或用 TIDAL App 扫码"
            }
        ));
        let mut interval = (login.interval.max(1) as u32) * 1000;
        let expires_at = api::now_ms() + (login.expires_in.max(0) as u64) * 1000;
        let mut failures = 0u8;
        loop {
            TimeoutFuture::new(interval).await;
            if alive.try_get_untracked() != Some(true) {
                return;
            }
            if api::now_ms() >= expires_at {
                info.set("设备码已过期，请刷新页面重试".to_string());
                return;
            }
            let result = api::device_login_poll(&login.id).await;
            if alive.try_get_untracked() != Some(true) {
                return;
            }
            match result {
                Ok(api::DevicePoll::Pending { interval: next }) => {
                    if next > 0 {
                        interval = (next as u32) * 1000;
                    }
                }
                Ok(api::DevicePoll::SlowDown { interval: next }) => {
                    interval = ((next.max(1) as u32) + 1) * 1000;
                }
                Ok(api::DevicePoll::Expired) => {
                    info.set("设备码已过期，请刷新页面重试".to_string());
                    return;
                }
                Ok(api::DevicePoll::Denied { error }) => {
                    info.set(if error.is_empty() {
                        "授权已被拒绝".to_string()
                    } else {
                        format!("授权已被拒绝：{error}")
                    });
                    return;
                }
                Ok(api::DevicePoll::Done { account }) => {
                    info.set("登录成功".to_string());
                    login_done(&ctx, &navigate_done, *account);
                    return;
                }
                Err(e) => {
                    // A dropped request now and then is not the end of the login.
                    failures += 1;
                    if failures >= 5 {
                        info.set(format!("检查登录状态失败：{e}"));
                        return;
                    }
                }
            }
        }
    });

    let n_hires = navigate.clone();
    let n_other = navigate.clone();
    view! {
        <div class="login">
            <div class="login-container">
                <LoginHeader />
                <div class="title">"兼容播放登录"</div>
                <div class="section-2">
                    <Show when=move || !verify_url.with(String::is_empty)>
                        <a href=move || verify_url.get() target="_blank" rel="noreferrer">
                            <Show when=move || !qr_image.with(String::is_empty) fallback=|| "打开 TIDAL 验证页">
                                <div class="qr-code-container">
                                    <img src=move || qr_image.get() loading="lazy" alt="登录二维码" />
                                </div>
                            </Show>
                        </a>
                    </Show>
                    <div class="qr-code-info">{move || info.get()}</div>
                </div>
                <div class="other-login">
                    <a on:click=move |_| n_hires("/login/hires", Default::default())>"Hi-Res 登录"</a>
                    <span>"|"</span>
                    <a on:click=move |_| n_other("/login", Default::default())>"其他登录方式"</a>
                </div>
                <div class="notice">
                    "登录后，所有使用本 nypm4tidal 服务的浏览器共享同一个 TIDAL 账号。"
                    "登录凭据只保存在服务器的数据目录中。"
                </div>
            </div>
        </div>
    }
}

/// The Hi-Res login: TIDAL's login page is opened in another tab; once it
/// redirects, the address of that page is pasted back here.
#[component]
pub fn LoginHiresPage() -> impl IntoView {
    let ctx = use_context::<AppCtx>().expect("AppCtx");
    let navigate = use_navigate();
    let login_id = RwSignal::new(String::new());
    let login_url = RwSignal::new(String::new());
    let info = RwSignal::new("正在生成登录链接…".to_string());
    let pasted = RwSignal::new(String::new());
    let input_focus = RwSignal::new(false);
    let processing = RwSignal::new(false);

    spawn_local(async move {
        match api::hires_login_start().await {
            Ok(login) => {
                login_id.set(login.id);
                login_url.set(login.login_url);
                info.set("打开 TIDAL 登录页并登录后，把跳转到的地址粘贴到下方".to_string());
            }
            Err(e) => info.set(format!("生成登录链接失败：{e}")),
        }
    });

    let do_complete = {
        let ctx = ctx.clone();
        let navigate = navigate.clone();
        move || {
            if processing.get_untracked() {
                return;
            }
            let redirect_url = pasted.get_untracked();
            if redirect_url.trim().is_empty() {
                ctx.toast("请先粘贴登录后跳转到的地址");
                return;
            }
            processing.set(true);
            let ctx = ctx.clone();
            let navigate = navigate.clone();
            spawn_local(async move {
                match api::hires_login_complete(&login_id.get_untracked(), redirect_url.trim())
                    .await
                {
                    Ok(account) => login_done(&ctx, &navigate, account),
                    Err(e) => {
                        processing.set(false);
                        ctx.toast(format!("登录失败：{e}"));
                    }
                }
            });
        }
    };
    let do_complete_sv = StoredValue::new(do_complete);
    let n_device = navigate.clone();
    let n_other = navigate.clone();

    view! {
        <div class="login">
            <div class="login-container">
                <LoginHeader />
                <div class="title">"Hi-Res 登录"</div>
                <div class="section-2">
                    <div class="qr-code-info">{move || info.get()}</div>
                    <Show when=move || !login_url.with(|s| s.is_empty())>
                        <div class="confirm">
                            <a href=login_url.get_untracked() target="_blank" rel="noreferrer" style="display:block;">
                                <button>"打开 TIDAL 登录页"</button>
                            </a>
                        </div>
                    </Show>
                    <div class="input-box">
                        <div class="container" class:active=move || input_focus.get()>
                            <Icon name="login" />
                            <div class="inputs">
                                <input
                                    id="redirectUrl"
                                    placeholder=move || if input_focus.get() {
                                        ""
                                    } else {
                                        "粘贴跳转后的地址（以 https://tidal.com/android/login/auth 开头）"
                                    }
                                    prop:value=pasted
                                    on:input=move |ev| pasted.set(event_target_value(&ev))
                                    on:focus=move |_| input_focus.set(true)
                                    on:blur=move |_| input_focus.set(false)
                                    on:keydown=move |ev: web_sys::KeyboardEvent| {
                                        if ev.key() == "Enter" {
                                            do_complete_sv.with_value(|f| f());
                                        }
                                    }
                                />
                            </div>
                        </div>
                    </div>
                    <div class="confirm">
                        <Show
                            when=move || !processing.get()
                            fallback=|| view! {
                                <button class="loading" disabled=true>
                                    <span></span><span></span><span></span>
                                </button>
                            }
                        >
                            <button on:click=move |_| do_complete_sv.with_value(|f| f())>"完成登录"</button>
                        </Show>
                    </div>
                </div>
                <div class="other-login">
                    <a on:click=move |_| n_device("/login/device", Default::default())>"兼容播放登录"</a>
                    <span>"|"</span>
                    <a on:click=move |_| n_other("/login", Default::default())>"其他登录方式"</a>
                </div>
                <div class="notice">
                    "1. 点击“打开 TIDAL 登录页”，在 TIDAL 页面登录你的账号；"
                    <br />
                    "2. 登录后浏览器会跳转到一个以 https://tidal.com/android/login/auth 开头的地址，页面显示空白或错误属正常现象；"
                    <br />
                    "3. 复制地址栏中的完整地址，粘贴到上方后点击“完成登录”。"
                </div>
            </div>
        </div>
    }
}
