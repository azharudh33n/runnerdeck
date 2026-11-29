//! Job containers through the Docker Engine API (named pipe on Windows).

use std::collections::HashMap;

use anyhow::{Context, Result};
use bollard::Docker;
use bollard::errors::Error as DockerError;
use bollard::models::{
    ContainerCreateBody, ContainerStatsResponse, ContainerUpdateBody, HostConfig,
    HostConfigLogConfig, NetworkCreateRequest,
};
use bollard::query_parameters::{
    CreateContainerOptions, InspectContainerOptions, InspectNetworkOptions, ListContainersOptions,
    RemoveContainerOptions, StatsOptions,
};
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};

pub const LABEL_JOB: &str = "runnerdeck.job";
pub const LABEL_HOST: &str = "runnerdeck.host";
pub const LABEL_SLOT: &str = "runnerdeck.slot";
pub const LABEL_RUNNER: &str = "runnerdeck.runner";
pub const LABEL_RUNNER_ID: &str = "runnerdeck.runner-id";
pub const LABEL_CPUSET: &str = "runnerdeck.cpuset";

/// One job container that runnerdeck started.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct JobContainer {
    pub id: String,
    pub name: String,
    pub slot: u32,
    pub runner_name: String,
    pub runner_id: Option<u64>,
    /// CPU set given at start (restored when Game mode ends).
    pub base_cpuset: String,
    /// CPU set now.
    pub cpuset: String,
    /// Unix seconds.
    pub created: i64,
    pub running: bool,
}

/// Everything needed to start one job container.
#[derive(Debug, Clone, PartialEq)]
pub struct JobSpec {
    pub name: String,
    pub host_label: String,
    pub slot: u32,
    pub runner_name: String,
    pub runner_id: u64,
    pub image: String,
    pub network: Option<String>,
    pub cpuset: String,
    pub memory_bytes: i64,
    pub privileged: bool,
    pub pids_limit: i64,
    pub shm_size_bytes: i64,
    pub env: Vec<String>,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq)]
pub struct JobStats {
    /// Percent of one CPU, like `docker stats` (800 = 8 CPUs busy).
    pub cpu_percent: f64,
    pub memory_bytes: u64,
    pub memory_limit: u64,
}

/// What the engine needs from Docker. A trait so tests can fake it.
pub trait Runtime: Send + Sync + 'static {
    fn ping(&self) -> impl Future<Output = Result<()>> + Send;
    /// CPUs of the Docker VM.
    fn ncpu(&self) -> impl Future<Output = Result<u32>> + Send;
    fn ensure_network(&self, name: &str) -> impl Future<Output = Result<()>> + Send;
    fn list_jobs(&self, host_label: &str)
    -> impl Future<Output = Result<Vec<JobContainer>>> + Send;
    fn start_job(&self, spec: &JobSpec) -> impl Future<Output = Result<String>> + Send;
    fn set_cpuset(&self, id: &str, cpuset: &str) -> impl Future<Output = Result<()>> + Send;
    fn remove(&self, id: &str) -> impl Future<Output = Result<()>> + Send;
    fn stats(&self, id: &str) -> impl Future<Output = Result<JobStats>> + Send;
}

pub struct DockerRuntime {
    docker: Docker,
}

impl DockerRuntime {
    /// Connects to `DOCKER_HOST`, or the default named pipe on Windows.
    pub fn connect() -> Result<Self> {
        let docker = Docker::connect_with_defaults().context("connect to Docker")?;
        Ok(Self { docker })
    }
}

fn is_not_found(e: &DockerError) -> bool {
    matches!(
        e,
        DockerError::DockerResponseServerError {
            status_code: 404,
            ..
        }
    )
}

/// CPU percent from one stats sample, as `docker stats` computes it.
pub fn cpu_percent(s: &ContainerStatsResponse) -> f64 {
    let (Some(cpu), Some(pre)) = (&s.cpu_stats, &s.precpu_stats) else {
        return 0.0;
    };
    let total = cpu
        .cpu_usage
        .as_ref()
        .and_then(|u| u.total_usage)
        .unwrap_or(0);
    let pre_total = pre
        .cpu_usage
        .as_ref()
        .and_then(|u| u.total_usage)
        .unwrap_or(0);
    let sys = cpu.system_cpu_usage.unwrap_or(0);
    let pre_sys = pre.system_cpu_usage.unwrap_or(0);
    let online = cpu.online_cpus.unwrap_or(1).max(1) as f64;
    let cpu_delta = total.saturating_sub(pre_total) as f64;
    let sys_delta = sys.saturating_sub(pre_sys) as f64;
    if sys_delta <= 0.0 || cpu_delta <= 0.0 {
        return 0.0;
    }
    cpu_delta / sys_delta * online * 100.0
}

/// Memory use without page cache, as `docker stats` shows it.
pub fn memory_used(s: &ContainerStatsResponse) -> (u64, u64) {
    let Some(m) = &s.memory_stats else {
        return (0, 0);
    };
    let usage = m.usage.unwrap_or(0);
    let cache = m
        .stats
        .as_ref()
        .and_then(|st| {
            st.get("inactive_file")
                .or_else(|| st.get("total_inactive_file"))
        })
        .copied()
        .unwrap_or(0);
    (usage.saturating_sub(cache), m.limit.unwrap_or(0))
}

impl Runtime for DockerRuntime {
    async fn ping(&self) -> Result<()> {
        self.docker
            .ping()
            .await
            .context("Docker is not reachable")?;
        Ok(())
    }

    async fn ncpu(&self) -> Result<u32> {
        let info = self.docker.info().await?;
        Ok(info.ncpu.unwrap_or(1).max(1) as u32)
    }

    async fn ensure_network(&self, name: &str) -> Result<()> {
        match self
            .docker
            .inspect_network(name, None::<InspectNetworkOptions>)
            .await
        {
            Ok(_) => Ok(()),
            Err(e) if is_not_found(&e) => {
                self.docker
                    .create_network(NetworkCreateRequest {
                        name: name.to_string(),
                        driver: Some("bridge".into()),
                        ..Default::default()
                    })
                    .await
                    .with_context(|| format!("create Docker network {name}"))?;
                Ok(())
            }
            Err(e) => Err(e.into()),
        }
    }

    async fn list_jobs(&self, host_label: &str) -> Result<Vec<JobContainer>> {
        let mut filters = HashMap::new();
        filters.insert(
            "label".to_string(),
            vec![
                format!("{LABEL_JOB}=1"),
                format!("{LABEL_HOST}={host_label}"),
            ],
        );
        let list = self
            .docker
            .list_containers(Some(ListContainersOptions {
                all: true,
                filters: Some(filters),
                ..Default::default()
            }))
            .await?;
        let mut out = Vec::new();
        for c in list {
            let Some(id) = c.id.clone() else { continue };
            let labels = c.labels.clone().unwrap_or_default();
            let slot = labels
                .get(LABEL_SLOT)
                .and_then(|s| s.parse().ok())
                .unwrap_or(0);
            let base = labels.get(LABEL_CPUSET).cloned().unwrap_or_default();
            // The current CPU set is only in the full inspect.
            let cpuset = match self
                .docker
                .inspect_container(&id, None::<InspectContainerOptions>)
                .await
            {
                Ok(i) => i
                    .host_config
                    .and_then(|h| h.cpuset_cpus)
                    .unwrap_or_else(|| base.clone()),
                Err(e) if is_not_found(&e) => continue,
                Err(e) => return Err(e.into()),
            };
            let running = matches!(
                c.state,
                Some(bollard::models::ContainerSummaryStateEnum::RUNNING)
                    | Some(bollard::models::ContainerSummaryStateEnum::RESTARTING)
            );
            out.push(JobContainer {
                id,
                name: c
                    .names
                    .and_then(|n| n.first().cloned())
                    .unwrap_or_default()
                    .trim_start_matches('/')
                    .to_string(),
                slot,
                runner_name: labels.get(LABEL_RUNNER).cloned().unwrap_or_default(),
                runner_id: labels.get(LABEL_RUNNER_ID).and_then(|s| s.parse().ok()),
                base_cpuset: base,
                cpuset,
                created: c.created.unwrap_or(0),
                running,
            });
        }
        out.sort_by_key(|j| j.slot);
        Ok(out)
    }

    async fn start_job(&self, spec: &JobSpec) -> Result<String> {
        let mut labels = HashMap::new();
        labels.insert(LABEL_JOB.to_string(), "1".to_string());
        labels.insert(LABEL_HOST.to_string(), spec.host_label.clone());
        labels.insert(LABEL_SLOT.to_string(), spec.slot.to_string());
        labels.insert(LABEL_RUNNER.to_string(), spec.runner_name.clone());
        labels.insert(LABEL_RUNNER_ID.to_string(), spec.runner_id.to_string());
        labels.insert(LABEL_CPUSET.to_string(), spec.cpuset.clone());
        let mut log = HashMap::new();
        log.insert("max-size".to_string(), "10m".to_string());
        log.insert("max-file".to_string(), "2".to_string());
        let body = ContainerCreateBody {
            image: Some(spec.image.clone()),
            env: Some(spec.env.clone()),
            labels: Some(labels),
            // Anonymous volume for the job's own Docker engine; removed with
            // the container.
            volumes: Some(vec!["/var/lib/docker".to_string()]),
            host_config: Some(HostConfig {
                cpuset_cpus: Some(spec.cpuset.clone()),
                memory: Some(spec.memory_bytes),
                memory_swap: Some(spec.memory_bytes),
                privileged: Some(spec.privileged),
                network_mode: spec.network.clone(),
                pids_limit: Some(spec.pids_limit),
                shm_size: Some(spec.shm_size_bytes),
                auto_remove: Some(true),
                log_config: Some(HostConfigLogConfig {
                    typ: Some("json-file".into()),
                    config: Some(log),
                }),
                ..Default::default()
            }),
            ..Default::default()
        };
        let created = self
            .docker
            .create_container(
                Some(CreateContainerOptions {
                    name: Some(spec.name.clone()),
                    ..Default::default()
                }),
                body,
            )
            .await
            .with_context(|| format!("create container {} from {}", spec.name, spec.image))?;
        if let Err(e) = self.docker.start_container(&created.id, None).await {
            let _ = self.remove(&created.id).await;
            return Err(anyhow::Error::new(e).context(format!("start container {}", spec.name)));
        }
        Ok(created.id)
    }

    async fn set_cpuset(&self, id: &str, cpuset: &str) -> Result<()> {
        self.docker
            .update_container(
                id,
                ContainerUpdateBody {
                    cpuset_cpus: Some(cpuset.to_string()),
                    ..Default::default()
                },
            )
            .await
            .with_context(|| format!("set CPUs of {id} to {cpuset}"))?;
        Ok(())
    }

    async fn remove(&self, id: &str) -> Result<()> {
        match self
            .docker
            .remove_container(
                id,
                Some(RemoveContainerOptions {
                    force: true,
                    v: true,
                    ..Default::default()
                }),
            )
            .await
        {
            Ok(()) => Ok(()),
            Err(e) if is_not_found(&e) => Ok(()),
            // 409: removal already in progress (auto_remove).
            Err(DockerError::DockerResponseServerError {
                status_code: 409, ..
            }) => Ok(()),
            Err(e) => Err(e.into()),
        }
    }

    async fn stats(&self, id: &str) -> Result<JobStats> {
        let mut stream = self.docker.stats(
            id,
            Some(StatsOptions {
                stream: false,
                one_shot: false,
            }),
        );
        let Some(sample) = stream.next().await else {
            return Ok(JobStats::default());
        };
        let s = sample?;
        let (memory_bytes, memory_limit) = memory_used(&s);
        Ok(JobStats {
            cpu_percent: cpu_percent(&s),
            memory_bytes,
            memory_limit,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bollard::models::{ContainerCpuStats, ContainerCpuUsage, ContainerMemoryStats};

    #[test]
    fn cpu_percent_matches_docker_formula() {
        let s = ContainerStatsResponse {
            cpu_stats: Some(ContainerCpuStats {
                cpu_usage: Some(ContainerCpuUsage {
                    total_usage: Some(3_000),
                    ..Default::default()
                }),
                system_cpu_usage: Some(20_000),
                online_cpus: Some(8),
                ..Default::default()
            }),
            precpu_stats: Some(ContainerCpuStats {
                cpu_usage: Some(ContainerCpuUsage {
                    total_usage: Some(1_000),
                    ..Default::default()
                }),
                system_cpu_usage: Some(10_000),
                ..Default::default()
            }),
            ..Default::default()
        };
        // 2000/10000 * 8 CPUs = 160%
        assert!((cpu_percent(&s) - 160.0).abs() < 1e-9);
        assert_eq!(cpu_percent(&ContainerStatsResponse::default()), 0.0);
    }

    #[test]
    fn memory_excludes_inactive_cache() {
        let mut st = HashMap::new();
        st.insert("inactive_file".to_string(), 100);
        let s = ContainerStatsResponse {
            memory_stats: Some(ContainerMemoryStats {
                usage: Some(1_000),
                limit: Some(4_000),
                stats: Some(st),
                ..Default::default()
            }),
            ..Default::default()
        };
        assert_eq!(memory_used(&s), (900, 4_000));
    }
}
