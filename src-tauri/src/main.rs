#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(windows)]
mod motion;
mod ports;

use ports::{KillOutcome, PortEntry, Scanner};
use std::sync::Mutex;
use std::thread;
use std::time::Duration;
use tauri::{Manager, State, WindowEvent};

struct AppState(Mutex<Scanner>);

#[tauri::command(async)]
fn list_ports(state: State<'_, AppState>) -> Result<Vec<PortEntry>, String> {
    let mut scanner = state.0.lock().unwrap_or_else(|e| e.into_inner());
    scanner.scan()
}

/// Uses its own process snapshot so a kill never waits on, or trusts, the last poll.
#[tauri::command(async)]
fn kill_port(port: u16, pid: u32, started_at: u64) -> Result<KillOutcome, String> {
    ports::kill(port, pid, started_at)
}

fn main() {
    let scanner = Scanner::new().expect("could not read the process list");
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .manage(AppState(Mutex::new(scanner)))
        .setup(|app| {
            let window = app.get_webview_window("main").expect("main window is configured");
            #[cfg(windows)]
            motion::enable(window.hwnd()?.0);
            // The page shows the window once it has content. Never leave it hidden if that fails.
            thread::spawn(move || {
                thread::sleep(Duration::from_secs(3));
                if !window.is_visible().unwrap_or(false) {
                    let _ = window.show();
                }
            });
            Ok(())
        })
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                // Hide first, so Windows animates the full window and not a blank one.
                api.prevent_close();
                let _ = window.hide();
                let app = window.app_handle().clone();
                thread::spawn(move || {
                    thread::sleep(Duration::from_millis(250));
                    app.exit(0);
                });
            }
        })
        .invoke_handler(tauri::generate_handler![list_ports, kill_port])
        .run(tauri::generate_context!())
        .expect("error while running Port Killer");
}
