# Config / State / Secrets mutation inventory

Source reviewed: `server/store.js`, `server/index.js`, `server/hub.js`, `server/local.js`, `server/drop.js`, `server/video.js`, `server/duzen.js`, and `server/integ.js`.

## config.json

- `server/index.js` `POST /api/config`: validates allowed keys through the `SET` table, then calls `saveConfig`; may trigger LAN, ping, location/weather and layout side effects.
- `server/index.js` `POST /api/integ`: stores non-secret integration settings in `config.integ`; secret values are sent separately to `setSecret`.
- `server/index.js` `POST /api/pair`: sets `config.lan = true` and saves.
- `server/index.js` `POST /api/device/remove`: removes a paired device and saves.
- Phone HTTPS pairing: appends `{id,name,hash,at}` to `config.devices`, saves, and broadcasts paired state.
- `server/duzen.js`: scene save/update/delete mutates `config.scenes` then saves.

## state.json

- `kv`: `server/hub.js` `kv.set` operation; includes pomodoro focus accounting.
- `push`: `server/hub.js` `setPush`, history limited to 60 and key count limited to 200.
- `inbox`: `server/hub.js` notify and inbox.clear; bounded to 50.
- `focus`: `server/hub.js` pomodoro completions.
- `ctime`: `server/local.js` foreground app usage, retention up to 30 days.
- `play`: `server/local.js` current Steam game/session and daily totals.
- `aprof`: `server/hub.js` audio profile save/delete, bounded to 8.
- `alias`: `server/duzen.js` learned app/window aliases.
- `notes`: `server/video.js` video notes, bounded to 150 records.
- `scripts`: `server/hub.js` prompter clipboard snapshots.
- `drops`: `server/drop.js` received-file metadata and local path, bounded to 12 per widget.

## secrets.json / DPAPI

`secret`, `setSecret`, and `hasSecret` are separate from config/state. `setSecret` invokes Windows bridge `protect`, persists ciphertext to `secrets.json`, and removes the obsolete backup. Spotify refresh token and OBS/integration secrets must not be routed through generic config/state JSON writes.

## Save semantics

- `saveConfig`: reset timer, write latest config after 250 ms.
- `saveState`: start one 1500 ms timer; subsequent calls do not postpone it.
- `flush`: write pending state first, then config regardless.
- Node remains the only live writer until all mutation sites, revisions/conflicts, close semantics, and DPAPI are migrated and regression-tested.
