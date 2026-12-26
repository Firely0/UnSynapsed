# Local API (v1)

The experimental API is disabled by default. It is read-only, binds IPv4
loopback only, and uses a bearer token. It has no cloud service,
telemetry, CORS support, extra hardware polling or write endpoints.

Use a local HTTP client with a single `Host` header matching `127.0.0.1` or
`localhost` and the configured port. Browser requests with an `Origin` header
are rejected.

## Enable in Settings

Open Settings in the main workspace and use Local API. Enable the API, choose
its loopback port, and copy the generated token to your client. Regenerating
the token invalidates the previous token. Changes are saved in the existing
local desktop preferences and applied by the main application session without
restarting the app. The token is stored as plain text in those local preferences;
protect the file and clipboard and never share them. Disabling the API removes
the token from the active preferences file. Old backups may still contain it. A port conflict leaves the
API stopped. The app retries every five seconds, or you can choose another port.
Changing the port or token closes active connections. Reconnect clients with the new settings.

## Environment configuration (PowerShell)

Environment variables are used only until an explicit Local API preference has
been saved. Saved preferences, including an explicit disabled setting, take
precedence. The first edit to API settings creates a new token if the API is
enabled. An environment token is never copied to the preferences file.
Failure to read or save these settings suspends access for the session.

Exit any existing UnSynapsed instance first. Run from the executable directory:

```powershell
$env:UNSYNAPSED_API = '1'
$env:UNSYNAPSED_API_PORT = '8765'
$env:UNSYNAPSED_API_TOKEN = [guid]::NewGuid().ToString('N') + [guid]::NewGuid().ToString('N')
Start-Process .\UnSynapsed.exe
$headers = @{ Authorization = "Bearer $env:UNSYNAPSED_API_TOKEN" }
Invoke-RestMethod http://127.0.0.1:8765/api/v1/status -Headers $headers
Invoke-RestMethod http://127.0.0.1:8765/api/v1/devices -Headers $headers
```

The token must contain 32–256 ASCII letters, digits, hyphens or underscores.
Keep it private. A missing/invalid token or unavailable port prevents the API
from starting, but does not prevent the desktop app from starting. To disable, use Settings, or exit the app and remove `Env:UNSYNAPSED_API` if no explicit preference has been saved.

## Endpoints

- `GET /api/v1/status`: API version, read-only flag, snapshot availability and age.
- `GET /api/v1/devices`: cached dashboard inventory and snapshot age in milliseconds.
  Each row contains hexadecimal catalog `pid`, dashboard `instance` (0 for primary,
  numbered for duplicates), `name`, `family`, catalog `variant`, `battery_percent`
  and `charging`. Instance numbers are display identifiers, not durable hardware IDs.
  The variant is a catalog label, not a guaranteed live transport classification.
  Optional cached `polling_hz` and `dpi` (two axes) are null when unavailable.
  These are readbacks, not requested profile settings; they may be stale.
  Unknown battery or charging state is JSON null. Snapshot age measures publication,
  not the age of individual hardware readings. Dashboard grouping and cache limits apply.

- `GET /api/v1/capabilities`: authenticated endpoint and device-field discovery; available before the first snapshot. Field availability still depends on the device and cache.
- `GET /api/v1/devices/{pid}/{instance}`: one cached device, using the four-digit hexadecimal PID (case insensitive) and decimal dashboard instance from the inventory. Returns `device`, `snapshot_age_ms`, and `source`. Invalid identifiers return 400, missing devices 404, ambiguous identifiers 409, and unavailable snapshots 503. Rediscover identifiers after reconnecting.

Example (PowerShell):

```powershell
Invoke-RestMethod http://127.0.0.1:8765/api/v1/capabilities -Headers $headers
$inventory = Invoke-RestMethod http://127.0.0.1:8765/api/v1/devices -Headers $headers
$device = $inventory.devices | Select-Object -First 1
if ($device) {
    Invoke-RestMethod "http://127.0.0.1:8765/api/v1/devices/$($device.pid)/$($device.instance)" -Headers $headers
}
```

All endpoints require Authorization: Bearer TOKEN. Before the first snapshot,
/devices returns 503. Other methods return 405; unknown paths return 404. Clients
should tolerate additional fields and unknown values. Do not treat cached readings
as proof of current hardware state. Browser-origin requests are rejected.

Future extensions: per-device verified profile state, Gaming Mode, Snap Tap,
per-field freshness and event subscriptions. None are implemented yet.

## Machine-readable API contract

`GET /api/v1/openapi.json` returns the OpenAPI 3.1 contract, including bearer authentication, routes, parameters and nullable device fields. It is authenticated and available before the first snapshot. The same contract is available in `docs/local-api.openapi.json` for offline tooling. Configure the client base URL to the actual loopback port; never embed the token in the schema or share it with remote services.

```powershell
Invoke-RestMethod http://127.0.0.1:8765/api/v1/openapi.json -Headers $headers
```

The schema describes HTTP access, not an MCP server or automatic remote AI connectivity.

## Request limits

Use one GET request per connection, with no request body. Duplicate authorization or content-length headers, malformed header names, transfer encoding and browser Origin headers are rejected. The server accepts up to four concurrent requests. A header can take up to 8192 bytes and must arrive within 500 ms, with at most 250 ms between chunks. Reconnect for each request.

## Efficient snapshot tracking

Successful status, inventory and single-device responses include `snapshot_revision`.
It starts at zero and increments when the published JSON inventory changes, not
when identical data is republished. It is session-local and resets on restart.
Status also includes `snapshot_state` (`pending` or `ready`) and `device_count`
(null before publication, zero for an empty published inventory). Clients can
poll status and refresh inventory when the revision changes. Re-fetch after
reconnecting or restarting; this is not an event stream or hardware freshness guarantee.

### Session identity

Successful status, inventory and single-device responses also contain `session_id`,
a random 128-bit identifier encoded as 32 lowercase hexadecimal characters. It
changes whenever the API server starts and is not a hardware identifier or secret.
Compare the pair `(session_id, snapshot_revision)` to detect changes, including
restarts with identical revision numbers. Discovery advertises `session_id: true`.
Identical publications refresh snapshot age without replacing the shared JSON
allocation. No additional device reads are performed.

### Publication age versus change age

`snapshot_change_age_ms` reports elapsed milliseconds since the published inventory content last changed, or null before the first publication. Identical publications reset `snapshot_age_ms` but do not reset `snapshot_change_age_ms`. Both ages are session-local and neither proves hardware freshness. Discovery advertises `snapshot_change_age_ms: true`.

### Server shutdown

Disabling the API or changing its port or token stops the previous listener and interrupts any active client connection before starting a replacement. Clients should reconnect and authenticate again. No device operations are involved.
