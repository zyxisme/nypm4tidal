//! Progressive playback of TIDAL's DASH streams (FLAC and Hi-Res): the
//! init segment and the media segments are appended into a `MediaSource`
//! while the track already plays.

use crate::api::Playback;
use leptos::task::spawn_local;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use wasm_bindgen::closure::Closure;
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;
use web_sys::{EventTarget, MediaSource, MediaSourceReadyState, SourceBuffer};

/// An open `MediaSource`: its object URL for the audio element and the
/// flag that stops its loader.
struct DashSource {
    object_url: String,
    stop: Rc<Cell<bool>>,
}

thread_local! {
    /// The stream that is playing now; every new track replaces it.
    static CURRENT: RefCell<Option<DashSource>> = const { RefCell::new(None) };
}

/// Whether the browser can append this stream.
pub fn supported(playback: &Playback) -> bool {
    js_sys::Reflect::has(&js_sys::global(), &JsValue::from_str("MediaSource")).unwrap_or(false)
        && MediaSource::is_type_supported(&source_type(playback))
}

fn source_type(playback: &Playback) -> String {
    format!("{}; codecs=\"{}\"", playback.mime, playback.codecs)
}

/// Stop the stream that is loading now, if any; called before the audio
/// element plays something else.
pub fn close() {
    let previous = CURRENT.with(|current| current.borrow_mut().take());
    if let Some(previous) = previous {
        previous.stop.set(true);
        let _ = web_sys::Url::revoke_object_url(&previous.object_url);
    }
}

/// Open a `MediaSource` for the stream, hand out its object URL and start
/// loading the segments in the background. `is_current` tells the loader
/// when its track was replaced; `on_error` reports a stream that broke.
pub fn open(
    playback: &Playback,
    is_current: impl Fn() -> bool + 'static,
    on_error: impl Fn(String) + 'static,
) -> Result<String, String> {
    close();
    let media_source = MediaSource::new().map_err(|_| "浏览器不支持 MediaSource".to_string())?;
    let mime = source_type(playback);
    let object_url = web_sys::Url::create_object_url_with_source(&media_source)
        .map_err(|e| format!("无法创建媒体源：{e:?}"))?;
    let stop = Rc::new(Cell::new(false));
    CURRENT.with(|current| {
        *current.borrow_mut() = Some(DashSource {
            object_url: object_url.clone(),
            stop: stop.clone(),
        })
    });

    let init = playback.init.clone().unwrap_or_default();
    let segments = playback.segments.clone();
    spawn_local(async move {
        // The element attaches once it has the object URL; that opens
        // the source for appends.
        if media_source.ready_state() != MediaSourceReadyState::Open
            && !wait_event(&media_source, "sourceopen").await
        {
            if !stopped(&stop, &is_current) {
                on_error("无法打开媒体源".to_string());
            }
            return;
        }
        if stopped(&stop, &is_current) {
            return;
        }
        // addSourceBuffer throws InvalidStateError until sourceopen.
        let Ok(buffer) = media_source.add_source_buffer(&mime) else {
            on_error(format!("浏览器不支持该音频格式：{mime}"));
            return;
        };
        let mut reason = String::new();
        match fetch(&init).await {
            Ok(bytes) => {
                if let Err(err) = append(&buffer, &bytes).await {
                    reason = err;
                }
            }
            Err(err) => reason = err,
        }
        for segment in &segments {
            if !reason.is_empty() || stopped(&stop, &is_current) {
                break;
            }
            match fetch(&segment.url).await {
                Ok(bytes) => {
                    if let Err(err) = append(&buffer, &bytes).await {
                        reason = err;
                    }
                }
                Err(err) => reason = err,
            }
        }
        if stopped(&stop, &is_current) {
            return;
        }
        if reason.is_empty() {
            if media_source.ready_state() == MediaSourceReadyState::Open {
                let _ = media_source.end_of_stream();
            }
        } else {
            on_error(reason);
        }
    });
    Ok(object_url)
}

fn stopped(stop: &Cell<bool>, is_current: &impl Fn() -> bool) -> bool {
    stop.get() || !is_current()
}

/// Download one piece of the stream.
async fn fetch(url: &str) -> Result<js_sys::ArrayBuffer, String> {
    let window = web_sys::window().ok_or_else(|| "无窗口对象".to_string())?;
    let response = JsFuture::from(window.fetch_with_str(url))
        .await
        .map_err(|_| "无法连接到 nypm4tidal 服务".to_string())?;
    let response: web_sys::Response = response
        .dyn_into()
        .map_err(|_| "音频分段下载失败".to_string())?;
    if !response.ok() {
        return Err(format!("音频分段下载失败 (HTTP {})", response.status()));
    }
    let promise = response
        .array_buffer()
        .map_err(|e| format!("音频分段下载失败：{e:?}"))?;
    let bytes = JsFuture::from(promise)
        .await
        .map_err(|_| "音频分段下载失败".to_string())?;
    bytes.dyn_into().map_err(|_| "音频数据格式错误".to_string())
}

/// Append a piece once the buffer is idle, and wait until it is digested.
async fn append(buffer: &SourceBuffer, bytes: &js_sys::ArrayBuffer) -> Result<(), String> {
    if buffer.updating() && !wait_event(buffer, "updateend").await {
        return Err("音频数据写入中断".to_string());
    }
    buffer
        .append_buffer_with_array_buffer(bytes)
        .map_err(|e| format!("浏览器无法解码该音频格式：{e:?}"))?;
    if wait_event(buffer, "updateend").await {
        Ok(())
    } else {
        Err("浏览器无法解码该音频格式".to_string())
    }
}

/// Remove all listeners after the first event. A SourceBuffer is reused for
/// every segment; leaving old handlers attached would fire them again.
async fn wait_event(target: &EventTarget, event: &str) -> bool {
    let events = [event, "error", "abort", "sourceclose"];
    let mut listener = None;
    let promise = js_sys::Promise::new(&mut |resolve, _| {
        let expected = event.to_string();
        let handler = Closure::<dyn Fn(web_sys::Event)>::new(move |e: web_sys::Event| {
            let _ = resolve.call1(
                &JsValue::UNDEFINED,
                &JsValue::from_bool(e.type_() == expected),
            );
        });
        for name in events {
            let _ = target.add_event_listener_with_callback(name, handler.as_ref().unchecked_ref());
        }
        listener = Some(handler);
    });
    let result = JsFuture::from(promise).await;
    if let Some(handler) = listener {
        for name in events {
            let _ =
                target.remove_event_listener_with_callback(name, handler.as_ref().unchecked_ref());
        }
    }
    result
        .ok()
        .and_then(|value| value.as_bool())
        .unwrap_or(false)
}
