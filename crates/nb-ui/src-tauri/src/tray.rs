//! The tray icon and its menu: the link at a glance, and the main controls without opening
//! the window. The window sends what it knows (`tray_state`); the menu acts through the
//! daemon directly, and the window learns the result from the daemon's next status.

use std::sync::{Arc, Mutex};

use serde_json::{json, Value};
use tauri::image::Image;
use tauri::menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tauri::tray::TrayIcon;
use tauri::{AppHandle, Emitter, Manager, Runtime};

use crate::ipc::Ipc;

pub const ID: &str = "main";

/// The last state the window sent, so that menu clicks know what they toggle.
#[derive(Default)]
pub struct Shown(pub Mutex<Value>);

fn text<'a>(state: &'a Value, key: &str) -> Option<&'a str> {
    state.get(key).and_then(Value::as_str)
}

fn flag(state: &Value, key: &str) -> bool {
    state.get(key).and_then(Value::as_bool).unwrap_or(false)
}

/// The first line of the menu: where you are working, in words.
fn headline(state: &Value) -> String {
    let peer = text(state, "peer").unwrap_or("the other computer");
    let rtt = state
        .get("rtt_ms")
        .and_then(Value::as_f64)
        .map(|ms| format!(" · {ms:.0} ms"))
        .unwrap_or_default();
    match text(state, "link").unwrap_or("down") {
        "active" if text(state, "cursor") == Some("peer") => format!("Working on {peer}{rtt}"),
        "active" => format!("{peer} is using this computer{rtt}"),
        "connected" => format!("Linked with {peer}{rtt}"),
        "reconnecting" => format!("Finding {peer}…"),
        "unpaired" => "Not paired yet".into(),
        _ => "Not connected".into(),
    }
}

/// Glyph, tooltip and menu for this state.
pub fn show<R: Runtime>(
    app: &AppHandle<R>,
    tray: &TrayIcon<R>,
    state: &Value,
) -> tauri::Result<()> {
    let link = text(state, "link").unwrap_or("down");
    // A template image on macOS, which the menu bar draws in its own colour.
    tray.set_icon_templated(Some(icon(link)))?;
    tray.set_tooltip(Some(format!("Nexora Bridge: {}", headline(state))))?;

    let linked = matches!(link, "active" | "connected");
    let peer = text(state, "peer").unwrap_or("the other computer");
    let locked = flag(state, "locked");
    let on_peer = text(state, "cursor") == Some("peer");

    let head = MenuItem::with_id(app, "head", headline(state), false, None::<&str>)?;
    let switch_label = if on_peer {
        "Bring the cursor back".to_string()
    } else {
        format!("Switch to {peer}")
    };
    let switch = MenuItem::with_id(app, "switch", switch_label, linked && !locked, None::<&str>)?;
    let lock = CheckMenuItem::with_id(
        app,
        "lock",
        "Keep the cursor here",
        linked,
        locked,
        None::<&str>,
    )?;
    let clip = CheckMenuItem::with_id(
        app,
        "clip",
        "Take the clipboard along",
        !matches!(link, "down" | "unpaired"),
        flag(state, "clipboard"),
        None::<&str>,
    )?;
    let open = MenuItem::with_id(app, "open", "Open Nexora Bridge", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;
    let menu = Menu::with_items(
        app,
        &[
            &head,
            &PredefinedMenuItem::separator(app)?,
            &switch,
            &lock,
            &clip,
            &PredefinedMenuItem::separator(app)?,
            &open,
            &quit,
        ],
    )?;
    tray.set_menu(Some(menu))?;
    Ok(())
}

/// A click in the menu. Daemon calls run off the main thread.
pub fn on_menu<R: Runtime>(app: &AppHandle<R>, event: MenuEvent) {
    let state = app.state::<Shown>().0.lock().unwrap().clone();
    let (method, params) = match event.id().as_ref() {
        "open" => return open_window(app),
        "quit" => return app.exit(0),
        "switch" => {
            let to = if text(&state, "cursor") == Some("peer") {
                "local"
            } else {
                "peer"
            };
            ("control.switch", json!({ "to": to }))
        }
        "lock" => ("control.lock", json!({ "locked": !flag(&state, "locked") })),
        "clip" => (
            "clipboard.set",
            json!({ "enabled": !flag(&state, "clipboard") }),
        ),
        _ => return,
    };
    let ipc = app.state::<Arc<Ipc>>().inner().clone();
    let app = app.clone();
    std::thread::spawn(move || {
        let ok = ipc.call(method, params.clone()).is_ok();
        // The daemon does not report the lock, so the window hears it from here.
        if ok && method == "control.lock" {
            let _ = app.emit("tray://lock", params["locked"].as_bool().unwrap_or(false));
        }
    });
}

pub fn open_window<R: Runtime>(app: &AppHandle<R>) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

pub fn icon(link: &str) -> Image<'static> {
    let state = match link {
        "active" | "connected" | "reconnecting" => link,
        _ => "down",
    };
    macro_rules! icons {
        ($os:literal) => {
            match state {
                "active" => {
                    include_bytes!(concat!("../icons/tray/tray-", $os, "-active.png")).as_slice()
                }
                "connected" => {
                    include_bytes!(concat!("../icons/tray/tray-", $os, "-connected.png")).as_slice()
                }
                "reconnecting" => {
                    include_bytes!(concat!("../icons/tray/tray-", $os, "-reconnecting.png"))
                        .as_slice()
                }
                _ => include_bytes!(concat!("../icons/tray/tray-", $os, "-down.png")).as_slice(),
            }
        };
    }
    let bytes = if cfg!(target_os = "macos") {
        icons!("mac")
    } else {
        icons!("win")
    };
    Image::from_bytes(bytes).expect("tray icons are PNG files")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_headline_says_where_you_work() {
        let s = json!({"link": "active", "peer": "FAHIM", "cursor": "peer", "rtt_ms": 2.6});
        assert_eq!(headline(&s), "Working on FAHIM · 3 ms");
        let s = json!({"link": "active", "peer": "FAHIM", "cursor": "local", "rtt_ms": null});
        assert_eq!(headline(&s), "FAHIM is using this computer");
        assert_eq!(
            headline(&json!({"link": "reconnecting", "peer": "FAHIM"})),
            "Finding FAHIM…"
        );
        assert_eq!(headline(&json!({"link": "unpaired"})), "Not paired yet");
        assert_eq!(headline(&json!({})), "Not connected");
    }
}
