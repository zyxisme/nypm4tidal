//! HTTP API of nypm4tidal: static frontend, `/api/*` routes over
//! [`tidal_api`], and the media / HLS proxies.

mod api;
mod lyrics;
mod proxy;
mod settings;
mod tls;

#[cfg(test)]
mod settings_tests;

use axum::{
    Router,
    extract::State,
    routing::{any, get, post},
};
use clap::Parser;
use rust_embed::RustEmbed;
use std::net::SocketAddr;
use std::sync::Arc;

#[derive(RustEmbed)]
#[folder = "$CARGO_MANIFEST_DIR/../web/dist"]
struct Assets;

/// Version embedded at compile time from NYPMTIDAL_VERSION or the git tag.
pub(crate) const VERSION: &str = env!("NYPMTIDAL_VERSION");

#[derive(Parser, Debug, Clone)]
#[command(
    name = "nypm4tidal",
    version = VERSION,
    about = "nypm4tidal — TIDAL music client (Rust)"
)]
struct Args {
    /// Listen port
    #[arg(short = 'p', long, env = "NYPMTIDAL_PORT", default_value_t = default_port())]
    port: u16,
    /// Listen host (only expose the shared account on a trusted network)
    #[arg(long, env = "NYPMTIDAL_HOST", default_value = "127.0.0.1")]
    host: String,
    /// Directory for persisted TIDAL logins, preferences and playback state
    #[arg(long, env = "NYPMTIDAL_DATA_DIR", default_value = "./data")]
    data_dir: String,
    /// Serve frontend from this directory instead of embedded assets (dev only)
    #[arg(long, env = "NYPMTIDAL_DIST_DIR")]
    dist_dir: Option<String>,
    /// TLS certificate chain file in PEM format (enables native HTTPS)
    #[arg(long, env = "NYPMTIDAL_TLS_CERT")]
    tls_cert: Option<String>,
    /// TLS private key file in PEM format (required with --tls-cert)
    #[arg(long, env = "NYPMTIDAL_TLS_KEY")]
    tls_key: Option<String>,
}

fn default_port() -> u16 {
    std::env::var("PORT")
        .ok()
        .and_then(|port| port.parse().ok())
        .unwrap_or(3000)
}

#[derive(Clone)]
pub struct AppState {
    pub client: Arc<tidal_api::TidalClient>,
    settings: Arc<settings::Store>,
    /// Client for the media proxies: redirects are followed by hand so that
    /// every hop can be checked.
    pub media: reqwest::Client,
    /// Whether the server itself speaks HTTPS (decides the OAuth redirect URI).
    pub tls: bool,
    dist_dir: Option<Arc<std::path::PathBuf>>,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "info,reqwest=warn".into()),
        )
        .init();
    let args = Args::parse();
    let tls_config = match (&args.tls_cert, &args.tls_key) {
        (Some(cert), Some(key)) => Some(tls::load_server_config(
            std::path::Path::new(cert),
            std::path::Path::new(key),
        )?),
        (None, None) => None,
        _ => anyhow::bail!("--tls-cert 与 --tls-key 必须同时提供"),
    };
    let mut config = tidal_api::Config::from_env();
    config.data_dir = std::path::PathBuf::from(&args.data_dir);
    let client = Arc::new(tidal_api::TidalClient::new(config));
    let media = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        // Bound stalled headers and individual reads (including buffered HLS),
        // not the total lifetime of an active stream or download.
        .connect_timeout(std::time::Duration::from_secs(10))
        .read_timeout(std::time::Duration::from_secs(45))
        .build()
        .map_err(|e| anyhow::anyhow!("media client: {e}"))?;
    let state = AppState {
        client: client.clone(),
        settings: Arc::new(settings::Store::new(&client.config.data_dir)),
        media,
        tls: tls_config.is_some(),
        dist_dir: args.dist_dir.map(|d| Arc::new(std::path::PathBuf::from(d))),
    };

    // Warm up the anonymous catalog token so the first page load is fast.
    tokio::spawn(async move {
        if let Err(err) = client.warm_up().await {
            tracing::warn!("TIDAL 匿名令牌获取失败：{}", err.message);
        }
    });

    let app = build_router(state);

    let addr: SocketAddr = format!("{}:{}", args.host, args.port).parse()?;
    let listener = tokio::net::TcpListener::bind(addr).await?;
    let scheme = if tls_config.is_some() {
        "https"
    } else {
        "http"
    };
    tracing::info!("nypm4tidal 已启动: {scheme}://{addr}");
    if let Some(config) = tls_config {
        let listener = tls::TlsListener::new(listener, config);
        axum::serve(listener, app)
            .with_graceful_shutdown(shutdown_signal())
            .await?;
    } else {
        axum::serve(listener, app)
            .with_graceful_shutdown(shutdown_signal())
            .await?;
    }
    Ok(())
}

async fn shutdown_signal() {
    let _ = tokio::signal::ctrl_c().await;
}

fn build_router(state: AppState) -> Router {
    Router::new()
        .route("/api/health", get(api::health))
        .route("/api/config", get(api::config))
        .route("/api/settings", get(api::settings).post(api::save_settings))
        .route("/api/account", get(api::account))
        .route("/api/auth/login", get(api::auth_login))
        .route("/api/auth/callback", get(api::auth_callback))
        .route("/api/auth/logout", post(api::auth_logout))
        .route("/api/auth/device/start", post(api::device_start))
        .route("/api/auth/device/poll", get(api::device_poll))
        .route("/api/auth/hires/start", post(api::hires_start))
        .route("/api/auth/hires/complete", post(api::hires_complete))
        .route("/api/search", get(api::search))
        .route("/api/track", get(api::track))
        .route("/api/tracks", get(api::tracks))
        .route("/api/track/radio", get(api::track_radio))
        .route("/api/track/mix", get(api::track_mix))
        .route("/api/album", get(api::album))
        .route("/api/artist", get(api::artist))
        .route("/api/artist/albums", get(api::artist_albums))
        .route("/api/artist/top-tracks", get(api::artist_top_tracks))
        .route("/api/artist/videos", get(api::artist_videos))
        .route("/api/artist/similar", get(api::artist_similar))
        .route("/api/artist/radio", get(api::artist_radio))
        .route("/api/playlist", get(api::playlist))
        .route("/api/playlist/items", get(api::playlist_items))
        .route("/api/playlist/create", post(api::playlist_create))
        .route("/api/playlist/delete", post(api::playlist_delete))
        .route("/api/playlist/tracks", post(api::playlist_add_tracks))
        .route(
            "/api/playlist/tracks/remove",
            post(api::playlist_remove_tracks),
        )
        .route("/api/mix", get(api::mix))
        .route("/api/mix/items", get(api::mix_items))
        .route("/api/mixes", get(api::mixes))
        .route("/api/page", get(api::page))
        .route("/api/page/data", get(api::page_data))
        .route("/api/explore/links", get(api::explore_links))
        .route("/api/lyric", get(api::lyric))
        .route("/api/video", get(api::video))
        .route("/api/video/url", get(api::video_url))
        .route("/api/video/hls", any(proxy::hls))
        .route("/api/playback", get(api::playback))
        .route("/api/media", any(proxy::media))
        .route("/api/liked/ids", get(api::liked_ids))
        .route("/api/liked", get(api::liked))
        .route("/api/like", post(api::set_liked))
        .route("/api/user/playlists", get(api::user_playlists))
        .route("/api", any(api::not_found))
        .route("/api/{*path}", any(api::not_found))
        .fallback(spa_entry)
        .with_state(state)
}

fn read_asset(state: &AppState, path: &str) -> Option<(Vec<u8>, String)> {
    let clean = path.trim_start_matches('/');
    let clean = if clean.is_empty() {
        "index.html"
    } else {
        clean
    };
    if let Some(dir) = &state.dist_dir {
        let file = dir.join(clean);
        if file.is_file() {
            let bytes = std::fs::read(&file).ok()?;
            let mime = mime_guess::from_path(&file)
                .first_or_octet_stream()
                .to_string();
            return Some((bytes, mime));
        }
        return None;
    }
    let asset = Assets::get(clean)?;
    let mime = mime_guess::from_path(clean)
        .first_or_octet_stream()
        .to_string();
    Some((asset.data.into_owned(), mime))
}

async fn spa_entry(
    State(state): State<AppState>,
    uri: axum::http::Uri,
) -> axum::response::Response {
    use axum::body::Body;
    use axum::http::{StatusCode, header};
    let path = uri.path().to_string();
    // Serve existing static asset if present.
    if let Some((bytes, mime)) = read_asset(&state, &path) {
        // Only content-versioned URLs may be cached immutably. Unversioned
        // WASM must be revalidated, otherwise an upgrade can mix old WASM with
        // the new JS glue.
        let current_wasm = path == "/nypm4tidal_bg.wasm"
            && uri
                .query()
                .and_then(|q| q.strip_prefix("v="))
                .is_some_and(|v| {
                    v.len() == 16
                        && v.bytes().all(|b| b.is_ascii_hexdigit())
                        && read_asset(&state, "/index.html").is_some_and(|(html, _)| {
                            String::from_utf8_lossy(&html)
                                .contains(&format!("'/nypm4tidal.js?v={v}'"))
                        })
                });
        let cache = if path.starts_with("/assets/") || current_wasm {
            "public, max-age=31536000, immutable"
        } else {
            "no-cache"
        };
        return axum::response::Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, mime)
            .header(header::CACHE_CONTROL, cache)
            .body(Body::from(bytes))
            .unwrap();
    }
    // SPA history fallback for routes without a file extension.
    if std::path::Path::new(&path).extension().is_none()
        && let Some((bytes, _)) = read_asset(&state, "/index.html")
    {
        return axum::response::Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, "text/html; charset=utf-8")
            .header(header::CACHE_CONTROL, "no-cache")
            .body(Body::from(bytes))
            .unwrap();
    }
    axum::response::Response::builder()
        .status(StatusCode::NOT_FOUND)
        .header(header::CONTENT_TYPE, "text/plain; charset=utf-8")
        .body(Body::from("Not Found"))
        .unwrap()
}
