//! Compatibility gateway for routes not yet migrated to native Rust handlers.
//!
//! The Rust listener remains the browser-facing entry point. Until a legacy
//! endpoint has a tested Rust implementation, requests are streamed to the
//! existing Node service on loopback. This keeps route semantics and uploads
//! intact during the incremental migration.

use std::{io, time::{Duration, Instant}};

use axum::{
    body::Body,
    extract::{ws::{CloseFrame as AxumCloseFrame, Message as AxumMessage, WebSocket, WebSocketUpgrade}, Request, State},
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

    let stream = body
        .into_data_stream()
        .map_err(io::Error::other);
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
    let stream = response
        .bytes_stream()
        .map_err(io::Error::other);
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
    HOP_BY_HOP.iter().any(|candidate| name.eq_ignore_ascii_case(candidate))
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
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("no-store"),
    );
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
    request.headers_mut().insert(WsHeaderName::from_static("origin"), legacy_origin);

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
                let Some(message) = to_legacy(message) else { break; };
                if legacy_tx.send(message).await.is_err() || is_close { break; }
            }
            outgoing = legacy_rx.next() => {
                let Some(Ok(message)) = outgoing else { break; };
                let is_close = matches!(&message, WsMessage::Close(_));
                let Some(message) = to_browser(message) else { break; };
                if browser_tx.send(message).await.is_err() || is_close { break; }
            }
        }
    }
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
        Self { window_started: Instant::now(), count: 0 }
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
        debug!(limit = crate::protocol::MAX_MESSAGES_PER_SECOND,
            "Dropping inbound WebSocket message above per-client rate limit");
        return None;
    }

    match message {
        AxumMessage::Text(text) => {
            let parsed = serde_json::from_str::<serde_json::Value>(text.as_str());
            let Ok(mut value) = parsed else { return Some(AxumMessage::Text(text)); };
            let is_sub = value.get("t").and_then(serde_json::Value::as_str) == Some("sub");
            if !is_sub {
                return Some(AxumMessage::Text(text));
            }
            let Some(ids) = value.get_mut("ids").and_then(serde_json::Value::as_array_mut) else {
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
    use super::{guard_inbound_message, is_hop_by_hop, legacy_tcp_target, legacy_websocket_url, to_browser, to_legacy, MessageRateLimiter};
    use axum::extract::ws::{CloseFrame as AxumCloseFrame, Message as AxumMessage};
    use std::time::{Duration, Instant};
    use tokio_tungstenite::tungstenite::{protocol::{frame::coding::CloseCode, CloseFrame}, Message as WsMessage};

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
        let mut limiter = MessageRateLimiter { window_started: start, count: 0 };
        for _ in 0..200 {
            assert!(limiter.allow_at(start));
        }
        assert!(!limiter.allow_at(start));
        assert!(limiter.allow_at(start + Duration::from_secs(1)));
    }

    #[test]
    fn subscription_message_is_capped_at_80_ids() {
        let ids = (0..85).map(|n| format!("\"w{n}\"")).collect::<Vec<_>>().join(",");
        let raw = format!("{{\"t\":\"sub\",\"ids\":[{ids}]}}");
        let mut limiter = MessageRateLimiter::new();
        let guarded = guard_inbound_message(AxumMessage::Text(raw.into()), &mut limiter).unwrap();
        let AxumMessage::Text(text) = guarded else { panic!("expected text") };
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
        let WsMessage::Close(Some(frame)) = legacy else { panic!("expected close frame") };
        assert_eq!(u16::from(frame.code), 4001);
        assert_eq!(frame.reason.to_string(), "device removed");

        let browser = to_browser(WsMessage::Close(Some(CloseFrame {
            code: CloseCode::from(4001),
            reason: "device removed".into(),
        }))).unwrap();
        let AxumMessage::Close(Some(frame)) = browser else { panic!("expected close frame") };
        assert_eq!(frame.code, 4001);
        assert_eq!(frame.reason.to_string(), "device removed");
    }

}
