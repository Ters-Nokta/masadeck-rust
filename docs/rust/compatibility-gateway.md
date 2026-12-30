# Rust compatibility gateway (migration step 2)

## Purpose

The Rust process now acts as the browser-facing loopback gateway on `127.0.0.1:8789`.
It serves `/`, `/panel`, `/web/*` and `/shared/*` directly from disk using a streaming file body.
All other HTTP requests are streamed to the existing Node service on `127.0.0.1:8787`.
The local admin WebSocket `/ws` is tunneled to the existing Node hub, with the browser Origin rewritten to the fixed loopback backend Origin.

This is a deliberate compatibility bridge, not a claim that the Node business logic has already been ported. It lets the browser use a Rust front door without losing APIs, widget operations, media streams, uploads, or the existing Node hub behavior while native Rust handlers are implemented and parity-tested one group at a time.

## Security boundaries

- Rust listener binds to `127.0.0.1` only.
- Host must be `127.0.0.1:<rust-port>` or `localhost:<rust-port>`.
- Present Origin must be an HTTP loopback origin on the Rust port.
- Cross-site and same-site Fetch Metadata requests are rejected as before.
- The proxy target is a fixed loopback URL (`MASADECK_LEGACY_PORT`, default `8787`); client-supplied Host/Origin cannot select a remote proxy target.
- Hop-by-hop headers are removed.
- HTTP request and response bodies are streamed; media uploads/downloads are not read fully into RAM by the Rust gateway.
- Admin WebSocket requires Origin and has a 256 KiB message ceiling at the Rust boundary. The legacy hub continues enforcing its 200 messages/second, 80 subscriptions, operation permissions, outbound pressure thresholds and normal client lifecycle.
- Phone TLS, pairing, certificate pinning and phone WebSocket are not changed; they remain on the existing Node HTTPS listener (default port 8788).

## Run

Use `baslat-rust.cmd`. It starts the Node compatibility service on port 8787 only when the port is not already listening, then runs the Rust release gateway on port 8789.
Open `http://127.0.0.1:8789`.

Environment overrides:

- `MASADECK_RUST_PORT` (default `8789`)
- `MASADECK_LEGACY_PORT` (default `8787`)

## Migration status

Moved to Rust in this step:

- Browser-facing local listener and Host/Origin/Fetch-Metadata gate.
- Public static file routing and streaming from disk.
- Streaming HTTP compatibility gateway for all non-static legacy routes.
- Admin WebSocket compatibility tunnel.

Still running in Node:

- HTTP business handlers (`/api/state`, config, pairing, apps, scenes, integrations, Spotify OAuth, etc.).
- Widget subscription providers and operation permissions in `server/hub.js`.
- Windows bridge, UDP discovery, media processing and upload business logic.
- Phone HTTPS/TLS listener, pairing and device proof.

No RAM reduction is claimed yet: during this compatibility phase both processes run. The streaming Rust gateway avoids whole-request/whole-response buffering, but memory and CPU improvements must be measured after native handlers replace Node modules on the same Windows machine.
