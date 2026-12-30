# Rust State Shadow Mutation API

This step introduces `POST /api/rust/state/op`, guarded by the existing `local_only` middleware. It only mutates the `StateManager::shadow()` in-memory snapshot.

Allow-listed operations:

- `notify`: `{ "op":"notify", "message":"...", "title":"..." }`
- `setPush`: `{ "op":"setPush", "key":"cpu", "value":42 }`
- `kv.set`: `{ "op":"kv.set", "widgetId":"clock00", "value":{"active":true}, "done":25, "day":"2026-12-30" }` (`done` and `day` optional; day required when done is set)
- `aprof.save`: `{ "op":"aprof.save", "name":"profile", "snapshot":{...} }`
- `aprof.del`: `{ "op":"aprof.del", "index":0 }`
- `prompter.clip`: `{ "op":"prompter.clip", "widgetId":"prompter00", "text":"...", "base":"..." }`
- `inbox.clear`: `{ "op":"inbox.clear" }`

The endpoint returns `persisted:false` and `writes_enabled:false`; `GET /api/rust/state/shadow` can be used to inspect the changed in-memory snapshot. Restarting Rust discards these shadow-only mutations. No Node files, WebSocket operation dispatch, production API, DPAPI or secrets path is changed. Node must remain the production writer during this stage.
