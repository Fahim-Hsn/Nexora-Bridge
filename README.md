# Nexora Bridge

One keyboard and one mouse for a Windows PC and a Mac on the same network. Move the cursor over the edge of one screen and it goes on on the other. Written in Rust, with low latency and low memory use, and it tells you the cause when something goes wrong.

<img src="docs/ui/layout-dark.png" width="260" alt="The Layout page: the other computer placed next to this one">

- One cursor for both computers. Every mouse, trackpad and keyboard works where the cursor is; the other screen hides its own.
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

### macOS 12 or later

1. Open `Nexora Bridge_1.0.0_aarch64.dmg` (Apple silicon) or `_x64.dmg` (Intel) and drag **Nexora Bridge** to Applications.
2. The app is not signed yet, so macOS refuses it the first time: right-click it, choose **Open**, then **Open** again. On a recent macOS, go to **System Settings → Privacy & Security** and press **Open Anyway** instead.
3. Open it. It starts the bridge and from then on starts it whenever you log in.
4. macOS asks for **Accessibility** for `nexora-bridge-daemon`. Turn it on in **System Settings → Privacy & Security → Accessibility**; the window shows the steps and goes on by itself. After each update the window asks again: wait until it does, then remove the old entry and allow the new one (this stops once the app is signed).
5. macOS asks whether **Nexora Bridge** may find devices on your local network: press **Allow**. Without it the computers do not find each other. If you missed the question, turn **Nexora Bridge** on in **System Settings → Privacy & Security → Local Network**, then press **Restart** in the window. After an update the switch may be on and still not work: turn it off and on again, then press **Restart**. Keep only one copy of the app.

## Use

1. Open Nexora Bridge on both computers. On the **Devices** page of each, press **Pair** next to the other computer.
2. Both show a 6-digit code. If the codes are the same, confirm on both.
3. On the **Layout** page, drag the other computer to where it really stands.
4. Move the cursor over that edge. To come back, move it back over the edge, or press `Ctrl+Alt+Home` or `Ctrl+Alt+Esc` (`Ctrl+Option+Esc` on the Mac): the cursor comes to the computer whose keyboard you press.

Closing the window leaves the bridge running. The tray icon has **Stop the bridge**. More settings: [docs/CONFIG.md](docs/CONFIG.md).

## When something does not work

The **Health** page checks the usual causes and can export a support bundle. It holds logs and settings, never what you typed.

| What you see | What to do |
| --- | --- |
| The computers do not find each other | Same network on both, no guest Wi-Fi, no VPN. On Windows set the network to Private. On the Mac turn on **Nexora Bridge** under Privacy & Security → Local Network and press **Restart** |
| It worked before an update | Update both computers; different versions may not connect |
| After an update of the Mac, its trackpad no longer reaches the other computer | Turn **Nexora Bridge** off and on again under Privacy & Security → Local Network, then press **Restart** |
| The cursor does not cross | On the Layout page the two edges must touch where you cross |
| The mouse jumps or gets stuck at the edge | Quit Barrier, Synergy, Input Leap or Deskflow |
| The Mac window says "One permission first" | Turn on `nexora-bridge-daemon` under Privacy & Security → Accessibility |
| You want to turn Accessibility off on the Mac, or remove the entry from the list | Press **Stop** in the window first. Taking the permission away while the bridge runs may freeze the Mac |
| The bridge is not running | Press **Start** in the window; if it stops again, the log says why: `%APPDATA%\NexoraBridge\logs` on Windows, `~/Library/Application Support/NexoraBridge/logs` on the Mac |

To remove it from Windows, use **Settings → Apps**. That also removes the autostart and the firewall rule. On the Mac, see [packaging/macos/README.md](packaging/macos/README.md#removing-it).

## Build

`cargo build` · `cargo test --all` · the window: [crates/nb-ui](crates/nb-ui) · design: [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md)

A [Nexora Lab](https://github.com/Fahim-Hsn) project.
