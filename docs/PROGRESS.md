# Progress
Current milestone: v0.4
Current branch: feat/v0.4-reliability

## v0.1 tasks
- [x] [mac] nb-platform-mac: InputInjector via CGEventPost (relative move, buttons, double/triple click, drag) — `crates/nb-platform-mac`
- [x] [any] nb-net: plain UDP sender/receiver for Msg, port 47200, peer IP from CLI — `crates/nb-net`; control messages sent twice + filtered
- [x] [any] nb-core: --listen and --peer modes, router with left-edge switch + Ctrl+Alt+Home panic, motion coalescing — `crates/nb-core`; loopback end-to-end test with a fake platform
- [x] [any] tools/fake-sender: circle motion + click to localhost — also `--clicks <n>` and `--drag`
- [x] [any] tools/latency-bench: p50/p99 round-trip — dry-run on loopback (debug build): p50 0.16 ms, p99 0.52 ms, 0 of 2000 lost
- [x] [win] nb-platform-win: InputCapture (WH_MOUSE_LL + Raw Input), grab, cursor centring, ignore injected, DPI aware — `crates/nb-platform-win`; no `ClipCursor` and no Raw Input (it arrives up to 60 ms late), see DECISIONS; `--dry-run` prints captured input; release daemon uses 9 MB RAM
- [x] 🧑 Mac cursor moves/clicks from fake-sender — confirmed by Fahim 2026-12-21 (circle, double-click, drag); loopback latency with real injection p99 0.468 ms
- [x] 🧑 Windows → Mac works, panic hotkey returns — confirmed by Fahim 2026-12-21, drag included. Latency p99 < 10 ms was **not** met over Wi-Fi (round trip 10 to 21 ms); accepted for v0.1 because Fahim does not notice it, measure again in v0.3

## v0.2 tasks
- [x] [any] Scroll Windows → Mac, shared part: router, receiver, protocol units (1/120 notch, positive dy = up, positive dx = right)
- [x] [win] Capture the wheel, vertical and horizontal, only while the Mac is controlled
- [x] [mac] Inject scrolling in `MacInjector::scroll`, natural scrolling respected — `scroll.rs`; checked through daemon and `fake-sender --scroll` with natural scrolling on (5 notches = 240 px, back to the start, whole and quarter notches); not yet tried with the setting off or with the real wheel
- [x] [any] HID keymap tables (Windows scan code ↔ HID ↔ macOS kVK) with round-trip tests — `nb-protocol/src/keymap.rs`
- [x] [any] Modifier remap from config (default Ctrl→Cmd) — `config.rs` reads `config.toml` (port, return hotkeys, remap), see CONFIG.md; unit tests only, not yet tried with a real file
- [x] [any] Both directions from one daemon — `--link <ip>` on both computers; end-to-end test with two fake machines on loopback; between the real ones Windows → Mac and back works, Mac → Windows works, the way back to the Mac is fixed but not yet confirmed there
- [x] [any] keystate tracking; `ReleaseAll` on Leave, disconnect, panic hook — `held.rs`, `KeySet`
- [x] [win] Keyboard capture with WH_KEYBOARD_LL — real hooks tested on loopback with synthetic keys; also releases everything when Windows switches to the lock screen, Ctrl+Alt+Del or UAC (that part has unit tests only)
- [x] [mac] Keyboard injection — `keyboard.rs`, `lock.rs`; checked by posting into a test window: letters, repeats, shortcuts, left/right modifiers, Cmd+click, Shift+scroll, Caps Lock, volume and mute; Fahim confirms it with the real Windows keyboard 2026-12-21
- [x] [any] Return over the right edge of the Mac — the controlled side answers with `Enter`; works on the real Mac (11 of 11 visits in the log, one of them a minute long)
- [x] [mac] CGEventTap capture (Mac → Windows control), re-enable on `kCGEventTapDisabledByTimeout` — `capture.rs`, `cursor.rs`; a forced tap timeout recovers by itself. The warp alone did not hold the cursor with the real trackpad (macOS 26.7), so it is now hidden during a grab, see DECISIONS 2026-12-24. Confirmed by Fahim with the real trackpad on 2026-12-24: Windows can be controlled, the Mac cursor stays hidden and does not move, it comes back at the right edge after a return (27 edge returns in the log), `Ctrl+Option+Esc` returns (log: `PanicHotkey`), and after `kill -9` during a grab the cursor and trackpad work again on the Mac
- [x] [win] SendInput injection with `KEYEVENTF_SCANCODE`, mouse and scroll — `injector.rs`; exact cursor movement tested live, keys and clicks not yet with the real Mac
- [x] 🧑 One hour of real use both ways, zero stuck keys — Fahim, 2026-12-24: no stuck keys. Mac log 14:47–16:25 UTC: 19 switches Mac → Windows (16 back over the edge, 3 by hotkey), 22 visits Windows → Mac, no errors; it ends with `peer lost` when the test was over

## v0.3 tasks
- [x] [any] QUIC (`quinn`): control stream + datagrams; replaces UDP — `nb-net/src/quic.rs`, see DECISIONS 2026-12-25; one connection per direction, reconnects every 0.5 s, version in the ALPN. Loopback against a dry-run daemon (release, macOS): p50 0.43 ms, p99 1.2–1.4 ms, nothing lost (UDP had p50 0.20, p99 0.6–0.8); RSS 9 MB. Windows, MSYS2 toolchain: builds and passes; loopback p50 0.17–0.21 ms, p99 0.30–0.34 ms, nothing lost, 11 MB. Between the real machines since 2026-12-25 (see the gate)
- [x] [any] Ed25519 device identity — `nb-net/src/identity.rs`: key made on first start, PKCS#8 in the `SecretStore` as "device-key", device ID = first 16 bytes of SHA-256 of the public key; the QUIC receiver presents a certificate made with it. Checked on both machines: two daemon starts show the same device ID (Mac: Keychain; Windows: `device-key.dpapi`, tested with a scratch APPDATA)
- [x] [mac] Device key in the Keychain — `MacSecretStore` (`nb-platform-mac/src/secrets.rs`), generic password, service "NexoraBridge"; real Keychain round trip passes (`cargo test -p nb-platform-mac --lib -- --ignored keychain`). macOS asks for access once per new build (DECISIONS)
- [x] [win] Device key protected with DPAPI — `WinSecretStore` (`nb-platform-win/src/secrets.rs`) behind the new `SecretStore` trait: one file per secret in `%APPDATA%\NexoraBridge`, `CryptProtectData` for the current user plus app-specific entropy; round trip, tampering and wrong entropy tested on Windows. Holds the real device key since 2026-12-25
- [x] [any] PIN pairing (6-digit code from the TLS exporter), custom rustls verifier pinning the peer key, `peers.toml` — `nb-net/src/pairing.rs`, `trust.rs`, `nb-core/src/peers.rs`; `--pair <ip>` on both computers, mutual TLS with paired keys only (DECISIONS 2026-12-25). Tested on loopback: same code on both sides, both keys saved, a no on either side pairs nobody, unpaired devices refused on both ends. Real machines 2026-12-25: paired on the second try (code 749 894 on both, confirmed on both sides); the first try ran out of time, see Notes
- [x] [any] mDNS (`mdns-sd`) `_nexora-bridge._udp.local`, find peers by device ID, fall back to the last known IP — `nb-net/src/discovery.rs` announces and browses (TXT: id, name, os, proto; instance name = device ID); two daemons on one Windows PC find each other in under 2 s and notice a goodbye. The daemon announces itself with `--link`, `--peer` and `--listen --allow`; the sender asks before every connection attempt for the address (mDNS → the IP on the command line → the last known IP in `peers.toml`), and a new address is written to `peers.toml` on a thread of its own. `--link` and `--peer` work without an IP when one computer is paired. Tested on loopback (a resolver that changes its answer is followed). Real machines 2026-12-25: `--link` without an IP on both, the Windows daemon found `Fahims-MacBook` at 192.168.0.12 within 1 s
- [x] 🧑 Pair once, restart the router / change the IP → reconnects by itself — Fahim, 2026-12-25: everything works, and after a router restart both daemons connected again by themselves (Windows log: lost 20:06:01 UTC, connected again 20:09:55 and 20:09:57 while the router came back, 20 edge returns, no errors). Changed IP, 2026-12-25, both daemons on 9e0f13e: Fahim gave the Mac 192.168.0.50 by hand; the Windows log shows the connection lost at 20:22:28 UTC, mDNS reporting the new address at 20:22:32, `peers.toml` updated, and both directions connected again at 20:22:33

## v0.4 tasks
- [x] [any] Session state machine exactly as in ARCHITECTURE.md, every transition logged with its reason — `nb-core/src/session.rs`, one per direction; `Discovered` is left out because pairing is a separate run (DECISIONS 2026-12-25)
- [x] [any] Heartbeat 500 ms, 2 s timeout, backoff 0.5/1/2/5 s — `nb-net/src/quic.rs`; the wait ends early for a new address, a connection from the peer, or wake-up
- [x] [mac] Wake handling, permission polling — `nb-platform-mac/src/power.rs` with `IORegisterForSystemPower` (registration and clean stop tested, not yet a real sleep: that is part of the gate); the event tap is checked with `CGEventTapIsEnabled` every second and enabled again; `AXIsProcessTrusted` every 10 s on a thread of its own, a loss gives control back (`PermissionLost`). End-to-end test: sleep and a lost permission each give control back in under 1 s
- [x] [win] Suspend/resume handling, hook watchdog — `power.rs` (registration and callback tested, not yet a real sleep: that is part of the gate); watchdog in `capture.rs`, tested with the real hooks (removed on purpose, back in 2 s)
- [x] [any] `tracing` logs, daily rotation (7 days / 20 MB), 5000-event ring buffer; keystrokes never logged — `nb-core/src/logs.rs`, folder `logs` next to `config.toml`; crash report checked with a daemon that stops with an error, not with a real panic
- [x] [any] Chaos test in CI (Linux, fake platform): loss/delay/drop → no stuck keys, reconnect ≤ 3 s — `nb-core/tests/chaos.rs`, 5 % loss, up to 25 ms delay, outages of 0.3, 2.5 and 4 s; 20 of 20 repeated runs pass on Windows
- [ ] 🧑 24 h soak + 10 sleep/wake cycles, recovers every time — running since 2026-12-25 12:30:24 UTC, v0.4 on both computers (PC 192.168.0.100, Mac 192.168.0.8), so it ends 2026-12-26 12:30 UTC at the earliest. Barrier still runs on the PC. Before that, with v0.3 on the Mac, the PC recovered from three short Mac sleeps (11:50 to 11:54 UTC)

## Waiting for Fahim
The v0.4 gate, with both daemons built from `feat/v0.4-reliability` and started with `--link` (no IP):

Fahim chose the short gate: step 2 only, the 24 h soak is dropped. The first sleep test (12:47 UTC, a626e2e) found that a Mac with its lid closed took control and kept it; fixed in 2501712. Both computers run 2501712 since 13:13:18 UTC, and the count started again there.

| # | Computer | Asleep (UTC) | Awake (UTC) | Back (UTC) | Result |
|---|---|---|---|---|---|
| 1 | Mac, lid | 13:14:36 (clamshell sleep 13:14:41) | 13:14:48 | 13:14:49.7 | Control went back to the PC when the lid closed; crosses refused while closed ("no screen"); both ways after opening |
| 2 | PC | 13:16:50 (S3) | 13:17:15.7 | 13:17:19.3 | Control back to the Mac 155 ms after suspend; connected 3.6 s after wake. One SendInput "Access is denied" at suspend, harmless |
| 3 | Mac | 20:59:38 (Apple menu > Sleep) | 21:01:57 | 21:01:58.8 | Both computers slept together. A dark wake at 21:01:32–41 connected and refused one cross ("no screen"); 1.4 s after the full wake both ways worked |
| 4 | PC | 20:59:43.7 (S3) | 21:01:17.7 | 21:01:34.1 | The 16 s came from the Mac still being asleep; the hook watchdog reinstalled the hooks after wake |
| 5 | PC | 21:07:41.7 (S3) | 21:16:44.7 | 21:16:48.3 | 9 min asleep; connected 3.7 s after wake |
| 6 | Mac, lid | 21:29:50 | 21:30:20 | 21:30:21.4 | Connected 0.6 s after wake |
| 7 | PC | 21:31:25.1 (S3) | 21:31:44.8 | 21:31:48.4 | Connected 3.7 s after wake |
| 8 | Mac | 21:32:55 (dark wake 21:32:57–33:06) | 21:33:14 | 21:33:15.6 | One cross refused during the dark wake ("no screen"); connected 0.6 s after wake |
| 9 | PC | 21:33:33.3 (S3) | 21:33:52.7 | 21:33:56.0 | Connected 3.3 s after wake |
| 10 | Mac | 21:37:09 (controlled by the PC until 21:37:04) | 21:40:53 | 21:40:54.4 | 3 min 44 s asleep; control went back to the PC before sleep; after wake the PC crossed to the Mac at 21:40:58.1 and back at 21:40:58.5, and the Mac controlled the PC at 21:43:44 |

Not counted: Mac lid closes of 6 s (21:18) and 4 s (21:32:00), a Mac sleep of 14 s (21:34:41), and 21:19–21:26, when the Mac never slept. No ERROR in this run; the only WARNs were the expected "no screen" refusals and one hook watchdog reinstall on the PC after wake (21:01:42).

The hook watchdog also worked in real use: at 21:42:43 UTC, while the PC controlled the Mac, it reinstalled the hooks after Barrier (restarted on the PC at 21:34:02) had put its own hook in front of ours; control stayed with the Mac.

**Gate passed: 10 of 10 (Mac 5, PC 5), 2026-12-25.** PR #4 was merged at 14:21 UTC, before the gate finished; the gate results and the follow-up go to main with `fix/v0.4-followups`.

The daemons stopped at 13:20 (PC) and 14:41 (Mac) UTC because they were children of the Claude sessions' shells; since 20:52:37 UTC Fahim runs both in his own terminals (2501712), and the count went on from there.

Follow-up after the gate, done on `fix/v0.4-followups`: `inject_failed` in `receiver.rs` was set once and never cleared, so after the SendInput error at suspend no later injection error would have been logged. It is now reset on each `Enter` (still ERROR, once per visit), with a unit test.

1. 24 h soak: leave both running for a day and use them as usual. Afterwards, send the log folders (`logs` next to `config.toml`: `~/Library/Application Support/NexoraBridge/logs` on the Mac, `%APPDATA%\NexoraBridge\logs` on Windows). Watch for stuck keys, a cursor that stays hidden, or a switch that does not work.
2. 10 sleep/wake cycles, about 5 on each computer: put it to sleep (Mac: Apple menu > Sleep; Windows: Start > Power > Sleep), wait at least a minute, wake it, and check that the mouse crosses over again within a few seconds without restarting anything. Note the time of each cycle.
3. Once on the Mac (optional): remove the terminal's Accessibility permission while the Mac controls Windows. Control should come back to the Mac within 10 s, with the cursor visible. Allow it again afterwards and restart the daemon.

Pull request, to open at https://github.com/Fahim-Hsn/Nexora-Bridge/compare/main...feat/v0.4-reliability (`gh` is not installed on the PC); merge it after the gate:

> **v0.4: reliability**
>
> - Session state machine; every change is logged with its reason
> - Reconnect backoff 0.5/1/2/5 s, cut short by a new address, a connection from the peer or wake-up
> - Sleep and wake-up on Windows and macOS: control returns before sleep, the connection is made anew after it
> - Windows: a watchdog puts lost input hooks back. macOS: the event tap is enabled again, and a lost Accessibility permission gives control back
> - Log files (7 days, 20 MB) and crash reports with the last 5000 events; keys are never logged
> - Chaos test: loss, delay and outages up to 4 s leave no stuck keys, and the connection is back within 3 s
>
> Tests: fmt, clippy and all tests pass on Windows, macOS and Ubuntu (CI). Loopback on Windows: p99 0.33 ms, 13.4 MB.
>
> - [ ] 24 h soak without stuck keys
> - [ ] 10 sleep/wake cycles, recovers every time

## Blocked
## Next session (Windows|macOS)
Either: every coding task of v0.4 is done; the Mac work also passes all tests on Windows. Help Fahim with the gate above and record its results here.

## Notes
- 2026-12-21, Windows with synthetic input through the real hooks, router and loopback UDP into a fake Mac (scratch build that accepts injected events, not in the repo): switch, distance equal to Windows, click order, nothing leaks to Windows, Ctrl+Alt+Home, peer loss after 1.6 s, held button released; input to inject p50 0.12 ms, p99 0.74 ms. Still open: the physical mouse, the real Mac and the LAN.
- `docs/ARCHITECTURE.md` was missing from the folder; restored unchanged from the starter zip.
- `.githooks/commit-msg` was missing; written from the rule in AGENT_PLAN.md section 2a.
- Fahim's Windows PC has the MSYS2 Rust (`x86_64-pc-windows-gnu`), whose `dlltool` fails on paths with spaces. Before any cargo command there, in PowerShell: `$env:CARGO_TARGET_DIR = (New-Object -ComObject Scripting.FileSystemObject).GetFolder("$PWD\target").ShortPath` (create `target` first if it is missing). CI uses MSVC and is not affected.
- Real grab check on Windows, moves the cursor: `cargo test -p nb-platform-win --lib -- --ignored --test-threads=1` (both tests move the same cursor).
- 2026-12-21, real mouse, Windows (wired) to the real Mac: switching at the left edge works and Fahim reports that it works on the Mac; stopping the Mac daemon gave the mouse back (log: `PeerLost`). Still open: the panic hotkey (Fahim's keyboard has no Home key, so Ctrl+Alt+Esc was added), details on clicks, drag and speed, and latency: four latency-bench runs gave a round-trip p99 of 14.1, 11.4, 10.4 and 8.5 ms (p50 2.4 ms, no loss). Plain ping to the Mac is similar (p99 6.7 to 12.4 ms), so the delay is in the network.
- 2026-12-21, second round with the real mouse (PC wired, Mac on 5 GHz Wi-Fi): Ctrl+Alt+Esc returned control 7 of 7 times (log); Fahim confirms click, double-click and right-click, the speed is right and nothing has stuttered so far. Drag was not reported. Scrolling does nothing, as planned (v0.2). Latency is still over the gate: round-trip p99 14.2, 14.5, 15.1, 10.0 and 21.3 ms, p50 2.4 to 3.3 ms, spikes near 100 ms in every run, no loss. Fahim decides whether to accept it or to test with the Mac on a cable.
- 2026-12-21, real keyboard and wheel, Windows to the real Mac: Fahim reports that both work. The return over the edge worked once (Windows log: `PeerEdge`, 0.2 s after the switch); a longer visit that ends over the edge is still to be tried.
- 2026-12-22, `--link` between the real machines: Fahim controls Windows from the Mac, but neither log had a return from Windows. Cause: Barrier was still running on the PC, and its hook swallows every movement to the left edge, injected ones included, so the cursor never touched it. Reproduced and fixed with the real daemon on loopback while Barrier ran: the old build never returned, the new one did at 1, 7 and 40 px per step. The live cursor test in `injector.rs` fails while Barrier runs.
- 2026-12-21, 18:51:36 UTC: both directions were silent for 2 s and recovered by themselves. Neither machine slept, and the Windows event log is empty for that time. Cause unknown; watch for it during the hour of real use.
- 2026-12-24, Windows log of a short test (Mac on Wi-Fi, now 192.168.0.12): 26 visits Windows → Mac, all ended over the edge, no errors; Fahim reports no bounce. Mac → Windows: two visits; the first was ended by the Windows mouse pushing against the edge (`handing control back`), and the Windows mouse switched to the Mac right after, as intended. Not seen in the Windows log: a Mac → Windows visit ended over the edge or by `Ctrl+Option+Esc` (that shows in the Mac log). Barrier was still running.
- 2026-12-25, first pairing try between the real machines: ran out of time. The 120 s limit covers finding the peer and the people comparing the codes, and the answers were relayed through two chat sessions. Windows also printed the [y/N] prompt only after its error, so its output is not flushed when it is not a terminal.
- 2026-12-25, after the router restart the Windows log shows the Mac on mDNS only as `[fe80::1]:47200` and `[fe80::c73:2f94:9d3f:2cfb]:47200`, with no IPv4 address. The connection still came back through the last known IP in `peers.toml`. Link-local addresses without a scope ID cannot be dialed, so a changed IPv4 address together with such an answer would not be found.
