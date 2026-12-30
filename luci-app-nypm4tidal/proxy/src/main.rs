//! Rust control plane for an ImmortalWrt LuCI playback target.
//!
//! The daemon asks the configured nypm4tidal server for a short-lived media
//! URL, keeps it behind an opaque local stream id, and lets MPD read the bytes
//! through /audio/:id. MPD, PulseAudio and BlueZ remain the router audio stack.

use axum::{
    Json, Router,
    body::Body,
    extract::{ConnectInfo, Path, State},
    http::{HeaderMap, HeaderValue, Method, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use rand::RngCore;
use reqwest::Url;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{
    net::{IpAddr, Ipv4Addr, SocketAddr},
    path::PathBuf,
    sync::Arc,
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::{
        TcpStream,
        tcp::{OwnedReadHalf, OwnedWriteHalf},
    },
    sync::{Mutex, RwLock},
};
use tracing::info;

const DEFAULT_LISTEN: &str = "0.0.0.0:8765";
const DEFAULT_MPD: &str = "127.0.0.1:6600";
const DEFAULT_CONFIG: &str = "/etc/nypm4tidal-proxy.json";
const MPD_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Clone)]
struct AppState {
    inner: Arc<RwLock<Runtime>>,
    client: reqwest::Client,
    config_path: PathBuf,
    listen_url: String,
    mpd_address: String,
    control_token: String,
    // A play transaction must not interleave with another clear/add/play or disconnect.
    commands: Arc<Mutex<()>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct PersistedConfig {
    server_url: String,
}

#[derive(Debug, Default)]
struct Runtime {
    config: PersistedConfig,
    stream: Option<(String, Url)>,
    current_track: Option<i64>,
    current_title: Option<String>,
}

impl Runtime {
    fn forget_track(&mut self) {
        self.stream = None;
        self.current_track = None;
        self.current_title = None;
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ConnectRequest {
    server_url: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PlayRequest {
    track_id: i64,
    #[serde(default = "default_quality")]
    quality: String,
    #[serde(default)]
    title: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ControlRequest {
    action: String,
    #[serde(default)]
    value: Option<f64>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct StatusResponse {
    configured: bool,
    server_url: Option<String>,
    mpd_address: String,
    current_track: Option<i64>,
    current_title: Option<String>,
    mpd: MpdStatus,
}

#[derive(Debug, Serialize, Default)]
#[serde(rename_all = "camelCase")]
struct MpdStatus {
    reachable: bool,
    state: Option<String>,
    elapsed: Option<f64>,
    duration: Option<f64>,
    volume: Option<u8>,
    error: Option<String>,
}

#[derive(Debug, Deserialize)]
struct Playback {
    kind: String,
    url: Option<String>,
}

fn default_quality() -> String {
    "high".to_string()
}

fn json_error(status: StatusCode, message: impl Into<String>) -> Response {
    (status, Json(json!({ "error": message.into() }))).into_response()
}

fn valid_server_url(raw: &str) -> Option<Url> {
    if raw.chars().any(char::is_control) || raw.contains(['@', '\\']) {
        return None;
    }
    let url = Url::parse(raw.trim()).ok()?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return None;
    }
    Some(url)
}

fn valid_media_url(raw: &str) -> Option<Url> {
    let url = Url::parse(raw.trim()).ok()?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
    {
        return None;
    }
    Some(url)
}

fn api_url(base: &Url, path: &str) -> Url {
    let mut out = base.clone();
    let prefix = base.path().trim_end_matches('/');
    out.set_path(&format!("{prefix}/{}", path.trim_start_matches('/')));
    out.set_query(None);
    out
}

async fn load_config(path: &PathBuf) -> anyhow::Result<PersistedConfig> {
    match tokio::fs::read(path).await {
        Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(PersistedConfig::default()),
        Err(e) => Err(e.into()),
    }
}

async fn save_config(path: &PathBuf, config: &PersistedConfig) -> Result<(), String> {
    let bytes = serde_json::to_vec_pretty(config).map_err(|_| "配置编码失败".to_string())?;
    if let Some(parent) = path.parent() {
        tokio::fs::create_dir_all(parent)
            .await
            .map_err(|_| "配置目录不可写".to_string())?;
    }
    let tmp = path.with_extension("tmp");
    tokio::fs::write(&tmp, bytes)
        .await
        .map_err(|_| "配置文件不可写")?;
    tokio::fs::rename(tmp, path)
        .await
        .map_err(|_| "配置保存失败".into())
}

// With no key, only local, non-browser administration is permitted. CORS is not authentication.
async fn authorize(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    req: axum::http::Request<Body>,
    next: Next,
) -> Response {
    let headers = req.headers();
    let allowed = if state.control_token.is_empty() {
        peer.ip().is_loopback() && !headers.contains_key(header::ORIGIN)
    } else {
        headers
            .get("x-nypm4tidal-token")
            .and_then(|v| v.to_str().ok())
            == Some(state.control_token.as_str())
    };
    if !allowed {
        return json_error(StatusCode::UNAUTHORIZED, "请配置并提供代理控制密钥");
    }
    let mut response = next.run(req).await;
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

async fn health() -> Response {
    Json(json!({ "status": "ok", "service": "nypm4tidal-luci-proxy" })).into_response()
}

async fn get_config(State(state): State<AppState>) -> Response {
    let rt = state.inner.read().await;
    Json(json!({
        "configured": !rt.config.server_url.is_empty(),
        "serverUrl": rt.config.server_url,
        "mpdAddress": state.mpd_address,
        "hasControlToken": !state.control_token.is_empty(),
    }))
    .into_response()
}

async fn connect(State(state): State<AppState>, Json(req): Json<ConnectRequest>) -> Response {
    let _command = state.commands.lock().await;
    let Some(server) = valid_server_url(&req.server_url) else {
        return json_error(
            StatusCode::BAD_REQUEST,
            "服务器地址必须是没有凭据、查询参数或片段的 HTTP(S) 地址",
        );
    };
    let config = PersistedConfig {
        server_url: server.to_string().trim_end_matches('/').to_string(),
    };
    if let Err(message) = save_config(&state.config_path, &config).await {
        return json_error(StatusCode::INTERNAL_SERVER_ERROR, message);
    }
    if state.inner.read().await.config.server_url != config.server_url {
        stop_current(&state).await;
    }
    state.inner.write().await.config = config;
    Json(json!({ "connected": true })).into_response()
}

async fn stop_current(state: &AppState) {
    let mut rt = state.inner.write().await;
    let active = rt.stream.is_some();
    rt.forget_track();
    drop(rt);
    if active && let Ok(mut client) = MpdClient::connect(&state.mpd_address).await {
        let _ = client.command("stop").await;
    }
}

async fn disconnect(State(state): State<AppState>) -> Response {
    let _command = state.commands.lock().await;
    let config = PersistedConfig::default();
    if let Err(message) = save_config(&state.config_path, &config).await {
        return json_error(StatusCode::INTERNAL_SERVER_ERROR, message);
    }
    stop_current(&state).await;
    state.inner.write().await.config = config;
    Json(json!({ "connected": false })).into_response()
}

async fn playback(state: &AppState, request: &PlayRequest) -> Result<Url, String> {
    if !matches!(
        request.quality.as_str(),
        "low" | "high" | "lossless" | "hires"
    ) {
        return Err("音质参数无效".to_string());
    }
    let base = {
        let rt = state.inner.read().await;
        valid_server_url(&rt.config.server_url)
            .ok_or_else(|| "尚未配置 nypm4tidal 服务器".to_string())?
    };
    let response = state
        .client
        .get(api_url(&base, "api/playback"))
        .timeout(Duration::from_secs(20))
        .query(&[
            ("id", request.track_id.to_string()),
            ("quality", request.quality.clone()),
        ])
        .send()
        .await
        .map_err(|_| "无法连接 nypm4tidal 服务器".to_string())?;
    if !response.status().is_success() {
        return Err(format!(
            "服务器拒绝播放请求（HTTP {}）",
            response.status().as_u16()
        ));
    }
    let playback = response
        .json::<Playback>()
        .await
        .map_err(|_| "服务器返回的播放信息无效".to_string())?;
    if playback.kind != "file" {
        return Err("当前音源是 DASH 分片，代理暂不将其交给 MPD".to_string());
    }
    let raw = playback.url.as_deref().ok_or("缺少音频地址")?;
    // shared::media_url returns a same-origin API path. Keep its signed query
    // byte-for-byte and preserve any server prefix used by a reverse proxy.
    if let Some(query) = raw.strip_prefix("/api/media?")
        && !query.is_empty()
        && !query.contains('#')
    {
        let mut url = api_url(&base, "/api/media");
        url.set_query(Some(query));
        return Ok(url);
    }
    valid_media_url(raw).ok_or_else(|| "音频地址无效".into())
}

async fn play(State(state): State<AppState>, Json(request): Json<PlayRequest>) -> Response {
    let _command = state.commands.lock().await;
    if request.track_id <= 0 {
        return json_error(StatusCode::BAD_REQUEST, "歌曲 ID 无效");
    }
    let remote = match playback(&state, &request).await {
        Ok(value) => value,
        Err(message) => return json_error(StatusCode::BAD_GATEWAY, message),
    };
    let mut token_bytes = [0u8; 16];
    rand::thread_rng().fill_bytes(&mut token_bytes);
    let token = token_bytes
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    let local_url = format!("{}/audio/{token}", state.listen_url.trim_end_matches('/'));
    let mut mpd = match MpdClient::connect(&state.mpd_address).await {
        Ok(value) => value,
        Err(_) => return json_error(StatusCode::BAD_GATEWAY, "无法连接 MPD"),
    };
    if mpd.command("clear").await.is_err() {
        return json_error(StatusCode::BAD_GATEWAY, "MPD 清空队列失败");
    }
    {
        let mut rt = state.inner.write().await;
        rt.forget_track();
        rt.stream = Some((token, remote));
    }
    if mpd
        .command(&format!("add \"{}\"", escape_mpd(&local_url)))
        .await
        .is_err()
        || mpd.command("play").await.is_err()
    {
        state.inner.write().await.forget_track();
        return json_error(StatusCode::BAD_GATEWAY, "MPD 播放失败");
    }
    let mut rt = state.inner.write().await;
    rt.current_track = Some(request.track_id);
    rt.current_title = request.title;
    Json(json!({ "playing": true })).into_response()
}

async fn control(State(state): State<AppState>, Json(request): Json<ControlRequest>) -> Response {
    let _command = state.commands.lock().await;
    let address = &state.mpd_address;
    if state.inner.read().await.current_track.is_none() {
        return json_error(StatusCode::CONFLICT, "代理没有活动曲目");
    }
    let command = match request.action.as_str() {
        "play" => "play".to_string(),
        "pause" => "pause 1".to_string(),
        "stop" => "stop".to_string(),
        "next" => "next".to_string(),
        "previous" => "previous".to_string(),
        "seek" => format!("seekcur {:.3}", request.value.unwrap_or(0.0).max(0.0)),
        "volume" => format!(
            "setvol {}",
            (request.value.unwrap_or(1.0).clamp(0.0, 1.0) * 100.0).round() as u8
        ),
        _ => return json_error(StatusCode::BAD_REQUEST, "不支持的播放控制命令"),
    };
    let result = match MpdClient::connect(address).await {
        Ok(mut client) => client.command(&command).await,
        Err(message) => Err(message),
    };
    match result {
        Ok(_) => {
            if request.action == "stop" {
                state.inner.write().await.forget_track();
            }
            Json(json!({ "ok": true })).into_response()
        }
        Err(_) => json_error(StatusCode::BAD_GATEWAY, "MPD 播放命令失败"),
    }
}

async fn status(State(state): State<AppState>) -> Response {
    let (address, server_url, track, title) = {
        let rt = state.inner.read().await;
        (
            state.mpd_address.clone(),
            (!rt.config.server_url.is_empty()).then_some(rt.config.server_url.clone()),
            rt.current_track,
            rt.current_title.clone(),
        )
    };
    let mpd = match MpdClient::connect(&address).await {
        Ok(mut client) => client.status().await.unwrap_or_else(|err| MpdStatus {
            error: Some(err),
            ..Default::default()
        }),
        Err(_) => MpdStatus {
            error: Some("MPD 不可达".to_string()),
            ..Default::default()
        },
    };
    Json(StatusResponse {
        configured: server_url.is_some(),
        server_url,
        mpd_address: address,
        current_track: track,
        current_title: title,
        mpd: MpdStatus {
            reachable: mpd.error.is_none(),
            ..mpd
        },
    })
    .into_response()
}

async fn audio(
    State(state): State<AppState>,
    Path(token): Path<String>,
    method: Method,
    headers: HeaderMap,
) -> Response {
    let remote = state
        .inner
        .read()
        .await
        .stream
        .as_ref()
        .filter(|(key, _)| key == &token)
        .map(|(_, url)| url.clone());
    let Some(remote) = remote else {
        return json_error(StatusCode::NOT_FOUND, "音频流不存在或已过期");
    };
    let mut request = state.client.request(method, remote);
    if let Some(range) = headers.get(header::RANGE) {
        request = request.header(header::RANGE, range);
    }
    let response = match request.send().await {
        Ok(value) => value,
        Err(_) => return json_error(StatusCode::BAD_GATEWAY, "音频源连接失败"),
    };
    let status =
        StatusCode::from_u16(response.status().as_u16()).unwrap_or(StatusCode::BAD_GATEWAY);
    let mut builder = Response::builder()
        .status(status)
        .header(header::CACHE_CONTROL, "no-store");
    for name in [
        header::CONTENT_TYPE,
        header::CONTENT_LENGTH,
        header::CONTENT_RANGE,
        header::ACCEPT_RANGES,
    ] {
        if let Some(value) = response.headers().get(&name) {
            builder = builder.header(name, value);
        }
    }
    builder
        .body(Body::from_stream(response.bytes_stream()))
        .unwrap_or_else(|_| json_error(StatusCode::BAD_GATEWAY, "音频流响应失败"))
}

fn escape_mpd(value: &str) -> String {
    value.replace('\\', "\\\\").replace('"', "\\\"")
}

struct MpdClient {
    reader: BufReader<OwnedReadHalf>,
    writer: OwnedWriteHalf,
}

impl MpdClient {
    async fn connect(address: &str) -> Result<Self, String> {
        let stream = tokio::time::timeout(Duration::from_secs(3), TcpStream::connect(address))
            .await
            .map_err(|_| "MPD 连接超时".to_string())
            .and_then(|result| result.map_err(|_| "MPD 连接失败".to_string()))?;
        let (reader, writer) = stream.into_split();
        let mut reader = BufReader::new(reader);
        let mut greeting = String::new();
        tokio::time::timeout(MPD_TIMEOUT, reader.read_line(&mut greeting))
            .await
            .map_err(|_| "MPD 握手超时")?
            .map_err(|_| "MPD 握手失败".to_string())?;
        if !greeting.starts_with("OK MPD") {
            return Err("MPD 握手响应无效".to_string());
        }
        Ok(Self { reader, writer })
    }
    async fn command(&mut self, command: &str) -> Result<Vec<String>, String> {
        tokio::time::timeout(MPD_TIMEOUT, self.exchange(command))
            .await
            .map_err(|_| "MPD 响应超时".to_string())?
    }

    async fn exchange(&mut self, command: &str) -> Result<Vec<String>, String> {
        self.writer
            .write_all(command.as_bytes())
            .await
            .map_err(|_| "MPD 写入失败".to_string())?;
        self.writer
            .write_all(b"\n")
            .await
            .map_err(|_| "MPD 写入失败".to_string())?;
        self.writer
            .flush()
            .await
            .map_err(|_| "MPD 写入失败".to_string())?;
        let mut lines = Vec::new();
        loop {
            let mut line = String::new();
            self.reader
                .read_line(&mut line)
                .await
                .map_err(|_| "MPD 读取失败".to_string())?;
            if line.is_empty() {
                return Err("MPD 连接提前关闭".to_string());
            }
            let line = line.trim_end().to_string();
            if line == "OK" {
                return Ok(lines);
            }
            if line.starts_with("ACK") {
                return Err("MPD 拒绝命令".into());
            }
            lines.push(line);
        }
    }
    async fn status(&mut self) -> Result<MpdStatus, String> {
        let lines = self.command("status").await?;
        let mut out = MpdStatus {
            reachable: true,
            ..Default::default()
        };
        for line in lines {
            let Some((key, value)) = line.split_once(": ") else {
                continue;
            };
            match key {
                "state" => out.state = Some(value.to_string()),
                "elapsed" => out.elapsed = value.parse().ok(),
                "time" if out.elapsed.is_none() => {
                    out.elapsed = value.split(':').next().and_then(|v| v.parse().ok())
                }
                "error" => out.error = Some("MPD 音频输出失败".into()),
                "duration" => out.duration = value.parse().ok(),
                "volume" => out.volume = value.parse().ok(),
                _ => {}
            }
        }
        Ok(out)
    }
}

async fn cors(req: axum::http::Request<Body>, next: Next) -> Response {
    if req.method() == Method::OPTIONS {
        let mut response = StatusCode::NO_CONTENT.into_response();
        add_cors(response.headers_mut());
        return response;
    }
    let mut response = next.run(req).await;
    add_cors(response.headers_mut());
    response
}

fn add_cors(headers: &mut HeaderMap) {
    headers.insert("access-control-allow-origin", HeaderValue::from_static("*"));
    headers.insert(
        "access-control-allow-methods",
        HeaderValue::from_static("GET, POST, OPTIONS"),
    );
    headers.insert(
        "access-control-allow-headers",
        HeaderValue::from_static("content-type, range, x-nypm4tidal-token"),
    );
    headers.insert(
        "access-control-expose-headers",
        HeaderValue::from_static("content-type, content-length, content-range, accept-ranges"),
    );
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .init();
    let config_path = std::env::var_os("NYPM_PROXY_CONFIG")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(DEFAULT_CONFIG));
    let listen = std::env::var("NYPM_PROXY_LISTEN").unwrap_or_else(|_| DEFAULT_LISTEN.to_string());
    let listener = tokio::net::TcpListener::bind(&listen).await?;
    let addr = listener.local_addr()?;
    let host = match addr.ip() {
        IpAddr::V4(ip) if ip.is_unspecified() => IpAddr::V4(Ipv4Addr::LOCALHOST),
        IpAddr::V6(ip) if ip.is_unspecified() => IpAddr::V6(std::net::Ipv6Addr::LOCALHOST),
        ip => ip,
    };
    let listen_url = std::env::var("NYPM_PROXY_PUBLIC_URL")
        .ok()
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(|| format!("http://{}", SocketAddr::new(host, addr.port())));
    anyhow::ensure!(valid_server_url(&listen_url).is_some(), "MPD 回连地址无效");
    let mpd_address = std::env::var("NYPM_PROXY_MPD_ADDRESS")
        .ok()
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| DEFAULT_MPD.into());
    anyhow::ensure!(mpd_address.parse::<SocketAddr>().is_ok(), "MPD 地址无效");
    let config = load_config(&config_path).await?;
    let state = AppState {
        inner: Arc::new(RwLock::new(Runtime {
            config,
            ..Default::default()
        })),
        client: reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .read_timeout(Duration::from_secs(60))
            .build()?,
        config_path,
        listen_url,
        mpd_address,
        control_token: std::env::var("NYPM_PROXY_TOKEN").unwrap_or_default(),
        commands: Arc::new(Mutex::new(())),
    };
    let router = Router::new()
        .route("/api/config", get(get_config))
        .route("/api/status", get(status))
        .route("/api/connect", post(connect))
        .route("/api/disconnect", post(disconnect))
        .route("/api/play", post(play))
        .route("/api/control", post(control))
        .route_layer(middleware::from_fn_with_state(state.clone(), authorize))
        .route("/api/health", get(health))
        .route("/audio/{token}", get(audio))
        .fallback(|| async { json_error(StatusCode::NOT_FOUND, "接口不存在") })
        .layer(middleware::from_fn(cors))
        .with_state(state);
    info!("播放代理已启动");
    axum::serve(
        listener,
        router.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .await?;
    Ok(())
}
