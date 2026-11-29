//! Configuration file (`config.toml`) and the paths runnerdeck uses.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

/// The whole configuration file.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Config {
    pub github: GithubConfig,
    pub runner: RunnerConfig,
    /// Name of the profile used when no schedule rule matches.
    pub profile: String,
    pub profiles: BTreeMap<String, Profile>,
    pub game: GameConfig,
    /// Rules that switch to another profile at set times (quiet hours).
    pub schedule: Vec<ScheduleRule>,
}

/// Where runners register and how runnerdeck authenticates.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct GithubConfig {
    /// GitHub App ID. The App needs "Self-hosted runners: read and write"
    /// (organization) or "Administration: read and write" (repository).
    pub app_id: u64,
    /// Organization that owns the runners. Set this or `repository`.
    pub organization: Option<String>,
    /// Repository (`owner/name`) that owns the runners. Set this or `organization`.
    pub repository: Option<String>,
    /// Path to the App private key (PEM). When empty, runnerdeck uses the
    /// key stored with `runnerdeck key import`.
    pub private_key_path: Option<PathBuf>,
    /// Runner group name (organizations only).
    pub runner_group: String,
    /// Label that names this computer. Runner names start with it.
    pub host_label: String,
    /// More labels for every runner.
    pub labels: Vec<String>,
    /// API root. Change it for GitHub Enterprise Server.
    pub api_url: String,
}

/// How job containers are started.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct RunnerConfig {
    /// Image with the GitHub runner agent (see `job-image/`).
    pub image: String,
    /// Docker network for job containers. Created if missing.
    pub network: Option<String>,
    /// Run job containers privileged, so each job has its own Docker engine.
    pub privileged: bool,
    pub pids_limit: i64,
    pub shm_size_mb: i64,
    /// Name of the environment variable that carries the JIT config.
    pub jit_env: String,
}

/// How many jobs run at once and how big each one is.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct Profile {
    pub slots: u32,
    pub cpus_per_job: u32,
    pub memory_gb: u32,
}

/// Game mode settings.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct GameConfig {
    /// CPUs each running job keeps while Game mode is on.
    pub cpus_per_job: u32,
    /// Switch to Game mode by itself when a game runs.
    pub auto_detect: bool,
    /// Treat any full-screen Direct3D app or presentation as a game.
    pub detect_fullscreen: bool,
    /// Process names (for example `cs2.exe`) that count as games.
    pub processes: Vec<String>,
    /// Seconds a game must run before Game mode starts.
    pub enter_after_secs: u64,
    /// Seconds with no game before Game mode ends.
    pub exit_after_secs: u64,
    /// Take no new jobs while Game mode is on.
    pub pause_new_jobs: bool,
}

/// Use `profile` between `start` and `end` (local time, `HH:MM`) on `days`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ScheduleRule {
    pub start: String,
    pub end: String,
    pub profile: String,
    /// Weekday names (`mon`..`sun`). Empty means every day.
    #[serde(default)]
    pub days: Vec<String>,
}

impl Default for Config {
    fn default() -> Self {
        let mut profiles = BTreeMap::new();
        profiles.insert(
            "light".into(),
            Profile {
                slots: 2,
                cpus_per_job: 4,
                memory_gb: 8,
            },
        );
        profiles.insert(
            "balanced".into(),
            Profile {
                slots: 3,
                cpus_per_job: 8,
                memory_gb: 16,
            },
        );
        profiles.insert(
            "full".into(),
            Profile {
                slots: 4,
                cpus_per_job: 8,
                memory_gb: 16,
            },
        );
        Self {
            github: GithubConfig::default(),
            runner: RunnerConfig::default(),
            profile: "balanced".into(),
            profiles,
            game: GameConfig::default(),
            schedule: Vec::new(),
        }
    }
}

impl Default for GithubConfig {
    fn default() -> Self {
        Self {
            app_id: 0,
            organization: None,
            repository: None,
            private_key_path: None,
            runner_group: "Default".into(),
            host_label: default_host_label(),
            labels: Vec::new(),
            api_url: "https://api.github.com".into(),
        }
    }
}

impl Default for RunnerConfig {
    fn default() -> Self {
        Self {
            image: "runnerdeck-job:local".into(),
            network: Some("runnerdeck_jobs".into()),
            privileged: true,
            pids_limit: 32768,
            shm_size_mb: 2048,
            jit_env: "JIT_CONFIG".into(),
        }
    }
}

impl Default for GameConfig {
    fn default() -> Self {
        Self {
            cpus_per_job: 2,
            auto_detect: true,
            detect_fullscreen: true,
            processes: Vec::new(),
            enter_after_secs: 10,
            exit_after_secs: 60,
            pause_new_jobs: true,
        }
    }
}

fn default_host_label() -> String {
    let raw = std::env::var("COMPUTERNAME").unwrap_or_else(|_| "pc".into());
    sanitize_label(&raw)
}

/// Lower-case letters, digits and `-` only, as GitHub runner names allow.
pub fn sanitize_label(raw: &str) -> String {
    let s: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    let s = s.trim_matches('-').to_string();
    if s.is_empty() { "pc".into() } else { s }
}

impl Config {
    /// Reads the file, or returns defaults when it does not exist.
    pub fn load_or_default(path: &Path) -> Result<Self> {
        if !path.exists() {
            return Ok(Self::default());
        }
        Self::load(path)
    }

    pub fn load(path: &Path) -> Result<Self> {
        let text =
            std::fs::read_to_string(path).with_context(|| format!("read {}", path.display()))?;
        let cfg: Config =
            toml::from_str(&text).with_context(|| format!("parse {}", path.display()))?;
        Ok(cfg)
    }

    /// Writes the file atomically (temp file, then rename).
    pub fn save(&self, path: &Path) -> Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let text = toml::to_string_pretty(self)?;
        let tmp = path.with_extension("toml.tmp");
        std::fs::write(&tmp, text)?;
        std::fs::rename(&tmp, path)?;
        Ok(())
    }

    /// Problems that stop runners from starting. Empty means ready.
    pub fn problems(&self) -> Vec<String> {
        let mut out = Vec::new();
        let g = &self.github;
        if g.app_id == 0 {
            out.push("github.app_id is not set".into());
        }
        match (&g.organization, &g.repository) {
            (None, None) => out.push("set github.organization or github.repository".into()),
            (Some(_), Some(_)) => {
                out.push("set only one of github.organization and github.repository".into())
            }
            (None, Some(r)) if !r.contains('/') => {
                out.push("github.repository must look like owner/name".into())
            }
            _ => {}
        }
        if !self.profiles.contains_key(&self.profile) {
            out.push(format!("profile '{}' is not defined", self.profile));
        }
        for rule in &self.schedule {
            if !self.profiles.contains_key(&rule.profile) {
                out.push(format!("schedule uses unknown profile '{}'", rule.profile));
            }
        }
        for (name, p) in &self.profiles {
            if p.cpus_per_job == 0 || p.memory_gb == 0 {
                out.push(format!(
                    "profile '{name}' needs cpus_per_job and memory_gb above 0"
                ));
            }
        }
        out
    }

    pub fn profile_named(&self, name: &str) -> Result<Profile> {
        match self.profiles.get(name) {
            Some(p) => Ok(*p),
            None => bail!("unknown profile '{name}'"),
        }
    }

    /// All runner labels, host label first.
    pub fn runner_labels(&self) -> Vec<String> {
        let mut labels = vec![
            "self-hosted".to_string(),
            "linux".to_string(),
            "x64".to_string(),
            self.github.host_label.clone(),
        ];
        for l in &self.github.labels {
            if !labels.contains(l) {
                labels.push(l.clone());
            }
        }
        labels
    }
}

/// `%APPDATA%\runnerdeck` (roaming): config.
pub fn config_dir() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("runnerdeck")
}

/// Folder name for local data. It is the app's bundle identifier, so it is
/// never the install folder (`%LOCALAPPDATA%\runnerdeck`), and the
/// uninstaller's "delete app data" option removes it.
pub const DATA_DIR_NAME: &str = "dev.runnerdeck.app";

/// `%LOCALAPPDATA%\dev.runnerdeck.app` (local): logs, history, key.
pub fn data_dir() -> PathBuf {
    dirs::data_local_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(DATA_DIR_NAME)
}

pub fn default_config_path() -> PathBuf {
    config_dir().join("config.toml")
}

pub fn logs_dir() -> PathBuf {
    data_dir().join("logs")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_round_trips_through_toml() {
        let cfg = Config::default();
        let text = toml::to_string_pretty(&cfg).unwrap();
        let back: Config = toml::from_str(&text).unwrap();
        assert_eq!(cfg, back);
    }

    #[test]
    fn partial_file_uses_defaults() {
        let cfg: Config = toml::from_str(
            "[github]\napp_id = 42\norganization = \"acme\"\n[game]\nprocesses = [\"cs2.exe\"]\n",
        )
        .unwrap();
        assert_eq!(cfg.github.app_id, 42);
        assert_eq!(cfg.github.runner_group, "Default");
        assert_eq!(cfg.game.processes, vec!["cs2.exe"]);
        assert_eq!(cfg.game.cpus_per_job, 2);
        assert!(cfg.problems().is_empty(), "{:?}", cfg.problems());
    }

    #[test]
    fn problems_found() {
        let mut cfg = Config::default();
        assert!(cfg.problems().iter().any(|p| p.contains("app_id")));
        cfg.github.app_id = 1;
        cfg.github.repository = Some("bad".into());
        assert!(cfg.problems().iter().any(|p| p.contains("owner/name")));
        cfg.github.repository = Some("a/b".into());
        cfg.profile = "nope".into();
        assert!(cfg.problems().iter().any(|p| p.contains("nope")));
    }

    #[test]
    fn save_and_load() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sub").join("config.toml");
        let mut cfg = Config::default();
        cfg.github.app_id = 7;
        cfg.save(&path).unwrap();
        assert_eq!(Config::load(&path).unwrap(), cfg);
    }

    #[test]
    fn data_dir_is_not_the_install_folder() {
        // The installer puts the app in %LOCALAPPDATA%\runnerdeck.
        assert!(data_dir().ends_with(DATA_DIR_NAME));
        assert_ne!(data_dir().file_name().unwrap(), "runnerdeck");
    }

    #[test]
    fn example_file_is_valid() {
        let cfg: Config = toml::from_str(include_str!("../../../config.example.toml")).unwrap();
        assert!(cfg.problems().is_empty(), "{:?}", cfg.problems());
        assert!(crate::schedule::validate(&cfg.schedule).is_empty());
        assert_eq!(cfg.game.processes.len(), 2);
    }

    #[test]
    fn labels_sanitized_and_deduplicated() {
        assert_eq!(sanitize_label("My_PC 01"), "my-pc-01");
        assert_eq!(sanitize_label("__"), "pc");
        let mut cfg = Config::default();
        cfg.github.host_label = "box".into();
        cfg.github.labels = vec!["box".into(), "gpu".into()];
        assert_eq!(
            cfg.runner_labels(),
            vec!["self-hosted", "linux", "x64", "box", "gpu"]
        );
    }
}
