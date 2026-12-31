use std::{collections::HashSet, fs, io, path::Path};

use serde_json::{json, Map, Value};
use sha1::{Digest, Sha1};

use crate::hub::permissions::resolve_widget;

#[derive(Debug, Clone)]
pub struct NativeLayout {
    pub message: Value,
    pub app_refs: Vec<Value>,
}

pub fn asset_version(root: &Path) -> io::Result<String> {
    let mut hasher = Sha1::new();

    for directory in ["web", "web/w", "shared"] {
        for entry in fs::read_dir(root.join(directory))? {
            let entry = entry?;

            if entry.file_type()?.is_file() {
                hasher.update(fs::read(entry.path())?);
            }
        }
    }

    let digest = hasher.finalize();

    Ok(digest
        .iter()
        .take(5)
        .map(|byte| format!("{byte:02x}"))
        .collect())
}
fn js_truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(value) => *value,
        Value::Number(value) => value.as_f64().is_some_and(|number| number != 0.0),
        Value::String(value) => !value.is_empty(),
        Value::Array(_) | Value::Object(_) => true,
    }
}

fn is_windows_path(value: &str) -> bool {
    let bytes = value.as_bytes();

    (bytes.len() >= 3 && bytes[1] == b':' && (bytes[2] == b'\\' || bytes[2] == b'/'))
        || value.starts_with("\\\\")
}

fn app_key_hash(id: &str, x: &str) -> String {
    let (id, x) = if is_windows_path(id) {
        ("", id)
    } else {
        (id, x)
    };

    let source = if !id.is_empty() { id } else { x };

    if source.is_empty() {
        return String::new();
    }

    let digest = Sha1::digest(source.to_lowercase().as_bytes());

    digest[..6]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn public_options(
    options: Value,
    widget_type: &str,
    app_refs: &mut Vec<Value>,
    seen: &mut HashSet<String>,
) -> Value {
    let mut options = options.as_object().cloned().unwrap_or_default();

    let hidden: &[&str] = match widget_type {
        "command" => &["c"],
        "photos" => &["dir"],
        "camera" => &["u"],
        "html" => &["h"],
        "renders" => &["dir", "skip", "only"],
        "prompter" => &["text"],
        "drop" => &["dir"],
        "screen" => &["r"],
        _ => &[],
    };

    for key in hidden {
        if let Some(value) = options.get(*key) {
            options.insert(
                (*key).to_owned(),
                if js_truthy(value) {
                    json!(1)
                } else {
                    json!("")
                },
            );
        }
    }

    if let Some(keys) = options.get("keys").and_then(Value::as_array) {
        let mut public_keys = Vec::with_capacity(keys.len());

        for key in keys {
            let mut public_key = Map::new();

            for field in ["n", "i", "t", "c", "hold"] {
                if let Some(value) = key.get(field) {
                    public_key.insert(field.to_owned(), value.clone());
                }
            }

            match key.get("t").and_then(Value::as_str) {
                Some("page" | "duzen") => {
                    if let Some(value) = key.get("v") {
                        public_key.insert("v".to_owned(), value.clone());
                    }
                }
                Some("app") => {
                    let id = key.get("v").and_then(Value::as_str).unwrap_or("");
                    let x = key.get("x").and_then(Value::as_str).unwrap_or("");
                    let hash = app_key_hash(id, x);

                    public_key.insert("k".to_owned(), json!(hash));

                    if !hash.is_empty() && seen.insert(hash) {
                        let normalized = if is_windows_path(id) {
                            json!({"id": "", "x": id})
                        } else {
                            json!({"id": id, "x": x})
                        };

                        app_refs.push(normalized);
                    }
                }
                _ => {}
            }

            public_keys.push(Value::Object(public_key));
        }

        options.insert("keys".to_owned(), Value::Array(public_keys));
    }

    Value::Object(options)
}

pub fn build_layout(config: &Value, version: &str, revision: u64) -> NativeLayout {
    let mut app_refs = Vec::new();
    let mut seen = HashSet::new();
    let mut pages = Vec::new();

    if let Some(source_pages) = config.get("pages").and_then(Value::as_array) {
        for page in source_pages {
            let mut widgets = Vec::new();

            if let Some(source_widgets) = page.get("widgets").and_then(Value::as_array) {
                for source in source_widgets {
                    let Some(id) = source.get("id").and_then(Value::as_str) else {
                        continue;
                    };

                    let resolved = resolve_widget(config, id);

                    let widget_type = resolved
                        .as_ref()
                        .map(|widget| widget.widget_type.clone())
                        .or_else(|| {
                            source
                                .get("type")
                                .and_then(Value::as_str)
                                .map(str::to_owned)
                        })
                        .unwrap_or_default();

                    let options = resolved
                        .map(|widget| widget.options)
                        .unwrap_or_else(|| source.get("o").cloned().unwrap_or_else(|| json!({})));

                    let options = public_options(options, &widget_type, &mut app_refs, &mut seen);

                    let mut widget = Map::new();
                    widget.insert("id".to_owned(), json!(id));
                    widget.insert("type".to_owned(), json!(widget_type));

                    for field in ["x", "y", "w", "h"] {
                        if let Some(value) = source.get(field) {
                            widget.insert(field.to_owned(), value.clone());
                        }
                    }

                    widget.insert("o".to_owned(), options);
                    widgets.push(Value::Object(widget));
                }
            }

            let mut output = Map::new();

            for field in ["id", "name"] {
                if let Some(value) = page.get(field) {
                    output.insert(field.to_owned(), value.clone());
                }
            }

            output.insert("widgets".to_owned(), Value::Array(widgets));
            pages.push(Value::Object(output));
        }
    }

    let face = config
        .get("rules")
        .and_then(Value::as_array)
        .is_some_and(|rules| {
            rules.iter().any(|rule| {
                rule.get("on") != Some(&Value::Bool(false))
                    && matches!(
                        rule.get("when")
                            .and_then(|when| when.get("k"))
                            .and_then(Value::as_str),
                        Some("face" | "up")
                    )
            })
        });

    let mut message = json!({
        "t": "layout",
        "v": version,
        "rev": revision,
        "pages": pages,
        "face": face
    });

    for field in ["theme", "accent", "shift", "place"] {
        if let Some(value) = config.get(field) {
            message[field] = value.clone();
        }
    }

    NativeLayout { message, app_refs }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn app_key_hash_matches_node_normalization_rules() {
        assert_eq!(
            app_key_hash("Example.App", ""),
            app_key_hash("example.app", "")
        );

        assert_eq!(
            app_key_hash("C:\\Apps\\Editor.exe", ""),
            app_key_hash("", "C:\\Apps\\Editor.exe")
        );

        assert_ne!(
            app_key_hash("Example.App", ""),
            app_key_hash("Another.App", "")
        );
    }

    #[test]
    fn native_layout_preserves_page_widget_geometry_and_theme() {
        let config = json!({
            "pages": [{
                "id": "main",
                "name": "Ana",
                "widgets": [{
                    "id": "note01",
                    "type": "note",
                    "x": 2,
                    "y": 3,
                    "w": 4,
                    "h": 5,
                    "o": {}
                }]
            }],
            "theme": "dark",
            "accent": "blue",
            "shift": 1,
            "place": "right",
            "rules": [{
                "on": true,
                "when": {"k": "face"}
            }]
        });

        let result = build_layout(&config, "abcdef1234", 12345);

        assert_eq!(result.message["t"], "layout");
        assert_eq!(result.message["v"], "abcdef1234");
        assert_eq!(result.message["rev"], 12345);
        assert_eq!(result.message["pages"][0]["id"], "main");
        assert_eq!(result.message["pages"][0]["widgets"][0]["id"], "note01");
        assert_eq!(result.message["pages"][0]["widgets"][0]["type"], "note");
        assert_eq!(result.message["pages"][0]["widgets"][0]["x"], 2);
        assert_eq!(result.message["theme"], "dark");
        assert_eq!(result.message["accent"], "blue");
        assert_eq!(result.message["face"], true);
        assert!(result.app_refs.is_empty());
    }
}
