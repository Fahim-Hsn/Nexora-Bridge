# Progress
Current milestone: v0.1
Current branch: feat/v0.1-mouse

## v0.1 tasks
- [ ] [mac] nb-platform-mac: InputInjector via CGEventPost (relative move, buttons, double/triple click, drag)
- [ ] [any] nb-net: plain UDP sender/receiver for Msg, port 47200, peer IP from CLI
- [ ] [any] nb-core: --listen and --peer modes, router with left-edge switch + Ctrl+Alt+Home panic, motion coalescing
- [ ] [any] tools/fake-sender: circle motion + click to localhost
- [ ] [any] tools/latency-bench: p50/p99 round-trip
- [ ] [win] nb-platform-win: InputCapture (WH_MOUSE_LL + Raw Input), grab, cursor centring, ignore injected, DPI aware
- [ ] 🧑 Mac cursor moves/clicks from fake-sender
- [ ] 🧑 Windows → Mac works, panic hotkey returns, latency p99 < 10 ms

## Waiting for Fahim
## Blocked
## Next session (Windows|macOS)
## Notes
- `docs/ARCHITECTURE.md` was missing from the folder; restored unchanged from the starter zip.
- `.githooks/commit-msg` was missing; written from the rule in AGENT_PLAN.md section 2a.
