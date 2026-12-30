# Store write contract (Rust migration)

This module preserves the current Node.js data contract:

- `config.json` and `state.json` are independent documents.
- Load order: primary, `.bak`, defaults.
- Merge: shallow top-level defaults overlay (`{ ...defaults, ...parsed }`).
- Persist: JSON with one-space indentation and a trailing newline.
- Before replacing an existing primary, update `<name>.bak` from the previous primary bytes.
- Temp files are created in the same directory, written completely, and `sync_all` is called before replacement.
- Windows uses `MoveFileExW` with `MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH`; non-Windows uses same-filesystem `rename`.
- Writes are serialized per `Store` instance.
- `secrets.json` is outside this module. DPAPI protect/unprotect remains the Node bridge.

The current runtime still reports `writes_enabled=false`. The methods are a tested persistence primitive only; live mutation handlers and Node writer handoff are later migration gates.
