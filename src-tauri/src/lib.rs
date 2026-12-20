mod listener;
mod proto;
mod service;

use listener::{ListenerStatus, SharedRegistry, SharedStatus, lock};
use service::Service;
use tauri_plugin_opener::OpenerExt;

#[tauri::command]
fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

/// Services heard from recently, with their latest heartbeat.
#[tauri::command]
fn list_services(registry: tauri::State<'_, SharedRegistry>) -> Vec<Service> {
    let mut reg = lock(&registry);
    reg.prune(service::now_ms(), service::DEFAULT_TIMEOUT_MS);
    reg.list()
}

/// Health of each multicast listener.
#[tauri::command]
fn listener_status(status: tauri::State<'_, SharedStatus>) -> Vec<ListenerStatus> {
    lock(&status).clone()
}

/// Open a service's web UI (eedcLogger: its login page) in the default
/// browser. Takes the service id, not a URL: the URL is the one the backend
/// built from the heartbeat (`Service::web_ui_url`), always http(s) on the
/// device's own address. Returns the URL opened.
#[tauri::command]
fn open_web_ui(
    app: tauri::AppHandle,
    registry: tauri::State<'_, SharedRegistry>,
    id: String,
) -> Result<String, String> {
    let url = lock(&registry)
        .get(&id)
        .ok_or("the service is gone")?
        .web_ui_url
        .clone()
        .ok_or("the service has no web UI")?;
    app.opener()
        .open_url(&url, None::<&str>)
        .map_err(|e| format!("could not open {url}: {e}"))?;
    Ok(url)
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let registry = SharedRegistry::default();
    let status = SharedStatus::default();
    listener::spawn_all(service::ENDPOINTS, registry.clone(), status.clone());

    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .manage(registry)
        .manage(status)
        .invoke_handler(tauri::generate_handler![
            version,
            list_services,
            listener_status,
            open_web_ui
        ])
        .run(tauri::generate_context!())
        .expect("error while running eedcDetect");
}
