//! The Nexora Bridge window and tray icon. The daemon does the work; this is a client of
//! its local socket (docs/IPC.md). Closing the window hides it; the tray icon stays until
//! Quit.

// No console window next to the app on Windows in release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod daemon;
mod ipc;
#[cfg(target_os = "macos")]
mod launchd;
mod system;

use std::sync::Arc;

use serde_json::{json, Value};
use tauri::image::Image;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, State, WindowEvent};

use ipc::Ipc;

const TRAY: &str = "main";

#[tauri::command]
async fn ipc_call(ipc: State<'_, Arc<Ipc>>, method: String, params: Value) -> Result<Value, Value> {
    let ipc = ipc.inner().clone();
    tauri::async_runtime::spawn_blocking(move || ipc.call(&method, params))
        .await
        .unwrap_or_else(|e| Err(json!({"code": -1, "message": e.to_string()})))
}

#[tauri::command]
fn ipc_connected(ipc: State<'_, Arc<Ipc>>) -> bool {
    ipc.connected()
}

/// Run something that waits for the daemon off the main thread.
async fn off_main(
    ipc: State<'_, Arc<Ipc>>,
    what: fn(&Ipc) -> std::io::Result<()>,
) -> Result<(), String> {
    let ipc = ipc.inner().clone();
    tauri::async_runtime::spawn_blocking(move || what(&ipc).map_err(|e| e.to_string()))
        .await
        .unwrap_or_else(|e| Err(e.to_string()))
}

#[tauri::command]
async fn daemon_start(ipc: State<'_, Arc<Ipc>>) -> Result<(), String> {
    off_main(ipc, daemon::start).await
}

#[tauri::command]
async fn daemon_restart(ipc: State<'_, Arc<Ipc>>) -> Result<(), String> {
    off_main(ipc, daemon::restart).await
}

/// From the tray. If it fails, the window shows that nothing runs and offers the start.
fn from_tray(app: &AppHandle, what: fn(&Ipc) -> std::io::Result<()>) {
    let (app, ipc) = (app.clone(), app.state::<Arc<Ipc>>().inner().clone());
    std::thread::spawn(move || {
        if what(&ipc).is_err() {
            show(&app);
        }
    });
}

/// The window tells the tray what the link looks like: active, connected, reconnecting,
/// down or unpaired.
#[tauri::command]
fn tray_state(app: AppHandle, link: String) {
    if let Some(tray) = app.tray_by_id(TRAY) {
        set_tray(&tray, &link);
    }
}

#[tauri::command]
fn run_fix(fix: String) -> Result<(), String> {
    system::run_fix(&fix).map_err(|e| e.to_string())
}

#[tauri::command]
fn export_folder(app: AppHandle) -> String {
    app.path()
        .download_dir()
        .or_else(|_| app.path().home_dir())
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default()
}

#[tauri::command]
fn reveal(path: String) -> Result<(), String> {
    system::reveal(&path).map_err(|e| e.to_string())
}

fn tray_icon(link: &str) -> Image<'static> {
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

fn tooltip(link: &str) -> &'static str {
    match link {
        "active" => "Nexora Bridge: in use",
        "connected" => "Nexora Bridge: connected",
        "reconnecting" => "Nexora Bridge: finding the other computer",
        "unpaired" => "Nexora Bridge: not paired",
        _ => "Nexora Bridge: not connected",
    }
}

fn set_tray(tray: &TrayIcon, link: &str) {
    // A template image on macOS, which the menu bar draws in its own colour.
    let _ = tray.set_icon_templated(Some(tray_icon(link)));
    let _ = tray.set_tooltip(Some(tooltip(link)));
}

fn show(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

fn main() {
    // Without a window, for the logon task and the installer.
    #[cfg(windows)]
    match std::env::args().nth(1).as_deref() {
        Some("--daemon") => std::process::exit(daemon::run()),
        Some("--stop-daemon") => std::process::exit(daemon::stop_running()),
        _ => {}
    }
    let ipc = Ipc::new();
    tauri::Builder::default()
        // Has to be the first plugin. The second one ends at once.
        .plugin(tauri_plugin_single_instance::init(|app, _, _| show(app)))
        .manage(ipc.clone())
        .invoke_handler(tauri::generate_handler![
            ipc_call,
            ipc_connected,
            daemon_start,
            daemon_restart,
            tray_state,
            run_fix,
            export_folder,
            reveal
        ])
        .setup(move |app| {
            let open = MenuItem::with_id(app, "open", "Open Nexora Bridge", true, None::<&str>)?;
            let quit = MenuItem::with_id(app, "quit", "Quit this window", true, None::<&str>)?;
            let restart =
                MenuItem::with_id(app, "restart", "Restart the bridge", true, None::<&str>)?;
            let stop = MenuItem::with_id(app, "stop", "Stop the bridge", true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&open, &restart, &stop, &quit])?;
            let tray = TrayIconBuilder::with_id(TRAY)
                .icon_templated(tray_icon("down"))
                .tooltip(tooltip("down"))
                .menu(&menu)
                .show_menu_on_left_click(cfg!(target_os = "macos"))
                .on_menu_event(|app, event| match event.id().as_ref() {
                    "open" => show(app),
                    "restart" => from_tray(app, daemon::restart),
                    "stop" => from_tray(app, daemon::stop),
                    "quit" => app.exit(0),
                    _ => {}
                })
                .on_tray_icon_event(|tray, event| {
                    if let TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    } = event
                    {
                        show(tray.app_handle());
                    }
                })
                .build(app)?;

            let handle = app.handle().clone();
            let notify = handle.clone();
            let starter = ipc.clone();
            // The daemon names this app as its responsible code (see `launchd::plist`), so
            // macOS asks the app for the Local Network permission. An agent cannot show that
            // question; the window can. Connecting a UDP socket to a local address brings it
            // up without sending anything (Apple TN3179, "Trigger the local network alert").
            #[cfg(target_os = "macos")]
            std::thread::spawn(|| {
                let _ = std::net::UdpSocket::bind("0.0.0.0:0")
                    .and_then(|socket| socket.connect("224.0.0.251:5353"));
            });
            // After the app was moved or updated, the daemon that runs may be another
            // bundle's: start this one's instead.
            #[cfg(target_os = "macos")]
            if launchd::outdated() {
                let ipc = ipc.clone();
                std::thread::spawn(move || {
                    if let Err(e) = daemon::restart(&ipc) {
                        eprintln!("could not move the daemon to this app: {e}");
                    }
                });
            }
            ipc.run(
                move |method, params| {
                    let _ =
                        notify.emit("ipc://notify", json!({"method": method, "params": params}));
                },
                move |up| {
                    let _ = handle.emit("ipc://connection", up);
                    if !up {
                        set_tray(&tray, "down");
                    }
                },
                // On a thread of its own: this one has to go on and connect to it. If it
                // fails, the window offers a button, which shows the reason.
                move || {
                    std::thread::spawn(move || daemon::start(&starter));
                },
            );
            Ok(())
        })
        .on_window_event(|window, event| {
            // Closing hides the window: the bridge keeps running and the tray brings it back.
            if let WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                let _ = window.hide();
            }
        })
        .run(tauri::generate_context!())
        .expect("could not start the Nexora Bridge window");
}
