use std::{path::PathBuf, sync::Arc};

use axum::{
    body::Body,
    extract::{Request, State},
    http::{header, HeaderMap, HeaderValue, Method, StatusCode, Uri},
    middleware::Next,
    response::{IntoResponse, Response},
    Json,
};
use percent_encoding::percent_decode_str;
use serde::Serialize;
use tokio::fs;

const CSP: &str = "default-src 'self'; img-src 'self' https: http: data: blob:; style-src 'self' 'unsafe-inline'; connect-src 'self' ws: wss:; frame-src 'self' https: http:; media-src 'self' blob: data:; object-src 'none'; base-uri 'none'; form-action 'self'; frame-ancestors 'self'";

#[derive(Clone)]
pub struct AppState {
    pub project_root: PathBuf,
    pub web_root: PathBuf,
    pub shared_root: PathBuf,
    pub port: u16,
    pub legacy_base: String,
    pub proxy_client: reqwest::Client,
    pub store: Arc<crate::store::Store>,
    pub state_manager: Arc<crate::state_manager::StateManager>,
    pub hub: Arc<crate::hub::runtime::HubRuntime>,
}

#[derive(Serialize)]
pub struct HealthReply {
    status: &'static str,
    component: &'static str,
    version: &'static str,
    widgets: usize,
    migration_stage: &'static str,
    production_replacement: bool,
}

pub async fn health() -> Json<HealthReply> {
    Json(HealthReply {
        status: "partial",
        component: "rust-front-door",
        version: env!("CARGO_PKG_VERSION"),
        widgets: crate::catalog::widget_count(),
        migration_stage: "rust-static-plus-streaming-legacy-compatibility-gateway",
        production_replacement: false,
    })
}

pub async fn store_health(State(state): State<Arc<AppState>>) -> Json<serde_json::Value> {
    let diagnostics = state.store.diagnostics();

    Json(serde_json::json!({
        "component": "rust-store-primary-writer",
        "mode": state.state_manager.mode_name(),
        "config": diagnostics.config,
        "state": diagnostics.state,
        "secrets_owner": diagnostics.secrets_owner,
        "writes_enabled": state.state_manager.writes_enabled()
    }))
}
/// Reports metadata about the Rust State Manager's startup snapshot only.
/// It does not imply that the snapshot follows later Node.js writes.
pub async fn rust_state_health(
    state: axum::extract::State<Arc<AppState>>,
) -> axum::Json<serde_json::Value> {
    let manager = &state.0.state_manager;
    let (snapshot_available, top_level_keys) = match manager.snapshot() {
        Ok(snapshot) => (true, snapshot.as_object().map_or(0, |object| object.len())),
        Err(_) => (false, 0),
    };
    axum::Json(serde_json::json!({
        "component": "rust-state-manager",
        "mode": manager.mode_name(),
        "source": "runtime-manager",
        "writes_enabled": manager.writes_enabled(),
        "snapshot_available": snapshot_available,
        "top_level_keys": top_level_keys
    }))
}

/// Returns the Rust State Manager's startup snapshot. This endpoint is local-only
/// and explicitly labelled as a shadow snapshot, not the live Node state.
pub async fn rust_state_shadow(
    state: axum::extract::State<Arc<AppState>>,
) -> Result<axum::Json<serde_json::Value>, axum::http::StatusCode> {
    let snapshot = state
        .0
        .state_manager
        .snapshot()
        .map_err(|_| axum::http::StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(axum::Json(serde_json::json!({
        "mode": state.0.state_manager.mode_name(),
        "source": "runtime-manager",
        "writes_enabled": state.0.state_manager.writes_enabled(),
        "state": snapshot
    })))
}

fn required_state_string<'a>(payload: &'a serde_json::Value, key: &str) -> Result<&'a str, String> {
    payload
        .get(key)
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| format!("{key} alanÄ± metin olmalÄ±"))
}

fn optional_state_string<'a>(
    payload: &'a serde_json::Value,
    key: &str,
) -> Result<Option<&'a str>, String> {
    match payload.get(key) {
        None | Some(serde_json::Value::Null) => Ok(None),
        Some(serde_json::Value::String(value)) => Ok(Some(value.as_str())),
        _ => Err(format!("{key} alanÄ± metin olmalÄ±")),
    }
}

fn apply_shadow_state_operation(
    manager: &crate::state_manager::StateManager,
    payload: &serde_json::Value,
) -> Result<String, String> {
    use serde_json::Value;

    let operation = payload
        .get("op")
        .and_then(Value::as_str)
        .ok_or_else(|| "op alanÄ± gerekli".to_owned())?;

    let result = match operation {
        "notify" => manager.notify(
            required_state_string(payload, "message")?,
            optional_state_string(payload, "title")?,
        ),
        "setPush" => manager.set_push(
            required_state_string(payload, "key")?,
            payload.get("value").unwrap_or(&Value::Null),
        ),
        "kv.set" => {
            let done = match payload.get("done") {
                None | Some(Value::Null) => None,
                Some(Value::Number(number)) => Some(
                    number
                        .as_f64()
                        .ok_or_else(|| "done geÃ§erli bir sayÄ± olmalÄ±".to_owned())?,
                ),
                _ => return Err("done geÃ§erli bir sayÄ± olmalÄ±".to_owned()),
            };
            manager.kv_set(
                required_state_string(payload, "widgetId")?,
                payload
                    .get("value")
                    .ok_or_else(|| "value alanÄ± gerekli".to_owned())?,
                done,
                optional_state_string(payload, "day")?,
            )
        }
        "aprof.save" => manager.save_audio_profile(
            required_state_string(payload, "name")?,
            payload
                .get("snapshot")
                .ok_or_else(|| "snapshot alanÄ± gerekli".to_owned())?,
        ),
        "aprof.del" => {
            let index = payload
                .get("index")
                .and_then(Value::as_u64)
                .and_then(|n| usize::try_from(n).ok())
                .ok_or_else(|| "index sÄ±fÄ±r veya pozitif tam sayÄ± olmalÄ±".to_owned())?;
            manager.delete_audio_profile(index)
        }
        "prompter.clip" => manager.save_script(
            required_state_string(payload, "widgetId")?,
            required_state_string(payload, "text")?,
            payload.get("base").and_then(Value::as_str).unwrap_or(""),
        ),
        "drop.record" => manager.record_drop(
            required_state_string(payload, "widgetId")?,
            payload
                .get("record")
                .ok_or_else(|| "record alanı gerekli".to_owned())?,
        ),
        "alias.set" => manager.record_alias(
            required_state_string(payload, "appId")?,
            required_state_string(payload, "windowId")?,
        ),
        "play.tick" => manager.record_game_tick(
            optional_state_string(payload, "gameId")?,
            optional_state_string(payload, "day")?,
        ),
        "ctime.tick" => manager.record_app_time(
            required_state_string(payload, "day")?,
            required_state_string(payload, "name")?,
        ),
        "video.save" => manager.save_video_notes(
            required_state_string(payload, "fileId")?,
            payload.get("record").filter(|value| !value.is_null()),
        ),
        "inbox.clear" => manager.clear_inbox(),
        _ => return Err(format!("desteklenmeyen state iÅŸlemi: {operation}")),
    };

    result.map_err(|error| error.to_string())?;
    Ok(operation.to_owned())
}

/// Applies an allow-listed mutation to the in-memory shadow StateManager only.
/// No live Node state file is written in this migration stage.
pub async fn rust_state_mutate(
    axum::extract::State(state): axum::extract::State<Arc<AppState>>,
    axum::extract::Json(payload): axum::extract::Json<serde_json::Value>,
) -> Result<
    axum::Json<serde_json::Value>,
    (
        axum::http::StatusCode,
        axum::extract::Json<serde_json::Value>,
    ),
> {
    match apply_shadow_state_operation(&state.state_manager, &payload) {
        Ok(operation) => Ok(axum::Json(serde_json::json!({
            "ok": true,
            "operation": operation,
            "mode": state.state_manager.mode_name(),
            "persisted": state.state_manager.writes_enabled(),
            "writes_enabled": state.state_manager.writes_enabled()
        }))),
        Err(error) => Err((
            axum::http::StatusCode::BAD_REQUEST,
            axum::extract::Json(serde_json::json!({ "ok": false, "error": error })),
        )),
    }
}
pub async fn rust_state_snapshot(
    State(app_state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(payload): Json<serde_json::Value>,
) -> Result<Json<serde_json::Value>, (StatusCode, Json<serde_json::Value>)> {
    let expected = std::env::var("MASADECK_RUST_INTERNAL_TOKEN").unwrap_or_default();

    let received = headers
        .get("x-masadeck-internal")
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default();

    if expected.is_empty() || received != expected.as_str() {
        return Err((
            StatusCode::FORBIDDEN,
            Json(serde_json::json!({
                "ok": false,
                "error": "Yetkisiz snapshot isteği"
            })),
        ));
    }

    let state_snapshot = payload.get("state");
    let config_snapshot = payload.get("config");

    if state_snapshot.is_none() && config_snapshot.is_none() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({
                "ok": false,
                "error": "state veya config gerekli"
            })),
        ));
    }

    for snapshot in [state_snapshot, config_snapshot].into_iter().flatten() {
        if !snapshot.is_object() {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({
                    "ok": false,
                    "error": "Snapshot bir JSON nesnesi olmalı"
                })),
            ));
        }
    }

    let flush_now = payload
        .get("flush")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);

    if let Some(snapshot) = state_snapshot {
        app_state
            .state_manager
            .replace_state_snapshot(snapshot, flush_now)
            .map_err(|error| {
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(serde_json::json!({
                        "ok": false,
                        "error": error.to_string()
                    })),
                )
            })?;
    }

    if let Some(snapshot) = config_snapshot {
        app_state
            .state_manager
            .replace_config_snapshot(snapshot, flush_now)
            .map_err(|error| {
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(serde_json::json!({
                        "ok": false,
                        "error": error.to_string()
                    })),
                )
            })?;
    }

    if config_snapshot.is_some() {
        let config = app_state.state_manager.config_snapshot().map_err(|error| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(serde_json::json!({
                    "ok": false,
                    "error": error.to_string()
                })),
            )
        })?;

        let version = crate::layout::asset_version(&app_state.project_root).map_err(|error| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(serde_json::json!({
                    "ok": false,
                    "error": error.to_string()
                })),
            )
        })?;

        let revision = app_state.hub.next_layout_revision();
        let native = crate::layout::build_layout(&config, &version, revision);
        let app_icon_refs = native.app_refs.len();

        let delivered = app_state.hub.publish_layout(native.message).await;

        tracing::debug!(
            revision,
            app_icon_refs,
            delivered,
            "Native Rust layout published after config snapshot"
        );
    }
    Ok(Json(serde_json::json!({
        "ok": true,
        "mode": "rust-snapshot-writer",
        "persisted": flush_now,
        "queued": !flush_now
    })))
}
pub async fn local_only(
    State(state): State<Arc<AppState>>,
    request: Request,
    next: Next,
) -> Response {
    if !is_local_request(request.headers(), state.port) {
        return text_response(StatusCode::FORBIDDEN, "Yalnızca bu bilgisayardan açılır");
    }
    next.run(request).await
}

fn is_local_request(headers: &HeaderMap, port: u16) -> bool {
    let host_ok = headers
        .get(header::HOST)
        .and_then(|value| value.to_str().ok())
        .map(|host| is_allowed_host(host, port))
        .unwrap_or(false);
    if !host_ok {
        return false;
    }

    if let Some(origin) = headers
        .get(header::ORIGIN)
        .and_then(|value| value.to_str().ok())
    {
        if !is_allowed_origin(origin, port) {
            return false;
        }
    }

    if let Some(fetch_site) = headers
        .get("sec-fetch-site")
        .and_then(|value| value.to_str().ok())
    {
        if fetch_site.eq_ignore_ascii_case("cross-site")
            || fetch_site.eq_ignore_ascii_case("same-site")
        {
            return false;
        }
    }
    true
}

fn is_allowed_host(host: &str, port: u16) -> bool {
    host.eq_ignore_ascii_case(&format!("127.0.0.1:{port}"))
        || host.eq_ignore_ascii_case(&format!("localhost:{port}"))
}

fn is_allowed_origin(origin: &str, port: u16) -> bool {
    let Some(authority) = origin.strip_prefix("http://") else {
        return false;
    };
    let authority = authority.split('/').next().unwrap_or_default();
    is_allowed_host(authority, port)
}

pub(crate) fn public_relative_path(raw_path: &str) -> Option<String> {
    let decoded = percent_decode_str(raw_path).decode_utf8().ok()?;
    let path = decoded.as_ref();
    if path.contains('\\') || path.as_bytes().contains(&0) {
        return None;
    }

    let logical = match path {
        "/" => "web/admin.html",
        "/panel" => "web/panel.html",
        value if value.starts_with("/web/") || value.starts_with("/shared/") => {
            value.strip_prefix('/')?
        }
        _ => return None,
    };

    if logical
        .split('/')
        .any(|segment| segment.is_empty() || segment == "." || segment == "..")
    {
        return None;
    }
    Some(logical.to_owned())
}

pub async fn static_file(State(state): State<Arc<AppState>>, method: Method, uri: Uri) -> Response {
    if method != Method::GET {
        return text_response(StatusCode::METHOD_NOT_ALLOWED, "Yok");
    }
    let Some(relative) = public_relative_path(uri.path()) else {
        return text_response(StatusCode::NOT_FOUND, "Yok");
    };

    let candidate = state.project_root.join(&relative);
    let canonical = match fs::canonicalize(candidate).await {
        Ok(path) => path,
        Err(_) => return text_response(StatusCode::NOT_FOUND, "Yok"),
    };

    // Canonical path checks also block junction/symlink escapes outside public roots.
    if !canonical.starts_with(&state.web_root) && !canonical.starts_with(&state.shared_root) {
        return text_response(StatusCode::NOT_FOUND, "Yok");
    }

    let file = match fs::File::open(&canonical).await {
        Ok(file) => file,
        Err(_) => return text_response(StatusCode::NOT_FOUND, "Yok"),
    };
    let mime = mime_guess::from_path(&canonical).first_or_octet_stream();
    let mut response = Response::new(Body::from_stream(tokio_util::io::ReaderStream::new(file)));
    *response.status_mut() = StatusCode::OK;
    apply_security_headers(response.headers_mut());
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_str(mime.as_ref())
            .unwrap_or_else(|_| HeaderValue::from_static("application/octet-stream")),
    );
    response
}

fn text_response(status: StatusCode, message: &'static str) -> Response {
    let mut response = message.into_response();
    *response.status_mut() = status;
    apply_security_headers(response.headers_mut());
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    response
}

fn apply_security_headers(headers: &mut HeaderMap) {
    headers.insert(
        "x-content-type-options",
        HeaderValue::from_static("nosniff"),
    );
    headers.insert("referrer-policy", HeaderValue::from_static("no-referrer"));
    headers.insert("cache-control", HeaderValue::from_static("no-store"));
    headers.insert("content-security-policy", HeaderValue::from_static(CSP));
}

#[cfg(test)]
mod tests {
    use super::{is_allowed_host, is_allowed_origin, public_relative_path};

    #[test]
    fn host_allowlist_is_loopback_only_and_port_specific() {
        assert!(is_allowed_host("127.0.0.1:8789", 8789));
        assert!(is_allowed_host("LOCALHOST:8789", 8789));
        assert!(!is_allowed_host("192.168.1.20:8789", 8789));
        assert!(!is_allowed_host("127.0.0.1:8787", 8789));
    }

    #[test]
    fn origin_must_be_http_loopback_origin() {
        assert!(is_allowed_origin("http://127.0.0.1:8789", 8789));
        assert!(is_allowed_origin("http://localhost:8789", 8789));
        assert!(!is_allowed_origin("https://127.0.0.1:8789", 8789));
        assert!(!is_allowed_origin("http://192.168.1.20:8789", 8789));
    }

    #[test]
    fn only_web_and_shared_files_are_public() {
        assert_eq!(public_relative_path("/"), Some("web/admin.html".to_owned()));
        assert_eq!(
            public_relative_path("/panel"),
            Some("web/panel.html".to_owned())
        );
        assert_eq!(
            public_relative_path("/web/admin.js"),
            Some("web/admin.js".to_owned())
        );
        assert_eq!(
            public_relative_path("/shared/catalog.js"),
            Some("shared/catalog.js".to_owned())
        );
        assert_eq!(public_relative_path("/server/index.js"), None);
        assert_eq!(public_relative_path("/data/secrets.json"), None);
    }

    #[test]
    fn traversal_and_windows_separators_are_rejected() {
        assert_eq!(public_relative_path("/web/../server/index.js"), None);
        assert_eq!(public_relative_path("/web/%2e%2e/server/index.js"), None);
        assert_eq!(public_relative_path("/web/%5c..%5cserver%5cindex.js"), None);
    }
}

#[cfg(test)]
mod state_shadow_mutation_tests {
    use super::apply_shadow_state_operation;
    use crate::{state_manager::StateManager, store::Store};
    use serde_json::json;
    use std::{
        fs,
        path::PathBuf,
        sync::Arc,
        time::{SystemTime, UNIX_EPOCH},
    };

    fn setup() -> (PathBuf, StateManager) {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "masadeck-http-shadow-{}-{nonce}",
            std::process::id()
        ));
        let store = Arc::new(Store::open(&dir).unwrap());
        (dir, StateManager::shadow(store))
    }

    #[test]
    fn allowlisted_state_mutations_change_only_the_shadow_snapshot() {
        let (dir, manager) = setup();
        let operations = [
            json!({"op":"notify","message":"hello","title":"test"}),
            json!({"op":"setPush","key":"cpu","value":42}),
            json!({"op":"kv.set","widgetId":"clock00","value":{"active":true}}),
            json!({"op":"prompter.clip","widgetId":"prompter00","text":"words","base":"base"}),
            json!({"op":"aprof.save","name":"profile","snapshot":{"out":[]}}),
            json!({"op":"inbox.clear"}),
        ];
        for payload in operations {
            apply_shadow_state_operation(&manager, &payload).unwrap();
        }
        let snapshot = manager.snapshot().unwrap();
        assert_eq!(snapshot["inbox"], json!([]));
        assert_eq!(snapshot["push"]["cpu"]["h"], json!([42]));
        assert_eq!(snapshot["kv"]["clock00"]["active"], true);
        assert_eq!(snapshot["scripts"]["prompter00"]["t"], "words");
        assert_eq!(snapshot["aprof"].as_array().unwrap().len(), 1);
        assert!(!manager.writes_enabled());
        assert!(!dir.join("state.json").exists());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn state_mutation_rejects_unknown_operations_and_bad_shapes() {
        let (dir, manager) = setup();
        assert!(
            apply_shadow_state_operation(&manager, &json!({"op":"delete-everything"})).is_err()
        );
        assert!(apply_shadow_state_operation(
            &manager,
            &json!({"op":"kv.set","widgetId":"clock00","value":[]})
        )
        .is_err());
        assert!(
            apply_shadow_state_operation(&manager, &json!({"op":"aprof.del","index":99})).is_err()
        );
        assert!(!dir.join("state.json").exists());
        fs::remove_dir_all(dir).unwrap();
    }
}

pub async fn rust_hub_health(
    State(state): State<Arc<AppState>>,
) -> Json<crate::hub::runtime::HubDiagnostics> {
    Json(state.hub.diagnostics())
}
