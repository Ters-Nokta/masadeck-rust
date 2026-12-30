# MasaDeck Rust migration (experimental slice)

This crate is intentionally side-by-side with the current Node.js server. It does **not** replace `server/index.js` yet.

## What this slice does

- Serves the existing editor and panel static files from `web/` and shared assets from `shared/`.
- Binds only to `127.0.0.1` (default port `8789`) so it cannot accidentally expose a partial server to the LAN.
- Preserves the existing local Host/Origin/Fetch-Metadata checks and security headers for this static slice.
- Exposes `GET /api/health` to identify the Rust process as a partial migration build.
- Embeds a generated contract snapshot for all 166 widgets and the 17 configured integrations.
- Records WebSocket limits and message names as source-derived protocol constants.

## Build on Windows

From the project root (`masadeck-main`), run:

```powershell
.\rust-kontrol.cmd
```

Or directly:

```powershell
cargo check --workspace
cargo test --workspace
cargo run -p masadeck-rust
```

The workspace root `Cargo.toml` means `cargo check`, `cargo test` and `cargo build --release` also work directly from the project root. Then open `http://127.0.0.1:8789/api/health` to inspect the slice status. The static editor page can be opened at `http://127.0.0.1:8789/`, but its dynamic API requests are not migrated yet, so it is not a working replacement for the Node app.

`MASADECK_ROOT` can point to the project directory if the executable is launched elsewhere. `MASADECK_RUST_PORT` changes the local test port.

## Not migrated in this slice

The Node server remains the production server. Phone HTTPS/TLS and certificate pinning, pairing and PBKDF2 proof, device cookies, UDP discovery, all existing HTTP API routes, WebSocket framing/subscriptions/operations/audio, integrations, media/stream/upload routes, state/secrets migration, and the Windows C#/PowerShell bridge are not implemented here. Do not change `baslat.cmd` or delete Node files.

The crate has not been compiled in the assistant's environment because `cargo`/`rustc` are unavailable there and crates.io DNS access fails. The first compile/test gate must run on the Windows development machine.


## Compatibility gateway

The Rust listener is the browser-facing local gateway on port 8789. Public static files are streamed directly from disk. Requests that have not yet been natively migrated are streamed to the existing Node server on port 8787, and the local admin WebSocket is tunneled to that server. This preserves current behavior during migration; it does not mean the Node business logic has been ported. See `docs/rust/compatibility-gateway.md` and run `baslat-rust.cmd`.
