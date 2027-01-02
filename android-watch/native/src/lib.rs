//! In-process watch backend. No network listener and no embedded web assets.
#[allow(dead_code)] // HTTP browser redirects are not watch entry points.
#[path = "../../../crates/server/src/api.rs"]
mod api;
#[path = "../../../crates/server/src/lyrics.rs"]
mod lyrics;
#[path = "../../../crates/server/src/settings.rs"]
mod settings;

const VERSION: &str = env!("CARGO_PKG_VERSION");
use std::sync::Arc;

#[derive(Clone)]
pub struct AppState {
    pub client: Arc<tidal_api::TidalClient>,
    pub media: reqwest::Client,
    settings: Arc<settings::Store>,
    pub tls: bool,
}
use axum::{
    Router,
    body::{Body, to_bytes},
    http::Request,
    routing::{get, post},
};
use jni::{
    JNIEnv,
    objects::{JClass, JString},
    sys::{jboolean, jstring},
};
use serde_json::{Value, json};
use std::{path::PathBuf, sync::OnceLock};
use tokio::runtime::Runtime;
use tower::ServiceExt;

// Only dispatch private, in-process requests. In particular there is no SPA,
// socket, web callback or arbitrary media proxy exposed by this library.
fn routes(state: AppState) -> Router {
    Router::new()
        .route("/health", get(api::health))
        .route("/config", get(api::config))
        .route("/settings", get(api::settings).post(api::save_settings))
        .route("/account", get(api::account))
        .route("/auth/logout", post(api::auth_logout))
        .route("/auth/official/start", post(official_start))
        .route("/auth/official/complete", post(official_complete))
        .route("/auth/device/start", post(api::device_start))
        .route("/auth/device/poll", get(api::device_poll))
        .route("/auth/hires/start", post(api::hires_start))
        .route("/auth/hires/complete", post(api::hires_complete))
        .route("/search", get(api::search))
        .route("/track", get(api::track))
        .route("/tracks", get(api::tracks))
        .route("/track/radio", get(api::track_radio))
        .route("/track/mix", get(api::track_mix))
        .route("/album", get(api::album))
        .route("/artist", get(api::artist))
        .route("/artist/albums", get(api::artist_albums))
        .route("/artist/top-tracks", get(api::artist_top_tracks))
        .route("/artist/videos", get(api::artist_videos))
        .route("/artist/similar", get(api::artist_similar))
        .route("/artist/radio", get(api::artist_radio))
        .route("/playlist", get(api::playlist))
        .route("/playlist/items", get(api::playlist_items))
        .route("/playlist/create", post(api::playlist_create))
        .route("/playlist/delete", post(api::playlist_delete))
        .route("/playlist/tracks", post(api::playlist_add_tracks))
        .route("/playlist/tracks/remove", post(api::playlist_remove_tracks))
        .route("/mix", get(api::mix))
        .route("/mix/items", get(api::mix_items))
        .route("/mixes", get(api::mixes))
        .route("/page", get(api::page))
        .route("/page/data", get(api::page_data))
        .route("/explore/links", get(api::explore_links))
        .route("/lyric", get(api::lyric))
        .route("/video", get(api::video))
        .route("/video/url", get(api::video_url))
        .route("/playback", get(api::playback))
        .route("/liked/ids", get(api::liked_ids))
        .route("/liked", get(api::liked))
        .route("/like", post(api::set_liked))
        .route("/user/playlists", get(api::user_playlists))
        .fallback(api::not_found)
        .with_state(state)
}

// Optional public-client PKCE. No app secret and no inbound deep link:
// the watch user returns the browser redirect to the foreground form.
async fn official_start(
    axum::extract::State(state): axum::extract::State<AppState>,
) -> Result<axum::Json<Value>, axum::http::StatusCode> {
    let client = state.client;
    let redirect = client
        .config
        .redirect_uri
        .as_deref()
        .ok_or(axum::http::StatusCode::CONFLICT)?;
    let (url, _) = client
        .official_login_start(redirect)
        .map_err(|_| axum::http::StatusCode::BAD_REQUEST)?;
    Ok(axum::Json(json!({"loginUrl":url})))
}

fn callback<'a>(configured: &str, returned: &'a str) -> Option<&'a str> {
    let (base, query) = returned.split_once('?')?;
    (base == configured && !query.contains('#')).then_some(query)
}

async fn official_complete(
    axum::extract::State(state): axum::extract::State<AppState>,
    axum::Form(args): axum::Form<std::collections::HashMap<String, String>>,
) -> Result<axum::Json<Value>, axum::http::StatusCode> {
    let bad = axum::http::StatusCode::BAD_REQUEST;
    let client = state.client;
    let redirect = client.config.redirect_uri.as_deref().ok_or(bad)?;
    let query = callback(redirect, args.get("redirectUrl").ok_or(bad)?).ok_or(bad)?;
    let fields: std::collections::HashMap<_, _> =
        url::form_urlencoded::parse(query.as_bytes()).collect();
    client
        .official_login_callback(
            fields.get("code").ok_or(bad)?,
            fields.get("state").ok_or(bad)?,
        )
        .await
        .map_err(|_| axum::http::StatusCode::UNAUTHORIZED)?;
    Ok(axum::Json(json!({"ok":true})))
}

// The shared client returns same-origin web proxy paths. Resolve only its
// verified HTTPS media targets; never start an HTTP server on the watch.
fn direct(value: &mut Value) -> Option<()> {
    if value.is_null() {
        return Some(());
    }
    let (_, query) = value.as_str()?.split_once('?')?;
    let (_, target) = url::form_urlencoded::parse(query.as_bytes()).find(|(k, _)| k == "url")?;
    let parsed = url::Url::parse(&target).ok()?;
    if parsed.scheme() != "https" || !tidal_api::manifest::is_tidal_host(parsed.host_str()?) {
        return None;
    }
    *value = Value::String(target.into_owned());
    Some(())
}

struct Engine {
    runtime: Runtime,
    app: Router,
}

impl Engine {
    fn new(dir: PathBuf) -> Option<Self> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .max_blocking_threads(8)
            .enable_all()
            .build()
            .ok()?;
        let app = {
            let _entered = runtime.enter();
            let mut config = tidal_api::Config::from_env();
            config.data_dir = dir;
            if let Ok(bytes) = std::fs::read(config.data_dir.join("public-app"))
                && let Ok((app, redirect)) = serde_json::from_slice::<(String, String)>(&bytes)
                && !app.is_empty()
                && url::Url::parse(&redirect).is_ok()
                && !redirect.contains(['?', '#'])
            {
                config.client_id = app;
                config.client_secret.clear();
                config.redirect_uri = Some(redirect);
            }
            let client = Arc::new(tidal_api::TidalClient::new(config));
            let state = AppState {
                settings: Arc::new(settings::Store::new(&client.config.data_dir)),
                client,
                media: reqwest::Client::builder().build().ok()?,
                tls: false,
            };
            routes(state)
        };
        Some(Self { runtime, app })
    }

    fn query(&self, route: &str, args: &str, write: bool) -> Option<Value> {
        if route == "image" {
            return Some(json!({"url": shared::image_url(args, 320)}));
        }
        if !route
            .bytes()
            .all(|c| c.is_ascii_lowercase() || matches!(c, b'/' | b'-'))
        {
            return None;
        }
        let request = if write {
            Request::post(format!("/{route}"))
                .header("content-type", "application/x-www-form-urlencoded")
                .header("x-nypm4tidal", "1")
                .body(Body::from(args.to_owned()))
        } else {
            Request::get(format!("/{route}?{args}")).body(Body::empty())
        }
        .ok()?;
        self.runtime.block_on(async {
            let response = self.app.clone().oneshot(request).await.ok()?;
            if !response.status().is_success() {
                return Some(json!({"failure":response.status().as_u16()}));
            }
            let data = to_bytes(response.into_body(), 8 * 1024 * 1024).await.ok()?;
            if route == "lyric" {
                let lyrics: shared::LyricPayload = serde_json::from_slice(&data).ok()?;
                let lines: Vec<_> = lyrics.lines().into_iter().map(|line| {
                    json!({"time":line.time_ms,"text":line.content,"translation":line.translation,"romaji":line.romaji})
                }).collect();
                return Some(json!({"lines": lines}));
            }
            let mut result: Value = serde_json::from_slice(&data).ok()?;
            if matches!(route, "playback" | "video/url") {
                direct(&mut result["url"])?;
                if route == "playback" {
                    direct(&mut result["init"])?;
                    if let Some(segments) = result["segments"].as_array_mut() {
                        for segment in segments { direct(&mut segment["url"])?; }
                    }
                }
            }
            Some(match result {
                Value::Array(items) => json!({"items":items}),
                Value::Object(_) => result,
                _ => json!({"ok":true}),
            })
        })
    }
}

static CORE: OnceLock<Option<Engine>> = OnceLock::new();

#[unsafe(no_mangle)]
pub extern "system" fn Java_music_nypm_watch_Core_invoke(
    mut env: JNIEnv,
    _class: JClass,
    dir: JString,
    route: JString,
    args: JString,
    write: jboolean,
) -> jstring {
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let dir: String = env.get_string(&dir).ok()?.into();
        let route: String = env.get_string(&route).ok()?.into();
        let args: String = env.get_string(&args).ok()?.into();
        let engine = CORE.get_or_init(|| Engine::new(dir.into())).as_ref()?;
        engine.query(&route, &args, write != 0)
    }))
    .ok()
    .flatten();
    result
        .and_then(|value| env.new_string(value.to_string()).ok())
        .map_or(std::ptr::null_mut(), |s| s.into_raw())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dispatch_is_local_and_method_checked() {
        let dir = std::env::temp_dir().join(format!("watch-test-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let engine = Engine::new(dir.clone()).unwrap();
        assert_eq!(engine.query("health", "", false).unwrap()["status"], "ok");
        assert!(engine.query("settings", "", false).unwrap()["settings"].is_object());
        assert_eq!(
            engine.query("auth/device/start", "", false).unwrap()["failure"],
            405
        );
        assert!(engine.query("playlist/delete?", "", true).is_none());
        assert_eq!(engine.query("media", "", false).unwrap()["failure"], 404);
        drop(engine);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
