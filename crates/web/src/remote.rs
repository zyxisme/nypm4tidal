//! Browser-side control client for the optional LuCI Rust playback proxy.
//!
//! The proxy owns the audio stream and MPD queue; this module only sends
//! control messages and keeps the local player state useful for the UI.

use futures::lock::Mutex;
use serde::Deserialize;
use serde_json::{Value, json};
use std::cell::RefCell;
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;
use web_sys::{Headers, Request, RequestInit, RequestRedirect, Response};

// Credentials live only in this tab and are bound to the endpoint where entered.
thread_local! {
    static CLIENT: RefCell<Option<Client>> = const { RefCell::new(None) };
}

static COMMANDS: Mutex<()> = Mutex::new(());

#[derive(Clone, PartialEq)]
pub struct Client {
    endpoint: String,
    key: String,
}

pub fn set_key(endpoint: &str, key: String) {
    CLIENT.with(|slot| {
        *slot.borrow_mut() = (!key.is_empty()).then(|| Client {
            endpoint: endpoint.to_string(),
            key,
        });
    });
}

pub fn client(endpoint: &str) -> Option<Client> {
    CLIENT.with(|slot| {
        slot.borrow()
            .as_ref()
            .filter(|c| c.endpoint == endpoint)
            .cloned()
    })
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    pub current_track: Option<i64>,
    pub mpd: MpdStatus,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MpdStatus {
    pub reachable: bool,
    pub state: Option<String>,
    pub elapsed: Option<f64>,
    pub duration: Option<f64>,
}

impl Client {
    async fn request(
        &self,
        path: &str,
        method: &str,
        body: Option<Value>,
    ) -> Result<Value, String> {
        let window = web_sys::window().ok_or_else(|| "无法访问浏览器窗口".to_string())?;
        let options = RequestInit::new();
        options.set_method(method);
        options.set_redirect(RequestRedirect::Error);
        let headers = Headers::new().map_err(|_| "无法创建代理请求头".to_string())?;
        headers
            .set("Content-Type", "application/json")
            .map_err(|_| "无法设置代理请求头".to_string())?;
        headers
            .set("x-nypm4tidal-token", &self.key)
            .map_err(|_| "代理控制密钥格式无效".to_string())?;
        options.set_headers(&headers);
        if let Some(body) = body {
            let text = serde_json::to_string(&body).map_err(|_| "代理请求编码失败".to_string())?;
            options.set_body(&JsValue::from_str(&text));
        }
        let request = Request::new_with_str_and_init(
            &format!("{}{}", self.endpoint.trim_end_matches('/'), path),
            &options,
        )
        .map_err(|_| "代理请求创建失败".to_string())?;
        let value = JsFuture::from(window.fetch_with_request(&request))
            .await
            .map_err(|_| "无法连接 LuCI 播放代理".to_string())?;
        let response: Response = value
            .dyn_into()
            .map_err(|_| "代理响应格式错误".to_string())?;
        let status = response.status();
        let text = JsFuture::from(
            response
                .text()
                .map_err(|_| "代理响应读取失败".to_string())?,
        )
        .await
        .map_err(|_| "代理响应读取失败".to_string())?
        .as_string()
        .unwrap_or_default();
        if status == 401 {
            return Err("请在设置中重新输入代理控制密钥".into());
        }
        if !(200..300).contains(&status) {
            return Err(format!("代理请求失败（HTTP {status}）"));
        }
        serde_json::from_str::<Value>(&text).map_err(|_| "代理响应格式错误".into())
    }

    pub async fn play(
        &self,
        track_id: i64,
        quality: &str,
        title: &str,
        offset: f64,
    ) -> Result<(), String> {
        let _command = COMMANDS.lock().await;
        let reply = self
            .request(
                "/api/play",
                "POST",
                Some(json!({ "trackId": track_id, "quality": quality, "title": title })),
            )
            .await?;
        if reply["playing"] != true {
            return Err("代理没有开始播放".into());
        }
        if offset > 0.0 {
            self.send_control("seek", Some(offset)).await?;
        }
        Ok(())
    }

    pub async fn control(&self, action: &str, value: Option<f64>) -> Result<(), String> {
        let _command = COMMANDS.lock().await;
        self.send_control(action, value).await
    }

    async fn send_control(&self, action: &str, value: Option<f64>) -> Result<(), String> {
        let reply = self
            .request(
                "/api/control",
                "POST",
                Some(json!({ "action": action, "value": value })),
            )
            .await?;
        if reply["ok"] == true {
            Ok(())
        } else {
            Err("代理控制失败".into())
        }
    }

    pub async fn status(&self) -> Result<Status, String> {
        let value = self.request("/api/status", "GET", None).await?;
        serde_json::from_value(value).map_err(|_| "代理状态格式错误".to_string())
    }
}
