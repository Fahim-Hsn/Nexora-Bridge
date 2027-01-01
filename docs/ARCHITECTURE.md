# Nexora Bridge – Keyboard & Mouse Sharing Software Architecture

Dec 20, 2026 · @Fahim Hossain

## Goals and performance targets

Nexora Bridge lets one keyboard and one mouse control two machines, Windows and macOS, over a LAN. The core is written in Rust and the UI in Tauri. It has three main goals: no lag, low resource use, and showing the cause itself when something goes wrong.

**v1.0 scope**

- Control in both directions: Windows ⇄ macOS (Linux later, on the same protocol)
- Keyboard, mouse, scroll, media keys
- Text and image clipboard sync, files later
- PIN pairing, end-to-end encryption
- Auto discovery over mDNS, auto-reconnect
- Diagnostics panel and structured logs

**Non-goals (not in v1)**

- Connections across the internet or NAT (LAN only)
- Screen sharing or remote desktop
- Controlling the Windows login or UAC screen (needs a service, planned for v2)

**Target numbers**

| Metric | Target |
| --- | --- |
| End-to-end input latency (LAN, wired) | < 5 ms (p99 < 10 ms) |
| Daemon RAM (idle) | < 15 MB |
| Daemon CPU (idle) | < 0.5% |
| Daemon CPU (fast mouse movement) | < 3% |
| Disconnect detection | ≤ 2 s |
| Reconnect (after the network returns) | ≤ 3 s |
| Installer size | < 15 MB |

## High-level architecture

Both machines run exactly the same software; neither is permanently the server or the client. The machine whose keyboard is in use captures, and the machine being controlled injects. This makes control in both directions simple.

```text
┌──────────── Windows PC ────────────┐        ┌───────────── MacBook ──────────────┐
│  Nexora Bridge UI (Tauri)          │        │  Nexora Bridge UI (Tauri)          │
│            ▲ IPC                   │        │            ▲ IPC                   │
│  ┌──── nexora-bridge-daemon ────┐  │        │  ┌──── nexora-bridge-daemon ────┐  │
│  │ Input capture ──► Router     │  │        │  │ Router ◄── Input capture     │  │
│  │ (hook, Raw Input)   │  ▲     │  │        │  │  ▲   │   (CGEventTap)        │  │
│  │ Inject ◄────────────┘  │     │  │  QUIC  │  │  │   └────────► Inject       │  │
│  │ (SendInput)         Net ◄────┼──┼────────┼──┼──► Net        (CGEventPost)  │  │
│  │                      ▲       │  │TLS 1.3 │  │   ▲                          │  │
│  │                 Clipboard    │  │        │  │ Clipboard                    │  │
│  └──────────────────────────────┘  │        │  └──────────────────────────────┘  │
└────────────────────────────────────┘        └────────────────────────────────────┘
```

*Diagram: the same daemon on both machines, joined by one encrypted QUIC connection (Nexora Bridge architecture · two machines, each with daemon + UI)*

Example: when a key is pressed on the Windows keyboard, Input capture hands it to the Router, the Router sees that control is on the Mac, Net sends it over QUIC, and the Mac's Router hands it to Inject. Diagnostics and logging collect information from every module (see the Reliability section below).

**Key decisions**

- **Separate daemon and UI:** the daemon always runs (target < 15 MB RAM); the UI opens only when needed.
- **Symmetric peers:** the same code on both sides, only the platform layer differs.
- **Short hot path:** capture → router → net → router → inject, with no locks, disk I/O or allocation.
- **Separate path for large data:** the clipboard uses its own stream, so copying a large image never stalls the mouse.

## Rust workspace and crate structure

One Cargo workspace holds 7 crates. OS-dependent code lives only in the `platform-*` crates; everything else is OS-independent. This lets the core logic be tested on Linux CI too.

```text
nexora-bridge/
├── Cargo.toml              # workspace
├── crates/
│   ├── nb-protocol/      # message types, encode/decode, HID keymap (no_std-friendly)
│   ├── nb-platform/      # traits: InputCapture, InputInjector, Clipboard, ScreenInfo, Permissions
│   ├── nb-platform-win/  # windows crate: LL hooks, Raw Input, SendInput, clipboard
│   ├── nb-platform-mac/  # core-graphics/objc2: CGEventTap, CGEventPost, NSPasteboard
│   ├── nb-net/           # QUIC (quinn), pairing, mDNS, heartbeat
│   ├── nb-core/          # daemon: router, edge logic, state machine, config, IPC server
│   └── nb-ui/            # Tauri v2 app (Rust backend + small web frontend)
├── tools/
│   ├── latency-bench/      # measures the round trip between two machines
│   └── fake-sender/        # fake client for testing
└── packaging/              # MSI/NSIS, .dmg, signing scripts
```

| Crate | Used by | Main dependencies |
| --- | --- | --- |
| nb-protocol | everyone | `serde`, `postcard` |
| nb-platform | core, platform-win, platform-mac | none (traits only) |
| nb-platform-win | core (cfg windows) | `windows` |
| nb-platform-mac | core (cfg macos) | `core-graphics`, `core-foundation`, `objc2` |
| nb-net | core | `tokio`, `quinn`, `rustls`, `mdns-sd` |
| nb-core | daemon binary | `tokio`, `crossbeam-channel`, `tracing`, `toml` |
| nb-ui | UI binary | `tauri`, `interprocess` |

There are two binaries: `nexora-bridge-daemon` (always running) and `nexora-bridge` (the UI, opened when needed). Keeping the `nb-protocol` crate `no_std` means the same protocol code can later run in ESP32-S3 or RP2040 hardware dongle firmware.

## Core daemon: modules, thread model, state machine

The daemon has one rule: **the input thread never waits.** So input capture and injection run on their own OS threads, and everything else, including the network, runs on the tokio runtime. They communicate over lock-free channels.

**Thread model**

| Thread | Job | Why it is separate |
| --- | --- | --- |
| `capture` (OS thread) | Hook + message loop on Windows, CGEventTap run loop on Mac | The OS removes the hook if its callback blocks for more than a few ms |
| `inject` (OS thread) | SendInput / CGEventPost calls | Injection must not wait for the network or the UI |
| `router` (tokio task) | Decides where events go, edge logic, mouse coalescing | The brain of the whole system |
| `net` (tokio tasks) | QUIC connection, heartbeat, discovery | Async I/O |
| `clipboard` (tokio task) | Watches and sends clipboard changes | Large data must not hold up input |
| `ipc` (tokio task) | Talks to the UI | The daemon runs even without the UI |

Channels: `capture → router` and `router → inject` are bounded `crossbeam_channel`s (capacity 1024). When a channel is full, old mouse moves are dropped, but key and button events are never dropped.

**Modules (inside nb-core)**

- `router`: decides whether an event stays local or goes to the remote
- `layout`: screen geometry, edge hit-test, coordinate mapping
- `keystate`: tracks which keys and buttons are currently held (prevents stuck keys)
- `session`: state of each peer (state machine below)
- `config`: loads TOML, hot-reloads when a file changes
- `diag`: health checks, metrics, log ring buffer
- `ipc`: local socket server for the UI

**Peer session state machine**

| Current state | Event | Next state |
| --- | --- | --- |
| `Discovered` | Pairing started, PIN matched | `Paired` |
| `Paired` | QUIC handshake succeeded | `Connected` |
| `Connected` | Cursor reached the edge, or hotkey | `Active` (this peer gets control) |
| `Active` | Cursor came back, or panic hotkey | `Connected` |
| `Connected` / `Active` | No heartbeat for 2 seconds | `Reconnecting` (send key-up for everything in keystate, return control to local) |
| `Reconnecting` | Connection is back | `Connected` |
| `Reconnecting` | Still gone after 60 seconds | `Paired` (keeps retrying with backoff) |
| any | User unpaired the device | deleted |

Every state change is logged with its reason (for example `Active → Reconnecting: heartbeat timeout 2.1s, last rtt 3ms`). This is where the answer to "why did it stop?" comes from.

## Platform layer: traits, Windows and macOS implementations

The core knows only the traits below. Each OS implements them in its own crate, and `cfg(target_os)` compiles the right one.

```rust
pub trait InputCapture: Send {
    /// Starts the capture thread; sends events to tx
    fn start(&mut self, tx: Sender<RawEvent>) -> Result<()>;
    /// When true, events do not reach the local OS (remote mode)
    fn set_grab(&self, grab: bool);
    fn stop(&mut self);
}

pub trait InputInjector: Send {
    fn key(&mut self, hid: u16, down: bool) -> Result<()>;
    fn mouse_move_rel(&mut self, dx: i32, dy: i32) -> Result<()>;
    fn mouse_move_abs(&mut self, x: i32, y: i32) -> Result<()>;
    fn button(&mut self, btn: Button, down: bool) -> Result<()>;
    fn scroll(&mut self, dx: f32, dy: f32) -> Result<()>;
}

pub trait Clipboard: Send {
    fn read(&self) -> Result<Option<ClipData>>;
    fn write(&self, data: ClipData) -> Result<()>;
    fn change_count(&self) -> u64; // cheap check for polling
}

pub trait ScreenInfo { fn displays(&self) -> Vec<Display>; fn cursor_pos(&self) -> (i32, i32); }
pub trait Permissions { fn check(&self) -> Vec<PermStatus>; fn open_settings(&self, p: Perm); }
```

**Which API on which OS**

| Job | Windows | macOS |
| --- | --- | --- |
| Keyboard capture | `SetWindowsHookExW(WH_KEYBOARD_LL)` | `CGEventTapCreate` (keyDown, keyUp, flagsChanged) |
| Mouse capture | `WH_MOUSE_LL` + Raw Input (`WM_INPUT`) for relative deltas | `CGEventTap`, `kCGMouseEventDeltaX/Y` fields |
| Blocking local events (grab) | return `1` from the hook | return `NULL` from the tap callback |
| Holding the cursor in remote mode | The hook swallows every movement; the cursor is never moved during a grab (DECISIONS 2026-12-26); a tiny window under it hides it | `CGAssociateMouseAndMouseCursorPosition(false)` + hide the cursor |
| Keyboard inject | `SendInput` + `KEYEVENTF_SCANCODE` | `CGEventCreateKeyboardEvent` + `CGEventPost(kCGHIDEventTap)` |
| Mouse inject | `SendInput` (`MOUSEEVENTF_MOVE` / `ABSOLUTE`) | `CGEventCreateMouseEvent`, `CGWarpMouseCursorPosition` |
| Scroll | `MOUSEEVENTF_WHEEL` / `HWHEEL` (120 = one notch) | `CGEventCreateScrollWheelEvent2` (pixel unit) |
| Clipboard | `OpenClipboard`, `CF_UNICODETEXT`, `CF_DIB`, `GetClipboardSequenceNumber` | `NSPasteboard`, `changeCount` |
| Display info | `EnumDisplayMonitors`, per-monitor DPI | `CGGetActiveDisplayList`, `CGDisplayBounds` |
| Permission | none needed (except UAC) | Accessibility (`AXIsProcessTrusted`), Input Monitoring (`IOHIDCheckAccess`) |
| Sleep/wake | `WM_POWERBROADCAST` | `NSWorkspaceDidWakeNotification` |

**Easy mistakes**

- **Mac double-click:** every mouse-down event needs `kCGMouseEventClickState` set by us (1, 2, 3). Keep our own timer and count the clicks.
- **Mac drag:** a move sent while a button is held must have the type `kCGEventLeftMouseDragged`, or dragging does not work.
- **Mac modifiers:** while Shift or Cmd is held, following events need their flags set with `CGEventSetFlags`.
- **Windows' own injected events:** the hook must not capture events that carry the `LLKHF_INJECTED` or `LLMHF_INJECTED` flag, or a loop forms.
- **Windows DPI:** the process must be `PerMonitorV2` DPI-aware, or coordinates are wrong on monitors with different scaling.
- **Mac event tap being disabled:** when the OS sends `kCGEventTapDisabledByTimeout`, immediately re-enable it with `CGEventTapEnable(tap, true)` and log it. This is behind many of Barrier's "it suddenly stopped" problems.

## Wire protocol: message types, encoding, key mapping

Every message is encoded with `postcard`, so a mouse move is only 5–9 bytes. The protocol version is compared in the first handshake, so that old and new versions can work together.

```rust
#[derive(Serialize, Deserialize)]
pub enum Msg {
    // ---- Control stream (reliable, ordered) ----
    Hello { proto: u16, device_id: [u8; 16], name: String, os: Os, displays: Vec<Display> },
    Enter { x: i32, y: i32, mods: u16, seq: u32 },   // control came to this peer
    Leave { seq: u32 },                               // control left
    Key { hid: u16, down: bool, mods: u16 },
    Button { btn: u8, down: bool },
    ReleaseAll,                                       // release every key/button
    ClipOffer { id: u64, kinds: Vec<ClipKind>, size: u32 },
    ClipRequest { id: u64, kind: ClipKind },
    ScreensChanged { displays: Vec<Display> },
    Ping { t: u64 }, Pong { t: u64 },
    Layout { side: Side, shift: i16, rev: u32 },     // where the sender has this peer
    Here,                                             // the cursor is on the sender's screen
    Join { seq: u32 },                                // control, and the cursor stays where it is
    Bye { reason: ByeReason },

    // ---- Datagram (QUIC unreliable datagram, order not required) ----
    Motion { seq: u16, dx: i16, dy: i16 },            // relative
    MotionAbs { seq: u16, x: u16, y: u16 },           // 0..65535 normalized
    Scroll { seq: u16, dx: i16, dy: i16 },            // 1/120 notch unit
}
```

**Which message takes which path**

| Kind | Path | Reason |
| --- | --- | --- |
| Motion, MotionAbs, Scroll | QUIC datagram | If one is lost the next one arrives; resending old packets is pointless. `seq` is used to drop late packets |
| Key, Button, Enter, Leave | Control stream | A lost key-up leaves the key stuck, so these must arrive |
| Clipboard data | A separate uni-stream per transfer | Large data must not hold up the input stream |

**Mouse coalescing:** every 2–4 ms the Router adds up the accumulated dx and dy and sends one `Motion`. With a 1000 Hz mouse this cuts the packet count by 2 to 4 times with no visible difference. Accumulated motion must be flushed before a Button or Key event is sent, or the click lands in the wrong place.

**Key mapping**

1. The capture side converts the OS code to a **USB HID usage code** (Windows scan code → HID, Mac `kVK_*` → HID).
2. Only HID codes travel over the network.
3. The inject side converts HID back to its own OS code.
4. The remap table comes from config and is applied just before inject. Defaults:

| Windows to Mac | Mac to Windows |
| --- | --- |
| Ctrl → Cmd | Cmd → Ctrl |
| Win → Ctrl | Ctrl → Win |
| Alt → Option | Option → Alt |

Using scan codes avoids trouble with keyboard layouts (for example when Bijoy or Avro is active): the physical key is sent, and the target machine turns it into a character with its own layout.

## Network, discovery, pairing and security

All traffic goes over one QUIC connection (`quinn`, UDP port 47200), encrypted with TLS 1.3. No CA or certificate company is needed: after the first PIN pairing, both sides remember each other's public key.

**Device identity**

- On first start each device creates an Ed25519 key pair and a self-signed certificate.
- The private key is kept in the OS's secure storage: DPAPI on Windows, Keychain on Mac.
- Device ID = the first 16 bytes of the public key's SHA-256. It stays the same when the IP changes.

**Discovery (mDNS)**

- Each daemon announces the `_nexora-bridge._udp.local` service; the TXT record holds the device ID, name, OS and protocol version.
- Paired peers are found by device ID, not by IP, so a new DHCP address is not a problem.
- If the network blocks mDNS (some university and office Wi-Fi does), the fallback is the address the peer last connected from, then an IP given with `--link`, then the last known IP.

**Pairing flow**

1. The user picks the Mac from the list in the Windows UI.
2. Both sides open a temporary QUIC connection; no cert is trusted yet.
3. Each side derives a 6-digit code from both public keys and the TLS session's exporter value, and shows it on its screen.
4. The user sees the same code on both screens and presses "Confirm". If the codes differ, someone is in between (man-in-the-middle).
5. Each side saves the other's public key (`peers.toml`). From then on only a cert with that key is accepted (custom `rustls` verifier).

This is the same method as Bluetooth pairing. Barrier-style fingerprint mismatch errors do not occur, because a saved key never changes.

**QUIC settings (for low latency)**

| Setting | Value | Why |
| --- | --- | --- |
| Datagram | on | For sending Motion |
| Keep-alive | 500 ms | Keeps the connection alive through NAT or a router |
| Idle timeout | 2 s | Detects a disconnect quickly |
| Congestion control | BBR or a small initial window | Plays almost no role on a LAN |
| 0-RTT resume | on | Fast reconnect after wake |

Thanks to QUIC connection migration, moving from Wi-Fi to Ethernet often does not break the connection. On Windows the installer adds the firewall rule the first time (Private network profile only).

## Screen layout and edge switching

All monitors are arranged on one large **virtual desktop**, where each display is a rectangle. When the cursor crosses the edge of one machine's display, the router checks which machine's display is next to it and sends control there.

```toml
# layout.toml: written automatically when you arrange screens in the UI
[[display]]
device = "fahim-pc"     # Windows
id = 0
rect = { x = 0, y = 0, w = 1920, h = 1080 }

[[display]]
device = "fahim-mac"    # MacBook, on the left
id = 1
rect = { x = -1440, y = 90, w = 1440, h = 900 }   # logical points
```

**As built** `layout.toml` holds one place for the other computer, not a rectangle per display:

```toml
peer_side = "left"   # left, right, top or bottom
shift = 0            # along that edge, down or right, in thousandths of it (-900 to 900)
rev = 0              # goes up with every change by the user
```

A computer with several displays counts as one block, and its edge is the outline of all displays on that side: at each position along the edge the outermost display there has it. The cursor never enters in a gap between displays. Displays plugged in, removed or rearranged count within a second, or when the cursor is back if it is on the other computer. Each computer has its own file; the daemons send each other their layout with every ping, and the one with the higher `rev` counts on both, mirrored.

**Switching rules**

1. In local mode the router only watches the cursor position and blocks no events.
2. A switch happens only when the cursor is at an edge, keeps moving that way, and another machine's display is on that side.
3. Two options prevent accidental switches: a 150 ms pause at the edge (dwell), or pushing the cursor against the edge twice (double-tap). Both are off by default.
4. If a key or button is held at that moment (for example during a drag), there is no switch unless the user enables it in settings.
5. On a switch the local side calls `set_grab(true)` and sends `Enter { x, y }` to the remote side. y is scaled proportionally, so the cursor lands in a natural place even when screen heights differ.
6. In remote mode the router tracks a virtual cursor; when it crosses the opposite edge of the remote display, the router sends `Leave` and takes control back.

**One cursor (as built)** Linked computers show one cursor, and every mouse, trackpad and keyboard works where it is. The computer without the cursor is in remote mode the whole time: its input is grabbed and its cursor hidden.

- When the cursor comes home, that side sends `Here`; the other one grabs its input and answers with `Join`, which is an `Enter` that does not move the cursor.
- When the mouse of the computer with the cursor pushes over the edge, it sends `Enter` at once; the other side sees that it is being controlled and ends its own grab.
- When neither controls the other (just connected, after sleep), the first mouse that moves sends `Here`.
- A return hotkey brings the cursor to the computer where it is pressed. A computer whose cursor is locked does not join.
- While a computer shows its lock screen (`PowerEvent::ScreenLocked`, reported by macOS), it keeps its own input, so that the user can log in there. On Windows the lock screen has input of its own.

**Hotkeys (configurable)**

| Hotkey | Job |
| --- | --- |
| `Ctrl+Alt+Home` | Panic: return control to the local machine from any state, release all keys |
| `Ctrl+Alt+←/→` | Switch directly to the neighboring machine |
| `Scroll Lock` | Lock: keep the cursor on the current machine (for gaming) |

Hotkeys are always checked on the capture side, before anything goes to the network. So the panic hotkey works even if the remote machine hangs.

**Mac Retina:** macOS coordinates are in logical points, Windows coordinates are in physical pixels (when DPI-aware). Always keep logical units in the layout, and convert with the machine's own scale factor just before inject.

## Clipboard sync

The clipboard is sent **lazily**: copying sends only a small announcement (`ClipOffer`), and the real data is sent only when pasting on the other machine or when control moves there. So copying a 100 MB image costs no needless network traffic.

1. Every 250 ms the `clipboard` task reads only the change counter (Windows `GetClipboardSequenceNumber`, Mac `changeCount`). This is very cheap.
2. When the counter changes, it checks which formats are present (text, PNG, file list) and their size, and sends the peer a `ClipOffer`.
3. When control moves to the other machine, that machine sends a `ClipRequest`, the data arrives on a separate QUIC stream, and it is written to the local clipboard.
4. Remember the counter of our own last write, so we do not offer our own clipboard content again (prevents an echo loop).

| Format | Version | Wire format |
| --- | --- | --- |
| Plain text | v0.5 | UTF-8 (converting Windows CRLF ↔ Mac LF) |
| Rich text / HTML | v0.6 | HTML string |
| Image | v0.6 | PNG (converting Windows DIB ↔ Mac TIFF/PNG) |
| File | v1.x | Name + size, streamed on paste, saved to the destination folder |

Limit: 50 MB in total by default, configurable. Copies from password managers (`ExcludeClipboardContentFromMonitorProcessing` on Windows, `org.nspasteboard.ConcealedType` on Mac) are not synced.

## Reliability and diagnostics

This is what sets Nexora Bridge apart: every known problem has an automatic fix, and when the fix does not work the UI shows the cause.

| Problem | How it is detected | Automatic response |
| --- | --- | --- |
| Connection lost | No Pong for 2 s | Release all keys, control back to local, `Reconnecting`, backoff 0.5 → 1 → 2 → 5 s |
| IP changed | No answer at the old IP | Look up the new IP over mDNS by device ID |
| Mac woke from sleep | Wake notification | Reconnect immediately, re-enable the event tap |
| Mac event tap disabled | `kCGEventTapDisabledByTimeout` | Re-enable it, log a warning |
| Windows hook removed | No hook events for 5 s while Raw Input has some | Install the hook again |
| macOS permission lost | `AXIsProcessTrusted` check every 10 s | Red warning in the UI + "Open Settings" button |
| Key stuck | A key in `keystate` held for over 30 s with no repeat | Warning; always `ReleaseAll` on disconnect |
| Windows secure desktop (UAC, lock) | `OpenInputDesktop` fails | Control back to local, show the cause in the UI |
| Slow network | rtt p95 > 20 ms | Yellow mark in the UI, advice to turn off Wi-Fi power saving |

**Health check (Diagnostics page in the UI)**

- [ ] Peer found (mDNS)
- [ ] Connection up, rtt p50 / p95 / p99
- [ ] Packet loss %
- [ ] Input capture running (time since the last event)
- [ ] macOS: Accessibility and Input Monitoring permissions
- [ ] Windows: firewall rule exists
- [ ] Protocol versions match on both sides
- [ ] Clock difference (for matching up logs)

**Logging**

- Structured logs with the `tracing` crate; files rotate daily (at most 7 days, 20 MB).
- A ring buffer keeps the last 5000 events in memory and is dumped on a crash or problem.
- Keystrokes are never logged: "key events" are only counted, never which key. This is essential for privacy.
- An "Export diagnostics" button in the UI puts both machines' logs and config in one zip, which makes bug reports easy.

**On a crash:** the daemon runs under the OS's service manager (see Packaging below), so it restarts by itself. Rust's panic hook first tries to release all keys, then writes the log.

## IPC, UI and config

The UI and the daemon are separate processes that talk over a local socket: a named pipe on Windows (`\\.\pipe\nexora-bridge`) and a Unix socket on Mac (`~/Library/Application Support/NexoraBridge/nb.sock`). Messages are JSON-RPC, because speed does not matter here and it is easy to debug.

**IPC API**

| Method | Job |
| --- | --- |
| `status.get` / `status.subscribe` | Peer, state, rtt, active screen (live push) |
| `peers.discover` / `peers.pair` / `peers.confirm` / `peers.remove` | Pairing flow |
| `layout.get` / `layout.set` | Arranging screens |
| `config.get` / `config.set` | Settings, hotkeys, remap |
| `diag.run` / `diag.export` | Health check, diagnostics zip |
| `control.switch` / `control.lock` | Manual switch or lock |

**UI (Tauri v2)**

- **Tray icon**, always present: its color shows the state (green connected, yellow reconnecting, grey alone); clicking opens a small menu.
- **Settings window**, opened when needed; closing it ends the process and frees the RAM.
- Pages: Devices (pairing), Layout (arrange monitors by dragging), Keys (remap, hotkeys), Diagnostics, About.
- Keep the frontend light: Svelte or Solid, no heavy UI library.

**Config files**

| File | Contents |
| --- | --- |
| `config.toml` | Port, hotkeys, remap, clipboard limit, switching rules |
| `layout.toml` | Screen arrangement |
| `peers.toml` | Paired devices' IDs, names, public keys, last known IPs |

Location: `%APPDATA%\NexoraBridge\` on Windows, `~/Library/Application Support/NexoraBridge/` on Mac. The daemon watches the files and hot-reloads them, so no restart is needed even after a manual edit.

## Packaging, permissions, testing

**Packaging and autostart**

|  | Windows | macOS |
| --- | --- | --- |
| Installer | MSI (WiX) or NSIS, via the Tauri bundler | `.dmg` containing `NexoraBridge.app` |
| Daemon autostart | v1: Task Scheduler task at user login (highest privileges); v2: Windows service, so it also works on UAC and the lock screen | `LaunchAgent` (`~/Library/LaunchAgents/com.nexora.bridge.daemon.plist`), `KeepAlive = true` |
| Code signing | Authenticode cert (without it SmartScreen shows a warning) | Apple Developer ID + notarization (without it Gatekeeper blocks the app) |
| Auto update | Tauri updater, signed releases from GitHub Releases | same |

**macOS permission pitfalls**

- Keep the daemon and the UI inside the same `.app` bundle (`NexoraBridge.app/Contents/MacOS/nexora-bridge-daemon`), so that the Accessibility and Input Monitoring permissions appear under one name.
- Permissions are tied to the binary's code signature. Unless every build is signed with the same Developer ID, the permission is silently revoked after an update. This is one of Barrier's big problems.
- With ad-hoc signing during development, the permission must be granted again after every build; create one fixed self-signed dev certificate and sign with that.
- On first start the UI shows an onboarding screen: which permissions are needed, why, and a button that opens Settings directly.

**Testing**

| Level | What is tested | Where it runs |
| --- | --- | --- |
| Unit | Protocol encode/decode, keymap round-trip, layout hit-test, state machine transitions | CI on every OS |
| Property | Random messages with `proptest`; the decoder must never panic | CI |
| Integration | Two daemons on one machine with a mock platform | CI |
| Network chaos | Reconnect and stuck keys under packet loss, delay and disconnects (`tc netem` or clumsy) | Linux CI + by hand |
| Latency bench | `tools/latency-bench`: inject → capture round trip, p50/p99 | Two real machines |
| Soak | Running for 24 hours, sleep/wake cycles, watching for RAM leaks | Two real machines |

CI: GitHub Actions builds, tests, signs and releases on `windows-latest` and `macos-latest` runners.

## Roadmap and milestones

Each milestone ends when a testable condition (gate) is met. The durations are estimates for one person working part-time.

1. **v0.1 – One-way mouse** (\~2 weeks)
   - Windows capture (hook + Raw Input), Mac inject, raw UDP, IP entered by hand, switch at one edge
   - Gate: moving and clicking the mouse feels natural on the Mac, p99 < 10 ms in latency-bench
2. **v0.2 – Keyboard and return** (\~2 weeks)
   - HID keymap, modifier remap, `keystate`, `ReleaseAll`, panic hotkey, returning from the Mac, double-click and drag
   - Gate: 1 hour of real work without a single stuck key
3. **v0.3 – Secure network** (\~2 weeks)
   - QUIC (`quinn`), device identity, PIN pairing, mDNS discovery
   - Gate: reconnects by itself even when a router restart changes the IP
4. **v0.4 – Reliability** (\~2 weeks)
   - Heartbeat, reconnect state machine, sleep/wake, event tap and hook watchdog, logs
   - Gate: 24-hour soak test and 10 sleep/wake cycles, recovering within 3 s every time
5. **v0.5 – Clipboard** (\~1 week)
   - Lazy text clipboard sync
   - Gate: Bangla and English text copy-paste correctly in both directions
6. **v0.6 – UI** (\~3 weeks)
   - Tauri tray app, IPC, layout editor, diagnostics page, image clipboard
   - Gate: a new user can set it up in 2 minutes without touching a config file
7. **v1.0 – Release** (\~2 weeks)
   - Control in both directions, multi-monitor, installer, signing, auto update, GitHub release
   - Gate: several Nexora Lab beta testers use it for a week and find no blocker bug

**After v1**

- Windows service mode (UAC and lock screen)
- File drag-and-drop from one machine to the other
- Linux support (libei / uinput)
- Hardware dongle mode: ESP32-S3 or RP2040 USB HID (absolute pointer), with the same `nb-protocol` crate in the firmware
