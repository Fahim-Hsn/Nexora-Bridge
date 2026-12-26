//! The Nexora Bridge window and tray icon. The daemon does the work; this is a client of
//! its local socket (docs/IPC.md). Closing the window hides it; the tray icon stays until
//! Quit.

// No console window next to the app on Windows in release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod ipc;
mod system;
mod tray;

use std::sync::Arc;

use serde_json::{json, Value};
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, State, WindowEvent};

use ipc::Ipc;
use tray::Shown;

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

/// The window tells the tray what it knows: link, peer name, where the cursor is, the lock,
/// the clipboard and the round trip (src/lib/system.ts `TrayState`).
#[tauri::command]
fn tray_state(app: AppHandle, shown: State<'_, Shown>, state: Value) {
    *shown.0.lock().unwrap() = state.clone();
    if let Some(tray) = app.tray_by_id(tray::ID) {
        let _ = tray::show(&app, &tray, &state);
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

fn main() {
    let ipc = Ipc::new();
    tauri::Builder::default()
        .manage(ipc.clone())
        .manage(Shown::default())
        .invoke_handler(tauri::generate_handler![
            ipc_call,
            ipc_connected,
            tray_state,
            run_fix,
            export_folder,
            reveal
        ])
        .setup(move |app| {
            // Until the window reports, the menu only opens the window or quits.
            let open = MenuItem::with_id(app, "open", "Open Nexora Bridge", true, None::<&str>)?;
            let quit = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&open, &quit])?;
            let tray = TrayIconBuilder::with_id(tray::ID)
                .icon_templated(tray::icon("down"))
                .tooltip("Nexora Bridge")
                .menu(&menu)
                // macOS: a click opens the menu. Windows: a left click opens the window,
                // a right click the menu.
                .show_menu_on_left_click(cfg!(target_os = "macos"))
                .on_menu_event(tray::on_menu)
                .on_tray_icon_event(|tray, event| {
                    if cfg!(target_os = "macos") {
                        return;
                    }
                    if let TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    } = event
                    {
                        tray::open_window(tray.app_handle());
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
                        let _ = tray::show(&handle, &tray, &json!({"link": "down"}));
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
