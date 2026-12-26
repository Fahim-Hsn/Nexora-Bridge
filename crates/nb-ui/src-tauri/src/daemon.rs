//! Starting and stopping the daemon from the window. It is a program of its own and keeps
//! running when the window quits; docs/ARCHITECTURE.md, "Architecture".

use std::io;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::ipc::Ipc;

/// A daemon that cannot work (the port is taken, a mistake in config.toml) ends within this.
const EARLY: Duration = Duration::from_millis(1500);
/// How long a daemon may take to let go of the port after it was told to stop.
const GOODBYE: Duration = Duration::from_secs(5);
const LOOK: Duration = Duration::from_millis(100);

/// One start, stop or restart at a time.
static BUSY: Mutex<()> = Mutex::new(());

/// Next to this program, also inside a macOS app bundle.
fn path() -> io::Result<PathBuf> {
    let name = format!("nexora-bridge-daemon{}", std::env::consts::EXE_SUFFIX);
    let path = std::env::current_exe()?.with_file_name(name);
    if path.is_file() {
        Ok(path)
    } else {
        Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("{} is missing", path.display()),
        ))
    }
}

fn spawn() -> io::Result<Child> {
    let mut command = Command::new(path()?);
    command
        .arg("--link")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // A group of its own, so that signals to the window do not reach it.
        command.process_group(0);
    }
    command.spawn()
}

/// The logon task that the Windows installer makes (windows/hooks.nsh). It gives the daemon
/// administrator rights, which the window does not have.
#[cfg(windows)]
mod task {
    use super::*;
    use std::os::windows::process::CommandExt;

    const NAME: &str = "Nexora Bridge";
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    /// The task scheduler and the daemon together take a little longer than the daemon alone.
    const START: Duration = Duration::from_secs(4);

    /// Is this the installed program, not a build folder? The installer leaves its uninstaller
    /// next to it.
    fn installed() -> bool {
        std::env::current_exe().is_ok_and(|exe| exe.with_file_name("uninstall.exe").is_file())
    }

    /// Start the daemon with the task. `None` if there is no task to start.
    pub fn start(ipc: &Ipc) -> Option<io::Result<()>> {
        if !installed() {
            return None;
        }
        let schtasks = PathBuf::from(std::env::var_os("SystemRoot")?).join("System32/schtasks.exe");
        let status = Command::new(schtasks)
            .args(["/run", "/tn", NAME])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .status();
        if !status.is_ok_and(|s| s.success()) {
            return None;
        }
        let end = Instant::now() + START;
        while !ipc.connected() {
            if Instant::now() > end {
                return Some(Err(io::Error::other(
                    "the daemon did not start; its log says why",
                )));
            }
            std::thread::sleep(LOOK);
        }
        Some(Ok(()))
    }
}

fn launch(ipc: &Ipc) -> io::Result<()> {
    #[cfg(windows)]
    if let Some(result) = task::start(ipc) {
        return result;
    }
    #[cfg(target_os = "macos")]
    if crate::launchd::ensure_installed()? {
        return crate::launchd::start(ipc);
    }
    settle(spawn()?, ipc)
}

/// What the logon task runs: the daemon without a console window. Waits for it and passes on
/// its exit code, so that the task starts it again after a crash.
#[cfg(windows)]
pub fn run() -> i32 {
    spawn()
        .and_then(|mut child| child.wait())
        .ok()
        .and_then(|status| status.code())
        .unwrap_or(1)
}

/// For the installer: stop the daemon that runs now, if any, and report whether that worked.
#[cfg(windows)]
pub fn stop_running() -> i32 {
    let ipc = Ipc::new();
    let (found, wait) = std::sync::mpsc::channel();
    let missing = found.clone();
    ipc.run(
        |_, _| {},
        move |up| {
            let _ = found.send(up);
        },
        move || {
            let _ = missing.send(false);
        },
    );
    match wait.recv() {
        Ok(true) => i32::from(stop(&ipc).is_err()),
        _ => 0,
    }
}

/// Wait for the daemon to answer. `Err` if it ended at once instead.
fn settle(mut child: Child, ipc: &Ipc) -> io::Result<()> {
    let end = Instant::now() + EARLY;
    while Instant::now() < end && !ipc.connected() {
        if let Some(status) = child.try_wait()? {
            return Err(io::Error::other(format!(
                "the daemon stopped at once ({status}); its log says why"
            )));
        }
        std::thread::sleep(LOOK);
    }
    // Collects the exit status when it ends; otherwise it would stay a zombie on macOS.
    std::thread::spawn(move || child.wait());
    Ok(())
}

/// Start the daemon, unless one runs already. Blocks for a moment.
pub fn start(ipc: &Ipc) -> io::Result<()> {
    let _one = BUSY.lock().unwrap_or_else(PoisonError::into_inner);
    if ipc.connected() {
        return Ok(());
    }
    launch(ipc)
}

/// Ask the daemon to stop: it gives control back and releases every held key first.
pub fn stop(ipc: &Ipc) -> io::Result<()> {
    let _one = BUSY.lock().unwrap_or_else(PoisonError::into_inner);
    tell_to_stop(ipc)
}

fn tell_to_stop(ipc: &Ipc) -> io::Result<()> {
    if !ipc.connected() {
        return Ok(());
    }
    ipc.call("daemon.stop", Value::Null).map_err(|e| {
        let why = e["message"].as_str().unwrap_or("no answer").to_string();
        io::Error::other(why)
    })?;
    let end = Instant::now() + GOODBYE;
    while ipc.connected() {
        if Instant::now() > end {
            return Err(io::Error::other("the daemon did not stop"));
        }
        std::thread::sleep(LOOK);
    }
    Ok(())
}

/// Stop it and start it again, for settings that need it. Also starts one if none runs.
pub fn restart(ipc: &Ipc) -> io::Result<()> {
    let _one = BUSY.lock().unwrap_or_else(PoisonError::into_inner);
    // Do not stop what could not be started again.
    path()?;
    tell_to_stop(ipc)?;
    // The old one closes the connection a moment before it lets go of its port.
    let end = Instant::now() + GOODBYE;
    loop {
        match launch(ipc) {
            Err(_) if Instant::now() < end => std::thread::sleep(LOOK),
            result => return result,
        }
    }
}
