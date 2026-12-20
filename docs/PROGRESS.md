# Progress
Current milestone: v0.1
Current branch: feat/v0.1-mouse

## v0.1 tasks
- [x] [mac] nb-platform-mac: InputInjector via CGEventPost (relative move, buttons, double/triple click, drag) — `crates/nb-platform-mac`; real injection not tried yet, see Waiting
- [x] [any] nb-net: plain UDP sender/receiver for Msg, port 47200, peer IP from CLI — `crates/nb-net`; control messages sent twice + filtered
- [x] [any] nb-core: --listen and --peer modes, router with left-edge switch + Ctrl+Alt+Home panic, motion coalescing — `crates/nb-core`; loopback end-to-end test with a fake platform; capture is still a stub in `platform.rs`
- [x] [any] tools/fake-sender: circle motion + click to localhost — also `--clicks <n>` and `--drag`
- [x] [any] tools/latency-bench: p50/p99 round-trip — dry-run on loopback (debug build): p50 0.16 ms, p99 0.52 ms, 0 of 2000 lost
- [ ] [win] nb-platform-win: InputCapture (WH_MOUSE_LL + Raw Input), grab, cursor centring, ignore injected, DPI aware
- [ ] 🧑 Mac cursor moves/clicks from fake-sender
- [ ] 🧑 Windows → Mac works, panic hotkey returns, latency p99 < 10 ms

## Waiting for Fahim
**Mac injection test** (on the Mac, in the project folder)
1. System Settings > Privacy & Security > Accessibility: enable the app whose terminal you use (Terminal or Visual Studio Code), then quit and reopen that app.
2. Terminal A: `cargo run --release -p nb-core -- --listen`. Pass: it prints `listening`.
3. Terminal B: `cargo run --release -p fake-sender`. Pass: the cursor jumps to the middle, draws a smooth circle and clicks once.
4. Open a text document with a word in the middle of the screen: `cargo run --release -p fake-sender -- --clicks 2`. Pass: the word is selected.
5. In an empty area of the Finder desktop: `cargo run --release -p fake-sender -- --drag`. Pass: a selection rectangle follows the cursor and disappears at the end.
6. `cargo run --release -p latency-bench`. Pass: it prints `PASS`.
   - Result 2026-12-21: PASS with real injection on loopback: p50 0.191 ms, p95 0.277 ms, p99 0.468 ms, max 1.767 ms, 0 of 2000 lost. Steps 3-5 ran without errors in the log; what was seen on screen is not confirmed yet.
7. Stop terminal A with Ctrl+C.

## Blocked
## Next session (Windows)
Task: `[win] nb-platform-win: InputCapture`. Everything else of v0.1 is ready.
- Implement `InputCapture` and `ScreenInfo` in `nb-platform-win`, then replace the two `TODO(v0.1)` stubs in `crates/nb-core/src/platform.rs`.
- The router needs `MousePos` (hook), `MouseDelta` (Raw Input), `Button`, and `Key` as HID codes for Ctrl (E0/E4), Alt (E2/E6) and Home (4A). The plan lists only `WH_MOUSE_LL`, so the panic hotkey also needs a `WH_KEYBOARD_LL` hook that forwards just those keys.
- Send `MousePos` before the `MouseDelta` of the same movement where possible: the switch needs both. Send deltas in remote mode too, while the hook swallows the events.
- Hook callbacks must use `try_send`. If the channel is full, drop motion but never a button (keep it and retry from the message loop).
- `set_grab` is called from the router thread: use an atomic, and do ClipCursor/SetCursorPos on the capture thread. Ungrab must also happen on `stop` and on panic.
- Windows timers are coarse (up to 15 ms), which delays the trailing motion packet: call `timeBeginPeriod(1)` while running.
- Set PerMonitorV2 before `displays()` is called.
- Two-machine test: Mac `cargo run --release -p nb-core -- --listen --allow <windows-ip>`, Windows `cargo run --release -p nb-core -- --peer <mac-ip>`; latency from Windows with the daemon stopped: `cargo run --release -p latency-bench -- --peer <mac-ip>`.
## Notes
- `docs/ARCHITECTURE.md` was missing from the folder; restored unchanged from the starter zip.
- `.githooks/commit-msg` was missing; written from the rule in AGENT_PLAN.md section 2a.
