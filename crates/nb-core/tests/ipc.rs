//! The IPC server over a real named pipe or Unix socket, with a test client.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use nb_core::config::Config;
use nb_core::ipc::{self, code, Client, Context, Current, Device, Found, PeerView};
use nb_core::layout::Side;
use nb_core::pairing::Pairing;
use nb_core::peers::{self, Peers};
use nb_core::session::Session;
use nb_core::{Link, Switch};
use nb_net::Identity;
use nb_platform::Display;
use serde_json::{json, Value};

/// A name of its own for every test, so tests and a running daemon never meet.
fn unique() -> String {
    static N: AtomicU32 = AtomicU32::new(0);
    format!(
        "nexora-bridge-test-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    )
}

fn endpoint() -> String {
    let name = unique();
    if cfg!(windows) {
        name
    } else {
        std::env::temp_dir()
            .join(format!("{name}.sock"))
            .to_string_lossy()
            .into_owned()
    }
}

struct Daemon {
    endpoint: String,
    link: Arc<Link>,
    current: Arc<Current>,
    /// Stands in for the settings folder.
    dir: PathBuf,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Drop for Daemon {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn daemon() -> Daemon {
    daemon_pairing(None).0
}

/// With pairing on loopback: this daemon's port and the other's. Also gives its device ID.
fn daemon_pairing(ports: Option<(u16, u16)>) -> (Daemon, String) {
    let endpoint = endpoint();
    let link = Arc::new(Link::new(Side::Left));
    let dir = std::env::temp_dir().join(unique());
    std::fs::create_dir_all(&dir).unwrap();
    let identity = Arc::new(Identity::ephemeral().unwrap());
    let id = identity.device_id().to_string();
    let pairing = ports.map(|(mine, theirs)| {
        Pairing::new(
            identity,
            mine,
            theirs,
            Some(dir.join(peers::FILE)),
            Box::new(|| {}),
        )
    });
    let context = context(link.clone(), "link", &dir, pairing);
    let listener = ipc::bind(&endpoint).expect("bind");
    let stop = Arc::new(AtomicBool::new(false));
    let current = Current::new(context);
    let thread = ipc::serve(listener, current.clone(), stop.clone());
    let daemon = Daemon {
        endpoint,
        link,
        current,
        dir,
        stop,
        thread: Some(thread),
    };
    (daemon, id)
}

fn context(
    link: Arc<Link>,
    mode: &'static str,
    dir: &Path,
    pairing: Option<Arc<Pairing>>,
) -> Context {
    Context {
        link,
        device: Device {
            id: "924859db558bf4c11d2d1b32e244dcd2".into(),
            name: "PC".into(),
            os: "windows".into(),
        },
        mode,
        config: Arc::new(Mutex::new(Config::default())),
        dir: Some(dir.to_path_buf()),
        peers: Box::new(|| {
            vec![PeerView {
                id: "b6aef90cc75c68ebe94bc25d326b7906".into(),
                name: Some("Mac".into()),
                os: Some("macos".into()),
                addr: Some("192.168.0.8".parse().unwrap()),
                found: true,
            }]
        }),
        displays: Box::new(|| {
            vec![Display {
                id: 1,
                x: 0,
                y: 0,
                w: 2560,
                h: 1440,
                scale_milli: 1000,
            }]
        }),
        discover: Box::new(|| {
            vec![
                Found {
                    id: "b6aef90cc75c68ebe94bc25d326b7906".into(),
                    name: "Mac".into(),
                    os: "macos".into(),
                    addrs: vec!["192.168.0.8".parse().unwrap()],
                },
                Found {
                    id: "0123456789abcdef0123456789abcdef".into(),
                    name: "Other".into(),
                    os: "windows".into(),
                    addrs: vec!["192.168.0.20".parse().unwrap()],
                },
            ]
        }),
        pairing,
        other_kvm: Box::new(|| Some(vec!["Barrier"])),
        public_network: Box::new(|| false),
        diag: Default::default(),
        stop: Arc::default(),
    }
}

fn result(answer: Value) -> Value {
    assert!(answer.get("error").is_none(), "{answer}");
    answer["result"].clone()
}

fn error_code(answer: &Value) -> i64 {
    answer["error"]["code"]
        .as_i64()
        .unwrap_or_else(|| panic!("no error: {answer}"))
}

#[test]
fn status_peers_layout_and_config() {
    let d = daemon();
    let mut ui = Client::connect(&d.endpoint).unwrap();

    let status = result(ui.call("status.get", Value::Null).unwrap());
    assert_eq!(status["ipc_version"], 1);
    assert_eq!(status["device"]["os"], "windows");
    assert_eq!(status["mode"], "link");
    assert_eq!(status["peer"]["name"], "Mac");
    assert_eq!(status["peer"]["found"], true);
    assert_eq!(status["outgoing"], Value::Null, "no session yet");
    assert_eq!(status["controlled"], false);
    assert_eq!(
        status["clipboard"],
        json!({"enabled": true, "limit_mb": 50})
    );

    let _session = Session::new("outgoing", Instant::now()).shown_in(d.link.outgoing.clone());
    let status = result(ui.call("status.get", Value::Null).unwrap());
    assert_eq!(status["outgoing"]["state"], "paired");
    assert_eq!(status["outgoing"]["rtt_us"], Value::Null);

    let peers = result(ui.call("peers.list", Value::Null).unwrap());
    assert_eq!(peers["peers"][0]["addr"], "192.168.0.8");

    let layout = result(ui.call("layout.get", Value::Null).unwrap());
    assert_eq!(layout["peer_side"], "left");
    assert_eq!(layout["local"][0]["w"], 2560);
    assert_eq!(layout["local"][0]["primary"], true);
    assert_eq!(layout["peer"], json!([]));

    let config = result(ui.call("config.get", Value::Null).unwrap());
    assert_eq!(config["port"], 47200);
    assert_eq!(
        config["return_hotkeys"],
        json!(["Ctrl+Alt+Home", "Ctrl+Alt+Esc"])
    );
    assert_eq!(config["clipboard_mb"], 50);
    assert_eq!(config["remap"].as_object().unwrap().len(), 4);
}

#[test]
fn mistakes_get_the_documented_codes() {
    let d = daemon();
    let mut ui = Client::connect(&d.endpoint).unwrap();
    let answer = ui.call("no.such", Value::Null).unwrap();
    assert_eq!(error_code(&answer), code::METHOD_NOT_FOUND);
    // This test daemon has no pairing.
    let answer = ui.call("peers.pair", json!({"addr": "127.0.0.1"})).unwrap();
    assert_eq!(error_code(&answer), code::UNSUPPORTED);

    // Not JSON-RPC: answered, and the connection stays.
    ui.send_line(r#"{"id": 7, "method": "status.get"}"#)
        .unwrap();
    let answer = ui.read().unwrap().unwrap();
    assert_eq!(
        (error_code(&answer), &answer["id"]),
        (code::INVALID_REQUEST, &json!(7))
    );
    // A notification gets no answer: the next line is the answer to the next call.
    ui.send_line(r#"{"jsonrpc": "2.0", "method": "status.get"}"#)
        .unwrap();
    result(ui.call("status.get", Value::Null).unwrap());
    assert!(ui.notifications.is_empty());

    // Not JSON: answered, then the connection closes.
    ui.send_line("{nope").unwrap();
    let answer = ui.read().unwrap().unwrap();
    assert_eq!(error_code(&answer), code::PARSE_ERROR);
    assert!(matches!(ui.read(), Ok(None) | Err(_)), "closed");

    // Other UIs are not affected.
    let mut other = Client::connect(&d.endpoint).unwrap();
    result(other.call("status.get", Value::Null).unwrap());
}

#[test]
fn a_subscription_pushes_changes_and_round_trips() {
    let d = daemon();
    let mut ui = Client::connect(&d.endpoint).unwrap();
    let mut session = Session::new("outgoing", Instant::now()).shown_in(d.link.outgoing.clone());

    assert_eq!(
        result(ui.call("status.subscribe", Value::Null).unwrap()),
        json!({"subscribed": true})
    );
    let first = ui.wait_for("status").unwrap();
    assert_eq!(first["params"]["outgoing"]["state"], "paired");

    session.connected(Instant::now(), "test");
    let changed = ui.wait_for("status").unwrap();
    assert_eq!(changed["params"]["outgoing"]["state"], "connected");

    // Round trips arrive at most every 500 ms, each with the newest value.
    let started = Instant::now();
    let mut seen = Vec::new();
    while seen.len() < 2 {
        set_rtt(&d.link, 2400 + seen.len() as u64);
        if let Some(n) = ui.notifications.iter().position(|n| n["method"] == "rtt") {
            seen.push((Instant::now(), ui.notifications.remove(n)));
            continue;
        }
        // Calls in between show that answers and pushes share the connection.
        result(ui.call("status.get", Value::Null).unwrap());
        std::thread::sleep(Duration::from_millis(20));
        assert!(started.elapsed() < Duration::from_secs(5), "no rtt pushed");
    }
    assert!(seen[1].0 - seen[0].0 >= Duration::from_millis(400));
    assert!(seen[0].1["params"]["rtt_us"].as_u64().unwrap() >= 2400);

    // Unsubscribed: nothing more after the answer.
    result(ui.call("status.unsubscribe", Value::Null).unwrap());
    std::thread::sleep(Duration::from_millis(300));
    ui.notifications.clear();
    session.lost(Instant::now(), "test");
    std::thread::sleep(Duration::from_millis(300));
    result(ui.call("status.get", Value::Null).unwrap());
    assert!(
        ui.notifications.iter().all(|n| n["method"] != "status"),
        "{:?}",
        ui.notifications
    );
}

fn set_rtt(link: &Link, rtt_us: u64) {
    link.outgoing.set_rtt_us(rtt_us);
}

#[test]
fn a_second_daemon_cannot_take_the_endpoint() {
    let d = daemon();
    assert!(ipc::bind(&d.endpoint).is_err());
}

#[test]
fn the_ui_stops_the_daemon() {
    let d = daemon();
    let mut ui = Client::connect(&d.endpoint).unwrap();
    let stop = d.current.get().stop.clone();
    assert!(!stop.load(Ordering::Relaxed));
    assert_eq!(
        result(ui.call("daemon.stop", Value::Null).unwrap()),
        json!({"ok": true})
    );
    assert!(stop.load(Ordering::Relaxed));
}

#[test]
fn the_ui_switches_and_locks() {
    let d = daemon();
    let mut ui = Client::connect(&d.endpoint).unwrap();

    // Not controlling anything yet.
    let answer = ui.call("control.switch", json!({"to": "peer"})).unwrap();
    assert_eq!(error_code(&answer), code::NOT_PAIRED);
    let mut session = Session::new("outgoing", Instant::now()).shown_in(d.link.outgoing.clone());
    let answer = ui.call("control.switch", json!({"to": "peer"})).unwrap();
    assert_eq!(error_code(&answer), code::PEER_UNREACHABLE);

    session.connected(Instant::now(), "test");
    result(ui.call("control.switch", json!({"to": "peer"})).unwrap());
    assert_eq!(d.link.take_switch(), Switch::ToPeer);
    result(ui.call("control.switch", json!({"to": "local"})).unwrap());
    assert_eq!(d.link.take_switch(), Switch::ToLocal);
    let answer = ui.call("control.switch", json!({"to": "up"})).unwrap();
    assert_eq!(error_code(&answer), code::INVALID_PARAMS);

    result(ui.call("control.lock", json!({"locked": true})).unwrap());
    assert!(d.link.locked.load(Ordering::Relaxed));
    result(ui.call("control.lock", json!({"locked": false})).unwrap());
    assert!(!d.link.locked.load(Ordering::Relaxed));
    let answer = ui.call("control.lock", json!({})).unwrap();
    assert_eq!(error_code(&answer), code::INVALID_PARAMS);
}

#[test]
fn config_set_checks_everything_then_writes() {
    let d = daemon();
    let mut ui = Client::connect(&d.endpoint).unwrap();
    let file = d.dir.join(nb_core::config::FILE);

    // Mistakes: nothing is written, and the message names the field.
    for bad in [
        json!({"colour": "blue"}),
        json!({"port": "fast"}),
        json!({"return_hotkeys": ["Ctrl+Nope"]}),
    ] {
        let answer = ui.call("config.set", bad.clone()).unwrap();
        assert_eq!(error_code(&answer), code::INVALID_CONFIG, "{bad}");
        assert!(!file.exists(), "{bad}");
    }
    let answer = ui.call("config.set", json!({"colour": 1})).unwrap();
    assert!(answer["error"]["message"]
        .as_str()
        .unwrap()
        .starts_with("colour"));

    let answer = result(
        ui.call("config.set", json!({"clipboard_mb": 10, "port": 47200}))
            .unwrap(),
    );
    assert_eq!(answer, json!({"ok": true, "restart_needed": []}));
    let written = Config::parse(&std::fs::read_to_string(&file).unwrap()).unwrap();
    assert_eq!(written.settings().clipboard_mb, 10);
    assert_eq!(written.settings().port, 47200);

    // config.get shows what was saved.
    let config = result(ui.call("config.get", Value::Null).unwrap());
    assert_eq!(config["clipboard_mb"], 10);
    assert_eq!(config["remap"].as_object().unwrap().len(), 4);

    // Only the port waits for a restart; the rest goes to the running parts.
    let answer = result(
        ui.call("config.set", json!({"port": 5000, "remap": {}}))
            .unwrap(),
    );
    assert_eq!(answer, json!({"ok": true, "restart_needed": ["port"]}));
    assert!(d.link.remap.is_full() && !d.link.hotkeys.is_full());
}

#[test]
fn layout_set_saves_and_applies_the_place() {
    let d = daemon();
    let mut ui = Client::connect(&d.endpoint).unwrap();

    for wrong in [
        json!({"peer_side": "above"}),
        json!({"shift": 10}),
        json!({"peer_side": "top", "shift": 901}),
        json!({"peer_side": "top", "shift": 0.5}),
    ] {
        let answer = ui.call("layout.set", wrong).unwrap();
        assert_eq!(error_code(&answer), code::INVALID_PARAMS);
    }
    assert_eq!(d.link.layout.get(), Side::Left.into());

    let answer = result(
        ui.call("layout.set", json!({"peer_side": "top", "shift": -250}))
            .unwrap(),
    );
    assert_eq!(answer, json!({"ok": true, "restart_needed": false}));
    let saved = nb_core::layout::Layout::load(&d.dir).unwrap();
    assert_eq!(
        (saved.peer_side, saved.shift, saved.rev),
        (Side::Top, -250, 1)
    );
    assert_eq!(d.link.layout.get(), saved, "the daemon follows at once");
    let layout = result(ui.call("layout.get", Value::Null).unwrap());
    assert_eq!(layout["peer_side"], "top");
    assert_eq!(layout["shift"], -250);
    // Without a shift the edges line up.
    ui.call("layout.set", json!({"peer_side": "right"}))
        .unwrap();
    let layout = result(ui.call("layout.get", Value::Null).unwrap());
    assert_eq!(layout["shift"], 0);
}

#[test]
fn discover_lists_the_lan_and_marks_the_paired() {
    let d = daemon();
    let mut ui = Client::connect(&d.endpoint).unwrap();
    let devices = result(ui.call("peers.discover", Value::Null).unwrap())["devices"].clone();
    assert_eq!(devices[0]["name"], "Mac");
    assert_eq!(devices[0]["addrs"], json!(["192.168.0.8"]));
    assert_eq!(devices[0]["paired"], true);
    assert_eq!(devices[1]["paired"], false);
}

/// Two free UDP ports on loopback.
fn ports() -> (u16, u16) {
    let a = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let b = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    (
        a.local_addr().unwrap().port(),
        b.local_addr().unwrap().port(),
    )
}

#[test]
fn two_daemons_pair_through_their_uis_and_forget_again() {
    let (pa, pb) = ports();
    let (a, a_id) = daemon_pairing(Some((pa, pb)));
    let (b, b_id) = daemon_pairing(Some((pb, pa)));
    let (mut ua, mut ub) = (
        Client::connect(&a.endpoint).unwrap(),
        Client::connect(&b.endpoint).unwrap(),
    );

    let answer = ua.call("peers.confirm", json!({"accept": true})).unwrap();
    assert_eq!(
        error_code(&answer),
        code::INVALID_REQUEST,
        "nothing to confirm"
    );
    let answer = ua.call("peers.pair", json!({"addr": "nowhere"})).unwrap();
    assert_eq!(error_code(&answer), code::INVALID_PARAMS);
    let answer = ua
        .call(
            "peers.pair",
            json!({"id": "ffffffffffffffffffffffffffffffff"}),
        )
        .unwrap();
    assert_eq!(error_code(&answer), code::PEER_UNREACHABLE);

    let pair = json!({"addr": "127.0.0.1"});
    assert_eq!(
        result(ua.call("peers.pair", pair.clone()).unwrap()),
        json!({"started": true})
    );
    let answer = ua.call("peers.pair", pair.clone()).unwrap();
    assert_eq!(error_code(&answer), code::BUSY);
    result(ub.call("peers.pair", pair).unwrap());

    let (ca, cb) = (
        ua.wait_for("pairing").unwrap(),
        ub.wait_for("pairing").unwrap(),
    );
    assert_eq!(ca["params"]["stage"], "code", "{ca}");
    assert_eq!(ca["params"]["code"], cb["params"]["code"]);
    assert_eq!(ca["params"]["code"].as_str().unwrap().len(), 6);
    assert_eq!(ca["params"]["peer"]["id"], b_id.as_str());
    assert_eq!(cb["params"]["peer"]["id"], a_id.as_str());
    assert_eq!(ca["params"]["expires_ms"], 120_000);

    result(ua.call("peers.confirm", json!({"accept": true})).unwrap());
    result(ub.call("peers.confirm", json!({"accept": true})).unwrap());
    let (da, db) = (
        ua.wait_for("pairing").unwrap(),
        ub.wait_for("pairing").unwrap(),
    );
    assert_eq!(da["params"]["stage"], "done", "{da}");
    assert_eq!(db["params"]["stage"], "done", "{db}");
    assert_eq!(
        da["params"]["restart_needed"], true,
        "a linked daemon restarts"
    );
    let saved = Peers::load_from(&a.dir.join(peers::FILE)).unwrap();
    assert_eq!(saved.0.len(), 1);
    assert_eq!(saved.0[0].key.device_id().to_string(), b_id);
    assert_eq!(saved.0[0].addr, Some("127.0.0.1".parse().unwrap()));

    let forget = json!({"id": b_id});
    assert_eq!(
        result(ua.call("peers.remove", forget.clone()).unwrap()),
        json!({"removed": true, "restart_needed": true})
    );
    assert!(Peers::load_from(&a.dir.join(peers::FILE))
        .unwrap()
        .is_empty());
    assert_eq!(
        result(ua.call("peers.remove", forget).unwrap())["removed"],
        false
    );
}

#[test]
fn a_refused_code_or_a_cancel_fails_as_refused() {
    let (pa, pb) = ports();
    let (a, _) = daemon_pairing(Some((pa, pb)));
    let (b, _) = daemon_pairing(Some((pb, pa)));
    let (mut ua, mut ub) = (
        Client::connect(&a.endpoint).unwrap(),
        Client::connect(&b.endpoint).unwrap(),
    );
    let pair = json!({"addr": "127.0.0.1"});
    result(ua.call("peers.pair", pair.clone()).unwrap());
    result(ub.call("peers.pair", pair).unwrap());
    ua.wait_for("pairing").unwrap();
    ub.wait_for("pairing").unwrap();
    result(ua.call("peers.confirm", json!({"accept": true})).unwrap());
    result(ub.call("peers.confirm", json!({"accept": false})).unwrap());
    for ui in [&mut ua, &mut ub] {
        let failed = ui.wait_for("pairing").unwrap();
        assert_eq!(failed["params"]["stage"], "failed", "{failed}");
        assert_eq!(failed["params"]["error"]["code"], code::REFUSED, "{failed}");
    }
    assert!(Peers::load_from(&a.dir.join(peers::FILE))
        .unwrap()
        .is_empty());

    // Nobody on the other side: cancelled while looking.
    result(ua.call("peers.pair", json!({"addr": "127.0.0.1"})).unwrap());
    drop(b);
    result(ua.call("peers.cancel", Value::Null).unwrap());
    let failed = ua.wait_for("pairing").unwrap();
    assert_eq!(failed["params"]["error"]["code"], code::REFUSED, "{failed}");
    // And it can start again.
    result(ua.call("peers.pair", json!({"addr": "127.0.0.1"})).unwrap());
    result(ua.call("peers.cancel", Value::Null).unwrap());
}

#[test]
fn connected_uis_carry_on_when_an_idle_daemon_starts_linking() {
    let d = daemon();
    d.current
        .replace(context(Arc::default(), "idle", &d.dir, None));
    let mut ui = Client::connect(&d.endpoint).unwrap();
    result(ui.call("status.subscribe", Value::Null).unwrap());
    assert_eq!(ui.wait_for("status").unwrap()["params"]["mode"], "idle");

    // Paired: the daemon goes on with a new link and context, on the same connection.
    let link = Arc::new(Link::new(Side::Left));
    let _session = Session::new("outgoing", Instant::now()).shown_in(link.outgoing.clone());
    d.current.replace(context(link, "link", &d.dir, None));
    let status = ui.wait_for("status").unwrap();
    assert_eq!(status["params"]["mode"], "link");
    assert_eq!(status["params"]["outgoing"]["state"], "paired");
    assert_eq!(
        result(ui.call("status.get", Value::Null).unwrap())["mode"],
        "link"
    );
}

#[test]
fn diag_runs_every_check_in_order_once_at_a_time() {
    let d = daemon();
    let mut ui = Client::connect(&d.endpoint).unwrap();
    // A connected session with heartbeats: the connection check samples them for 5 s, so a
    // second run surely finds the first one going.
    let mut session = Session::new("outgoing", Instant::now()).shown_in(d.link.outgoing.clone());
    session.connected(Instant::now(), "test");
    let beating = Arc::new(AtomicBool::new(true));
    let heart = {
        let (link, beating) = (d.link.clone(), beating.clone());
        std::thread::spawn(move || {
            let mut rtt = 2000;
            while beating.load(Ordering::Relaxed) {
                set_rtt(&link, rtt);
                rtt += 100;
                std::thread::sleep(Duration::from_millis(100));
            }
        })
    };
    assert_eq!(
        result(ui.call("diag.run", Value::Null).unwrap()),
        json!({"started": true})
    );
    let answer = ui.call("diag.run", Value::Null).unwrap();
    assert_eq!(error_code(&answer), code::BUSY);
    let mut finished = Vec::new();
    loop {
        let n = ui.wait_for("diag").unwrap()["params"].clone();
        if n["done"] == true {
            break;
        }
        if n["status"] != "running" {
            finished.push(n);
        }
    }
    let names: Vec<&str> = finished
        .iter()
        .map(|n| n["check"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        [
            "peer_found",
            "connection",
            "packet_loss",
            "input_capture",
            "other_kvm",
            "permissions",
            "firewall"
        ]
    );
    assert_eq!(finished[0]["status"], "ok");
    assert_eq!(finished[0]["detail"], "Mac at 192.168.0.8");
    assert_eq!(finished[1]["status"], "ok", "{}", finished[1]);
    let detail = finished[1]["detail"].as_str().unwrap();
    assert!(
        detail.starts_with("p50 ") && detail.contains("round trips"),
        "{detail}"
    );
    assert_eq!(finished[2]["status"], "skipped");
    assert_eq!(finished[4]["status"], "warn");
    let detail = finished[4]["detail"].as_str().unwrap();
    assert!(detail.starts_with("Barrier is running"), "{detail}");
    beating.store(false, Ordering::Relaxed);
    heart.join().unwrap();
    // Free again.
    result(ui.call("diag.run", Value::Null).unwrap());
}

#[test]
fn diag_export_writes_one_zip_without_keys() {
    let d = daemon();
    let mut ui = Client::connect(&d.endpoint).unwrap();
    std::fs::create_dir_all(d.dir.join("logs")).unwrap();
    std::fs::write(
        d.dir.join("logs/nexora-bridge.2026-12-26.001.log"),
        "a log line\n",
    )
    .unwrap();
    std::fs::write(d.dir.join(nb_core::config::FILE), "port = 47200\n").unwrap();
    let out = d.dir.join("out");
    std::fs::create_dir_all(&out).unwrap();

    let answer = result(ui.call("diag.export", json!({"path": out})).unwrap());
    let file = PathBuf::from(answer["file"].as_str().unwrap());
    assert!(file.starts_with(&out));
    let name = file.file_name().unwrap().to_string_lossy().into_owned();
    assert!(
        name.starts_with("nexora-bridge-diag-") && name.ends_with(".zip"),
        "{name}"
    );
    let zip = std::fs::read(&file).unwrap();
    assert!(zip.starts_with(b"PK\x03\x04"));
    let has = |needle: &[u8]| zip.windows(needle.len()).any(|w| w == needle);
    assert!(has(b"logs/nexora-bridge.2026-12-26.001.log"));
    assert!(has(b"a log line"));
    assert!(has(b"config.toml"));
    assert!(has(b"diag.json"));
    assert!(!has(b"key"), "no device keys in the bundle");

    let answer = ui
        .call("diag.export", json!({"path": d.dir.join("missing")}))
        .unwrap();
    assert_eq!(error_code(&answer), code::IO);
}

#[test]
fn the_clipboard_pauses_at_once_and_reports_what_crossed() {
    use nb_net::Clip;
    let d = daemon();
    let mut ui = Client::connect(&d.endpoint).unwrap();
    assert_eq!(
        result(ui.call("clipboard.get", Value::Null).unwrap()),
        json!({"enabled": true, "limit_mb": 50, "recent": []})
    );
    result(ui.call("status.subscribe", Value::Null).unwrap());
    ui.wait_for("status").unwrap();

    d.link.clip.record(true, &Clip::Text("abc".into()));
    let n = ui.wait_for("clipboard").unwrap()["params"].clone();
    assert_eq!(
        (n["dir"].clone(), n["kind"].clone(), n["bytes"].clone()),
        (json!("sent"), json!("text"), json!(3))
    );
    assert!(n["t_ms"].as_u64().unwrap() > 1_700_000_000_000, "unix ms");
    d.link.clip.record(false, &Clip::Png(vec![0; 10]));
    assert_eq!(
        ui.wait_for("clipboard").unwrap()["params"]["dir"],
        "received"
    );
    let recent = result(ui.call("clipboard.get", Value::Null).unwrap())["recent"].clone();
    assert_eq!(recent[0]["kind"], "image", "newest first");
    assert_eq!(recent[1]["kind"], "text");

    assert_eq!(
        result(ui.call("clipboard.set", json!({"enabled": false})).unwrap()),
        json!({"ok": true})
    );
    assert!(d.link.clip.is_paused());
    let status = ui.wait_for("status").unwrap();
    assert_eq!(status["params"]["clipboard"]["enabled"], false);
    assert_eq!(
        result(ui.call("clipboard.get", Value::Null).unwrap())["enabled"],
        false
    );
    result(ui.call("clipboard.set", json!({"enabled": true})).unwrap());
    assert!(!d.link.clip.is_paused());
    let answer = ui.call("clipboard.set", json!({})).unwrap();
    assert_eq!(error_code(&answer), code::INVALID_PARAMS);
}

#[test]
fn activity_counts_events_once_a_second_while_active() {
    let d = daemon();
    let mut ui = Client::connect(&d.endpoint).unwrap();
    let mut session = Session::new("outgoing", Instant::now()).shown_in(d.link.outgoing.clone());
    session.connected(Instant::now(), "test");
    result(ui.call("status.subscribe", Value::Null).unwrap());
    ui.wait_for("status").unwrap();
    session.activate(Instant::now(), "test");
    let started = Instant::now();
    let pusher = {
        let link = d.link.clone();
        std::thread::spawn(move || {
            while started.elapsed() < Duration::from_millis(2500) {
                for _ in 0..10 {
                    link.outgoing.count_event();
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        })
    };
    let a = ui.wait_for("activity").unwrap();
    let b = ui.wait_for("activity").unwrap();
    pusher.join().unwrap();
    assert_eq!(a["params"]["dir"], "outgoing");
    // About 100 a second; generous for slow test machines.
    let rate = b["params"]["events_per_s"].as_u64().unwrap();
    assert!((40..=150).contains(&rate), "{b}");
    assert!(ui
        .notifications
        .iter()
        .all(|n| n["method"] != "activity" || n["params"]["dir"] == "outgoing"));
}
