$ErrorActionPreference = 'Stop'
$root = (Get-Location).Path
$mainPath = Join-Path $root 'rust\src\main.rs'
$httpPath = Join-Path $root 'rust\src\http_local.rs'
$managerPath = Join-Path $root 'rust\src\state_manager.rs'

foreach ($path in @($mainPath, $httpPath, $managerPath)) {
    if (-not (Test-Path -LiteralPath $path -PathType Leaf)) {
        throw "Gerekli Rust kaynak dosyasi bulunamadi: $path"
    }
}

$main = [System.IO.File]::ReadAllText($mainPath).Replace("`r`n", "`n")
$http = [System.IO.File]::ReadAllText($httpPath).Replace("`r`n", "`n")
$mainChanged = $false
$httpChanged = $false

# Preflight checks: do not partially mutate files if expected insertion points are absent.
if ($main -notmatch '(?m)^\s*mod state_manager;\s*$') {
    throw 'main.rs icinde state_manager modulu kayitli degil. Once State Manager modul kurulumunu yapin.'
}
if ($http -notmatch 'pub struct AppState\s*\{') {
    throw 'http_local.rs icinde AppState bulunamadi.'
}
if ($http -notmatch 'pub async fn store_health\(') {
    throw 'http_local.rs icinde store_health bulunamadi.'
}
if ($main -notmatch '\.route\("/api/rust/store/health",\s*get\(store_health\)\)') {
    throw 'main.rs icinde beklenen store health route bulunamadi.'
}

# 1. AppState carries one shared shadow StateManager instance.
if ($http -notmatch '(?m)^\s*pub state_manager:\s*Arc<crate::state_manager::StateManager>,\s*$') {
    $storeField = '    pub store: Arc<crate::store::Store>,'
    if (-not $http.Contains($storeField)) { throw 'AppState store alani beklenen bicimde bulunamadi.' }
    $http = $http.Replace($storeField, $storeField + "`n    pub state_manager: Arc<crate::state_manager::StateManager>,")
    $httpChanged = $true
}

# 2. Add read-only health + explicit startup-shadow snapshot handlers.
$healthHandler = @'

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
        "mode": "shadow-only",
        "source": "startup-snapshot",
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
    let snapshot = state.0.state_manager.snapshot()
        .map_err(|_| axum::http::StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(axum::Json(serde_json::json!({
        "mode": "shadow-only",
        "source": "startup-snapshot",
        "writes_enabled": state.0.state_manager.writes_enabled(),
        "state": snapshot
    })))
}
'@
if ($http -notmatch 'pub async fn rust_state_health\(') {
    $storeHealthBlock = @'
pub async fn store_health(State(state): State<Arc<AppState>>) -> Json<crate::store::StoreDiagnostics> {
    Json(state.store.diagnostics())
}
'@
    if (-not $http.Contains($storeHealthBlock)) { throw 'store_health fonksiyon blogu beklenen bicimde bulunamadi.' }
    $http = $http.Replace($storeHealthBlock, $storeHealthBlock + $healthHandler)
    $httpChanged = $true
}

# 3. Create the shadow manager from the exact same loaded Store instance.
if ($main -notmatch 'let state_manager\s*=\s*Arc::new\(crate::state_manager::StateManager::shadow\(store\.clone\(\)\)\);') {
    $storeInit = '    let store = Arc::new(store::Store::open(&data_dir)?);'
    if (-not $main.Contains($storeInit)) { throw 'main.rs Store::open satiri beklenen bicimde bulunamadi.' }
    $main = $main.Replace($storeInit, $storeInit + "`n    let state_manager = Arc::new(crate::state_manager::StateManager::shadow(store.clone()));")
    $mainChanged = $true
}

# 4. Put StateManager in the AppState instance.
if ($main -notmatch '(?m)^\s*state_manager,\s*$') {
    $appStateTail = "        store,`n    });"
    if (-not $main.Contains($appStateTail)) { throw 'AppState literal kapanisi beklenen bicimde bulunamadi.' }
    $main = $main.Replace($appStateTail, "        store,`n        state_manager,`n    });")
    $mainChanged = $true
}

# 5. Register read-only routes. Existing local_only middleware protects them.
if ($main -notmatch '"/api/rust/state/health"') {
    $storeRoute = '        .route("/api/rust/store/health", get(store_health))'
    $newRoutes = $storeRoute + "`n        .route(`"/api/rust/state/health`", get(http_local::rust_state_health))" + "`n        .route(`"/api/rust/state/shadow`", get(http_local::rust_state_shadow))"
    $main = $main.Replace($storeRoute, $newRoutes)
    $mainChanged = $true
}

# Verify all planned edits in memory before writing either file.
$checks = @(
    @($http, 'pub state_manager: Arc<crate::state_manager::StateManager>'),
    @($http, 'pub async fn rust_state_health('),
    @($http, 'pub async fn rust_state_shadow('),
    @($main, 'StateManager::shadow(store.clone())'),
    @($main, 'state_manager,'),
    @($main, '"/api/rust/state/health"'),
    @($main, '"/api/rust/state/shadow"')
)
foreach ($check in $checks) {
    if (-not $check[0].Contains($check[1])) { throw "Dogrulama basarisiz: $($check[1])" }
}

# Back up both files before applying the changes.
$stamp = Get-Date -Format 'yyyyMMdd-HHmmss'
if ($mainChanged) { Copy-Item -LiteralPath $mainPath -Destination "$mainPath.before-state-shadow-$stamp.bak" -Force }
if ($httpChanged) { Copy-Item -LiteralPath $httpPath -Destination "$httpPath.before-state-shadow-$stamp.bak" -Force }
if ($httpChanged) { [System.IO.File]::WriteAllText($httpPath, $http, [System.Text.UTF8Encoding]::new($false)) }
if ($mainChanged) { [System.IO.File]::WriteAllText($mainPath, $main, [System.Text.UTF8Encoding]::new($false)) }

Write-Host 'Rust StateManager AppState entegrasyonu tamamlandi.' -ForegroundColor Green
Write-Host 'Yeni salt-okunur endpointler:' -ForegroundColor Cyan
Write-Host '  GET http://127.0.0.1:8789/api/rust/state/health'
Write-Host '  GET http://127.0.0.1:8789/api/rust/state/shadow'
Write-Host 'Not: shadow snapshot uygulama baslangicinda yuklenen degerdir; sonraki Node yazmalarini izlemez.' -ForegroundColor Yellow
Write-Host 'Canli mutation rotalari ve Node yazicisi degistirilmedi.' -ForegroundColor Yellow
