//! Supervisor behaviour with fake Docker and fake GitHub.

mod common;

use common::*;
use runnerdeck_engine::config::Config;
use runnerdeck_engine::engine::{Engine, EngineOptions, ForgeFactory};
use runnerdeck_engine::github::Runner;
use runnerdeck_engine::{Effective, Mode};

fn config() -> Config {
    let mut c = Config::default();
    c.github.app_id = 1;
    c.github.organization = Some("acme".into());
    c.github.host_label = "box".into();
    c.profile = "full".into(); // 4 slots x 8 CPUs x 16 GB
    c.game.auto_detect = false;
    c
}

fn engine(cfg: Config) -> (Engine<FakeDocker, FakeHub>, FakeDocker, FakeHub) {
    let docker = FakeDocker::default();
    let hub = FakeHub::default();
    let h = hub.clone();
    let factory: ForgeFactory<FakeHub> = Box::new(move |_| Ok(h.clone()));
    let e = Engine::new(cfg, docker.clone(), factory, EngineOptions::default());
    (e, docker, hub)
}

#[tokio::test]
async fn fills_all_slots_with_separate_cpus() {
    let (e, docker, _hub) = engine(config());
    e.tick().await.unwrap();
    {
        let s = docker.0.lock().unwrap();
        assert_eq!(s.started.len(), 4);
        let sets: Vec<&str> = s.started.iter().map(|j| j.cpuset.as_str()).collect();
        assert_eq!(sets, vec!["0-7", "8-15", "16-23", "0-1,24-29"]);
        let j = &s.started[0];
        assert_eq!(j.memory_bytes, 16 * 1024 * 1024 * 1024);
        assert_eq!(j.env, vec!["JIT_CONFIG=jit-1".to_string()]);
        assert!(j.runner_name.starts_with("box-1-"));
        assert_eq!(j.name, "runnerdeck-box-1");
        assert!(s.networks.contains("runnerdeck_jobs"));
    }
    // a second pass starts nothing new
    e.tick().await.unwrap();
    assert_eq!(docker.0.lock().unwrap().started.len(), 4);
    assert_eq!(e.status().jobs.len(), 4);
}

#[tokio::test]
async fn game_mode_throttles_and_work_restores() {
    let (e, docker, hub) = engine(config());
    e.tick().await.unwrap();
    hub.set_busy("box-", true);
    e.set_mode(Mode::Game);
    e.tick().await.unwrap();
    {
        let s = docker.0.lock().unwrap();
        let sets: Vec<&str> = s.jobs.iter().map(|j| j.cpuset.as_str()).collect();
        assert_eq!(sets, vec!["6-7", "14-15", "22-23", "28-29"]);
    }
    let st = e.status();
    assert_eq!(st.effective, Effective::Game);
    assert!(st.jobs.iter().all(|j| j.throttled));
    assert_eq!(st.busy_count, 4);
    e.set_mode(Mode::Work);
    e.tick().await.unwrap();
    let s = docker.0.lock().unwrap();
    let sets: Vec<&str> = s.jobs.iter().map(|j| j.cpuset.as_str()).collect();
    assert_eq!(sets, vec!["0-7", "8-15", "16-23", "0-1,24-29"]);
}

#[tokio::test]
async fn pause_retires_waiting_runners_but_keeps_busy_ones() {
    let (e, docker, hub) = engine(config());
    e.tick().await.unwrap();
    hub.set_busy("box-1-", true);
    hub.set_busy("box-2-", true);
    e.set_mode(Mode::Paused { until: None });
    e.tick().await.unwrap();
    let slots: Vec<u32> = docker
        .0
        .lock()
        .unwrap()
        .jobs
        .iter()
        .map(|j| j.slot)
        .collect();
    assert_eq!(slots, vec![1, 2], "waiting runners 3 and 4 removed");
    assert_eq!(hub.0.lock().unwrap().deleted.len(), 2);
    // nothing new starts while paused
    docker.0.lock().unwrap().jobs.clear();
    e.tick().await.unwrap();
    assert!(docker.0.lock().unwrap().jobs.is_empty());
    // resume fills again
    e.set_mode(Mode::Work);
    e.tick().await.unwrap();
    assert_eq!(docker.0.lock().unwrap().jobs.len(), 4);
}

#[tokio::test]
async fn timed_pause_ends_by_itself() {
    let (e, docker, _hub) = engine(config());
    e.set_mode(Mode::Paused {
        until: Some(chrono::Utc::now() - chrono::Duration::seconds(1)),
    });
    e.tick().await.unwrap();
    assert_eq!(e.status().mode, Mode::Work);
    assert_eq!(docker.0.lock().unwrap().jobs.len(), 4);
}

#[tokio::test]
async fn smaller_profile_retires_extra_waiting_slots() {
    let (e, docker, hub) = engine(config());
    e.tick().await.unwrap();
    hub.set_busy("box-4-", true);
    e.set_profile(Some("light".into())).unwrap(); // 2 slots
    e.tick().await.unwrap();
    let slots: Vec<u32> = docker
        .0
        .lock()
        .unwrap()
        .jobs
        .iter()
        .map(|j| j.slot)
        .collect();
    assert_eq!(
        slots,
        vec![1, 2, 4],
        "slot 3 waiting: removed; slot 4 busy: kept"
    );
    assert!(e.set_profile(Some("nope".into())).is_err());
}

#[tokio::test]
async fn game_mode_can_keep_taking_jobs() {
    let mut cfg = config();
    cfg.game.pause_new_jobs = false;
    let (e, docker, _hub) = engine(cfg);
    e.set_mode(Mode::Game);
    e.tick().await.unwrap();
    assert_eq!(docker.0.lock().unwrap().jobs.len(), 4);
    // new jobs start throttled on the next pass
    e.tick().await.unwrap();
    assert!(e.status().jobs.iter().all(|j| j.throttled));
}

#[tokio::test]
async fn detection_signal_switches_to_game() {
    let (e, _docker, _hub) = engine(config());
    e.set_game_detected(true);
    let st = e.status();
    assert_eq!(st.effective, Effective::Game);
    assert_eq!(st.mode, Mode::Work);
}

#[tokio::test]
async fn failures_back_off_and_clean_up() {
    let (e, docker, hub) = engine(config());
    docker.0.lock().unwrap().fail_start = true;
    e.tick().await.unwrap();
    // the runner registered for the failed container is deleted again
    assert_eq!(hub.0.lock().unwrap().deleted, vec![1]);
    assert!(e.status().last_error.unwrap().contains("image not found"));
    // backoff: no retry on the next pass
    e.tick().await.unwrap();
    assert_eq!(hub.0.lock().unwrap().next, 1);

    let (e, docker, hub) = engine(config());
    hub.0.lock().unwrap().fail_jit = true;
    e.tick().await.unwrap();
    assert!(docker.0.lock().unwrap().started.is_empty());
    assert_eq!(e.status().github_ok, Some(false));
}

#[tokio::test]
async fn unconfigured_engine_starts_nothing() {
    let mut cfg = config();
    cfg.github.app_id = 0;
    let (e, docker, _hub) = engine(cfg);
    e.tick().await.unwrap();
    assert!(docker.0.lock().unwrap().started.is_empty());
    assert!(e.status().problems.iter().any(|p| p.contains("app_id")));
}

#[tokio::test]
async fn stopped_containers_removed_and_history_written() {
    let dir = tempfile::tempdir().unwrap();
    let docker = FakeDocker::default();
    let hub = FakeHub::default();
    let h = hub.clone();
    let factory: ForgeFactory<FakeHub> = Box::new(move |_| Ok(h.clone()));
    let e = Engine::new(
        config(),
        docker.clone(),
        factory,
        EngineOptions {
            history_path: Some(dir.path().join("h.jsonl")),
            ..EngineOptions::default()
        },
    );
    e.tick().await.unwrap();
    {
        let mut s = docker.0.lock().unwrap();
        s.jobs[0].running = false; // exited, not auto-removed
        s.jobs.remove(1); // finished and removed
    }
    e.tick().await.unwrap();
    let s = docker.0.lock().unwrap();
    assert!(s.removed.contains(&"c1".to_string()));
    assert_eq!(s.jobs.len(), 4, "both slots refilled");
    drop(s);
    let hist = e.history();
    assert_eq!(hist.len(), 1);
    assert_eq!(hist[0].slot, 2);
    assert_eq!(
        runnerdeck_engine::history::load(&dir.path().join("h.jsonl")).len(),
        1
    );
}

#[tokio::test]
async fn cancel_and_offline_cleanup() {
    let (e, docker, hub) = engine(config());
    hub.0.lock().unwrap().runners.push(Runner {
        id: 999,
        name: "box-9-dead".into(),
        status: "offline".into(),
        busy: false,
    });
    hub.0.lock().unwrap().runners.push(Runner {
        id: 998,
        name: "other-1-dead".into(),
        status: "offline".into(),
        busy: false,
    });
    hub.0.lock().unwrap().next = 1000;
    e.tick().await.unwrap();
    let deleted = hub.0.lock().unwrap().deleted.clone();
    assert!(deleted.contains(&999), "own offline runner removed");
    assert!(!deleted.contains(&998), "other computer's runner kept");
    e.cancel_job(2).await.unwrap();
    assert!(!docker.0.lock().unwrap().jobs.iter().any(|j| j.slot == 2));
    assert!(e.cancel_job(42).await.is_err());
}

#[tokio::test]
async fn save_config_validates_and_applies() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    let docker = FakeDocker::default();
    let hub = FakeHub::default();
    let h = hub.clone();
    let factory: ForgeFactory<FakeHub> = Box::new(move |_| Ok(h.clone()));
    let e = Engine::new(
        config(),
        docker,
        factory,
        EngineOptions {
            config_path: Some(path.clone()),
            ..EngineOptions::default()
        },
    );
    let mut bad = e.config();
    bad.schedule.push(runnerdeck_engine::config::ScheduleRule {
        start: "25:00".into(),
        end: "07:00".into(),
        profile: "full".into(),
        days: vec![],
    });
    assert!(e.save_config(bad).is_err());
    assert!(!path.exists());
    let mut good = e.config();
    good.profile = "light".into();
    e.save_config(good).unwrap();
    assert_eq!(Config::load(&path).unwrap().profile, "light");
    assert_eq!(e.status().profile, "light");
    e.set_auto_game(true).unwrap();
    assert!(Config::load(&path).unwrap().game.auto_detect);
}
