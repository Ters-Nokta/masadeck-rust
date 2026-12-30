# HTTP route compatibility contract

Source: `server/index.js` in the supplied MasaDeck snapshot. This file records the existing Node behavior that the Rust server must reproduce. The Rust front door now streams non-static HTTP routes to the Node service on loopback port 8787 until each route has a native, parity-tested Rust implementation. A proxied route is not counted as business logic migrated.

## Local editor listener

- Bind: `127.0.0.1:config.port` (default project setting is 8787).
- Host allowlist: `127.0.0.1:<port>` and `localhost:<port>`.
- Origin, when present, must be the corresponding `http://` loopback origin.
- Reject `Sec-Fetch-Site: same-site` and `cross-site`.

### GET

| Route | Existing behavior | Rust slice |
|---|---|---|
| `/api/state` | Current config/state view, secret-presence flags, device online state, bridge state | Pending |
| `/api/apps` | Enumerated installed apps with safe icon IDs | Pending |
| `/api/open` | Open windows | Pending |
| `/api/screens` | Monitor list | Pending |
| `/api/screen?i=` | Screenshot JPEG | Pending |
| `/api/uyandirma` | Wake-on-LAN diagnostic state | Pending |
| `/api/geo?q=` | Geocode query | Pending |
| `/spotify/login` | Spotify OAuth redirect | Pending |
| `/spotify/cb` | Spotify OAuth callback | Pending |
| `/` | `web/admin.html` | Static slice |
| `/panel` | `web/panel.html` | Static slice |
| `/web/*`, `/shared/*` | Public static assets; no traversal outside those roots | Static slice |
| `/art/*`, `/icon/*`, `/app/*`, `/photo/*`, `/frame/*`, `/cam/*`, `/video/*`, `/screen/*` | Widget media, frames, camera/video and screen streams | Pending |

### POST

| Route | Existing behavior | Rust slice |
|---|---|---|
| `/api/up` | Upload; Origin required | Pending |
| `/api/push/:id` | Push external value to a widget | Pending |
| `/api/notify` | Add notification and broadcast toast | Pending |
| `/api/config` | Validated configuration update and relayout/revision | Pending |
| `/api/integ` | Integration settings and secret updates | Pending |
| `/api/scene` | Apply desktop window scene | Pending |
| `/api/pair` | Open LAN door and create time-limited pairing code/QR | Pending |
| `/api/pair/stop` | Stop pairing | Pending |
| `/api/device/remove` | Remove paired device and close its session with 4001 | Pending |

Other methods return 405 in the existing local handler.

## Phone HTTPS listener

- Bind: `MASADECK_LAN_HOST` (default `0.0.0.0`) and `config.lanPort` (default 8788).
- TLS minimum: 1.2. Existing certificate and Android fingerprint pinning must be reused.
- Device cookie: `masa`, HttpOnly, Secure, SameSite=Strict; stored server-side only as SHA-256 hash.
- Phone upload and pairing require exact same HTTPS Origin/Host.

### POST

- `/api/pair`: time-limited code validation, single use, failed-attempt limit, random 32-byte cookie token.
- `/api/up`: requires paired device and exact HTTPS Origin.
- `/api/uyandi`: requires paired device and exact HTTPS Origin; wakes screens and prevents immediate sleep.

### GET

- `/api/me`: whether the cookie identifies a paired device.
- `/api/kanit?n=`: 32-hex nonce; PBKDF2 proof with 200,000 iterations is part of the existing contract.
- `/api/uyandir`: paired device receives hostname, `.local` name, IPs and physical MACs.
- `/web/*`, `/shared/*`, `/panel`, and media routes are available only through the existing phone gate; admin-named static files are blocked.

## Other transports

- WebSocket `/ws`: distinct authorization rules for local admin and paired device.
- UDP discovery: query `MASADECK?`; reply is JSON describing the service.
- Media and stream routes need streaming/backpressure equivalence; they must not be converted to whole-file buffering.
