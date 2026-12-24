//! nexora-bridge-daemon entry point.

mod args;
mod dry_run;
mod platform;

use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use anyhow::Context;
use args::Mode;
use nb_core::config::Config;
use nb_core::held::Held;
use nb_core::layout::{Edge, PEER_SIDE};
use nb_core::peers::{Peer, Peers};
use nb_core::receiver::{serve, Receiver, POLL};
use nb_core::router::Router;
use nb_core::{sender, Link};
use nb_net::{Identity, QuicReceiver, QuicSender, Trust};
use nb_platform::{InputInjector, ScreenInfo};

fn main() -> anyhow::Result<()> {
    let args = match args::parse(std::env::args().skip(1)) {
        Ok(Some(args)) => args,
        Ok(None) => {
            println!("{}", args::USAGE);
            return Ok(());
        }
        Err(e) => anyhow::bail!("{e}\n\n{}", args::USAGE),
    };

    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .init();
    tracing::info!(
        version = env!("CARGO_PKG_VERSION"),
        proto = nb_protocol::PROTO_VERSION,
        "nexora-bridge-daemon starting"
    );

    let mut config = Config::load()?;
    if let Some(port) = args.port {
        config.port = port;
    }

    let stop = Arc::new(AtomicBool::new(false));
    let s = stop.clone();
    ctrlc::set_handler(move || s.store(true, Ordering::Relaxed))?;

    match args.mode {
        Mode::Pair(ip) => pair(ip, &config)?,
        Mode::Link(ip) => link(ip, config, &stop)?,
        Mode::Listen { allow, dry_run } => {
            let (mut net, mut receiver) = listen(allow, &config, dry_run)?;
            serve(&mut net, &mut receiver, &stop)?;
        }
        Mode::Peer(ip) => control(ip, config, &Link::default(), &stop)?,
        Mode::CaptureDryRun => dry_run::run(&stop)?,
    }
    tracing::info!("stopped");
    Ok(())
}

type LocalReceiver = Receiver<Box<dyn InputInjector>, platform::Screens>;

/// Both directions. The receiver has its own thread, so that injecting never waits for
/// capturing.
fn link(ip: IpAddr, config: Config, stop: &AtomicBool) -> anyhow::Result<()> {
    let (mut net, mut receiver) = listen(ip, &config, false)?;
    let link = receiver.link();
    std::thread::scope(|s| {
        let served = s.spawn(move || {
            let result = serve(&mut net, &mut receiver, stop);
            // One half alone would leave the user without a way back.
            stop.store(true, Ordering::Relaxed);
            result
        });
        let result = control(ip, config, &link, stop);
        stop.store(true, Ordering::Relaxed);
        served.join().expect("receiver thread panicked")?;
        result
    })
}

fn listen(
    allow: IpAddr,
    config: &Config,
    dry_run: bool,
) -> anyhow::Result<(QuicReceiver, LocalReceiver)> {
    let port = config.port;
    let trust = trust_for(allow)?;
    let held = Held::default();
    let injector: Box<dyn InputInjector> = if dry_run {
        Box::new(platform::NullInjector)
    } else {
        let injector = platform::injector().context(platform::INJECT_HELP)?;
        release_on_panic(held.clone());
        injector
    };
    let identity = identity()?;
    let net = QuicReceiver::bind(&identity, trust, allow, port, POLL)
        .with_context(|| format!("could not listen on UDP port {port}"))?;
    tracing::info!(%allow, port, dry_run, "listening");
    if allow.is_loopback() {
        tracing::info!("only this computer can connect; use --allow <ip> for another one");
    }
    Ok((
        net,
        Receiver::new(
            injector,
            platform::Screens,
            held,
            PEER_SIDE,
            config.remap.clone(),
        ),
    ))
}

fn control(ip: IpAddr, config: Config, link: &Link, stop: &AtomicBool) -> anyhow::Result<()> {
    let peer = SocketAddr::from((ip, config.port));
    let mut capture = platform::capture().context(platform::CAPTURE_HELP)?;
    let mut net = QuicSender::connect(&identity()?, trust_for(ip)?, peer)?;
    let edge = Edge::of(&platform::Screens.displays(), PEER_SIDE);
    let mut router = Router::new(edge, config.return_hotkeys);
    let (tx, rx) = crossbeam_channel::bounded(sender::CHANNEL_CAPACITY);
    capture.start(tx)?;
    tracing::info!(%peer, "controlling: push the cursor against the edge to switch");
    let result = sender::run(&mut net, &*capture, &rx, &mut router, link, stop);
    capture.set_grab(false);
    capture.stop();
    Ok(result?)
}

/// Only paired computers, except on loopback, which only this computer can reach.
fn trust_for(peer: IpAddr) -> anyhow::Result<Trust> {
    if peer.is_loopback() {
        return Ok(Trust::Any);
    }
    let peers = Peers::load()?;
    anyhow::ensure!(
        !peers.is_empty(),
        "not paired with any computer yet: run `nexora-bridge-daemon --pair {peer}` here and \
         `--pair <this computer's IP>` on the other computer, at the same time"
    );
    Ok(peers.trust())
}

/// How long both users have to start pairing and compare the code.
const PAIR_TIME: std::time::Duration = std::time::Duration::from_secs(120);

fn pair(ip: IpAddr, config: &Config) -> anyhow::Result<()> {
    let identity = identity()?;
    let peer = SocketAddr::from((ip, config.port));
    println!("Pairing with {peer}. Run `nexora-bridge-daemon --pair <this computer's IP>` on the other computer now.");
    let paired = nb_net::pair(&identity, config.port, peer, PAIR_TIME, |code, id| {
        println!();
        println!("    Code: {code}");
        println!();
        println!("Other computer: device {id}");
        ask("Does the other computer show the same code? [y/N] ")
    })?;
    let mut peers = Peers::load()?;
    peers.add(Peer {
        key: paired.key,
        addr: Some(ip),
    });
    let path = peers.save()?;
    println!(
        "Paired with device {}. Saved in {}.",
        paired.key.device_id(),
        path.display()
    );
    Ok(())
}

/// A yes/no question on the terminal. Anything but "y" or "yes" is no.
fn ask(question: &str) -> bool {
    use std::io::Write;
    print!("{question}");
    let _ = std::io::stdout().flush();
    let mut line = String::new();
    std::io::stdin().read_line(&mut line).is_ok()
        && matches!(line.trim().to_ascii_lowercase().as_str(), "y" | "yes")
}

/// This device's key, made on first start. Without a secret store (other OSes) a new one
/// is made at every start.
fn identity() -> anyhow::Result<Identity> {
    let identity = match platform::secret_store() {
        Ok(store) => Identity::load_or_create(&*store).context("could not load the device key")?,
        Err(nb_platform::PlatformError::Unsupported) => {
            tracing::warn!("no secret store on this OS; the device key lasts until exit");
            Identity::ephemeral()?
        }
        Err(e) => return Err(e).context("could not open the secret store"),
    };
    tracing::info!(device_id = %identity.device_id(), "device identity");
    Ok(identity)
}

/// Release held keys and buttons before a crash. Needed because release builds abort on panic,
/// so destructors do not run.
fn release_on_panic(held: Held) {
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if held.any() {
            if let Ok(mut injector) = platform::injector() {
                held.release_all(&mut *injector);
            }
        }
        default(info);
    }));
}
