//! The Nexora Bridge window and tray icon. The daemon does the work; this is a client of
//! its local socket (docs/IPC.md). Closing the window hides it; the tray icon stays until
//! Quit.

// No console window next to the app on Windows in release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod ipc;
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
    let ipc = Ipc::new();
    tauri::Builder::default()
        .manage(ipc.clone())
        .invoke_handler(tauri::generate_handler![
            ipc_call,
            ipc_connected,
            tray_state,
            run_fix,
            export_folder,
            reveal
        ])
        .setup(move |app| {
            let open = MenuItem::with_id(app, "open", "Open Nexora Bridge", true, None::<&str>)?;
            let quit = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&open, &quit])?;
            let tray = TrayIconBuilder::with_id(TRAY)
                .icon_templated(tray_icon("down"))
                .tooltip(tooltip("down"))
                .menu(&menu)
                .show_menu_on_left_click(cfg!(target_os = "macos"))
                .on_menu_event(|app, event| match event.id().as_ref() {
                    "open" => show(app),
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
