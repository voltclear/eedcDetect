mod listener;
mod proto;
mod service;

use listener::{ListenerStatus, SharedRegistry, SharedStatus, lock};
use service::Service;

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

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let registry = SharedRegistry::default();
    let status = SharedStatus::default();
    listener::spawn_all(service::ENDPOINTS, registry.clone(), status.clone());

    tauri::Builder::default()
        .manage(registry)
        .manage(status)
        .invoke_handler(tauri::generate_handler![
            version,
            list_services,
            listener_status
        ])
        .run(tauri::generate_context!())
        .expect("error while running eedcDetect");
}
