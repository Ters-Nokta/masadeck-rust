use serde_json::Value;
use std::sync::OnceLock;

const CONTRACT_JSON: &str = include_str!("../../docs/rust/widget-contract.json");
static CONTRACT: OnceLock<Value> = OnceLock::new();

pub fn contract() -> &'static Value {
    CONTRACT.get_or_init(|| {
        serde_json::from_str(CONTRACT_JSON)
            .expect("generated widget contract JSON must remain valid")
    })
}

pub fn widget_count() -> usize {
    contract()
        .get("catalog")
        .and_then(Value::as_array)
        .map(Vec::len)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::contract;
    use std::collections::HashSet;

    #[test]
    fn source_widget_contract_has_all_166_widgets() {
        let catalog = contract()["catalog"].as_array().expect("catalog array");
        assert_eq!(catalog.len(), 166);

        let ids: HashSet<&str> = catalog
            .iter()
            .filter_map(|item| item["type"].as_str())
            .collect();
        assert_eq!(ids.len(), 166, "widget type IDs must be unique");
    }

    #[test]
    fn integration_contract_is_preserved() {
        let integrations = contract()["integrations"]
            .as_object()
            .expect("integrations object");
        for key in [
            "ics", "obs", "spotify", "github", "gitea", "ha", "mail", "slack", "trello", "steam",
            "mqtt", "klipper", "bambu", "octo", "nas", "jelly", "plex",
        ] {
            assert!(integrations.contains_key(key), "missing integration {key}");
        }
    }
}
