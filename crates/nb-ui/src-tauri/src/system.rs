//! What the window asks the OS for itself: the settings page behind a one-click fix, and
//! showing an exported file. Only opening pages and folders; nothing is changed here.

use std::io;
use std::process::Command;

/// Open what a `diag` notification's `fix` names (docs/IPC.md).
pub fn run_fix(fix: &str) -> io::Result<()> {
    let mut command = match (fix, std::env::consts::OS) {
        ("open_accessibility_settings", "macos") => {
            open("x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility")
        }
        ("open_input_monitoring_settings", "macos") => {
            open("x-apple.systempreferences:com.apple.preference.security?Privacy_ListenEvent")
        }
        ("open_firewall_settings", "windows") => {
            let mut c = Command::new("control.exe");
            c.arg("firewall.cpl");
            c
        }
        ("open_network_settings", "windows") => {
            let mut c = Command::new("explorer.exe");
            c.arg("ms-settings:network-status");
            c
        }
        _ => {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                format!("{fix} is not available here"),
            ))
        }
    };
    command.spawn().map(drop)
}

/// Show a file in Finder or Explorer.
pub fn reveal(path: &str) -> io::Result<()> {
    let mut command = if cfg!(target_os = "macos") {
        let mut c = Command::new("open");
        c.arg("-R").arg(path);
        c
    } else if cfg!(windows) {
        let mut c = Command::new("explorer.exe");
        c.arg(format!("/select,{path}"));
        c
    } else {
        let parent = std::path::Path::new(path)
            .parent()
            .unwrap_or(std::path::Path::new("."));
        let mut c = Command::new("xdg-open");
        c.arg(parent);
        c
    };
    command.spawn().map(drop)
}

fn open(url: &str) -> Command {
    let mut c = Command::new("open");
    c.arg(url);
    c
}
