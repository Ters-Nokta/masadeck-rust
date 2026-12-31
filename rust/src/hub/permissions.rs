use serde_json::{Map, Value};

#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedWidget {
    pub id: String,
    pub widget_type: String,
    pub options: Value,
}

#[derive(Debug, Clone, PartialEq)]
pub enum PermissionError {
    WidgetNotInLayout,
    UnknownWidgetType,
    WidgetOperationNotAllowed,
    OperationNotRegistered,
}

fn catalog_entry(widget_type: &str) -> Option<&'static Value> {
    crate::catalog::contract()["catalog"]
        .as_array()?
        .iter()
        .find(|entry| entry["type"].as_str() == Some(widget_type))
}

fn widget_defaults(widget_type: &str) -> Option<Value> {
    let entry = catalog_entry(widget_type)?;
    let mut options = Map::new();

    if let Some(opts) = entry["opts"].as_array() {
        for option in opts {
            let Some(key) = option["k"].as_str() else {
                continue;
            };

            if let Some(default) = option.get("d") {
                options.insert(key.to_owned(), default.clone());
            }
        }
    }

    Some(Value::Object(options))
}

fn merge_options(defaults: Value, configured: Option<&Value>) -> Value {
    let mut result = defaults.as_object().cloned().unwrap_or_default();

    if let Some(configured) = configured.and_then(Value::as_object) {
        for (key, value) in configured {
            result.insert(key.clone(), value.clone());
        }
    }

    Value::Object(result)
}

/// Resolve a widget only when it exists in the current desktop layout.
///
/// Supports regular widgets and stack children using IDs such as "stack/0".
pub fn resolve_widget(config: &Value, widget_id: &str) -> Option<ResolvedWidget> {
    let mut parts = widget_id.split('/');
    let base_id = parts.next()?;
    let child_index = parts.next();

    let pages = config["pages"].as_array()?;

    let widget = pages
        .iter()
        .filter_map(|page| page["widgets"].as_array())
        .flat_map(|widgets| widgets.iter())
        .find(|widget| widget["id"].as_str() == Some(base_id))?;

    let parent_type = widget["type"].as_str()?;

    if let Some(child_index) = child_index {
        if parent_type != "stack" {
            return None;
        }

        let stack_defaults = widget_defaults("stack")?;

        let kids = widget["o"]["kids"]
            .as_array()
            .or_else(|| stack_defaults["kids"].as_array())?;

        let index = child_index.parse::<usize>().ok()?;
        let child_type = kids.get(index)?.as_str()?;

        let defaults = widget_defaults(child_type)?;

        return Some(ResolvedWidget {
            id: widget_id.to_owned(),
            widget_type: child_type.to_owned(),
            options: defaults,
        });
    }

    let defaults = widget_defaults(parent_type)?;

    Some(ResolvedWidget {
        id: base_id.to_owned(),
        widget_type: parent_type.to_owned(),
        options: merge_options(defaults, widget.get("o")),
    })
}

/// Mirrors the Node hub's two-stage authorization:
///
/// 1. The widget's catalog must allow the operation group.
/// 2. The exact operation must exist in the supplied operation registry.
///
/// This function does not execute the operation.
pub fn authorize_operation(
    config: &Value,
    widget_id: &str,
    operation: &str,
    registered_operations: &[&str],
) -> Result<ResolvedWidget, PermissionError> {
    let widget = resolve_widget(config, widget_id).ok_or(PermissionError::WidgetNotInLayout)?;

    let entry = catalog_entry(&widget.widget_type).ok_or(PermissionError::UnknownWidgetType)?;

    let group = operation.split('.').next().unwrap_or(operation);

    let allowed = entry["ops"]
        .as_array()
        .map(|ops| ops.iter().any(|item| item.as_str() == Some(group)))
        .unwrap_or(false);

    if !allowed {
        return Err(PermissionError::WidgetOperationNotAllowed);
    }

    if !registered_operations.contains(&operation) {
        return Err(PermissionError::OperationNotRegistered);
    }

    Ok(widget)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn test_config() -> Value {
        json!({
            "pages": [{
                "id": "main",
                "widgets": [
                    {
                        "id": "note01",
                        "type": "note",
                        "o": {"custom": true}
                    },
                    {
                        "id": "pad01",
                        "type": "numpad",
                        "o": {}
                    },
                    {
                        "id": "stack01",
                        "type": "stack",
                        "o": {"kids": ["note", "clock"]}
                    }
                ]
            }]
        })
    }

    #[test]
    fn only_widgets_in_the_current_layout_can_be_resolved() {
        let config = test_config();

        assert!(resolve_widget(&config, "note01").is_some());
        assert!(resolve_widget(&config, "pad01").is_some());
        assert!(resolve_widget(&config, "unknown").is_none());
        assert!(resolve_widget(&config, "unknown/0").is_none());
    }

    #[test]
    fn widget_options_merge_catalog_defaults_with_user_settings() {
        let config = test_config();

        let widget = resolve_widget(&config, "note01").unwrap();

        assert_eq!(widget.widget_type, "note");
        assert_eq!(widget.options["custom"], true);
    }

    #[test]
    fn stack_children_resolve_using_the_catalog() {
        let config = test_config();

        let note = resolve_widget(&config, "stack01/0").unwrap();
        let clock = resolve_widget(&config, "stack01/1").unwrap();

        assert_eq!(note.widget_type, "note");
        assert_eq!(clock.widget_type, "clock");

        assert!(resolve_widget(&config, "stack01/2").is_none());
        assert!(resolve_widget(&config, "note01/0").is_none());
    }

    #[test]
    fn operation_requires_catalog_permission_and_exact_registration() {
        let config = test_config();
        let registered = ["kv.set", "input.key"];

        assert!(authorize_operation(&config, "note01", "kv.set", &registered).is_ok());

        assert_eq!(
            authorize_operation(&config, "note01", "input.key", &registered),
            Err(PermissionError::WidgetOperationNotAllowed)
        );

        assert_eq!(
            authorize_operation(&config, "note01", "kv.delete", &registered),
            Err(PermissionError::OperationNotRegistered)
        );

        assert_eq!(
            authorize_operation(&config, "unknown", "kv.set", &registered),
            Err(PermissionError::WidgetNotInLayout)
        );

        assert!(authorize_operation(&config, "pad01", "input.key", &registered).is_ok());
    }
}

// Uses the canonical native operation registry instead of an external list.
pub fn authorize_registered_operation(
    config: &Value,
    widget_id: &str,
    operation: &str,
) -> Result<ResolvedWidget, PermissionError> {
    authorize_operation(config, widget_id, operation, super::operation_registry::ALL)
}
