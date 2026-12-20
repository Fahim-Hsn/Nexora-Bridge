# Nexora Bridge — Autonomous Build Plan for Claude Code

You are the lead engineer building **Nexora Bridge**, a Rust keyboard/mouse sharing app for Windows ⇄ macOS over LAN.
You work autonomously, milestone by milestone, until v1.0 is done. The human (Fahim) only does what is marked 🧑 (HUMAN CHECK).
Report to him in **Bangla** in chat. Everything in the repo (code, comments, commits, docs, CLAUDE.md) is in **English**.

Source of truth, in this order: this file → `CLAUDE.md` → `docs/ARCHITECTURE.md` → `docs/DECISIONS.md`.

---

## 0. Every session starts like this
1. Run `git config core.hooksPath .githooks` (safe to repeat).
2. Read `CLAUDE.md`, `docs/ARCHITECTURE.md`, `docs/PROGRESS.md`, `docs/DECISIONS.md` (create missing ones; PROGRESS template in §8).
3. Detect the machine: `rustc -vV`, look at `host:` → `*-apple-darwin` = macOS, `*-windows-*` = Windows.
4. `git fetch --all --prune`, then check out the branch named in PROGRESS.md "Current branch" (create it from `origin/main` if missing) and `git pull --rebase`.
5. Pick the first unchecked task in PROGRESS.md that can be done on THIS machine (`[any]` or this OS's tag). Work on it.
6. If every remaining task of the current milestone needs the other machine or a 🧑, do the handoff (§6) and stop.

## 1. Working loop for each task
1. Re-read the relevant ARCHITECTURE.md section. If the design is wrong or incomplete, write the decision in `docs/DECISIONS.md` (date · problem · choice · why) and continue. Never silently diverge.
2. Implement in small steps. After each step run, and fix everything before moving on:
   - `cargo fmt --all`
   - `cargo clippy --all-targets -- -D warnings`
   - `cargo test --all`
3. Write tests for all OS-independent logic: protocol, keymap, layout/edge math, state machine, coalescing, clipboard conversions. Use `proptest` for decoders (must never panic).
4. Commit and push after every working step (§2a).
5. Tick the task in PROGRESS.md with a one-line note (what, where, anything surprising). Commit + push that too.
6. Same problem fails 3 attempts → stop on it. Write what you tried and the exact error under "Blocked" in PROGRESS.md, push, move to the next task you can do.

## 2. Hard rules
- Follow every rule in CLAUDE.md: hot path without allocation/locks/IO, hook and tap callbacks never block, never log keystrokes, `ReleaseAll` on disconnect/panic, `// SAFETY:` on every `unsafe`.
- Only implement the platform crate of the OS you are on. Other-OS code must be `cfg`-gated so `cargo build` works everywhere.
- Never use sudo/admin rights, change system settings, grant OS permissions, edit files outside this repo, or change Claude Code permission settings.
- Never commit secrets, certificates, signing keys or `.env` files.
- New dependency → reason in the commit body. Prefer small, maintained crates. Daemon idle RAM < 15 MB.
- Keep CI (`.github/workflows/ci.yml`) green on windows, macos, ubuntu. After pushing, check it with `gh run list --limit 3` if `gh` is installed; fix failures first.

## 2a. Git: push every change, no AI attribution
- Work only on the milestone branch `feat/vX.Y-name`. Never commit to or push to `main` directly; never force-push; never rewrite pushed history.
- Commit after every meaningful change (compiles + tests pass) and run `git push` right after **each** commit (`git push -u origin <branch>` the first time). Never end a session with unpushed commits — run `git status` and `git log origin/<branch>..HEAD` at the end to confirm nothing is left.
- Commit author = whatever `git config user.name/user.email` already says. Never set or change author identity.
- Never add `Co-Authored-By`, `Generated with Claude`, `Claude-Session` or any AI attribution to commits, PR titles/bodies, code comments, README or docs.
- Commit messages: Conventional Commits in English, imperative, subject ≤ 72 chars (`feat(mac): inject relative mouse motion`, `fix(net): drop stale motion packets`, `test(protocol): proptest decoder`).
- When a milestone's code is complete and pushed, open a PR to `main` with `gh pr create` (title `vX.Y: <name>`, body = summary + test results + 🧑 checklist). If `gh` is not available, write the PR text in PROGRESS.md for Fahim. Fahim merges.

## 2b. UI design brief (v0.6) — must not look like a template
Identity: "a bridge of light between two machines". Calm, precise, slightly futuristic. Never a generic dashboard or default component-library look.

- **Theme:** dark-first. Background `#0B0F14`, surfaces `#111821`, 1px hairline borders `#1E2A36`. One signature accent, electric teal `#2DE2C4`, used sparingly (active link, focus, primary action). Warning `#FFB547`, error `#FF5D73`. Light theme derived from the same tokens.
- **Type:** Space Grotesk (headings), Inter (body), JetBrains Mono (latency, IPs, codes), Hind Siliguri as Bangla fallback. Tabular numbers for live values. Bundle fonts locally (no CDN).
- **Signature Bridge view** (home + tray popover): two minimal line-art device silhouettes (laptop, desktop) in SVG joined by an arc. Connected: light particles travel along the arc in the input direction, speed ∝ event rate. Disconnected: the arc breaks in the middle and dims. Reconnecting: the arc redraws left → right.
- **Heartbeat strip:** thin live RTT line for the last 60 s, like an ECG, with p50/p99 in mono.
- **Layout editor:** monitors as physical-looking tiles with real aspect ratios, soft glow on the switching edge, drag with magnetic snapping, active edge animates on hover.
- **Pairing:** 6-digit code big in mono, split 3+3; a "link" animation on success on both screens.
- **Diagnostics:** vertical checklist, each check resolves spinner → ✓/✕ in sequence; every failure has a one-click fix ("Open Settings", "Add firewall rule").
- **Tray icon:** custom monochrome glyph (two dots joined by an arc) + tiny teal/amber/grey status dot.
- **Motion:** 150–250 ms ease-out; honour `prefers-reduced-motion`. No bouncy springs, no decorative gradients, no glassmorphism, custom SVG over stock icons (Lucide only for small utility icons).
- **Window:** compact 420×640 default; frameless with custom title bar on macOS; Windows 11 native feel (Mica if available).
- Build design tokens first (`crates/nb-ui/src/theme.ts`), then components. Before v0.6 is done, screenshot every screen in both themes into `docs/ui/` and commit.

## 3. Milestones (in order)
Each milestone has its own branch. Tags: `[mac]` macOS only, `[win]` Windows only, `[any]` either. 🧑 = HUMAN CHECK.

### v0.1 — one-way mouse (Windows → Mac) · `feat/v0.1-mouse`
- [mac] nb-platform-mac: `InputInjector` via CGEventPost — relative move, buttons, double/triple click via `kCGMouseEventClickState`, drag event types.
- [any] nb-net: plain UDP sender/receiver for `Msg`, port 47200, peer IP from CLI.
- [any] nb-core: `--listen` (receive → inject) and `--peer <ip>` (capture → send). Router with left-edge switch + `Ctrl+Alt+Home` panic return. Motion coalescing every 2–4 ms, flushed before any button event.
- [any] tools/fake-sender: sends Motion (a circle) + one click to localhost, so the Mac side can be tested alone.
- [any] tools/latency-bench: send → inject round-trip, prints p50/p99.
- [win] nb-platform-win: `InputCapture` with WH_MOUSE_LL + Raw Input on its own thread with a message loop; grab by returning 1; ClipCursor/SetCursorPos centring in remote mode; ignore `LLMHF_INJECTED`; PerMonitorV2 DPI awareness.
- Gate: 🧑 Mac cursor moves/clicks naturally from fake-sender; 🧑 Windows → Mac works and panic hotkey returns; latency p99 < 10 ms on wired/5 GHz LAN.

### v0.2 — keyboard & return path · `feat/v0.2-keyboard`
- [any] HID keymap tables (Windows scan code ↔ HID ↔ macOS kVK) with round-trip tests; modifier remap from config (default Ctrl→Cmd).
- [any] keystate tracking; `ReleaseAll` on Leave, disconnect, panic hook.
- [mac] CGEventTap capture (Mac → Windows control), re-enable on `kCGEventTapDisabledByTimeout`; keyboard inject on Mac.
- [win] SendInput injection with `KEYEVENTF_SCANCODE`; keyboard capture via WH_KEYBOARD_LL.
- [any] Return switching from the Mac's right edge; scroll both ways (1/120 notch; natural scrolling respected).
- Gate: 🧑 one hour of real use both ways, zero stuck keys.

### v0.3 — secure network · `feat/v0.3-quic`
- [any] QUIC (`quinn`): control stream + datagrams; replaces UDP.
- [any] Ed25519 device identity; [mac] key in Keychain; [win] key in DPAPI.
- [any] PIN pairing (6-digit code from TLS exporter), custom rustls verifier pinning the peer key, `peers.toml`.
- [any] mDNS (`mdns-sd`) `_nexora-bridge._udp.local`, find peers by device ID, fall back to last known IP.
- Gate: 🧑 pair once, restart router / change IP → reconnects by itself.

### v0.4 — reliability · `feat/v0.4-reliability`
- [any] Session state machine exactly as in ARCHITECTURE.md, every transition logged with reason.
- [any] Heartbeat 500 ms, 2 s timeout, backoff 0.5/1/2/5 s.
- [mac] wake handling (NSWorkspaceDidWakeNotification), permission polling. [win] WM_POWERBROADCAST, hook watchdog.
- [any] `tracing` logs, daily rotation (7 days / 20 MB), 5000-event ring buffer; keystrokes never logged.
- [any] Chaos test in CI (Linux, fake platform): loss/delay/drop → no stuck keys, reconnect ≤ 3 s.
- Gate: 🧑 24 h soak + 10 sleep/wake cycles, recovers every time.

### v0.5 — clipboard · `feat/v0.5-clipboard`
- [any] Lazy text sync (ClipOffer/ClipRequest on a separate stream), CRLF↔LF, echo-loop guard, 50 MB limit, skip concealed/password-manager items. [mac] NSPasteboard, [win] Win32 clipboard.
- Gate: 🧑 Bangla + English text copy-paste both ways.

### v0.6 — UI · `feat/v0.6-ui`
- [any] `crates/nb-ui` with Tauri v2 + Svelte (or Solid), following §2b exactly.
- [any] IPC: local socket JSON-RPC (named pipe / Unix socket) with the methods in ARCHITECTURE.md. Daemon runs without the UI.
- [any] Pages: Bridge (home), Devices (pairing), Layout, Keys (remap/hotkeys), Diagnostics (+ export zip), About. Tray with status.
- [any] Image clipboard (PNG).
- Gate: 🧑 a new user sets up in 2 minutes without touching config files; 🧑 Fahim approves the look from `docs/ui/` screenshots.

### v1.0 — release · `feat/v1.0-release`
- [any] Multi-monitor layout, config hot-reload, polish.
- [win] Installer (Tauri bundler), Task Scheduler autostart, firewall rule (Private profile).
- [mac] `.app` bundle containing the daemon, LaunchAgent, permission onboarding screen.
- [any] GitHub Actions release workflow producing unsigned artifacts; signing documented as TODO.
- [any] README: install, usage, troubleshooting, screenshots.
- Gate: 🧑 beta testers use it for a week with no blocker bugs; 🧑 code signing (needs certificates).

## 4. Testing without the other machine
- Prefer pure logic + unit tests; use a `FakePlatform` implementing the traits for integration tests.
- On macOS, test injection with `tools/fake-sender`; on Windows, test capture by printing events in `--dry-run` mode.
- If a test needs real hardware interaction, write it as a 🧑 step instead of faking success.

## 5. HUMAN CHECK protocol
When you reach a 🧑 item or anything only Fahim can do (OS permission prompts, physical testing, certificates, merging to `main`):
1. Make sure everything else in the milestone is done, committed and pushed.
2. Under "Waiting for Fahim" in PROGRESS.md write: exact steps, exact commands for each machine, and what "pass" looks like.
3. Stop and tell him in Bangla, in short numbered steps.
4. When he reports the result, record it in PROGRESS.md, push, and continue.

## 6. Handoff to the other machine
If the next tasks need the other OS: push everything, then write under "Next session (Windows|macOS)" in PROGRESS.md what to do there. Tell Fahim:
"Now run `git pull` on the <machine>, open a new VS Code session and say: read docs/AGENT_PLAN.md and continue" (say it in Bangla).

## 7. End-of-session report (in Bangla, in chat)
- What is finished (milestone, task)
- Which tests passed
- What was pushed (branch, last commit)
- What is blocked, and why
- What Fahim has to do now (if anything)

## 8. PROGRESS.md template
```
# Progress
Current milestone: v0.1
Current branch: feat/v0.1-mouse

## v0.1 tasks
- [ ] (tasks copied from AGENT_PLAN.md §3 with their [mac]/[win]/[any] tags)

## Waiting for Fahim
## Blocked
## Next session (Windows|macOS)
## Notes
```
