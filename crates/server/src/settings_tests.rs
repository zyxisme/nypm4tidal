use super::*;
use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode, header};
use serde_json::{Value, json};
use std::{fs, path::Path};
use tower::ServiceExt;

fn clean_up(dir: &Path) {
    fs::remove_file(dir.join("settings.json")).unwrap();
    // On Windows a just-deleted file can keep the directory busy briefly.
    for _ in 0..20 {
        match fs::remove_dir(dir) {
            Err(e) if e.kind() == std::io::ErrorKind::DirectoryNotEmpty => {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            result => return result.unwrap(),
        }
    }
    fs::remove_dir(dir).unwrap();
}

fn app(dir: &Path) -> Router {
    let config = tidal_api::Config {
        data_dir: dir.to_owned(),
        ..Default::default()
    };
    build_router(AppState {
        settings: Arc::new(settings::Store::new(dir)),
        client: Arc::new(tidal_api::TidalClient::new(config)),
        media: reqwest::Client::new(),
        tls: false,
        dist_dir: None,
    })
}

#[tokio::test]
async fn lyric_source_is_an_allowlist() {
    let dir = std::env::temp_dir().join(format!("nypm-lyrics-{}", std::process::id()));
    let router = app(&dir);
    let req = Request::builder()
        .uri("/api/lyric?id=7&source=custom")
        .body(Body::empty())
        .unwrap();
    let res = router.oneshot(req).await.unwrap();
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);
    let body: Value =
        serde_json::from_slice(&to_bytes(res.into_body(), 4096).await.unwrap()).unwrap();
    assert!(body["message"].as_str().unwrap().contains("歌词源"));
    fs::remove_dir(dir).unwrap();
}

async fn request(app: &Router, fields: &[(&str, Value)], expected: StatusCode) -> Value {
    let mut req = Request::builder().uri("/api/settings");
    let mut body = url::form_urlencoded::Serializer::new(String::new());
    if !fields.is_empty() {
        req = req
            .method("POST")
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded");
        if expected != StatusCode::FORBIDDEN {
            req = req.header("x-nypm4tidal", "1");
        }
        for (key, value) in fields {
            body.append_pair(key, &value.to_string());
        }
    }
    let res = app
        .clone()
        .oneshot(req.body(Body::from(body.finish())).unwrap())
        .await
        .unwrap();
    assert_eq!(res.status(), expected);
    assert_eq!(res.headers()[header::CACHE_CONTROL], "no-store");
    serde_json::from_slice(&to_bytes(res.into_body(), 1 << 20).await.unwrap()).unwrap()
}

#[tokio::test]
async fn settings_restore_after_restart_and_merge_independent_changes() {
    use StatusCode as S;
    let dir = std::env::temp_dir().join(format!("nypm-settings-{}", std::process::id()));
    let first = app(&dir);
    let initial = request(&first, &[], S::OK).await;
    assert_eq!(initial["initialized"], false);
    assert_eq!(initial["settings"]["appearance"], "auto");
    assert_eq!(initial["settings"]["cacheEnabled"], true);
    assert_eq!(initial["settings"]["showLyricsTranslation"], true);
    assert_eq!(initial["settings"]["showLyricsRomaji"], true);
    assert_eq!(
        initial["settings"]["lyricSourcePriority"],
        json!(["tidal", "netease", "qq", "lrclib"])
    );
    let legacy = [
        ("initialize", json!(true)),
        (
            "settings",
            json!({"appearance":"dark", "lyricsBackground":"dynamic","volume":0.35}),
        ),
        (
            "player",
            json!({"current":{"id":7,"title":"Test"}, "list":[7,7,9], "index":1,
            "time":1.5, "playing":true,"loading":true,"repeat_mode":"One"}),
        ),
    ];
    request(&first, &legacy, S::FORBIDDEN).await;
    assert_eq!(request(&first, &[], S::OK).await["initialized"], false);
    request(&first, &legacy, S::OK).await;
    let a = [(
        "settings",
        json!({"musicQuality":"hires", "enabledPlaylistCategories":["pages/home"], "lyricSource":"netease"}),
    )];
    let b = [(
        "settings",
        json!({"appearance":"light","downloadQuality":"lossless","showLyricsTranslation":false}),
    )];
    tokio::join!(request(&first, &a, S::OK), request(&first, &b, S::OK));
    request(&first, &legacy, S::OK).await;
    request(
        &first,
        &[("progress", json!({"id":7,"time":4.25,"duration":90}))],
        S::OK,
    )
    .await;
    request(
        &first,
        &[("progress", json!({"id":8,"time":12.0,"duration":55}))],
        S::OK,
    )
    .await;
    drop(first);
    let second = app(&dir);
    let state = request(&second, &[], S::OK).await;
    assert_eq!(state["initialized"], true);
    let settings = &state["settings"];
    assert_eq!(settings["appearance"], "light");
    assert_eq!(settings["volume"], 0.35);
    assert_eq!(settings["lyricsBackground"], "dynamic");
    assert_eq!(settings["showLyricsTranslation"], false);
    assert_eq!(settings["showLyricsRomaji"], true);
    assert_eq!(
        settings["lyricSourcePriority"],
        json!(["netease", "tidal", "qq", "lrclib"])
    );
    assert!(settings.get("lyricSource").is_none());
    assert_eq!(settings["musicQuality"], "hires");
    assert_eq!(settings["downloadQuality"], "lossless");
    assert_eq!(settings["enabledPlaylistCategories"], json!(["pages/home"]));
    let player = &state["player"];
    assert_eq!(player["list"], json!([7, 7, 9]));
    assert_eq!(player["index"], 1);
    assert_eq!(player["time"], 4.25);
    assert_eq!(player["repeat_mode"], "One");
    assert!(player.get("playing").is_none() && player.get("loading").is_none());
    for bad in [
        ("settings", json!({"volume":2})),
        ("settings", json!({"appearance":"text-color"})),
        ("settings", json!({"musicQuality":"unknown"})),
        ("settings", json!({"downloadConcurrency":0})),
        ("settings", json!({"downloadConcurrency":6})),
        ("settings", json!({"cacheEnabled":"false"})),
        (
            "settings",
            json!({"lyricSourcePriority":["tidal","netease","qq"]}),
        ),
        (
            "settings",
            json!({"lyricSourcePriority":["tidal","netease","qq","qq"]}),
        ),
        (
            "settings",
            json!({"lyricSourcePriority":["auto","netease","qq","lrclib"]}),
        ),
        ("settings", json!({"lyricSourcePriority":"tidal"})),
        ("settings", json!({"lyricSource":"unknown"})),
        ("player", json!({"list":[7], "index":2})),
        (
            "player",
            json!({"playlist_source":{"path":"https://example.com"}}),
        ),
    ] {
        request(&second, &[bad], S::BAD_REQUEST).await;
    }
    assert_eq!(request(&second, &[], S::OK).await, state);
    for appearance in ["text-light", "text-dark"] {
        let reply = request(
            &second,
            &[("settings", json!({"appearance":appearance}))],
            S::OK,
        )
        .await;
        let saved = request(&app(&dir), &[], S::OK).await;
        assert_eq!(reply["saved"], true);
        assert_eq!(reply["settings"], saved["settings"]);
        assert!(reply.get("player").is_none());
        assert_eq!(saved["settings"]["appearance"], appearance);
        assert_eq!(saved["settings"]["lyricsBackground"], "dynamic");
    }
    clean_up(&dir);
}

#[tokio::test]
async fn settings_do_not_overwrite_unreadable_data() {
    use StatusCode as S;
    let dir = std::env::temp_dir().join(format!("nypm-bad-settings-{}", std::process::id()));
    let router = app(&dir);
    let file = dir.join("settings.json");
    fs::write(&file, "{bad").unwrap();
    request(&router, &[], S::INTERNAL_SERVER_ERROR).await;
    request(
        &router,
        &[("settings", json!({"lang":"en"}))],
        S::INTERNAL_SERVER_ERROR,
    )
    .await;
    assert_eq!(fs::read_to_string(&file).unwrap(), "{bad");
    clean_up(&dir);
}
