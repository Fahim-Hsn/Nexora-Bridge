# Progress
Current milestone: v0.1
Current branch: feat/v0.1-mouse

## v0.1 tasks
- [x] [mac] nb-platform-mac: InputInjector via CGEventPost (relative move, buttons, double/triple click, drag) — `crates/nb-platform-mac`
- [x] [any] nb-net: plain UDP sender/receiver for Msg, port 47200, peer IP from CLI — `crates/nb-net`; control messages sent twice + filtered
- [x] [any] nb-core: --listen and --peer modes, router with left-edge switch + Ctrl+Alt+Home panic, motion coalescing — `crates/nb-core`; loopback end-to-end test with a fake platform
- [x] [any] tools/fake-sender: circle motion + click to localhost — also `--clicks <n>` and `--drag`
- [x] [any] tools/latency-bench: p50/p99 round-trip — dry-run on loopback (debug build): p50 0.16 ms, p99 0.52 ms, 0 of 2000 lost
- [x] [win] nb-platform-win: InputCapture (WH_MOUSE_LL + Raw Input), grab, cursor centring, ignore injected, DPI aware — `crates/nb-platform-win`; no `ClipCursor` and no Raw Input (it arrives up to 60 ms late), see DECISIONS; `--dry-run` prints captured input; release daemon uses 9 MB RAM
- [x] 🧑 Mac cursor moves/clicks from fake-sender — confirmed by Fahim 2026-12-21 (circle, double-click, drag); loopback latency with real injection p99 0.468 ms
- [ ] 🧑 Windows → Mac works, panic hotkey returns, latency p99 < 10 ms

## Waiting for Fahim
Last gate of v0.1. Both machines on the same LAN (wired or 5 GHz), `git pull` on both.
1. Windows alone: `cargo run --release -p nb-core -- --dry-run`, then move, click and press Ctrl+Alt+Home. Pass: moves, buttons and hotkey events are printed. Ctrl+C stops.
2. Mac: `cargo run --release -p nb-core -- --listen --allow <windows-ip>` (allow incoming connections if macOS asks).
3. Windows: `cargo run --release -p latency-bench -- --peer <mac-ip>`. Pass: p99 < 10 ms.
4. Windows: `cargo run --release -p nb-core -- --peer <mac-ip>`, wait for "peer connected", push the cursor against the left edge. Pass: it appears at the right edge of the Mac; moving, click, double-click, right-click and drag feel natural, and Windows does not react.
5. Press Ctrl+Alt+Esc (or Ctrl+Alt+Home). Pass: the mouse is back on Windows at once.
6. While on the Mac, stop the Mac daemon with Ctrl+C. Pass: the mouse is back on Windows within about 2 s.
Not in v0.1: the way back over the edge, the wheel (it does nothing while the mouse is on the Mac) and the keyboard (it stays on Windows).

## Blocked
## Next session (Windows|macOS)
Record the result above. If it passed, Fahim merges the PR `v0.1: one-way mouse`; then start v0.2 on `feat/v0.2-keyboard`.

## Notes
- 2026-12-21, Windows with synthetic input through the real hooks, router and loopback UDP into a fake Mac (scratch build that accepts injected events, not in the repo): switch, distance equal to Windows, click order, nothing leaks to Windows, Ctrl+Alt+Home, peer loss after 1.6 s, held button released; input to inject p50 0.12 ms, p99 0.74 ms. Still open: the physical mouse, the real Mac and the LAN.
- `docs/ARCHITECTURE.md` was missing from the folder; restored unchanged from the starter zip.
- `.githooks/commit-msg` was missing; written from the rule in AGENT_PLAN.md section 2a.
- Fahim's Windows PC has the MSYS2 Rust (`x86_64-pc-windows-gnu`), whose `dlltool` fails on paths with spaces. Before any cargo command there, in PowerShell: `$env:CARGO_TARGET_DIR = (New-Object -ComObject Scripting.FileSystemObject).GetFolder("$PWD\target").ShortPath` (create `target` first if it is missing). CI uses MSVC and is not affected.
- Real grab check on Windows, moves the cursor: `cargo test -p nb-platform-win -- --ignored`.
- 2026-12-21, real mouse, Windows (wired) to the real Mac: switching at the left edge works and Fahim reports that it works on the Mac; stopping the Mac daemon gave the mouse back (log: `PeerLost`). Still open: the panic hotkey (Fahim's keyboard has no Home key, so Ctrl+Alt+Esc was added), details on clicks, drag and speed, and latency: four latency-bench runs gave a round-trip p99 of 14.1, 11.4, 10.4 and 8.5 ms (p50 2.4 ms, no loss). Plain ping to the Mac is similar (p99 6.7 to 12.4 ms), so the delay is in the network.
- 2026-12-21, second round with the real mouse (PC wired, Mac on 5 GHz Wi-Fi): Ctrl+Alt+Esc returned control 7 of 7 times (log); Fahim confirms click, double-click and right-click, the speed is right and nothing has stuttered so far. Drag was not reported. Scrolling does nothing, as planned (v0.2). Latency is still over the gate: round-trip p99 14.2, 14.5, 15.1, 10.0 and 21.3 ms, p50 2.4 to 3.3 ms, spikes near 100 ms in every run, no loss. Fahim decides whether to accept it or to test with the Mac on a cable.
