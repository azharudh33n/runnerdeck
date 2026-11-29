//! Runs the supervisor against the real Docker engine with a fake GitHub.
//! Needs Docker. Run with: cargo test -p runnerdeck-engine --test live_docker -- --ignored
//!
//! It builds a tiny `runnerdeck-test-job:local` image (Alpine running
//! `sleep`), uses the host label `rdtest` and the network `runnerdeck_test`,
//! and removes everything it started.

mod common;

use std::process::Command;
use std::time::Duration;

use common::*;
use runnerdeck_engine::Mode;
use runnerdeck_engine::config::{Config, Profile};
use runnerdeck_engine::docker::{DockerRuntime, Runtime};
use runnerdeck_engine::engine::{Engine, EngineOptions, ForgeFactory};

const IMAGE: &str = "runnerdeck-test-job:local";
const HOST: &str = "rdtest";
const NET: &str = "runnerdeck_test";

fn docker(args: &[&str]) -> String {
    let out = Command::new("docker")
        .args(args)
        .output()
        .expect("docker CLI");
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn build_image() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("Dockerfile"),
        "FROM alpine:3.20\nCMD [\"sleep\", \"3600\"]\n",
    )
    .unwrap();
    let st = Command::new("docker")
        .args(["build", "-q", "-t", IMAGE])
        .arg(dir.path())
        .status()
        .unwrap();
    assert!(st.success(), "docker build failed");
}

fn cleanup() {
    let ids = docker(&[
        "ps",
        "-aq",
        "--filter",
        &format!("label=runnerdeck.host={HOST}"),
    ]);
    for id in ids.lines().filter(|l| !l.is_empty()) {
        docker(&["rm", "-f", id]);
    }
    docker(&["network", "rm", NET]);
}

fn cpuset_of(name: &str) -> String {
    docker(&["inspect", "-f", "{{.HostConfig.CpusetCpus}}", name])
}

fn config() -> Config {
    let mut c = Config::default();
    c.github.app_id = 1;
    c.github.organization = Some("acme".into());
    c.github.host_label = HOST.into();
    c.runner.image = IMAGE.into();
    c.runner.network = Some(NET.into());
    c.runner.privileged = false;
    c.runner.shm_size_mb = 64;
    c.profiles.insert(
        "test".into(),
        Profile {
            slots: 2,
            cpus_per_job: 2,
            memory_gb: 1,
        },
    );
    c.profile = "test".into();
    c.game.cpus_per_job = 1;
    c.game.auto_detect = false;
    c
}

#[tokio::test]
#[ignore = "needs Docker"]
async fn real_docker_slots_throttle_pause() {
    cleanup();
    build_image();
    let hub = FakeHub::default();
    let h = hub.clone();
    let factory: ForgeFactory<FakeHub> = Box::new(move |_| Ok(h.clone()));
    let runtime = DockerRuntime::connect().unwrap();
    runtime.ping().await.unwrap();
    let engine = Engine::new(config(), runtime, factory, EngineOptions::default());

    // 1. two slots start, each on its own CPUs, with the JIT config
    engine.tick().await.unwrap();
    let n1 = format!("runnerdeck-{HOST}-1");
    let n2 = format!("runnerdeck-{HOST}-2");
    assert_eq!(cpuset_of(&n1), "0-1");
    assert_eq!(cpuset_of(&n2), "2-3");
    let env = docker(&[
        "inspect",
        "-f",
        "{{range .Config.Env}}{{println .}}{{end}}",
        &n1,
    ]);
    assert!(env.contains("JIT_CONFIG=jit-1"), "{env}");
    assert_eq!(
        docker(&["inspect", "-f", "{{.HostConfig.Memory}}", &n1]),
        "1073741824"
    );
    let st = engine.status();
    assert_eq!(st.jobs.len(), 2);
    assert_eq!(
        st.ncpu as usize,
        docker(&["info", "-f", "{{.NCPU}}"])
            .parse::<usize>()
            .unwrap()
    );

    // 2. Game mode throttles running jobs live
    hub.set_busy(HOST, true);
    engine.set_mode(Mode::Game);
    engine.tick().await.unwrap();
    assert_eq!(cpuset_of(&n1), "1");
    assert_eq!(cpuset_of(&n2), "3");
    // nproc inside the job follows the CPU set
    assert_eq!(docker(&["exec", &n1, "nproc"]), "1");

    // 3. Work restores them
    engine.set_mode(Mode::Work);
    engine.tick().await.unwrap();
    assert_eq!(cpuset_of(&n1), "0-1");
    assert_eq!(docker(&["exec", &n1, "nproc"]), "2");

    // 4. stats come back from the real engine
    let id = docker(&["inspect", "-f", "{{.Id}}", &n1]);
    let rt = DockerRuntime::connect().unwrap();
    let s = rt.stats(&id).await.unwrap();
    assert!(s.memory_limit > 0 && s.memory_limit <= 1 << 30, "{s:?}");

    // 5. Pause removes waiting runners (GitHub says not busy) and starts nothing
    hub.set_busy(HOST, false);
    engine.set_mode(Mode::Paused { until: None });
    engine.tick().await.unwrap();
    tokio::time::sleep(Duration::from_secs(2)).await;
    let left = docker(&[
        "ps",
        "-aq",
        "--filter",
        &format!("label=runnerdeck.host={HOST}"),
    ]);
    assert!(left.is_empty(), "containers left: {left}");
    assert_eq!(hub.0.lock().unwrap().deleted.len(), 2);

    cleanup();
}
