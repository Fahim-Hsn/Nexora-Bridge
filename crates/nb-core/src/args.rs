//! Command line. Two modes do not justify an argument parsing crate.

use std::net::{IpAddr, Ipv4Addr};

pub const USAGE: &str = "\
Usage:
  nexora-bridge-daemon --pair <ip> [--port <n>]
      Pair with the computer at <ip>, once. Run it on both computers at the same time,
      check that both show the same 6-digit code, and confirm on both. Stop the daemon
      first; pairing uses its port.
  nexora-bridge-daemon --link [<ip>] [--port <n>]
      Share mouse and keyboard with the paired computer, in both directions. Run it on
      both computers. The Mac is on the left of the Windows PC. The paired computer is
      found on the local network by itself; <ip> is only needed when there are several,
      or when the network does not let it be found (then it is tried at <ip>).
      127.0.0.1 tests on this computer alone, without pairing.
      Ctrl+Alt+Home or Ctrl+Alt+Esc returns control, unless config.toml says otherwise.
  nexora-bridge-daemon --listen [--allow <ip>] [--port <n>] [--dry-run]
      Only be controlled. Accepts input from <ip> only (default: this computer, which
      needs no pairing). --dry-run receives input without injecting it.
  nexora-bridge-daemon --peer [<ip>] [--port <n>]
      Only control the paired computer. <ip> as for --link.
  nexora-bridge-daemon --dry-run
      Show what is captured on this computer without sending it. Keys are only counted.

The default port is 47200 (UDP). Everything is encrypted (QUIC); --link, --peer and
--listen --allow only talk to a paired computer.
Port, hotkeys and key remapping can be set in config.toml, see docs/CONFIG.md.";

#[derive(Debug, PartialEq, Eq)]
pub struct Args {
    pub mode: Mode,
    /// `None` means the one from the config file.
    pub port: Option<u16>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Mode {
    /// Pair with the computer at this address.
    Pair(IpAddr),
    /// Control the peer and be controlled by it. `None`: the paired computer.
    Link(Option<IpAddr>),
    Listen {
        allow: IpAddr,
        dry_run: bool,
    },
    Peer(Option<IpAddr>),
    /// Capture and print, without a peer.
    CaptureDryRun,
}

/// `Ok(None)` means the user asked for help.
pub fn parse(args: impl IntoIterator<Item = String>) -> Result<Option<Args>, String> {
    let mut args = args.into_iter().peekable();
    let (mut listen, mut dry_run) = (false, false);
    let (mut allow, mut peer, mut link, mut pair) = (None, None, None, None);
    let mut port = None;
    while let Some(arg) = args.next() {
        let mut value = || args.next().ok_or(format!("{arg} needs a value"));
        match arg.as_str() {
            "--listen" => listen = true,
            "--dry-run" => dry_run = true,
            "--allow" => allow = Some(ip(&value()?)?),
            "--peer" => peer = Some(optional_ip(&mut args)?),
            "--link" => link = Some(optional_ip(&mut args)?),
            "--pair" => pair = Some(ip(&value()?)?),
            "--port" => {
                let v = value()?;
                port = Some(v.parse().map_err(|_| format!("not a port: {v}"))?);
            }
            "--help" | "-h" => return Ok(None),
            _ => return Err(format!("unknown argument: {arg}")),
        }
    }
    if let Some(ip) = pair {
        if listen || dry_run || peer.is_some() || allow.is_some() || link.is_some() {
            return Err("--pair only takes --port".into());
        }
        return Ok(Some(Args {
            mode: Mode::Pair(ip),
            port,
        }));
    }
    if let Some(ip) = link {
        if listen || dry_run || peer.is_some() || allow.is_some() {
            return Err("--link only takes --port".into());
        }
        let mode = Mode::Link(ip);
        return Ok(Some(Args { mode, port }));
    }
    let mode = match (listen, peer) {
        (true, None) => Mode::Listen {
            allow: allow.unwrap_or(Ipv4Addr::LOCALHOST.into()),
            dry_run,
        },
        (false, Some(_)) if allow.is_some() || dry_run => {
            return Err("--peer does not take --allow or --dry-run".into());
        }
        (false, Some(peer)) => Mode::Peer(peer),
        (false, None) if dry_run && allow.is_none() => Mode::CaptureDryRun,
        _ => return Err("choose --link, --listen or --peer".into()),
    };
    Ok(Some(Args { mode, port }))
}

/// An optional address: the next argument, unless it is another option.
fn optional_ip(
    args: &mut std::iter::Peekable<impl Iterator<Item = String>>,
) -> Result<Option<IpAddr>, String> {
    args.next_if(|a| !a.starts_with("--"))
        .map(|v| ip(&v))
        .transpose()
}

fn ip(s: &str) -> Result<IpAddr, String> {
    s.parse().map_err(|_| format!("not an IP address: {s}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> Result<Option<Args>, String> {
        parse(s.split_whitespace().map(String::from))
    }

    #[test]
    fn modes() {
        assert_eq!(
            p("--listen").unwrap().unwrap().mode,
            Mode::Listen {
                allow: Ipv4Addr::LOCALHOST.into(),
                dry_run: false
            }
        );
        let a = p("--peer 10.0.0.2 --port 5000").unwrap().unwrap();
        assert_eq!(a.mode, Mode::Peer(Some([10, 0, 0, 2].into())));
        assert_eq!(a.port, Some(5000));
        let link = p("--link 10.0.0.2").unwrap().unwrap();
        assert_eq!(link.mode, Mode::Link(Some([10, 0, 0, 2].into())));
        assert_eq!(link.port, None);
        let paired = p("--link --port 5000").unwrap().unwrap();
        assert_eq!(paired.mode, Mode::Link(None));
        assert_eq!(paired.port, Some(5000));
        assert_eq!(p("--link").unwrap().unwrap().mode, Mode::Link(None));
        assert_eq!(p("--peer").unwrap().unwrap().mode, Mode::Peer(None));
        assert_eq!(
            p("--listen --allow 10.0.0.3").unwrap().unwrap().mode,
            Mode::Listen {
                allow: [10, 0, 0, 3].into(),
                dry_run: false
            }
        );
        assert_eq!(p("--dry-run").unwrap().unwrap().mode, Mode::CaptureDryRun);
        let pair = p("--pair 10.0.0.2 --port 5000").unwrap().unwrap();
        assert_eq!(pair.mode, Mode::Pair([10, 0, 0, 2].into()));
        assert_eq!(pair.port, Some(5000));
        assert_eq!(p("--help"), Ok(None));
    }

    #[test]
    fn mistakes_are_reported() {
        for bad in [
            "",
            "--listen --peer 10.0.0.2",
            "--pair",
            "--peer mac.local",
            "--link mac.local",
            "--peer 10.0.0.2 --allow 10.0.0.3",
            "--peer 10.0.0.2 --dry-run",
            "--allow 10.0.0.3 --dry-run",
            "--listen --port 99999",
            "--link 10.0.0.2 --listen",
            "--link 10.0.0.2 --peer 10.0.0.2",
            "--pair 10.0.0.2 --link 10.0.0.2",
            "--pair 10.0.0.2 --listen",
            "--wat",
        ] {
            assert!(p(bad).is_err(), "{bad:?}");
        }
    }
}
