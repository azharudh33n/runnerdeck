//! Fakes shared by the integration tests.
#![allow(dead_code)]

use std::collections::HashSet;
use std::sync::{Arc, Mutex};

use anyhow::{Result, bail};
use runnerdeck_engine::docker::{JobContainer, JobSpec, JobStats, Runtime};
use runnerdeck_engine::github::{Forge, JitConfig, Runner};

#[derive(Default)]
pub struct DockerState {
    pub jobs: Vec<JobContainer>,
    pub started: Vec<JobSpec>,
    pub cpuset_calls: Vec<(String, String)>,
    pub removed: Vec<String>,
    pub networks: HashSet<String>,
    pub fail_start: bool,
    pub next_id: u32,
}

#[derive(Clone, Default)]
pub struct FakeDocker(pub Arc<Mutex<DockerState>>);

impl Runtime for FakeDocker {
    async fn ping(&self) -> Result<()> {
        Ok(())
    }
    async fn ncpu(&self) -> Result<u32> {
        Ok(30)
    }
    async fn ensure_network(&self, name: &str) -> Result<()> {
        self.0.lock().unwrap().networks.insert(name.into());
        Ok(())
    }
    async fn list_jobs(&self, host: &str) -> Result<Vec<JobContainer>> {
        assert_eq!(host, "box");
        Ok(self.0.lock().unwrap().jobs.clone())
    }
    async fn start_job(&self, spec: &JobSpec) -> Result<String> {
        let mut s = self.0.lock().unwrap();
        if s.fail_start {
            bail!("image not found");
        }
        s.next_id += 1;
        let id = format!("c{}", s.next_id);
        s.jobs.push(JobContainer {
            id: id.clone(),
            name: spec.name.clone(),
            slot: spec.slot,
            runner_name: spec.runner_name.clone(),
            runner_id: Some(spec.runner_id),
            base_cpuset: spec.cpuset.clone(),
            cpuset: spec.cpuset.clone(),
            created: 0,
            running: true,
        });
        s.started.push(spec.clone());
        Ok(id)
    }
    async fn set_cpuset(&self, id: &str, cpuset: &str) -> Result<()> {
        let mut s = self.0.lock().unwrap();
        s.cpuset_calls.push((id.into(), cpuset.into()));
        if let Some(j) = s.jobs.iter_mut().find(|j| j.id == id) {
            j.cpuset = cpuset.into();
        }
        Ok(())
    }
    async fn remove(&self, id: &str) -> Result<()> {
        let mut s = self.0.lock().unwrap();
        s.jobs.retain(|j| j.id != id);
        s.removed.push(id.into());
        Ok(())
    }
    async fn stats(&self, _id: &str) -> Result<JobStats> {
        Ok(JobStats::default())
    }
}

#[derive(Default)]
pub struct HubState {
    pub next: u64,
    pub runners: Vec<Runner>,
    pub deleted: Vec<u64>,
    pub fail_jit: bool,
}

#[derive(Clone, Default)]
pub struct FakeHub(pub Arc<Mutex<HubState>>);

impl FakeHub {
    pub fn set_busy(&self, name_prefix: &str, busy: bool) {
        for r in self.0.lock().unwrap().runners.iter_mut() {
            if r.name.starts_with(name_prefix) {
                r.busy = busy;
            }
        }
    }
}

impl Forge for FakeHub {
    async fn generate_jit(&self, name: &str, _labels: &[String]) -> Result<JitConfig> {
        let mut s = self.0.lock().unwrap();
        if s.fail_jit {
            bail!("GitHub returned 403");
        }
        s.next += 1;
        let id = s.next;
        s.runners.push(Runner {
            id,
            name: name.into(),
            status: "online".into(),
            busy: false,
        });
        Ok(JitConfig {
            runner_id: id,
            encoded: format!("jit-{id}"),
        })
    }
    async fn list_runners(&self) -> Result<Vec<Runner>> {
        Ok(self.0.lock().unwrap().runners.clone())
    }
    async fn delete_runner(&self, id: u64) -> Result<()> {
        let mut s = self.0.lock().unwrap();
        if let Some(r) = s.runners.iter().find(|r| r.id == id)
            && r.busy
        {
            bail!("422: runner is busy");
        }
        s.runners.retain(|r| r.id != id);
        s.deleted.push(id);
        Ok(())
    }
}
