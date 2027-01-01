//! nexora-bridge-daemon entry point.

mod args;
mod dry_run;
mod platform;

use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::Context;
use args::Mode;
use nb_core::config::Config;
use nb_core::held::Held;
use nb_core::layout::Layout;
use nb_core::pairing::{self, Pairing};
use nb_core::peers::{self, Peer, Peers};
use nb_core::receiver::{serve, Receiver, POLL};
use nb_core::reload::Watch;
use nb_core::router::Router;
use nb_core::target::Target;
use nb_core::{clipboard, ipc, logs, sender, Link};
use nb_net::{
    Allow, Announcement, Cancel, ClipLink, Discovery, Identity, QuicReceiver, QuicSender, Trust,
};
use nb_platform::{InputInjector, PowerEvent, ScreenInfo};

/// An error after this long is worth a report with the last events.
const STARTUP: Duration = Duration::from_secs(10);

fn main() -> anyhow::Result<()> {
    platform::answer_if_asked();
    let args = match args::parse(std::env::args().skip(1)) {
        Ok(Some(args)) => args,
        Ok(None) => {
            println!("{}", args::USAGE);
            return Ok(());
        }
        Err(e) => anyhow::bail!("{e}\n\n{}", args::USAGE),
    };

    let logs = logs::init(nb_core::config::dir().map(|dir| dir.join("logs")))?;
    logs.dump_on_panic();
    let start = Instant::now();
    let result = run(args);
    // The capture may notice the loss first and end the daemon with an error of its own.
    let lost = result.is_err() && !platform::input_allowed();
    if lost || PERMISSION_LOST.load(Ordering::SeqCst) {
        tracing::warn!("stopped without the Accessibility permission; the next start waits for it");
        // Not a success, or launchd would not start the daemon again.
        anyhow::bail!("the Accessibility permission was taken away");
    }
    match &result {
        Ok(()) => tracing::info!("stopped"),
        Err(e) => {
            tracing::error!("stopped: {e:#}");
            // A daemon that could not start (port taken, mistake in config.toml) has said
            // everything in the log; when the window tries again it would fill the folder.
            if start.elapsed() > STARTUP {
                logs.dump(&format!("{e:?}"));
            }
        }
    }
    result
}

fn run(args: args::Args) -> anyhow::Result<()> {
    tracing::info!(
        version = env!("CARGO_PKG_VERSION"),
        proto = nb_protocol::PROTO_VERSION,
        "nexora-bridge-daemon starting"
    );

    let mut config = Config::load()?;
    if let Some(port) = args.port {
        config.port = port;
    }
    *settings().lock().unwrap_or_else(|e| e.into_inner()) = config.clone();

    if let Some(others) = platform::other_kvm().filter(|o| !o.is_empty()) {
        tracing::warn!(
            "{} is running too and can disturb the mouse at the edge: quit it",
            others.join(" and ")
        );
    }

    let stop = stop_flag();
    let s = stop.clone();
    ctrlc::set_handler(move || s.store(true, Ordering::Relaxed))?;

    match args.mode {
        Mode::Pair(ip) => pair(ip, &config)?,
        Mode::Link(ip) => link(ip, config, &stop)?,
        Mode::Listen { allow, dry_run } => {
            let identity = Arc::new(identity()?);
            let (trust, allow, discovery) = if allow.is_loopback() {
                (Trust::Any, Allow::Loopback, None)
            } else {
                let target = Target::choose(Some(allow), &Peers::load()?)?;
                let discovery = announce(&identity, config.port);
                (target.trust, Allow::Ip(allow), discovery)
            };
            let (mut net, mut receiver) = listen(&identity, trust, allow, &config, dry_run)?;
            // Tools and tests on loopback need no UI, and a second daemon must not fail on it.
            let _ui = (allow != Allow::Loopback).then(|| {
                serve_ui(
                    &identity,
                    "listen",
                    &config,
                    receiver.link(),
                    discovery.clone(),
                    None,
                )
            });
            let _power = watch_power(receiver.link());
            watch_permission(receiver.link());
            keep_layout(receiver.link());
            watch_config(receiver.link());
            // On loopback anyone on this computer could connect; tools need no clipboard.
            if !dry_run && allow != Allow::Loopback {
                sync_clipboard(&config, &receiver.link(), None, net.clipboard());
            }
            serve(&mut net, &mut receiver, &stop)?;
        }
        Mode::Peer(ip) => {
            let target = Target::choose(ip, &Peers::load()?)?;
            let identity = Arc::new(identity()?);
            let discovery = target
                .peer
                .as_ref()
                .and_then(|_| announce(&identity, config.port));
            let link = Arc::new(Link::new(layout()));
            let _ui = serve_ui(
                &identity,
                "peer",
                &config,
                link.clone(),
                discovery.clone(),
                None,
            );
            let _power = watch_power(link.clone());
            watch_permission(link.clone());
            keep_layout(link.clone());
            watch_config(link.clone());
            control(&identity, &target, discovery, config, None, &link, &stop)?
        }
        Mode::CaptureDryRun => dry_run::run(&stop)?,
    }
    Ok(())
}

/// The settings as they are now. The UI and config.toml change them while the daemon runs.
fn settings() -> Arc<Mutex<Config>> {
    static SETTINGS: std::sync::OnceLock<Arc<Mutex<Config>>> = std::sync::OnceLock::new();
    SETTINGS.get_or_init(Arc::default).clone()
}

/// Without it, edits by hand count after a restart.
fn watch_config(link: Arc<Link>) {
    let Some(dir) = nb_core::config::dir() else {
        return;
    };
    if let Err(e) = Watch::new(settings()).start(dir, link) {
        tracing::warn!("changes in config.toml are not noticed: {e}");
    }
}

/// Ends the daemon when set: by Ctrl+C, by the UI, or when one half of it fails.
fn stop_flag() -> Arc<AtomicBool> {
    static STOP: std::sync::OnceLock<Arc<AtomicBool>> = std::sync::OnceLock::new();
    STOP.get_or_init(Arc::default).clone()
}

type LocalReceiver = Receiver<Box<dyn InputInjector>, platform::Screens>;

/// Both directions. The receiver has its own thread, so that injecting never waits for
/// capturing.
fn link(ip: Option<IpAddr>, mut config: Config, stop: &AtomicBool) -> anyhow::Result<()> {
    let identity = Arc::new(identity()?);
    let (ui, announced) = if ip.is_none_or(|ip| !ip.is_loopback()) && Peers::load()?.is_empty() {
        match idle(&identity, &config, stop) {
            Some(idle) => idle,
            None => return Ok(()),
        }
    } else {
        (None, None)
    };
    let Some((ui, announced)) = wait_for_permission(&identity, &config, stop, ui, announced) else {
        return Ok(());
    };
    // The UI may have changed them during the wait. The port is announced already.
    config = Config {
        port: config.port,
        ..settings().lock().unwrap_or_else(|e| e.into_inner()).clone()
    };
    let target = Target::choose(ip, &Peers::load()?)?;
    let discovery = target
        .peer
        .as_ref()
        .and_then(|_| announced.or_else(|| announce(&identity, config.port)));
    let (mut net, mut receiver) = listen(
        &identity,
        target.trust.clone(),
        target.allow(),
        &config,
        false,
    )?;
    let link = receiver.link();
    let _ui = serve_ui(
        &identity,
        "link",
        &config,
        link.clone(),
        discovery.clone(),
        ui,
    );
    let _power = watch_power(link.clone());
    watch_permission(link.clone());
    keep_layout(link.clone());
    watch_config(link.clone());
    let clips = net.clipboard();
    std::thread::scope(|s| {
        let served = s.spawn(move || {
            let result = serve(&mut net, &mut receiver, stop);
            // One half alone would leave the user without a way back.
            stop.store(true, Ordering::Relaxed);
            result
        });
        let result = control(&identity, &target, discovery, config, clips, &link, stop);
        stop.store(true, Ordering::Relaxed);
        served.join().expect("receiver thread panicked")?;
        result
    })
}

/// How often an idle daemon looks for a new peer.
const IDLE_LOOK: Duration = Duration::from_millis(500);

/// Not paired yet: announce this computer and serve the UI, so that the user can pair from
/// it, or with `--pair` from a terminal; then go on as `--link` with that UI server and
/// announcement. `None`: stopped first.
fn idle(
    identity: &Arc<Identity>,
    config: &Config,
    stop: &AtomicBool,
) -> Option<(Option<UiServer>, Option<Arc<Discovery>>)> {
    tracing::info!("not paired with any computer yet: pair from the UI, or run --pair");
    let discovery = announce(identity, config.port);
    let ui = serve_ui(
        identity,
        "idle",
        config,
        Arc::new(Link::new(layout())),
        discovery.clone(),
        None,
    );
    loop {
        if stop.load(Ordering::Relaxed) {
            return None;
        }
        match Peers::load() {
            Ok(peers) if !peers.is_empty() => break,
            Ok(_) => {}
            Err(e) => tracing::warn!("{e:#}"),
        }
        std::thread::sleep(IDLE_LOOK);
    }
    tracing::info!("paired; starting as --link");
    Some((ui, discovery))
}

/// How often to look whether the user has granted the permission.
const PERMISSION_LOOK: Duration = Duration::from_secs(2);

/// On macOS, without Accessibility nothing can be captured or injected. Instead of failing
/// (launchd would only start the daemon again and again), ask macOS once and wait, with the
/// UI served so that it can say what is missing; `daemon.stop` still works. `None` if the
/// daemon was stopped while waiting.
fn wait_for_permission(
    identity: &Arc<Identity>,
    config: &Config,
    stop: &AtomicBool,
    ui: Option<UiServer>,
    announced: Option<Arc<Discovery>>,
) -> Option<(Option<UiServer>, Option<Arc<Discovery>>)> {
    if platform::request_input() {
        return Some((ui, announced));
    }
    tracing::warn!(
        "waiting for the Accessibility permission: allow nexora-bridge-daemon in System \
         Settings > Privacy & Security > Accessibility"
    );
    let announced = announced.or_else(|| announce(identity, config.port));
    let link = Arc::new(Link::new(layout()));
    link.permission_lost.store(1, Ordering::SeqCst);
    let ui = serve_ui(identity, "link", config, link, announced.clone(), ui);
    while !platform::input_allowed() {
        if stop.load(Ordering::Relaxed) {
            return None;
        }
        std::thread::sleep(PERMISSION_LOOK);
    }
    tracing::info!("the Accessibility permission is granted; starting");
    Some((ui, announced))
}

/// Where the other computer is, from layout.toml.
fn layout() -> Layout {
    nb_core::config::dir()
        .map_or(Ok(Layout::default()), |dir| Layout::load(&dir))
        .inspect_err(|e| {
            tracing::warn!("{e:#}; the other computer is taken to be on the default side")
        })
        .unwrap_or_default()
}

/// How often to look whether the other computer has changed the layout.
const LAYOUT_LOOK: Duration = Duration::from_millis(500);

/// Write a layout that came from the other computer to layout.toml. On a thread of its own:
/// disk I/O stays off the input path.
fn keep_layout(link: Arc<Link>) {
    let Some(dir) = nb_core::config::dir() else {
        return;
    };
    let mut saved = link.layout.get();
    let keep = move || loop {
        std::thread::sleep(LAYOUT_LOOK);
        let now = link.layout.get();
        if now == saved {
            continue;
        }
        saved = now;
        if let Err(e) = now.save(&dir) {
            tracing::warn!("the layout is forgotten when the daemon ends: {e:#}");
        }
    };
    if let Err(e) = std::thread::Builder::new()
        .name("layout-keeper".into())
        .spawn(keep)
    {
        tracing::warn!("a layout from the other computer is not saved: {e}");
    }
}

/// Stops the UI server when dropped.
struct UiServer {
    stop: Arc<AtomicBool>,
    current: Arc<ipc::Current>,
}

impl Drop for UiServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// Serve the UI (docs/IPC.md). The daemon works without it, so a failure is only a warning.
/// `ui`: the server an idle daemon runs already; its UIs carry on with the new state.
fn serve_ui(
    identity: &Arc<Identity>,
    mode: &'static str,
    config: &Config,
    link: Arc<Link>,
    discovery: Option<Arc<Discovery>>,
    ui: Option<UiServer>,
) -> Option<UiServer> {
    let me = identity.device_id().to_string();
    let found = discovery.clone();
    let discover = move || {
        let Some(discovery) = &found else {
            return Vec::new();
        };
        discovery
            .peers()
            .into_iter()
            .filter(|p| p.id != me)
            .map(|p| {
                let mut addrs: Vec<IpAddr> = Vec::new();
                for ip in p.addrs.iter().map(|a| a.ip()) {
                    if !addrs.contains(&ip) {
                        addrs.push(ip);
                    }
                }
                addrs.sort_by_key(|ip| !ip.is_ipv4());
                ipc::Found {
                    id: p.id,
                    name: p.name,
                    os: p.os,
                    addrs,
                }
            })
            .collect()
    };
    let port = pairing::port(config.port);
    let pairing = Pairing::new(
        identity.clone(),
        port,
        port,
        nb_core::config::dir().map(|dir| dir.join(peers::FILE)),
        Box::new(|| {}),
    );
    let peers = move || {
        let paired = Peers::load().map(|p| p.0).unwrap_or_default();
        paired
            .into_iter()
            .map(|p| {
                let id = p.key.device_id().to_string();
                let seen = discovery.as_ref().and_then(|d| d.find(&id));
                ipc::PeerView {
                    name: seen.as_ref().map(|s| s.name.clone()),
                    os: seen.as_ref().map(|s| s.os.clone()),
                    addr: seen
                        .as_ref()
                        .and_then(|s| s.addrs.first().map(|a| a.ip()))
                        .or(p.addr),
                    found: seen.is_some(),
                    id,
                }
            })
            .collect()
    };
    let context = ipc::Context {
        link,
        device: ipc::Device {
            id: identity.device_id().to_string(),
            name: hostname(),
            os: std::env::consts::OS.into(),
        },
        mode,
        config: settings(),
        dir: nb_core::config::dir(),
        peers: Box::new(peers),
        displays: Box::new(|| platform::Screens.displays()),
        discover: Box::new(discover),
        pairing: Some(pairing),
        other_kvm: Box::new(platform::other_kvm),
        public_network: Box::new(platform::public_network),
        diag: Default::default(),
        stop: stop_flag(),
    };
    if let Some(ui) = ui {
        ui.current.replace(context);
        return Some(ui);
    }
    let endpoint = ipc::endpoint()?;
    let listener = match ipc::bind(&endpoint) {
        Ok(listener) => listener,
        Err(e) => {
            tracing::warn!("the UI cannot connect to this daemon: {e}");
            return None;
        }
    };
    let stop = Arc::new(AtomicBool::new(false));
    let current = ipc::Current::new(context);
    ipc::serve(listener, current.clone(), stop.clone());
    tracing::info!(%endpoint, "the UI can connect");
    Some(UiServer { stop, current })
}

/// Without it the heartbeat still notices the sleep, only later.
fn watch_power(link: Arc<Link>) -> Option<Box<dyn std::any::Any>> {
    let watch = platform::watch_power(Box::new(move |event| {
        link.power(event);
        // The log only queues the line, so the thread that watches is not held up.
        match event {
            PowerEvent::ScreenLocked => {
                tracing::info!("the lock screen is on; this computer keeps its own input")
            }
            PowerEvent::ScreenUnlocked => tracing::info!("the lock screen is off"),
            PowerEvent::Suspend | PowerEvent::Resume => {}
        }
    }));
    watch
        .inspect(|_| tracing::info!("watching for sleep and wake-up"))
        .inspect_err(|e| tracing::warn!("sleep and wake-up are not noticed: {e}"))
        .ok()
}

/// How often to ask macOS whether the Accessibility permission is still there. Each time
/// costs a child process, about 14 ms of CPU with macOS's part.
const PERMISSION_POLL: Duration = Duration::from_secs(2);

/// How long the daemon may take to stop after it has lost the permission.
const PERMISSION_STOP: Duration = Duration::from_secs(2);

/// Set when the daemon ends because the permission was taken away.
static PERMISSION_LOST: AtomicBool = AtomicBool::new(false);

/// End the daemon when the permission to capture and inject is taken away while it runs. An
/// event tap without the permission can hold up all input of the Mac, and macOS removes it at
/// the latest with its process. launchd starts the daemon again, which then waits for the
/// permission (`wait_for_permission`). On a thread of its own, so the question never waits on
/// the input path. Only macOS can take it away.
fn watch_permission(link: Arc<Link>) {
    if !cfg!(target_os = "macos") {
        return;
    }
    let watch = move || {
        // Asked twice before stopping, so that one wrong answer costs no restart.
        while platform::input_allowed() || platform::input_allowed() {
            std::thread::sleep(PERMISSION_POLL);
        }
        PERMISSION_LOST.store(true, Ordering::SeqCst);
        // Control returns to this computer.
        link.permission_lost.fetch_add(1, Ordering::SeqCst);
        link.waker.wake();
        stop_flag().store(true, Ordering::Relaxed);
        tracing::warn!("the Accessibility permission was taken away: stopping");
        std::thread::sleep(PERMISSION_STOP);
        // Still here: a thread hangs, perhaps in a call to macOS.
        std::process::exit(1);
    };
    if let Err(e) = std::thread::Builder::new()
        .name("permission-watch".into())
        .spawn(watch)
    {
        tracing::warn!("a lost Accessibility permission is not noticed: {e}");
    }
}

/// Without it only the keyboard and mouse are shared.
fn sync_clipboard(
    config: &Config,
    link: &Link,
    outgoing: Option<ClipLink>,
    incoming: Option<ClipLink>,
) {
    let limit = config.clipboard_limit;
    if limit == 0 {
        tracing::info!("the clipboard is not synced: turned off in config.toml");
    }
    let started = platform::clipboard()
        .map_err(anyhow::Error::from)
        .and_then(|c| Ok(clipboard::start(c, link, outgoing, incoming, limit)?));
    if let Err(e) = started {
        tracing::warn!("the clipboard is not synced: {e}");
    }
}

fn listen(
    identity: &Identity,
    trust: Trust,
    allow: Allow,
    config: &Config,
    dry_run: bool,
) -> anyhow::Result<(QuicReceiver, LocalReceiver)> {
    let port = config.port;
    let held = Held::default();
    let injector: Box<dyn InputInjector> = if dry_run {
        Box::new(platform::NullInjector)
    } else {
        let injector = platform::injector().context(platform::INJECT_HELP)?;
        release_on_panic(held.clone());
        injector
    };
    let net = QuicReceiver::bind(identity, trust, allow, port, POLL)
        .with_context(|| format!("could not listen on UDP port {port}"))?;
    tracing::info!(?allow, port, dry_run, "listening");
    if allow == Allow::Loopback {
        tracing::info!("only this computer can connect");
    }
    Ok((
        net,
        Receiver::new(
            injector,
            platform::Screens,
            held,
            layout(),
            config.remap.clone(),
        ),
    ))
}

fn control(
    identity: &Identity,
    target: &Target,
    discovery: Option<Arc<Discovery>>,
    config: Config,
    incoming: Option<ClipLink>,
    link: &Link,
    stop: &AtomicBool,
) -> anyhow::Result<()> {
    let mut capture = platform::capture().context(platform::CAPTURE_HELP)?;
    let resolve = target.resolver(discovery, link.peer_at.clone(), config.port);
    let mut net = QuicSender::connect_with(identity, target.trust.clone(), resolve)?;
    if target.peer.is_some() {
        sync_clipboard(&config, link, net.clipboard(), incoming);
    }
    // `sender::run` sets the edge from the layout in `link`.
    let mut router = Router::new(None, config.return_hotkeys);
    let (tx, rx) = crossbeam_channel::bounded(sender::CHANNEL_CAPACITY);
    capture.start(tx)?;
    tracing::info!(
        device = ?target.device_id(),
        ip = ?target.ip,
        "controlling: push the cursor against the edge to switch"
    );
    let remote = net.remote_handle();
    let result = std::thread::scope(|s| {
        if let Some(peer) = &target.peer {
            s.spawn(|| remember(peer.clone(), &remote, stop));
        }
        let result = sender::run(
            &mut net,
            &*capture,
            &platform::Screens,
            &rx,
            &mut router,
            link,
            stop,
        );
        // Ends `remember` too.
        stop.store(true, Ordering::Relaxed);
        result
    });
    capture.set_grab(false);
    capture.stop();
    Ok(result?)
}

/// Write the paired computer's new address to peers.toml, so that it is tried first when
/// mDNS finds nothing. On a thread of its own: disk I/O stays off the input path.
fn remember(mut peer: Peer, remote: &Mutex<Option<SocketAddr>>, stop: &AtomicBool) {
    while !stop.load(Ordering::Relaxed) {
        std::thread::sleep(Duration::from_millis(500));
        let ip = remote.lock().ok().and_then(|r| r.map(|a| a.ip()));
        let Some(ip) = ip.filter(|ip| peer.addr != Some(*ip)) else {
            continue;
        };
        peer.addr = Some(ip);
        let saved = Peers::load().and_then(|mut peers| {
            // Only an entry that is still there: the user may have removed it.
            if let Some(p) = peers.0.iter_mut().find(|p| p.key == peer.key) {
                p.addr = Some(ip);
                peers.save()?;
            }
            Ok(())
        });
        match saved {
            Ok(()) => tracing::info!(%ip, "the paired computer's address is remembered"),
            Err(e) => tracing::warn!("could not remember the paired computer's address: {e:#}"),
        }
    }
}

/// Announce this daemon with mDNS and find the paired one. Without it the address from
/// the command line or peers.toml is still tried, so a failure is only a warning.
fn announce(identity: &Identity, port: u16) -> Option<Arc<Discovery>> {
    let me = Announcement {
        id: identity.device_id().to_string(),
        name: hostname(),
        os: std::env::consts::OS.into(),
        port,
    };
    match Discovery::start(&me) {
        Ok(discovery) => Some(Arc::new(discovery)),
        Err(e) => {
            tracing::warn!(
                "mDNS does not work, so a new address of the paired computer is not found: {e}"
            );
            None
        }
    }
}

/// A readable name for other computers. Only shown, never trusted.
fn hostname() -> String {
    std::env::var("COMPUTERNAME")
        .ok()
        .or_else(|| {
            let out = std::process::Command::new("hostname").output().ok()?;
            Some(String::from_utf8_lossy(&out.stdout).trim().to_owned())
        })
        .map(|name| name.trim_end_matches(".local").to_owned())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "unknown".into())
}

fn pair(ip: IpAddr, config: &Config) -> anyhow::Result<()> {
    use pairing::{ANSWER_TIME, PAIR_TIME};
    let identity = identity()?;
    let port = pairing::port(config.port);
    let peer = SocketAddr::from((ip, port));
    println!("Pairing with {ip}. On the other computer, pair with this one from the Nexora Bridge window, or run `nexora-bridge-daemon --pair <this computer's IP>`, now.");
    let paired = nb_net::pair(
        &identity,
        port,
        peer,
        PAIR_TIME,
        ANSWER_TIME,
        &Cancel::default(),
        |code, id| {
            println!();
            println!("    Code: {code}");
            println!();
            println!("Other computer: device {id}");
            println!(
                "Answer on both computers within {} s.",
                ANSWER_TIME.as_secs()
            );
            ask("Does the other computer show the same code? [y/N] ")
        },
    )?;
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
