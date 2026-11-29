//! Commands the dashboard and popover call through `invoke`.

use runnerdeck_engine::config::{self, Config};
use runnerdeck_engine::engine::Status;
use runnerdeck_engine::history::JobRecord;
use runnerdeck_engine::wslconfig::{self, WslSettings};
use runnerdeck_engine::{Mode, key};
use serde::Serialize;
use tauri::{AppHandle, State};
use tauri_plugin_autostart::ManagerExt as _;
use tauri_plugin_opener::OpenerExt as _;

use crate::AppState;

type CmdResult<T> = Result<T, String>;

fn err(e: anyhow::Error) -> String {
    format!("{e:#}")
}

#[tauri::command]
pub fn get_status(state: State<'_, AppState>) -> Status {
    state.engine.status()
}

#[tauri::command]
pub fn set_mode(app: AppHandle, state: State<'_, AppState>, mode: Mode) -> Status {
    state.engine.set_mode(mode);
    crate::refresh_tray(&app, true);
    state.engine.status()
}

#[tauri::command]
pub fn pause_for(app: AppHandle, state: State<'_, AppState>, secs: Option<u64>) -> Status {
    let until = secs.map(|s| chrono::Utc::now() + chrono::Duration::seconds(s as i64));
    state.engine.set_mode(Mode::Paused { until });
    crate::refresh_tray(&app, true);
    state.engine.status()
}

#[tauri::command]
pub fn set_profile(
    app: AppHandle,
    state: State<'_, AppState>,
    name: Option<String>,
) -> CmdResult<Status> {
    state.engine.set_profile(name).map_err(err)?;
    crate::refresh_tray(&app, true);
    Ok(state.engine.status())
}

#[tauri::command]
pub fn set_auto_game(app: AppHandle, state: State<'_, AppState>, on: bool) -> CmdResult<Status> {
    state.engine.set_auto_game(on).map_err(err)?;
    crate::refresh_tray(&app, true);
    Ok(state.engine.status())
}

#[tauri::command]
pub fn get_config(state: State<'_, AppState>) -> Config {
    state.engine.config()
}

#[tauri::command]
pub fn config_path() -> String {
    config::default_config_path().display().to_string()
}

#[tauri::command]
pub fn save_config(
    app: AppHandle,
    state: State<'_, AppState>,
    config: Config,
) -> CmdResult<Vec<String>> {
    state.engine.save_config(config).map_err(err)?;
    crate::refresh_tray(&app, true);
    Ok(state.engine.config().problems())
}

#[tauri::command]
pub async fn test_github(state: State<'_, AppState>) -> CmdResult<String> {
    state.engine.test_github().await.map_err(err)
}

/// Stores a PEM key (read by the page from a file the user picked).
#[tauri::command]
pub fn import_key(state: State<'_, AppState>, pem: String) -> CmdResult<String> {
    let path = key::default_key_path();
    key::store(pem.as_bytes(), &path).map_err(err)?;
    // Use the stored key from now on.
    let mut cfg = state.engine.config();
    if cfg.github.private_key_path.is_some() {
        cfg.github.private_key_path = None;
        state.engine.save_config(cfg).map_err(err)?;
    } else {
        // Same config, new key: rebuild the client by saving.
        state.engine.save_config(cfg).map_err(err)?;
    }
    Ok(format!(
        "Key stored (encrypted for this Windows user) at {}",
        path.display()
    ))
}

#[derive(Serialize)]
pub struct KeyStatus {
    stored: bool,
    path: String,
    using_file: Option<String>,
}

#[tauri::command]
pub fn key_status(state: State<'_, AppState>) -> KeyStatus {
    let path = key::default_key_path();
    KeyStatus {
        stored: key::load(&path).is_ok(),
        path: path.display().to_string(),
        using_file: state
            .engine
            .config()
            .github
            .private_key_path
            .map(|p| p.display().to_string()),
    }
}

#[tauri::command]
pub async fn cancel_job(
    app: AppHandle,
    state: State<'_, AppState>,
    slot: u32,
) -> CmdResult<Status> {
    state.engine.cancel_job(slot).await.map_err(err)?;
    crate::refresh_tray(&app, true);
    Ok(state.engine.status())
}

#[tauri::command]
pub fn get_history(state: State<'_, AppState>) -> Vec<JobRecord> {
    state.engine.history()
}

#[derive(Serialize)]
pub struct WslView {
    path: String,
    exists: bool,
    current: WslSettings,
    suggested: WslSettings,
    host_threads: u32,
    host_ram_gb: u32,
    docker_cpus: u32,
}

#[tauri::command]
pub async fn wsl_get(state: State<'_, AppState>) -> CmdResult<WslView> {
    let path = wslconfig::default_path();
    let ini = wslconfig::load(&path).map_err(err)?;
    let threads = std::thread::available_parallelism()
        .map(|n| n.get() as u32)
        .unwrap_or(4);
    let ram_gb = sysinfo::System::new_all()
        .map(|s| (s.total_memory() / 1024 / 1024 / 1024) as u32)
        .unwrap_or(0);
    Ok(WslView {
        exists: path.exists(),
        path: path.display().to_string(),
        current: wslconfig::read_settings(&ini),
        suggested: wslconfig::suggest(threads, ram_gb),
        host_threads: threads,
        host_ram_gb: ram_gb,
        docker_cpus: state.engine.status().ncpu,
    })
}

#[tauri::command]
pub fn wsl_save(settings: WslSettings) -> CmdResult<String> {
    let path = wslconfig::default_path();
    let mut ini = wslconfig::load(&path).map_err(err)?;
    wslconfig::apply_settings(&mut ini, &settings);
    let backup = wslconfig::save(&path, &ini).map_err(err)?;
    Ok(match backup {
        Some(b) => format!(
            "Saved. Old file backed up to {}. Run `wsl --shutdown` when no jobs run to apply it.",
            b.display()
        ),
        None => "Saved. Run `wsl --shutdown` when no jobs run to apply it.".into(),
    })
}

#[tauri::command]
pub fn open_logs(app: AppHandle) -> CmdResult<()> {
    let dir = config::logs_dir();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    app.opener()
        .open_path(dir.to_string_lossy().to_string(), None::<&str>)
        .map_err(|e| e.to_string())
}

/// Opens a GitHub page in the browser. Only github.com links are allowed.
#[tauri::command]
pub fn open_url(app: AppHandle, url: String) -> CmdResult<()> {
    if !url.starts_with("https://github.com/") {
        return Err("only https://github.com/ links can be opened".into());
    }
    app.opener()
        .open_url(url, None::<&str>)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn get_autostart(app: AppHandle) -> bool {
    app.autolaunch().is_enabled().unwrap_or(false)
}

#[tauri::command]
pub fn set_autostart(app: AppHandle, on: bool) -> CmdResult<bool> {
    let al = app.autolaunch();
    if on { al.enable() } else { al.disable() }.map_err(|e| e.to_string())?;
    crate::refresh_tray(&app, true);
    Ok(al.is_enabled().unwrap_or(false))
}

#[tauri::command]
pub fn show_dashboard(app: AppHandle, tab: Option<String>) {
    crate::show_window(&app, "main", tab.as_deref());
    if let Some(p) = tauri::Manager::get_webview_window(&app, "popover") {
        let _ = p.hide();
    }
}
