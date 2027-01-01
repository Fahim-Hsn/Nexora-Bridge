//! Which computer to work with, and where to find it. A paired computer is found by its
//! device ID with mDNS, so a new DHCP address does not matter; if mDNS finds nothing, the
//! address it last connected from is tried, then the one from the command line or `peers.toml`.

use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, PoisonError};
use std::time::Instant;

use nb_net::{Allow, Discovery, Resolve, Trust};

use crate::peers::{Peer, Peers};
use crate::PeerAt;

#[derive(Debug, Clone)]
pub struct Target {
    /// The paired computer. `None` on loopback, where pairing is not needed.
    pub peer: Option<Peer>,
    /// The address given on the command line.
    pub ip: Option<IpAddr>,
    pub trust: Trust,
    /// Nobody else is paired, so whoever connects to this computer is `peer`.
    only: bool,
}

impl Target {
    /// Pick the computer for `ip` (or the only paired one when `ip` is `None`).
    pub fn choose(ip: Option<IpAddr>, peers: &Peers) -> anyhow::Result<Self> {
        if let Some(ip) = ip.filter(IpAddr::is_loopback) {
            return Ok(Self {
                peer: None,
                ip: Some(ip),
                trust: Trust::Any,
                only: false,
            });
        }
        let at = ip.map_or("<the other computer's IP>".into(), |ip| ip.to_string());
        anyhow::ensure!(
            !peers.is_empty(),
            "not paired with any computer yet: run `nexora-bridge-daemon --pair {at}` here and \
             `--pair <this computer's IP>` on the other computer, at the same time"
        );
        let by_ip = ip.and_then(|ip| peers.0.iter().find(|p| p.addr == Some(ip)));
        let peer = match (by_ip, peers.0.as_slice()) {
            (Some(peer), _) => peer.clone(),
            // One paired computer: an unknown IP must be its new one.
            (None, [only]) => only.clone(),
            (None, _) => anyhow::bail!(
                "paired with several computers: name one with its IP, as in peers.toml"
            ),
        };
        Ok(Self {
            peer: Some(peer),
            ip,
            trust: peers.trust(),
            only: peers.0.len() == 1,
        })
    }

    /// Who the receiver lets in: on loopback only this computer, otherwise any address,
    /// because the paired key decides and the address may change.
    pub fn allow(&self) -> Allow {
        match self.peer {
            None => Allow::Loopback,
            Some(_) => Allow::AnyAddress,
        }
    }

    /// The device ID that mDNS announces for the peer.
    pub fn device_id(&self) -> Option<String> {
        Some(self.peer.as_ref()?.key.device_id().to_string())
    }

    /// The address to dial right now: where mDNS found the peer or where it connected from
    /// (`heard`), whichever is newer, then the command line, then `peers.toml`. That file was
    /// read at the start, so its address may be old by now.
    pub fn address(
        &self,
        found: Option<(SocketAddr, Instant)>,
        heard: Option<(IpAddr, Instant)>,
        port: u16,
    ) -> Option<SocketAddr> {
        let heard = heard.filter(|_| self.only);
        match (found, heard) {
            // The announcement knows the port too.
            (Some((at, seen)), Some((ip, when))) if seen >= when || at.ip() == ip => Some(at),
            (_, Some((ip, _))) => Some((ip, port).into()),
            (Some((at, _)), None) => Some(at),
            (None, None) => {
                let ip = self.ip.or(self.peer.as_ref().and_then(|p| p.addr))?;
                Some((ip, port).into())
            }
        }
    }

    /// For [`nb_net::QuicSender::connect_with`]. Asked before every connection attempt.
    pub fn resolver(&self, discovery: Option<Arc<Discovery>>, heard: PeerAt, port: u16) -> Resolve {
        let target = self.clone();
        let id = self.device_id();
        Box::new(move || {
            let found = match (&discovery, &id) {
                (Some(d), Some(id)) => d.find(id).and_then(|p| {
                    let at = p.addrs.into_iter().find(SocketAddr::is_ipv4)?;
                    Some((at, p.seen))
                }),
                _ => None,
            };
            let heard = *heard.lock().unwrap_or_else(PoisonError::into_inner);
            target.address(found, heard, port)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nb_net::PeerKey;
    use std::time::Duration;

    fn peer(n: u8, last: u8) -> Peer {
        Peer {
            key: PeerKey([n; 32]),
            addr: Some([192, 168, 0, last].into()),
        }
    }

    fn ip(last: u8) -> Option<IpAddr> {
        Some([192, 168, 0, last].into())
    }

    #[test]
    fn loopback_needs_no_pairing() {
        let t = Target::choose(Some([127, 0, 0, 1].into()), &Peers::default()).unwrap();
        assert!(t.peer.is_none());
        assert!(matches!(t.trust, Trust::Any));
        assert_eq!(t.allow(), Allow::Loopback);
    }

    #[test]
    fn without_pairing_the_message_says_what_to_do() {
        let err = Target::choose(ip(100), &Peers::default()).unwrap_err();
        assert!(err.to_string().contains("--pair 192.168.0.100"), "{err}");
    }

    #[test]
    fn one_paired_computer_is_used_with_or_without_an_ip() {
        let peers = Peers(vec![peer(1, 100)]);
        for given in [None, ip(100), ip(77)] {
            let t = Target::choose(given, &peers).unwrap();
            assert_eq!(t.peer, Some(peer(1, 100)), "{given:?}");
            assert_eq!(t.allow(), Allow::AnyAddress);
        }
    }

    #[test]
    fn with_several_the_ip_decides() {
        let peers = Peers(vec![peer(1, 100), peer(2, 101)]);
        assert_eq!(
            Target::choose(ip(101), &peers).unwrap().peer,
            Some(peer(2, 101))
        );
        assert!(Target::choose(None, &peers).is_err());
        assert!(Target::choose(ip(77), &peers).is_err());
    }

    #[test]
    fn mdns_wins_then_the_command_line_then_the_last_address() {
        let peers = Peers(vec![peer(1, 100)]);
        let found = SocketAddr::from(([192, 168, 0, 50], 47200));
        let given = Target::choose(ip(77), &peers).unwrap();
        assert_eq!(
            given.address(Some((found, Instant::now())), None, 47200),
            Some(found)
        );
        assert_eq!(
            given.address(None, None, 47200),
            Some((ip(77).unwrap(), 47200).into())
        );
        let remembered = Target::choose(None, &peers).unwrap();
        assert_eq!(
            remembered.address(None, None, 47200),
            Some((ip(100).unwrap(), 47200).into())
        );
    }

    #[test]
    fn the_address_it_connected_from_replaces_an_old_one() {
        // 2027-01-01: peers.toml had the old address at the start, and after a sleep mDNS did
        // not know the peer, which was connected to this computer all the time.
        let (old, now) = (Instant::now(), Instant::now() + Duration::from_secs(1));
        let at = |last: u8| Some(SocketAddr::from(([192, 168, 0, last], 47200)));
        let found = |last: u8, when| at(last).map(|a| (a, when));
        let heard = |last: u8, when| ip(last).map(|a| (a, when));
        let t = Target::choose(None, &Peers(vec![peer(1, 8)])).unwrap();
        let cell = PeerAt::default();
        let mut resolve = t.resolver(None, cell.clone(), 47200);
        assert_eq!(resolve(), at(8));
        *cell.lock().unwrap() = heard(6, old);
        assert_eq!(resolve(), at(6));
        // The newer one of the two counts.
        assert_eq!(t.address(found(8, old), heard(6, now), 47200), at(6));
        assert_eq!(t.address(found(9, now), heard(6, old), 47200), at(9));
        // With several paired computers it may have been another one.
        let t = Target::choose(ip(8), &Peers(vec![peer(1, 8), peer(2, 7)])).unwrap();
        assert_eq!(t.address(None, heard(7, now), 47200), at(8));
    }
}
