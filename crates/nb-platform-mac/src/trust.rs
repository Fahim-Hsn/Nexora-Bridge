//! Whether macOS trusts the daemon with Accessibility, asked in a fresh child process.
//!
//! Inside a process macOS answers the question once and then keeps the answer:
//! `AXIsProcessTrusted` reaches tccd only the first time (checked in the unified log). The
//! cached answer is cleared by a notification that only a main-thread run loop receives,
//! and the daemon's main thread runs none. So a daemon that waits would never see the
//! switch go on, and one that runs would never see it go off. A child of the daemon has no
//! cache, and macOS judges it by the same entry, because it inherits the daemon's
//! responsible process.

use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::time::{Duration, Instant};

/// Set in the child's environment; [`answer_if_asked`] answers and exits.
const ASK: &str = "NB_ASK_ACCESSIBILITY";
/// Exit codes of the child that nothing else produces by accident.
const TRUSTED: i32 = 10;
const NOT_TRUSTED: i32 = 11;
/// How long the child may take before it is killed and counts as no answer.
const LIMIT: Duration = Duration::from_secs(1);
const POLL: Duration = Duration::from_millis(5);
/// Only the daemon's own binary answers; any other program (a test binary, for example)
/// would just run again, so it is asked in this process instead.
const DAEMON: &str = "nexora-bridge-daemon";

#[link(name = "ApplicationServices", kind = "framework")]
extern "C" {
    fn AXIsProcessTrusted() -> u8;
}

/// What the child said.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub(crate) enum Answer {
    Trusted,
    NotTrusted,
    /// Did not start, crashed, was killed, took too long, or said something else.
    None,
}

fn answer_of(code: Option<i32>) -> Answer {
    match code {
        Some(TRUSTED) => Answer::Trusted,
        Some(NOT_TRUSTED) => Answer::NotTrusted,
        _ => Answer::None,
    }
}

const UNKNOWN: u8 = 0;
const YES: u8 = 1;
const NO: u8 = 2;
/// The last clear answer, kept when the child gives none.
static LAST: AtomicU8 = AtomicU8::new(UNKNOWN);
static TOLD: AtomicBool = AtomicBool::new(false);

/// The first thing the daemon does: in the child that [`granted`] starts, answer and exit,
/// before arguments, logs, the Keychain or the network are touched.
pub fn answer_if_asked() {
    if std::env::var_os(ASK).is_some() {
        std::process::exit(if in_this_process() {
            TRUSTED
        } else {
            NOT_TRUSTED
        });
    }
}

/// The Accessibility switch itself. `CGPreflightPostEventAccess` asks for a different
/// service (kTCCServicePostEvent), which that switch does not grant.
fn in_this_process() -> bool {
    // SAFETY: takes no arguments, has no preconditions and only asks macOS.
    unsafe { AXIsProcessTrusted() != 0 }
}

/// Does macOS trust this program with Accessibility now? Takes a few milliseconds (a child
/// process), so never on the input path. Without an answer from the child, the last clear
/// answer stands.
pub fn granted() -> bool {
    let answer = ask_child();
    let last = match answer {
        Answer::Trusted => YES,
        Answer::NotTrusted => NO,
        Answer::None => {
            if !TOLD.swap(true, Ordering::Relaxed) {
                tracing::warn!("no answer about the Accessibility permission; the last one stands");
            }
            LAST.load(Ordering::Relaxed)
        }
    };
    LAST.store(last, Ordering::Relaxed);
    match last {
        YES => true,
        NO => false,
        // Never answered: only this process can tell, as a fresh one.
        _ => in_this_process(),
    }
}

fn ask_child() -> Answer {
    let Ok(exe) = std::env::current_exe() else {
        return Answer::None;
    };
    if exe.file_name().and_then(|n| n.to_str()) != Some(DAEMON) {
        return if in_this_process() {
            Answer::Trusted
        } else {
            Answer::NotTrusted
        };
    }
    let Ok(mut child) = Command::new(exe)
        .env(ASK, "1")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    else {
        return Answer::None;
    };
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return answer_of(status.code()),
            Ok(None) if start.elapsed() < LIMIT => std::thread::sleep(POLL),
            _ => {
                let _ = child.kill();
                // Always reaped, so that no zombie stays.
                let _ = child.wait();
                return Answer::None;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_two_codes_are_an_answer() {
        assert_eq!(answer_of(Some(TRUSTED)), Answer::Trusted);
        assert_eq!(answer_of(Some(NOT_TRUSTED)), Answer::NotTrusted);
        for code in [Some(0), Some(1), Some(101), Some(-1), None] {
            assert_eq!(answer_of(code), Answer::None);
        }
    }

    #[test]
    fn a_test_binary_is_asked_in_its_own_process() {
        assert_eq!(granted(), in_this_process());
    }
}
