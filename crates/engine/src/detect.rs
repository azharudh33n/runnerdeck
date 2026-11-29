//! Is a game running? Full-screen state from the Windows shell plus a list
//! of game process names. Windows sends no event when a full-screen app
//! starts or stops, so the engine polls this every few seconds.

use serde::{Deserialize, Serialize};
use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, RefreshKind, System};

use crate::config::GameConfig;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Probe {
    /// Full-screen state from the shell, if it counts as a game.
    pub fullscreen: Option<String>,
    /// First game process found.
    pub process: Option<String>,
}

impl Probe {
    pub fn is_game(&self) -> bool {
        self.fullscreen.is_some() || self.process.is_some()
    }

    pub fn describe(&self) -> String {
        match (&self.process, &self.fullscreen) {
            (Some(p), _) => p.clone(),
            (None, Some(f)) => f.clone(),
            (None, None) => "no game".into(),
        }
    }
}

pub struct Detector {
    sys: Option<System>,
}

impl Default for Detector {
    fn default() -> Self {
        Self::new()
    }
}

impl Detector {
    pub fn new() -> Self {
        Self {
            sys: System::new_with_specifics(
                RefreshKind::nothing().with_processes(ProcessRefreshKind::nothing()),
            )
            .ok(),
        }
    }

    pub fn probe(&mut self, cfg: &GameConfig) -> Probe {
        let fullscreen = if cfg.detect_fullscreen {
            fullscreen_state()
        } else {
            None
        };
        let process = match self.sys.as_mut() {
            Some(sys) if !cfg.processes.is_empty() => {
                sys.refresh_processes_specifics(
                    ProcessesToUpdate::All,
                    true,
                    ProcessRefreshKind::nothing(),
                );
                let names: Vec<String> = sys
                    .processes()
                    .values()
                    .map(|p| p.name().to_string_lossy().to_string())
                    .collect();
                match_process(&cfg.processes, names.iter().map(String::as_str))
            }
            _ => None,
        };
        Probe {
            fullscreen,
            process,
        }
    }
}

/// First configured game name found among running process names. Matching
/// ignores case and a missing `.exe`.
pub fn match_process<'a>(
    wanted: &[String],
    running: impl Iterator<Item = &'a str>,
) -> Option<String> {
    let norm = |s: &str| {
        let s = s.trim().to_ascii_lowercase();
        s.strip_suffix(".exe").map(str::to_string).unwrap_or(s)
    };
    let wanted: Vec<String> = wanted
        .iter()
        .map(|w| norm(w))
        .filter(|w| !w.is_empty())
        .collect();
    for name in running {
        let n = norm(name);
        if wanted.contains(&n) {
            return Some(name.to_string());
        }
    }
    None
}

#[cfg(windows)]
fn fullscreen_state() -> Option<String> {
    use windows::Win32::UI::Shell::{
        QUNS_BUSY, QUNS_PRESENTATION_MODE, QUNS_RUNNING_D3D_FULL_SCREEN,
        SHQueryUserNotificationState,
    };
    let state = unsafe { SHQueryUserNotificationState() }.ok()?;
    if state == QUNS_RUNNING_D3D_FULL_SCREEN {
        Some("full-screen game (Direct3D)".into())
    } else if state == QUNS_BUSY {
        Some("full-screen app".into())
    } else if state == QUNS_PRESENTATION_MODE {
        Some("presentation mode".into())
    } else {
        None
    }
}

#[cfg(not(windows))]
fn fullscreen_state() -> Option<String> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn process_match_ignores_case_and_exe() {
        let wanted = vec![
            "CS2.exe".to_string(),
            "valorant".to_string(),
            " ".to_string(),
        ];
        assert_eq!(
            match_process(&wanted, ["explorer.exe", "cs2.EXE"].into_iter()),
            Some("cs2.EXE".into())
        );
        assert_eq!(
            match_process(&wanted, ["VALORANT.exe"].into_iter()),
            Some("VALORANT.exe".into())
        );
        assert_eq!(match_process(&wanted, ["code.exe"].into_iter()), None);
        assert_eq!(match_process(&[], ["cs2.exe"].into_iter()), None);
    }

    #[test]
    fn probe_runs_without_config() {
        let mut d = Detector::new();
        let cfg = GameConfig {
            detect_fullscreen: false,
            processes: vec!["surely-not-running-xyz.exe".into()],
            ..GameConfig::default()
        };
        assert!(!d.probe(&cfg).is_game());
    }
}
