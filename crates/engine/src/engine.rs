//! The supervisor: keeps job slots filled, applies modes and profiles,
//! watches for games, and reports status.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result, anyhow};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use tokio::sync::{Notify, broadcast, watch};

use crate::config::{Config, Profile};
use crate::cpuset;
use crate::detect::{Detector, Probe};
use crate::docker::{JobContainer, JobSpec, JobStats, Runtime};
use crate::github::Forge;
use crate::history::{self, JobRecord};
use crate::mode::{Debounce, Effective, Mode, ModeState, Reason};
use crate::schedule;

const MAX_EVENTS: usize = 100;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Level {
    Info,
    Warn,
    Error,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Event {
    pub time: DateTime<Utc>,
    pub level: Level,
    pub message: String,
    /// Worth a desktop notification.
    #[serde(default)]
    pub notify: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProfileSource {
    Manual,
    Schedule,
    Default,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JobView {
    pub slot: u32,
    pub container: String,
    pub runner_name: String,
    pub runner_id: Option<u64>,
    pub cpuset: String,
    pub base_cpuset: String,
    pub throttled: bool,
    /// From GitHub: running a job (true) or waiting (false). None: unknown.
    pub busy: Option<bool>,
    pub running: bool,
    pub age_secs: i64,
    pub stats: Option<JobStats>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct HostStats {
    pub cpu_percent: f32,
    pub memory_used: u64,
    pub memory_total: u64,
}

/// Everything the tray, dashboard and CLI show.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Status {
    pub version: String,
    pub mode: Mode,
    pub effective: Effective,
    pub reason: Reason,
    pub profile: String,
    pub profile_source: ProfileSource,
    pub profile_values: Option<Profile>,
    pub auto_game: bool,
    pub game_detected: bool,
    pub probe: Probe,
    pub jobs: Vec<JobView>,
    pub busy_count: usize,
    pub ncpu: u32,
    pub docker_ok: bool,
    pub github_ok: Option<bool>,
    pub problems: Vec<String>,
    pub last_error: Option<String>,
    pub events: Vec<Event>,
    pub host: HostStats,
}

/// Builds the GitHub client from the config.
pub type ForgeFactory<F> = Box<dyn Fn(&Config) -> Result<F> + Send + Sync>;

struct Shared {
    config: Config,
    config_path: Option<PathBuf>,
    history_path: Option<PathBuf>,
    mode: ModeState,
    manual_profile: Option<String>,
    debounce: Debounce,
    probe: Probe,
    jobs: Vec<JobContainer>,
    stats: HashMap<String, JobStats>,
    busy: HashMap<String, bool>,
    ncpu: u32,
    docker_ok: bool,
    github_ok: Option<bool>,
    last_error: Option<String>,
    events: VecDeque<Event>,
    history: Vec<JobRecord>,
    host: HostStats,
    network_ready: bool,
    next_start: Option<DateTime<Utc>>,
    last_cleanup: Option<DateTime<Utc>>,
    last_busy_refresh: Option<DateTime<Utc>>,
}

struct Inner<R: Runtime, F: Forge> {
    runtime: R,
    forge: Mutex<Option<Arc<F>>>,
    make_forge: ForgeFactory<F>,
    shared: Mutex<Shared>,
    poke: Notify,
    events_tx: broadcast::Sender<Event>,
    tick: Duration,
}

/// Cheap to clone; all clones control the same engine.
pub struct Engine<R: Runtime, F: Forge> {
    inner: Arc<Inner<R, F>>,
}

impl<R: Runtime, F: Forge> Clone for Engine<R, F> {
    fn clone(&self) -> Self {
        Self {
            inner: self.inner.clone(),
        }
    }
}

/// Options for [`Engine::new`].
pub struct EngineOptions {
    pub config_path: Option<PathBuf>,
    pub history_path: Option<PathBuf>,
    pub tick: Duration,
}

impl Default for EngineOptions {
    fn default() -> Self {
        Self {
            config_path: None,
            history_path: None,
            tick: Duration::from_secs(3),
        }
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn runner_suffix(slot: u32) -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos() ^ (d.as_secs() as u32))
        .unwrap_or(0);
    format!("{:08x}", nanos ^ slot.wrapping_mul(2_654_435_761))
}

impl<R: Runtime, F: Forge> Engine<R, F> {
    pub fn new(
        config: Config,
        runtime: R,
        make_forge: ForgeFactory<F>,
        opts: EngineOptions,
    ) -> Self {
        let history = opts
            .history_path
            .as_deref()
            .map(history::load)
            .unwrap_or_default();
        let (events_tx, _) = broadcast::channel(64);
        let debounce = Debounce::new(config.game.enter_after_secs, config.game.exit_after_secs);
        let engine = Self {
            inner: Arc::new(Inner {
                runtime,
                forge: Mutex::new(None),
                make_forge,
                shared: Mutex::new(Shared {
                    config,
                    config_path: opts.config_path,
                    history_path: opts.history_path,
                    mode: ModeState::default(),
                    manual_profile: None,
                    debounce,
                    probe: Probe::default(),
                    jobs: Vec::new(),
                    stats: HashMap::new(),
                    busy: HashMap::new(),
                    ncpu: 0,
                    docker_ok: false,
                    github_ok: None,
                    last_error: None,
                    events: VecDeque::new(),
                    history,
                    host: HostStats::default(),
                    network_ready: false,
                    next_start: None,
                    last_cleanup: None,
                    last_busy_refresh: None,
                }),
                poke: Notify::new(),
                events_tx,
                tick: opts.tick,
            }),
        };
        engine.rebuild_forge();
        engine
    }

    // ----- events ---------------------------------------------------------

    fn event(&self, level: Level, notify: bool, message: impl Into<String>) {
        let ev = Event {
            time: Utc::now(),
            level,
            message: message.into(),
            notify,
        };
        match level {
            Level::Info => tracing::info!("{}", ev.message),
            Level::Warn => tracing::warn!("{}", ev.message),
            Level::Error => tracing::error!("{}", ev.message),
        }
        {
            let mut s = lock(&self.inner.shared);
            if level == Level::Error {
                s.last_error = Some(ev.message.clone());
            }
            s.events.push_front(ev.clone());
            s.events.truncate(MAX_EVENTS);
        }
        let _ = self.inner.events_tx.send(ev);
    }

    /// New events as they happen (for notifications).
    pub fn subscribe(&self) -> broadcast::Receiver<Event> {
        self.inner.events_tx.subscribe()
    }

    // ----- controls -------------------------------------------------------

    fn rebuild_forge(&self) {
        let cfg = lock(&self.inner.shared).config.clone();
        let forge = if cfg.problems().is_empty() {
            match (self.inner.make_forge)(&cfg) {
                Ok(f) => Some(Arc::new(f)),
                Err(e) => {
                    self.event(Level::Error, true, format!("GitHub setup: {e:#}"));
                    None
                }
            }
        } else {
            None
        };
        let ok = forge.is_some();
        *lock(&self.inner.forge) = forge;
        let mut s = lock(&self.inner.shared);
        s.github_ok = if ok { s.github_ok } else { None };
        s.busy.clear();
        s.last_busy_refresh = None;
    }

    fn forge(&self) -> Option<Arc<F>> {
        lock(&self.inner.forge).clone()
    }

    /// Runs the next check now instead of waiting for the timer.
    pub fn poke(&self) {
        self.inner.poke.notify_one();
    }

    pub fn set_mode(&self, mode: Mode) {
        let changed = {
            let mut s = lock(&self.inner.shared);
            let changed = s.mode.manual != mode;
            s.mode.manual = mode;
            s.last_busy_refresh = None;
            changed
        };
        if changed {
            let msg = match mode {
                Mode::Work => "Work mode: taking jobs".to_string(),
                Mode::Game => "Game mode: running jobs throttled".to_string(),
                Mode::Paused { until: None } => "Paused: no new jobs".to_string(),
                Mode::Paused { until: Some(t) } => format!(
                    "Paused until {}",
                    t.with_timezone(&chrono::Local).format("%H:%M")
                ),
            };
            self.event(Level::Info, false, msg);
        }
        self.poke();
    }

    /// Picks a profile by hand. `None` follows the schedule and default.
    pub fn set_profile(&self, name: Option<String>) -> Result<()> {
        {
            let mut s = lock(&self.inner.shared);
            if let Some(n) = &name
                && !s.config.profiles.contains_key(n)
            {
                return Err(anyhow!("unknown profile '{n}'"));
            }
            s.manual_profile = name.clone();
            s.last_busy_refresh = None;
        }
        self.event(
            Level::Info,
            false,
            match name {
                Some(n) => format!("Profile: {n}"),
                None => "Profile: automatic".into(),
            },
        );
        self.poke();
        Ok(())
    }

    pub fn set_auto_game(&self, on: bool) -> Result<()> {
        let mut cfg = self.config();
        cfg.game.auto_detect = on;
        self.save_config(cfg)
    }

    /// Feeds an outside game signal (used by tests and the tray).
    pub fn set_game_detected(&self, on: bool) {
        let changed = {
            let mut s = lock(&self.inner.shared);
            let c = s.mode.game_detected != on;
            s.mode.game_detected = on;
            if c {
                s.last_busy_refresh = None;
            }
            c
        };
        if changed {
            self.poke();
        }
    }

    pub fn config(&self) -> Config {
        lock(&self.inner.shared).config.clone()
    }

    /// Validates, saves (when the engine has a config path) and applies.
    pub fn save_config(&self, cfg: Config) -> Result<()> {
        let sched = schedule::validate(&cfg.schedule);
        if !sched.is_empty() {
            return Err(anyhow!(sched.join("; ")));
        }
        if !cfg.profiles.contains_key(&cfg.profile) {
            return Err(anyhow!("profile '{}' is not defined", cfg.profile));
        }
        let path = lock(&self.inner.shared).config_path.clone();
        if let Some(p) = &path {
            cfg.save(p)?;
        }
        let github_changed = {
            let mut s = lock(&self.inner.shared);
            let changed = s.config.github != cfg.github;
            s.debounce
                .set_times(cfg.game.enter_after_secs, cfg.game.exit_after_secs);
            if !cfg.game.auto_detect {
                s.mode.game_detected = false;
            }
            if let Some(m) = &s.manual_profile
                && !cfg.profiles.contains_key(m)
            {
                s.manual_profile = None;
            }
            s.config = cfg;
            changed
        };
        if github_changed {
            self.rebuild_forge();
        }
        self.event(Level::Info, false, "Settings saved");
        self.poke();
        Ok(())
    }

    /// Rebuilds the GitHub client and checks the connection.
    pub async fn test_github(&self) -> Result<String>
    where
        F: Checkable,
    {
        self.rebuild_forge();
        let forge = self.forge().ok_or_else(|| {
            anyhow!(
                "GitHub is not set up: {}",
                self.config().problems().join("; ")
            )
        })?;
        let r = forge.check().await;
        lock(&self.inner.shared).github_ok = Some(r.is_ok());
        r
    }

    /// Stops the job in `slot`: unregisters the runner and removes the
    /// container. A job that is running fails on GitHub.
    pub async fn cancel_job(&self, slot: u32) -> Result<()> {
        let host = self.config().github.host_label;
        let job = self
            .inner
            .runtime
            .list_jobs(&host)
            .await?
            .into_iter()
            .find(|j| j.slot == slot)
            .ok_or_else(|| anyhow!("no job in slot {slot}"))?;
        self.inner.runtime.remove(&job.id).await?;
        if let (Some(f), Some(id)) = (self.forge(), job.runner_id) {
            let _ = f.delete_runner(id).await;
        }
        self.event(Level::Warn, false, format!("Cancelled job in slot {slot}"));
        self.poke();
        Ok(())
    }

    pub fn history(&self) -> Vec<JobRecord> {
        lock(&self.inner.shared).history.clone()
    }

    // ----- status ---------------------------------------------------------

    fn resolve_profile(s: &Shared) -> (String, ProfileSource) {
        if let Some(m) = &s.manual_profile {
            return (m.clone(), ProfileSource::Manual);
        }
        let now = chrono::Local::now().naive_local();
        if let Some(p) = schedule::active_profile(&s.config.schedule, now) {
            return (p.to_string(), ProfileSource::Schedule);
        }
        (s.config.profile.clone(), ProfileSource::Default)
    }

    pub fn status(&self) -> Status {
        let s = lock(&self.inner.shared);
        let (effective, reason) = s.mode.effective();
        let (profile, profile_source) = Self::resolve_profile(&s);
        let now = Utc::now().timestamp();
        let jobs: Vec<JobView> = s
            .jobs
            .iter()
            .map(|j| JobView {
                slot: j.slot,
                container: j.name.clone(),
                runner_name: j.runner_name.clone(),
                runner_id: j.runner_id,
                cpuset: j.cpuset.clone(),
                base_cpuset: j.base_cpuset.clone(),
                throttled: !j.base_cpuset.is_empty() && j.cpuset != j.base_cpuset,
                busy: s.busy.get(&j.runner_name).copied(),
                running: j.running,
                age_secs: (now - j.created).max(0),
                stats: s.stats.get(&j.id).copied(),
            })
            .collect();
        let mut problems = s.config.problems();
        problems.extend(schedule::validate(&s.config.schedule));
        Status {
            version: env!("CARGO_PKG_VERSION").into(),
            mode: s.mode.manual,
            effective,
            reason,
            profile_values: s.config.profiles.get(&profile).copied(),
            profile,
            profile_source,
            auto_game: s.config.game.auto_detect,
            game_detected: s.mode.game_detected,
            probe: s.probe.clone(),
            busy_count: jobs.iter().filter(|j| j.busy == Some(true)).count(),
            jobs,
            ncpu: s.ncpu,
            docker_ok: s.docker_ok,
            github_ok: s.github_ok,
            problems,
            last_error: s.last_error.clone(),
            events: s.events.iter().cloned().collect(),
            host: s.host,
        }
    }

    // ----- the loop -------------------------------------------------------

    /// Runs until `shutdown` turns true.
    pub async fn run(&self, mut shutdown: watch::Receiver<bool>) {
        self.event(
            Level::Info,
            false,
            format!("runnerdeck {} started", env!("CARGO_PKG_VERSION")),
        );
        let stats = tokio::spawn(self.clone().stats_loop(shutdown.clone()));
        let detect = tokio::spawn(self.clone().detect_loop(shutdown.clone()));
        loop {
            if let Err(e) = self.tick().await {
                let msg = format!("{e:#}");
                let repeat = lock(&self.inner.shared).last_error.as_deref() == Some(msg.as_str());
                if !repeat {
                    self.event(Level::Error, false, msg);
                }
            }
            tokio::select! {
                _ = tokio::time::sleep(self.inner.tick) => {}
                _ = self.inner.poke.notified() => {}
                _ = shutdown.changed() => break,
            }
            if *shutdown.borrow() {
                break;
            }
        }
        stats.abort();
        detect.abort();
    }

    /// One pass of the supervisor. Public for tests.
    pub async fn tick(&self) -> Result<()> {
        let now = Utc::now();
        let expired = lock(&self.inner.shared).mode.expire(now);
        if expired {
            self.event(Level::Info, true, "Pause ended: taking jobs again");
        }
        let (cfg, eff, profile_name) = {
            let s = lock(&self.inner.shared);
            (
                s.config.clone(),
                s.mode.effective().0,
                Self::resolve_profile(&s).0,
            )
        };
        let profile = cfg.profile_named(&profile_name)?;
        let host = cfg.github.host_label.clone();

        // 1. What is running?
        let jobs = match self.inner.runtime.list_jobs(&host).await {
            Ok(j) => j,
            Err(e) => {
                let was_ok = std::mem::replace(&mut lock(&self.inner.shared).docker_ok, false);
                if was_ok {
                    self.event(Level::Error, true, format!("Docker not reachable: {e:#}"));
                }
                return Err(e);
            }
        };
        let ncpu = {
            let mut s = lock(&self.inner.shared);
            if !s.docker_ok {
                s.docker_ok = true;
                s.last_error = None;
            }
            s.ncpu
        };
        let ncpu = if ncpu == 0 {
            let n = self.inner.runtime.ncpu().await?;
            lock(&self.inner.shared).ncpu = n;
            n
        } else {
            ncpu
        };
        self.record_finished(&jobs, now);

        // 2. Clear out containers that stopped but were not removed.
        let mut live = Vec::new();
        for j in jobs {
            if j.running {
                live.push(j);
            } else {
                let _ = self.inner.runtime.remove(&j.id).await;
            }
        }

        // 3. Throttle or restore CPUs.
        for j in live.iter_mut() {
            if j.base_cpuset.is_empty() {
                continue;
            }
            let base = cpuset::parse(&j.base_cpuset);
            let want = if eff == Effective::Game {
                cpuset::format(&cpuset::throttled(&base, cfg.game.cpus_per_job))
            } else {
                cpuset::format(&base)
            };
            if j.cpuset != want {
                match self.inner.runtime.set_cpuset(&j.id, &want).await {
                    Ok(()) => j.cpuset = want,
                    Err(e) => self.event(Level::Warn, false, format!("{e:#}")),
                }
            }
        }
        lock(&self.inner.shared).jobs = live.clone();

        let forge = self.forge();
        let Some(forge) = forge else {
            return Ok(());
        };

        let take_jobs = match eff {
            Effective::Work => true,
            Effective::Game => !cfg.game.pause_new_jobs,
            Effective::Paused => false,
        };

        // 4. Which runners are busy? From GitHub every 15 s, or every pass
        //    while waiting runners must be retired.
        let refresh = {
            let s = lock(&self.inner.shared);
            let must_retire = live.iter().any(|j| !take_jobs || j.slot > profile.slots);
            let every = chrono::Duration::seconds(if must_retire { 5 } else { 15 });
            s.last_busy_refresh.is_none_or(|t| now - t >= every)
        };
        if refresh && !live.is_empty() {
            match forge.list_runners().await {
                Ok(list) => {
                    let mut s = lock(&self.inner.shared);
                    s.busy = list.into_iter().map(|r| (r.name, r.busy)).collect();
                    s.github_ok = Some(true);
                    s.last_busy_refresh = Some(now);
                }
                Err(e) => {
                    {
                        let mut s = lock(&self.inner.shared);
                        s.github_ok = Some(false);
                        s.last_busy_refresh = Some(now);
                    }
                    self.event(Level::Warn, false, format!("GitHub runner list: {e:#}"));
                }
            }
        }

        // 5. Retire waiting runners that must not take a job: all of them
        //    while paused (or in Game mode with no new jobs), and the ones in
        //    slots above the profile. GitHub refuses to delete a busy runner,
        //    so a job that just started is never killed.
        let busy = lock(&self.inner.shared).busy.clone();
        for j in &live {
            let surplus = j.slot > profile.slots || j.slot == 0;
            if (take_jobs && !surplus) || busy.get(&j.runner_name) != Some(&false) {
                continue;
            }
            let Some(id) = j.runner_id else { continue };
            if forge.delete_runner(id).await.is_ok() {
                let _ = self.inner.runtime.remove(&j.id).await;
                self.event(
                    Level::Info,
                    false,
                    format!("Slot {}: removed waiting runner {}", j.slot, j.runner_name),
                );
            }
        }

        // 6. Fill free slots.
        if take_jobs {
            let wait = lock(&self.inner.shared).next_start.is_some_and(|t| now < t);
            if !wait
                && self
                    .fill_slots(&cfg, profile, ncpu, &live, forge.as_ref())
                    .await
                && let Ok(jobs) = self.inner.runtime.list_jobs(&host).await
            {
                lock(&self.inner.shared).jobs = jobs;
            }
        }

        // 7. Remove offline runners of this computer (every 15 minutes).
        let cleanup = lock(&self.inner.shared)
            .last_cleanup
            .is_none_or(|t| now - t >= chrono::Duration::minutes(15));
        if cleanup {
            lock(&self.inner.shared).last_cleanup = Some(now);
            self.cleanup_offline(&host, forge.as_ref()).await;
        }
        Ok(())
    }

    async fn fill_slots(
        &self,
        cfg: &Config,
        profile: Profile,
        ncpu: u32,
        live: &[JobContainer],
        forge: &F,
    ) -> bool {
        let used: HashSet<u32> = live.iter().map(|j| j.slot).collect();
        let free: Vec<u32> = (1..=profile.slots).filter(|s| !used.contains(s)).collect();
        if free.is_empty() {
            return false;
        }
        let mut started = false;
        if let Some(net) = &cfg.runner.network {
            let ready = lock(&self.inner.shared).network_ready;
            if !ready {
                match self.inner.runtime.ensure_network(net).await {
                    Ok(()) => lock(&self.inner.shared).network_ready = true,
                    Err(e) => {
                        self.backoff(format!("{e:#}"));
                        return false;
                    }
                }
            }
        }
        let labels = cfg.runner_labels();
        let host = &cfg.github.host_label;
        for slot in free {
            let name = format!("{host}-{slot}-{}", runner_suffix(slot));
            let cpus = cpuset::format(&cpuset::slot_cpus(slot, profile.cpus_per_job, ncpu));
            let jit = match forge.generate_jit(&name, &labels).await {
                Ok(j) => j,
                Err(e) => {
                    lock(&self.inner.shared).github_ok = Some(false);
                    self.backoff(format!("Slot {slot}: {e:#}"));
                    return started;
                }
            };
            lock(&self.inner.shared).github_ok = Some(true);
            let spec = JobSpec {
                name: format!("runnerdeck-{host}-{slot}"),
                host_label: host.clone(),
                slot,
                runner_name: name.clone(),
                runner_id: jit.runner_id,
                image: cfg.runner.image.clone(),
                network: cfg.runner.network.clone(),
                cpuset: cpus.clone(),
                memory_bytes: profile.memory_gb as i64 * 1024 * 1024 * 1024,
                privileged: cfg.runner.privileged,
                pids_limit: cfg.runner.pids_limit,
                shm_size_bytes: cfg.runner.shm_size_mb * 1024 * 1024,
                env: vec![format!("{}={}", cfg.runner.jit_env, jit.encoded)],
            };
            match self.inner.runtime.start_job(&spec).await {
                Ok(_) => {
                    started = true;
                    self.event(
                        Level::Info,
                        false,
                        format!("Slot {slot}: started runner {name} on CPUs {cpus}"),
                    );
                }
                Err(e) => {
                    let _ = forge.delete_runner(jit.runner_id).await;
                    self.backoff(format!("Slot {slot}: {e:#}"));
                    return started;
                }
            }
        }
        started
    }

    fn backoff(&self, msg: String) {
        lock(&self.inner.shared).next_start = Some(Utc::now() + chrono::Duration::seconds(30));
        let repeat = lock(&self.inner.shared).last_error.as_deref() == Some(msg.as_str());
        if !repeat {
            self.event(Level::Error, true, msg);
        }
    }

    async fn cleanup_offline(&self, host: &str, forge: &F) {
        let Ok(list) = forge.list_runners().await else {
            return;
        };
        let live: HashSet<String> = lock(&self.inner.shared)
            .jobs
            .iter()
            .map(|j| j.runner_name.clone())
            .collect();
        let prefix = format!("{host}-");
        for r in list {
            if r.status == "offline"
                && r.name.starts_with(&prefix)
                && !live.contains(&r.name)
                && forge.delete_runner(r.id).await.is_ok()
            {
                self.event(
                    Level::Info,
                    false,
                    format!("Removed offline runner {}", r.name),
                );
            }
        }
    }

    /// Writes a history record for each job container that went away.
    fn record_finished(&self, now_jobs: &[JobContainer], now: DateTime<Utc>) {
        let mut s = lock(&self.inner.shared);
        let ids: HashSet<&str> = now_jobs.iter().map(|j| j.id.as_str()).collect();
        let gone: Vec<JobContainer> = s
            .jobs
            .iter()
            .filter(|j| !ids.contains(j.id.as_str()))
            .cloned()
            .collect();
        for j in gone {
            let rec = JobRecord {
                runner_name: j.runner_name.clone(),
                slot: j.slot,
                started: j.created,
                ended: now.timestamp(),
                took_job: s.busy.get(&j.runner_name).copied().unwrap_or(true),
            };
            if let Some(p) = &s.history_path
                && let Err(e) = history::append(p, &rec)
            {
                tracing::warn!("history: {e:#}");
            }
            s.stats.remove(&j.id);
            s.history.insert(0, rec);
            s.history.truncate(history::KEEP);
        }
    }

    async fn stats_loop(self, mut shutdown: watch::Receiver<bool>) {
        let mut sys = sysinfo::System::new().ok();
        loop {
            let jobs = lock(&self.inner.shared).jobs.clone();
            let futs = jobs
                .iter()
                .map(|j| async { (j.id.clone(), self.inner.runtime.stats(&j.id).await) });
            let results = futures_util::future::join_all(futs).await;
            if let Some(sys) = sys.as_mut() {
                sys.refresh_cpu_usage();
                sys.refresh_memory();
            }
            {
                let mut s = lock(&self.inner.shared);
                for (id, r) in results {
                    if let Ok(st) = r {
                        s.stats.insert(id, st);
                    }
                }
                if let Some(sys) = sys.as_ref() {
                    s.host = HostStats {
                        cpu_percent: sys.global_cpu_usage(),
                        memory_used: sys.used_memory(),
                        memory_total: sys.total_memory(),
                    };
                }
            }
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_secs(5)) => {}
                _ = shutdown.changed() => return,
            }
        }
    }

    async fn detect_loop(self, mut shutdown: watch::Receiver<bool>) {
        let detector = Arc::new(Mutex::new(Detector::new()));
        loop {
            let cfg = lock(&self.inner.shared).config.game.clone();
            if cfg.auto_detect {
                let d = detector.clone();
                let probe = tokio::task::spawn_blocking(move || lock(&d).probe(&cfg))
                    .await
                    .unwrap_or_default();
                let raw = probe.is_game();
                let (before, after) = {
                    let mut s = lock(&self.inner.shared);
                    let before = s.mode.game_detected;
                    let after = s.debounce.feed(raw, Utc::now());
                    s.mode.game_detected = after;
                    if before != after {
                        s.last_busy_refresh = None;
                    }
                    s.probe = probe.clone();
                    (before, after)
                };
                if before != after {
                    if after {
                        self.event(
                            Level::Info,
                            true,
                            format!("Game detected ({}): CI throttled", probe.describe()),
                        );
                    } else {
                        self.event(Level::Info, true, "Game closed: CI back to full speed");
                    }
                    self.poke();
                }
            }
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_secs(3)) => {}
                _ = shutdown.changed() => return,
            }
        }
    }
}

/// A forge that can run a connection check.
pub trait Checkable {
    fn check(&self) -> impl Future<Output = Result<String>> + Send;
}

impl Checkable for crate::github::GitHub {
    async fn check(&self) -> Result<String> {
        crate::github::GitHub::check(self).await
    }
}

/// The engine with real Docker and GitHub.
pub type RealEngine = Engine<crate::docker::DockerRuntime, crate::github::GitHub>;

/// Builds the real engine from a config file path.
pub fn real_engine(config_path: PathBuf) -> Result<RealEngine> {
    let cfg = Config::load_or_default(&config_path)
        .with_context(|| format!("load {}", config_path.display()))?;
    let runtime = crate::docker::DockerRuntime::connect()?;
    let factory: ForgeFactory<crate::github::GitHub> = Box::new(|cfg: &Config| {
        let pem = crate::key::resolve(&cfg.github)?;
        crate::github::GitHub::new(&cfg.github, &pem)
    });
    Ok(Engine::new(
        cfg,
        runtime,
        factory,
        EngineOptions {
            config_path: Some(config_path),
            history_path: Some(history::default_path()),
            ..EngineOptions::default()
        },
    ))
}
