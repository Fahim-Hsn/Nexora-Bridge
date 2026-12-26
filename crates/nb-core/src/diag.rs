//! Health checks for the UI (docs/IPC.md, `diag.run`) and the support bundle (`diag.export`).
//! They only read what the daemon publishes; nothing here touches the input path.

use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime};

use serde_json::{json, Value};

use crate::ipc::Context;
use crate::peers::{self, Peers};
use crate::session::State;
use crate::status::{state_name, uptime_ms};

/// How long the connection check collects round trips: about ten heartbeats.
const SAMPLE: Duration = Duration::from_secs(5);
/// The v0.1 gate: round trips above this feel slow.
const SLOW_US: u64 = 10_000;
/// Input older than this is reported, so the user moves the mouse and runs again.
const QUIET: Duration = Duration::from_secs(60);

/// One run at a time, and what the last run found, for `diag.export`.
#[derive(Default)]
pub struct Diag {
    running: AtomicBool,
    last: Mutex<Vec<Value>>,
}

impl Diag {
    /// `false`: a run is going on.
    pub(crate) fn begin(&self) -> bool {
        !self.running.swap(true, Ordering::SeqCst)
    }

    pub(crate) fn end(&self, results: Vec<Value>) {
        *self.last.lock().unwrap_or_else(|e| e.into_inner()) = results;
        self.running.store(false, Ordering::SeqCst);
    }

    fn last(&self) -> Vec<Value> {
        self.last.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

struct Outcome {
    status: &'static str,
    detail: String,
    fix: Option<&'static str>,
}

fn outcome(status: &'static str, detail: impl Into<String>) -> Outcome {
    Outcome {
        status,
        detail: detail.into(),
        fix: None,
    }
}

type CheckFn = fn(&Context) -> Outcome;

const CHECKS: [(&str, CheckFn); 7] = [
    ("peer_found", peer_found),
    ("connection", connection),
    ("packet_loss", packet_loss),
    ("input_capture", input_capture),
    ("other_kvm", other_kvm),
    ("permissions", permissions),
    ("firewall", firewall),
];

/// Run every check in order; `tell` gets each as it starts and ends. Returns the results.
pub(crate) fn run(context: &Context, tell: &dyn Fn(Value)) -> Vec<Value> {
    let mut results = Vec::new();
    for (check, run) in CHECKS {
        tell(json!({"check": check, "status": "running"}));
        let o = run(context);
        let mut result = json!({"check": check, "status": o.status, "detail": o.detail});
        if let Some(fix) = o.fix {
            result["fix"] = json!(fix);
        }
        tell(result.clone());
        results.push(result);
    }
    results
}

fn peer_found(context: &Context) -> Outcome {
    let Some(peer) = (context.peers)().into_iter().next() else {
        return outcome("fail", "not paired with any computer yet");
    };
    let at = peer
        .addr
        .map_or_else(|| "no known address".into(), |a| a.to_string());
    if peer.found {
        let name = peer.name.unwrap_or_else(|| peer.id.clone());
        outcome("ok", format!("{name} at {at}"))
    } else {
        outcome(
            "warn",
            format!("not seen on the LAN through mDNS; the last known address ({at}) is tried"),
        )
    }
}

fn connection(context: &Context) -> Outcome {
    let link = &context.link;
    let Some(view) = link.outgoing.read().or_else(|| link.incoming.read()) else {
        return outcome("fail", format!("no connection in {} mode", context.mode));
    };
    if !matches!(view.state, State::Connected | State::Active) {
        return outcome("fail", format!("not connected: {}", state_name(view.state)));
    }
    if link.outgoing.read().is_none() {
        return outcome(
            "ok",
            "connected; round trips are measured on the computer that controls",
        );
    }
    let mut rtts = Vec::new();
    let mut seen = None;
    let end = Instant::now() + SAMPLE;
    while Instant::now() < end {
        if let Some(v) = link.outgoing.read() {
            if seen != Some(v.rtt_samples) {
                rtts.extend(v.rtt_us.filter(|_| seen.is_some()));
                seen = Some(v.rtt_samples);
            }
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    if rtts.is_empty() {
        return outcome("fail", "connected, but no round trip in 5 s");
    }
    rtts.sort_unstable();
    let at = |p: usize| rtts[(rtts.len() - 1) * p / 100];
    let ms = |us: u64| format!("{:.1} ms", us as f64 / 1000.0);
    let detail = format!(
        "p50 {} · p95 {} · p99 {} over {} round trips",
        ms(at(50)),
        ms(at(95)),
        ms(at(99)),
        rtts.len()
    );
    outcome(if at(99) > SLOW_US { "warn" } else { "ok" }, detail)
}

fn packet_loss(_: &Context) -> Outcome {
    outcome("skipped", "not measured in this version")
}

fn input_capture(context: &Context) -> Outcome {
    if context.link.outgoing.read().is_none() {
        return outcome(
            "skipped",
            format!("this computer does not capture in {} mode", context.mode),
        );
    }
    match context.link.last_input_age_ms() {
        None => outcome(
            "warn",
            "no input since the daemon started: move the mouse and run again",
        ),
        Some(age) if Duration::from_millis(age) > QUIET => outcome(
            "warn",
            format!(
                "no input for {} s: move the mouse and run again",
                age / 1000
            ),
        ),
        Some(age) => outcome("ok", format!("last input {:.1} s ago", age as f64 / 1000.0)),
    }
}

fn other_kvm(context: &Context) -> Outcome {
    match (context.other_kvm)() {
        None => outcome("skipped", "not checked on this computer"),
        Some(others) if others.is_empty() => outcome("ok", "none is running"),
        Some(others) => outcome(
            "warn",
            format!(
                "{} is running and can disturb the mouse at the edge: quit it",
                others.join(" and ")
            ),
        ),
    }
}

fn permissions(context: &Context) -> Outcome {
    if !cfg!(target_os = "macos") {
        return outcome("skipped", "only macOS asks for permissions");
    }
    if context.link.permission_lost.load(Ordering::Relaxed) > 0 {
        Outcome {
            status: "fail",
            detail: "Accessibility was taken away while the daemon ran".into(),
            fix: Some("open_accessibility_settings"),
        }
    } else {
        outcome("ok", "Accessibility is granted")
    }
}

fn firewall(context: &Context) -> Outcome {
    if !cfg!(windows) {
        return outcome("skipped", "only checked on Windows");
    }
    let state = |v: Option<crate::status::DirectionView>| v.map(|v| v.state);
    let up = |s: Option<State>| matches!(s, Some(State::Connected | State::Active));
    let (incoming, outgoing) = (
        state(context.link.incoming.read()),
        state(context.link.outgoing.read()),
    );
    let public = !up(incoming) && (context.public_network)();
    match (incoming, up(incoming), up(outgoing)) {
        (None, ..) => outcome(
            "skipped",
            format!("nothing comes in in {} mode", context.mode),
        ),
        (_, true, _) => outcome("ok", "the other computer reaches this one"),
        (_, false, out) if public => Outcome {
            status: if out { "fail" } else { "warn" },
            detail: "Windows treats this network as public and lets nobody connect: if it is \
                     your own, set it to private"
                .into(),
            fix: Some("open_network_settings"),
        },
        (_, false, true) => Outcome {
            status: "fail",
            detail: "this computer reaches the other, but not the other way round: allow \
                     Nexora Bridge on private networks"
                .into(),
            fix: Some("open_firewall_settings"),
        },
        (_, false, false) => outcome("warn", "not connected either way, so it cannot tell"),
    }
}

/// Write `nexora-bridge-diag-<date>-<time>.zip` into `folder`: the logs and crash reports,
/// config.toml, layout.toml, the paired device IDs (never their keys) and the last run.
pub(crate) fn export(context: &Context, folder: &Path) -> io::Result<PathBuf> {
    let (day, time) = crate::logs::utc(SystemTime::now());
    let mut zip = Zip::new(&day, &time);
    if let Some(dir) = &context.dir {
        let mut logs: Vec<PathBuf> = std::fs::read_dir(dir.join("logs"))
            .map(|entries| entries.flatten().map(|e| e.path()).collect())
            .unwrap_or_default();
        logs.sort();
        for log in logs.iter().filter(|p| p.is_file()) {
            if let (Some(name), Ok(bytes)) = (log.file_name(), std::fs::read(log)) {
                zip.add(&format!("logs/{}", name.to_string_lossy()), &bytes);
            }
        }
        for file in [crate::config::FILE, crate::layout::LAYOUT_FILE] {
            if let Ok(bytes) = std::fs::read(dir.join(file)) {
                zip.add(file, &bytes);
            }
        }
        let peers = Peers::load_from(&dir.join(peers::FILE)).unwrap_or_default();
        let ids: Vec<Value> = peers
            .0
            .iter()
            .map(|p| json!({"id": p.key.device_id().to_string(), "addr": p.addr}))
            .collect();
        zip.add("peers.json", json!(ids).to_string().as_bytes());
    }
    let about = json!({
        "version": env!("CARGO_PKG_VERSION"),
        "os": std::env::consts::OS,
        "mode": context.mode,
        "uptime_ms": uptime_ms(),
        "device": context.device.id,
        "last_run": context.diag.last(),
    });
    zip.add("diag.json", about.to_string().as_bytes());
    let path = folder.join(format!("nexora-bridge-diag-{day}-{time}.zip"));
    let part = path.with_extension("zip.part");
    std::fs::File::create(&part)?.write_all(&zip.finish())?;
    std::fs::rename(&part, &path)?;
    Ok(path)
}

/// A zip file without compression: the logs are small and any OS can open it.
struct Zip {
    /// MS-DOS time and date, the same for every entry.
    stamp: [u16; 2],
    data: Vec<u8>,
    central: Vec<u8>,
    entries: u16,
}

impl Zip {
    /// `day` and `time` as from `logs::utc`.
    fn new(day: &str, time: &str) -> Self {
        let (t, d) = dos(day, time);
        Self {
            stamp: [t, d],
            data: Vec::new(),
            central: Vec::new(),
            entries: 0,
        }
    }

    fn add(&mut self, name: &str, bytes: &[u8]) {
        let (offset, crc, size) = (self.data.len() as u32, crc32(bytes), bytes.len() as u32);
        let name = name.as_bytes();
        // Version 2.0; bit 11: the name is UTF-8; method 0: stored; time; date.
        let [t, d] = self.stamp;
        let fields = |out: &mut Vec<u8>| {
            for v in [20u16, 0x0800, 0, t, d] {
                out.extend_from_slice(&v.to_le_bytes());
            }
            for v in [crc, size, size] {
                out.extend_from_slice(&v.to_le_bytes());
            }
            out.extend_from_slice(&(name.len() as u16).to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes()); // extra field
        };
        self.data.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        fields(&mut self.data);
        self.data.extend_from_slice(name);
        self.data.extend_from_slice(bytes);

        self.central
            .extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        self.central.extend_from_slice(&20u16.to_le_bytes()); // made by
        fields(&mut self.central);
        // Comment, disk, internal and external attributes.
        self.central.extend_from_slice(&[0; 10]);
        self.central.extend_from_slice(&offset.to_le_bytes());
        self.central.extend_from_slice(name);
        self.entries += 1;
    }

    fn finish(self) -> Vec<u8> {
        let mut out = self.data;
        let central_at = out.len() as u32;
        out.extend_from_slice(&self.central);
        out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
        out.extend_from_slice(&[0; 4]); // disk numbers
        out.extend_from_slice(&self.entries.to_le_bytes());
        out.extend_from_slice(&self.entries.to_le_bytes());
        out.extend_from_slice(&(self.central.len() as u32).to_le_bytes());
        out.extend_from_slice(&central_at.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes()); // comment
        out
    }
}

/// `("2026-12-25", "200955")` as MS-DOS time and date.
fn dos(day: &str, time: &str) -> (u16, u16) {
    let n = |s: &str| s.parse::<u16>().unwrap_or(0);
    let (y, m, d) = (n(&day[0..4]), n(&day[5..7]), n(&day[8..10]));
    let (h, min, s) = (n(&time[0..2]), n(&time[2..4]), n(&time[4..6]));
    (
        (h << 11) | (min << 5) | (s / 2),
        (y.saturating_sub(1980) << 9) | (m << 5) | d,
    )
}

fn crc32(bytes: &[u8]) -> u32 {
    static TABLE: std::sync::OnceLock<[u32; 256]> = std::sync::OnceLock::new();
    let table = TABLE.get_or_init(|| {
        let mut table = [0; 256];
        for (n, entry) in table.iter_mut().enumerate() {
            let mut c = n as u32;
            for _ in 0..8 {
                c = if c & 1 == 1 {
                    0xedb8_8320 ^ (c >> 1)
                } else {
                    c >> 1
                };
            }
            *entry = c;
        }
        table
    });
    !bytes.iter().fold(!0u32, |c, &b| {
        table[((c ^ u32::from(b)) & 0xff) as usize] ^ (c >> 8)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crc_matches_the_standard() {
        assert_eq!(crc32(b""), 0);
        assert_eq!(crc32(b"hello"), 0x3610_a686);
        assert_eq!(crc32(b"123456789"), 0xcbf4_3926);
    }

    #[test]
    fn dos_time_packs_the_fields() {
        assert_eq!(
            dos("2026-12-25", "200955"),
            ((20 << 11) | (9 << 5) | 27, (46 << 9) | (12 << 5) | 25)
        );
    }

    #[test]
    fn the_zip_has_its_entries_where_the_directory_says() {
        let mut zip = Zip::new("2026-12-26", "103000");
        zip.add("a.txt", b"hello");
        zip.add("logs/b.log", b"");
        let out = zip.finish();
        let end = out.len() - 22;
        assert_eq!(&out[end..end + 4], &0x0605_4b50u32.to_le_bytes());
        assert_eq!(u16::from_le_bytes([out[end + 10], out[end + 11]]), 2);
        let central = u32::from_le_bytes(out[end + 16..end + 20].try_into().unwrap()) as usize;
        assert_eq!(&out[central..central + 4], &0x0201_4b50u32.to_le_bytes());
        // The first local header: its CRC, its name, its data, and the date from `finish`.
        assert_eq!(&out[..4], &0x0403_4b50u32.to_le_bytes());
        assert_eq!(&out[14..18], &0x3610_a686u32.to_le_bytes());
        assert_eq!(&out[30..35], b"a.txt");
        assert_eq!(&out[35..40], b"hello");
        let (t, d) = dos("2026-12-26", "103000");
        assert_eq!(
            &out[10..14],
            [t.to_le_bytes(), d.to_le_bytes()].concat().as_slice()
        );
        // And the same date and name in the directory.
        assert_eq!(&out[central + 12..central + 16], &out[10..14]);
        assert_eq!(&out[central + 46..central + 51], b"a.txt");
        // The second entry follows the first.
        assert_eq!(&out[40..44], &0x0403_4b50u32.to_le_bytes());
    }
}
