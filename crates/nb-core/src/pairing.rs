//! Pairing from the UI while the daemon runs (docs/IPC.md, `peers.pair`). One at a time, on
//! a thread of its own. Pairing has a port of its own, the daemon's plus one, so that it
//! works next to a running daemon; `--pair` uses it too, so either can meet the other.

use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crossbeam_channel::{bounded, Sender};
use nb_net::{Cancel, Identity, PairError};

use crate::ipc::code;
use crate::peers::{Peer, Peers};

/// How long the other computer has to start pairing too.
pub const PAIR_TIME: Duration = Duration::from_secs(120);
/// How long both users have to compare the code and answer, once it is shown.
pub const ANSWER_TIME: Duration = Duration::from_secs(120);

/// The UDP port pairing uses next to a daemon on `port`.
pub fn port(daemon_port: u16) -> u16 {
    daemon_port.wrapping_add(1)
}

/// What a running pairing reports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// Show the code and ask; answer with [`Pairing::confirm`].
    Code { code: u32, peer: String },
    /// Saved in peers.toml.
    Done { peer: String, addr: IpAddr },
    /// An error code of docs/IPC.md and a message for the user.
    Failed { code: i64, message: String },
}

pub type Tell = Arc<dyn Fn(Event) + Send + Sync>;

enum State {
    Idle,
    Looking(Cancel),
    /// Cancelled while looking; the search ends soon.
    Cancelling,
    Asking(Sender<bool>),
}

pub struct Pairing {
    identity: Arc<Identity>,
    /// The local UDP port, and the other computer's.
    port: u16,
    peer_port: u16,
    /// Where new peers are saved.
    file: Option<PathBuf>,
    state: Mutex<State>,
    /// Called after a new peer is saved.
    paired: Box<dyn Fn() + Send + Sync>,
}

impl Pairing {
    pub fn new(
        identity: Arc<Identity>,
        port: u16,
        peer_port: u16,
        file: Option<PathBuf>,
        paired: Box<dyn Fn() + Send + Sync>,
    ) -> Arc<Self> {
        Arc::new(Self {
            identity,
            port,
            peer_port,
            file,
            state: Mutex::new(State::Idle),
            paired,
        })
    }

    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Start pairing with the computer at `ip`. `false`: another pairing is running.
    pub fn start(self: &Arc<Self>, ip: IpAddr, tell: Tell) -> bool {
        let cancel = Cancel::default();
        {
            let mut state = self.state();
            if !matches!(*state, State::Idle) {
                return false;
            }
            *state = State::Looking(cancel.clone());
        }
        let me = self.clone();
        let spawned = std::thread::Builder::new()
            .name("pairing".into())
            .spawn(move || me.run(ip, &cancel, &tell));
        if spawned.is_err() {
            *self.state() = State::Idle;
            return false;
        }
        true
    }

    fn run(self: Arc<Self>, ip: IpAddr, cancel: &Cancel, tell: &Tell) {
        let asked = {
            let (me, tell) = (self.clone(), tell.clone());
            move |code: nb_net::Code, id: nb_net::DeviceId| me.ask(code, &id.to_string(), &tell)
        };
        tracing::info!(%ip, "pairing started from the UI");
        let result = nb_net::pair(
            &self.identity,
            self.port,
            SocketAddr::from((ip, self.peer_port)),
            PAIR_TIME,
            ANSWER_TIME,
            cancel,
            asked,
        );
        let event = match result {
            Ok(paired) => match self.save(Peer {
                key: paired.key,
                addr: Some(ip),
            }) {
                Ok(()) => Event::Done {
                    peer: paired.key.device_id().to_string(),
                    addr: ip,
                },
                Err(e) => Event::Failed {
                    code: code::IO,
                    message: format!("{e:#}"),
                },
            },
            Err(e) => Event::Failed {
                code: error_code(&e),
                message: e.to_string(),
            },
        };
        *self.state() = State::Idle;
        match &event {
            Event::Done { peer, .. } => tracing::info!(peer, "paired from the UI"),
            Event::Failed { message, .. } => tracing::info!("pairing failed: {message}"),
            Event::Code { .. } => {}
        }
        let done = matches!(event, Event::Done { .. });
        tell(event);
        if done {
            (self.paired)();
        }
    }

    /// Show the code and wait for the user's answer.
    fn ask(&self, code: nb_net::Code, peer: &str, tell: &Tell) -> bool {
        let (answer, answered) = bounded(1);
        {
            let mut state = self.state();
            if matches!(*state, State::Cancelling) {
                return false;
            }
            *state = State::Asking(answer);
        }
        tell(Event::Code {
            code: code.0,
            peer: peer.into(),
        });
        answered.recv_timeout(ANSWER_TIME).unwrap_or(false)
    }

    fn save(&self, peer: Peer) -> anyhow::Result<()> {
        let file = self
            .file
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("no home folder to keep peers.toml in"))?;
        let mut peers = Peers::load_from(file)?;
        peers.add(peer);
        peers.save_to(file)
    }

    /// Answer the code. `false`: no pairing waits for an answer.
    pub fn confirm(&self, accept: bool) -> bool {
        match &*self.state() {
            State::Asking(answer) => answer.try_send(accept).is_ok(),
            _ => false,
        }
    }

    /// End the running pairing, if there is one; the other side hears no.
    pub fn cancel(&self) {
        let mut state = self.state();
        match &*state {
            State::Looking(cancel) => {
                cancel.cancel();
                *state = State::Cancelling;
            }
            State::Asking(answer) => {
                let _ = answer.try_send(false);
            }
            State::Idle | State::Cancelling => {}
        }
    }
}

fn error_code(e: &PairError) -> i64 {
    match e {
        PairError::NoConnection(_) | PairError::WrongVersion | PairError::Io(_) => {
            code::PEER_UNREACHABLE
        }
        PairError::NoAnswer | PairError::AnsweredLate | PairError::TheyGaveUp => code::TIMED_OUT,
        PairError::Cancelled | PairError::DeclinedHere | PairError::DeclinedThere => code::REFUSED,
    }
}
