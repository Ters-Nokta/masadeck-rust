# AppState integration: read-only Rust State shadow

This patch connects the already-tested `StateManager` to the Rust `AppState` and exposes two loopback-only GET routes:

- `/api/rust/state/health`: component, shadow mode, startup-source marker, write-enabled flag, snapshot availability and top-level key count.
- `/api/rust/state/shadow`: returns the shadow snapshot inside an envelope.

Important consistency boundary: `StateManager::shadow(store.clone())` clones the Store state loaded when the Rust process starts. Since Node remains the production writer, this snapshot does **not** follow later Node mutations. It is explicitly labelled `source: startup-snapshot`; it must not be used as the panel's live `/api/state` response.

Both routes are behind the existing `local_only` middleware. No config, Node business routes, WebSocket operation dispatch, DPAPI, or live writes are changed.
