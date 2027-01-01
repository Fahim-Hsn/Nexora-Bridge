# Configuration

`config.toml` is optional, and so is every setting in it. The daemon reads it when it starts, and does not start if there is a mistake in it. While it runs, it notices changes within a second and uses them at once; only a new `port` waits for a restart. A mistake made then is logged, and the settings stay as they were.

| OS | Path |
|---|---|
| Windows | `%APPDATA%\NexoraBridge\config.toml` |
| macOS | `~/Library/Application Support/NexoraBridge/config.toml` |

These are the defaults:

```toml
# UDP port, the same on both computers. `--port` wins over this. Pairing uses the next one.
port = 47200

# Each of these returns control to this computer. At least one modifier is needed:
# Ctrl, Shift, Alt (Option) or Win (Cmd).
return_hotkeys = ["Ctrl+Alt+Home", "Ctrl+Alt+Esc"]

# Largest text or image that the clipboard takes along to the other computer, in MB (at most 1024).
# 0 turns the clipboard sync off.
clipboard_mb = 50

# Key pressed on the other computer = key it becomes on this one.
# This section replaces the default completely. An empty section turns remapping off.
[remap]
LeftCtrl = "LeftCmd"
LeftCmd = "LeftCtrl"
RightCtrl = "RightCmd"
RightCmd = "RightCtrl"
```

`return_hotkeys` applies to the keyboard of the computer with the file: it returns control to that computer, or ends the visit if that computer is being controlled. `remap` belongs on the computer that is controlled.

The clipboard goes along when control moves to the other computer, in both directions: text, or an image if there is no text. What a password manager marks as secret is not sent.

Key names, in upper or lower case:

- `A`–`Z`, `0`–`9`, `F1`–`F20`
- `Enter`, `Esc`, `Backspace`, `Tab`, `Space`, `CapsLock`, `PrintScreen`, `ScrollLock`, `Pause`, `Menu`
- `Insert`, `Delete`, `Home`, `End`, `PageUp`, `PageDown`, `Left`, `Right`, `Up`, `Down`
- `Ctrl`, `Shift`, `Alt` (`Option`) and `Win` (`Cmd`) with `Left` or `Right` in front, such as `LeftCtrl`

## peers.toml

The computers this one is paired with. It sits next to `config.toml` and is written by `--pair`; you only edit it to forget a computer, by deleting its entry.

```toml
[[peer]]
id = "b6aef90cc75c68ebe94bc25d326b7906"  # the device ID, for reading only
key = "…64 hex digits…"                   # its public key: this is what is checked
addr = "192.168.0.100"                    # where it was last seen
```

To pair, stop the daemon on both computers, then at the same time run `nexora-bridge-daemon --pair <the other computer's IP>` on each. Both show a 6-digit code; if the codes are the same, answer `y` on both. `--link`, `--peer` and `--listen --allow` then accept only paired computers. `--link` and `--peer` need no IP afterwards: the paired computer is found on the network by its device ID (mDNS), and its last address is kept in `peers.toml` for networks where mDNS does not work. With several paired computers, give the IP of the one you mean. `--listen` without `--allow` (this computer only) needs no pairing, so `fake-sender` and `latency-bench` work without it.

The device's own private key is not in this folder: on macOS it is in the login Keychain (service "NexoraBridge"), on Windows in `%APPDATA%\NexoraBridge\device-key.dpapi`.

## Logs

The daemon writes its log to the terminal and to the `logs` folder next to `config.toml`, one file per day (UTC), such as `nexora-bridge.2026-12-25.001.log`. Files are kept for 7 days and take at most 20 MB together. After a crash or an error that stops the daemon, a file with `crash` in its name holds the last 5000 events. Keys are never logged. For more detail set the environment variable `RUST_LOG=debug`.
