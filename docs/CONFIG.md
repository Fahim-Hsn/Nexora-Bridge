# Configuration

`config.toml` is optional, and so is every setting in it. The daemon reads it when it starts, and does not start if there is a mistake in it.

| OS | Path |
|---|---|
| Windows | `%APPDATA%\NexoraBridge\config.toml` |
| macOS | `~/Library/Application Support/NexoraBridge/config.toml` |

These are the defaults:

```toml
# UDP port, the same on both computers. `--port` wins over this.
port = 47200

# Each of these returns control to this computer. At least one modifier is needed:
# Ctrl, Shift, Alt (Option) or Win (Cmd).
return_hotkeys = ["Ctrl+Alt+Home", "Ctrl+Alt+Esc"]

# Key pressed on the other computer = key it becomes on this one.
# This section replaces the default completely. An empty section turns remapping off.
[remap]
LeftCtrl = "LeftCmd"
LeftCmd = "LeftCtrl"
RightCtrl = "RightCmd"
RightCmd = "RightCtrl"
```

`return_hotkeys` applies to the keyboard of the computer with the file: it returns control to that computer, or ends the visit if that computer is being controlled. `remap` belongs on the computer that is controlled.

Key names, in upper or lower case:

- `A`–`Z`, `0`–`9`, `F1`–`F20`
- `Enter`, `Esc`, `Backspace`, `Tab`, `Space`, `CapsLock`, `PrintScreen`, `ScrollLock`, `Pause`, `Menu`
- `Insert`, `Delete`, `Home`, `End`, `PageUp`, `PageDown`, `Left`, `Right`, `Up`, `Down`
- `Ctrl`, `Shift`, `Alt` (`Option`) and `Win` (`Cmd`) with `Left` or `Right` in front, such as `LeftCtrl`
