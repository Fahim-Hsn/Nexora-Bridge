//! `config.toml`: port, hotkeys and key remapping. Every setting is optional.
//!
//! ```toml
//! port = 47200
//! # Each of these returns control to this machine.
//! return_hotkeys = ["Ctrl+Alt+Home", "Ctrl+Alt+Esc"]
//! # Largest text that the clipboard takes along, in MB. 0 turns the sync off.
//! clipboard_mb = 50
//!
//! # Key pressed on the other machine = key it becomes here. This section replaces the
//! # default, which swaps Ctrl with Win/Cmd. An empty section turns remapping off.
//! [remap]
//! LeftCtrl = "LeftCmd"
//! LeftCmd = "LeftCtrl"
//! ```

use std::collections::BTreeMap;
use std::path::PathBuf;

use anyhow::Context;
use serde::{Deserialize, Serialize};

const DIR: &str = "NexoraBridge";
pub const FILE: &str = "config.toml";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    pub port: u16,
    /// Never empty: this is the way out when something goes wrong.
    pub return_hotkeys: Vec<Hotkey>,
    pub remap: Remap,
    /// In bytes; 0 turns the clipboard sync off.
    pub clipboard_limit: usize,
}

impl Default for Config {
    fn default() -> Self {
        let ctrl_alt = |key| Hotkey {
            modifiers: vec![Modifier::Ctrl, Modifier::Alt],
            key,
        };
        Self {
            port: nb_net::DEFAULT_PORT,
            return_hotkeys: vec![ctrl_alt(0x4A), ctrl_alt(0x29)],
            remap: Remap::default(),
            clipboard_limit: 50 * MB,
        }
    }
}

const MB: usize = 1024 * 1024;

/// Every setting by name, the way `config.toml` and the UI write them (docs/IPC.md,
/// `config.get`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Settings {
    pub port: u16,
    pub return_hotkeys: Vec<String>,
    pub clipboard_mb: u16,
    pub remap: BTreeMap<String, String>,
}

/// The file as written, before names are looked up.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    port: Option<u16>,
    return_hotkeys: Option<Vec<String>>,
    clipboard_mb: Option<u16>,
    remap: Option<BTreeMap<String, String>>,
}

impl Config {
    /// Read the user's file, or use the defaults if there is none.
    pub fn load() -> anyhow::Result<Self> {
        let Some(path) = path() else {
            return Ok(Self::default());
        };
        Self::load_from(&path)
    }

    /// Read this file, or use the defaults if it does not exist.
    pub fn load_from(path: &std::path::Path) -> anyhow::Result<Self> {
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(e).with_context(|| format!("could not read {}", path.display())),
        };
        Self::parse(&text).with_context(|| format!("mistake in {}", path.display()))
    }

    pub fn parse(text: &str) -> anyhow::Result<Self> {
        let file: File = toml::from_str(text)?;
        let mut config = Self::default();
        if let Some(port) = file.port {
            anyhow::ensure!(port != 0, "port must not be 0");
            config.port = port;
        }
        if let Some(mb) = file.clipboard_mb {
            anyhow::ensure!(mb <= 1024, "clipboard_mb must not be more than 1024");
            config.clipboard_limit = usize::from(mb) * MB;
        }
        if let Some(hotkeys) = file.return_hotkeys {
            anyhow::ensure!(!hotkeys.is_empty(), "return_hotkeys must not be empty");
            config.return_hotkeys = hotkeys
                .iter()
                .map(|h| Hotkey::parse(h))
                .collect::<Result<_, _>>()?;
        }
        if let Some(pairs) = file.remap {
            let mut pairs = pairs
                .iter()
                .map(|(from, to)| Ok((key(from)?, key(to)?)))
                .collect::<anyhow::Result<Vec<_>>>()?;
            pairs.sort_unstable();
            // Win and Cmd are two names for one key.
            anyhow::ensure!(
                pairs.windows(2).all(|p| p[0].0 != p[1].0),
                "remap lists the same key twice"
            );
            config.remap = Remap(pairs);
        }
        Ok(config)
    }

    /// The settings by name; [`Config::parse`] reads them back unchanged.
    pub fn settings(&self) -> Settings {
        Settings {
            port: self.port,
            return_hotkeys: self.return_hotkeys.iter().map(Hotkey::to_text).collect(),
            clipboard_mb: (self.clipboard_limit / MB) as u16,
            remap: self
                .remap
                .0
                .iter()
                .map(|(from, to)| (key_name(*from), key_name(*to)))
                .collect(),
        }
    }
}

/// Write `text` to `path` through a temporary file, so a crash never leaves half a file.
pub fn write_file(path: &std::path::Path, text: &str) -> anyhow::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)
            .with_context(|| format!("could not create {}", dir.display()))?;
    }
    let part = path.with_extension("part");
    std::fs::write(&part, text).with_context(|| format!("could not write {}", part.display()))?;
    std::fs::rename(&part, path).with_context(|| format!("could not write {}", path.display()))
}

/// Where the file belongs on this OS.
pub fn path() -> Option<PathBuf> {
    Some(dir()?.join(FILE))
}

/// The folder for config.toml and peers.toml.
pub fn dir() -> Option<PathBuf> {
    let base = if cfg!(windows) {
        PathBuf::from(std::env::var_os("APPDATA")?)
    } else {
        let home = PathBuf::from(std::env::var_os("HOME")?);
        if cfg!(target_os = "macos") {
            home.join("Library/Application Support")
        } else {
            home.join(".config")
        }
    };
    Some(base.join(DIR))
}

/// A modifier in a hotkey. The left and the right key both count.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Modifier {
    Ctrl,
    Shift,
    Alt,
    /// Win or Cmd.
    Super,
}

impl Modifier {
    fn parse(name: &str) -> Option<Self> {
        Some(match name.to_ascii_lowercase().as_str() {
            "ctrl" => Self::Ctrl,
            "shift" => Self::Shift,
            "alt" | "option" => Self::Alt,
            "win" | "cmd" => Self::Super,
            _ => return None,
        })
    }

    fn name(self) -> &'static str {
        match self {
            Self::Ctrl => "Ctrl",
            Self::Shift => "Shift",
            Self::Alt => "Alt",
            Self::Super if cfg!(target_os = "macos") => "Cmd",
            Self::Super => "Win",
        }
    }

    /// HID codes of the left and the right key.
    fn keys(self) -> [u16; 2] {
        let left = match self {
            Self::Ctrl => 0xE0,
            Self::Shift => 0xE1,
            Self::Alt => 0xE2,
            Self::Super => 0xE3,
        };
        [left, left + 4]
    }
}

/// One key together with one or more modifiers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hotkey {
    modifiers: Vec<Modifier>,
    key: u16,
}

impl Hotkey {
    fn parse(text: &str) -> anyhow::Result<Self> {
        let mut parts: Vec<&str> = text.split('+').map(str::trim).collect();
        let name = parts.pop().unwrap_or_default();
        let modifiers = parts
            .iter()
            .map(|m| Modifier::parse(m).with_context(|| format!("unknown modifier {m:?}")))
            .collect::<anyhow::Result<Vec<_>>>()
            .with_context(|| format!("hotkey {text:?}"))?;
        // Without one, an ordinary key press would take control away.
        anyhow::ensure!(
            !modifiers.is_empty(),
            "hotkey {text:?} needs a modifier such as Ctrl"
        );
        let key = key(name).with_context(|| format!("hotkey {text:?}"))?;
        Ok(Self { modifiers, key })
    }

    /// The way it is written, such as "Ctrl+Alt+Home".
    pub fn to_text(&self) -> String {
        let mut parts: Vec<&str> = self.modifiers.iter().map(|m| m.name()).collect();
        let key = key_name(self.key);
        parts.push(&key);
        parts.join("+")
    }

    /// Does pressing `hid` complete the hotkey? `is_held` tells which other keys are down.
    pub fn is_completed_by(&self, hid: u16, is_held: impl Fn(u16) -> bool) -> bool {
        hid == self.key
            && self
                .modifiers
                .iter()
                .all(|m| m.keys().iter().any(|k| is_held(*k)))
    }
}

/// Which local key a key of the other machine becomes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Remap(Vec<(u16, u16)>);

impl Default for Remap {
    /// Swaps Ctrl with Win/Cmd, so that Ctrl+C on Windows is Cmd+C on a Mac and back.
    fn default() -> Self {
        Self(vec![(0xE0, 0xE3), (0xE3, 0xE0), (0xE4, 0xE7), (0xE7, 0xE4)])
    }
}

impl Remap {
    pub fn to_local(&self, hid: u16) -> u16 {
        self.0
            .iter()
            .find(|(from, _)| *from == hid)
            .map_or(hid, |(_, to)| *to)
    }
}

/// HID code of a key name. Upper and lower case are the same.
/// Key names other than letters, digits and F keys, in the spelling that is written back.
const NAMES: [&str; 28] = [
    "Enter",
    "Esc",
    "Backspace",
    "Tab",
    "Space",
    "CapsLock",
    "PrintScreen",
    "ScrollLock",
    "Pause",
    "Insert",
    "Home",
    "PageUp",
    "Delete",
    "End",
    "PageDown",
    "Right",
    "Left",
    "Down",
    "Up",
    "Menu",
    "LeftCtrl",
    "LeftShift",
    "LeftAlt",
    if cfg!(target_os = "macos") {
        "LeftCmd"
    } else {
        "LeftWin"
    },
    "RightCtrl",
    "RightShift",
    "RightAlt",
    if cfg!(target_os = "macos") {
        "RightCmd"
    } else {
        "RightWin"
    },
];

/// The name of a HID code that [`key`] accepts. Every code that `key` returns has one.
fn key_name(hid: u16) -> String {
    let letters = ('A'..='Z').map(String::from);
    let digits = ('0'..='9').map(String::from);
    let f_keys = (1..=20).map(|n| format!("F{n}"));
    let names = NAMES.iter().map(|n| n.to_string());
    letters
        .chain(digits)
        .chain(f_keys)
        .chain(names)
        .find(|name| lookup(&name.to_ascii_lowercase()) == Some(hid))
        .unwrap_or_else(|| format!("{hid:#04x}"))
}

fn key(name: &str) -> anyhow::Result<u16> {
    lookup(&name.to_ascii_lowercase()).with_context(|| format!("unknown key {name:?}"))
}

fn lookup(name: &str) -> Option<u16> {
    if let [c] = name.as_bytes() {
        return match c {
            b'a'..=b'z' => Some(0x04 + u16::from(c - b'a')),
            b'1'..=b'9' => Some(0x1E + u16::from(c - b'1')),
            b'0' => Some(0x27),
            _ => None,
        };
    }
    if let Some(n) = name.strip_prefix('f').and_then(|n| n.parse::<u16>().ok()) {
        return match n {
            1..=12 => Some(0x3A + n - 1),
            13..=20 => Some(0x68 + n - 13),
            _ => None,
        };
    }
    Some(match name {
        "enter" | "return" => 0x28,
        "esc" | "escape" => 0x29,
        "backspace" => 0x2A,
        "tab" => 0x2B,
        "space" => 0x2C,
        "capslock" => 0x39,
        "printscreen" => 0x46,
        "scrolllock" => 0x47,
        "pause" => 0x48,
        "insert" => 0x49,
        "home" => 0x4A,
        "pageup" => 0x4B,
        "delete" => 0x4C,
        "end" => 0x4D,
        "pagedown" => 0x4E,
        "right" => 0x4F,
        "left" => 0x50,
        "down" => 0x51,
        "up" => 0x52,
        "menu" => 0x65,
        "leftctrl" => 0xE0,
        "leftshift" => 0xE1,
        "leftalt" | "leftoption" => 0xE2,
        "leftwin" | "leftcmd" => 0xE3,
        "rightctrl" => 0xE4,
        "rightshift" => 0xE5,
        "rightalt" | "rightoption" => 0xE6,
        "rightwin" | "rightcmd" => 0xE7,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use nb_protocol::keymap::win_from_hid;

    fn error(text: &str) -> String {
        format!("{:#}", Config::parse(text).unwrap_err())
    }

    #[test]
    fn settings_by_name_read_back_unchanged() {
        let custom = r#"
            port = 5000
            return_hotkeys = ["Shift+Win+F13", "Ctrl+Alt+PageDown"]
            clipboard_mb = 0
            [remap]
            LeftAlt = "RightCmd"
            Q = "0"
        "#;
        for config in [Config::default(), Config::parse(custom).unwrap()] {
            let text = toml::to_string(&config.settings()).unwrap();
            assert_eq!(Config::parse(&text).unwrap(), config, "{text}");
        }
        let defaults = Config::default().settings();
        assert_eq!(defaults.return_hotkeys, ["Ctrl+Alt+Home", "Ctrl+Alt+Esc"]);
        assert_eq!(defaults.clipboard_mb, 50);
    }

    #[test]
    fn every_key_has_a_name() {
        for hid in 0..=0xFFu16 {
            let name = key_name(hid);
            if let Ok(back) = key(&name) {
                assert_eq!(back, hid, "{name}");
            }
        }
        for name in NAMES {
            assert_eq!(key_name(key(name).unwrap()), name);
        }
    }

    #[test]
    fn an_empty_file_means_the_defaults() {
        assert_eq!(Config::parse("").unwrap(), Config::default());
    }

    #[test]
    fn the_written_out_defaults_are_the_defaults() {
        let text = r#"
            port = 47200
            return_hotkeys = ["Ctrl+Alt+Home", "ctrl + alt + esc"]
            clipboard_mb = 50
            [remap]
            LeftCtrl = "LeftCmd"
            LeftWin = "LeftCtrl"
            RightCtrl = "RightWin"
            RightCmd = "RightCtrl"
        "#;
        assert_eq!(Config::parse(text).unwrap(), Config::default());
    }

    #[test]
    fn the_clipboard_can_be_limited_and_turned_off() {
        let limit = |text| Config::parse(text).unwrap().clipboard_limit;
        assert_eq!(limit("clipboard_mb = 2"), 2 * 1024 * 1024);
        assert_eq!(limit("clipboard_mb = 0"), 0);
        assert!(error("clipboard_mb = 5000").contains("clipboard_mb"));
    }

    #[test]
    fn hotkeys_need_every_modifier_from_either_side() {
        let h = Hotkey::parse("Ctrl+Alt+Home").unwrap();
        let done = |hid, held: &[u16]| h.is_completed_by(hid, |k| held.contains(&k));
        assert!(done(0x4A, &[0xE0, 0xE2]));
        assert!(done(0x4A, &[0xE4, 0xE2]));
        assert!(!done(0x4A, &[0xE0]));
        assert!(!done(0x29, &[0xE0, 0xE2]));
    }

    #[test]
    fn remapping_can_be_changed_and_turned_off() {
        let c = Config::parse("[remap]\nCapsLock = \"Esc\"").unwrap();
        assert_eq!(c.remap.to_local(0x39), 0x29);
        assert_eq!(c.remap.to_local(0xE0), 0xE0);
        assert_eq!(Config::default().remap.to_local(0xE0), 0xE3);
        let off = Config::parse("[remap]").unwrap().remap;
        assert!((0..0x100).all(|hid| off.to_local(hid) == hid));
    }

    #[test]
    fn mistakes_name_what_is_wrong() {
        assert!(error("prot = 1").contains("prot"));
        assert!(error("port = 99999").contains("port"));
        assert!(error("port = 0").contains("port"));
        assert!(error("return_hotkeys = []").contains("empty"));
        assert!(error("return_hotkeys = [\"Home\"]").contains("modifier"));
        assert!(error("return_hotkeys = [\"Ctrl+Hoem\"]").contains("Hoem"));
        assert!(error("return_hotkeys = [\"Strg+Home\"]").contains("Strg"));
        assert!(error("[remap]\nLeftCtrl = \"Banana\"").contains("Banana"));
        assert!(error("[remap]\nLeftWin = \"a\"\nLeftCmd = \"b\"").contains("twice"));
    }

    #[test]
    fn named_keys_exist_in_the_keymap() {
        for name in ["a", "z", "1", "0", "f1", "f12", "f13", "f20", "menu", "up"] {
            assert!(win_from_hid(key(name).unwrap()).is_some(), "{name}");
        }
        for name in ["", "f0", "f21", "é", "ctrl"] {
            assert!(key(name).is_err(), "{name:?}");
        }
    }
}
