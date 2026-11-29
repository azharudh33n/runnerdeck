//! Read, suggest and edit `%USERPROFILE%\.wslconfig`, keeping comments and
//! unknown keys. Changes take effect after `wsl --shutdown`.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

pub fn default_path() -> PathBuf {
    dirs::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".wslconfig")
}

/// The settings runnerdeck shows and changes.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WslSettings {
    /// `[wsl2] processors`
    pub processors: Option<u32>,
    /// `[wsl2] memory` in GB
    pub memory_gb: Option<u32>,
    /// `[wsl2] swap` in GB
    pub swap_gb: Option<u32>,
    /// `[experimental] autoMemoryReclaim` (`gradual`, `dropCache`, `disabled`)
    pub auto_memory_reclaim: Option<String>,
}

/// Simple INI document that keeps every line it does not change.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Ini {
    lines: Vec<String>,
}

impl Ini {
    pub fn parse(text: &str) -> Self {
        Self {
            lines: text.lines().map(str::to_string).collect(),
        }
    }

    pub fn to_text(&self) -> String {
        let mut s = self.lines.join("\r\n");
        s.push_str("\r\n");
        s
    }

    fn section_of(line: &str) -> Option<String> {
        let t = line.trim();
        t.strip_prefix('[')
            .and_then(|r| r.strip_suffix(']'))
            .map(|s| s.trim().to_ascii_lowercase())
    }

    fn key_of(line: &str) -> Option<(String, String)> {
        let t = line.trim();
        if t.starts_with('#') || t.starts_with(';') {
            return None;
        }
        let (k, v) = t.split_once('=')?;
        let v = v.split(['#', ';']).next().unwrap_or("").trim();
        Some((k.trim().to_ascii_lowercase(), v.to_string()))
    }

    pub fn get(&self, section: &str, key: &str) -> Option<String> {
        let (section, key) = (section.to_ascii_lowercase(), key.to_ascii_lowercase());
        let mut cur = String::new();
        for l in &self.lines {
            if let Some(s) = Self::section_of(l) {
                cur = s;
            } else if cur == section
                && let Some((k, v)) = Self::key_of(l)
                && k == key
            {
                return Some(v);
            }
        }
        None
    }

    /// Sets or removes (`None`) a key, adding the section when needed.
    pub fn set(&mut self, section: &str, key: &str, value: Option<&str>) {
        let (lsection, lkey) = (section.to_ascii_lowercase(), key.to_ascii_lowercase());
        let mut cur = String::new();
        let mut section_end: Option<usize> = None;
        let mut found: Option<usize> = None;
        for (i, l) in self.lines.iter().enumerate() {
            if let Some(s) = Self::section_of(l) {
                cur = s;
                continue;
            }
            if cur == lsection {
                if !l.trim().is_empty() {
                    section_end = Some(i);
                }
                if let Some((k, _)) = Self::key_of(l)
                    && k == lkey
                {
                    found = Some(i);
                }
            }
        }
        if section_end.is_none() {
            section_end = self
                .lines
                .iter()
                .position(|l| Self::section_of(l).as_deref() == Some(lsection.as_str()));
        }
        match (found, value) {
            (Some(i), Some(v)) => self.lines[i] = format!("{key}={v}"),
            (Some(i), None) => {
                self.lines.remove(i);
            }
            (None, None) => {}
            (None, Some(v)) => match section_end {
                Some(i) => self.lines.insert(i + 1, format!("{key}={v}")),
                None => {
                    if self.lines.last().is_some_and(|l| !l.trim().is_empty()) {
                        self.lines.push(String::new());
                    }
                    self.lines.push(format!("[{section}]"));
                    self.lines.push(format!("{key}={v}"));
                }
            },
        }
    }
}

fn parse_gb(v: &str) -> Option<u32> {
    let v = v.trim().to_ascii_lowercase();
    if let Some(n) = v.strip_suffix("gb") {
        n.trim().parse().ok()
    } else if let Some(n) = v.strip_suffix("mb") {
        n.trim().parse::<u32>().ok().map(|m| m / 1024)
    } else {
        v.parse::<u64>()
            .ok()
            .map(|b| (b / 1024 / 1024 / 1024) as u32)
    }
}

pub fn read_settings(ini: &Ini) -> WslSettings {
    WslSettings {
        processors: ini.get("wsl2", "processors").and_then(|v| v.parse().ok()),
        memory_gb: ini.get("wsl2", "memory").and_then(|v| parse_gb(&v)),
        swap_gb: ini.get("wsl2", "swap").and_then(|v| parse_gb(&v)),
        auto_memory_reclaim: ini.get("experimental", "autoMemoryReclaim"),
    }
}

pub fn apply_settings(ini: &mut Ini, s: &WslSettings) {
    ini.set(
        "wsl2",
        "processors",
        s.processors.map(|n| n.to_string()).as_deref(),
    );
    ini.set(
        "wsl2",
        "memory",
        s.memory_gb.map(|n| format!("{n}GB")).as_deref(),
    );
    ini.set(
        "wsl2",
        "swap",
        s.swap_gb.map(|n| format!("{n}GB")).as_deref(),
    );
    ini.set(
        "experimental",
        "autoMemoryReclaim",
        s.auto_memory_reclaim.as_deref(),
    );
}

/// Leaves room for Windows: 8 threads (or a quarter) and 25% of RAM.
pub fn suggest(host_threads: u32, host_ram_gb: u32) -> WslSettings {
    let reserve = (host_threads / 4).clamp(2, 8);
    WslSettings {
        processors: Some(host_threads.saturating_sub(reserve).max(2)),
        memory_gb: Some((host_ram_gb * 3 / 4).max(4)),
        swap_gb: Some(8),
        auto_memory_reclaim: Some("dropCache".into()),
    }
}

pub fn load(path: &Path) -> Result<Ini> {
    match std::fs::read_to_string(path) {
        Ok(t) => Ok(Ini::parse(&t)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Ini::default()),
        Err(e) => Err(e).with_context(|| format!("read {}", path.display())),
    }
}

/// Writes the file. Copies the old one to `.wslconfig.bak-<time>` first.
/// Returns the backup path, if there was a file to back up.
pub fn save(path: &Path, ini: &Ini) -> Result<Option<PathBuf>> {
    let backup = if path.exists() {
        let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
        let b = path.with_file_name(format!(
            "{}.bak-{stamp}",
            path.file_name()
                .and_then(|n| n.to_str())
                .unwrap_or(".wslconfig")
        ));
        std::fs::copy(path, &b).with_context(|| format!("back up {}", path.display()))?;
        Some(b)
    } else {
        None
    };
    std::fs::write(path, ini.to_text()).with_context(|| format!("write {}", path.display()))?;
    Ok(backup)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "# my settings\n[wsl2]\nlocalhostForwarding=true\nmemory=112GB # big\nprocessors=30\nswap=8GB\n\n[other]\nx=1\n";

    #[test]
    fn reads_values() {
        let s = read_settings(&Ini::parse(SAMPLE));
        assert_eq!(s.processors, Some(30));
        assert_eq!(s.memory_gb, Some(112));
        assert_eq!(s.swap_gb, Some(8));
        assert_eq!(s.auto_memory_reclaim, None);
    }

    #[test]
    fn edits_keep_other_lines() {
        let mut ini = Ini::parse(SAMPLE);
        apply_settings(
            &mut ini,
            &WslSettings {
                processors: Some(24),
                memory_gb: Some(80),
                swap_gb: None,
                auto_memory_reclaim: Some("dropCache".into()),
            },
        );
        let text = ini.to_text();
        assert!(text.contains("# my settings"));
        assert!(text.contains("localhostForwarding=true"));
        assert!(text.contains("processors=24"));
        assert!(text.contains("memory=80GB"));
        assert!(!text.contains("swap="));
        assert!(text.contains("[other]\r\nx=1"));
        assert!(text.contains("[experimental]\r\nautoMemoryReclaim=dropCache"));
        let back = read_settings(&Ini::parse(&text));
        assert_eq!(back.processors, Some(24));
        assert_eq!(back.auto_memory_reclaim.as_deref(), Some("dropCache"));
    }

    #[test]
    fn new_key_goes_inside_its_section() {
        let mut ini = Ini::parse("[wsl2]\nprocessors=4\n\n[other]\nx=1\n");
        ini.set("wsl2", "memory", Some("8GB"));
        assert_eq!(
            ini.to_text(),
            "[wsl2]\r\nprocessors=4\r\nmemory=8GB\r\n\r\n[other]\r\nx=1\r\n"
        );
        let mut empty = Ini::default();
        empty.set("wsl2", "processors", Some("2"));
        assert_eq!(empty.to_text(), "[wsl2]\r\nprocessors=2\r\n");
    }

    #[test]
    fn suggestion_leaves_room() {
        let s = suggest(32, 128);
        assert_eq!(s.processors, Some(24));
        assert_eq!(s.memory_gb, Some(96));
        let small = suggest(4, 8);
        assert_eq!(small.processors, Some(2));
        assert_eq!(small.memory_gb, Some(6));
    }

    #[test]
    fn save_makes_backup() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join(".wslconfig");
        assert!(
            save(&p, &Ini::parse("[wsl2]\nprocessors=2\n"))
                .unwrap()
                .is_none()
        );
        let b = save(&p, &Ini::parse("[wsl2]\nprocessors=4\n"))
            .unwrap()
            .unwrap();
        assert!(std::fs::read_to_string(b).unwrap().contains("processors=2"));
        assert!(
            std::fs::read_to_string(&p)
                .unwrap()
                .contains("processors=4")
        );
        assert_eq!(load(&dir.path().join("none")).unwrap(), Ini::default());
    }
}
