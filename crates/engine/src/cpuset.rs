//! CPU sets for job containers.
//!
//! Jobs get `--cpuset-cpus` instead of `--cpus`. With a CPU quota the job
//! still sees every CPU of the Docker VM, so tools like `pytest -n auto` or
//! `make -j$(nproc)` start one worker per VM CPU and fight over the quota.
//! A CPU set makes `nproc` report the real number.

/// The CPUs for `slot` (1-based): `count` CPUs starting at
/// `(slot - 1) * count`, wrapping around `total`.
pub fn slot_cpus(slot: u32, count: u32, total: u32) -> Vec<u32> {
    let total = total.max(1);
    let count = count.clamp(1, total);
    let start = (slot.saturating_sub(1) * count) % total;
    (0..count).map(|i| (start + i) % total).collect()
}

/// The last `keep` CPUs (highest numbers) of a slot set, used while Game
/// mode is on. A slot that wraps around holds low numbers it shares with
/// slot 1, so taking the highest ones keeps throttled slots apart.
pub fn throttled(cpus: &[u32], keep: u32) -> Vec<u32> {
    let mut sorted = cpus.to_vec();
    sorted.sort_unstable();
    let keep = (keep.max(1) as usize).min(sorted.len());
    sorted[sorted.len() - keep..].to_vec()
}

/// Formats CPUs as Docker expects, for example `0-3,8,10-11`.
pub fn format(cpus: &[u32]) -> String {
    let mut sorted = cpus.to_vec();
    sorted.sort_unstable();
    sorted.dedup();
    let mut parts = Vec::new();
    let mut i = 0;
    while i < sorted.len() {
        let start = sorted[i];
        let mut end = start;
        while i + 1 < sorted.len() && sorted[i + 1] == end + 1 {
            i += 1;
            end = sorted[i];
        }
        parts.push(if start == end {
            start.to_string()
        } else {
            format!("{start}-{end}")
        });
        i += 1;
    }
    parts.join(",")
}

/// Parses `0-3,8` back into CPUs. Bad parts are skipped.
pub fn parse(text: &str) -> Vec<u32> {
    let mut out = Vec::new();
    for part in text.split(',').map(str::trim).filter(|p| !p.is_empty()) {
        match part.split_once('-') {
            Some((a, b)) => {
                if let (Ok(a), Ok(b)) = (a.parse::<u32>(), b.parse::<u32>()) {
                    out.extend(a..=b);
                }
            }
            None => {
                if let Ok(n) = part.parse() {
                    out.push(n);
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slots_do_not_overlap_when_they_fit() {
        assert_eq!(slot_cpus(1, 8, 30), (0..8).collect::<Vec<_>>());
        assert_eq!(slot_cpus(2, 8, 30), (8..16).collect::<Vec<_>>());
        assert_eq!(slot_cpus(3, 8, 30), (16..24).collect::<Vec<_>>());
    }

    #[test]
    fn slots_wrap_when_oversubscribed() {
        assert_eq!(slot_cpus(4, 8, 30), vec![24, 25, 26, 27, 28, 29, 0, 1]);
    }

    #[test]
    fn count_capped_at_total() {
        assert_eq!(slot_cpus(1, 64, 4), vec![0, 1, 2, 3]);
        assert_eq!(slot_cpus(1, 0, 4), vec![0]);
    }

    #[test]
    fn throttle_keeps_highest_cpus() {
        assert_eq!(throttled(&[8, 9, 10, 11], 2), vec![10, 11]);
        assert_eq!(throttled(&[24, 25, 26, 27, 28, 29, 0, 1], 2), vec![28, 29]);
        assert_eq!(throttled(&[8, 9], 5), vec![8, 9]);
        assert_eq!(throttled(&[8, 9], 0), vec![9]);
    }

    #[test]
    fn format_and_parse() {
        assert_eq!(format(&[0, 1, 2, 3]), "0-3");
        assert_eq!(format(&[24, 25, 26, 27, 28, 29, 0, 1]), "0-1,24-29");
        assert_eq!(format(&[5]), "5");
        assert_eq!(format(&[1, 3, 4]), "1,3-4");
        assert_eq!(parse("0-1,24-29"), vec![0, 1, 24, 25, 26, 27, 28, 29]);
        assert_eq!(parse(" 3 , x, 5-4 "), vec![3]);
    }
}
