//! `peers.toml`: the devices this one is paired with, next to `config.toml`. Written by
//! `--pair`; the user only edits it to forget a device.
//!
//! ```toml
//! [[peer]]
//! id = "b6aef90cc75c68ebe94bc25d326b7906"
//! key = "…64 hex digits: the peer's Ed25519 public key…"
//! addr = "192.168.0.100"
//! ```

use std::net::IpAddr;
use std::path::{Path, PathBuf};

use anyhow::Context;
use nb_net::{PeerKey, Trust};
use serde::{Deserialize, Serialize};

pub const FILE: &str = "peers.toml";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Peer {
    pub key: PeerKey,
    /// Where it was last seen.
    pub addr: Option<IpAddr>,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Peers(pub Vec<Peer>);

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    #[serde(default)]
    peer: Vec<Entry>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    /// Written for the reader; the key decides.
    id: String,
    key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    addr: Option<IpAddr>,
}

pub fn path() -> Option<PathBuf> {
    Some(crate::config::dir()?.join(FILE))
}

impl Peers {
    /// The user's file; none yet means no peers.
    pub fn load() -> anyhow::Result<Self> {
        match path() {
            Some(path) => Self::load_from(&path),
            None => Ok(Self::default()),
        }
    }

    pub fn load_from(path: &Path) -> anyhow::Result<Self> {
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(e).with_context(|| format!("could not read {}", path.display())),
        };
        Self::parse(&text).with_context(|| format!("mistake in {}", path.display()))
    }

    pub fn parse(text: &str) -> anyhow::Result<Self> {
        let file: File = toml::from_str(text)?;
        let peers = file
            .peer
            .into_iter()
            .map(|e| {
                let key = PeerKey::from_hex(&e.key)
                    .with_context(|| format!("not a device key: {:?}", e.key))?;
                Ok(Peer { key, addr: e.addr })
            })
            .collect::<anyhow::Result<_>>()?;
        Ok(Self(peers))
    }

    pub fn to_toml(&self) -> String {
        let file = File {
            peer: self
                .0
                .iter()
                .map(|p| Entry {
                    id: p.key.device_id().to_string(),
                    key: p.key.to_hex(),
                    addr: p.addr,
                })
                .collect(),
        };
        let body = toml::to_string(&file).unwrap_or_default();
        format!("# Devices paired with this one. Delete an entry to forget it.\n{body}")
    }

    /// Write the file, replacing it in one step so that a crash leaves the old one.
    pub fn save(&self) -> anyhow::Result<PathBuf> {
        let path = path().context("no home folder to keep peers.toml in")?;
        self.save_to(&path)?;
        Ok(path)
    }

    pub fn save_to(&self, path: &Path) -> anyhow::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)
                .with_context(|| format!("could not create {}", dir.display()))?;
        }
        let tmp = path.with_extension("toml.tmp");
        std::fs::write(&tmp, self.to_toml())
            .with_context(|| format!("could not write {}", tmp.display()))?;
        std::fs::rename(&tmp, path).with_context(|| format!("could not replace {}", path.display()))
    }

    /// Add a newly paired peer, or update the one with the same key.
    pub fn add(&mut self, peer: Peer) {
        match self.0.iter_mut().find(|p| p.key == peer.key) {
            Some(old) => *old = peer,
            None => self.0.push(peer),
        }
    }

    pub fn trust(&self) -> Trust {
        Trust::paired(self.0.iter().map(|p| p.key))
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(n: u8) -> PeerKey {
        PeerKey([n; 32])
    }

    #[test]
    fn round_trip_through_the_file_format() {
        let mut peers = Peers::default();
        peers.add(Peer {
            key: key(1),
            addr: Some([192, 168, 0, 100].into()),
        });
        peers.add(Peer {
            key: key(2),
            addr: None,
        });
        assert_eq!(Peers::parse(&peers.to_toml()).unwrap(), peers);
    }

    #[test]
    fn pairing_again_updates_instead_of_duplicating() {
        let mut peers = Peers::default();
        let ip = |last: u8| Some(IpAddr::from([10, 0, 0, last]));
        peers.add(Peer {
            key: key(1),
            addr: ip(1),
        });
        peers.add(Peer {
            key: key(1),
            addr: ip(2),
        });
        assert_eq!(peers.0.len(), 1);
        assert_eq!(peers.0[0].addr, ip(2));
    }

    #[test]
    fn mistakes_are_reported() {
        assert!(Peers::parse("[[peer]]\nid = \"x\"\nkey = \"abc\"").is_err());
        assert!(Peers::parse("color = \"red\"").is_err());
        assert_eq!(Peers::parse("").unwrap(), Peers::default());
    }

    #[test]
    fn saved_files_load_again() {
        let dir = std::env::temp_dir().join(format!("nb-peers-{}", std::process::id()));
        let path = dir.join("peers.toml");
        let mut peers = Peers::default();
        peers.add(Peer {
            key: key(9),
            addr: None,
        });
        peers.save_to(&path).unwrap();
        assert_eq!(Peers::load_from(&path).unwrap(), peers);
        assert_eq!(
            Peers::load_from(&dir.join("missing.toml")).unwrap(),
            Peers::default()
        );
        std::fs::remove_dir_all(dir).unwrap();
    }
}
