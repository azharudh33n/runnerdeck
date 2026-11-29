//! Finished jobs, kept as JSON lines in `%LOCALAPPDATA%\dev.runnerdeck.app\history.jsonl`.

use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::config::data_dir;

pub const KEEP: usize = 200;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JobRecord {
    pub runner_name: String,
    pub slot: u32,
    /// Unix seconds.
    pub started: i64,
    pub ended: i64,
    /// Was the job container still waiting for a job when it ended?
    #[serde(default)]
    pub took_job: bool,
}

impl JobRecord {
    pub fn seconds(&self) -> i64 {
        (self.ended - self.started).max(0)
    }
}

pub fn default_path() -> PathBuf {
    data_dir().join("history.jsonl")
}

pub fn append(path: &Path, rec: &JobRecord) -> Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?;
    writeln!(f, "{}", serde_json::to_string(rec)?)?;
    Ok(())
}

/// The last `KEEP` records, newest first. Bad lines are skipped. Rewrites
/// the file when it has grown past twice `KEEP`.
pub fn load(path: &Path) -> Vec<JobRecord> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let all: Vec<JobRecord> = text
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect();
    let total = all.len();
    let mut last: Vec<JobRecord> = all.into_iter().skip(total.saturating_sub(KEEP)).collect();
    if total > KEEP * 2 {
        let body: String = last
            .iter()
            .filter_map(|r| serde_json::to_string(r).ok())
            .map(|l| l + "\n")
            .collect();
        let _ = std::fs::write(path, body);
    }
    last.reverse();
    last
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(i: i64) -> JobRecord {
        JobRecord {
            runner_name: format!("r{i}"),
            slot: 1,
            started: i,
            ended: i + 10,
            took_job: true,
        }
    }

    #[test]
    fn append_load_newest_first_and_trim() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("h.jsonl");
        assert!(load(&p).is_empty());
        for i in 0..(KEEP as i64 * 2 + 5) {
            append(&p, &rec(i)).unwrap();
        }
        std::fs::OpenOptions::new()
            .append(true)
            .open(&p)
            .unwrap()
            .write_all(b"not json\n")
            .unwrap();
        let got = load(&p);
        assert_eq!(got.len(), KEEP);
        assert_eq!(got[0].runner_name, format!("r{}", KEEP * 2 + 4));
        assert_eq!(got[0].seconds(), 10);
        // file was trimmed
        assert_eq!(std::fs::read_to_string(&p).unwrap().lines().count(), KEEP);
    }
}
