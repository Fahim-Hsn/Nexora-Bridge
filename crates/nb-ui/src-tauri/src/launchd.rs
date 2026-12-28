//! The daemon as a macOS LaunchAgent: launchd starts it at login and starts it again after
//! a crash, but not after a clean stop. Only for the daemon inside NexoraBridge.app; a
//! development build keeps starting it as a child (see `daemon`).
//! docs/ARCHITECTURE.md, "Distribution"; docs/DECISIONS.md, 2026-12-27.

use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::ipc::Ipc;

pub const LABEL: &str = "com.nexora.bridge.daemon";

/// The app's bundle identifier, `identifier` in tauri.conf.json.
const APP_ID: &str = "dev.nexora.bridge";

extern "C" {
    fn getuid() -> u32;
}

/// The daemon of this app bundle: next to the window's executable, in
/// `NexoraBridge.app/Contents/MacOS`. `None` outside a bundle.
pub fn bundled_daemon() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let daemon = exe.with_file_name("nexora-bridge-daemon");
    (in_bundle(&exe) && daemon.is_file()).then_some(daemon)
}

fn in_bundle(exe: &Path) -> bool {
    let mut parts = exe.components().rev().skip(1);
    let macos = parts.next().is_some_and(|p| p.as_os_str() == "MacOS");
    let contents = parts.next().is_some_and(|p| p.as_os_str() == "Contents");
    let app = parts
        .next()
        .is_some_and(|p| p.as_os_str().to_string_lossy().ends_with(".app"));
    macos && contents && app
}

fn plist_path() -> io::Result<PathBuf> {
    let home = std::env::var_os("HOME")
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "HOME is not set"))?;
    Ok(PathBuf::from(home)
        .join("Library/LaunchAgents")
        .join(format!("{LABEL}.plist")))
}

/// `gui/<uid>/<label>`, the name launchctl uses for the agent.
fn target() -> String {
    // SAFETY: getuid has no preconditions and cannot fail.
    let uid = unsafe { getuid() };
    format!("gui/{uid}/{LABEL}")
}

/// The agent's description. `KeepAlive` with `SuccessfulExit = false`: a crash or a failed
/// start (exit code other than 0) is restarted, a stop from the window (exit code 0) is not.
///
/// `AssociatedBundleIdentifiers` makes the app the responsible code of the daemon: macOS
/// asks for the Local Network permission once for the app and keeps it with the app.
/// Without it, macOS judged the ad-hoc signed daemon by itself, did not ask, and refused
/// every packet with "No route to host" (Apple TN3179, docs/DECISIONS.md 2026-12-28).
pub fn plist(daemon: &Path) -> String {
    let daemon = xml_escape(&daemon.to_string_lossy());
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>{LABEL}</string>
    <key>AssociatedBundleIdentifiers</key>
    <array>
        <string>{APP_ID}</string>
    </array>
    <key>ProgramArguments</key>
    <array>
        <string>{daemon}</string>
        <string>--link</string>
    </array>
    <key>RunAtLoad</key>
    <true/>
    <key>KeepAlive</key>
    <dict>
        <key>SuccessfulExit</key>
        <false/>
    </dict>
    <key>ThrottleInterval</key>
    <integer>10</integer>
    <key>ProcessType</key>
    <string>Interactive</string>
    <key>StandardOutPath</key>
    <string>/dev/null</string>
    <key>StandardErrorPath</key>
    <string>/dev/null</string>
</dict>
</plist>
"#
    )
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// Write the agent for the bundled daemon and load it, unless that is done already. Moving
/// the app rewrites the path. Returns `false` outside a bundle, where nothing changes.
pub fn ensure_installed() -> io::Result<bool> {
    let Some(daemon) = bundled_daemon() else {
        return Ok(false);
    };
    let path = plist_path()?;
    let wanted = plist(&daemon);
    let changed = std::fs::read_to_string(&path).ok().as_deref() != Some(wanted.as_str());
    if changed {
        if loaded() {
            // The old path must go before the new one can be loaded under the same label.
            let _ = launchctl(&["bootout", &target()]);
            // launchctl returns before the job is gone, and a bootstrap until then fails.
            let end = Instant::now() + Duration::from_secs(5);
            while loaded() && Instant::now() < end {
                std::thread::sleep(Duration::from_millis(100));
            }
        }
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(&path, wanted)?;
    }
    if !loaded() {
        // SAFETY: as in `target`.
        let domain = format!("gui/{}", unsafe { getuid() });
        let path = path.to_string_lossy();
        // Can still fail for a moment after a bootout ("Input/output error").
        let mut tries = 0;
        while let Err(e) = launchctl(&["bootstrap", &domain, &path]) {
            tries += 1;
            if tries == 5 {
                return Err(e);
            }
            std::thread::sleep(Duration::from_millis(500));
        }
    }
    Ok(true)
}

/// Was the agent written for another place of the app, or by an older version? Then the
/// daemon that runs is not this bundle's, and only a restart through `ensure_installed`
/// fixes that.
pub fn outdated() -> bool {
    let Some(daemon) = bundled_daemon() else {
        return false;
    };
    plist_path().is_ok_and(|path| {
        std::fs::read_to_string(path).ok().as_deref() != Some(plist(&daemon).as_str())
    })
}

/// Is the agent known to launchd (running or not)?
pub fn loaded() -> bool {
    launchctl(&["print", &target()]).is_ok()
}

/// Start the agent's daemon now; nothing happens if it runs already.
fn kickstart() -> io::Result<()> {
    launchctl(&["kickstart", &target()])
}

/// Start the daemon through launchd and wait until it answers.
pub fn start(ipc: &Ipc) -> io::Result<()> {
    const WAIT: Duration = Duration::from_secs(5);
    const LOOK: Duration = Duration::from_millis(100);
    // A start can fail while the old daemon still lets go of its port; launchd would only
    // try again after its throttle interval, so ask once more.
    for _ in 0..2 {
        kickstart()?;
        let end = Instant::now() + WAIT;
        while Instant::now() < end {
            if ipc.connected() {
                return Ok(());
            }
            std::thread::sleep(LOOK);
        }
    }
    Err(io::Error::other(
        "the daemon did not start; its log says why",
    ))
}

fn launchctl(args: &[&str]) -> io::Result<()> {
    let status = Command::new("/bin/launchctl")
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()?;
    if status.success() {
        Ok(())
    } else {
        Err(io::Error::other(format!(
            "launchctl {} failed ({status})",
            args[0]
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_executable_of_an_app_bundle_counts() {
        let app = Path::new("/Applications/Nexora Bridge.app/Contents/MacOS/nexora-bridge");
        assert!(in_bundle(app));
        assert!(!in_bundle(Path::new(
            "/repo/src-tauri/target/debug/nexora-bridge"
        )));
        assert!(!in_bundle(Path::new("/x/Contents/MacOS/nexora-bridge")));
    }

    #[test]
    fn the_plist_runs_the_daemon_and_keeps_only_crashes_alive() {
        let text = plist(Path::new(
            "/Applications/A & B.app/Contents/MacOS/nexora-bridge-daemon",
        ));
        assert!(text.contains(
            "<string>/Applications/A &amp; B.app/Contents/MacOS/nexora-bridge-daemon</string>"
        ));
        assert!(text.contains("<string>--link</string>"));
        assert!(text.contains("<key>SuccessfulExit</key>\n        <false/>"));
        assert!(text.contains(&format!("<string>{LABEL}</string>")));
        assert!(text.contains(&format!(
            "<key>AssociatedBundleIdentifiers</key>\n    <array>\n        <string>{APP_ID}</string>"
        )));
    }

    #[test]
    fn the_app_id_is_the_bundle_identifier() {
        let conf = include_str!("../tauri.conf.json");
        assert!(conf.contains(&format!("\"identifier\": \"{APP_ID}\"")));
    }

    #[test]
    fn the_plist_is_valid_for_plutil() {
        let dir = std::env::temp_dir().join(format!("nb-plist-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("agent.plist");
        std::fs::write(
            &file,
            plist(Path::new("/A.app/Contents/MacOS/nexora-bridge-daemon")),
        )
        .unwrap();
        let ok = Command::new("/usr/bin/plutil")
            .arg("-lint")
            .arg(&file)
            .stdout(Stdio::null())
            .status()
            .unwrap()
            .success();
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(ok);
    }
}
