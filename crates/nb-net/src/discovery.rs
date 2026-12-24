//! mDNS: announce this daemon on the LAN and find peers by device ID, so that a new DHCP
//! address does not matter. See docs/ARCHITECTURE.md, "Discovery (mDNS)".
//!
//! Not on the hot path: it only tells the connection where to dial.

use std::collections::HashMap;
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Instant;

use mdns_sd::{ServiceDaemon, ServiceEvent, ServiceInfo};

/// The DNS-SD service type of a Nexora Bridge daemon.
pub const SERVICE_TYPE: &str = "_nexora-bridge._udp.local.";

/// What this daemon tells the LAN about itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Announcement {
    /// Device ID as lowercase hex. It is also the instance name, so it must be unique.
    pub id: String,
    /// Shown to the user, for example the computer's name.
    pub name: String,
    pub os: String,
    pub port: u16,
}

/// A daemon found on the LAN.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Peer {
    pub id: String,
    pub name: String,
    pub os: String,
    /// `None` if the TXT record has no readable version.
    pub proto: Option<u16>,
    /// Newest first; within one resolve event IPv4 before IPv6, loopback last. No IPv6
    /// link-local addresses, see [`is_dialable`].
    pub addrs: Vec<SocketAddr>,
    pub seen: Instant,
}

/// Announces this daemon and keeps a list of the others while it lives.
pub struct Discovery {
    daemon: ServiceDaemon,
    peers: Arc<Mutex<HashMap<String, Peer>>>,
}

impl Discovery {
    /// Start announcing and browsing. Runs on threads of its own.
    pub fn start(me: &Announcement) -> io::Result<Self> {
        let daemon = ServiceDaemon::new().map_err(other)?;
        let proto = nb_protocol::PROTO_VERSION.to_string();
        let txt = [
            ("id", me.id.as_str()),
            ("name", me.name.as_str()),
            ("os", me.os.as_str()),
            ("proto", proto.as_str()),
        ];
        let host = format!("nb-{}.local.", me.id);
        let info = ServiceInfo::new(SERVICE_TYPE, &me.id, &host, "", me.port, &txt[..])
            .map_err(other)?
            .enable_addr_auto();
        daemon.register(info).map_err(other)?;
        let events = daemon.browse(SERVICE_TYPE).map_err(other)?;

        let peers = Arc::new(Mutex::new(HashMap::new()));
        let (list, own_id) = (peers.clone(), me.id.clone());
        std::thread::Builder::new()
            .name("mdns-browse".into())
            .spawn(move || {
                // Ends when the daemon shuts down and closes the channel.
                while let Ok(event) = events.recv() {
                    let mut list = list.lock().unwrap_or_else(PoisonError::into_inner);
                    match event {
                        ServiceEvent::ServiceResolved(s) => {
                            let Some(peer) = peer_from(
                                &|k| s.get_property_val_str(k),
                                s.get_addresses().iter().map(|a| a.to_ip_addr()),
                                s.get_port(),
                            ) else {
                                continue;
                            };
                            if peer.id == own_id {
                                continue;
                            }
                            remember(&mut list, peer);
                        }
                        ServiceEvent::ServiceRemoved(_, fullname) => {
                            if let Some(id) = id_of(&fullname) {
                                if list.remove(id).is_some() {
                                    tracing::info!(%id, "peer left the LAN");
                                }
                            }
                        }
                        _ => {}
                    }
                }
            })?;
        tracing::info!(id = %me.id, port = me.port, "announcing on the LAN");
        Ok(Self { daemon, peers })
    }

    /// The peer with this device ID, if it is on the LAN right now.
    pub fn find(&self, id: &str) -> Option<Peer> {
        self.lock().get(id).cloned()
    }

    /// Everyone found so far, for example for a pairing list.
    pub fn peers(&self) -> Vec<Peer> {
        self.lock().values().cloned().collect()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, Peer>> {
        self.peers.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Drop for Discovery {
    /// Says goodbye on the LAN, so that the others forget this daemon at once.
    fn drop(&mut self) {
        let _ = self.daemon.shutdown();
    }
}

fn other(e: mdns_sd::Error) -> io::Error {
    io::Error::other(e.to_string())
}

/// The instance name is the device ID: "<id>._nexora-bridge._udp.local.".
fn id_of(fullname: &str) -> Option<&str> {
    fullname
        .strip_suffix(SERVICE_TYPE)?
        .strip_suffix('.')
        .filter(|id| is_device_id(id))
}

/// 32 lowercase hex digits: the first 16 bytes of the public key's SHA-256.
fn is_device_id(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Add what one resolve event said. An event may carry only some of the addresses, so they
/// are merged with the known ones; the newest come first, so that a changed address wins.
fn remember(list: &mut HashMap<String, Peer>, mut peer: Peer) {
    match list.get(&peer.id) {
        None => {
            tracing::info!(id = %peer.id, name = %peer.name, addrs = ?peer.addrs, "peer found on the LAN");
        }
        Some(known) => {
            let before = known.addrs.clone();
            peer.addrs = merge(&known.addrs, peer.addrs);
            if peer.addrs != before {
                tracing::info!(id = %peer.id, addrs = ?peer.addrs, "peer address changed");
            }
        }
    }
    list.insert(peer.id.clone(), peer);
}

/// Most addresses kept per peer. Old ones fall off the end.
const MAX_ADDRS: usize = 8;

fn merge(known: &[SocketAddr], mut newest: Vec<SocketAddr>) -> Vec<SocketAddr> {
    for addr in known {
        if !newest.contains(addr) {
            newest.push(*addr);
        }
    }
    newest.truncate(MAX_ADDRS);
    newest
}

/// Can a peer be dialed at this address? An IPv6 link-local address needs the scope ID of
/// the interface, which a resolve event does not carry.
fn is_dialable(ip: &IpAddr) -> bool {
    !matches!(ip, IpAddr::V6(v6) if v6.is_unicast_link_local())
}

/// A peer from its TXT record and addresses. `None` if the record is not one of ours.
fn peer_from<'a>(
    txt: &dyn Fn(&str) -> Option<&'a str>,
    addrs: impl Iterator<Item = IpAddr>,
    port: u16,
) -> Option<Peer> {
    let id = txt("id").filter(|id| is_device_id(id))?;
    let mut addrs: Vec<SocketAddr> = addrs
        .filter(is_dialable)
        .map(|ip| SocketAddr::new(ip, port))
        .collect();
    addrs.sort_by_key(|a| (a.ip().is_loopback(), a.is_ipv6(), *a));
    addrs.dedup();
    if addrs.is_empty() {
        return None;
    }
    Some(Peer {
        id: id.to_owned(),
        name: txt("name").unwrap_or_default().to_owned(),
        os: txt("os").unwrap_or_default().to_owned(),
        proto: txt("proto").and_then(|p| p.parse().ok()),
        addrs,
        seen: Instant::now(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{Ipv4Addr, Ipv6Addr};
    use std::time::Duration;

    const ID: &str = "00112233445566778899aabbccddeeff";

    #[test]
    fn a_txt_record_becomes_a_peer_with_the_best_address_first() {
        let txt = |k: &str| match k {
            "id" => Some(ID),
            "name" => Some("MacBook"),
            "os" => Some("macos"),
            "proto" => Some("1"),
            _ => None,
        };
        let addrs = [
            IpAddr::V4(Ipv4Addr::LOCALHOST),
            IpAddr::V6(Ipv6Addr::new(0xfd00, 0, 0, 0, 0, 0, 0, 1)),
            IpAddr::V6(Ipv6Addr::new(0xfe80, 0, 0, 0, 0, 0, 0, 1)),
            IpAddr::V4(Ipv4Addr::new(192, 168, 0, 12)),
            IpAddr::V4(Ipv4Addr::new(192, 168, 0, 12)),
        ];
        let peer = peer_from(&txt, addrs.into_iter(), 47200).unwrap();
        assert_eq!(peer.id, ID);
        assert_eq!((peer.name.as_str(), peer.os.as_str()), ("MacBook", "macos"));
        assert_eq!(peer.proto, Some(1));
        let ips: Vec<_> = peer.addrs.iter().map(SocketAddr::ip).collect();
        assert_eq!(
            ips,
            [addrs[3], addrs[1], addrs[0]],
            "LAN IPv4, then IPv6, loopback last, no duplicates, no link-local"
        );
        assert!(peer.addrs.iter().all(|a| a.port() == 47200));
    }

    #[test]
    fn partial_events_add_up_and_the_newest_address_comes_first() {
        let at = |a: [u8; 4]| SocketAddr::from((a, 47200));
        let event = |addrs: Vec<SocketAddr>| Peer {
            id: ID.into(),
            name: "MacBook".into(),
            os: "macos".into(),
            proto: Some(1),
            addrs,
            seen: Instant::now(),
        };
        let mut list = HashMap::new();
        let v6 = SocketAddr::from((Ipv6Addr::new(0xfd00, 0, 0, 0, 0, 0, 0, 2), 47200));
        remember(&mut list, event(vec![at([192, 168, 0, 12])]));
        remember(&mut list, event(vec![v6]));
        assert_eq!(
            list[ID].addrs,
            [v6, at([192, 168, 0, 12])],
            "an IPv6-only event keeps the IPv4"
        );
        remember(&mut list, event(vec![at([192, 168, 0, 5])]));
        assert_eq!(
            list[ID].addrs,
            [at([192, 168, 0, 5]), v6, at([192, 168, 0, 12])],
            "a new IP first"
        );
        for i in 0..20 {
            remember(&mut list, event(vec![at([10, 0, 0, i])]));
        }
        assert_eq!(list[ID].addrs.len(), MAX_ADDRS);
        assert_eq!(list[ID].addrs[0], at([10, 0, 0, 19]));
    }

    #[test]
    fn an_event_with_only_link_local_addresses_is_ignored() {
        let txt = |k: &str| (k == "id").then_some(ID);
        let link_local = [
            IpAddr::V6(Ipv6Addr::new(0xfe80, 0, 0, 0, 0, 0, 0, 1)),
            IpAddr::V6(Ipv6Addr::new(
                0xfe80, 0, 0, 0, 0xc73, 0x2f94, 0x9d3f, 0x2cfb,
            )),
        ];
        assert_eq!(peer_from(&txt, link_local.into_iter(), 47200), None);
    }

    #[test]
    fn records_that_are_not_ours_are_ignored() {
        let lan = || [IpAddr::V4(Ipv4Addr::new(10, 0, 0, 2))].into_iter();
        for id in [
            None,
            Some(""),
            Some("XYZ"),
            Some("00112233445566778899AABBCCDDEEFF"),
        ] {
            assert_eq!(
                peer_from(&|k| (k == "id").then_some(id).flatten(), lan(), 1),
                None
            );
        }
        let only_id = |k: &str| (k == "id").then_some(ID);
        assert_eq!(
            peer_from(&only_id, std::iter::empty(), 1),
            None,
            "no address"
        );
        let peer = peer_from(&only_id, lan(), 1).unwrap();
        assert_eq!((peer.name.as_str(), peer.proto), ("", None));
    }

    #[test]
    fn the_device_id_comes_back_from_the_full_name() {
        assert_eq!(id_of(&format!("{ID}.{SERVICE_TYPE}")), Some(ID));
        assert_eq!(id_of(&format!("printer.{SERVICE_TYPE}")), None);
        assert_eq!(id_of(&format!("{ID}._http._tcp.local.")), None);
    }

    fn wait_for(what: &str, cond: impl Fn() -> bool) {
        let start = Instant::now();
        while !cond() {
            assert!(start.elapsed() < Duration::from_secs(10), "timeout: {what}");
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    #[test]
    #[ignore = "sends multicast on this machine's network; run by hand"]
    fn two_daemons_find_each_other_and_notice_a_goodbye() {
        let announce = |id: &str, port| Announcement {
            id: id.into(),
            name: format!("test {port}"),
            os: "test".into(),
            port,
        };
        let (a_id, b_id) = (
            "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
        );
        let a = Discovery::start(&announce(a_id, 47901)).unwrap();
        let b = Discovery::start(&announce(b_id, 47902)).unwrap();
        wait_for("a finds b", || a.find(b_id).is_some());
        wait_for("b finds a", || b.find(a_id).is_some());
        let found = a.find(b_id).unwrap();
        assert_eq!(
            (found.port_of_first(), found.proto),
            (47902, Some(nb_protocol::PROTO_VERSION))
        );
        assert!(a.find(a_id).is_none(), "not itself");
        drop(b);
        wait_for("a notices the goodbye", || a.find(b_id).is_none());
    }

    impl Peer {
        fn port_of_first(&self) -> u16 {
            self.addrs[0].port()
        }
    }
}
