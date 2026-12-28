# IPC between the UI and the daemon

The UI (`nb-ui`) and the daemon (`nexora-bridge-daemon`) are separate processes. The daemon works without the UI; the UI only shows its state and changes its settings. This file is the contract between the two. ARCHITECTURE.md, "IPC, UI and config", gives the overview.

`ipc_version` is **1**. A change that breaks a UI built against this file raises it.

## Transport

| OS | Endpoint |
|---|---|
| Windows | named pipe `\\.\pipe\nexora-bridge` |
| macOS | Unix socket `~/Library/Application Support/NexoraBridge/nb.sock` |

- Only the user who runs the daemon can connect: the pipe gets a security descriptor that gives access to its owner (the user who started the daemon) and SYSTEM only, and the socket file lives in the user's own `Application Support` folder, which other users cannot enter.
- Framing: one JSON object per line, UTF-8, ending in `\n`. No line is longer than 1 MiB. A longer line or one that is not JSON closes the connection.
- Messages follow JSON-RPC 2.0: a request has `jsonrpc`, `id`, `method` and optionally `params`; the answer has the same `id` and either `result` or `error`. Notifications from the daemon have `method` and `params` and no `id`.
- Several UIs may be connected at once; each gets its own notifications.
- The daemon serves IPC on a thread of its own. Nothing on the input path waits for it.

```json
{"jsonrpc":"2.0","id":1,"method":"status.get"}
{"jsonrpc":"2.0","id":1,"result":{"ipc_version":1, "...": "..."}}
```

## Errors

`error` is `{"code": <int>, "message": "<English, for logs>", "data": <optional>}`. The UI shows its own text for each code.

| code | name | meaning |
|---|---|---|
| -32700 | parse_error | The line is not JSON (the connection closes after this answer) |
| -32600 | invalid_request | Not a JSON-RPC request |
| -32601 | method_not_found | Unknown method |
| -32602 | invalid_params | Missing or wrong parameters; `message` names the first wrong one |
| 1 | busy | Another pairing or diagnostics run is going on |
| 2 | not_paired | The method needs a paired computer and there is none |
| 3 | peer_unreachable | The other computer did not answer |
| 4 | timed_out | Nobody answered in time (pairing: 120 s) |
| 5 | refused | The other side said no, or the codes did not match |
| 6 | invalid_config | The new settings are wrong; `message` starts with the field name and says why. Nothing was written |
| 7 | io | A file could not be read or written; `message` has the OS error |
| 8 | unsupported | Not on this OS or not in this build |

## Common types

- `device`: `{"id": "<32 hex>", "name": "<host name>", "os": "windows" | "macos"}`
- `state` of one direction: `"paired"` (the peer is known but not there), `"connected"`, `"active"` (input crosses right now) or `"reconnecting"`.
- Directions: `outgoing` is this computer controlling the other one; `incoming` is the other one controlling this one. Without `--link` only one of them exists; the other is `null`.
- Times are milliseconds (`*_ms`) or microseconds (`*_us`), integers.

## Methods

### status.get

No params. Result:

```json
{
  "ipc_version": 1,
  "version": "0.6.0",
  "device": {"id": "924859db558bf4c11d2d1b32e244dcd2", "name": "FAHIM", "os": "windows"},
  "mode": "link",
  "peer": {
    "id": "b6aef90cc75c68ebe94bc25d326b7906",
    "name": "Fahims-MacBook",
    "os": "macos",
    "addr": "192.168.0.8",
    "found": true
  },
  "other_kvm": [],
  "outgoing": {"state": "active", "since_ms": 1532, "rtt_us": 2400},
  "incoming": {"state": "connected", "since_ms": 60211, "rtt_us": null},
  "controlled": false,
  "clipboard": {"enabled": true, "limit_mb": 50},
  "input": {"capture": true, "last_event_ms": 12, "permission": "granted"}
}
```

- `mode`: `"link"`, `"peer"` (control the other computer only), `"listen"` (be controlled only) or `"idle"` (not paired yet; the daemon still serves IPC so the UI can pair). `--link` without a paired computer starts `idle`; once a pairing is saved, from the UI or with `--pair`, it goes on as `link` on the same connections: the next `status` shows the new mode.
- `peer`: `null` when not paired. `found`: seen on the LAN through mDNS right now. `addr`: the address in use or last known, or `null`.
- `other_kvm`: other mouse and keyboard sharing programs running on this computer, such as `["Barrier"]`; empty when there is none or the computer cannot tell.
- `since_ms`: time in the current state. `rtt_us`: last round trip, only where this side pings (`outgoing`), else `null`.
- `controlled`: the other computer controls this one right now.
- `input.permission`: `"granted"`, `"missing"` (macOS without Accessibility or Input Monitoring) or `"n/a"`. On macOS a daemon started without Accessibility waits for it with the UI served (mode `link`, no sessions yet) and reports `"missing"` until it is granted, then starts by itself.

### status.subscribe

No params. Result: `{"subscribed": true}`, then on the same connection:

- `{"method": "status", "params": <same object as status.get>}` once at once, then whenever a field other than `since_ms`, `rtt_us` or `last_event_ms` changes.
- `{"method": "rtt", "params": {"t_ms": <ms since the daemon started>, "rtt_us": 2400}}` for each heartbeat answer of the outgoing direction, at most one every 500 ms. The UI keeps the last 60 s for the heartbeat strip and computes p50/p99 itself.
- `{"method": "activity", "params": {"dir": "outgoing" | "incoming", "events_per_s": 140}}` once a second while a direction is `active`, for the speed of the particles. Only counts; never which keys. Outgoing counts every captured event, incoming every input message from the peer.
- `{"method": "clipboard", "params": {"dir": "sent" | "received", "kind": "text" | "image", "bytes": 1277, "t_ms": <unix ms>}}` each time a clipboard content crosses, as the log's "clipboard sent" and "clipboard received". Never the content.

`status.unsubscribe` stops them all. Closing the connection does too.

### peers.list

No params. Result: `{"peers": [{"id", "name", "os", "addr", "found"}]}`: the paired computers from `peers.toml`.

### peers.discover

No params. Result: `{"devices": [{"id", "name", "os", "addrs": ["192.168.0.8"], "paired": false}]}`: everything announcing `_nexora-bridge._udp.local` right now, this computer left out.

### peers.pair

Params: `{"addr": "192.168.0.8"}` or `{"id": "<32 hex>"}` (looked up through mDNS). Starts pairing with that computer, which must be pairing too: either its UI called `peers.pair` with this computer, or it runs `--pair`. Pairing uses UDP port `port` + 1 (47201) on both computers, so it works while the daemons run. Result at once: `{"started": true}`. Errors: `busy`, `invalid_params`, `peer_unreachable` (that `id` is not on the LAN), `unsupported` (a daemon on loopback cannot pair).

Then, as notifications on this connection:

- `{"method": "pairing", "params": {"stage": "code", "code": "749894", "peer": <device>, "expires_ms": 120000}}`: show the code split 3+3 and ask the user. The answer window is 120 s, as with `--pair`. `<device>` is `{"id", "name", "os", "addrs"}`; the `id` comes from the pairing itself, `name` and `os` are `null` unless mDNS saw that same device.
- `{"method": "pairing", "params": {"stage": "done", "peer": <device>, "restart_needed": false}}`: both sides said yes; `peers.toml` has the new computer. An `idle` daemon starts using it at once; a running one (`restart_needed: true`) at its next start.
- `{"method": "pairing", "params": {"stage": "failed", "error": <error object>}}`: `peer_unreachable`, `timed_out` or `refused`.

### peers.confirm

Params: `{"accept": true}` or `{"accept": false}`. Answers the code of the running pairing. Result: `{"ok": true}`. Errors: `invalid_request` without a pairing that waits for an answer.

### peers.cancel

No params. Ends a running pairing; the other side gets `refused`. Result: `{"ok": true}`.

### peers.remove

Params: `{"id": "<32 hex>"}`. Forgets that computer: removes it from `peers.toml`. A running daemon keeps its connections until its next start (hot reload comes in v1.0). Result: `{"removed": true, "restart_needed": true}`; `removed` is `false` if it was not paired. Errors: `invalid_params`, `io`.

### layout.get

No params. Result:

```json
{
  "peer_side": "left",
  "shift": 0,
  "local": [{"x": 0, "y": 0, "w": 2560, "h": 1440, "scale": 1.0, "primary": true}],
  "peer": [{"x": 0, "y": 0, "w": 1512, "h": 982, "scale": 2.0, "primary": true}]
}
```

- `peer_side`: where the other computer is, seen from this one: `"left"`, `"right"`, `"top"` (above) or `"bottom"` (below).
- `shift`: how far the other computer is shifted along that edge, down or to the right, in thousandths of the edge, from -900 to 900. The two edges count as equally long, so at 0 they line up whole and at 500 the lower (or right) half of this edge touches the first half of the other. The cursor crosses only where they touch.
- `local`: this computer's displays in the OS's own units: points on macOS (`scale` 2.0 means two pixels per point), physical pixels on Windows (`scale` is the DPI setting, for information). `peer`: the other computer's, in its units. Always `[]`: no message between the computers carries them, because positions along an edge are fractions of it and neither side needs the other's displays.

### layout.set

Params: `{"peer_side": "left" | "right" | "top" | "bottom", "shift": 0}`; without `shift` it is 0. Writes `layout.toml` and takes effect at once. The other computer takes over the mirrored layout by itself, now or when it connects, so set it on one of them; `layout.get` shows a change from the other side. Result: `{"ok": true, "restart_needed": false}`. Errors: `invalid_params`, `io`.

### config.get

No params. Result: the settings of `config.toml`, defaults filled in:

```json
{
  "port": 47200,
  "return_hotkeys": ["Ctrl+Alt+Home", "Ctrl+Alt+Esc"],
  "clipboard_mb": 50,
  "remap": {"LeftCtrl": "LeftCmd", "LeftCmd": "LeftCtrl", "RightCtrl": "RightCmd", "RightCmd": "RightCtrl"}
}
```

Names and rules as in CONFIG.md.

### config.set

Params: the same object; fields that are left out keep their value. Checks everything first, then writes `config.toml`. Result: `{"ok": true, "restart_needed": ["port"]}`: the fields that only take effect after a restart, which is only `port`. The rest counts at once, a new `remap` as soon as no key is held. Errors: `invalid_config`, `io`.

### diag.run

No params. Runs the health checks one after the other. Result at once: `{"started": true}`, then one notification per check:

```json
{"method": "diag", "params": {"check": "peer_found", "status": "running"}}
{"method": "diag", "params": {"check": "peer_found", "status": "ok", "detail": "Fahims-MacBook at 192.168.0.8"}}
{"method": "diag", "params": {"check": "firewall", "status": "fail", "detail": "...", "fix": "open_firewall_settings"}}
{"method": "diag", "params": {"done": true}}
```

Checks, in this order: `peer_found`, `connection` (collects round trips for 5 s; detail has p50/p95/p99, `warn` above 10 ms), `packet_loss` (`skipped` in v0.6: not measured yet), `input_capture` (time since the last event; `warn` after 60 s quiet), `other_kvm` (`warn` while Barrier, Synergy, Input Leap or Deskflow shares the mouse on this computer), `permissions` (macOS), `firewall` (Windows: `fail` when this computer reaches the other but not the other way round; names a network that Windows calls public as the cause). A run takes about 6 s. `status` is `running`, `ok`, `warn`, `fail` or `skipped`. `fix`, when present, names an action the UI offers as one click: `open_accessibility_settings`, `open_input_monitoring_settings`, `open_firewall_settings`, `open_network_settings`, `restart_daemon`. Errors: `busy`.

### diag.export

Params: `{"path": "<folder>"}`. Writes `nexora-bridge-diag-<date>-<time>.zip` (UTC) there: the logs and crash reports, `config.toml`, `layout.toml`, `peers.json` with the device IDs and addresses from `peers.toml` (no keys) and `diag.json` with the version and the last `diag.run`. Result: `{"file": "<full path>"}`. Errors: `invalid_params`, `io`.

### control.switch

Params: `{"to": "peer"}` or `{"to": "local"}`. Moves the cursor as if it had crossed the edge, or as a return hotkey does; nothing happens if it is there already. To the peer it does nothing while a button is held. Result: `{"ok": true}`. Errors: `invalid_params`, `not_paired` (this daemon does not control another computer), `peer_unreachable` (the session is not connected).

### control.lock

Params: `{"locked": true}` or `{"locked": false}`. While locked, the cursor does not cross the edge; the return hotkeys and `control.switch` still work. Not saved: a restart unlocks. Result: `{"ok": true}`. Errors: `invalid_params`.

### daemon.stop

No params. Ends the daemon as Ctrl+C does: control comes back and every held key is released. Result: `{"ok": true}`, then the connection closes. The window starts a daemon itself: `nexora-bridge-daemon --link` from its own folder.

### clipboard.get

No params. Result: `{"enabled": true, "limit_mb": 50, "recent": [<clipboard notification params>, …]}`: the last 20 contents that crossed, newest first, kept in memory only. `enabled` is false when `clipboard_mb` is 0 or the sync is paused; `status.clipboard.enabled` is the same.

### clipboard.set

Params: `{"enabled": false}` or `{"enabled": true}`. Pauses or resumes the sync at once, without changing `config.toml`. While paused nothing is sent or taken over; after resuming, the newest copy goes at the next move of control. A restart resumes. Result: `{"ok": true}`. Errors: `invalid_params`, `invalid_config` (resuming while `clipboard_mb` is 0).

## Testing

`nb-core/tests/ipc.rs` drives the daemon side with a test client. `nb-ui` has a fake server for its dev mode, built from this file and left out of release builds.
