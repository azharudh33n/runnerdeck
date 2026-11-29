//! Tray icon, tooltip and right-click menu.

use runnerdeck_engine::engine::Status;
use runnerdeck_engine::{Effective, Mode};
use tauri::menu::{CheckMenuItem, IsMenuItem, Menu, MenuItem, PredefinedMenuItem, Submenu};
use tauri::{AppHandle, Manager, Wry};
use tauri_plugin_autostart::ManagerExt as _;
use tauri_plugin_opener::OpenerExt as _;

use crate::icon::{self, Tone};
use crate::{AppState, show_window};

pub const TRAY_ID: &str = "main";

/// The parts of the status the tray shows. The tray is rebuilt only when
/// this changes.
#[derive(Debug, Clone, PartialEq)]
pub struct TrayView {
    pub tone: Tone,
    pub title: String,
    pub tooltip: String,
    pub mode: Mode,
    pub profile: String,
    pub manual_profile: bool,
    pub profiles: Vec<String>,
    pub auto_game: bool,
    pub autostart: bool,
    pub slots: usize,
    pub busy: usize,
    pub jobs: Vec<(u32, String, Option<u64>, String)>,
    pub runner_url_base: Option<String>,
}

fn gb(b: u64) -> String {
    format!("{:.0} GB", b as f64 / 1024.0 / 1024.0 / 1024.0)
}

pub fn view(app: &AppHandle, st: &Status) -> TrayView {
    let state = app.state::<AppState>();
    let cfg = state.engine.config();
    let tone = if !st.docker_ok || st.github_ok == Some(false) {
        Tone::Error
    } else {
        match st.effective {
            Effective::Work => Tone::Work,
            Effective::Game => Tone::Game,
            Effective::Paused => Tone::Paused,
        }
    };
    let slots = st
        .profile_values
        .map(|p| p.slots as usize)
        .unwrap_or(0)
        .max(st.jobs.len());
    let mode_text = match (st.effective, st.mode) {
        (_, Mode::Paused { until: Some(t) }) => format!(
            "Paused until {}",
            t.with_timezone(&chrono::Local).format("%H:%M")
        ),
        (Effective::Paused, _) => "Paused".to_string(),
        (Effective::Game, Mode::Work) => format!("Game (auto: {})", st.probe.describe()),
        (Effective::Game, _) => "Game".to_string(),
        (Effective::Work, _) => "Work".to_string(),
    };
    let title = if !st.docker_ok {
        "Docker not reachable".to_string()
    } else if !st.problems.is_empty() {
        "Setup needed: open Settings".to_string()
    } else {
        format!("{mode_text} · {}/{} busy", st.busy_count, st.jobs.len())
    };
    let throttled = st.jobs.iter().filter(|j| j.throttled).count();
    let mut tooltip = format!("runnerdeck · {title}");
    if throttled > 0 {
        tooltip.push_str(&format!(" · {throttled} throttled"));
    }
    if st.host.memory_total > 0 {
        tooltip.push_str(&format!(
            "\nCPU {:.0}% · RAM {} / {}",
            st.host.cpu_percent,
            gb(st.host.memory_used),
            gb(st.host.memory_total)
        ));
    }
    let jobs = st
        .jobs
        .iter()
        .map(|j| {
            let state = match j.busy {
                Some(true) => "busy",
                Some(false) => "waiting",
                None => "starting",
            };
            let cpu = j
                .stats
                .map(|s| format!(" · {:.0}% CPU", s.cpu_percent))
                .unwrap_or_default();
            (
                j.slot,
                format!(
                    "Slot {} · {state} · {}m{cpu}{}",
                    j.slot,
                    j.age_secs / 60,
                    if j.throttled { " · throttled" } else { "" }
                ),
                j.runner_id,
                j.runner_name.clone(),
            )
        })
        .collect();
    let runner_url_base = match (&cfg.github.organization, &cfg.github.repository) {
        (Some(o), _) => Some(format!(
            "https://github.com/organizations/{o}/settings/actions/runners"
        )),
        (None, Some(r)) => Some(format!("https://github.com/{r}/settings/actions/runners")),
        _ => None,
    };
    TrayView {
        tone,
        tooltip,
        title,
        mode: st.mode,
        profile: st.profile.clone(),
        manual_profile: st.profile_source == runnerdeck_engine::engine::ProfileSource::Manual,
        profiles: cfg.profiles.keys().cloned().collect(),
        auto_game: st.auto_game,
        autostart: app.autolaunch().is_enabled().unwrap_or(false),
        slots,
        busy: st.busy_count,
        jobs,
        runner_url_base,
    }
}

pub fn build_menu(app: &AppHandle, v: &TrayView) -> tauri::Result<Menu<Wry>> {
    let paused = matches!(v.mode, Mode::Paused { .. });
    let title = MenuItem::with_id(app, "title", &v.title, false, None::<&str>)?;
    let work = CheckMenuItem::with_id(
        app,
        "mode:work",
        "Work",
        true,
        v.mode == Mode::Work,
        None::<&str>,
    )?;
    let game = CheckMenuItem::with_id(
        app,
        "mode:game",
        "Game",
        true,
        v.mode == Mode::Game,
        Some("Ctrl+Alt+G"),
    )?;
    let pause = CheckMenuItem::with_id(app, "mode:pause", "Paused", true, paused, None::<&str>)?;
    let pause_for = Submenu::with_id_and_items(
        app,
        "pause_for",
        "Pause for",
        true,
        &[
            &MenuItem::with_id(app, "pause:1800", "30 minutes", true, None::<&str>)?,
            &MenuItem::with_id(app, "pause:3600", "1 hour", true, None::<&str>)?,
            &MenuItem::with_id(app, "pause:7200", "2 hours", true, None::<&str>)?,
            &MenuItem::with_id(app, "pause:14400", "4 hours", true, None::<&str>)?,
        ],
    )?;
    let mut profile_items: Vec<Box<dyn IsMenuItem<Wry>>> = Vec::new();
    profile_items.push(Box::new(CheckMenuItem::with_id(
        app,
        "profile:auto",
        "Automatic (default and schedule)",
        true,
        !v.manual_profile,
        None::<&str>,
    )?));
    profile_items.push(Box::new(PredefinedMenuItem::separator(app)?));
    for p in &v.profiles {
        profile_items.push(Box::new(CheckMenuItem::with_id(
            app,
            format!("profile:{p}"),
            p,
            true,
            v.manual_profile && &v.profile == p,
            None::<&str>,
        )?));
    }
    let refs: Vec<&dyn IsMenuItem<Wry>> = profile_items.iter().map(|b| b.as_ref()).collect();
    let profile = Submenu::with_id_and_items(
        app,
        "profile",
        format!("Profile: {}", v.profile),
        true,
        &refs,
    )?;
    let auto_game = CheckMenuItem::with_id(
        app,
        "auto_game",
        "Auto game mode",
        true,
        v.auto_game,
        None::<&str>,
    )?;

    let mut job_menus: Vec<Submenu<Wry>> = Vec::new();
    for (slot, label, runner_id, _name) in &v.jobs {
        let mut items: Vec<Box<dyn IsMenuItem<Wry>>> = Vec::new();
        if runner_id.is_some() && v.runner_url_base.is_some() {
            items.push(Box::new(MenuItem::with_id(
                app,
                format!("job:github:{slot}"),
                "Open runner on GitHub",
                true,
                None::<&str>,
            )?));
        }
        items.push(Box::new(MenuItem::with_id(
            app,
            format!("job:dashboard:{slot}"),
            "Show in dashboard (cancel there)",
            true,
            None::<&str>,
        )?));
        let refs: Vec<&dyn IsMenuItem<Wry>> = items.iter().map(|b| b.as_ref()).collect();
        job_menus.push(Submenu::with_id_and_items(
            app,
            format!("job:{slot}"),
            label,
            true,
            &refs,
        )?);
    }
    let jobs_label = if v.jobs.is_empty() {
        "Jobs: none".to_string()
    } else {
        format!("Jobs ({}, {} busy)", v.jobs.len(), v.busy)
    };
    let job_refs: Vec<&dyn IsMenuItem<Wry>> = job_menus
        .iter()
        .map(|m| m as &dyn IsMenuItem<Wry>)
        .collect();
    let jobs = Submenu::with_id_and_items(app, "jobs", jobs_label, !v.jobs.is_empty(), &job_refs)?;

    let sep = || PredefinedMenuItem::separator(app);
    let dashboard = MenuItem::with_id(app, "dashboard", "Open dashboard", true, None::<&str>)?;
    let settings = MenuItem::with_id(app, "settings", "Settings…", true, None::<&str>)?;
    let autostart = CheckMenuItem::with_id(
        app,
        "autostart",
        "Start with Windows",
        true,
        v.autostart,
        None::<&str>,
    )?;
    let logs = MenuItem::with_id(app, "logs", "Open logs folder", true, None::<&str>)?;
    let quit = Submenu::with_id_and_items(
        app,
        "quit",
        "Quit",
        true,
        &[
            &MenuItem::with_id(
                app,
                "quit:stop",
                "Stop new jobs and quit",
                true,
                None::<&str>,
            )?,
            &MenuItem::with_id(
                app,
                "quit:leave",
                "Quit, leave runners as they are",
                true,
                None::<&str>,
            )?,
        ],
    )?;
    Menu::with_items(
        app,
        &[
            &title,
            &sep()?,
            &work,
            &game,
            &pause,
            &pause_for,
            &sep()?,
            &profile,
            &auto_game,
            &jobs,
            &sep()?,
            &dashboard,
            &settings,
            &autostart,
            &logs,
            &sep()?,
            &quit,
        ],
    )
}

/// Applies a view to the tray icon.
pub fn apply(app: &AppHandle, v: &TrayView) -> tauri::Result<()> {
    if let Some(tray) = app.tray_by_id(TRAY_ID) {
        tray.set_icon(Some(icon::image(v.tone, v.slots, v.busy)))?;
        tray.set_tooltip(Some(&v.tooltip))?;
        tray.set_menu(Some(build_menu(app, v)?))?;
    }
    Ok(())
}

pub fn on_menu(app: &AppHandle, id: &str) {
    let state = app.state::<AppState>();
    let engine = state.engine.clone();
    let result: anyhow::Result<()> = (|| {
        match id {
            "mode:work" => engine.set_mode(Mode::Work),
            "mode:game" => engine.set_mode(Mode::Game),
            "mode:pause" => engine.set_mode(Mode::Paused { until: None }),
            "auto_game" => engine.set_auto_game(!engine.config().game.auto_detect)?,
            "profile:auto" => engine.set_profile(None)?,
            "dashboard" => show_window(app, "main", Some("jobs")),
            "settings" => show_window(app, "main", Some("settings")),
            "logs" => {
                let dir = runnerdeck_engine::config::logs_dir();
                std::fs::create_dir_all(&dir)?;
                app.opener()
                    .open_path(dir.to_string_lossy().to_string(), None::<&str>)?;
            }
            "autostart" => {
                let al = app.autolaunch();
                if al.is_enabled().unwrap_or(false) {
                    al.disable()?;
                } else {
                    al.enable()?;
                }
            }
            "quit:stop" => crate::quit(app, true),
            "quit:leave" => crate::quit(app, false),
            other => {
                if let Some(secs) = other.strip_prefix("pause:") {
                    let secs: i64 = secs.parse()?;
                    engine.set_mode(Mode::Paused {
                        until: Some(chrono::Utc::now() + chrono::Duration::seconds(secs)),
                    });
                } else if let Some(p) = other.strip_prefix("profile:") {
                    engine.set_profile(Some(p.to_string()))?;
                } else if let Some(slot) = other.strip_prefix("job:github:") {
                    let st = engine.status();
                    let v = view(app, &st);
                    let slot: u32 = slot.parse()?;
                    if let (Some(base), Some(job)) =
                        (v.runner_url_base, st.jobs.iter().find(|j| j.slot == slot))
                        && let Some(id) = job.runner_id
                    {
                        app.opener()
                            .open_url(format!("{base}/{id}"), None::<&str>)?;
                    }
                } else if other.starts_with("job:dashboard:") {
                    show_window(app, "main", Some("jobs"));
                }
            }
        }
        Ok(())
    })();
    if let Err(e) = result {
        tracing::error!("menu {id}: {e:#}");
        crate::notify(app, &format!("{e:#}"));
    }
    crate::refresh_tray(app, true);
}
