//! The IPC server over a real named pipe or Unix socket, with a test client.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use nb_core::config::Config;
use nb_core::ipc::{self, code, Client, Context, Device, PeerView};
use nb_core::layout::Side;
use nb_core::session::Session;
use nb_core::{Link, Switch};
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
    let endpoint = endpoint();
    let link = Arc::new(Link::default());
    let dir = std::env::temp_dir().join(unique());
    std::fs::create_dir_all(&dir).unwrap();
    let context = Context {
        link: link.clone(),
        device: Device {
            id: "924859db558bf4c11d2d1b32e244dcd2".into(),
            name: "PC".into(),
            os: "windows".into(),
        },
        mode: "link",
        config: Mutex::new(Config::default()),
        peer_side: Mutex::new(Side::Left),
        dir: Some(dir.clone()),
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
    };
    let listener = ipc::bind(&endpoint).expect("bind");
    let stop = Arc::new(AtomicBool::new(false));
    let thread = ipc::serve(listener, Arc::new(context), stop.clone());
    Daemon {
        endpoint,
        link,
        dir,
        stop,
        thread: Some(thread),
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
    let answer = ui.call("diag.run", Value::Null).unwrap();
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
    assert_eq!(
        answer,
        json!({"ok": true, "restart_needed": ["clipboard_mb"]})
    );
    let written = Config::parse(&std::fs::read_to_string(&file).unwrap()).unwrap();
    assert_eq!(written.settings().clipboard_mb, 10);
    assert_eq!(written.settings().port, 47200);

    // config.get shows what was saved.
    let config = result(ui.call("config.get", Value::Null).unwrap());
    assert_eq!(config["clipboard_mb"], 10);
    assert_eq!(config["remap"].as_object().unwrap().len(), 4);
}

#[test]
fn layout_set_saves_the_side() {
    let d = daemon();
    let mut ui = Client::connect(&d.endpoint).unwrap();

    let answer = ui
        .call("layout.set", json!({"peer_side": "above"}))
        .unwrap();
    assert_eq!(error_code(&answer), code::INVALID_PARAMS);

    let answer = result(
        ui.call("layout.set", json!({"peer_side": "right"}))
            .unwrap(),
    );
    assert_eq!(answer, json!({"ok": true, "restart_needed": true}));
    let saved = nb_core::layout::Layout::load(&d.dir).unwrap();
    assert_eq!(saved.peer_side, Side::Right);
    let layout = result(ui.call("layout.get", Value::Null).unwrap());
    assert_eq!(layout["peer_side"], "right");
}
