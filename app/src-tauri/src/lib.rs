//! runnerdeck tray app: hosts the engine, the tray menu, a popover with live
//! jobs, and the dashboard window.

mod commands;
mod icon;
mod tray;

use std::sync::Mutex;
use std::time::{Duration, Instant};

use runnerdeck_engine::config;
use runnerdeck_engine::ipc;
use runnerdeck_engine::{Mode, RealEngine};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, RunEvent, WindowEvent};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, ShortcutState};
use tauri_plugin_notification::NotificationExt;
use tauri_plugin_positioner::{Position, WindowExt};

pub struct AppState {
    pub engine: RealEngine,
    shutdown: tokio::sync::watch::Sender<bool>,
    last_view: Mutex<Option<tray::TrayView>>,
    popover_hidden_at: Mutex<Option<Instant>>,
}

const HOTKEY: &str = "ctrl+alt+g";

pub fn notify(app: &AppHandle, body: &str) {
    if let Err(e) = app
        .notification()
        .builder()
        .title("runnerdeck")
        .body(body)
        .show()
    {
        tracing::warn!("notification: {e}");
    }
}

/// Shows a window. For the dashboard, `tab` picks the tab to open.
pub fn show_window(app: &AppHandle, label: &str, tab: Option<&str>) {
    if let Some(w) = app.get_webview_window(label) {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
        if let Some(t) = tab {
            let _ = w.emit("open-tab", t);
        }
    }
}

fn toggle_popover(app: &AppHandle) {
    let Some(w) = app.get_webview_window("popover") else {
        return;
    };
    // A click on the tray first blurs (and hides) the popover; do not show
    // it again right away.
    let recently_hidden = app
        .state::<AppState>()
        .popover_hidden_at
        .lock()
        .unwrap()
        .is_some_and(|t| t.elapsed() < Duration::from_millis(300));
    if w.is_visible().unwrap_or(false) || recently_hidden {
        let _ = w.hide();
        return;
    }
    if w.move_window(Position::TrayCenter).is_err() {
        let _ = w.move_window(Position::BottomRight);
    }
    let _ = w.show();
    let _ = w.set_focus();
    let _ = w.emit("refresh", ());
}

/// Rebuilds the tray when what it shows changed (or `force`).
///
/// Never holds a lock while it touches the tray: tray calls from other
/// threads wait for the main thread, and the main thread can be waiting in
/// this function too. The update is queued on the main thread instead.
pub fn refresh_tray(app: &AppHandle, force: bool) {
    let state = app.state::<AppState>();
    let st = state.engine.status();
    let v = tray::view(app, &st);
    {
        let mut last = state.last_view.lock().unwrap_or_else(|e| e.into_inner());
        if !force && last.as_ref() == Some(&v) {
            return;
        }
        *last = Some(v.clone());
    }
    let handle = app.clone();
    let queued = app.run_on_main_thread(move || {
        if let Err(e) = tray::apply(&handle, &v) {
            tracing::warn!("tray update: {e}");
        }
    });
    if let Err(e) = queued {
        tracing::warn!("tray update not queued: {e}");
    }
}

/// Quits the app. With `stop_jobs`, first pauses so waiting runners are
/// unregistered; running jobs always finish in their containers.
pub fn quit(app: &AppHandle, stop_jobs: bool) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let state = app.state::<AppState>();
        if stop_jobs {
            state.engine.set_mode(Mode::Paused { until: None });
            // A few passes so GitHub reports which runners wait.
            for _ in 0..3 {
                let _ = state.engine.tick().await;
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
        }
        let _ = state.shutdown.send(true);
        app.exit(0);
    });
}

fn init_logging() {
    let dir = config::logs_dir();
    let _ = std::fs::create_dir_all(&dir);
    let file = tracing_appender::rolling::daily(&dir, "runnerdeck.log");
    let (writer, guard) = tracing_appender::non_blocking(file);
    // The guard flushes logs; keep it for the life of the process.
    Box::leak(Box::new(guard));
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| "runnerdeck_engine=info,runnerdeck_app_lib=info".into());
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(writer)
        .with_ansi(false)
        .try_init();
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    init_logging();
    let builder = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            show_window(app, "main", None);
        }))
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            Some(vec!["--minimized"]),
        ))
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_positioner::init())
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(|app, _shortcut, event| {
                    if event.state == ShortcutState::Pressed {
                        let engine = &app.state::<AppState>().engine;
                        let next = if engine.status().mode == Mode::Game {
                            Mode::Work
                        } else {
                            Mode::Game
                        };
                        engine.set_mode(next);
                        refresh_tray(app, true);
                    }
                })
                .build(),
        )
        .invoke_handler(tauri::generate_handler![
            commands::get_status,
            commands::set_mode,
            commands::pause_for,
            commands::set_profile,
            commands::set_auto_game,
            commands::get_config,
            commands::save_config,
            commands::test_github,
            commands::import_key,
            commands::key_status,
            commands::cancel_job,
            commands::get_history,
            commands::wsl_get,
            commands::wsl_save,
            commands::open_logs,
            commands::open_url,
            commands::get_autostart,
            commands::set_autostart,
            commands::show_dashboard,
            commands::config_path,
        ])
        .on_window_event(|window, event| match event {
            WindowEvent::CloseRequested { api, .. } => {
                api.prevent_close();
                let _ = window.hide();
            }
            WindowEvent::Focused(false) if window.label() == "popover" => {
                let _ = window.hide();
                *window
                    .app_handle()
                    .state::<AppState>()
                    .popover_hidden_at
                    .lock()
                    .unwrap() = Some(Instant::now());
            }
            _ => {}
        })
        .setup(|app| {
            let handle = app.handle().clone();
            let pipe = ipc::default_pipe_name();
            // The pipe must be created inside the async runtime's reactor.
            let bind_name = pipe.clone();
            let first = match tauri::async_runtime::block_on(async move { ipc::bind(&bind_name) }) {
                Ok(p) => p,
                Err(e) => {
                    tracing::error!("{e:#}");
                    notify(
                        &handle,
                        "runnerdeck is already running (tray or `runnerdeck run`).",
                    );
                    std::process::exit(1);
                }
            };
            let engine = runnerdeck_engine::real_engine(config::default_config_path())?;
            let (tx, rx) = tokio::sync::watch::channel(false);
            app.manage(AppState {
                engine: engine.clone(),
                shutdown: tx,
                last_view: Mutex::new(None),
                popover_hidden_at: Mutex::new(None),
            });

            // Engine, control pipe, and notifications.
            {
                let e = engine.clone();
                let r = rx.clone();
                tauri::async_runtime::spawn(async move { e.run(r).await });
            }
            tauri::async_runtime::spawn(ipc::serve(engine.clone(), pipe, first, rx.clone()));
            {
                let mut events = engine.subscribe();
                let h = handle.clone();
                tauri::async_runtime::spawn(async move {
                    while let Ok(ev) = events.recv().await {
                        if ev.notify {
                            notify(&h, &ev.message);
                        }
                        refresh_tray(&h, false);
                    }
                });
            }

            // Tray.
            let st = engine.status();
            let v = tray::view(&handle, &st);
            let menu = tray::build_menu(&handle, &v)?;
            TrayIconBuilder::with_id(tray::TRAY_ID)
                .icon(icon::image(v.tone, v.slots, v.busy))
                .tooltip(&v.tooltip)
                .menu(&menu)
                .show_menu_on_left_click(false)
                .on_menu_event(|app, event| tray::on_menu(app, event.id().as_ref()))
                .on_tray_icon_event(|tray, event| {
                    tauri_plugin_positioner::on_tray_event(tray.app_handle(), &event);
                    if let TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    } = event
                    {
                        toggle_popover(tray.app_handle());
                    }
                })
                .build(app)?;
            *app.state::<AppState>().last_view.lock().unwrap() = Some(v);

            // Keep the tray current (status changes without events: CPU, busy).
            {
                let h = handle.clone();
                tauri::async_runtime::spawn(async move {
                    loop {
                        tokio::time::sleep(Duration::from_secs(2)).await;
                        refresh_tray(&h, false);
                    }
                });
            }

            if let Err(e) = app.global_shortcut().register(HOTKEY) {
                tracing::warn!("hotkey {HOTKEY} not available: {e}");
            }

            // First run: open settings so the user can set up GitHub.
            let started_hidden = std::env::args().any(|a| a == "--minimized");
            if !engine.config().problems().is_empty() && !started_hidden {
                show_window(&handle, "main", Some("settings"));
            }
            Ok(())
        });

    let app = builder
        .build(tauri::generate_context!())
        .expect("failed to build the runnerdeck app");
    app.run(|_app, event| {
        // Keep running in the tray when every window is hidden or closed.
        if let RunEvent::ExitRequested { api, code, .. } = event
            && code.is_none()
        {
            api.prevent_exit();
        }
    });
}
