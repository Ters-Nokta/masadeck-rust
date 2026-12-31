mod catalog;
mod http_local;
#[allow(dead_code)]
mod hub;
#[allow(dead_code)]
mod layout;
mod proxy;
#[allow(dead_code)]
mod state_manager;
mod store;
// The Rust gateway enforces the same WebSocket message-size ceiling before tunneling to Node.
mod protocol;

use std::{env, error::Error, net::SocketAddr, path::PathBuf, sync::Arc};

use axum::{
    middleware,
    routing::{get, post},
    Router,
};
use tokio::net::TcpListener;
use tracing::{info, warn};
use tracing_subscriber::EnvFilter;

use crate::http_local::{health, local_only, store_health, AppState};

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .with_target(false)
        .compact()
        .init();

    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let default_root = manifest_dir
        .parent()
        .ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "Rust crate must live inside the MasaDeck project",
            )
        })?
        .to_path_buf();
    let project_root = env::var_os("MASADECK_ROOT")
        .map(PathBuf::from)
        .unwrap_or(default_root);
    let project_root = tokio::fs::canonicalize(project_root).await?;
    let web_root = tokio::fs::canonicalize(project_root.join("web")).await?;
    let shared_root = tokio::fs::canonicalize(project_root.join("shared")).await?;

    let port = env::var("MASADECK_RUST_PORT")
        .ok()
        .and_then(|value| value.parse::<u16>().ok())
        .unwrap_or(8789); // Side-by-side test port. Node remains on 8787 until parity is proven.

    let widget_count = catalog::widget_count();
    if widget_count != 166 {
        return Err(std::io::Error::other(format!(
            "Widget contract mismatch: expected 166, found {widget_count}"
        ))
        .into());
    }

    let legacy_port = env::var("MASADECK_LEGACY_PORT")
        .ok()
        .and_then(|value| value.parse::<u16>().ok())
        .unwrap_or(8787);
    let legacy_base = format!("http://127.0.0.1:{legacy_port}");
    let proxy_client = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .pool_max_idle_per_host(16)
        .pool_idle_timeout(std::time::Duration::from_secs(60))
        .build()?;

    let data_dir = env::var_os("MASADECK_DATA")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| project_root.join("data"));
    let store = Arc::new(store::Store::open(&data_dir)?);
    let state_manager = Arc::new(crate::state_manager::StateManager::primary_writer(
        store.clone(),
    ));
    let store_report = store.diagnostics();
    info!(
        config_source = store_report.config.source,
        state_source = store_report.state.source,
        config_keys = store_report.config.top_level_keys,
        state_keys = store_report.state.top_level_keys,
        "Rust primary config/state writer loaded"
    );

    let hub = Arc::new(crate::hub::runtime::HubRuntime::new());

    let initial_config = state_manager.config_snapshot()?;
    let layout_version = crate::layout::asset_version(&project_root)?;
    let initial_revision = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64;

    let initial_layout =
        crate::layout::build_layout(&initial_config, &layout_version, initial_revision);

    let initial_app_icon_refs = initial_layout.app_refs.len();
    hub.update_layout(initial_layout.message).await;

    info!(
        revision = initial_revision,
        app_icon_refs = initial_app_icon_refs,
        "Rust native layout initialized from primary config"
    );

    let state = Arc::new(AppState {
        project_root,
        web_root,
        shared_root,
        port,
        legacy_base,
        proxy_client,
        store,
        state_manager,
        hub,
    });

    let app = Router::new()
        .route("/api/health", get(health))
        .route("/api/rust/store/health", get(store_health))
        .route("/api/rust/hub/health", get(http_local::rust_hub_health))
        .route("/api/rust/state/health", get(http_local::rust_state_health))
        .route("/api/rust/state/shadow", get(http_local::rust_state_shadow))
        .route("/api/rust/state/op", post(http_local::rust_state_mutate))
        .route(
            "/api/rust/state/snapshot",
            post(http_local::rust_state_snapshot),
        )
        .route("/ws", get(proxy::websocket))
        .fallback(proxy::dispatch)
        .with_state(state.clone())
        .layer(middleware::from_fn_with_state(state.clone(), local_only));

    // Deliberately loopback-only. The phone HTTPS listener is not migrated in this slice.
    let address = SocketAddr::from(([127, 0, 0, 1], port));
    let listener = TcpListener::bind(address).await?;

    info!(
        address = %address,
        widget_contract = widget_count,
        legacy_backend = %state.legacy_base,
        "MasaDeck Rust compatibility gateway started (legacy business handlers are still proxied)"
    );
    warn!(
        "Phone TLS/pairing and widget/business logic still remain on Node; admin HTTP and WebSocket are streamed through this Rust gateway"
    );

    axum::serve(listener, app)
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
            info!("Ctrl+C received; shutting down");
        })
        .await?;

    Ok(())
}
