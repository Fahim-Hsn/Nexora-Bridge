# Nexora Bridge

[![CI](https://github.com/Fahim-Hsn/Nexora-Bridge/actions/workflows/ci.yml/badge.svg)](https://github.com/Fahim-Hsn/Nexora-Bridge/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-2DE2C4.svg)](LICENSE)

One keyboard and one mouse for a Windows PC and a Mac on the same network. Move the cursor over the edge of one screen and it goes on on the other. Written in Rust, with low latency and low memory use, and it tells you the cause when something goes wrong.

<p>
  <img src="docs/ui/bridge-dark.png" width="250" alt="The Bridge page: the Mac controls the PC, with the round trip of the last 60 seconds">
  <img src="docs/ui/layout-dark.png" width="250" alt="The Layout page: the other computer placed next to this one">
  <img src="docs/ui/health-dark.png" width="250" alt="The Health page: a list of checks, one of them failed, with a button to fix it">
</p>

> **Status:** version 1.0 is in beta. There is no public release yet, and the installers are not signed, so both systems warn about them. The beta is on the branch [`feat/v1.0-release`](https://github.com/Fahim-Hsn/Nexora-Bridge/tree/feat/v1.0-release); `main` still has version 0.6.

**Contents:** [Features](#features) · [Requirements](#requirements) · [Install](#install) · [Use](#use) · [Settings](#settings) · [Security and privacy](#security-and-privacy) · [Troubleshooting](#troubleshooting) · [Limits](#limits) · [Uninstall](#uninstall) · [How it works](#how-it-works) · [Build from source](#build-from-source) · [Documentation](#documentation)

## Features

- **One cursor for both computers.** Every mouse, trackpad and keyboard works where the cursor is; the other screen hides its own.
- **Both directions.** Neither computer is the server. Use the PC's mouse on the Mac or the Mac's trackpad on the PC.
- **Free layout.** The other computer can be on the left, right, above or below, also shifted along the edge.
- **Shared clipboard.** Text and images you copy cross with the cursor. Entries that a password manager marks as secret stay where they are.
- **Shortcuts feel native.** Ctrl and Cmd swap between the two systems, so copy and paste keep their place. You can change this.
- **Encrypted.** Only computers you paired by comparing a 6-digit code can connect.
- **Connects by itself** after sleep, a restart, a Wi-Fi drop or a new IP address.
- **No stuck keys.** If the connection is lost, held keys and buttons are released, and each computer gets its own mouse and keyboard back.
- **Health check** that tests the usual causes of trouble and offers a fix.

## Requirements

| | |
| --- | --- |
| Windows | 10 or 11, 64-bit |
| macOS | 12 or later, Apple silicon or Intel |
| Network | Both computers on the same local network, by cable or Wi-Fi. It does not work over the internet |
| Version | The same version on both computers |

Quit Barrier, Synergy, Input Leap or Deskflow first. Two such programs fight over the mouse.

## Install

Install it on both computers. The installers will be on the [Releases](https://github.com/Fahim-Hsn/Nexora-Bridge/releases) page once version 1.0 is out; until then you can [build it yourself](#build-from-source).

| File | For |
| --- | --- |
| `Nexora.Bridge_1.0.0_x64-setup.exe` | Windows |
| `Nexora.Bridge_1.0.0_aarch64.dmg` | Mac with Apple silicon |
| `Nexora.Bridge_1.0.0_x64.dmg` | Mac with an Intel processor |
| `SHA256SUMS.txt` | Checksums of the three files |

### Windows

1. Run the setup file. If SmartScreen stops it, choose **More info**, then **Run anyway**.
2. Allow the administrator prompt. The installer copies the program to Program Files, starts the bridge whenever you sign in, and lets the other computer through the firewall on **private** networks.
3. Windows treats many home networks as public. Check **Settings → Network & internet → your connection** and choose **Private network** at home.

### macOS

1. Open the `.dmg` and drag **Nexora Bridge** to Applications. Keep only one copy of the app.
2. macOS refuses an unsigned app the first time: right-click it, choose **Open**, then **Open** again. On a recent macOS, go to **System Settings → Privacy & Security** and press **Open Anyway** instead.
3. Open it. It starts the bridge, and from then on starts it whenever you log in.
4. macOS asks for two permissions:

| Permission | For | Why |
| --- | --- | --- |
| **Accessibility** | `nexora-bridge-daemon` | To read and move the mouse and keyboard. The window shows the steps and goes on by itself once it is on |
| **Local Network** | **Nexora Bridge** | To find and reach the other computer. Press **Allow** |

Both are in **System Settings → Privacy & Security** if you missed the question. After changing Local Network, press **Restart** in the window.

### Updating

Update both computers. On Windows run the new setup file; it replaces the old version and keeps your settings and the pairing.

On the Mac, as long as the app is not signed, macOS treats each version as a new program:

1. Press **Stop** in the window and quit the app.
2. Replace the app in Applications and open it.
3. When the window asks for Accessibility, remove the old `nexora-bridge-daemon` entry from the list and turn on the new one.

> **Always press Stop before you turn off Accessibility or remove its entry.** Taking the permission away from a running bridge may freeze the Mac.

## Use

1. Open Nexora Bridge on both computers. On the **Devices** page press **Pair** next to the other computer. If it is not in the list, enter its address and press **Pair by address**.
2. Both show a 6-digit code. If the codes are the same, confirm on both. You do this only once.
3. On the **Layout** page, drag the other computer to where it really stands.
4. Move the cursor over that edge.

To come back, move the cursor back over the edge, or press a return hotkey on the keyboard of the computer you want it on:

| Keyboard | Hotkey |
| --- | --- |
| Windows | `Ctrl+Alt+Home` or `Ctrl+Alt+Esc` |
| Mac | `Ctrl+Option+Esc` |

The pages of the window:

| Page | What it is for |
| --- | --- |
| **Bridge** | Who controls whom, the round trip time, **Keep the cursor here** |
| **Devices** | Pair and forget computers |
| **Layout** | Where the other computer stands |
| **Keys** | Return hotkeys, modifier keys, clipboard size |
| **Health** | Checks, and a support bundle to export |

Closing the window leaves the bridge running. The tray icon has **Stop the bridge**.

## Settings

Most settings are in the window. They are kept in `config.toml`, which you can also edit by hand; changes count within a second.

| System | Folder with settings and logs |
| --- | --- |
| Windows | `%APPDATA%\NexoraBridge` |
| macOS | `~/Library/Application Support/NexoraBridge` |

All settings, key names and files are described in [docs/CONFIG.md](https://github.com/Fahim-Hsn/Nexora-Bridge/blob/feat/v1.0-release/docs/CONFIG.md).

## Security and privacy

- All traffic between the computers is encrypted with TLS 1.3 over QUIC and stays in your local network. There is no account, no cloud service and no telemetry.
- Each computer has its own key pair. Pairing shows a code made from both keys and the connection on both screens; if someone sits in between, the codes differ. Afterwards only the paired key is accepted.
- The private key is kept in the Keychain on the Mac and protected with DPAPI on Windows.
- **What you type is never logged**, only how many events there were. Clipboard entries are logged with their kind and size, not their content.
- A support bundle holds logs and settings, including the names of your computers and their addresses in your home network. Look at it before you share it.
- On Windows the bridge runs with administrator rights, because otherwise it could not control windows that have them.

Ports: UDP 47200 for the connection and UDP 47201 for pairing. Both follow the `port` setting.

## Troubleshooting

Start with the **Health** page. It checks the usual causes and can export a support bundle.

| What you see | What to do |
| --- | --- |
| The computers do not find each other | Same network on both, no guest Wi-Fi, no VPN. On Windows set the network to Private. On the Mac turn on **Nexora Bridge** under Privacy & Security → Local Network and press **Restart** |
| It worked before an update | Update both computers; different versions may not connect |
| After an update of the Mac, its trackpad no longer reaches the other computer | Turn **Nexora Bridge** off and on again under Privacy & Security → Local Network, then press **Restart** |
| The cursor does not cross | On the Layout page the two edges must touch where you cross. Check that **Keep the cursor here** is off |
| The mouse jumps or gets stuck at the edge | Quit Barrier, Synergy, Input Leap or Deskflow |
| The link is lost for a few seconds now and then | Often the Wi-Fi: the bridge connects again by itself. A cable or a router closer by helps |
| The Mac window says "One permission first" | Turn on `nexora-bridge-daemon` under Privacy & Security → Accessibility |
| The bridge is not running | Press **Start** in the window. If it stops again, the newest file in the `logs` folder says why |
| The mouse does not come back | Press the return hotkey. If that does not help, turn off the network of one computer: each gets its own mouse back after about 3 seconds |

Still stuck? [Open an issue](https://github.com/Fahim-Hsn/Nexora-Bridge/issues) with what you did, what happened and when, and the versions of both systems.

## Limits

- Files do not cross with the clipboard yet, only text and images.
- The Windows sign-in screen and administrator prompts (UAC) cannot be controlled from the other computer.
- Several monitors on one computer are supported, but so far only tested with simulated displays.
- It links one PC and one Mac at a time. Linux is not supported.

## Uninstall

- **Windows:** **Settings → Apps → Nexora Bridge**. This also removes the autostart and the firewall rule.
- **macOS:** press **Stop** first, then follow [packaging/macos/README.md](https://github.com/Fahim-Hsn/Nexora-Bridge/blob/feat/v1.0-release/packaging/macos/README.md#removing-it).

## How it works

Both computers run the same program in two parts: a small daemon that always runs, and the window, which you open when you need it.

```text
 computer with the mouse you move            computer where the cursor is
┌──────────────────────────────┐            ┌──────────────────────────────┐
│ capture → router ────────────┼── QUIC ───►┼─ receiver → inject           │
│ (hooks / event tap)          │  TLS 1.3   │ (SendInput / CGEventPost)    │
└──────────────────────────────┘            └──────────────────────────────┘
```

Each computer has both halves, so either one can take control. Mouse movement goes as datagrams, where an old one may be dropped; keys, buttons and control messages go over a reliable stream. The path from capture to injection takes no locks, does no disk access and allocates nothing.

| Part | Job |
| --- | --- |
| [`nb-protocol`](crates/nb-protocol) | Message types, encoding, key tables (`no_std`) |
| [`nb-platform`](crates/nb-platform) | Traits that hide the operating system |
| [`nb-platform-win`](crates/nb-platform-win) | Windows: hooks, SendInput, clipboard, DPAPI |
| [`nb-platform-mac`](crates/nb-platform-mac) | macOS: event tap, CGEventPost, pasteboard, Keychain |
| [`nb-net`](crates/nb-net) | QUIC, pairing, finding computers with mDNS |
| [`nb-core`](crates/nb-core) | The daemon: router, edges, sessions, settings, IPC |
| [`nb-ui`](crates/nb-ui) | The window: Tauri v2 and Svelte 5 |
| [`tools`](tools) | `fake-sender` and `latency-bench` for testing on one computer |

## Build from source

You need the stable [Rust](https://rustup.rs) toolchain. The window also needs [Node.js](https://nodejs.org) 22 and the [Tauri prerequisites](https://v2.tauri.app/start/prerequisites/) of your system.

```sh
git clone -b feat/v1.0-release https://github.com/Fahim-Hsn/Nexora-Bridge.git
cd Nexora-Bridge
cargo build --release -p nb-core      # the daemon: target/release/nexora-bridge-daemon
```

**Checks.** CI runs the same ones on Windows, macOS and Linux:

```sh
cargo fmt --all
cargo clippy --all-targets -- -D warnings
cargo test --all
```

**The window:**

```sh
cd crates/nb-ui
npm ci
npm run check
npm run build
```

**Installers.** On a Mac run `packaging/macos/build-app.sh`, which makes the app and the `.dmg`. For Windows follow the steps of the `windows` job in [release.yml](https://github.com/Fahim-Hsn/Nexora-Bridge/blob/feat/v1.0-release/.github/workflows/release.yml). A tag such as `v1.0.0` builds all installers and makes a draft release.

## Documentation

| | |
| --- | --- |
| [CONFIG.md](https://github.com/Fahim-Hsn/Nexora-Bridge/blob/feat/v1.0-release/docs/CONFIG.md) | All settings, files and logs |
| [BETA.md](https://github.com/Fahim-Hsn/Nexora-Bridge/blob/feat/v1.0-release/docs/BETA.md) | Guide for beta testers |
| [ARCHITECTURE.md](https://github.com/Fahim-Hsn/Nexora-Bridge/blob/feat/v1.0-release/docs/ARCHITECTURE.md) | The design |
| [DECISIONS.md](https://github.com/Fahim-Hsn/Nexora-Bridge/blob/feat/v1.0-release/docs/DECISIONS.md) | Where the program differs from the design, and why |
| [IPC.md](https://github.com/Fahim-Hsn/Nexora-Bridge/blob/feat/v1.0-release/docs/IPC.md) | How the window talks to the daemon |
| [packaging/macos](https://github.com/Fahim-Hsn/Nexora-Bridge/blob/feat/v1.0-release/packaging/macos/README.md) | The Mac app, its permissions, signing |

## License

[MIT](LICENSE) © 2026 Fahim Hossain. A [Nexora Lab](https://github.com/Fahim-Hsn) project.
