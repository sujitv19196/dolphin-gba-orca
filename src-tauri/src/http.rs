use axum::{
    body::Body,
    extract::{ws::{Message, WebSocket, WebSocketUpgrade}, Path, Query, State as AxumState},
    http::{header, StatusCode},
    response::{Html, IntoResponse, Response},
    routing::get,
    Router,
};
use futures_util::StreamExt;
use tokio::net::TcpListener;
use tokio_stream::wrappers::WatchStream;

use crate::dolphin_keymap::{self, DolphinOs};
use crate::input::{GamepadInput, SlotKeyState};
use crate::network::{HTTP_PORT, MEDIAMTX_WEBRTC_PORT};
use crate::SharedState;

const MJPEG_VIEWER_HTML: &str = include_str!("templates/mjpeg_viewer.html");

const WEBRTC_VIEWER_HTML: &str = include_str!("templates/webrtc_viewer.html");

const GAMEPAD_CSS: &str = include_str!("templates/gamepad.css");

const GAMEPAD_HTML: &str = include_str!("templates/gamepad.html");

const GAMEPAD_JS: &str = include_str!("templates/gamepad.js");

const VIRTUAL_CSS: &str = include_str!("templates/virtual.css");

const VIRTUAL_HTML: &str = include_str!("templates/virtual.html");

const VIRTUAL_JS: &str = include_str!("templates/virtual.js");

/// Shared viewer `<head>`: home-screen web app support (iOS "Add to Home
/// Screen", Android install; each slot gets its own manifest so the saved app
/// reopens that slot), plus no zoom / selection / highlight on the stream.
const PWA_HEAD: &str = r##"<meta name="apple-mobile-web-app-capable" content="yes">
    <meta name="mobile-web-app-capable" content="yes">
    <meta name="apple-mobile-web-app-status-bar-style" content="black">
    <meta name="apple-mobile-web-app-title" content="GBA {slot}">
    <meta name="theme-color" content="#1e1e1e">
    <link rel="apple-touch-icon" href="/apple-touch-icon.png">
    <link rel="manifest" href="/v/{slot}/manifest.webmanifest">
    <style>
        /* No double-tap zoom, text selection, long-press callout or tap flash. */
        html,body{touch-action:manipulation;-webkit-user-select:none;user-select:none;
            -webkit-touch-callout:none;-webkit-tap-highlight-color:transparent}
        /* The stream is view-only: taps never reach it, so it can't be selected,
           highlighted, dragged or open the iOS image/video menu. */
        img,video,iframe{pointer-events:none;-webkit-user-select:none;user-select:none;
            -webkit-touch-callout:none;-webkit-user-drag:none}
    </style>
    <script>
        // iOS Safari ignores user-scalable=no: block pinch-zoom explicitly.
        document.addEventListener('gesturestart', function (e) { e.preventDefault(); });
        document.addEventListener('gesturechange', function (e) { e.preventDefault(); });
        // Fallback for double-tap zoom where touch-action isn't honoured.
        // Buttons are exempt so fast repeated taps still register.
        var lastTouchEnd = 0;
        document.addEventListener('touchend', function (e) {
            var now = Date.now();
            if (now - lastTouchEnd < 350 && !(e.target.closest && e.target.closest('button'))) {
                e.preventDefault();
            }
            lastTouchEnd = now;
        }, { passive: false });
        document.addEventListener('contextmenu', function (e) { e.preventDefault(); });
    </script>"##;

const APPLE_TOUCH_ICON: &[u8] = include_bytes!("../icons/ios/AppIcon-60x60@3x.png");
const ICON_1024: &[u8] = include_bytes!("../icons/ios/AppIcon-512@2x.png");

async fn stream_handler(
    Path(slot): Path<u8>,
    AxumState(state): AxumState<SharedState>,
) -> Response {
    let receiver = {
        let sessions = state.sessions.lock().unwrap();
        match sessions.get(&slot) {
            Some(session) => match &session.frame_tx {
                Some(tx) => tx.subscribe(),
                None => return (StatusCode::NOT_FOUND, "Stream is WebRTC-only").into_response(),
            },
            None => return (StatusCode::NOT_FOUND, "No active stream").into_response(),
        }
    };

    tracing::info!("[http slot {}] viewer connected", slot);

    let stream = WatchStream::new(receiver).filter_map(|opt| async move {
        opt.map(Ok::<_, std::io::Error>)
    });

    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "multipart/x-mixed-replace;boundary=ffmpeg")
        .header(header::CACHE_CONTROL, "no-cache, no-store")
        .header("Access-Control-Allow-Origin", "*")
        .body(Body::from_stream(stream))
        .unwrap()
}

async fn viewer_handler(
    Path(slot): Path<u8>,
    AxumState(state): AxumState<SharedState>,
) -> Response {
    let mode = state.sessions.lock().unwrap().get(&slot).map(|s| s.mode.clone());
    let slot_str = slot.to_string();
    let rc = state.remote_controller.load(std::sync::atomic::Ordering::Relaxed);
    // Inject the gamepad fragments first so any `{slot}` they reference still
    // gets substituted by the next .replace() pass.
    let template = match mode {
        Some(m) if m.is_webrtc() => WEBRTC_VIEWER_HTML,
        _ => MJPEG_VIEWER_HTML,
    };
    let height;
    let (css, html_frag, js) = if rc == 1 {
        height = "100%";
        (GAMEPAD_CSS, GAMEPAD_HTML, GAMEPAD_JS)
    } else if rc == 2 {
        height = "66%";
        (VIRTUAL_CSS, VIRTUAL_HTML, VIRTUAL_JS)
    } else {
        height = "100%";
        ("", "", "")
    };
    let html = template
        .replace("{pwa_head}", PWA_HEAD)
        .replace("{gp_css}", css)
        .replace("{gp_html}", html_frag)
        .replace("{gp_js}", js)
        .replace("{slot}", &slot_str)
        .replace("{webrtc_port}", &MEDIAMTX_WEBRTC_PORT.to_string())
        .replace("{height}", height);
    Html(html).into_response()
}

async fn manifest_handler(Path(slot): Path<u8>) -> Response {
    if !(1..=4).contains(&slot) {
        return (StatusCode::NOT_FOUND, "Invalid slot").into_response();
    }
    let manifest = serde_json::json!({
        "name": format!("GBA Orca – GBA {slot}"),
        "short_name": format!("GBA {slot}"),
        "start_url": format!("/v/{slot}"),
        "scope": format!("/v/{slot}"),
        "display": "standalone",
        "background_color": "#1e1e1e",
        "theme_color": "#1e1e1e",
        "icons": [
            { "src": "/apple-touch-icon.png", "sizes": "180x180", "type": "image/png" },
            { "src": "/icon-1024.png", "sizes": "1024x1024", "type": "image/png" }
        ]
    });
    (
        [(header::CONTENT_TYPE, "application/manifest+json")],
        manifest.to_string(),
    )
        .into_response()
}

fn png(bytes: &'static [u8]) -> Response {
    (
        [(header::CONTENT_TYPE, "image/png"), (header::CACHE_CONTROL, "max-age=86400")],
        bytes,
    )
        .into_response()
}

/// `GET /dolphin/GBA.ini?os=windows|macos` — Dolphin key bindings matching
/// the keys GBA Orca injects. Defaults to the host's OS.
async fn dolphin_keymap_handler(
    Query(q): Query<std::collections::HashMap<String, String>>,
) -> Response {
    let os = match q.get("os") {
        Some(s) => DolphinOs::parse(s),
        None => DolphinOs::host(),
    };
    let Some(os) = os else {
        return (StatusCode::NOT_FOUND, "No Dolphin keymap for this OS (use ?os=windows or ?os=macos)")
            .into_response();
    };
    (
        [
            (header::CONTENT_TYPE, "text/plain; charset=utf-8"),
            (header::CONTENT_DISPOSITION, "attachment; filename=\"GBA.ini\""),
        ],
        dolphin_keymap::gba_ini(os),
    )
        .into_response()
}

async fn ws_handler(Path(slot): Path<u8>, ws: WebSocketUpgrade) -> Response {
    if !(1..=4).contains(&slot) {
        return (StatusCode::NOT_FOUND, "Invalid slot").into_response();
    }
    ws.on_upgrade(move |socket| handle_ws(socket, slot))
}

async fn handle_ws(mut socket: WebSocket, slot: u8) {
    tracing::info!("[ws slot {}] gamepad client connected", slot);
    // SlotKeyState's Drop releases every still-pressed key, so a client
    // disconnecting mid-press can't leave a key stuck on the host.
    let mut state = SlotKeyState::new(slot);
    while let Some(msg) = socket.recv().await {
        let msg = match msg {
            Ok(m) => m,
            Err(e) => {
                tracing::debug!("[ws slot {}] recv error: {}", slot, e);
                break;
            }
        };
        match msg {
            Message::Binary(data) => {
                if let Some(input) = GamepadInput::from_bytes(&data) {
                    state.apply(&input);
                } else {
                    tracing::debug!("[ws slot {}] bad binary payload (len={})", slot, data.len());
                }
            }
            Message::Close(_) => break,
            _ => {}
        }
    }
    tracing::info!("[ws slot {}] gamepad client disconnected", slot);
}

pub async fn run_http_server(state: SharedState) {
    let router = Router::new()
        .route("/stream/:slot", get(stream_handler))
        .route("/v/:slot", get(viewer_handler))
        .route("/v/:slot/manifest.webmanifest", get(manifest_handler))
        .route("/apple-touch-icon.png", get(|| async { png(APPLE_TOUCH_ICON) }))
        .route("/icon-1024.png", get(|| async { png(ICON_1024) }))
        .route("/dolphin/GBA.ini", get(dolphin_keymap_handler))
        .route("/ws/:slot", get(ws_handler))
        .with_state(state);

    let bind = format!("0.0.0.0:{}", HTTP_PORT);
    match TcpListener::bind(&bind).await {
        Ok(listener) => {
            tracing::info!("[http] listening on {}", bind);
            if let Err(e) = axum::serve(listener, router).await {
                tracing::error!("[http] error: {}", e);
            }
        }
        Err(e) => tracing::error!("[http] bind failed on {}: {}", bind, e),
    }
}