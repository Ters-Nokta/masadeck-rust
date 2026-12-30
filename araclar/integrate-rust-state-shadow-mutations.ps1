$ErrorActionPreference = 'Stop'
$root = (Get-Location).Path
$mainPath = Join-Path $root 'rust\src\main.rs'
$httpPath = Join-Path $root 'rust\src\http_local.rs'
$managerPath = Join-Path $root 'rust\src\state_manager.rs'
foreach ($path in @($mainPath, $httpPath, $managerPath)) {
    if (-not (Test-Path -LiteralPath $path -PathType Leaf)) { throw "Gerekli kaynak bulunamadi: $path" }
}

$main = [System.IO.File]::ReadAllText($mainPath) -replace "`r`n", "`n"
$http = [System.IO.File]::ReadAllText($httpPath) -replace "`r`n", "`n"
$mainChanged = $false
$httpChanged = $false

# Strict preflight: this patch is only for the Stage 7 AppState shadow build.
if ($main -notmatch '(?m)^\s*mod\s+state_manager\s*;\s*$') { throw 'main.rs icinde mod state_manager; yok.' }
if ($http -notmatch '(?m)^\s*pub state_manager:\s*Arc<crate::state_manager::StateManager>,\s*$') { throw 'AppState StateManager alanini bulamadim. Once AppState shadow entegrasyonunu uygulayin.' }
if ($http -notmatch '(?m)^pub async fn rust_state_shadow\s*\(') { throw 'rust_state_shadow handler bulunamadi.' }
if ($main -notmatch '"/api/rust/state/shadow"') { throw 'State shadow route bulunamadi.' }

# Add operation dispatcher and HTTP handler before local_only middleware.
if ($http -notmatch '(?m)^pub async fn rust_state_mutate\s*\(') {
    $anchor = [regex]::Match($http, '(?m)^pub async fn local_only\s*\(')
    if (-not $anchor.Success) { throw 'local_only handler insertion point bulunamadi.' }

    $block = @'
fn required_state_string<'a>(payload: &'a serde_json::Value, key: &str) -> Result<&'a str, String> {
    payload.get(key).and_then(serde_json::Value::as_str)
        .ok_or_else(|| format!("{key} alanı metin olmalı"))
}

fn optional_state_string<'a>(payload: &'a serde_json::Value, key: &str) -> Result<Option<&'a str>, String> {
    match payload.get(key) {
        None | Some(serde_json::Value::Null) => Ok(None),
        Some(serde_json::Value::String(value)) => Ok(Some(value.as_str())),
        _ => Err(format!("{key} alanı metin olmalı")),
    }
}

fn apply_shadow_state_operation(
    manager: &crate::state_manager::StateManager,
    payload: &serde_json::Value,
) -> Result<&'static str, String> {
    use serde_json::Value;

    let operation = payload.get("op").and_then(Value::as_str)
        .ok_or_else(|| "op alanı gerekli".to_owned())?;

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
                Some(Value::Number(number)) => Some(number.as_f64().ok_or_else(|| "done geçerli bir sayı olmalı".to_owned())?),
                _ => return Err("done geçerli bir sayı olmalı".to_owned()),
            };
            manager.kv_set(
                required_state_string(payload, "widgetId")?,
                payload.get("value").ok_or_else(|| "value alanı gerekli".to_owned())?,
                done,
                optional_state_string(payload, "day")?,
            )
        }
        "aprof.save" => manager.save_audio_profile(
            required_state_string(payload, "name")?,
            payload.get("snapshot").ok_or_else(|| "snapshot alanı gerekli".to_owned())?,
        ),
        "aprof.del" => {
            let index = payload.get("index").and_then(Value::as_u64)
                .and_then(|n| usize::try_from(n).ok())
                .ok_or_else(|| "index sıfır veya pozitif tam sayı olmalı".to_owned())?;
            manager.delete_audio_profile(index)
        }
        "prompter.clip" => manager.save_script(
            required_state_string(payload, "widgetId")?,
            required_state_string(payload, "text")?,
            payload.get("base").and_then(Value::as_str).unwrap_or(""),
        ),
        "inbox.clear" => manager.clear_inbox(),
        _ => return Err(format!("desteklenmeyen state işlemi: {operation}")),
    };

    result.map_err(|error| error.to_string())?;
    Ok(operation)
}

/// Applies an allow-listed mutation to the in-memory shadow StateManager only.
/// No live Node state file is written in this migration stage.
pub async fn rust_state_mutate(
    axum::extract::State(state): axum::extract::State<Arc<AppState>>,
    axum::extract::Json(payload): axum::extract::Json<serde_json::Value>,
) -> Result<axum::Json<serde_json::Value>, (axum::http::StatusCode, axum::extract::Json<serde_json::Value>)> {
    match apply_shadow_state_operation(&state.state_manager, &payload) {
        Ok(operation) => Ok(axum::Json(serde_json::json!({
            "ok": true,
            "operation": operation,
            "mode": "shadow-only",
            "persisted": false,
            "writes_enabled": state.state_manager.writes_enabled()
        }))),
        Err(error) => Err((
            axum::http::StatusCode::BAD_REQUEST,
            axum::extract::Json(serde_json::json!({ "ok": false, "error": error })),
        )),
    }
}

'@
    $http = $http.Insert($anchor.Index, $block)
    $httpChanged = $true
}

# Add tests for the public allow-list and in-memory-only mutation behavior.
if ($http -notmatch 'state_shadow_mutation_tests') {
    $tests = @'

#[cfg(test)]
mod state_shadow_mutation_tests {
    use super::apply_shadow_state_operation;
    use crate::{state_manager::StateManager, store::Store};
    use serde_json::{json, Value};
    use std::{fs, path::PathBuf, sync::Arc, time::{SystemTime, UNIX_EPOCH}};

    fn setup() -> (PathBuf, StateManager) {
        let nonce = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("masadeck-http-shadow-{}-{nonce}", std::process::id()));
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
        assert!(apply_shadow_state_operation(&manager, &json!({"op":"delete-everything"})).is_err());
        assert!(apply_shadow_state_operation(&manager, &json!({"op":"kv.set","widgetId":"clock00","value":[]})).is_err());
        assert!(apply_shadow_state_operation(&manager, &json!({"op":"aprof.del","index":99})).is_err());
        assert!(!dir.join("state.json").exists());
        fs::remove_dir_all(dir).unwrap();
    }
}
'@
    $http += $tests
    $httpChanged = $true
}

# Register POST route and import post.
if ($main -notmatch 'routing::\{\s*get\s*,\s*post\s*\}') {
    $routing = 'routing::get'
    if (-not $main.Contains($routing)) { throw 'main.rs axum routing import bulunamadi.' }
    $main = $main.Replace($routing, 'routing::{get, post}')
    $mainChanged = $true
}
if ($main -notmatch '"/api/rust/state/op"') {
    $shadowRoute = '.route("/api/rust/state/shadow", get(http_local::rust_state_shadow))'
    if (-not $main.Contains($shadowRoute)) { throw 'State shadow route satiri bulunamadi.' }
    $main = $main.Replace($shadowRoute, $shadowRoute + "`n        .route(" + '"/api/rust/state/op", post(http_local::rust_state_mutate))')
    $mainChanged = $true
}

# Verify before touching files.
if ($http -notmatch 'pub async fn rust_state_mutate\s*\(' -or $http -notmatch 'state_shadow_mutation_tests') { throw 'HTTP handler/test dogrulamasi basarisiz.' }
if ($main -notmatch '"/api/rust/state/op"' -or $main -notmatch 'routing::\{\s*get\s*,\s*post\s*\}') { throw 'Router dogrulamasi basarisiz.' }

$stamp = Get-Date -Format 'yyyyMMdd-HHmmss'
if ($httpChanged) { Copy-Item -LiteralPath $httpPath -Destination ($httpPath + ".before-state-op-$stamp.bak") -Force }
if ($mainChanged) { Copy-Item -LiteralPath $mainPath -Destination ($mainPath + ".before-state-op-$stamp.bak") -Force }
if ($httpChanged) { [System.IO.File]::WriteAllText($httpPath, $http, [System.Text.UTF8Encoding]::new($false)) }
if ($mainChanged) { [System.IO.File]::WriteAllText($mainPath, $main, [System.Text.UTF8Encoding]::new($false)) }

Write-Host 'Rust shadow State Mutation API eklendi.' -ForegroundColor Green
Write-Host 'POST http://127.0.0.1:8789/api/rust/state/op'
Write-Host 'Desteklenen islemler: notify, setPush, kv.set, aprof.save, aprof.del, prompter.clip, inbox.clear'
Write-Host 'Tum islemler yalnizca RAM shadow snapshotini degistirir; state.json yazilmaz.' -ForegroundColor Yellow
