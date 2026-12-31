//! MasaDeck config/state storage migration.
//!
//! Reads are compatible with server/store.js (primary -> .bak -> defaults,
//! shallow top-level merge). Atomic snapshot writers and Node-compatible
//! save scheduling are implemented and tested here, but intentionally are
//! NOT wired to live HTTP/WebSocket mutations yet. Node remains the sole
//! production writer until all mutation sites and DPAPI boundaries are moved.
//! secrets.json is never read or written by this module.

use std::{
    fs::{self, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex,
    },
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

#[cfg(not(windows))]
use std::fs::File;

use serde::Serialize;
use serde_json::{json, Map, Value};

#[derive(Debug, Clone)]
struct LoadedDocument {
    source: &'static str,
    bytes: u64,
}

#[derive(Debug)]
pub struct Store {
    data_dir: PathBuf,
    config: Value,
    state: Value,
    config_info: LoadedDocument,
    state_info: LoadedDocument,
    // All actual disk writes are serialized through this mutex.
    write_lock: Arc<Mutex<()>>,
    // Pending config timer is reset on every saveConfig call (250 ms).
    config_pending: Arc<Mutex<Option<(u64, Value)>>>,
    // Pending state timer is created once (1500 ms); later calls update the
    // snapshot without moving the original deadline, matching Node store.js.
    state_pending: Arc<Mutex<Option<(u64, Value)>>>,
    next_ticket: AtomicU64,
}

#[derive(Debug, Clone, Serialize)]
pub struct DocumentDiagnostics {
    /// `primary`, `backup`, or `defaults`.
    pub source: &'static str,
    pub bytes_read: u64,
    pub top_level_keys: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct StoreDiagnostics {
    pub component: &'static str,
    pub mode: &'static str,
    pub config: DocumentDiagnostics,
    pub state: DocumentDiagnostics,
    pub secrets_owner: &'static str,
    /// Live runtime writes remain disabled until Node/Rust mutation parity is verified.
    pub writes_enabled: bool,
}

impl Store {
    /// Open the data directory and load config/state using the same primary ->
    /// `.bak` -> defaults recovery order as `server/store.js`.
    pub fn open(data_dir: impl AsRef<Path>) -> io::Result<Self> {
        let data_dir = data_dir.as_ref().to_path_buf();
        fs::create_dir_all(&data_dir)?;

        let (config, config_info) = load_with_backup(
            &data_dir.join("config.json"),
            default_config(),
            "config.json",
        );
        let (state, state_info) =
            load_with_backup(&data_dir.join("state.json"), default_state(), "state.json");

        Ok(Self {
            data_dir,
            config,
            state,
            config_info,
            state_info,
            write_lock: Arc::new(Mutex::new(())),
            config_pending: Arc::new(Mutex::new(None)),
            state_pending: Arc::new(Mutex::new(None)),
            next_ticket: AtomicU64::new(1),
        })
    }

    pub fn config(&self) -> &Value {
        &self.config
    }

    pub fn state(&self) -> &Value {
        &self.state
    }

    /// Immediate snapshot write. Not connected to production mutation routes.
    #[allow(dead_code)]
    pub fn save_config_snapshot(&self, snapshot: &Value) -> io::Result<()> {
        let _guard = self.write_lock.lock().map_err(lock_error)?;
        self.cancel_pending_config()?;
        persist_json_with_backup(&self.data_dir.join("config.json"), snapshot)
    }

    /// Immediate snapshot write. Not connected to production mutation routes.
    #[allow(dead_code)]
    pub fn save_state_snapshot(&self, snapshot: &Value) -> io::Result<()> {
        let _guard = self.write_lock.lock().map_err(lock_error)?;
        self.cancel_pending_state()?;
        persist_json_with_backup(&self.data_dir.join("state.json"), snapshot)
    }

    /// Node-compatible `saveConfig`: reset the 250 ms deadline on every call.
    /// The snapshot must represent the latest full config object.
    #[allow(dead_code)]
    pub fn schedule_config_snapshot(&self, snapshot: &Value) -> io::Result<()> {
        let _schedule_guard = self.write_lock.lock().map_err(lock_error)?;
        let ticket = self.next_ticket.fetch_add(1, Ordering::Relaxed);
        {
            let mut pending = self.config_pending.lock().map_err(lock_error)?;
            *pending = Some((ticket, snapshot.clone()));
        }

        let pending = Arc::clone(&self.config_pending);
        let write_lock = Arc::clone(&self.write_lock);
        let target = self.data_dir.join("config.json");
        thread::Builder::new()
            .name("masadeck-config-save".to_owned())
            .spawn(move || {
                thread::sleep(Duration::from_millis(250));
                let Ok(_write_guard) = write_lock.lock() else { return; };
                let value = match pending.lock() {
                    Ok(mut pending) if pending.as_ref().is_some_and(|(id, _)| *id == ticket) => {
                        pending.take().map(|(_, value)| value)
                    }
                    _ => None,
                };
                if let Some(value) = value {
                    if let Err(error) = persist_json_with_backup(&target, &value) {
                        tracing::error!(path = %target.display(), error = %error, "Scheduled config save failed");
                    }
                }
            })
            .map_err(|error| {
                if let Ok(mut pending) = self.config_pending.lock() {
                    if pending.as_ref().is_some_and(|(id, _)| *id == ticket) {
                        *pending = None;
                    }
                }
                io::Error::new(io::ErrorKind::Other, format!("could not start config save timer: {error}"))
            })?;
        Ok(())
    }

    /// Node-compatible `saveState`: start a 1500 ms timer only once. Further
    /// calls update the snapshot but do not postpone the first deadline.
    #[allow(dead_code)]
    pub fn schedule_state_snapshot(&self, snapshot: &Value) -> io::Result<()> {
        let _schedule_guard = self.write_lock.lock().map_err(lock_error)?;
        let (ticket, spawn_timer) = {
            let mut pending = self.state_pending.lock().map_err(lock_error)?;
            match pending.as_mut() {
                Some((ticket, value)) => {
                    *value = snapshot.clone();
                    (*ticket, false)
                }
                None => {
                    let ticket = self.next_ticket.fetch_add(1, Ordering::Relaxed);
                    *pending = Some((ticket, snapshot.clone()));
                    (ticket, true)
                }
            }
        };

        if !spawn_timer {
            return Ok(());
        }

        let pending = Arc::clone(&self.state_pending);
        let write_lock = Arc::clone(&self.write_lock);
        let target = self.data_dir.join("state.json");
        thread::Builder::new()
            .name("masadeck-state-save".to_owned())
            .spawn(move || {
                thread::sleep(Duration::from_millis(1500));
                let Ok(_write_guard) = write_lock.lock() else { return; };
                let value = match pending.lock() {
                    Ok(mut pending) if pending.as_ref().is_some_and(|(id, _)| *id == ticket) => {
                        pending.take().map(|(_, value)| value)
                    }
                    _ => None,
                };
                if let Some(value) = value {
                    if let Err(error) = persist_json_with_backup(&target, &value) {
                        tracing::error!(path = %target.display(), error = %error, "Scheduled state save failed");
                    }
                }
            })
            .map_err(|error| {
                if let Ok(mut pending) = self.state_pending.lock() {
                    if pending.as_ref().is_some_and(|(id, _)| *id == ticket) {
                        *pending = None;
                    }
                }
                io::Error::new(io::ErrorKind::Other, format!("could not start state save timer: {error}"))
            })?;
        Ok(())
    }

    /// Node-compatible shutdown flush: if state was dirty, write it first;
    /// always write config second. Pending timers are invalidated under the
    /// same write lock so they cannot overwrite the final snapshots later.
    #[allow(dead_code)]
    pub fn flush_pending_snapshots(&self, config: &Value, state: &Value) -> io::Result<()> {
        let _guard = self.write_lock.lock().map_err(lock_error)?;
        let state_was_pending = self.cancel_pending_state()?;
        self.cancel_pending_config()?;

        if state_was_pending {
            persist_json_with_backup(&self.data_dir.join("state.json"), state)?;
        }
        persist_json_with_backup(&self.data_dir.join("config.json"), config)
    }

    /// Explicit flush of the loaded shadow snapshots, state then config.
    /// Kept for controlled migration tests; not called on live shutdown.
    #[allow(dead_code)]
    pub fn flush_loaded_snapshots(&self) -> io::Result<()> {
        self.flush_pending_snapshots(&self.config, &self.state)
    }

    fn cancel_pending_config(&self) -> io::Result<()> {
        self.config_pending.lock().map_err(lock_error)?.take();
        Ok(())
    }

    fn cancel_pending_state(&self) -> io::Result<bool> {
        Ok(self
            .state_pending
            .lock()
            .map_err(lock_error)?
            .take()
            .is_some())
    }

    /// Reports metadata only; no config values, device hashes, tokens, or secret material.
    pub fn diagnostics(&self) -> StoreDiagnostics {
        StoreDiagnostics {
            component: "rust-store-shadow",
            mode: "read-only-parity-check",
            config: DocumentDiagnostics {
                source: self.config_info.source,
                bytes_read: self.config_info.bytes,
                top_level_keys: self.config.as_object().map_or(0, Map::len),
            },
            state: DocumentDiagnostics {
                source: self.state_info.source,
                bytes_read: self.state_info.bytes,
                top_level_keys: self.state.as_object().map_or(0, Map::len),
            },
            secrets_owner: "node-dpapi-bridge",
            writes_enabled: false,
        }
    }
}

fn lock_error<T>(_: std::sync::PoisonError<T>) -> io::Error {
    io::Error::new(io::ErrorKind::Other, "store write lock poisoned")
}

fn load_with_backup(
    primary: &Path,
    defaults: Value,
    label: &'static str,
) -> (Value, LoadedDocument) {
    let backup = backup_path(primary);

    for (candidate, source) in [(primary, "primary"), (backup.as_path(), "backup")] {
        match fs::read(candidate) {
            Ok(bytes) => match serde_json::from_slice::<Value>(&bytes) {
                Ok(parsed) => {
                    if let Some(overlay) = parsed.as_object() {
                        let merged = merge_shallow(defaults.clone(), overlay);
                        return (
                            merged,
                            LoadedDocument {
                                source,
                                bytes: bytes.len() as u64,
                            },
                        );
                    }
                    tracing::warn!(file = label, path = %candidate.display(), "JSON root is not an object; trying backup/defaults");
                }
                Err(error) => {
                    tracing::warn!(file = label, path = %candidate.display(), error = %error, "JSON file is invalid; trying backup/defaults")
                }
            },
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => {
                tracing::warn!(file = label, path = %candidate.display(), error = %error, "Could not read JSON file; trying backup/defaults")
            }
        }
    }

    (
        defaults,
        LoadedDocument {
            source: "defaults",
            bytes: 0,
        },
    )
}

/// Node store.js performs `{ ...defaults, ...parsed }` (shallow top-level merge).
fn merge_shallow(defaults: Value, overlay: &Map<String, Value>) -> Value {
    let mut merged = defaults.as_object().cloned().unwrap_or_default();
    for (key, value) in overlay {
        merged.insert(key.clone(), value.clone());
    }
    Value::Object(merged)
}

fn serialize_snapshot(value: &Value) -> io::Result<Vec<u8>> {
    let mut output = Vec::new();
    let formatter = serde_json::ser::PrettyFormatter::with_indent(b" ");
    let mut serializer = serde_json::Serializer::with_formatter(&mut output, formatter);
    value.serialize(&mut serializer).map_err(|error| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("JSON serialization failed: {error}"),
        )
    })?;
    drop(serializer);
    // JSON.stringify(value, null, 1) does not append a trailing newline.
    Ok(output)
}

fn backup_path(primary: &Path) -> PathBuf {
    let mut name = primary.as_os_str().to_os_string();
    name.push(".bak");
    PathBuf::from(name)
}

fn write_synced_temp(target: &Path, bytes: &[u8]) -> io::Result<PathBuf> {
    let parent = target.parent().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "target has no parent directory",
        )
    })?;
    let name = target
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "target has no file name"))?;

    for attempt in 0..16_u8 {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let mut temp_name = name.to_os_string();
        temp_name.push(format!(".tmp-{}-{nonce}-{attempt}", std::process::id()));
        let temp_path = parent.join(temp_name);

        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }

        match options.open(&temp_path) {
            Ok(mut file) => {
                if let Err(error) = file.write_all(bytes).and_then(|_| file.sync_all()) {
                    drop(file);
                    let _ = fs::remove_file(&temp_path);
                    return Err(error);
                }
                drop(file);
                return Ok(temp_path);
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "could not allocate a unique temporary file name",
    ))
}

fn replace_same_directory(temp: &Path, target: &Path) -> io::Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;

        #[link(name = "Kernel32")]
        unsafe extern "system" {
            fn MoveFileExW(
                existing_file_name: *const u16,
                new_file_name: *const u16,
                flags: u32,
            ) -> i32;
        }

        const MOVEFILE_REPLACE_EXISTING: u32 = 0x1;
        const MOVEFILE_WRITE_THROUGH: u32 = 0x8;
        let temp_wide: Vec<u16> = temp.as_os_str().encode_wide().chain(Some(0)).collect();
        let target_wide: Vec<u16> = target.as_os_str().encode_wide().chain(Some(0)).collect();
        let result = unsafe {
            MoveFileExW(
                temp_wide.as_ptr(),
                target_wide.as_ptr(),
                MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
            )
        };
        if result == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
    #[cfg(not(windows))]
    {
        fs::rename(temp, target)?;
        if let Some(parent) = target.parent() {
            if let Ok(directory) = File::open(parent) {
                let _ = directory.sync_all();
            }
        }
        Ok(())
    }
}

fn write_atomic_file(target: &Path, bytes: &[u8]) -> io::Result<()> {
    let temp = write_synced_temp(target, bytes)?;
    match replace_same_directory(&temp, target) {
        Ok(()) => Ok(()),
        Err(error) => {
            let _ = fs::remove_file(&temp);
            Err(error)
        }
    }
}

fn persist_json_with_backup(primary: &Path, value: &Value) -> io::Result<()> {
    let bytes = serialize_snapshot(value)?;
    let backup = backup_path(primary);
    match fs::read(primary) {
        Ok(previous) => {
            // Never replace a valid last-known-good backup with a corrupt
            // primary. The loader may have recovered from this .bak file.
            let previous_is_valid_object = serde_json::from_slice::<Value>(&previous)
                .map(|value| value.is_object())
                .unwrap_or(false);
            if previous_is_valid_object {
                write_atomic_file(&backup, &previous)?;
            } else {
                tracing::warn!(path = %primary.display(), "Keeping existing backup because primary JSON is invalid");
            }
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    write_atomic_file(primary, &bytes)
}

fn widget(id: &str, kind: &str, x: u32, y: u32, w: u32, h: u32, options: Option<Value>) -> Value {
    let mut result = json!({"id":id,"type":kind,"x":x,"y":y,"w":w,"h":h});
    if let Some(options) = options {
        result["o"] = options;
    }
    result
}

fn default_config() -> Value {
    let pages = vec![
        json!({"id":"ana","name":"Ana","widgets":[
            widget("clock00","clock",0,0,4,2,None), widget("weather40","weather",4,0,3,2,None), widget("media70","media",7,0,5,2,None), widget("shortcuts02","shortcuts",0,2,6,3,None), widget("gauge62","gauge",6,2,2,2,Some(json!({"m":"cpu"}))), widget("gauge82","gauge",8,2,2,2,Some(json!({"m":"gpu"}))), widget("volume112","volume",11,2,1,4,None), widget("stat102","stat",10,2,1,2,Some(json!({"m":"mem"}))), widget("spectrum64","spectrum",6,4,5,2,None), widget("pagebuttons05","pagebuttons",0,5,6,1,None)
        ]}),
        json!({"id":"sis","name":"Sistem","widgets":[
            widget("chart00","chart",0,0,5,2,Some(json!({"m":"cpu","m2":"gpu"}))), widget("gpu50","gpu",5,0,4,3,None), widget("meters90","meters",9,0,3,4,None), widget("chart02","chart",0,2,5,2,Some(json!({"m":"down","m2":"up"}))), widget("topprocs53","topprocs",5,3,4,3,None), widget("cores04","cores",0,4,5,2,None), widget("stat94","stat",9,4,3,2,Some(json!({"m":"ping"})))
        ]}),
        json!({"id":"ses","name":"Ses","widgets":[
            widget("audiomixer00","audio-mixer",0,0,5,6,None), widget("audiooutputs50","audio-outputs",5,0,4,3,None), widget("microphone90","microphone",9,0,3,2,None), widget("panicmute92","panic-mute",9,2,3,2,None), widget("spectrum53","spectrum",5,3,4,3,None), widget("audiometer94","audio-meter",9,4,3,2,None)
        ]}),
        json!({"id":"kod","name":"Kod","widgets":[
            widget("sessions00","sessions",0,0,6,4,None), widget("quotas60","quotas",6,0,3,2,None), widget("pomodoro90","pomodoro",9,0,3,2,None), widget("githubstars62","github-stars",6,2,3,2,None), widget("checklist92","checklist",9,2,3,4,None), widget("scriptpad04","script-pad",0,4,6,2,None), widget("hackernews64","hackernews",6,4,3,2,None)
        ]}),
    ];
    json!({
        "port":8787,"lanPort":8788,"lan":false,"place":{"name":"İstanbul","lat":41.01,"lon":28.95},
        "theme":"gece","accent":"#9b7bff","shift":true,"ping":"1.1.1.1","lhm":"","ignore":"",
        "pages":pages,"devices":[],"rules":[],"scenes":[],"integ":{}
    })
}

fn default_state() -> Value {
    json!({"kv":{},"push":{},"inbox":[],"focus":{},"ctime":{},"aprof":[],"alias":{},"play":{},"notes":{},"scripts":{},"drops":{}})
}

#[cfg(test)]
mod tests {
    use super::Store;
    use serde_json::{json, Value};
    use std::{
        fs,
        path::PathBuf,
        thread,
        time::{Duration, SystemTime, UNIX_EPOCH},
    };

    fn temp_dir(label: &str) -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!(
            "masadeck-store-{label}-{}-{nonce}",
            std::process::id()
        ))
    }

    #[test]
    fn missing_files_load_node_compatible_defaults_without_enabling_writes() {
        let dir = temp_dir("defaults");
        let store = Store::open(&dir).unwrap();
        let report = store.diagnostics();
        assert_eq!(report.mode, "read-only-parity-check");
        assert!(!report.writes_enabled);
        assert_eq!(report.config.source, "defaults");
        assert_eq!(report.state.source, "defaults");
        assert_eq!(store.config()["port"], 8787);
        assert_eq!(store.config()["lanPort"], 8788);
        assert_eq!(store.config()["pages"].as_array().unwrap().len(), 4);
        assert_eq!(store.state()["inbox"], json!([]));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn primary_file_is_loaded_with_the_same_shallow_merge_as_node() {
        let dir = temp_dir("primary");
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("config.json"),
            r##"{"theme":"kagit","custom":true,"place":{"name":"Ankara"}}"##,
        )
        .unwrap();
        fs::write(dir.join("state.json"), r#"{"kv":{"a":1},"inbox":["x"]}"#).unwrap();
        let store = Store::open(&dir).unwrap();
        assert_eq!(store.diagnostics().config.source, "primary");
        assert_eq!(store.diagnostics().state.source, "primary");
        assert_eq!(store.config()["theme"], "kagit");
        assert_eq!(store.config()["custom"], true);
        assert_eq!(store.config()["place"], json!({"name":"Ankara"}));
        assert_eq!(store.config()["port"], 8787);
        assert_eq!(store.state()["kv"]["a"], 1);
        assert_eq!(store.state()["inbox"], json!(["x"]));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn invalid_primary_recovers_from_backup() {
        let dir = temp_dir("backup");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("config.json"), "{broken-json").unwrap();
        fs::write(dir.join("config.json.bak"), r#"{"theme":"oled"}"#).unwrap();
        let store = Store::open(&dir).unwrap();
        assert_eq!(store.diagnostics().config.source, "backup");
        assert_eq!(store.config()["theme"], "oled");
        assert_eq!(store.config()["port"], 8787);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn save_after_backup_recovery_does_not_overwrite_last_good_backup_with_corrupt_primary() {
        let dir = temp_dir("preserve-good-backup");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("config.json"), "{corrupt").unwrap();
        let good_backup = br#"{"theme":"known-good"}"#;
        fs::write(dir.join("config.json.bak"), good_backup).unwrap();
        let store = Store::open(&dir).unwrap();
        assert_eq!(store.diagnostics().config.source, "backup");
        store.save_config_snapshot(&json!({"theme":"new"})).unwrap();
        assert_eq!(fs::read(dir.join("config.json.bak")).unwrap(), good_backup);
        let saved: Value =
            serde_json::from_slice(&fs::read(dir.join("config.json")).unwrap()).unwrap();
        assert_eq!(saved["theme"], "new");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn secrets_file_is_not_loaded_or_exposed_by_shadow_store() {
        let dir = temp_dir("secrets");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("secrets.json"), r#"{"api":"must-not-be-read"}"#).unwrap();
        let store = Store::open(&dir).unwrap();
        let report = store.diagnostics();
        assert_eq!(report.secrets_owner, "node-dpapi-bridge");
        assert!(!report.writes_enabled);
        assert!(store.config().get("api").is_none());
        assert!(store.state().get("api").is_none());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn config_write_replaces_primary_and_preserves_previous_file_as_backup() {
        let dir = temp_dir("write-backup");
        fs::create_dir_all(&dir).unwrap();
        let primary = dir.join("config.json");
        let previous = br#"{"theme":"gece","revision":1}"#;
        fs::write(&primary, previous).unwrap();
        let store = Store::open(&dir).unwrap();
        let next = json!({"theme":"kagit","revision":2});
        store.save_config_snapshot(&next).unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&fs::read(&primary).unwrap()).unwrap(),
            next
        );
        assert_eq!(fs::read(dir.join("config.json.bak")).unwrap(), previous);
        assert!(fs::read_dir(&dir).unwrap().all(|entry| !entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .contains(".tmp-")));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn first_write_creates_primary_without_fabricating_a_backup() {
        let dir = temp_dir("first-write");
        let store = Store::open(&dir).unwrap();
        let state = json!({"kv":{"fresh":true}});
        store.save_state_snapshot(&state).unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&fs::read(dir.join("state.json")).unwrap()).unwrap(),
            state
        );
        assert!(!dir.join("state.json.bak").exists());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn config_and_state_writes_never_touch_secrets_file() {
        let dir = temp_dir("secrets-write");
        fs::create_dir_all(&dir).unwrap();
        let secret_bytes = br#"{"api":"dpapi-ciphertext"}"#;
        fs::write(dir.join("secrets.json"), secret_bytes).unwrap();
        let store = Store::open(&dir).unwrap();
        store
            .save_config_snapshot(&json!({"theme":"oled"}))
            .unwrap();
        store.save_state_snapshot(&json!({"kv":{}})).unwrap();
        assert_eq!(fs::read(dir.join("secrets.json")).unwrap(), secret_bytes);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn concurrent_state_snapshots_do_not_leave_partial_json() {
        let dir = temp_dir("parallel");
        let store = std::sync::Arc::new(Store::open(&dir).unwrap());
        let mut workers = Vec::new();
        for n in 0..8 {
            let store = std::sync::Arc::clone(&store);
            workers.push(thread::spawn(move || {
                store
                    .save_state_snapshot(&json!({"writer":n,"items":[1,2,3]}))
                    .unwrap()
            }));
        }
        for worker in workers {
            worker.join().unwrap();
        }
        let parsed: Value =
            serde_json::from_slice(&fs::read(dir.join("state.json")).unwrap()).unwrap();
        assert!(parsed["writer"].as_u64().is_some());
        assert_eq!(parsed["items"], json!([1, 2, 3]));
        let backup: Value =
            serde_json::from_slice(&fs::read(dir.join("state.json.bak")).unwrap()).unwrap();
        assert!(backup["writer"].as_u64().is_some());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn snapshot_serialization_has_one_space_indent_and_no_trailing_newline() {
        let dir = temp_dir("serialize");
        let store = Store::open(&dir).unwrap();
        let value = json!({"theme":"oled","nested":{"enabled":true}});
        store.save_config_snapshot(&value).unwrap();
        let bytes = fs::read(dir.join("config.json")).unwrap();
        assert_ne!(bytes.last(), Some(&b'\n'));
        let text = String::from_utf8(bytes).unwrap();
        assert!(text.lines().any(|line| line == " \"nested\": {"));
        assert!(text.lines().any(|line| line == "  \"enabled\": true"));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn config_debounce_resets_the_250ms_deadline() {
        let dir = temp_dir("config-debounce");
        let store = Store::open(&dir).unwrap();
        store
            .schedule_config_snapshot(&json!({"revision":1}))
            .unwrap();
        thread::sleep(Duration::from_millis(200));
        store
            .schedule_config_snapshot(&json!({"revision":2}))
            .unwrap();
        thread::sleep(Duration::from_millis(100));
        assert!(
            !dir.join("config.json").exists(),
            "old config timer must have been cancelled"
        );
        thread::sleep(Duration::from_millis(250));
        let saved: Value =
            serde_json::from_slice(&fs::read(dir.join("config.json")).unwrap()).unwrap();
        assert_eq!(saved["revision"], 2);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn state_debounce_keeps_first_1500ms_deadline_but_saves_latest_snapshot() {
        let dir = temp_dir("state-debounce");
        let store = Store::open(&dir).unwrap();
        store
            .schedule_state_snapshot(&json!({"revision":1}))
            .unwrap();
        thread::sleep(Duration::from_millis(1000));
        store
            .schedule_state_snapshot(&json!({"revision":2}))
            .unwrap();
        thread::sleep(Duration::from_millis(650));
        let saved: Value =
            serde_json::from_slice(&fs::read(dir.join("state.json")).unwrap()).unwrap();
        assert_eq!(saved["revision"], 2);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn flush_cancels_timers_writes_pending_state_then_always_config() {
        let dir = temp_dir("flush-pending");
        let store = Store::open(&dir).unwrap();
        store.schedule_state_snapshot(&json!({"old":true})).unwrap();
        store
            .schedule_config_snapshot(&json!({"old":true}))
            .unwrap();
        let config = json!({"theme":"final"});
        let state = json!({"kv":{"final":true}});
        store.flush_pending_snapshots(&config, &state).unwrap();
        let saved_config: Value =
            serde_json::from_slice(&fs::read(dir.join("config.json")).unwrap()).unwrap();
        let saved_state: Value =
            serde_json::from_slice(&fs::read(dir.join("state.json")).unwrap()).unwrap();
        assert_eq!(saved_config, config);
        assert_eq!(saved_state, state);
        thread::sleep(Duration::from_millis(1600));
        assert_eq!(
            serde_json::from_slice::<Value>(&fs::read(dir.join("config.json")).unwrap()).unwrap(),
            config
        );
        assert_eq!(
            serde_json::from_slice::<Value>(&fs::read(dir.join("state.json")).unwrap()).unwrap(),
            state
        );
        fs::remove_dir_all(dir).unwrap();
    }
}
