//! Compatibility gateway for routes not yet migrated to native Rust handlers.
//!
//! The Rust listener remains the browser-facing entry point. Until a legacy
//! endpoint has a tested Rust implementation, requests are streamed to the
//! existing Node service on loopback. This keeps route semantics and uploads
//! intact during the incremental migration.

use std::{
    io,
    time::{Duration, Instant},
};

use axum::{
    body::Body,
    extract::{
        ws::{CloseFrame as AxumCloseFrame, Message as AxumMessage, WebSocket, WebSocketUpgrade},
        Request, State,
    },
    http::{header, HeaderMap, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
};
use futures_util::{SinkExt, StreamExt, TryStreamExt};
use tokio_tungstenite::{
    client_async,
    tungstenite::{
        client::IntoClientRequest,
        http::{HeaderName as WsHeaderName, HeaderValue as WsHeaderValue},
        protocol::{frame::coding::CloseCode as WsCloseCode, CloseFrame as WsCloseFrame},
        Message as WsMessage,
    },
};
use tracing::{debug, warn};

use crate::http_local::{public_relative_path, static_file, AppState};
use crate::hub::{permissions::authorize_registered_operation, runtime::HubRuntime};

const HOP_BY_HOP: [&str; 8] = [
    "connection",
    "keep-alive",
    "proxy-authenticate",
    "proxy-authorization",
    "te",
    "trailer",
    "transfer-encoding",
    "upgrade",
];

/// Serves public static files directly from Rust and streams every other
/// compatibility route to the still-authoritative Node service.
pub async fn dispatch(State(state): State<std::sync::Arc<AppState>>, request: Request) -> Response {
    let method = request.method().clone();
    let uri = request.uri().clone();

    if public_relative_path(uri.path()).is_some() {
        return static_file(State(state), method, uri).await;
    }

    proxy_http(request, state).await
}

async fn proxy_http(request: Request, state: std::sync::Arc<AppState>) -> Response {
    let (parts, body) = request.into_parts();
    let target = format!("{}{}", state.legacy_base, parts.uri);

    let mut headers = parts.headers;
    for name in HOP_BY_HOP {
        headers.remove(name);
    }
    headers.remove(header::HOST);
    headers.remove(header::CONTENT_LENGTH);

    // The browser is talking to the Rust loopback port. The legacy server has
    // its own strict Host/Origin allowlist on port 8787, so rewrite only Origin
    // to the fixed loopback backend; never forward a user-controlled host.
    if headers.contains_key(header::ORIGIN) {
        if let Ok(origin) = HeaderValue::from_str(&state.legacy_base) {
            headers.insert(header::ORIGIN, origin);
        }
    }

    let stream = body.into_data_stream().map_err(io::Error::other);
    let body = reqwest::Body::wrap_stream(stream);

    let builder = state
        .proxy_client
        .request(parts.method, target)
        .headers(headers)
        .body(body);

    // Do not follow OAuth redirects: the browser must receive the original 302.
    let response = match builder.send().await {
        Ok(response) => response,
        Err(error) => {
            warn!(error = %error, "Legacy HTTP backend is unavailable");
            return gateway_error();
        }
    };

    let status = response.status();
    let source_headers = response.headers().clone();
    let stream = response.bytes_stream().map_err(io::Error::other);
    let mut output = Response::new(Body::from_stream(stream));
    *output.status_mut() = status;

    for (name, value) in source_headers.iter() {
        if is_hop_by_hop(name.as_str()) {
            continue;
        }
        output.headers_mut().insert(name.clone(), value.clone());
    }
    output
}

fn is_hop_by_hop(name: &str) -> bool {
    HOP_BY_HOP
        .iter()
        .any(|candidate| name.eq_ignore_ascii_case(candidate))
}

fn gateway_error() -> Response {
    let mut response = (
        StatusCode::SERVICE_UNAVAILABLE,
        "MasaDeck eski islev sunucusuna ulasilamiyor. 8787 portundaki Node servisini baslatin.",
    )
        .into_response();
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// The local admin WebSocket is tunneled to the legacy hub for now. The
/// existing hub still enforces widget permissions, subscription limits and
/// per-client operation rules; TLS phone sessions remain on Node's 8788 port.
pub async fn websocket(
    State(state): State<std::sync::Arc<AppState>>,
    headers: HeaderMap,
    upgrade: WebSocketUpgrade,
) -> Response {
    if !headers.contains_key(header::ORIGIN) {
        return (StatusCode::FORBIDDEN, "WebSocket Origin gerekli").into_response();
    }

    upgrade
        .max_message_size(crate::protocol::MAX_MESSAGE_BYTES)
        .max_frame_size(crate::protocol::MAX_MESSAGE_BYTES)
        .max_write_buffer_size(1024 * 1024)
        .on_upgrade(move |socket| websocket_tunnel(socket, state))
}

fn legacy_websocket_url(legacy_base: &str) -> Option<String> {
    let authority = legacy_base.strip_prefix("http://")?;
    if authority.is_empty()
        || authority.contains('/')
        || authority.contains('@')
        || authority.contains('?')
        || authority.contains('#')
    {
        return None;
    }
    Some(format!("ws://{authority}/ws"))
}

async fn observe_legacy_layout(message: &WsMessage, hub: &HubRuntime) {
    let WsMessage::Text(text) = message else {
        return;
    };

    let Ok(value) = serde_json::from_str::<serde_json::Value>(text.as_str()) else {
        return;
    };

    if value.get("t").and_then(serde_json::Value::as_str) != Some("layout") {
        return;
    }

    if value
        .get("pages")
        .and_then(serde_json::Value::as_array)
        .is_none()
    {
        return;
    }

    hub.update_layout(value).await;
}

async fn audit_operation_message(message: &AxumMessage, hub: &HubRuntime) {
    let AxumMessage::Text(text) = message else {
        return;
    };

    let Ok(value) = serde_json::from_str::<serde_json::Value>(text.as_str()) else {
        return;
    };

    if value.get("t").and_then(serde_json::Value::as_str) != Some("op") {
        return;
    }

    let Some(widget_id) = value.get("w").and_then(serde_json::Value::as_str) else {
        return;
    };

    let Some(operation) = value.get("op").and_then(serde_json::Value::as_str) else {
        return;
    };

    let Some(snapshot) = hub.layout_snapshot().await else {
        debug!(
            widget_id = %widget_id,
            operation = %operation,
            "Shadow authorization skipped: current layout not received"
        );
        return;
    };

    match authorize_registered_operation(&snapshot, widget_id, operation) {
        Ok(widget) => {
            debug!(
                widget_id = %widget_id,
                operation = %operation,
                widget_type = %widget.widget_type,
                "Rust shadow authorization: allowed"
            );
        }
        Err(reason) => {
            warn!(
                widget_id = %widget_id,
                operation = %operation,
                reason = ?reason,
                "Rust shadow authorization mismatch; forwarding unchanged"
            );
        }
    }
}

fn js_string(value: &serde_json::Value) -> String {
    match value {
        serde_json::Value::Null => "null".to_owned(),
        serde_json::Value::Bool(value) => value.to_string(),
        serde_json::Value::Number(value) => value.to_string(),
        serde_json::Value::String(value) => value.clone(),
        serde_json::Value::Array(items) => items
            .iter()
            .map(|item| {
                if item.is_null() {
                    String::new()
                } else {
                    js_string(item)
                }
            })
            .collect::<Vec<_>>()
            .join(","),
        serde_json::Value::Object(_) => "[object Object]".to_owned(),
    }
}

fn js_truthy(value: &serde_json::Value) -> bool {
    match value {
        serde_json::Value::Null => false,
        serde_json::Value::Bool(value) => *value,
        serde_json::Value::Number(value) => value.as_f64().is_some_and(|number| number != 0.0),
        serde_json::Value::String(value) => !value.is_empty(),
        serde_json::Value::Array(_) | serde_json::Value::Object(_) => true,
    }
}

fn js_number(value: &serde_json::Value) -> Option<f64> {
    let number = match value {
        serde_json::Value::Null => 0.0,
        serde_json::Value::Bool(value) => {
            if *value {
                1.0
            } else {
                0.0
            }
        }
        serde_json::Value::Number(value) => value.as_f64()?,
        serde_json::Value::String(value) => {
            let text = value.trim();
            if text.is_empty() {
                0.0
            } else {
                text.parse::<f64>().ok()?
            }
        }
        serde_json::Value::Array(_) => {
            let text = js_string(value);
            let text = text.trim();
            if text.is_empty() {
                0.0
            } else {
                text.parse::<f64>().ok()?
            }
        }
        serde_json::Value::Object(_) => return None,
    };

    number.is_finite().then_some(number)
}

fn apply_rust_kv_set<F>(
    manager: &crate::state_manager::StateManager,
    widget_type: &str,
    widget_id: &str,
    args: &serde_json::Value,
    local_day: F,
) -> Result<(), String>
where
    F: FnOnce() -> String,
{
    let done = if widget_type == "pomodoro" {
        args.get("done")
            .filter(|value| js_truthy(value))
            .map(|value| {
                js_number(value)
                    .ok_or_else(|| "Pomodoro done değeri geçerli bir sayı değil".to_owned())
            })
            .transpose()?
    } else {
        None
    };

    let day = if done.is_some() {
        Some(local_day())
    } else {
        None
    };

    manager
        .kv_set(
            widget_id,
            args.get("v").unwrap_or(&serde_json::Value::Null),
            done,
            day.as_deref(),
        )
        .map_err(|error| error.to_string())
}

#[cfg(windows)]
fn local_day() -> String {
    #[repr(C)]
    struct NativeSystemTime {
        year: u16,
        month: u16,
        day_of_week: u16,
        day: u16,
        hour: u16,
        minute: u16,
        second: u16,
        milliseconds: u16,
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GetLocalTime(system_time: *mut NativeSystemTime);
    }

    let mut value = NativeSystemTime {
        year: 0,
        month: 0,
        day_of_week: 0,
        day: 0,
        hour: 0,
        minute: 0,
        second: 0,
        milliseconds: 0,
    };

    unsafe {
        GetLocalTime(&mut value);
    }

    format!("{:04}-{:02}-{:02}", value.year, value.month, value.day)
}

#[cfg(not(windows))]
fn local_day() -> String {
    let days = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
        / 86400;

    let z = days + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let mut year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = mp + if mp < 10 { 3 } else { -9 };
    year += if month <= 2 { 1 } else { 0 };

    format!("{:04}-{:02}-{:02}", year, month, day)
}

async fn reject_unauthorized_operation(
    message: &AxumMessage,
    hub: &HubRuntime,
) -> Option<AxumMessage> {
    let AxumMessage::Text(text) = message else {
        return None;
    };

    let Ok(value) = serde_json::from_str::<serde_json::Value>(text.as_str()) else {
        return None;
    };

    if value.get("t").and_then(serde_json::Value::as_str) != Some("op") {
        return None;
    }

    let reject = |reason: &str| {
        let mut response = serde_json::json!({
            "t": "r",
            "e": reason
        });

        if let Some(id) = value.get("id") {
            response["id"] = id.clone();
        }

        AxumMessage::Text(response.to_string().into())
    };

    let Some(widget_id) = value.get("w").and_then(serde_json::Value::as_str) else {
        return Some(reject("Widget kimliği eksik"));
    };

    let Some(operation) = value.get("op").and_then(serde_json::Value::as_str) else {
        return Some(reject("İşlem bilgisi eksik"));
    };

    let Some(layout) = hub.layout_snapshot().await else {
        return Some(reject("Düzen henüz hazır değil"));
    };

    match authorize_registered_operation(&layout, widget_id, operation) {
        Ok(_) => None,
        Err(
            crate::hub::permissions::PermissionError::WidgetNotInLayout
            | crate::hub::permissions::PermissionError::UnknownWidgetType,
        ) => Some(reject("Bu widget artık panelde yok")),
        Err(_) => Some(reject("Bu widget'ın buna yetkisi yok")),
    }
}
async fn observe_client_message(
    message: AxumMessage,
    hub: &HubRuntime,
    state_manager: &crate::state_manager::StateManager,
    client_id: u64,
) -> AxumMessage {
    let AxumMessage::Text(text) = &message else {
        return message;
    };

    let Ok(mut value) = serde_json::from_str::<serde_json::Value>(text.as_str()) else {
        return message;
    };

    let had_marker = value
        .as_object_mut()
        .and_then(|object| object.remove("_rustPersisted"))
        .is_some();

    hub.touch(client_id);

    let mut persisted = false;

    match value.get("t").and_then(serde_json::Value::as_str) {
        Some("sub") => {
            if let Some(ids) = value.get("ids").and_then(serde_json::Value::as_array) {
                let widget_ids = ids
                    .iter()
                    .take(crate::protocol::MAX_WIDGET_SUBSCRIPTIONS)
                    .map(js_string)
                    .collect();

                hub.set_subscriptions(client_id, widget_ids);
            }
        }
        Some("face") => {
            hub.set_flags(
                client_id,
                None,
                None,
                Some(value.get("d").and_then(serde_json::Value::as_bool) == Some(true)),
            );
        }
        Some("op") => {
            if let (Some(widget_id), Some(operation)) = (
                value.get("w").and_then(serde_json::Value::as_str),
                value.get("op").and_then(serde_json::Value::as_str),
            ) {
                if let Some(layout) = hub.layout_snapshot().await {
                    if let Ok(widget) =
                        authorize_registered_operation(&layout, widget_id, operation)
                    {
                        if operation == "kv.set" {
                            let empty_args = serde_json::Value::Null;
                            let args = value.get("a").unwrap_or(&empty_args);

                            match apply_rust_kv_set(
                                state_manager,
                                &widget.widget_type,
                                widget_id,
                                args,
                                local_day,
                            ) {
                                Ok(()) => persisted = true,
                                Err(error) => {
                                    warn!(
                                        widget_id = %widget_id,
                                        widget_type = %widget.widget_type,
                                        error = %error,
                                        "Rust kv.set persistence mismatch; forwarding unchanged"
                                    );
                                }
                            }
                        }

                        let enabled = value
                            .get("a")
                            .and_then(|args| args.get("on"))
                            .is_some_and(js_truthy);

                        match operation {
                            "audio.ptt" => {
                                hub.set_flags(client_id, Some(enabled), None, None);
                            }
                            "listen.set" => {
                                hub.set_flags(client_id, None, Some(enabled), None);
                            }
                            _ => {}
                        }
                    }
                }
            }
        }
        _ => {}
    }

    if persisted {
        if let Ok(token) = std::env::var("MASADECK_RUST_INTERNAL_TOKEN") {
            if !token.is_empty() {
                value["_rustPersisted"] = serde_json::Value::String(token);
            }
        }
    }

    if had_marker || persisted {
        let normalized = serde_json::to_string(&value).unwrap_or_else(|_| text.to_string());

        AxumMessage::Text(normalized.into())
    } else {
        message
    }
}
async fn execute_local_kv_set(
    message: &AxumMessage,
    hub: &HubRuntime,
    state_manager: &crate::state_manager::StateManager,
    internal_token: Option<&str>,
) -> Option<(AxumMessage, Option<AxumMessage>)> {
    let AxumMessage::Text(text) = message else {
        return None;
    };

    let Ok(value) = serde_json::from_str::<serde_json::Value>(text.as_str()) else {
        return None;
    };

    if value.get("t").and_then(serde_json::Value::as_str) != Some("op")
        || value.get("op").and_then(serde_json::Value::as_str) != Some("kv.set")
    {
        return None;
    }

    let Some(internal_token) = internal_token.filter(|token| !token.is_empty()) else {
        return None;
    };

    let response = |error: Option<String>| {
        let mut result = serde_json::json!({"t": "r"});

        if let Some(id) = value.get("id") {
            result["id"] = id.clone();
        }

        match error {
            Some(error) => result["e"] = serde_json::Value::String(error),
            None => result["ok"] = serde_json::Value::from(1),
        }

        AxumMessage::Text(result.to_string().into())
    };

    let Some(widget_id) = value.get("w").and_then(serde_json::Value::as_str) else {
        return Some((response(Some("Widget kimliği eksik".to_owned())), None));
    };

    let Some(layout) = hub.layout_snapshot().await else {
        return Some((response(Some("Düzen henüz hazır değil".to_owned())), None));
    };

    let widget = match authorize_registered_operation(&layout, widget_id, "kv.set") {
        Ok(widget) => widget,
        Err(
            crate::hub::permissions::PermissionError::WidgetNotInLayout
            | crate::hub::permissions::PermissionError::UnknownWidgetType,
        ) => {
            return Some((response(Some("Bu widget artık panelde yok".to_owned())), None));
        }
        Err(_) => {
            return Some((response(Some("Bu widget'ın buna yetkisi yok".to_owned())), None));
        }
    };

    let empty_args = serde_json::Value::Null;
    let args = value.get("a").unwrap_or(&empty_args);

    if let Err(error) = apply_rust_kv_set(
        state_manager,
        &widget.widget_type,
        widget_id,
        args,
        local_day,
    ) {
        return Some((response(Some(error)), None));
    }

    let mut mirrored = value.clone();

    if let Some(object) = mirrored.as_object_mut() {
        object.remove("id");
        object.insert(
            "_rustPersisted".to_owned(),
            serde_json::Value::String(internal_token.to_owned()),
        );
    }

    let Ok(mirrored_text) = serde_json::to_string(&mirrored) else {
        return Some((response(Some("Eşitleme mesajı oluşturulamadı".to_owned())), None));
    };

    Some((
        response(None),
        Some(AxumMessage::Text(mirrored_text.into())),
    ))
}
async fn websocket_tunnel(browser: WebSocket, state: std::sync::Arc<AppState>) {
    // `legacy_base` is an HTTP origin used by the ordinary HTTP proxy. The
    // WebSocket client connector requires a ws:// or wss:// URI; passing the
    // http:// origin here fails with UnsupportedUrlScheme before the handshake.
    let legacy_ws_url = match legacy_websocket_url(&state.legacy_base) {
        Some(url) => url,
        None => {
            warn!(legacy_base = %state.legacy_base, "Invalid legacy WebSocket backend URL");
            let mut browser = browser;
            let _ = browser.send(AxumMessage::Close(None)).await;
            return;
        }
    };
    let mut request = match legacy_ws_url.as_str().into_client_request() {
        Ok(request) => request,
        Err(error) => {
            warn!(error = %error, "Could not create legacy WebSocket request");
            let mut browser = browser;
            let _ = browser.send(AxumMessage::Close(None)).await;
            return;
        }
    };
    let legacy_origin = match state.legacy_base.parse::<WsHeaderValue>() {
        Ok(origin) => origin,
        Err(error) => {
            warn!(error = %error, "Invalid legacy Origin configuration");
            return;
        }
    };
    request
        .headers_mut()
        .insert(WsHeaderName::from_static("origin"), legacy_origin);

    // Validate and extract the loopback TCP target from the *actual* request URI.
    // We deliberately establish TCP ourselves and use client_async for the
    // WebSocket handshake. This avoids connect_async's URL-to-port resolution
    // path while keeping the ws:// URI and Origin header in the handshake.
    let request_uri = request.uri().clone();
    let (host, port) = match legacy_tcp_target(&request_uri.to_string()) {
        Some(target) => target,
        None => {
            warn!(request_uri = %request_uri, scheme = ?request_uri.scheme_str(),
                "Legacy WebSocket request did not resolve to an allowed ws loopback target");
            let mut browser = browser;
            let _ = browser.send(AxumMessage::Close(None)).await;
            return;
        }
    };

    debug!(upstream = %legacy_ws_url, request_uri = %request_uri,
        scheme = ?request_uri.scheme_str(), host = %host, port = port,
        "Connecting to legacy WebSocket via explicit TCP");

    let upstream_tcp = match tokio::net::TcpStream::connect((host.as_str(), port)).await {
        Ok(stream) => stream,
        Err(error) => {
            warn!(upstream = %legacy_ws_url, host = %host, port = port,
                error = %error, "Could not open TCP connection to legacy WebSocket backend");
            let mut browser = browser;
            let _ = browser.send(AxumMessage::Close(None)).await;
            return;
        }
    };

    let (legacy, handshake_response) = match client_async(request, upstream_tcp).await {
        Ok(connection) => connection,
        Err(error) => {
            warn!(upstream = %legacy_ws_url, error = %error,
                "Legacy WebSocket handshake failed");
            let mut browser = browser;
            let _ = browser.send(AxumMessage::Close(None)).await;
            return;
        }
    };

    debug!(upstream = %legacy_ws_url, status = %handshake_response.status(),
        "Rust WebSocket compatibility tunnel opened");
    let client_id = state.hub.connect();
    let (client_outbound, mut client_outbound_rx) = tokio::sync::mpsc::unbounded_channel();
    state.hub.attach_outbound(client_id, client_outbound);
    let (mut browser_tx, mut browser_rx) = browser.split();
    let (mut legacy_tx, mut legacy_rx) = legacy.split();

    let mut inbound_rate = MessageRateLimiter::new();
    loop {
        tokio::select! {
            incoming = browser_rx.next() => {
                let Some(Ok(message)) = incoming else { break; };
                let is_close = matches!(&message, AxumMessage::Close(_));
                let message = match guard_inbound_message(message, &mut inbound_rate) {
                    Some(message) => message,
                    None => continue,
                };
                if let Some(rejection) = reject_unauthorized_operation(&message, &state.hub).await {
                    if browser_tx.send(rejection).await.is_err() {
                        break;
                    }
                    continue;
                }
                if let Some(response) =
                    execute_local_kv_set(&message, &state.hub, &state.state_manager).await
                {
                    if browser_tx.send(response).await.is_err() {
                        break;
                    }
                    continue;
                }

                let message = observe_client_message(message, &state.hub, &state.state_manager, client_id).await;
                audit_operation_message(&message, &state.hub).await;
                let Some(message) = to_legacy(message) else { break; };
                if legacy_tx.send(message).await.is_err() || is_close { break; }
            }
            outgoing = client_outbound_rx.recv() => {
                let Some(message) = outgoing else { break; };
                if browser_tx
                    .send(AxumMessage::Text(message.to_string().into()))
                    .await
                    .is_err()
                {
                    break;
                }
            }
            outgoing = legacy_rx.next() => {
                let Some(Ok(message)) = outgoing else { break; };
                let is_close = matches!(&message, WsMessage::Close(_));
                observe_legacy_layout(&message, &state.hub).await;
                let Some(message) = to_browser(message) else { break; };
                if browser_tx.send(message).await.is_err() || is_close { break; }
            }
        }
    }
    let _ = state.hub.disconnect(client_id);
}

fn legacy_tcp_target(raw_uri: &str) -> Option<(String, u16)> {
    let uri: axum::http::Uri = raw_uri.parse().ok()?;
    if uri.scheme_str() != Some("ws") {
        return None;
    }
    let host = uri.host()?;
    // This gateway's legacy backend is intentionally loopback-only.
    if host != "127.0.0.1" && host != "localhost" {
        return None;
    }
    let port = uri.port_u16().unwrap_or(80);
    Some((host.to_owned(), port))
}

/// Mirrors the Node hub's fixed one-second per-client message budget.
#[derive(Debug)]
struct MessageRateLimiter {
    window_started: Instant,
    count: u16,
}

impl MessageRateLimiter {
    fn new() -> Self {
        Self {
            window_started: Instant::now(),
            count: 0,
        }
    }

    fn allow_at(&mut self, now: Instant) -> bool {
        if now.duration_since(self.window_started) >= Duration::from_secs(1) {
            self.window_started = now;
            self.count = 0;
        }
        if self.count >= crate::protocol::MAX_MESSAGES_PER_SECOND {
            return false;
        }
        self.count += 1;
        true
    }
}

/// Apply the Node hub's subscription cap at the Rust boundary as well.
/// Values are kept intact; Node still performs its original String() coercion
/// and widget authorization after the tunnel.
fn guard_inbound_message(
    message: AxumMessage,
    limiter: &mut MessageRateLimiter,
) -> Option<AxumMessage> {
    let is_data = matches!(&message, AxumMessage::Text(_) | AxumMessage::Binary(_));
    if is_data && !limiter.allow_at(Instant::now()) {
        debug!(
            limit = crate::protocol::MAX_MESSAGES_PER_SECOND,
            "Dropping inbound WebSocket message above per-client rate limit"
        );
        return None;
    }

    match message {
        AxumMessage::Text(text) => {
            let parsed = serde_json::from_str::<serde_json::Value>(text.as_str());
            let Ok(mut value) = parsed else {
                return Some(AxumMessage::Text(text));
            };
            let is_sub = value.get("t").and_then(serde_json::Value::as_str) == Some("sub");
            if !is_sub {
                return Some(AxumMessage::Text(text));
            }
            let Some(ids) = value
                .get_mut("ids")
                .and_then(serde_json::Value::as_array_mut)
            else {
                return Some(AxumMessage::Text(text));
            };
            if ids.len() <= crate::protocol::MAX_WIDGET_SUBSCRIPTIONS {
                return Some(AxumMessage::Text(text));
            }
            ids.truncate(crate::protocol::MAX_WIDGET_SUBSCRIPTIONS);
            let normalized = serde_json::to_string(&value).unw//! Compatibility gateway for routes not yet migrated to native Rust handlers.
//!
//! The Rust listener remains the browser-facing entry point. Until a legacy
//! endpoint has a tested Rust implementation, requests are streamed to the
//! existing Node service on loopback. This keeps route semantics and uploads
//! intact during the incremental migration.

use std::{
    io,
    time::{Duration, Instant},
};

use axum::{
    body::Body,
    extract::{
        ws::{CloseFrame as AxumCloseFrame, Message as AxumMessage, WebSocket, WebSocketUpgrade},
        Request, State,
    },
    http::{header, HeaderMap, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
};
use futures_util::{SinkExt, StreamExt, TryStreamExt};
use tokio_tungstenite::{
    client_async,
    tungstenite::{
        client::IntoClientRequest,
        http::{HeaderName as WsHeaderName, HeaderValue as WsHeaderValue},
        protocol::{frame::coding::CloseCode as WsCloseCode, CloseFrame as WsCloseFrame},
        Message as WsMessage,
    },
};
use tracing::{debug, warn};

use crate::http_local::{public_relative_path, static_file, AppState};
use crate::hub::{permissions::authorize_registered_operation, runtime::HubRuntime};

const HOP_BY_HOP: [&str; 8] = [
    "connection",
    "keep-alive",
    "proxy-authenticate",
    "proxy-authorization",
    "te",
    "trailer",
    "transfer-encoding",
    "upgrade",
];

/// Serves public static files directly from Rust and streams every other
/// compatibility route to the still-authoritative Node service.
pub async fn dispatch(State(state): State<std::sync::Arc<AppState>>, request: Request) -> Response {
    let method = request.method().clone();
    let uri = request.uri().clone();

    if public_relative_path(uri.path()).is_some() {
        return static_file(State(state), method, uri).await;
    }

    proxy_http(request, state).await
}

async fn proxy_http(request: Request, state: std::sync::Arc<AppState>) -> Response {
    let (parts, body) = request.into_parts();
    let target = format!("{}{}", state.legacy_base, parts.uri);

    let mut headers = parts.headers;
    for name in HOP_BY_HOP {
        headers.remove(name);
    }
    headers.remove(header::HOST);
    headers.remove(header::CONTENT_LENGTH);

    // The browser is talking to the Rust loopback port. The legacy server has
    // its own strict Host/Origin allowlist on port 8787, so rewrite only Origin
    // to the fixed loopback backend; never forward a user-controlled host.
    if headers.contains_key(header::ORIGIN) {
        if let Ok(origin) = HeaderValue::from_str(&state.legacy_base) {
            headers.insert(header::ORIGIN, origin);
        }
    }

    let stream = body.into_data_stream().map_err(io::Error::other);
    let body = reqwest::Body::wrap_stream(stream);

    let builder = state
        .proxy_client
        .request(parts.method, target)
        .headers(headers)
        .body(body);

    // Do not follow OAuth redirects: the browser must receive the original 302.
    let response = match builder.send().await {
        Ok(response) => response,
        Err(error) => {
            warn!(error = %error, "Legacy HTTP backend is unavailable");
            return gateway_error();
        }
    };

    let status = response.status();
    let source_headers = response.headers().clone();
    let stream = response.bytes_stream().map_err(io::Error::other);
    let mut output = Response::new(Body::from_stream(stream));
    *output.status_mut() = status;

    for (name, value) in source_headers.iter() {
        if is_hop_by_hop(name.as_str()) {
            continue;
        }
        output.headers_mut().insert(name.clone(), value.clone());
    }
    output
}

fn is_hop_by_hop(name: &str) -> bool {
    HOP_BY_HOP
        .iter()
        .any(|candidate| name.eq_ignore_ascii_case(candidate))
}

fn gateway_error() -> Response {
    let mut response = (
        StatusCode::SERVICE_UNAVAILABLE,
        "MasaDeck eski islev sunucusuna ulasilamiyor. 8787 portundaki Node servisini baslatin.",
    )
        .into_response();
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// The local admin WebSocket is tunneled to the legacy hub for now. The
/// existing hub still enforces widget permissions, subscription limits and
/// per-client operation rules; TLS phone sessions remain on Node's 8788 port.
pub async fn websocket(
    State(state): State<std::sync::Arc<AppState>>,
    headers: HeaderMap,
    upgrade: WebSocketUpgrade,
) -> Response {
    if !headers.contains_key(header::ORIGIN) {
        return (StatusCode::FORBIDDEN, "WebSocket Origin gerekli").into_response();
    }

    upgrade
        .max_message_size(crate::protocol::MAX_MESSAGE_BYTES)
        .max_frame_size(crate::protocol::MAX_MESSAGE_BYTES)
        .max_write_buffer_size(1024 * 1024)
        .on_upgrade(move |socket| websocket_tunnel(socket, state))
}

fn legacy_websocket_url(legacy_base: &str) -> Option<String> {
    let authority = legacy_base.strip_prefix("http://")?;
    if authority.is_empty()
        || authority.contains('/')
        || authority.contains('@')
        || authority.contains('?')
        || authority.contains('#')
    {
        return None;
    }
    Some(format!("ws://{authority}/ws"))
}

async fn observe_legacy_layout(message: &WsMessage, hub: &HubRuntime) {
    let WsMessage::Text(text) = message else {
        return;
    };

    let Ok(value) = serde_json::from_str::<serde_json::Value>(text.as_str()) else {
        return;
    };

    if value.get("t").and_then(serde_json::Value::as_str) != Some("layout") {
        return;
    }

    if value
        .get("pages")
        .and_then(serde_json::Value::as_array)
        .is_none()
    {
        return;
    }

    hub.update_layout(value).await;
}

async fn audit_operation_message(message: &AxumMessage, hub: &HubRuntime) {
    let AxumMessage::Text(text) = message else {
        return;
    };

    let Ok(value) = serde_json::from_str::<serde_json::Value>(text.as_str()) else {
        return;
    };

    if value.get("t").and_then(serde_json::Value::as_str) != Some("op") {
        return;
    }

    let Some(widget_id) = value.get("w").and_then(serde_json::Value::as_str) else {
        return;
    };

    let Some(operation) = value.get("op").and_then(serde_json::Value::as_str) else {
        return;
    };

    let Some(snapshot) = hub.layout_snapshot().await else {
        debug!(
            widget_id = %widget_id,
            operation = %operation,
            "Shadow authorization skipped: current layout not received"
        );
        return;
    };

    match authorize_registered_operation(&snapshot, widget_id, operation) {
        Ok(widget) => {
            debug!(
                widget_id = %widget_id,
                operation = %operation,
                widget_type = %widget.widget_type,
                "Rust shadow authorization: allowed"
            );
        }
        Err(reason) => {
            warn!(
                widget_id = %widget_id,
                operation = %operation,
                reason = ?reason,
                "Rust shadow authorization mismatch; forwarding unchanged"
            );
        }
    }
}

fn js_string(value: &serde_json::Value) -> String {
    match value {
        serde_json::Value::Null => "null".to_owned(),
        serde_json::Value::Bool(value) => value.to_string(),
        serde_json::Value::Number(value) => value.to_string(),
        serde_json::Value::String(value) => value.clone(),
        serde_json::Value::Array(items) => items
            .iter()
            .map(|item| {
                if item.is_null() {
                    String::new()
                } else {
                    js_string(item)
                }
            })
            .collect::<Vec<_>>()
            .join(","),
        serde_json::Value::Object(_) => "[object Object]".to_owned(),
    }
}

fn js_truthy(value: &serde_json::Value) -> bool {
    match value {
        serde_json::Value::Null => false,
        serde_json::Value::Bool(value) => *value,
        serde_json::Value::Number(value) => value.as_f64().is_some_and(|number| number != 0.0),
        serde_json::Value::String(value) => !value.is_empty(),
        serde_json::Value::Array(_) | serde_json::Value::Object(_) => true,
    }
}

fn js_number(value: &serde_json::Value) -> Option<f64> {
    let number = match value {
        serde_json::Value::Null => 0.0,
        serde_json::Value::Bool(value) => {
            if *value {
                1.0
            } else {
                0.0
            }
        }
        serde_json::Value::Number(value) => value.as_f64()?,
        serde_json::Value::String(value) => {
            let text = value.trim();
            if text.is_empty() {
                0.0
            } else {
                text.parse::<f64>().ok()?
            }
        }
        serde_json::Value::Array(_) => {
            let text = js_string(value);
            let text = text.trim();
            if text.is_empty() {
                0.0
            } else {
                text.parse::<f64>().ok()?
            }
        }
        serde_json::Value::Object(_) => return None,
    };

    number.is_finite().then_some(number)
}

fn apply_rust_kv_set<F>(
    manager: &crate::state_manager::StateManager,
    widget_type: &str,
    widget_id: &str,
    args: &serde_json::Value,
    local_day: F,
) -> Result<(), String>
where
    F: FnOnce() -> String,
{
    let done = if widget_type == "pomodoro" {
        args.get("done")
            .filter(|value| js_truthy(value))
            .map(|value| {
                js_number(value)
                    .ok_or_else(|| "Pomodoro done değeri geçerli bir sayı değil".to_owned())
            })
            .transpose()?
    } else {
        None
    };

    let day = if done.is_some() {
        Some(local_day())
    } else {
        None
    };

    manager
        .kv_set(
            widget_id,
            args.get("v").unwrap_or(&serde_json::Value::Null),
            done,
            day.as_deref(),
        )
        .map_err(|error| error.to_string())
}

#[cfg(windows)]
fn local_day() -> String {
    #[repr(C)]
    struct NativeSystemTime {
        year: u16,
        month: u16,
        day_of_week: u16,
        day: u16,
        hour: u16,
        minute: u16,
        second: u16,
        milliseconds: u16,
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GetLocalTime(system_time: *mut NativeSystemTime);
    }

    let mut value = NativeSystemTime {
        year: 0,
        month: 0,
        day_of_week: 0,
        day: 0,
        hour: 0,
        minute: 0,
        second: 0,
        milliseconds: 0,
    };

    unsafe {
        GetLocalTime(&mut value);
    }

    format!("{:04}-{:02}-{:02}", value.year, value.month, value.day)
}

#[cfg(not(windows))]
fn local_day() -> String {
    let days = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
        / 86400;

    let z = days + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let mut year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = mp + if mp < 10 { 3 } else { -9 };
    year += if month <= 2 { 1 } else { 0 };

    format!("{:04}-{:02}-{:02}", year, month, day)
}

async fn reject_unauthorized_operation(
    message: &AxumMessage,
    hub: &HubRuntime,
) -> Option<AxumMessage> {
    let AxumMessage::Text(text) = message else {
        return None;
    };

    let Ok(value) = serde_json::from_str::<serde_json::Value>(text.as_str()) else {
        return None;
    };

    if value.get("t").and_then(serde_json::Value::as_str) != Some("op") {
        return None;
    }

    let reject = |reason: &str| {
        let mut response = serde_json::json!({
            "t": "r",
            "e": reason
        });

        if let Some(id) = value.get("id") {
            response["id"] = id.clone();
        }

        AxumMessage::Text(response.to_string().into())
    };

    let Some(widget_id) = value.get("w").and_then(serde_json::Value::as_str) else {
        return Some(reject("Widget kimliği eksik"));
    };

    let Some(operation) = value.get("op").and_then(serde_json::Value::as_str) else {
        return Some(reject("İşlem bilgisi eksik"));
    };

    let Some(layout) = hub.layout_snapshot().await else {
        return Some(reject("Düzen henüz hazır değil"));
    };

    match authorize_registered_operation(&layout, widget_id, operation) {
        Ok(_) => None,
        Err(
            crate::hub::permissions::PermissionError::WidgetNotInLayout
            | crate::hub::permissions::PermissionError::UnknownWidgetType,
        ) => Some(reject("Bu widget artık panelde yok")),
        Err(_) => Some(reject("Bu widget'ın buna yetkisi yok")),
    }
}
async fn observe_client_message(
    message: AxumMessage,
    hub: &HubRuntime,
    state_manager: &crate::state_manager::StateManager,
    client_id: u64,
) -> AxumMessage {
    let AxumMessage::Text(text) = &message else {
        return message;
    };

    let Ok(mut value) = serde_json::from_str::<serde_json::Value>(text.as_str()) else {
        return message;
    };

    let had_marker = value
        .as_object_mut()
        .and_then(|object| object.remove("_rustPersisted"))
        .is_some();

    hub.touch(client_id);

    let mut persisted = false;

    match value.get("t").and_then(serde_json::Value::as_str) {
        Some("sub") => {
            if let Some(ids) = value.get("ids").and_then(serde_json::Value::as_array) {
                let widget_ids = ids
                    .iter()
                    .take(crate::protocol::MAX_WIDGET_SUBSCRIPTIONS)
                    .map(js_string)
                    .collect();

                hub.set_subscriptions(client_id, widget_ids);
            }
        }
        Some("face") => {
            hub.set_flags(
                client_id,
                None,
                None,
                Some(value.get("d").and_then(serde_json::Value::as_bool) == Some(true)),
            );
        }
        Some("op") => {
            if let (Some(widget_id), Some(operation)) = (
                value.get("w").and_then(serde_json::Value::as_str),
                value.get("op").and_then(serde_json::Value::as_str),
            ) {
                if let Some(layout) = hub.layout_snapshot().await {
                    if let Ok(widget) =
                        authorize_registered_operation(&layout, widget_id, operation)
                    {
                        if operation == "kv.set" {
                            let empty_args = serde_json::Value::Null;
                            let args = value.get("a").unwrap_or(&empty_args);

                            match apply_rust_kv_set(
                                state_manager,
                                &widget.widget_type,
                                widget_id,
                                args,
                                local_day,
                            ) {
                                Ok(()) => persisted = true,
                                Err(error) => {
                                    warn!(
                                        widget_id = %widget_id,
                                        widget_type = %widget.widget_type,
                                        error = %error,
                                        "Rust kv.set persistence mismatch; forwarding unchanged"
                                    );
                                }
                            }
                        }

                        let enabled = value
                            .get("a")
                            .and_then(|args| args.get("on"))
                            .is_some_and(js_truthy);

                        match operation {
                            "audio.ptt" => {
                                hub.set_flags(client_id, Some(enabled), None, None);
                            }
                            "listen.set" => {
                                hub.set_flags(client_id, None, Some(enabled), None);
                            }
                            _ => {}
                        }
                    }
                }
            }
        }
        _ => {}
    }

    if persisted {
        if let Ok(token) = std::env::var("MASADECK_RUST_INTERNAL_TOKEN") {
            if !token.is_empty() {
                value["_rustPersisted"] = serde_json::Value::String(token);
            }
        }
    }

    if had_marker || persisted {
        let normalized = serde_json::to_string(&value).unwrap_or_else(|_| text.to_string());

        AxumMessage::Text(normalized.into())
    } else {
        message
    }
}
async fn execute_local_kv_set(
    message: &AxumMessage,
    hub: &HubRuntime,
    state_manager: &crate::state_manager::StateManager,
    internal_token: Option<&str>,
) -> Option<(AxumMessage, Option<AxumMessage>)> {
    let AxumMessage::Text(text) = message else {
        return None;
    };

    let Ok(value) = serde_json::from_str::<serde_json::Value>(text.as_str()) else {
        return None;
    };

    if value.get("t").and_then(serde_json::Value::as_str) != Some("op")
        || value.get("op").and_then(serde_json::Value::as_str) != Some("kv.set")
    {
        return None;
    }

    let Some(internal_token) = internal_token.filter(|token| !token.is_empty()) else {
        return None;
    };

    let response = |error: Option<String>| {
        let mut result = serde_json::json!({"t": "r"});

        if let Some(id) = value.get("id") {
            result["id"] = id.clone();
        }

        match error {
            Some(error) => result["e"] = serde_json::Value::String(error),
            None => result["ok"] = serde_json::Value::from(1),
        }

        AxumMessage::Text(result.to_string().into())
    };

    let Some(widget_id) = value.get("w").and_then(serde_json::Value::as_str) else {
        return Some((response(Some("Widget kimliği eksik".to_owned())), None));
    };

    let Some(layout) = hub.layout_snapshot().await else {
        return Some((response(Some("Düzen henüz hazır değil".to_owned())), None));
    };

    let widget = match authorize_registered_operation(&layout, widget_id, "kv.set") {
        Ok(widget) => widget,
        Err(
            crate::hub::permissions::PermissionError::WidgetNotInLayout
            | crate::hub::permissions::PermissionError::UnknownWidgetType,
        ) => {
            return Some((response(Some("Bu widget artık panelde yok".to_owned())), None));
        }
        Err(_) => {
            return Some((response(Some("Bu widget'ın buna yetkisi yok".to_owned())), None));
        }
    };

    let empty_args = serde_json::Value::Null;
    let args = value.get("a").unwrap_or(&empty_args);

    if let Err(error) = apply_rust_kv_set(
        state_manager,
        &widget.widget_type,
        widget_id,
        args,
        local_day,
    ) {
        return Some((response(Some(error)), None));
    }

    let mut mirrored = value.clone();

    if let Some(object) = mirrored.as_object_mut() {
        object.remove("id");
        object.insert(
            "_rustPersisted".to_owned(),
            serde_json::Value::String(internal_token.to_owned()),
        );
    }

    let Ok(mirrored_text) = serde_json::to_string(&mirrored) else {
        return Some((response(Some("Eşitleme mesajı oluşturulamadı".to_owned())), None));
    };

    Some((
        response(None),
        Some(AxumMessage::Text(mirrored_text.into())),
    ))
}
async fn websocket_tunnel(browser: WebSocket, state: std::sync::Arc<AppState>) {
    // `legacy_base` is an HTTP origin used by the ordinary HTTP proxy. The
    // WebSocket client connector requires a ws:// or wss:// URI; passing the
    // http:// origin here fails with UnsupportedUrlScheme before the handshake.
    let legacy_ws_url = match legacy_websocket_url(&state.legacy_base) {
        Some(url) => url,
        None => {
            warn!(legacy_base = %state.legacy_base, "Invalid legacy WebSocket backend URL");
            let mut browser = browser;
            let _ = browser.send(AxumMessage::Close(None)).await;
            return;
        }
    };
    let mut request = match legacy_ws_url.as_str().into_client_request() {
        Ok(request) => request,
        Err(error) => {
            warn!(error = %error, "Could not create legacy WebSocket request");
            let mut browser = browser;
            let _ = browser.send(AxumMessage::Close(None)).await;
            return;
        }
    };
    let legacy_origin = match state.legacy_base.parse::<WsHeaderValue>() {
        Ok(origin) => origin,
        Err(error) => {
            warn!(error = %error, "Invalid legacy Origin configuration");
            return;
        }
    };
    request
        .headers_mut()
        .insert(WsHeaderName::from_static("origin"), legacy_origin);

    // Validate and extract the loopback TCP target from the *actual* request URI.
    // We deliberately establish TCP ourselves and use client_async for the
    // WebSocket handshake. This avoids connect_async's URL-to-port resolution
    // path while keeping the ws:// URI and Origin header in the handshake.
    let request_uri = request.uri().clone();
    let (host, port) = match legacy_tcp_target(&request_uri.to_string()) {
        Some(target) => target,
        None => {
            warn!(request_uri = %request_uri, scheme = ?request_uri.scheme_str(),
                "Legacy WebSocket request did not resolve to an allowed ws loopback target");
            let mut browser = browser;
            let _ = browser.send(AxumMessage::Close(None)).await;
            return;
        }
    };

    debug!(upstream = %legacy_ws_url, request_uri = %request_uri,
        scheme = ?request_uri.scheme_str(), host = %host, port = port,
        "Connecting to legacy WebSocket via explicit TCP");

    let upstream_tcp = match tokio::net::TcpStream::connect((host.as_str(), port)).await {
        Ok(stream) => stream,
        Err(error) => {
            warn!(upstream = %legacy_ws_url, host = %host, port = port,
                error = %error, "Could not open TCP connection to legacy WebSocket backend");
            let mut browser = browser;
            let _ = browser.send(AxumMessage::Close(None)).await;
            return;
        }
    };

    let (legacy, handshake_response) = match client_async(request, upstream_tcp).await {
        Ok(connection) => connection,
        Err(error) => {
            warn!(upstream = %legacy_ws_url, error = %error,
                "Legacy WebSocket handshake failed");
            let mut browser = browser;
            let _ = browser.send(AxumMessage::Close(None)).await;
            return;
        }
    };

    debug!(upstream = %legacy_ws_url, status = %handshake_response.status(),
        "Rust WebSocket compatibility tunnel opened");
    let client_id = state.hub.connect();
    let (client_outbound, mut client_outbound_rx) = tokio::sync::mpsc::unbounded_channel();
    state.hub.attach_outbound(client_id, client_outbound);
    let (mut browser_tx, mut browser_rx) = browser.split();
    let (mut legacy_tx, mut legacy_rx) = legacy.split();

    let mut inbound_rate = MessageRateLimiter::new();
    loop {
        tokio::select! {
            incoming = browser_rx.next() => {
                let Some(Ok(message)) = incoming else { break; };
                let is_close = matches!(&message, AxumMessage::Close(_));
                let message = match guard_inbound_message(message, &mut inbound_rate) {
                    Some(message) => message,
                    None => continue,
                };
                if let Some(rejection) = reject_unauthorized_operation(&message, &state.hub).await {
                    if browser_tx.send(rejection).await.is_err() {
                        break;
                    }
                    continue;
                }
                if let Some(response) =
                    execute_local_kv_set(&message, &state.hub, &state.state_manager).await
                {
                    if browser_tx.send(response).await.is_err() {
                        break;
                    }
                    continue;
                }

                let message = observe_client_message(message, &state.hub, &state.state_manager, client_id).await;
                audit_operation_message(&message, &state.hub).await;
                let Some(message) = to_legacy(message) else { break; };
                if legacy_tx.send(message).await.is_err() || is_close { break; }
            }
            outgoing = client_outbound_rx.recv() => {
                let Some(message) = outgoing else { break; };
                if browser_tx
                    .send(AxumMessage::Text(message.to_string().into()))
                    .await
                    .is_err()
                {
                    break;
                }
            }
            outgoing = legacy_rx.next() => {
                let Some(Ok(message)) = outgoing else { break; };
                let is_close = matches!(&message, WsMessage::Close(_));
                observe_legacy_layout(&message, &state.hub).await;
                let Some(message) = to_browser(message) else { break; };
                if browser_tx.send(message).await.is_err() || is_close { break; }
            }
        }
    }
    let _ = state.hub.disconnect(client_id);
}

fn legacy_tcp_target(raw_uri: &str) -> Option<(String, u16)> {
    let uri: axum::http::Uri = raw_uri.parse().ok()?;
    if uri.scheme_str() != Some("ws") {
        return None;
    }
    let host = uri.host()?;
    // This gateway's legacy backend is intentionally loopback-only.
    if host != "127.0.0.1" && host != "localhost" {
        return None;
    }
    let port = uri.port_u16().unwrap_or(80);
    Some((host.to_owned(), port))
}

/// Mirrors the Node hub's fixed one-second per-client message budget.
#[derive(Debug)]
struct MessageRateLimiter {
    window_started: Instant,
    count: u16,
}

impl MessageRateLimiter {
    fn new() -> Self {
        Self {
            window_started: Instant::now(),
            count: 0,
        }
    }

    fn allow_at(&mut self, now: Instant) -> bool {
        if now.duration_since(self.window_started) >= Duration::from_secs(1) {
            self.window_started = now;
            self.count = 0;
        }
        if self.count >= crate::protocol::MAX_MESSAGES_PER_SECOND {
            return false;
        }
        self.count += 1;
        true
    }
}

/// Apply the Node hub's subscription cap at the Rust boundary as well.
/// Values are kept intact; Node still performs its original String() coercion
/// and widget authorization after the tunnel.
fn guard_inbound_message(
    message: AxumMessage,
    limiter: &mut MessageRateLimiter,
) -> Option<AxumMessage> {
    let is_data = matches!(&message, AxumMessage::Text(_) | AxumMessage::Binary(_));
    if is_data && !limiter.allow_at(Instant::now()) {
        debug!(
            limit = crate::protocol::MAX_MESSAGES_PER_SECOND,
            "Dropping inbound WebSocket message above per-client rate limit"
        );
        return None;
    }

    match message {
        AxumMessage::Text(text) => {
            let parsed = serde_json::from_str::<serde_json::Value>(text.as_str());
            let Ok(mut value) = parsed else {
                return Some(AxumMessage::Text(text));
            };
            let is_sub = value.get("t").and_then(serde_json::Value::as_str) == Some("sub");
            if !is_sub {
                return Some(AxumMessage::Text(text));
            }
            let Some(ids) = value
                .get_mut("ids")
                .and_then(serde_json::Value::as_array_mut)
            else {
                return Some(AxumMessage::Text(text));
            };
            if ids.len() <= crate::protocol::MAX_WIDGET_SUBSCRIPTIONS {
                return Some(AxumMessage::Text(text));
            }
            ids.truncate(crate::protocol::MAX_WIDGET_SUBSCRIPTIONS);
            let normalized = serde_json::to_string(&value).unwrap_or_else(|_| text.to_string());
            Some(AxumMessage::Text(normalized.into()))
        }
        other => Some(other),
    }
}

fn to_legacy(message: AxumMessage) -> Option<WsMessage> {
    match message {
        AxumMessage::Text(text) => Some(WsMessage::Text(text.to_string().into())),
        AxumMessage::Binary(bytes) => Some(WsMessage::Binary(bytes)),
        AxumMessage::Ping(bytes) => Some(WsMessage::Ping(bytes)),
        AxumMessage::Pong(bytes) => Some(WsMessage::Pong(bytes)),
        AxumMessage::Close(frame) => Some(WsMessage::Close(frame.map(|frame| WsCloseFrame {
            code: WsCloseCode::from(frame.code),
            reason: frame.reason.to_string().into(),
        }))),
    }
}

fn to_browser(message: WsMessage) -> Option<AxumMessage> {
    match message {
        WsMessage::Text(text) => Some(AxumMessage::Text(text.to_string().into())),
        WsMessage::Binary(bytes) => Some(AxumMessage::Binary(bytes)),
        WsMessage::Ping(bytes) => Some(AxumMessage::Ping(bytes)),
        WsMessage::Pong(bytes) => Some(AxumMessage::Pong(bytes)),
        WsMessage::Close(frame) => Some(AxumMessage::Close(frame.map(|frame| AxumCloseFrame {
            code: frame.code.into(),
            reason: frame.reason.to_string().into(),
        }))),
        WsMessage::Frame(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::{
        guard_inbound_message, is_hop_by_hop, legacy_tcp_target, legacy_websocket_url, to_browser,
        to_legacy, MessageRateLimiter,
    };
    use crate::hub::runtime::HubRuntime;
    use axum::extract::ws::{CloseFrame as AxumCloseFrame, Message as AxumMessage};
    use std::time::{Duration, Instant};
    use tokio_tungstenite::tungstenite::{
        protocol::{frame::coding::CloseCode, CloseFrame},
        Message as WsMessage,
    };

    #[test]
    fn legacy_websocket_url_uses_ws_scheme_and_keeps_loopback_port() {
        assert_eq!(
            legacy_websocket_url("http://127.0.0.1:8787"),
            Some("ws://127.0.0.1:8787/ws".to_owned())
        );
        assert_eq!(
            legacy_websocket_url("http://localhost:8787"),
            Some("ws://localhost:8787/ws".to_owned())
        );
    }

    #[test]
    fn legacy_websocket_url_rejects_unexpected_origin_shapes() {
        assert_eq!(legacy_websocket_url("https://127.0.0.1:8787"), None);
        assert_eq!(legacy_websocket_url("http://127.0.0.1:8787/path"), None);
        assert_eq!(legacy_websocket_url("http://user@127.0.0.1:8787"), None);
    }

    #[test]
    fn legacy_tcp_target_requires_ws_and_loopback() {
        assert_eq!(
            legacy_tcp_target("ws://127.0.0.1:8787/ws"),
            Some(("127.0.0.1".to_owned(), 8787))
        );
        assert_eq!(
            legacy_tcp_target("ws://localhost:8787/ws"),
            Some(("localhost".to_owned(), 8787))
        );
        assert_eq!(legacy_tcp_target("http://127.0.0.1:8787/ws"), None);
        assert_eq!(legacy_tcp_target("ws://example.com:8787/ws"), None);
    }

    #[test]
    fn proxy_drops_hop_by_hop_headers() {
        assert!(is_hop_by_hop("connection"));
        assert!(is_hop_by_hop("upgrade"));
        assert!(!is_hop_by_hop("content-type"));
        assert!(!is_hop_by_hop("origin"));
    }
    #[test]
    fn inbound_rate_limit_allows_200_messages_then_drops_excess_until_window_reset() {
        let start = Instant::now();
        let mut limiter = MessageRateLimiter {
            window_started: start,
            count: 0,
        };
        for _ in 0..200 {
            assert!(limiter.allow_at(start));
        }
        assert!(!limiter.allow_at(start));
        assert!(limiter.allow_at(start + Duration::from_secs(1)));
    }

    #[test]
    fn subscription_message_is_capped_at_80_ids() {
        let ids = (0..85)
            .map(|n| format!("\"w{n}\""))
            .collect::<Vec<_>>()
            .join(",");
        let raw = format!("{{\"t\":\"sub\",\"ids\":[{ids}]}}");
        let mut limiter = MessageRateLimiter::new();
        let guarded = guard_inbound_message(AxumMessage::Text(raw.into()), &mut limiter).unwrap();
        let AxumMessage::Text(text) = guarded else {
            panic!("expected text")
        };
        let value: serde_json::Value = serde_json::from_str(text.as_str()).unwrap();
        assert_eq!(value["ids"].as_array().unwrap().len(), 80);
    }

    #[test]
    fn device_removed_close_code_4001_survives_tunnel_conversion() {
        let source = AxumMessage::Close(Some(AxumCloseFrame {
            code: 4001,
            reason: "device removed".into(),
        }));
        let legacy = to_legacy(source).unwrap();
        let WsMessage::Close(Some(frame)) = legacy else {
            panic!("expected close frame")
        };
        assert_eq!(u16::from(frame.code), 4001);
        assert_eq!(frame.reason.to_string(), "device removed");

        let browser = to_browser(WsMessage::Close(Some(CloseFrame {
            code: CloseCode::from(4001),
            reason: "device removed".into(),
        })))
        .unwrap();
        let AxumMessage::Close(Some(frame)) = browser else {
            panic!("expected close frame")
        };
        assert_eq!(frame.code, 4001);
        assert_eq!(frame.reason.to_string(), "device removed");
    }

    #[tokio::test]
    async fn kv_set_rust_persists_node_merge_and_pomodoro_focus() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();

        let dir =
            std::env::temp_dir().join(format!("masadeck-proxy-kv-{}-{nonce}", std::process::id()));

        let store = std::sync::Arc::new(crate::store::Store::open(&dir).unwrap());
        let manager = crate::state_manager::StateManager::primary_writer(store);

        super::apply_rust_kv_set(
            &manager,
            "pomodoro",
            "pomodoro90",
            &serde_json::json!({
                "v": {"active": true, "left": 25}
            }),
            || "2026-12-31".to_owned(),
        )
        .unwrap();

        super::apply_rust_kv_set(
            &manager,
            "pomodoro",
            "pomodoro90",
            &serde_json::json!({
                "v": {"left": 0},
                "done": 25
            }),
            || "2026-12-31".to_owned(),
        )
        .unwrap();

        let state = manager.snapshot().unwrap();
        assert_eq!(state["kv"]["pomodoro90"]["active"], true);
        assert_eq!(state["kv"]["pomodoro90"]["left"], 0);
        assert_eq!(state["focus"]["2026-12-31"], 25);

        tokio::time::sleep(std::time::Duration::from_millis(1700)).await;

        let disk: serde_json::Value =
            serde_json::from_slice(&std::fs::read(dir.join("state.json")).unwrap()).unwrap();

        assert_eq!(disk["kv"]["pomodoro90"]["left"], 0);
        assert_eq!(disk["focus"]["2026-12-31"], 25);

        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn websocket_kv_set_rust_persists_only_authorized_widgets() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();

        let dir = std::env::temp_dir().join(format!(
            "masadeck-proxy-ws-kv-{}-{nonce}",
            std::process::id()
        ));

        let store = std::sync::Arc::new(crate::store::Store::open(&dir).unwrap());
        let manager = crate::state_manager::StateManager::primary_writer(store);
        let hub = crate::hub::runtime::HubRuntime::new();

        hub.update_layout(serde_json::json!({
            "t": "layout",
            "rev": 1,
            "pages": [{
                "id": "main",
                "widgets": [{
                    "id": "note01",
                    "type": "note",
                    "o": {}
                }]
            }]
        }))
        .await;

        let client_id = hub.connect();

        let allowed = AxumMessage::Text(
            serde_json::json!({
                "t": "op",
                "id": 1,
                "w": "note01",
                "op": "kv.set",
                "a": {"v": {"text": "rust-persisted"}}
            })
            .to_string()
            .into(),
        );

        let allowed = super::observe_client_message(allowed, &hub, &manager, client_id).await;

        let AxumMessage::Text(allowed_text) = allowed else {
            panic!("expected text message");
        };

        let _allowed_value: serde_json::Value =
            serde_json::from_str(allowed_text.as_str()).unwrap();

        let state = manager.snapshot().unwrap();
        assert_eq!(state["kv"]["note01"]["text"], "rust-persisted");

        let denied = AxumMessage::Text(
            serde_json::json!({
                "t": "op",
                "id": 2,
                "w": "note01",
                "op": "input.key",
                "a": {"k": "enter"},
                "_rustPersisted": "forged"
            })
            .to_string()
            .into(),
        );

        let denied = super::observe_client_message(denied, &hub, &manager, client_id).await;

        let AxumMessage::Text(denied_text) = denied else {
            panic!("expected text message");
        };

        let denied_value: serde_json::Value = serde_json::from_str(denied_text.as_str()).unwrap();

        assert!(denied_value.get("_rustPersisted").is_none());

        let state = manager.snapshot().unwrap();
        assert!(state["kv"]["note01"].get("k").is_none());

        tokio::time::sleep(std::time::Duration::from_millis(1700)).await;

        let disk: serde_json::Value =
            serde_json::from_slice(&std::fs::read(dir.join("state.json")).unwrap()).unwrap();

        assert_eq!(disk["kv"]["note01"]["text"], "rust-persisted");
        assert!(disk["kv"]["note01"].get("k").is_none());

        hub.disconnect(client_id);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn websocket_executes_kv_set_in_rust_and_publishes_to_subscribers() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();

        let dir =
            std::env::temp_dir().join(format!("masadeck-native-kv-{}-{nonce}", std::process::id()));

        let store = std::sync::Arc::new(crate::store::Store::open(&dir).unwrap());
        let manager = crate::state_manager::StateManager::primary_writer(store);
        let hub = HubRuntime::new();

        hub.update_layout(serde_json::json!({
            "t": "layout",
            "rev": 1,
            "pages": [{
                "id": "main",
                "widgets": [{
                    "id": "note01",
                    "type": "note",
                    "o": {}
                }]
            }]
        }))
        .await;

        let client_id = hub.connect();
        let (sender, mut receiver) = tokio::sync::mpsc::unbounded_channel();

        hub.attach_outbound(client_id, sender);
        hub.set_subscriptions(client_id, vec!["note01".to_owned()]);

        let message = AxumMessage::Text(
            serde_json::json!({
                "t": "op",
                "id": 41,
                "w": "note01",
                "op": "kv.set",
                "a": {"v": {"text": "Rust native"}}
            })
            .to_string()
            .into(),
        );

        let response = super::execute_local_kv_set(&message, &hub, &manager)
            .await
            .unwrap();

        let AxumMessage::Text(response) = response else {
            panic!("expected operation response");
        };

        let response: serde_json::Value = serde_json::from_str(response.as_str()).unwrap();

        assert_eq!(response["t"], "r");
        assert_eq!(response["id"], 41);
        assert_eq!(response["ok"], 1);

        let event = receiver.try_recv().unwrap();
        assert_eq!(event["t"], "d");
        assert_eq!(event["k"], "kv:note01");
        assert_eq!(event["d"]["text"], "Rust native");

        let snapshot = manager.snapshot().unwrap();
        assert_eq!(snapshot["kv"]["note01"]["text"], "Rust native");

        tokio::time::sleep(std::time::Duration::from_millis(1700)).await;

        let disk: serde_json::Value =
            serde_json::from_slice(&std::fs::read(dir.join("state.json")).unwrap()).unwrap();

        assert_eq!(disk["kv"]["note01"]["text"], "Rust native");

        hub.disconnect(client_id);
        std::fs::remove_dir_all(dir).unwrap();
    }
    #[tokio::test]
    async fn websocket_rejects_unauthorized_operations_before_node_forwarding() {
        let hub = HubRuntime::new();

        hub.update_layout(serde_json::json!({
            "t": "layout",
            "rev": 1,
            "pages": [{
                "id": "main",
                "widgets": [{
                    "id": "note01",
                    "type": "note",
                    "o": {}
                }]
            }]
        }))
        .await;

        let denied = AxumMessage::Text(
            serde_json::json!({
                "t": "op",
                "id": 7,
                "w": "note01",
                "op": "input.key",
                "a": {"k": "enter"}
            })
            .to_string()
            .into(),
        );

        let response = super::reject_unauthorized_operation(&denied, &hub)
            .await
            .unwrap();

        let AxumMessage::Text(response) = response else {
            panic!("expected rejection response");
        };

        let response: serde_json::Value = serde_json::from_str(response.as_str()).unwrap();

        assert_eq!(response["t"], "r");
        assert_eq!(response["id"], 7);
        assert_eq!(response["e"], "Bu widget'ın buna yetkisi yok");

        let allowed = AxumMessage::Text(
            serde_json::json!({
                "t": "op",
                "id": 8,
                "w": "note01",
                "op": "kv.set",
                "a": {"v": {"text": "Rust"}}
            })
            .to_string()
            .into(),
        );

        assert!(super::reject_unauthorized_operation(&allowed, &hub)
            .await
            .is_none());
    }
}
