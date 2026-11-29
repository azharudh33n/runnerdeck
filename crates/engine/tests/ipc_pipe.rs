//! Named-pipe control channel, end to end, with fake Docker and GitHub.
#![cfg(windows)]

mod common;

use common::*;
use runnerdeck_engine::config::Config;
use runnerdeck_engine::engine::Checkable;
use runnerdeck_engine::engine::{Engine, EngineOptions, ForgeFactory, Status};
use runnerdeck_engine::ipc::{self, Request};
use runnerdeck_engine::{Effective, Mode};

impl Checkable for FakeHub {
    async fn check(&self) -> anyhow::Result<String> {
        Ok("fake ok".into())
    }
}

fn config() -> Config {
    let mut c = Config::default();
    c.github.app_id = 1;
    c.github.organization = Some("acme".into());
    c.github.host_label = "box".into();
    c.game.auto_detect = false;
    c
}

async fn status(pipe: &str, req: Request) -> Status {
    let v = ipc::request(pipe, &req)
        .await
        .unwrap()
        .into_result()
        .unwrap();
    serde_json::from_value(v).unwrap()
}

#[tokio::test]
async fn control_over_named_pipe() {
    let pipe = format!(r"\\.\pipe\runnerdeck-test-{}", std::process::id());
    let hub = FakeHub::default();
    let h = hub.clone();
    let factory: ForgeFactory<FakeHub> = Box::new(move |_| Ok(h.clone()));
    let engine = Engine::new(
        config(),
        FakeDocker::default(),
        factory,
        EngineOptions::default(),
    );
    let first = ipc::bind(&pipe).unwrap();
    assert!(ipc::bind(&pipe).is_err(), "second copy must be refused");
    let (tx, rx) = tokio::sync::watch::channel(false);
    let server = tokio::spawn(ipc::serve(engine.clone(), pipe.clone(), first, rx));

    let st = status(&pipe, Request::Status).await;
    assert_eq!(st.mode, Mode::Work);

    let st = status(&pipe, Request::SetMode { mode: Mode::Game }).await;
    assert_eq!(st.effective, Effective::Game);

    let st = status(
        &pipe,
        Request::Pause {
            for_secs: Some(600),
        },
    )
    .await;
    assert!(matches!(st.mode, Mode::Paused { until: Some(_) }));

    let st = status(
        &pipe,
        Request::SetProfile {
            name: Some("light".into()),
        },
    )
    .await;
    assert_eq!(st.profile, "light");

    let bad = ipc::request(
        &pipe,
        &Request::SetProfile {
            name: Some("nope".into()),
        },
    )
    .await
    .unwrap();
    assert!(!bad.ok);
    assert!(bad.error.unwrap().contains("nope"));

    let msg = ipc::request(&pipe, &Request::TestGithub)
        .await
        .unwrap()
        .into_result()
        .unwrap();
    assert_eq!(msg, "fake ok");

    let hist = ipc::request(&pipe, &Request::History)
        .await
        .unwrap()
        .into_result()
        .unwrap();
    assert_eq!(hist, serde_json::json!([]));

    // many clients at once
    let mut handles = Vec::new();
    for _ in 0..16 {
        let p = pipe.clone();
        handles.push(tokio::spawn(
            async move { status(&p, Request::Status).await },
        ));
    }
    for h in handles {
        assert_eq!(h.await.unwrap().profile, "light");
    }

    tx.send(true).unwrap();
    server.await.unwrap().unwrap();
}

#[tokio::test]
async fn missing_app_gives_clear_error() {
    let err = ipc::request(r"\\.\pipe\runnerdeck-no-such-pipe-xyz", &Request::Status)
        .await
        .unwrap_err()
        .to_string();
    assert!(err.contains("not running"), "{err}");
}
