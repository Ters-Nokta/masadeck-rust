//! Rust-side shadow State Manager for persistent widget state.
//!
//! This module mirrors the state mutations selected from server/hub.js:
//! notify, setPush, kv.set, audio-profile save/delete, prompter script capture,
//! and inbox.clear. It deliberately starts in shadow-only mode. Production
//! Node.js remains the sole writer until API routing, WebSocket authority,
//! and single-writer cutover are explicitly verified.

#![allow(dead_code)]

use std::{
    io,
    sync::{Arc, Mutex},
    time::{SystemTime, UNIX_EPOCH},
};

use serde_json::{json, Map, Value};

use crate::store::Store;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PersistenceMode {
    ShadowOnly,
    CanaryWriter,
    PrimaryWriter,
}

#[derive(Debug)]
pub struct StateManager {
    store: Arc<Store>,
    state: Mutex<Value>,
    config: Mutex<Value>,
    mode: PersistenceMode,
    ctime_events: Mutex<u64>,
}

impl StateManager {
    /// Safe default: mirror state mutations in memory but never write files.
    pub fn shadow(store: Arc<Store>) -> Self {
        Self::new(store, PersistenceMode::ShadowOnly)
    }

    /// Explicit opt-in constructor for an isolated canary data directory only.
    /// Do not use with the live Node data directory while Node is running.
    pub fn canary_writer(store: Arc<Store>) -> Self {
        Self::new(store, PersistenceMode::CanaryWriter)
    }

    pub fn primary_writer(store: Arc<Store>) -> Self {
        Self::new(store, PersistenceMode::PrimaryWriter)
    }

    fn new(store: Arc<Store>, mode: PersistenceMode) -> Self {
        let state = store.state().clone();
        let config = store.config().clone();
        Self {
            store,
            state: Mutex::new(state),
            config: Mutex::new(config),
            mode,
            ctime_events: Mutex::new(0),
        }
    }

    pub fn mode(&self) -> PersistenceMode {
        self.mode
    }

    pub fn writes_enabled(&self) -> bool {
        matches!(
            self.mode,
            PersistenceMode::CanaryWriter | PersistenceMode::PrimaryWriter
        )
    }

    pub fn mode_name(&self) -> &'static str {
        match self.mode {
            PersistenceMode::ShadowOnly => "shadow-only",
            PersistenceMode::CanaryWriter => "canary-writer",
            PersistenceMode::PrimaryWriter => "primary-writer",
        }
    }

    pub fn snapshot(&self) -> io::Result<Value> {
        self.state
            .lock()
            .map(|state| state.clone())
            .map_err(lock_error)
    }

    pub fn config_snapshot(&self) -> io::Result<Value> {
        self.config
            .lock()
            .map(|config| config.clone())
            .map_err(lock_error)
    }
    pub fn replace_state_snapshot(&self, snapshot: &Value, flush_now: bool) -> io::Result<()> {
        if !snapshot.is_object() {
            return Err(invalid("state snapshot must be an object"));
        }

        let mut state = self.state.lock().map_err(lock_error)?;
        let previous = state.clone();
        *state = snapshot.clone();

        let result = if flush_now {
            self.store.save_state_snapshot(&state)
        } else {
            self.store.schedule_state_snapshot(&state)
        };

        if let Err(error) = result {
            *state = previous;
            return Err(error);
        }

        Ok(())
    }

    pub fn replace_config_snapshot(&self, snapshot: &Value, flush_now: bool) -> io::Result<()> {
        if !snapshot.is_object() {
            return Err(invalid("config snapshot must be an object"));
        }

        let mut config = self.config.lock().map_err(lock_error)?;
        let previous = config.clone();
        *config = snapshot.clone();

        let result = if flush_now {
            self.store.save_config_snapshot(&config)
        } else {
            self.store.schedule_config_snapshot(&config)
        };

        if let Err(error) = result {
            *config = previous;
            return Err(error);
        }

        Ok(())
    }

    /// Mirrors hub.js `notify`: message/title are bounded and inbox is capped at 50.
    pub fn notify(&self, message: &str, title: Option<&str>) -> io::Result<()> {
        self.update(|state| {
            let inbox = ensure_array(state, "inbox");
            inbox.insert(
                0,
                json!({
                    "m": truncate_chars(message, 500),
                    "title": truncate_chars(title.unwrap_or(""), 80),
                    "at": now_ms(),
                }),
            );
            inbox.truncate(50);
            Ok(())
        })
    }

    /// Mirrors hub.js `setPush`: latest value plus a 60-sample numeric history.
    pub fn set_push(&self, key: &str, value: &Value) -> io::Result<()> {
        validate_key(key, 60)?;
        self.update(|state| {
            let push = ensure_object(state, "push");
            let previous = push
                .get(key)
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default();
            let mut history = previous
                .get("h")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            history.push(numeric_history_value(value));
            if history.len() > 60 {
                let trim = history.len() - 60;
                history.drain(0..trim);
            }
            let stored_value = if value.is_object() || value.is_array() {
                serde_json::to_string(value).unwrap_or_else(|_| "null".to_owned())
            } else {
                js_string(value)
            };
            push.insert(
                key.to_owned(),
                json!({
                    "v": truncate_chars(&stored_value, 200),
                    "at": now_ms(),
                    "h": history,
                }),
            );

            // Node removes the oldest inserted property once the map grows >200.
            // Persisted samples carry timestamps, so use the oldest timestamp
            // as a stable approximation even when serde_json's map is sorted.
            while push.len() > 200 {
                let oldest = push
                    .iter()
                    .min_by_key(|(name, item)| {
                        (
                            item.get("at").and_then(Value::as_u64).unwrap_or(0),
                            (**name).clone(),
                        )
                    })
                    .map(|(name, _)| name.clone());
                if let Some(oldest) = oldest {
                    push.remove(&oldest);
                } else {
                    break;
                }
            }
            Ok(())
        })
    }

    /// Mirrors hub.js `kv.set`: shallow-merge widget data, cap JSON size at 20k,
    /// and optionally account a Pomodoro completion in `focus[day]`.
    pub fn kv_set(
        &self,
        widget_id: &str,
        patch: &Value,
        done_minutes: Option<f64>,
        local_day: Option<&str>,
    ) -> io::Result<()> {
        validate_key(widget_id, 40)?;
        let patch = patch
            .as_object()
            .ok_or_else(|| invalid("kv.set value must be a JSON object"))?
            .clone();

        self.update(|state| {
            let kv = ensure_object(state, "kv");
            let mut merged = kv
                .get(widget_id)
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default();
            for (key, value) in patch {
                merged.insert(key, value);
            }
            let merged_value = Value::Object(merged);
            let json_len_utf16 = serde_json::to_string(&merged_value)
                .map(|s| s.encode_utf16().count())
                .unwrap_or(usize::MAX);
            if json_len_utf16 > 20_000 {
                // Match hub.js: remove this widget's in-memory state and return
                // an error without scheduling a disk write.
                kv.remove(widget_id);
                return Err(invalid("widget state exceeds 20000 characters"));
            }
            kv.insert(widget_id.to_owned(), merged_value);

            if let Some(done) = done_minutes.filter(|n| *n != 0.0 && n.is_finite()) {
                let day = local_day
                    .ok_or_else(|| invalid("local_day is required for focus accounting"))?;
                validate_day(day)?;
                let focus = ensure_object(state, "focus");
                let previous = focus.get(day).and_then(Value::as_f64).unwrap_or(0.0);
                focus.insert(day.to_owned(), json_number(previous + done.min(240.0)));
            }
            Ok(())
        })
    }

    /// Mirrors hub.js `aprof.save`. Caller obtains the audio snapshot from the
    /// platform bridge; StateManager only persists the bounded state record.
    pub fn save_audio_profile(&self, name: &str, audio_snapshot: &Value) -> io::Result<()> {
        self.update(|state| {
            let profiles = ensure_array(state, "aprof");
            profiles.insert(
                0,
                json!({ "n": truncate_chars(name, 80), "s": audio_snapshot }),
            );
            profiles.truncate(8);
            Ok(())
        })
    }

    /// Mirrors hub.js `aprof.del`.
    pub fn delete_audio_profile(&self, index: usize) -> io::Result<()> {
        self.update(|state| {
            let profiles = ensure_array(state, "aprof");
            if index >= profiles.len() {
                return Err(invalid("audio profile index does not exist"));
            }
            profiles.remove(index);
            Ok(())
        })
    }

    /// Mirrors `prompter.clip`'s persisted state shape. Clipboard access remains
    /// a separate privileged bridge operation; only the resulting text is passed here.
    pub fn save_script(&self, widget_id: &str, text: &str, base_text: &str) -> io::Result<()> {
        validate_key(widget_id, 40)?;
        self.update(|state| {
            let scripts = ensure_object(state, "scripts");
            scripts.insert(
                widget_id.to_owned(),
                json!({
                    "t": truncate_chars(text, 60_000),
                    "base": base_text,
                }),
            );
            Ok(())
        })
    }

    pub fn record_drop(&self, widget_id: &str, record: &Value) -> io::Result<()> {
        validate_key(widget_id, 40)?;

        let name = record
            .get("n")
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| invalid("drop record name is required"))?;
        let path = record
            .get("p")
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| invalid("drop record path is required"))?;
        let size = record
            .get("size")
            .and_then(Value::as_u64)
            .ok_or_else(|| invalid("drop record size must be an unsigned integer"))?;
        let at = record
            .get("at")
            .and_then(Value::as_u64)
            .ok_or_else(|| invalid("drop record timestamp must be an unsigned integer"))?;

        let widget_id = widget_id.to_owned();
        let stored = json!({
            "n": name,
            "size": size,
            "at": at,
            "p": path,
        });

        self.update(move |state| {
            let drops = ensure_object(state, "drops");
            let history = drops
                .entry(widget_id)
                .or_insert_with(|| Value::Array(Vec::new()));
            let history = history
                .as_array_mut()
                .ok_or_else(|| invalid("drop history must be an array"))?;
            history.insert(0, stored);
            history.truncate(12);
            Ok(())
        })
    }

    pub fn record_alias(&self, app_id: &str, window_id: &str) -> io::Result<()> {
        validate_key(app_id, 512)?;
        validate_key(window_id, 512)?;

        let app_id = app_id.to_owned();
        let window_id = window_id.to_owned();

        self.update(move |state| {
            ensure_object(state, "alias").insert(app_id, Value::String(window_id));
            Ok(())
        })
    }

    pub fn record_game_tick(
        &self,
        game_id: Option<&str>,
        local_day: Option<&str>,
    ) -> io::Result<()> {
        let game_id = game_id.map(str::to_owned);
        let day = match game_id {
            Some(_) => {
                let day = local_day.ok_or_else(|| invalid("local_day is required"))?;
                validate_day(day)?;
                Some(day.to_owned())
            }
            None => None,
        };

        if let Some(id) = game_id.as_deref() {
            validate_key(id, 200)?;
        }

        self.update_with_persist(game_id.is_some(), move |state| {
            let play = ensure_object(state, "play");

            let Some(game_id) = game_id else {
                play.insert("id".to_owned(), Value::Null);
                return Ok(());
            };

            let changed = play.get("id").and_then(Value::as_str) != Some(game_id.as_str());
            if changed {
                play.insert("since".to_owned(), json!(now_ms()));
            }
            play.insert("id".to_owned(), Value::String(game_id.clone()));

            let days = play
                .entry("days".to_owned())
                .or_insert_with(|| Value::Object(Map::new()));
            let days = days
                .as_object_mut()
                .ok_or_else(|| invalid("play days must be an object"))?;

            let game_days = days
                .entry(game_id)
                .or_insert_with(|| Value::Object(Map::new()));
            let game_days = game_days
                .as_object_mut()
                .ok_or_else(|| invalid("game day history must be an object"))?;

            let day = day.ok_or_else(|| invalid("local_day is required"))?;
            let previous = game_days.get(&day).and_then(Value::as_f64).unwrap_or(0.0);
            game_days.insert(day, json_number(previous + 5.0));
            Ok(())
        })
    }

    pub fn record_app_time(&self, local_day: &str, app_name: &str) -> io::Result<()> {
        validate_day(local_day)?;
        if app_name.is_empty() {
            return Err(invalid("app name is required"));
        }

        let mut counter = self.ctime_events.lock().map_err(lock_error)?;
        let previous_counter = *counter;
        let persist = previous_counter % 15 == 0;
        *counter = previous_counter + 1;

        let day = local_day.to_owned();
        let name = app_name.to_owned();

        let result = self.update_with_persist(persist, move |state| {
            let days = ensure_object(state, "ctime");
            let apps_value = days
                .entry(day.clone())
                .or_insert_with(|| Value::Object(Map::new()));
            let apps = apps_value
                .as_object_mut()
                .ok_or_else(|| invalid("ctime day must be an object"))?;

            let previous = apps.get(&name).and_then(Value::as_f64).unwrap_or(0.0);
            apps.insert(name, json_number(previous + 1.0));

            while days.len() > 30 {
                let oldest = days.keys().min().cloned();
                if let Some(oldest) = oldest {
                    days.remove(&oldest);
                } else {
                    break;
                }
            }

            Ok(())
        });

        if result.is_err() {
            *counter = previous_counter;
        }

        result
    }

    pub fn save_video_notes(&self, file_id: &str, record: Option<&Value>) -> io::Result<()> {
        validate_key(file_id, 512)?;

        let record = if let Some(record) = record {
            if !record.get("n").is_some_and(Value::is_string)
                || !record.get("s").is_some_and(Value::is_string)
                || !record.get("at").is_some_and(Value::is_number)
            {
                return Err(invalid("video note record metadata is invalid"));
            }

            let notes = record
                .get("l")
                .and_then(Value::as_array)
                .ok_or_else(|| invalid("video note list must be an array"))?;

            let mut normalized = record.clone();
            normalized["l"] = Value::Array(clean_video_notes(notes));
            Some(normalized)
        } else {
            None
        };

        let file_id = file_id.to_owned();

        self.update(move |state| {
            let notes = ensure_object(state, "notes");

            match record {
                Some(record) if !record["l"].as_array().is_some_and(Vec::is_empty) => {
                    notes.insert(file_id, record);
                }
                _ => {
                    notes.remove(&file_id);
                }
            }

            while notes.len() > 150 {
                let oldest = notes
                    .iter()
                    .min_by(|left, right| {
                        let left_at = left.1.get("at").and_then(Value::as_f64).unwrap_or(0.0);
                        let right_at = right.1.get("at").and_then(Value::as_f64).unwrap_or(0.0);
                        left_at
                            .total_cmp(&right_at)
                            .then_with(|| left.0.as_str().cmp(right.0.as_str()))
                    })
                    .map(|(key, _)| key.clone());

                if let Some(oldest) = oldest {
                    notes.remove(&oldest);
                } else {
                    break;
                }
            }

            Ok(())
        })
    }
    /// Mirrors hub.js `inbox.clear`.
    pub fn clear_inbox(&self) -> io::Result<()> {
        self.update(|state| {
            state["inbox"] = Value::Array(Vec::new());
            Ok(())
        })
    }

    fn update<F>(&self, operation: F) -> io::Result<()>
    where
        F: FnOnce(&mut Value) -> io::Result<()>,
    {
        self.update_with_persist(true, operation)
    }

    fn update_with_persist<F>(&self, persist: bool, operation: F) -> io::Result<()>
    where
        F: FnOnce(&mut Value) -> io::Result<()>,
    {
        let mut state = self.state.lock().map_err(lock_error)?;
        let previous = state.clone();
        operation(&mut state)?;

        if persist && self.writes_enabled() {
            if let Err(error) = self.store.schedule_state_snapshot(&state) {
                *state = previous;
                return Err(error);
            }
        }
        Ok(())
    }
}

fn ensure_object<'a>(root: &'a mut Value, key: &str) -> &'a mut Map<String, Value> {
    if !root.get(key).is_some_and(Value::is_object) {
        root[key] = Value::Object(Map::new());
    }
    root.get_mut(key)
        .and_then(Value::as_object_mut)
        .expect("object was initialized")
}

fn ensure_array<'a>(root: &'a mut Value, key: &str) -> &'a mut Vec<Value> {
    if !root.get(key).is_some_and(Value::is_array) {
        root[key] = Value::Array(Vec::new());
    }
    root.get_mut(key)
        .and_then(Value::as_array_mut)
        .expect("array was initialized")
}

fn validate_key(value: &str, max: usize) -> io::Result<()> {
    if value.is_empty() || value.chars().count() > max || value.chars().any(char::is_control) {
        return Err(invalid("invalid state key"));
    }
    Ok(())
}

fn validate_day(day: &str) -> io::Result<()> {
    let bytes = day.as_bytes();
    if bytes.len() != 10
        || bytes[4] != b'-'
        || bytes[7] != b'-'
        || !bytes
            .iter()
            .enumerate()
            .all(|(i, b)| [4, 7].contains(&i) || b.is_ascii_digit())
    {
        return Err(invalid("local_day must use YYYY-MM-DD"));
    }
    Ok(())
}

fn video_note_timestamp(value: Option<&Value>) -> f64 {
    let number = match value {
        None | Some(Value::Null) => 0.0,
        Some(Value::Bool(value)) => {
            if *value {
                1.0
            } else {
                0.0
            }
        }
        Some(Value::Number(value)) => value.as_f64().unwrap_or(0.0),
        Some(Value::String(value)) => {
            let value = value.trim();
            if value.is_empty() {
                0.0
            } else {
                value.parse::<f64>().unwrap_or(0.0)
            }
        }
        Some(Value::Array(_)) => {
            let value = js_string(value.unwrap()).trim().to_owned();
            if value.is_empty() {
                0.0
            } else {
                value.parse::<f64>().unwrap_or(0.0)
            }
        }
        Some(Value::Object(_)) => 0.0,
    };

    if number.is_finite() {
        number.clamp(0.0, 86400.0)
    } else {
        0.0
    }
}

fn clean_video_notes(notes: &[Value]) -> Vec<Value> {
    let tags = ["Kesim", "Altyazı", "Ses", "MG", "Renk", "Güzel", ""];

    let mut cleaned = notes
        .iter()
        .take(200)
        .map(|note| {
            let timestamp = video_note_timestamp(note.get("t"));
            let tag = note
                .get("g")
                .and_then(Value::as_str)
                .filter(|tag| tags.contains(tag))
                .unwrap_or("");

            let message = match note.get("m") {
                None | Some(Value::Null) => String::new(),
                Some(value) => js_string(value),
            };

            let message = truncate_chars(
                &message.split_whitespace().collect::<Vec<_>>().join(" "),
                400,
            );

            serde_json::json!({
                "t": json_number(timestamp),
                "g": tag,
                "m": message
            })
        })
        .collect::<Vec<_>>();

    cleaned.sort_by(|left, right| {
        let left_time = left["t"].as_f64().unwrap_or(0.0);
        let right_time = right["t"].as_f64().unwrap_or(0.0);
        left_time.total_cmp(&right_time)
    });

    cleaned
}
fn truncate_chars(value: &str, max: usize) -> String {
    value.chars().take(max).collect()
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn numeric_history_value(value: &Value) -> Value {
    match value {
        Value::Null => json!(0),
        Value::Bool(value) => json!(if *value { 1 } else { 0 }),
        Value::Number(number) => number
            .as_f64()
            .filter(|n| n.is_finite())
            .map_or(Value::Null, json_number),
        Value::String(text) if text.is_empty() => Value::Null,
        Value::String(text) => text
            .trim()
            .parse::<f64>()
            .ok()
            .filter(|n| n.is_finite())
            .map_or(Value::Null, json_number),
        _ => Value::Null,
    }
}

/// JavaScript has a single Number type and JSON.stringify(5.0) emits `5`.
/// serde_json distinguishes integer and floating-point Number variants, so
/// normalize finite integral f64 values before building the JSON snapshot.
fn json_number(value: f64) -> Value {
    if value.is_finite() && value.fract() == 0.0 {
        // Keep casts inside exclusive power-of-two bounds: `i64::MAX as f64`
        // and `u64::MAX as f64` round up to the next representable boundary.
        if value >= i64::MIN as f64 && value < 9_223_372_036_854_775_808.0 {
            return json!(value as i64);
        }
        if value >= 0.0 && value < 18_446_744_073_709_551_616.0 {
            return json!(value as u64);
        }
    }
    json!(value)
}

fn js_string(value: &Value) -> String {
    match value {
        Value::Null => "null".to_owned(),
        Value::Bool(value) => value.to_string(),
        Value::Number(value) => value.to_string(),
        Value::String(value) => value.clone(),
        Value::Array(items) => items
            .iter()
            .map(|v| {
                if v.is_null() {
                    String::new()
                } else {
                    js_string(v)
                }
            })
            .collect::<Vec<_>>()
            .join(","),
        Value::Object(_) => "[object Object]".to_owned(),
    }
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}

fn lock_error<T>(_: std::sync::PoisonError<T>) -> io::Error {
    io::Error::new(io::ErrorKind::Other, "state manager lock poisoned")
}

#[cfg(test)]
mod tests {
    use super::{PersistenceMode, StateManager};
    use crate::store::Store;
    use serde_json::{json, Value};
    use std::{
        fs,
        path::PathBuf,
        sync::Arc,
        thread,
        time::{Duration, SystemTime, UNIX_EPOCH},
    };

    fn temp_dir(label: &str) -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!(
            "masadeck-state-manager-{label}-{}-{nonce}",
            std::process::id()
        ))
    }

    fn manager(label: &str, canary: bool) -> (PathBuf, StateManager) {
        let dir = temp_dir(label);
        let store = Arc::new(Store::open(&dir).unwrap());
        let manager = if canary {
            StateManager::canary_writer(store)
        } else {
            StateManager::shadow(store)
        };
        (dir, manager)
    }

    #[test]
    fn shadow_mode_mutates_in_memory_without_writing_live_files() {
        let (dir, manager) = manager("shadow", false);
        assert_eq!(manager.mode(), PersistenceMode::ShadowOnly);
        manager.notify("hello", Some("title")).unwrap();
        manager.set_push("cpu", &json!(42)).unwrap();
        manager
            .kv_set("clock00", &json!({"value":1}), None, None)
            .unwrap();
        assert!(!manager.writes_enabled());
        assert!(!dir.join("state.json").exists());
        let state = manager.snapshot().unwrap();
        assert_eq!(state["inbox"][0]["m"], "hello");
        assert_eq!(state["push"]["cpu"]["h"], json!([42]));
        assert_eq!(state["kv"]["clock00"]["value"], 1);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn notify_bounds_message_title_and_inbox_to_node_limits() {
        let (dir, manager) = manager("notify", false);
        for index in 0..55 {
            manager
                .notify(&format!("message-{index}"), Some(&"t".repeat(100)))
                .unwrap();
        }
        let state = manager.snapshot().unwrap();
        assert_eq!(state["inbox"].as_array().unwrap().len(), 50);
        assert_eq!(state["inbox"][0]["m"], "message-54");
        assert_eq!(
            state["inbox"][0]["title"].as_str().unwrap().chars().count(),
            80
        );
        assert_eq!(state["inbox"][49]["m"], "message-5");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn push_keeps_sixty_history_samples_and_limits_keys() {
        let (dir, manager) = manager("push", false);
        for n in 0..65 {
            manager.set_push("cpu", &json!(n)).unwrap();
        }
        let mut state = manager.snapshot().unwrap();
        assert_eq!(state["push"]["cpu"]["h"].as_array().unwrap().len(), 60);
        assert_eq!(state["push"]["cpu"]["h"][0], 5);
        assert_eq!(state["push"]["cpu"]["h"][59], 64);
        for n in 0..205 {
            manager.set_push(&format!("key-{n:03}"), &json!(n)).unwrap();
        }
        state = manager.snapshot().unwrap();
        assert_eq!(state["push"].as_object().unwrap().len(), 200);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn push_numeric_history_matches_javascript_integer_number_shape() {
        let (dir, manager) = manager("push-number-shape", false);
        manager.set_push("integer", &json!("5.0")).unwrap();
        manager.set_push("fraction", &json!(1.25)).unwrap();
        let state = manager.snapshot().unwrap();
        assert_eq!(state["push"]["integer"]["h"][0], json!(5));
        assert_eq!(state["push"]["fraction"]["h"][0], json!(1.25));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn kv_set_merges_patch_accounts_focus_and_rejects_oversized_widget_state() {
        let (dir, manager) = manager("kv", false);
        manager
            .kv_set(
                "pomodoro90",
                &json!({"a":1}),
                Some(25.0),
                Some("2026-12-30"),
            )
            .unwrap();
        manager
            .kv_set(
                "pomodoro90",
                &json!({"b":2}),
                Some(30.0),
                Some("2026-12-30"),
            )
            .unwrap();
        let state = manager.snapshot().unwrap();
        assert_eq!(state["kv"]["pomodoro90"], json!({"a":1,"b":2}));
        assert_eq!(state["focus"]["2026-12-30"], 55);
        let too_large = json!({"blob":"x".repeat(20_100)});
        assert!(manager
            .kv_set("pomodoro90", &too_large, None, None)
            .is_err());
        assert!(manager.snapshot().unwrap()["kv"]
            .get("pomodoro90")
            .is_none());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn audio_profiles_are_capped_at_eight_and_can_be_deleted() {
        let (dir, manager) = manager("aprof", false);
        for n in 0..10 {
            manager
                .save_audio_profile(&format!("profile-{n}"), &json!({"out":[]}))
                .unwrap();
        }
        let state = manager.snapshot().unwrap();
        assert_eq!(state["aprof"].as_array().unwrap().len(), 8);
        assert_eq!(state["aprof"][0]["n"], "profile-9");
        manager.delete_audio_profile(0).unwrap();
        assert_eq!(
            manager.snapshot().unwrap()["aprof"]
                .as_array()
                .unwrap()
                .len(),
            7
        );
        assert!(manager.delete_audio_profile(99).is_err());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn scripts_are_bounded_and_inbox_can_be_cleared() {
        let (dir, manager) = manager("script", false);
        manager
            .save_script("prompter00", &"x".repeat(60_100), "base")
            .unwrap();
        manager.notify("notice", None).unwrap();
        manager.clear_inbox().unwrap();
        let state = manager.snapshot().unwrap();
        assert_eq!(
            state["scripts"]["prompter00"]["t"]
                .as_str()
                .unwrap()
                .chars()
                .count(),
            60_000
        );
        assert_eq!(state["scripts"]["prompter00"]["base"], "base");
        assert_eq!(state["inbox"], json!([]));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn video_notes_match_node_cleaning_and_sorting() {
        let (dir, manager) = manager("video-note-cleaning", false);

        manager
            .save_video_notes(
                "video-clean",
                Some(&json!({
                    "n": "video.mp4",
                    "s": "root|video",
                    "at": 100,
                    "l": [
                        {"t": 90000, "g": "invalid", "m": "  ilk   not\n  devam  "},
                        {"t": -5, "g": "Kesim", "m": null},
                        {"t": "12.5", "g": "Ses", "m": 42},
                        {"t": "invalid", "g": "Altyazı", "m": "son"}
                    ]
                })),
            )
            .unwrap();

        let state = manager.snapshot().unwrap();
        let notes = state["notes"]["video-clean"]["l"].as_array().unwrap();

        assert_eq!(notes.len(), 4);
        assert_eq!(notes[0], json!({"t": 0, "g": "Kesim", "m": ""}));
        assert_eq!(notes[1], json!({"t": 0, "g": "Altyazı", "m": "son"}));
        assert_eq!(notes[2], json!({"t": 12.5, "g": "Ses", "m": "42"}));
        assert_eq!(notes[3], json!({"t": 86400, "g": "", "m": "ilk not devam"}));

        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn video_notes_take_first_two_hundred_and_truncate_messages() {
        let (dir, manager) = manager("video-note-limits", false);

        let mut entries = (0..205)
            .map(|index| {
                json!({
                    "t": 205 - index,
                    "g": "",
                    "m": if index == 0 { "x".repeat(450) } else { format!("note-{index}") }
                })
            })
            .collect::<Vec<_>>();

        entries.push(json!({"t": 0, "g": "", "m": "ignored"}));

        manager
            .save_video_notes(
                "video-limits",
                Some(&json!({
                    "n": "video.mp4",
                    "s": "root|video",
                    "at": 100,
                    "l": entries
                })),
            )
            .unwrap();

        let state = manager.snapshot().unwrap();
        let notes = state["notes"]["video-limits"]["l"].as_array().unwrap();

        assert_eq!(notes.len(), 200);
        assert_eq!(notes[0]["t"], 6);
        assert_eq!(notes[199]["t"], 205);
        assert_eq!(
            notes.iter().find(|note| note["t"] == 205).unwrap()["m"]
                .as_str()
                .unwrap()
                .len(),
            400
        );
        assert!(!notes.iter().any(|note| note["m"] == "ignored"));

        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn shadow_state_tracks_drop_alias_play_ctime_and_video_notes() {
        let (dir, manager) = manager("expanded-state", false);

        for index in 0..14 {
            manager
                .record_drop(
                    "drop0000",
                    &json!({
                        "n": format!("file-{index}"),
                        "size": 100,
                        "at": index,
                        "p": format!("/downloads/file-{index}")
                    }),
                )
                .unwrap();
        }

        manager
            .record_alias("app.example", "window.example")
            .unwrap();

        manager
            .record_game_tick(Some("game-1"), Some("2026-12-30"))
            .unwrap();
        let first_since = manager.snapshot().unwrap()["play"]["since"].clone();

        manager
            .record_game_tick(Some("game-1"), Some("2026-12-30"))
            .unwrap();
        manager.record_game_tick(None, None).unwrap();

        for day in 1..=31 {
            manager
                .record_app_time(&format!("2026-01-{day:02}"), "Editor")
                .unwrap();
        }

        for index in 0..151 {
            manager
                .save_video_notes(
                    &format!("video-{index:03}"),
                    Some(&json!({
                        "n": format!("video-{index}.mp4"),
                        "s": format!("root|{index}"),
                        "at": index,
                        "l": [{"t": 1, "g": "", "m": "note"}]
                    })),
                )
                .unwrap();
        }

        let state = manager.snapshot().unwrap();

        assert_eq!(state["drops"]["drop0000"].as_array().unwrap().len(), 12);
        assert_eq!(state["drops"]["drop0000"][0]["n"], "file-13");
        assert_eq!(state["alias"]["app.example"], "window.example");
        assert_eq!(state["play"]["id"], Value::Null);
        assert_eq!(state["play"]["since"], first_since);
        assert_eq!(state["play"]["days"]["game-1"]["2026-12-30"], 10);
        assert_eq!(state["ctime"].as_object().unwrap().len(), 30);
        assert!(state["ctime"].get("2026-01-01").is_none());
        assert_eq!(state["ctime"]["2026-01-31"]["Editor"], 1);
        assert_eq!(state["notes"].as_object().unwrap().len(), 150);
        assert!(state["notes"].get("video-000").is_none());
        assert!(!manager.writes_enabled());

        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn canary_writer_persists_state_after_node_compatible_delay() {
        let (dir, manager) = manager("canary", true);
        manager.notify("persist-me", None).unwrap();
        assert!(!dir.join("state.json").exists());
        thread::sleep(Duration::from_millis(1650));
        let disk: Value =
            serde_json::from_slice(&fs::read(dir.join("state.json")).unwrap()).unwrap();
        assert_eq!(disk["inbox"][0]["m"], "persist-me");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn node_snapshot_handoff_persists_state_and_config() {
        let (dir, manager) = manager("node-snapshot-handoff", false);

        let state = json!({
            "kv": {
                "note01": {
                    "text": "persisted"
                }
            },
            "inbox": []
        });

        let config = json!({
            "port": 8787,
            "pages": []
        });

        manager.replace_state_snapshot(&state, true).unwrap();
        manager.replace_config_snapshot(&config, true).unwrap();

        let disk_state: Value =
            serde_json::from_slice(&fs::read(dir.join("state.json")).unwrap()).unwrap();

        let disk_config: Value =
            serde_json::from_slice(&fs::read(dir.join("config.json")).unwrap()).unwrap();

        assert_eq!(disk_state, state);
        assert_eq!(disk_config, config);
        assert!(!manager.writes_enabled());

        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn primary_writer_persists_direct_mutations_and_config() {
        let dir = temp_dir("primary-writer");
        let store = Arc::new(Store::open(&dir).unwrap());
        let manager = StateManager::primary_writer(store);

        assert_eq!(manager.mode(), PersistenceMode::PrimaryWriter);
        assert!(manager.writes_enabled());

        manager.notify("rust-primary", Some("test")).unwrap();

        manager
            .replace_config_snapshot(
                &json!({
                    "port": 8789,
                    "pages": []
                }),
                false,
            )
            .unwrap();

        thread::sleep(Duration::from_millis(1700));

        let disk_state: Value =
            serde_json::from_slice(&fs::read(dir.join("state.json")).unwrap()).unwrap();

        let disk_config: Value =
            serde_json::from_slice(&fs::read(dir.join("config.json")).unwrap()).unwrap();

        assert_eq!(disk_state["inbox"][0]["m"], "rust-primary");
        assert_eq!(disk_state["inbox"][0]["title"], "test");
        assert_eq!(disk_config["port"], 8789);

        fs::remove_dir_all(dir).unwrap();
    }
}
