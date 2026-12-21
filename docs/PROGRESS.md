# Progress
Current milestone: v0.2
Current branch: feat/v0.2-keyboard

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
- [x] [any] Both directions from one daemon — `--link <ip>` on both computers; end-to-end test with two fake machines on loopback, not yet between the real ones
- [x] [any] keystate tracking; `ReleaseAll` on Leave, disconnect, panic hook — `held.rs`, `KeySet`
- [x] [win] Keyboard capture with WH_KEYBOARD_LL — real hooks tested on loopback with synthetic keys; also releases everything when Windows switches to the lock screen, Ctrl+Alt+Del or UAC (that part has unit tests only)
- [x] [mac] Keyboard injection — `keyboard.rs`, `lock.rs`; checked by posting into a test window: letters, repeats, shortcuts, left/right modifiers, Cmd+click, Shift+scroll, Caps Lock, volume and mute; Fahim confirms it with the real Windows keyboard 2026-12-21
- [x] [any] Return over the right edge of the Mac — the controlled side answers with `Enter`; tested on loopback and once on the real Mac
- [ ] [mac] CGEventTap capture (Mac → Windows control), re-enable on `kCGEventTapDisabledByTimeout` — `capture.rs` is written, with `move_cursor`; checked with events posted by another process. A forced tap timeout recovers by itself. Open: the real trackpad and keyboard, whether the mouse reconnects after `kill -9`, use from the daemon
- [x] [win] SendInput injection with `KEYEVENTF_SCANCODE`, mouse and scroll — `injector.rs`; exact cursor movement tested live, keys and clicks not yet with the real Mac
- [ ] 🧑 One hour of real use both ways, zero stuck keys

## Waiting for Fahim
Nothing right now.

## Blocked
## Next session (Windows|macOS)
Both computers: run `--link` and test Mac → Windows with Fahim, then finish the CGEventTap line. After that only the hour of real use is left.

## Notes
- 2026-12-21, Windows with synthetic input through the real hooks, router and loopback UDP into a fake Mac (scratch build that accepts injected events, not in the repo): switch, distance equal to Windows, click order, nothing leaks to Windows, Ctrl+Alt+Home, peer loss after 1.6 s, held button released; input to inject p50 0.12 ms, p99 0.74 ms. Still open: the physical mouse, the real Mac and the LAN.
- `docs/ARCHITECTURE.md` was missing from the folder; restored unchanged from the starter zip.
- `.githooks/commit-msg` was missing; written from the rule in AGENT_PLAN.md section 2a.
- Fahim's Windows PC has the MSYS2 Rust (`x86_64-pc-windows-gnu`), whose `dlltool` fails on paths with spaces. Before any cargo command there, in PowerShell: `$env:CARGO_TARGET_DIR = (New-Object -ComObject Scripting.FileSystemObject).GetFolder("$PWD\target").ShortPath` (create `target` first if it is missing). CI uses MSVC and is not affected.
- Real grab check on Windows, moves the cursor: `cargo test -p nb-platform-win --lib -- --ignored --test-threads=1` (both tests move the same cursor).
- 2026-12-21, real mouse, Windows (wired) to the real Mac: switching at the left edge works and Fahim reports that it works on the Mac; stopping the Mac daemon gave the mouse back (log: `PeerLost`). Still open: the panic hotkey (Fahim's keyboard has no Home key, so Ctrl+Alt+Esc was added), details on clicks, drag and speed, and latency: four latency-bench runs gave a round-trip p99 of 14.1, 11.4, 10.4 and 8.5 ms (p50 2.4 ms, no loss). Plain ping to the Mac is similar (p99 6.7 to 12.4 ms), so the delay is in the network.
- 2026-12-21, second round with the real mouse (PC wired, Mac on 5 GHz Wi-Fi): Ctrl+Alt+Esc returned control 7 of 7 times (log); Fahim confirms click, double-click and right-click, the speed is right and nothing has stuttered so far. Drag was not reported. Scrolling does nothing, as planned (v0.2). Latency is still over the gate: round-trip p99 14.2, 14.5, 15.1, 10.0 and 21.3 ms, p50 2.4 to 3.3 ms, spikes near 100 ms in every run, no loss. Fahim decides whether to accept it or to test with the Mac on a cable.
- 2026-12-21, real keyboard and wheel, Windows to the real Mac: Fahim reports that both work. The return over the edge worked once (Windows log: `PeerEdge`, 0.2 s after the switch); a longer visit that ends over the edge is still to be tried.
