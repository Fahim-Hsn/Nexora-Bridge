//! The local socket the UI talks to (docs/IPC.md): JSON-RPC 2.0, one object per line.
//!
//! It runs on threads of its own, one per connection, and only reads what the input threads
//! publish with atomic stores ([`crate::status`]), so nothing on the input path waits for it.

use std::io::{self, BufRead, BufReader, ErrorKind, Read, Write};
use std::net::IpAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crossbeam_channel::{bounded, Sender, TrySendError};
use interprocess::local_socket::prelude::*;
use interprocess::local_socket::{
    GenericFilePath, GenericNamespaced, Listener, ListenerNonblockingMode, ListenerOptions, Name,
    Stream,
};
use nb_platform::Display;
use serde_json::{json, Value};

use crate::config::{Config, Settings};
use crate::layout::{Side, MAX_SHIFT};
use crate::pairing::{self, Event, Pairing};
use crate::peers::{self, Peers};
use crate::session::State;
use crate::status::{state_name, uptime_ms, DirectionView};
use crate::{Link, Switch};

/// Raised by a change that breaks a UI built against an older docs/IPC.md.
pub const IPC_VERSION: u32 = 1;
/// The longest line either side may send.
pub const MAX_LINE: usize = 1 << 20;
/// Name of the pipe on Windows, `\\.\pipe\nexora-bridge`.
const PIPE: &str = "nexora-bridge";
/// Name of the socket file elsewhere, next to config.toml.
const SOCKET: &str = "nb.sock";
/// How often a subscription looks for changes.
const LOOK: Duration = Duration::from_millis(100);
/// Round trips are pushed at most this often.
const RTT_EVERY: Duration = Duration::from_millis(500);
/// How often a subscription looks for other mouse sharing programs.
const KVM_EVERY: Duration = Duration::from_secs(5);
/// How often `activity` is pushed while a direction is active.
const ACTIVITY_EVERY: Duration = Duration::from_secs(1);
/// Lines waiting for a slow UI. A UI that falls this far behind is cut off.
const QUEUE: usize = 256;

/// Error codes of docs/IPC.md.
pub mod code {
    pub const PARSE_ERROR: i64 = -32700;
    pub const INVALID_REQUEST: i64 = -32600;
    pub const METHOD_NOT_FOUND: i64 = -32601;
    pub const INVALID_PARAMS: i64 = -32602;
    pub const BUSY: i64 = 1;
    pub const NOT_PAIRED: i64 = 2;
    pub const PEER_UNREACHABLE: i64 = 3;
    pub const TIMED_OUT: i64 = 4;
    pub const REFUSED: i64 = 5;
    pub const INVALID_CONFIG: i64 = 6;
    pub const IO: i64 = 7;
    pub const UNSUPPORTED: i64 = 8;
}

/// This computer, as the UI shows it.
#[derive(Debug, Clone)]
pub struct Device {
    pub id: String,
    pub name: String,
    pub os: String,
}

/// A paired computer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeerView {
    pub id: String,
    pub name: Option<String>,
    pub os: Option<String>,
    pub addr: Option<IpAddr>,
    /// Seen on the LAN through mDNS right now.
    pub found: bool,
}

/// A computer announcing itself on the LAN.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub id: String,
    pub name: String,
    pub os: String,
    /// IPv4 first.
    pub addrs: Vec<IpAddr>,
}

/// What the server answers from. The closures ask the parts of the daemon that are not
/// shared otherwise.
pub struct Context {
    pub link: Arc<Link>,
    pub device: Device,
    /// `link`, `peer`, `listen` or `idle`.
    pub mode: &'static str,
    /// As the daemon runs; `config.set` changes the file and this, not the running daemon.
    pub config: Mutex<Config>,
    /// Where config.toml and layout.toml are written. `None`: nowhere, they cannot be set.
    pub dir: Option<PathBuf>,
    pub peers: Box<dyn Fn() -> Vec<PeerView> + Send + Sync>,
    pub displays: Box<dyn Fn() -> Vec<Display> + Send + Sync>,
    /// Everything on the LAN right now, this computer left out.
    pub discover: Box<dyn Fn() -> Vec<Found> + Send + Sync>,
    /// `None`: this daemon cannot pair (no device key it may share, as on loopback).
    pub pairing: Option<Arc<Pairing>>,
    /// Other mouse and keyboard sharing programs that run now. `None`: it cannot tell.
    pub other_kvm: Box<dyn Fn() -> Option<Vec<&'static str>> + Send + Sync>,
    pub diag: crate::diag::Diag,
    /// Set by `daemon.stop`; the daemon then ends as after Ctrl+C.
    pub stop: Arc<AtomicBool>,
}

/// The context the server answers from. An idle daemon replaces it once it has paired, and
/// the UIs that are connected carry on with the new one.
pub struct Current(RwLock<Arc<Context>>);

impl Current {
    pub fn new(context: Context) -> Arc<Self> {
        Arc::new(Self(RwLock::new(Arc::new(context))))
    }

    pub fn get(&self) -> Arc<Context> {
        self.0.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn replace(&self, context: Context) {
        *self.0.write().unwrap_or_else(|e| e.into_inner()) = Arc::new(context);
    }
}

/// Where the daemon listens: the pipe name on Windows, the socket path elsewhere.
pub fn endpoint() -> Option<String> {
    if cfg!(windows) {
        Some(PIPE.into())
    } else {
        let path: PathBuf = crate::config::dir()?.join(SOCKET);
        Some(path.to_string_lossy().into_owned())
    }
}

fn name(endpoint: &str) -> io::Result<Name<'_>> {
    if cfg!(windows) {
        endpoint.to_ns_name::<GenericNamespaced>()
    } else {
        endpoint.to_fs_name::<GenericFilePath>()
    }
}

/// Connect as a client, as the UI does.
pub fn connect(endpoint: &str) -> io::Result<Stream> {
    Stream::connect(name(endpoint)?)
}

/// Listen at `endpoint`. Only the user running the daemon may connect: on Windows the pipe
/// gets a security descriptor for that user; on macOS the socket lives in a folder of the user
/// (`~/Library/Application Support`), which others cannot enter.
pub fn bind(endpoint: &str) -> io::Result<Listener> {
    if !cfg!(windows) {
        if let Some(dir) = std::path::Path::new(endpoint).parent() {
            std::fs::create_dir_all(dir)?;
        }
    }
    match options(endpoint)?.create_sync() {
        // A socket file left behind by a daemon that crashed: nobody answers on it.
        Err(e) if e.kind() == ErrorKind::AddrInUse && !cfg!(windows) => {
            if connect(endpoint).is_ok() {
                return Err(io::Error::new(
                    ErrorKind::AddrInUse,
                    "another daemon serves the UI already",
                ));
            }
            std::fs::remove_file(endpoint)?;
            options(endpoint)?.create_sync()
        }
        result => result,
    }
}

fn options(endpoint: &str) -> io::Result<ListenerOptions<'_>> {
    let options = ListenerOptions::new()
        .name(name(endpoint)?)
        .nonblocking(ListenerNonblockingMode::Accept);
    owner_only(options)
}

#[cfg(windows)]
fn owner_only(options: ListenerOptions<'_>) -> io::Result<ListenerOptions<'_>> {
    use interprocess::os::windows::local_socket::ListenerOptionsExt;
    use interprocess::os::windows::security_descriptor::SecurityDescriptor;
    // Full access for the user who runs the daemon and for SYSTEM; the default would let every
    // user open it for reading. The user is named by SID, not as the owner: a daemon with
    // administrator rights creates things owned by the Administrators group, and the window,
    // which has no such rights, could not connect.
    let user = nb_platform_win::user_sid()?;
    let sddl = widestring::U16CString::from_str(format!("D:P(A;;GA;;;{user})(A;;GA;;;SY)"))
        .map_err(|e| io::Error::new(ErrorKind::InvalidInput, e))?;
    Ok(options.security_descriptor(SecurityDescriptor::deserialize(&sddl)?))
}

#[cfg(not(windows))]
fn owner_only(options: ListenerOptions<'_>) -> io::Result<ListenerOptions<'_>> {
    Ok(options)
}

/// Serve connections on a thread of its own until `stop` is set.
pub fn serve(listener: Listener, current: Arc<Current>, stop: Arc<AtomicBool>) -> JoinHandle<()> {
    std::thread::Builder::new()
        .name("ipc".into())
        .spawn(move || {
            while !stop.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok(stream) => {
                        // On macOS an accepted socket inherits the listener's non-blocking
                        // mode; the connection reads blocking.
                        if let Err(e) = stream.set_nonblocking(false) {
                            tracing::warn!("the UI cannot connect: {e}");
                            continue;
                        }
                        let current = current.clone();
                        let stop = stop.clone();
                        let _ = std::thread::Builder::new()
                            .name("ipc-client".into())
                            .spawn(move || connection(stream, &current, &stop));
                    }
                    Err(e) if e.kind() == ErrorKind::WouldBlock => {
                        std::thread::sleep(LOOK);
                    }
                    Err(e) => {
                        tracing::warn!("the UI cannot connect: {e}");
                        std::thread::sleep(Duration::from_secs(1));
                    }
                }
            }
        })
        .expect("could not start the IPC thread")
}

/// One UI. Requests are answered in order; notifications go out between the answers.
fn connection(stream: Stream, current: &Arc<Current>, stop: &AtomicBool) {
    let stream = Shared(Arc::new(stream));
    let mut send = stream.clone();
    let (out, lines) = bounded::<String>(QUEUE);
    let writer = std::thread::spawn(move || {
        for mut line in lines {
            line.push('\n');
            if send.write_all(line.as_bytes()).is_err() {
                break;
            }
        }
    });
    let subscribed = Arc::new(AtomicBool::new(false));
    let mut reader = BufReader::new(stream);
    let mut line = Vec::new();
    while !stop.load(Ordering::Relaxed) {
        line.clear();
        match read_line(&mut reader, &mut line) {
            Ok(true) => {}
            Ok(false) | Err(_) => break,
        }
        let (answer, close) = handle(&line, current, &subscribed, &out);
        if let Some(answer) = answer {
            if !push(&out, answer) {
                break;
            }
        }
        if close {
            break;
        }
    }
    subscribed.store(false, Ordering::Relaxed);
    drop(out);
    let _ = writer.join();
}

/// One stream, read on one thread and written on another: `&Stream` does both.
#[derive(Clone)]
pub struct Shared(Arc<Stream>);

impl Read for Shared {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        (&*self.0).read(buf)
    }
}

impl Write for Shared {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        (&*self.0).write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        (&*self.0).flush()
    }
}

/// One line without its `\n`. `Ok(false)` at the end of the stream. A line over
/// [`MAX_LINE`] is an error.
fn read_line(reader: &mut impl BufRead, line: &mut Vec<u8>) -> io::Result<bool> {
    let read = reader
        .by_ref()
        .take(MAX_LINE as u64 + 1)
        .read_until(b'\n', line)?;
    if read == 0 {
        return Ok(false);
    }
    if line.last() == Some(&b'\n') {
        line.pop();
    } else if line.len() > MAX_LINE {
        return Err(io::Error::new(ErrorKind::InvalidData, "line too long"));
    }
    Ok(true)
}

/// `false` if the UI is gone or too slow to keep up.
fn push(out: &Sender<String>, message: Value) -> bool {
    match out.try_send(message.to_string()) {
        Ok(()) => true,
        Err(TrySendError::Full(_)) => {
            tracing::warn!("the UI does not read its messages; closing its connection");
            false
        }
        Err(TrySendError::Disconnected(_)) => false,
    }
}

/// The answer to one line, if it needs one, and whether to close the connection after it.
fn handle(
    line: &[u8],
    current: &Arc<Current>,
    subscribed: &Arc<AtomicBool>,
    out: &Sender<String>,
) -> (Option<Value>, bool) {
    let request: Value = match serde_json::from_slice(line) {
        Ok(value) => value,
        Err(e) => {
            let answer = error(Value::Null, code::PARSE_ERROR, &e.to_string());
            return (Some(answer), true);
        }
    };
    let id = request.get("id").cloned();
    let method = request.get("method").and_then(Value::as_str);
    let (Some(method), Some("2.0")) = (method, request.get("jsonrpc").and_then(Value::as_str))
    else {
        let answer = error(
            id.unwrap_or(Value::Null),
            code::INVALID_REQUEST,
            "not a JSON-RPC 2.0 request",
        );
        return (Some(answer), false);
    };
    let params = request.get("params").cloned().unwrap_or(Value::Null);
    let result = call(method, &params, current, subscribed, out);
    // A request without an id is a notification: no answer, not even an error.
    let answer = id.map(|id| match result {
        Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
        Err((code, message)) => error(id, code, &message),
    });
    (answer, false)
}

fn error(id: Value, code: i64, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

type Answer = Result<Value, (i64, String)>;

fn call(
    method: &str,
    params: &Value,
    current: &Arc<Current>,
    subscribed: &Arc<AtomicBool>,
    out: &Sender<String>,
) -> Answer {
    let context = &*current.get();
    match method {
        "status.get" => Ok(status(context)),
        "status.subscribe" => {
            if !subscribed.swap(true, Ordering::Relaxed) {
                // The first `status` goes out after this answer: the pusher waits for its turn
                // on the same queue.
                let (subscribed, out, current) = (subscribed.clone(), out.clone(), current.clone());
                std::thread::spawn(move || push_status(&current, &subscribed, &out));
            }
            Ok(json!({"subscribed": true}))
        }
        "clipboard.get" => {
            let config = context.config();
            let recent: Vec<Value> = context.link.clip.recent().iter().map(crossed).collect();
            Ok(json!({
                "enabled": config.clipboard_limit > 0 && !context.link.clip.is_paused(),
                "limit_mb": config.settings().clipboard_mb,
                "recent": recent,
            }))
        }
        "clipboard.set" => {
            let enabled = param(params, "enabled", Value::as_bool)?;
            if enabled && context.config().clipboard_limit == 0 {
                return Err((
                    code::INVALID_CONFIG,
                    "clipboard_mb: 0 turns the sync off; set it with config.set and restart".into(),
                ));
            }
            context.link.clip.set_paused(!enabled);
            Ok(json!({"ok": true}))
        }
        "status.unsubscribe" => {
            subscribed.store(false, Ordering::Relaxed);
            Ok(json!({"subscribed": false}))
        }
        "peers.list" => Ok(json!({"peers": peers(context)})),
        "peers.discover" => Ok(discover(context)),
        "peers.pair" => pair(params, context, out),
        "peers.confirm" => {
            let accept = param(params, "accept", Value::as_bool)?;
            if pairing_of(context)?.confirm(accept) {
                Ok(json!({"ok": true}))
            } else {
                Err((
                    code::INVALID_REQUEST,
                    "no pairing waits for an answer".into(),
                ))
            }
        }
        "peers.cancel" => {
            pairing_of(context)?.cancel();
            Ok(json!({"ok": true}))
        }
        "peers.remove" => remove(params, context),
        "layout.get" => Ok(layout(context)),
        "layout.set" => set_layout(params, context),
        "config.get" => {
            serde_json::to_value(context.config().settings()).map_err(|e| (code::IO, e.to_string()))
        }
        "config.set" => set_config(params, context),
        "daemon.stop" => {
            tracing::info!("the UI asked the daemon to stop");
            context.stop.store(true, Ordering::Relaxed);
            Ok(json!({"ok": true}))
        }
        "control.switch" => switch(params, context),
        "control.lock" => {
            let locked = param(params, "locked", Value::as_bool)?;
            context.link.locked.store(locked, Ordering::Relaxed);
            Ok(json!({"ok": true}))
        }
        "diag.run" => {
            let context = current.get();
            if !context.diag.begin() {
                return Err((code::BUSY, "the checks are running already".into()));
            }
            let out = out.clone();
            std::thread::spawn(move || {
                let tell = |params: Value| {
                    push(
                        &out,
                        json!({"jsonrpc": "2.0", "method": "diag", "params": params}),
                    );
                };
                let results = crate::diag::run(&context, &tell);
                context.diag.end(results);
                tell(json!({"done": true}));
            });
            Ok(json!({"started": true}))
        }
        "diag.export" => {
            let folder = param(params, "path", Value::as_str)?;
            crate::diag::export(context, std::path::Path::new(folder))
                .map(|file| json!({"file": file}))
                .map_err(|e| (code::IO, format!("{folder}: {e}")))
        }
        _ => Err((code::METHOD_NOT_FOUND, format!("unknown method {method}"))),
    }
}

/// A required parameter, or `invalid_params` naming it.
fn param<'a, T>(
    params: &'a Value,
    field: &str,
    get: impl Fn(&'a Value) -> Option<T>,
) -> Result<T, (i64, String)> {
    params.get(field).and_then(get).ok_or_else(|| {
        (
            code::INVALID_PARAMS,
            format!("missing or wrong \"{field}\""),
        )
    })
}

fn switch(params: &Value, context: &Context) -> Answer {
    match param(params, "to", Value::as_str)? {
        "local" => context.link.request(Switch::ToLocal),
        "peer" => {
            let Some(outgoing) = context.link.outgoing.read() else {
                return Err((
                    code::NOT_PAIRED,
                    "this daemon does not control the other computer".into(),
                ));
            };
            if !matches!(outgoing.state, State::Connected | State::Active) {
                return Err((
                    code::PEER_UNREACHABLE,
                    "the other computer does not answer".into(),
                ));
            }
            context.link.request(Switch::ToPeer);
        }
        _ => {
            return Err((
                code::INVALID_PARAMS,
                "\"to\" must be \"peer\" or \"local\"".into(),
            ))
        }
    }
    Ok(json!({"ok": true}))
}

fn set_layout(params: &Value, context: &Context) -> Answer {
    let side: Side = params
        .get("peer_side")
        .cloned()
        .and_then(|v| serde_json::from_value(v).ok())
        .ok_or_else(|| {
            (
                code::INVALID_PARAMS,
                "\"peer_side\" must be \"left\", \"right\", \"top\" or \"bottom\"".into(),
            )
        })?;
    let shift = match params.get("shift") {
        None => Some(0),
        Some(v) => v.as_i64().and_then(|v| i16::try_from(v).ok()),
    }
    .filter(|v| (-MAX_SHIFT..=MAX_SHIFT).contains(v))
    .ok_or_else(|| {
        let message = format!("\"shift\" must be a whole number from -{MAX_SHIFT} to {MAX_SHIFT}");
        (code::INVALID_PARAMS, message)
    })?;
    let Some(dir) = &context.dir else {
        return Err((
            code::IO,
            "no folder for layout.toml on this computer".into(),
        ));
    };
    let layout = context.link.layout.get().changed_to(side, shift);
    layout.save(dir).map_err(|e| (code::IO, format!("{e:#}")))?;
    // The router and the receiver follow at once, and the router tells the other computer.
    context.link.layout.set(layout);
    Ok(json!({"ok": true, "restart_needed": false}))
}

/// Fields that are left out keep their value. Everything is checked before anything is written.
fn set_config(params: &Value, context: &Context) -> Answer {
    let Some(changes) = params.as_object() else {
        return Err((code::INVALID_PARAMS, "params must be an object".into()));
    };
    let before = context.config().settings();
    let mut merged = serde_json::to_value(&before).map_err(|e| (code::IO, e.to_string()))?;
    for (field, value) in changes {
        if merged.get(field).is_none() {
            return Err(invalid_config(field, format!("unknown setting {field:?}")));
        }
        merged[field] = value.clone();
    }
    let settings: Settings = serde_json::from_value(merged)
        .map_err(|e| (code::INVALID_CONFIG, format!("wrong type: {e}")))?;
    let text = toml::to_string(&settings).map_err(|e| (code::IO, e.to_string()))?;
    let config = Config::parse(&text).map_err(|e| (code::INVALID_CONFIG, format!("{e:#}")))?;
    let Some(dir) = &context.dir else {
        return Err((
            code::IO,
            "no folder for config.toml on this computer".into(),
        ));
    };
    crate::config::write_file(&dir.join(crate::config::FILE), &text)
        .map_err(|e| (code::IO, format!("{e:#}")))?;
    let after = config.settings();
    *context.config.lock().unwrap_or_else(|e| e.into_inner()) = config;
    // Until hot reload (v1.0) every change waits for a restart.
    let changed: Vec<&str> = [
        ("port", before.port != after.port),
        (
            "return_hotkeys",
            before.return_hotkeys != after.return_hotkeys,
        ),
        ("clipboard_mb", before.clipboard_mb != after.clipboard_mb),
        ("remap", before.remap != after.remap),
    ]
    .into_iter()
    .filter_map(|(name, changed)| changed.then_some(name))
    .collect();
    Ok(json!({"ok": true, "restart_needed": changed}))
}

fn invalid_config(field: &str, message: String) -> (i64, String) {
    (code::INVALID_CONFIG, format!("{field}: {message}"))
}

impl Context {
    fn config(&self) -> Config {
        self.config
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// What a subscription thread needs: the status parts only.
    fn snapshot(&self) -> Snapshot {
        Snapshot {
            link: self.link.clone(),
            status: status(self),
        }
    }
}

/// The part of the status that a subscription recomputes; the rest is copied once.
struct Snapshot {
    link: Arc<Link>,
    status: Value,
}

/// Pushes `status` on changes and `rtt` for new round trips until `subscribed` is cleared or
/// the connection closes.
fn push_status(current: &Current, subscribed: &AtomicBool, out: &Sender<String>) {
    let mut context = current.get();
    let mut snapshot = context.snapshot();
    let mut last: Option<Value> = None;
    let mut rtt_samples = snapshot.link.outgoing.read().map(|v| v.rtt_samples);
    let mut rtt_pushed: Option<Instant> = None;
    let mut clips_seen = snapshot.link.clip.count();
    let mut counted = (Instant::now(), events(&snapshot.link));
    let mut kvm_looked = Instant::now();
    while subscribed.load(Ordering::Relaxed) {
        let newer = current.get();
        if !Arc::ptr_eq(&newer, &context) {
            context = newer;
            snapshot = context.snapshot();
            clips_seen = snapshot.link.clip.count();
            counted = (Instant::now(), events(&snapshot.link));
        }
        if counted.0.elapsed() >= ACTIVITY_EVERY {
            let now = events(&snapshot.link);
            let secs = counted.0.elapsed().as_secs_f64();
            let link = &snapshot.link;
            for (dir, side, before, after) in [
                ("outgoing", &link.outgoing, counted.1[0], now[0]),
                ("incoming", &link.incoming, counted.1[1], now[1]),
            ] {
                if side.read().is_some_and(|v| v.state == State::Active) {
                    let per_s = ((after - before) as f64 / secs).round() as u64;
                    let params = json!({"dir": dir, "events_per_s": per_s});
                    let n = json!({"jsonrpc": "2.0", "method": "activity", "params": params});
                    if !push(out, n) {
                        return;
                    }
                }
            }
            counted = (Instant::now(), now);
        }
        if kvm_looked.elapsed() >= KVM_EVERY {
            snapshot.status["other_kvm"] = json!((context.other_kvm)().unwrap_or_default());
            kvm_looked = Instant::now();
        }
        // The pause shows in `status`; the snapshot does not see it change.
        snapshot.status["clipboard"]["enabled"] =
            json!(context.config().clipboard_limit > 0 && !snapshot.link.clip.is_paused());
        let clips = snapshot.link.clip.count();
        if clips != clips_seen {
            for item in snapshot.link.clip.since(clips_seen) {
                let n = json!({"jsonrpc": "2.0", "method": "clipboard", "params": crossed(&item)});
                if !push(out, n) {
                    return;
                }
            }
            clips_seen = clips;
        }
        let mut now = snapshot.status.clone();
        refresh(&mut now, &snapshot.link);
        if last.as_ref().map(steady) != Some(steady(&now)) {
            if !push(
                out,
                json!({"jsonrpc": "2.0", "method": "status", "params": now}),
            ) {
                return;
            }
            last = Some(now);
        }
        if let Some(view) = snapshot.link.outgoing.read() {
            let due = rtt_pushed.is_none_or(|t| t.elapsed() >= RTT_EVERY);
            if due && Some(view.rtt_samples) != rtt_samples {
                if let Some(rtt_us) = view.rtt_us {
                    let params = json!({"t_ms": uptime_ms(), "rtt_us": rtt_us});
                    if !push(
                        out,
                        json!({"jsonrpc": "2.0", "method": "rtt", "params": params}),
                    ) {
                        return;
                    }
                    rtt_pushed = Some(Instant::now());
                }
                rtt_samples = Some(view.rtt_samples);
            }
        }
        std::thread::sleep(LOOK);
    }
}

/// The status without the fields that change all the time.
fn steady(status: &Value) -> Value {
    let mut status = status.clone();
    for dir in ["outgoing", "incoming"] {
        if let Some(d) = status.get_mut(dir).and_then(Value::as_object_mut) {
            d.remove("since_ms");
            d.remove("rtt_us");
        }
    }
    if let Some(input) = status.get_mut("input").and_then(Value::as_object_mut) {
        input.remove("last_event_ms");
    }
    status
}

fn status(context: &Context) -> Value {
    let peer = peers(context).into_iter().next();
    let config = context.config();
    let mut status = json!({
        "ipc_version": IPC_VERSION,
        "version": env!("CARGO_PKG_VERSION"),
        "device": {"id": context.device.id, "name": context.device.name, "os": context.device.os},
        "mode": context.mode,
        "peer": peer,
        "other_kvm": (context.other_kvm)().unwrap_or_default(),
        "clipboard": {
            "enabled": config.clipboard_limit > 0 && !context.link.clip.is_paused(),
            "limit_mb": config.settings().clipboard_mb,
        },
    });
    refresh(&mut status, &context.link);
    status
}

/// The fields that the input threads keep changing.
fn refresh(status: &mut Value, link: &Link) {
    let now = uptime_ms();
    let direction = |view: Option<DirectionView>| match view {
        Some(v) => json!({
            "state": state_name(v.state),
            "since_ms": now.saturating_sub(v.since_ms),
            "rtt_us": v.rtt_us,
        }),
        None => Value::Null,
    };
    status["outgoing"] = direction(link.outgoing.read());
    // Only the controlling side pings, so the incoming direction has no round trip.
    status["incoming"] = match direction(link.incoming.read()) {
        Value::Object(mut d) => {
            d.insert("rtt_us".into(), Value::Null);
            Value::Object(d)
        }
        other => other,
    };
    status["controlled"] = json!(link.controlled.load(Ordering::Relaxed));
    let permission = if !cfg!(target_os = "macos") {
        "n/a"
    } else if link.permission_lost.load(Ordering::Relaxed) > 0 {
        "missing"
    } else {
        "granted"
    };
    status["input"] = json!({
        "capture": link.outgoing.read().is_some(),
        "last_event_ms": link.last_input_age_ms(),
        "permission": permission,
    });
}

fn discover(context: &Context) -> Value {
    let paired: Vec<String> = (context.peers)().into_iter().map(|p| p.id).collect();
    let devices: Vec<Value> = (context.discover)()
        .into_iter()
        .map(|f| {
            let paired = paired.contains(&f.id);
            json!({"id": f.id, "name": f.name, "os": f.os, "addrs": f.addrs, "paired": paired})
        })
        .collect();
    json!({"devices": devices})
}

fn pairing_of(context: &Context) -> Result<&Arc<Pairing>, (i64, String)> {
    context.pairing.as_ref().ok_or_else(|| {
        (
            code::UNSUPPORTED,
            "this daemon cannot pair; start it with --link".into(),
        )
    })
}

fn pair(params: &Value, context: &Context, out: &Sender<String>) -> Answer {
    let pairing = pairing_of(context)?;
    let found = (context.discover)();
    let (ip, known) = if let Some(addr) = params.get("addr") {
        let ip: IpAddr = addr.as_str().and_then(|a| a.parse().ok()).ok_or_else(|| {
            (
                code::INVALID_PARAMS,
                "\"addr\" must be an IP address".into(),
            )
        })?;
        (ip, found.into_iter().find(|f| f.addrs.contains(&ip)))
    } else {
        let id = param(params, "id", Value::as_str)?;
        let device = found.into_iter().find(|f| f.id == id).ok_or_else(|| {
            (
                code::PEER_UNREACHABLE,
                format!("{id} is not on the LAN right now"),
            )
        })?;
        let ip = *device
            .addrs
            .first()
            .ok_or_else(|| (code::PEER_UNREACHABLE, format!("{id} has no address")))?;
        (ip, Some(device))
    };
    let (out, idle) = (out.clone(), context.mode == "idle");
    // The code proves who it is; what the LAN said is only shown when it is the same device.
    let device = move |id: &str| match known.as_ref().filter(|k| k.id == id) {
        Some(k) => json!({"id": id, "name": k.name, "os": k.os, "addrs": k.addrs}),
        None => json!({"id": id, "name": null, "os": null, "addrs": [ip]}),
    };
    let tell: pairing::Tell = Arc::new(move |event| {
        let params = match event {
            Event::Code { code, peer } => json!({
                "stage": "code",
                "code": format!("{code:06}"),
                "peer": device(&peer),
                "expires_ms": pairing::ANSWER_TIME.as_millis() as u64,
            }),
            // An idle daemon starts using the new peer itself; a running one at its restart.
            Event::Done { peer, .. } => {
                json!({"stage": "done", "peer": device(&peer), "restart_needed": !idle})
            }
            Event::Failed { code, message } => {
                json!({"stage": "failed", "error": {"code": code, "message": message}})
            }
        };
        push(
            &out,
            json!({"jsonrpc": "2.0", "method": "pairing", "params": params}),
        );
    });
    if !pairing.start(ip, tell) {
        return Err((code::BUSY, "another pairing is running".into()));
    }
    Ok(json!({"started": true}))
}

fn remove(params: &Value, context: &Context) -> Answer {
    let id = param(params, "id", Value::as_str)?;
    let Some(dir) = &context.dir else {
        return Err((code::IO, "no folder for peers.toml on this computer".into()));
    };
    let file = dir.join(peers::FILE);
    let mut peers = Peers::load_from(&file).map_err(|e| (code::IO, format!("{e:#}")))?;
    let before = peers.0.len();
    peers.0.retain(|p| p.key.device_id().to_string() != id);
    let removed = peers.0.len() != before;
    if removed {
        peers
            .save_to(&file)
            .map_err(|e| (code::IO, format!("{e:#}")))?;
    }
    // The running connections end at the next restart (hot reload comes in v1.0).
    Ok(json!({"removed": removed, "restart_needed": removed && context.mode != "idle"}))
}

/// Input events so far, outgoing and incoming.
fn events(link: &Link) -> [u64; 2] {
    [link.outgoing.events(), link.incoming.events()]
}

fn crossed(c: &crate::clipboard::Crossed) -> Value {
    let dir = if c.sent { "sent" } else { "received" };
    json!({"dir": dir, "kind": c.kind, "bytes": c.bytes, "t_ms": c.t_ms})
}

fn peers(context: &Context) -> Vec<Value> {
    (context.peers)()
        .into_iter()
        .map(|p| json!({"id": p.id, "name": p.name, "os": p.os, "addr": p.addr, "found": p.found}))
        .collect()
}

fn layout(context: &Context) -> Value {
    let displays: Vec<Value> = (context.displays)()
        .iter()
        .map(|d| {
            json!({
                "x": d.x, "y": d.y, "w": d.w, "h": d.h,
                "scale": f64::from(d.scale_milli) / 1000.0,
                "primary": d.x == 0 && d.y == 0,
            })
        })
        .collect();
    let layout = context.link.layout.get();
    // The other computer does not report its displays yet.
    json!({"peer_side": layout.peer_side.name(), "shift": layout.shift, "local": displays, "peer": []})
}

/// A blocking test client, also usable by tools.
pub struct Client {
    reader: BufReader<Shared>,
    send: Shared,
    next_id: u64,
    /// Notifications that arrived while waiting for an answer.
    pub notifications: Vec<Value>,
}

impl Client {
    pub fn connect(endpoint: &str) -> io::Result<Self> {
        let stream = Shared(Arc::new(connect(endpoint)?));
        Ok(Self {
            reader: BufReader::new(stream.clone()),
            send: stream,
            next_id: 1,
            notifications: Vec::new(),
        })
    }

    /// Send a raw line, for tests of broken input.
    pub fn send_line(&mut self, line: &str) -> io::Result<()> {
        self.send.write_all(format!("{line}\n").as_bytes())
    }

    /// The next line from the daemon, `None` at the end of the stream.
    pub fn read(&mut self) -> io::Result<Option<Value>> {
        let mut line = Vec::new();
        if !read_line(&mut self.reader, &mut line)? {
            return Ok(None);
        }
        serde_json::from_slice(&line)
            .map(Some)
            .map_err(|e| io::Error::new(ErrorKind::InvalidData, e))
    }

    /// Call `method` and wait for its answer: the whole response object.
    pub fn call(&mut self, method: &str, params: Value) -> io::Result<Value> {
        let id = self.next_id;
        self.next_id += 1;
        let request = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        self.send_line(&request.to_string())?;
        loop {
            let message = self
                .read()?
                .ok_or_else(|| io::Error::new(ErrorKind::UnexpectedEof, "daemon closed"))?;
            if message.get("id") == Some(&json!(id)) {
                return Ok(message);
            }
            self.notifications.push(message);
        }
    }

    /// The next notification named `method`, waiting for it if needed.
    pub fn wait_for(&mut self, method: &str) -> io::Result<Value> {
        if let Some(i) = self
            .notifications
            .iter()
            .position(|n| n["method"] == method)
        {
            return Ok(self.notifications.remove(i));
        }
        loop {
            let message = self
                .read()?
                .ok_or_else(|| io::Error::new(ErrorKind::UnexpectedEof, "daemon closed"))?;
            if message["method"] == method {
                return Ok(message);
            }
            self.notifications.push(message);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_are_limited() {
        let mut line = Vec::new();
        let mut ok = io::Cursor::new(b"{}\n{\"a\":1}".to_vec());
        assert!(read_line(&mut ok, &mut line).unwrap());
        assert_eq!(line, b"{}");
        line.clear();
        assert!(
            read_line(&mut ok, &mut line).unwrap(),
            "the last line needs no \\n"
        );
        line.clear();
        assert!(!read_line(&mut ok, &mut line).unwrap());
        let mut long = io::Cursor::new(vec![b'x'; MAX_LINE + 10]);
        assert!(read_line(&mut long, &mut line).is_err());
    }

    #[test]
    fn steady_leaves_out_what_moves() {
        let a = json!({"outgoing": {"state": "active", "since_ms": 1, "rtt_us": 5},
                       "input": {"last_event_ms": 3, "capture": true}});
        let b = json!({"outgoing": {"state": "active", "since_ms": 9, "rtt_us": 7},
                       "input": {"last_event_ms": 4, "capture": true}});
        assert_eq!(steady(&a), steady(&b));
        let c = json!({"outgoing": {"state": "connected", "since_ms": 9, "rtt_us": 7},
                       "input": {"last_event_ms": 4, "capture": true}});
        assert_ne!(steady(&a), steady(&c));
    }
}
