# Nexora Bridge — instructions for Claude Code

## Project
Software to control Windows ⇄ macOS over a LAN with one keyboard and mouse (a Barrier alternative).
Full design: `docs/ARCHITECTURE.md` — read the relevant section before starting work, and if something does not match it, tell me first.

## Workspace
| Crate | Job | Builds on |
|---|---|---|
| `nb-protocol` | Message types, encode/decode (`no_std`) | every OS |
| `nb-platform` | OS-independent traits | every OS |
| `nb-platform-win` | Hooks, Raw Input, SendInput | Windows only |
| `nb-platform-mac` | CGEventTap, CGEventPost | macOS only |
| `nb-net` | v0.1 UDP → v0.3 QUIC, pairing, mDNS | every OS |
| `nb-core` | Daemon (`nexora-bridge-daemon`): router, edge, state machine | every OS |
| (later) `nb-ui` | Tauri v2 UI | added in v0.6 |

## Rules (always)
- OS-dependent code goes only in `nb-platform-win` / `nb-platform-mac`; everything else is OS-independent.
- No allocation, locks or disk I/O on the hot path (capture → router → net → inject).
- A hook / event tap callback never blocks: it only sends to a channel and returns.
- Never log keystrokes — only count them.
- On disconnect or panic, release every held key/button (`ReleaseAll`).
- Every `unsafe` block gets a `// SAFETY:` comment with the reason.
- Before adding a dependency, write the reason in one line; avoid heavy crates.
- After every change run: `cargo fmt --all`, `cargo clippy --all-targets -- -D warnings`, `cargo test --all`.

## Language
- Everything pushed to GitHub is in English: code, comments, docs, commit messages, PRs. No Bangla in the repo, except test data that needs it.
- Talk to me in Bangla in chat.

## Git
- Each milestone has its own branch: `feat/v0.1-mouse`, `feat/v0.2-keyboard` …
- Commit after every working change, and `git push` right after every commit. No unpushed commits at the end of a session.
- Commit messages in English, Conventional Commits (`feat(protocol): ...`, `fix(win): ...`).
- No commit, PR or doc may contain `Co-Authored-By`, `Generated with Claude` or any other AI attribution. The author is only my git config.
- No direct push to `main`; open a PR at the end of a milestone, and I merge it once the gate passes.
- Detailed working rules: `docs/AGENT_PLAN.md`.

## This machine
- On Windows do not work on `nb-platform-mac`, and the other way round.
- On macOS I grant the Accessibility / Input Monitoring permissions myself — tell me when they are needed, do not try it yourself.

## Current milestone: v0.1 — one-way mouse
- Windows: `WH_MOUSE_LL` + Raw Input capture, switch at one edge (the Mac is on the left), grab.
- Net: plain UDP, IP from config/CLI argument.
- Mac: move + click with CGEventPost (including the click state for double-click).
- Gate: the mouse feels natural on the Mac; latency p99 < 10 ms; `Ctrl+Alt+Home` returns control.
