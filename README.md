# Nexora Bridge

One keyboard and one mouse for a Windows PC and a Mac on the same network. Move the cursor over the edge of one screen and it goes on on the other. Written in Rust, with low latency and low memory use, and it tells you the cause when something goes wrong.

<img src="docs/ui/layout-dark.png" width="260" alt="The Layout page: the other computer placed next to this one">

- Works in both directions: either computer can control the other.
- The other computer can be on the left, right, above or below, also shifted along the edge.
- Text and images you copy cross with the cursor.
- Encrypted. Only computers you paired by comparing a 6-digit code can connect.

> Version 1.0 is in testing. The installers are not signed yet, so both systems warn about them.

## Install

Install it on both computers, in the same version. Both must be on the same network.

### Windows 10 or 11

1. Run `Nexora Bridge_1.0.0_x64-setup.exe`. If SmartScreen stops it, choose **More info**, then **Run anyway**.
2. Allow the administrator prompt. The installer copies the program to Program Files, starts the bridge whenever you sign in, and lets the other computer through the firewall on **private** networks.
3. Windows treats many home networks as public. Check **Settings → Network & internet → your connection** and choose **Private network** at home.

### macOS

Not written yet.

## Use

1. Open Nexora Bridge on both computers. On the **Devices** page of each, press **Pair** next to the other computer.
2. Both show a 6-digit code. If the codes are the same, confirm on both.
3. On the **Layout** page, drag the other computer to where it really stands.
4. Move the cursor over that edge. To come back, move it back over the edge, or press `Ctrl+Alt+Home` or `Ctrl+Alt+Esc` (`Ctrl+Option+Esc` on the Mac).

Closing the window leaves the bridge running. The tray icon has **Stop the bridge**. More settings: [docs/CONFIG.md](docs/CONFIG.md).

## When something does not work

The **Health** page checks the usual causes and can export a support bundle. It holds logs and settings, never what you typed.

| What you see | What to do |
| --- | --- |
| The computers do not find each other | Same network on both, no guest Wi-Fi, no VPN. On Windows set the network to Private |
| It worked before an update | Update both computers; different versions may not connect |
| The cursor does not cross | On the Layout page the two edges must touch where you cross |
| The mouse jumps or gets stuck at the edge | Quit Barrier, Synergy, Input Leap or Deskflow |
| The bridge is not running | Press **Start** in the window; if it stops again, the log says why: `%APPDATA%\NexoraBridge\logs` on Windows, `~/Library/Application Support/NexoraBridge/logs` on the Mac |

To remove it from Windows, use **Settings → Apps**. That also removes the autostart and the firewall rule.

## Build

`cargo build` · `cargo test --all` · the window: [crates/nb-ui](crates/nb-ui) · design: [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md)

A [Nexora Lab](https://github.com/Fahim-Hsn) project.
