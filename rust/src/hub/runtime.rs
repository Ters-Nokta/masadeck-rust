use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicU64, Ordering},
        Mutex,
    },
    time::{SystemTime, UNIX_EPOCH},
};

use serde::Serialize;
use serde_json::Value;
use tokio::sync::RwLock;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientCleanup {
    pub widget_ids: Vec<String>,
    pub ptt: bool,
    pub ear: bool,
    pub face: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct HubDiagnostics {
    pub component: &'static str,
    pub mode: &'static str,
    pub layout_available: bool,
    pub layout_revision: u64,
    pub layout_updates: u64,
    pub active_clients: usize,
    pub subscribed_widgets: usize,
    pub ptt_clients: usize,
    pub audio_capture_clients: usize,
    pub face_clients: usize,
}

struct ClientSession {
    widget_ids: Vec<String>,
    ptt: bool,
    ear: bool,
    face: bool,
    outbound: Option<tokio::sync::mpsc::UnboundedSender<Value>>,
    last_seen_ms: u64,
}

pub struct HubRuntime {
    layout: RwLock<Option<Value>>,
    clients: Mutex<HashMap<u64, ClientSession>>,
    next_client_id: AtomicU64,
    layout_revision: AtomicU64,
    layout_updates: AtomicU64,
}

impl Default for HubRuntime {
    fn default() -> Self {
        Self::new()
    }
}

impl HubRuntime {
    pub fn new() -> Self {
        Self {
            layout: RwLock::new(None),
            clients: Mutex::new(HashMap::new()),
            next_client_id: AtomicU64::new(1),
            layout_revision: AtomicU64::new(0),
            layout_updates: AtomicU64::new(0),
        }
    }

    pub async fn update_layout(&self, layout: Value) {
        if let Some(revision) = layout.get("rev").and_then(Value::as_u64) {
            self.layout_revision.store(revision, Ordering::Relaxed);
        }

        *self.layout.write().await = Some(layout);
        self.layout_updates.fetch_add(1, Ordering::Relaxed);
    }

    pub async fn layout_snapshot(&self) -> Option<Value> {
        self.layout.read().await.clone()
    }

    pub fn next_layout_revision(&self) -> u64 {
        self.layout_revision
            .fetch_add(1, Ordering::Relaxed)
            .saturating_add(1)
    }

    pub async fn publish_layout(&self, layout: Value) -> usize {
        self.update_layout(layout.clone()).await;

        let clients = self
            .clients
            .lock()
            .unwrap_or_else(|error| error.into_inner());

        let mut delivered = 0;

        for client in clients.values() {
            if let Some(sender) = &client.outbound {
                if sender.send(layout.clone()).is_ok() {
                    delivered += 1;
                }
            }
        }

        delivered
    }

    pub fn connect(&self) -> u64 {
        let id = self.next_client_id.fetch_add(1, Ordering::Relaxed);

        let session = ClientSession {
            widget_ids: Vec::new(),
            ptt: false,
            ear: false,
            face: false,
            outbound: None,
            last_seen_ms: now_ms(),
        };

        self.clients
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .insert(id, session);

        id
    }

    pub fn touch(&self, client_id: u64) {
        let mut clients = self
            .clients
            .lock()
            .unwrap_or_else(|error| error.into_inner());

        if let Some(client) = clients.get_mut(&client_id) {
            client.last_seen_ms = now_ms();
        }
    }

    pub fn set_subscriptions(&self, client_id: u64, mut widget_ids: Vec<String>) -> bool {
        widget_ids.truncate(crate::protocol::MAX_WIDGET_SUBSCRIPTIONS);

        let mut clients = self
            .clients
            .lock()
            .unwrap_or_else(|error| error.into_inner());

        let Some(client) = clients.get_mut(&client_id) else {
            return false;
        };

        client.widget_ids = widget_ids;
        client.last_seen_ms = now_ms();

        true
    }

    pub fn attach_outbound(
        &self,
        client_id: u64,
        sender: tokio::sync::mpsc::UnboundedSender<Value>,
    ) -> bool {
        let mut clients = self
            .clients
            .lock()
            .unwrap_or_else(|error| error.into_inner());

        let Some(client) = clients.get_mut(&client_id) else {
            return false;
        };

        client.outbound = Some(sender);
        true
    }

    pub fn send_to_subscribers(&self, widget_id: &str, message: Value) -> usize {
        let clients = self
            .clients
            .lock()
            .unwrap_or_else(|error| error.into_inner());

        let mut delivered = 0;

        for client in clients.values() {
            if client.widget_ids.iter().any(|id| id == widget_id) {
                if let Some(sender) = &client.outbound {
                    if sender.send(message.clone()).is_ok() {
                        delivered += 1;
                    }
                }
            }
        }

        delivered
    }

    pub fn set_flags(
        &self,
        client_id: u64,
        ptt: Option<bool>,
        ear: Option<bool>,
        face: Option<bool>,
    ) -> bool {
        let mut clients = self
            .clients
            .lock()
            .unwrap_or_else(|error| error.into_inner());

        let Some(client) = clients.get_mut(&client_id) else {
            return false;
        };

        if let Some(value) = ptt {
            client.ptt = value;
        }

        if let Some(value) = ear {
            client.ear = value;
        }

        if let Some(value) = face {
            client.face = value;
        }

        client.last_seen_ms = now_ms();

        true
    }

    pub fn disconnect(&self, client_id: u64) -> Option<ClientCleanup> {
        let client = self
            .clients
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .remove(&client_id)?;

        Some(ClientCleanup {
            widget_ids: client.widget_ids,
            ptt: client.ptt,
            ear: client.ear,
            face: client.face,
        })
    }

    pub fn diagnostics(&self) -> HubDiagnostics {
        let clients = self
            .clients
            .lock()
            .unwrap_or_else(|error| error.into_inner());

        HubDiagnostics {
            component: "rust-hub-runtime",
            mode: "native-session-shadow",
            layout_available: self.layout_updates.load(Ordering::Relaxed) > 0,
            layout_revision: self.layout_revision.load(Ordering::Relaxed),
            layout_updates: self.layout_updates.load(Ordering::Relaxed),
            active_clients: clients.len(),
            subscribed_widgets: clients.values().map(|client| client.widget_ids.len()).sum(),
            ptt_clients: clients.values().filter(|client| client.ptt).count(),
            audio_capture_clients: clients.values().filter(|client| client.ear).count(),
            face_clients: clients.values().filter(|client| client.face).count(),
        }
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

#[cfg(test)]
mod tests {
    use super::HubRuntime;
    use serde_json::json;

    #[tokio::test]
    async fn layout_is_stored_and_returned_as_a_snapshot() {
        let hub = HubRuntime::new();

        let layout = json!({
            "t": "layout",
            "rev": 42,
            "pages": []
        });

        hub.update_layout(layout.clone()).await;

        assert_eq!(hub.layout_snapshot().await, Some(layout));

        let diagnostics = hub.diagnostics();
        assert!(diagnostics.layout_available);
        assert_eq!(diagnostics.layout_revision, 42);
        assert_eq!(diagnostics.layout_updates, 1);
    }

    #[tokio::test]
    async fn published_layout_reaches_every_connected_client() {
        let hub = HubRuntime::new();

        let first = hub.connect();
        let second = hub.connect();

        let (first_tx, mut first_rx) = tokio::sync::mpsc::unbounded_channel();
        let (second_tx, mut second_rx) = tokio::sync::mpsc::unbounded_channel();

        assert!(hub.attach_outbound(first, first_tx));
        assert!(hub.attach_outbound(second, second_tx));

        let revision = hub.next_layout_revision();
        let layout = json!({
            "t": "layout",
            "rev": revision,
            "pages": [{"id": "main", "widgets": []}]
        });

        assert_eq!(hub.publish_layout(layout.clone()).await, 2);
        assert_eq!(first_rx.try_recv().unwrap(), layout);
        assert_eq!(second_rx.try_recv().unwrap(), layout);
        assert_eq!(hub.layout_snapshot().await, Some(layout));
        assert_eq!(hub.diagnostics().layout_revision, revision);
    }
    #[test]
    fn client_subscriptions_are_limited_to_eighty() {
        let hub = HubRuntime::new();
        let client_id = hub.connect();

        let ids = (0..85).map(|index| format!("widget-{index}")).collect();

        assert!(hub.set_subscriptions(client_id, ids));

        assert_eq!(hub.diagnostics().subscribed_widgets, 80);
        assert_eq!(hub.diagnostics().active_clients, 1);
    }

    #[tokio::test]
    async fn outbound_messages_reach_only_subscribed_widget_clients() {
        let hub = HubRuntime::new();

        let first = hub.connect();
        let second = hub.connect();

        let (sender, mut receiver) = tokio::sync::mpsc::unbounded_channel();

        assert!(hub.attach_outbound(first, sender));

        hub.set_subscriptions(first, vec!["note01".to_owned()]);
        hub.set_subscriptions(second, vec!["clock01".to_owned()]);

        let event = json!({
            "t": "d",
            "k": "kv:note01",
            "d": {"text": "Rust"}
        });

        assert_eq!(hub.send_to_subscribers("note01", event.clone()), 1);
        assert_eq!(receiver.try_recv().unwrap(), event);
        assert!(receiver.try_recv().is_err());
    }

    #[test]
    fn client_flags_are_tracked_independently() {
        let hub = HubRuntime::new();

        let first = hub.connect();
        let second = hub.connect();

        hub.set_flags(first, Some(true), Some(true), Some(false));
        hub.set_flags(second, Some(false), Some(false), Some(true));

        let diagnostics = hub.diagnostics();

        assert_eq!(diagnostics.active_clients, 2);
        assert_eq!(diagnostics.ptt_clients, 1);
        assert_eq!(diagnostics.audio_capture_clients, 1);
        assert_eq!(diagnostics.face_clients, 1);
    }

    #[test]
    fn disconnect_returns_client_cleanup_state() {
        let hub = HubRuntime::new();
        let client_id = hub.connect();

        hub.set_subscriptions(client_id, vec!["note01".to_owned(), "clock00".to_owned()]);

        hub.set_flags(client_id, Some(true), Some(true), Some(false));

        let cleanup = hub.disconnect(client_id).unwrap();

        assert_eq!(cleanup.widget_ids.len(), 2);
        assert!(cleanup.ptt);
        assert!(cleanup.ear);
        assert!(!cleanup.face);

        assert_eq!(hub.diagnostics().active_clients, 0);
        assert_eq!(hub.diagnostics().subscribed_widgets, 0);
    }
}
