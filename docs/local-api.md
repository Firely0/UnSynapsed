# Local API v1

This optional, read-only API shares cached dashboard readings with a local
HTTP client. It is off by default and binds only to IPv4 loopback
(`127.0.0.1`). API requests never poll a device or write settings.

## Enable in Settings

1. In the main workspace, open **Settings > Integrations > Local API**. Choose
   a port, select **Enable Local API** and wait for **Running**.
2. Use **Copy API token** to configure the client. Send
   `Authorization: Bearer TOKEN` on every request. Keep the token out of
   URLs, logs and screenshots. Anyone with the token on this computer can
   read the dashboard data.
3. Check `GET /api/v1/status`. Wait for `snapshot_state` to be `ready`
   before requesting the inventory. Until then the device routes return 503.
   A failed scan also returns the API to `pending` and clears the cached
   inventory until a new scan succeeds.

If a different program owns the port, UnSynapsed retries every five seconds.
Game lighting has priority on its discovery port, 54235. Choose another API
port if you use both features. **Copy API token** is available only when
the selected listener is running.

**Regenerate API token** invalidates the old token. Disabling the API or
changing its port or token stops the previous listener and interrupts active
clients before saving the change. Reconnect with the new settings.

### Saved settings and recovery

The app saves API preferences in `desktop.json`. The token is plain text.
Keep that file, backups and clipboard contents private. Successfully saving
with the API disabled removes the token from the active preferences file.
Older backups may retain it.

**If reading or saving the API settings fails, the service stops for this
session. The last saved settings may enable it again on restart.**

- After a failed save, resolve any file conflict. Choose **Save with Local
  API disabled** to keep it off. If you intended to enable the service, use
  **Retry saving and enable Local API** when offered.
- If the app cannot read the preferences or generate a token, the retry
  buttons are unavailable. Resolve the reported problem, reopen UnSynapsed
  and check the Local API status.

## Environment configuration in PowerShell

If an explicit Local API preference has never been saved, you can configure
one session with environment variables. Saved settings take precedence,
including a saved disabled setting. The first explicit edit while enabled
generates a separate token for the preferences file. The environment token
stays out of that file. UnSynapsed excludes these variables when launching
programs or restarting after an update. Set them again for each new session,
or save your preferences in Settings.

Use `UNSYNAPSED_API=1` to opt in. The default port is `8765`. If you
provide a port, use a decimal integer from 1 to 65535. Use a random token
of 32–256 ASCII letters, digits, hyphens or underscores. A missing or
invalid token or invalid port leaves the API off. The desktop app can still run.

Exit any existing UnSynapsed instance, open a fresh PowerShell 7 session
in the executable directory and run the following commands.

```powershell
$env:UNSYNAPSED_API = '1'
$env:UNSYNAPSED_API_PORT = '8765'
$env:UNSYNAPSED_API_TOKEN = [guid]::NewGuid().ToString('N') + [guid]::NewGuid().ToString('N')
Start-Process -FilePath .\UnSynapsed.exe
```

Wait for the dashboard to open and confirm **Running** on port 8765 in
Local API settings. Then query the status in the same PowerShell session.

```powershell
$base = 'http://127.0.0.1:8765/api/v1'
$client = @{
    Headers = @{ Authorization = "Bearer $env:UNSYNAPSED_API_TOKEN" }
    MaximumRedirection = 0
    NoProxy = $true
}
$status = Invoke-RestMethod "$base/status" @client
$status
```

If `snapshot_state` is `pending`, repeat the status request. Once it
is `ready`, list the devices and read the first one if present.

```powershell
$inventory = Invoke-RestMethod "$base/devices" @client
$device = $inventory.devices | Select-Object -First 1
if ($device) {
    Invoke-RestMethod "$base/devices/$($device.pid)/$($device.instance)" @client
}
```

To end the session, exit UnSynapsed from the tray and close the temporary
PowerShell session. To keep the service off across launches, save the
disabled setting in the main workspace.

## Endpoints

| Authenticated GET | Response |
| --- | --- |
| `/api/v1/status` | API version, read-only flag, snapshot availability, state and device count |
| `/api/v1/devices` | Cached dashboard inventory |
| `/api/v1/devices/{pid}/{instance}` | A single matching dashboard entry |
| `/api/v1/capabilities` | Supported routes, device fields and snapshot features |
| `/api/v1/openapi.json` | [OpenAPI 3.1 contract](local-api.openapi.json) |

Discovery and the schema work before the first snapshot. Configure offline
clients with the actual loopback port. Keep the bearer token outside the schema.

A device entry includes `pid`, `instance`, `name`, `family`, `variant`,
`battery_percent`, `charging`, `polling_hz` and two-axis `dpi`. Unknown
readings are `null`. Values come from cached readbacks and can be stale.
The catalog variant can differ from the active transport.

`polling_hz` reports the last verified live rate in hertz. A saved profile
or an unapplied edit alone leaves the field `null`. For example, a keyboard
can store 500 Hz in the selected profile while Smart Polling verifies
1000 Hz on the live selector. The API reports 1000 in that case. A receiver
that only reports the profile setting leaves the field `null`.

Use a four-digit hexadecimal PID and the decimal dashboard instance from
the inventory. The main entry usually uses 0. Some devices, including
separate Raptor displays on Linux, start at 1 and have no entry for 0.
Rediscover the identifiers after reconnection. A malformed
identifier returns 400, an absent device 404 and an ambiguous match 409.

## Tracking changes

Successful status, inventory and single-device responses include these fields.

| Field | Meaning |
| --- | --- |
| `session_id` | A random 32-character hexadecimal identifier for this server run. It changes on a listener restart. |
| `snapshot_revision` | Starts at zero and increments when published inventory contents change. |
| `snapshot_age_ms` | Time since the most recent publication, or since the pending period began. |
| `snapshot_change_age_ms` | Time since the inventory last changed. It is `null` whenever the snapshot is pending, including after a failed scan. |

Compare `(session_id, snapshot_revision)` to decide when to fetch a new
inventory. A new publication of identical data resets only the publication
age. Individual readings may be older than either age. Status reports
`device_count` as `null` while pending and 0 for a ready but empty snapshot.

## Request limits

Use one HTTP/1.0 or HTTP/1.1 GET per connection with no body. Include a
single `Host` header for `127.0.0.1` or `localhost` and the selected port.
Browser `Origin` headers, transfer encoding, duplicate authorization or
content-length headers and malformed headers are rejected. The server
does not support CORS.

Up to four requests can run concurrently. Send the header block within
500 ms, with at most 250 ms between reads and a total of 8,192 bytes.
Missing or invalid credentials return 401. Authenticated requests with
other methods return 405 and unknown routes return 404. Malformed,
oversized or incomplete requests may be closed without a reply.
