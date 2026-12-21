//! nexora-bridge-daemon entry point.

mod args;
mod dry_run;
mod platform;

use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use anyhow::Context;
use args::Mode;
use nb_core::held::Held;
use nb_core::layout::{Edge, PEER_SIDE};
use nb_core::receiver::{serve, Receiver, POLL};
use nb_core::router::Router;
use nb_core::sender;
use nb_net::{UdpReceiver, UdpSender};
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

    let stop = Arc::new(AtomicBool::new(false));
    let s = stop.clone();
    ctrlc::set_handler(move || s.store(true, Ordering::Relaxed))?;

    match args.mode {
        Mode::Listen { allow, dry_run } => listen(allow, args.port, dry_run, &stop)?,
        Mode::Peer(ip) => control((ip, args.port).into(), &stop)?,
        Mode::CaptureDryRun => dry_run::run(&stop)?,
    }
    tracing::info!("stopped");
    Ok(())
}

fn listen(allow: IpAddr, port: u16, dry_run: bool, stop: &AtomicBool) -> anyhow::Result<()> {
    let held = Held::default();
    let injector: Box<dyn InputInjector> = if dry_run {
        Box::new(platform::NullInjector)
    } else {
        let injector = platform::injector().context(platform::INJECT_HELP)?;
        release_on_panic(held.clone());
        injector
    };
    let mut net = UdpReceiver::bind(allow, port, POLL)
        .with_context(|| format!("could not listen on UDP port {port}"))?;
    tracing::info!(%allow, port, dry_run, "listening");
    if allow.is_loopback() {
        tracing::info!("only this computer can connect; use --allow <ip> for another one");
    }
    let mut receiver = Receiver::new(injector, platform::Screens, held, PEER_SIDE);
    serve(&mut net, &mut receiver, stop)?;
    Ok(())
}

fn control(peer: SocketAddr, stop: &AtomicBool) -> anyhow::Result<()> {
    let mut capture = platform::capture().context(platform::CAPTURE_HELP)?;
    let mut net = UdpSender::connect(peer)?;
    let mut router = Router::new(Edge::of(&platform::Screens.displays(), PEER_SIDE));
    let (tx, rx) = crossbeam_channel::bounded(sender::CHANNEL_CAPACITY);
    capture.start(tx)?;
    tracing::info!(%peer, "controlling: push the cursor against the edge to switch");
    let result = sender::run(&mut net, &*capture, &rx, &mut router, stop);
    capture.set_grab(false);
    capture.stop();
    Ok(result?)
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
