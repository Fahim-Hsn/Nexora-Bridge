//! Which computer to work with, and where to find it. A paired computer is found by its
//! device ID with mDNS, so a new DHCP address does not matter; if mDNS finds nothing, the
//! address from the command line or the last known one from `peers.toml` is tried.

use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;

use nb_net::{Allow, Discovery, Resolve, Trust};

use crate::peers::{Peer, Peers};

#[derive(Debug, Clone)]
pub struct Target {
    /// The paired computer. `None` on loopback, where pairing is not needed.
    pub peer: Option<Peer>,
    /// The address given on the command line.
    pub ip: Option<IpAddr>,
    pub trust: Trust,
}

impl Target {
    /// Pick the computer for `ip` (or the only paired one when `ip` is `None`).
    pub fn choose(ip: Option<IpAddr>, peers: &Peers) -> anyhow::Result<Self> {
        if let Some(ip) = ip.filter(IpAddr::is_loopback) {
            return Ok(Self {
                peer: None,
                ip: Some(ip),
                trust: Trust::Any,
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

    /// The address to dial right now: mDNS first, then the command line, then the last
    /// known address.
    pub fn address(&self, found: Option<SocketAddr>, port: u16) -> Option<SocketAddr> {
        let fallback = self.ip.or(self.peer.as_ref().and_then(|p| p.addr));
        found.or(fallback.map(|ip| SocketAddr::from((ip, port))))
    }

    /// For [`nb_net::QuicSender::connect_with`]. Asked before every connection attempt.
    pub fn resolver(&self, discovery: Option<Arc<Discovery>>, port: u16) -> Resolve {
        let target = self.clone();
        let id = self.device_id();
        Box::new(move || {
            let found = match (&discovery, &id) {
                (Some(d), Some(id)) => d
                    .find(id)
                    .and_then(|p| p.addrs.into_iter().find(SocketAddr::is_ipv4)),
                _ => None,
            };
            target.address(found, port)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nb_net::PeerKey;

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
        assert_eq!(given.address(Some(found), 47200), Some(found));
        assert_eq!(
            given.address(None, 47200),
            Some((ip(77).unwrap(), 47200).into())
        );
        let remembered = Target::choose(None, &peers).unwrap();
        assert_eq!(
            remembered.address(None, 47200),
            Some((ip(100).unwrap(), 47200).into())
        );
    }
}
