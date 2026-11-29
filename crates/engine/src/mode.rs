//! Work, Game and Paused modes.
//!
//! The user picks a mode by hand. Auto game detection can turn Game mode on
//! while the hand-picked mode is Work. Paused always wins.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// What the user asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum Mode {
    /// Take jobs with the full profile.
    Work,
    /// Throttle running jobs and (by default) take no new jobs.
    Game,
    /// Take no new jobs. Running jobs keep their CPUs. `until` ends the pause.
    Paused { until: Option<DateTime<Utc>> },
}

/// The mode the engine acts on, after timers and auto detection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Effective {
    Work,
    Game,
    Paused,
}

/// Why the effective mode is what it is (shown in the UI).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    Manual,
    GameDetected,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModeState {
    pub manual: Mode,
    pub game_detected: bool,
}

impl Default for ModeState {
    fn default() -> Self {
        Self {
            manual: Mode::Work,
            game_detected: false,
        }
    }
}

impl ModeState {
    /// Ends an expired pause. Returns true when it changed the mode.
    pub fn expire(&mut self, now: DateTime<Utc>) -> bool {
        if let Mode::Paused { until: Some(t) } = self.manual
            && now >= t
        {
            self.manual = Mode::Work;
            return true;
        }
        false
    }

    pub fn effective(&self) -> (Effective, Reason) {
        match self.manual {
            Mode::Paused { .. } => (Effective::Paused, Reason::Manual),
            Mode::Game => (Effective::Game, Reason::Manual),
            Mode::Work if self.game_detected => (Effective::Game, Reason::GameDetected),
            Mode::Work => (Effective::Work, Reason::Manual),
        }
    }
}

/// Turns a noisy "is a game running" signal into a steady one: on after
/// `enter` seconds of true, off after `exit` seconds of false.
#[derive(Debug, Clone)]
pub struct Debounce {
    enter: chrono::Duration,
    exit: chrono::Duration,
    stable: bool,
    since: Option<DateTime<Utc>>,
}

impl Debounce {
    pub fn new(enter_secs: u64, exit_secs: u64) -> Self {
        Self {
            enter: chrono::Duration::seconds(enter_secs as i64),
            exit: chrono::Duration::seconds(exit_secs as i64),
            stable: false,
            since: None,
        }
    }

    pub fn set_times(&mut self, enter_secs: u64, exit_secs: u64) {
        self.enter = chrono::Duration::seconds(enter_secs as i64);
        self.exit = chrono::Duration::seconds(exit_secs as i64);
    }

    pub fn value(&self) -> bool {
        self.stable
    }

    /// Feeds one sample. Returns the steady value.
    pub fn feed(&mut self, raw: bool, now: DateTime<Utc>) -> bool {
        if raw == self.stable {
            self.since = None;
            return self.stable;
        }
        let since = *self.since.get_or_insert(now);
        let wait = if raw { self.enter } else { self.exit };
        if now - since >= wait {
            self.stable = raw;
            self.since = None;
        }
        self.stable
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Duration;

    fn t(secs: i64) -> DateTime<Utc> {
        DateTime::from_timestamp(1_800_000_000 + secs, 0).unwrap()
    }

    #[test]
    fn paused_wins_over_detection() {
        let s = ModeState {
            manual: Mode::Paused { until: None },
            game_detected: true,
        };
        assert_eq!(s.effective(), (Effective::Paused, Reason::Manual));
    }

    #[test]
    fn detection_turns_work_into_game() {
        let mut s = ModeState::default();
        assert_eq!(s.effective().0, Effective::Work);
        s.game_detected = true;
        assert_eq!(s.effective(), (Effective::Game, Reason::GameDetected));
        s.manual = Mode::Game;
        assert_eq!(s.effective(), (Effective::Game, Reason::Manual));
    }

    #[test]
    fn timed_pause_expires() {
        let mut s = ModeState {
            manual: Mode::Paused { until: Some(t(60)) },
            game_detected: false,
        };
        assert!(!s.expire(t(59)));
        assert!(s.expire(t(60)));
        assert_eq!(s.manual, Mode::Work);
        assert!(!s.expire(t(61)));
    }

    #[test]
    fn debounce_enter_and_exit() {
        let mut d = Debounce::new(10, 60);
        assert!(!d.feed(true, t(0)));
        assert!(!d.feed(true, t(9)));
        assert!(d.feed(true, t(10)));
        // short blip of false does not end it
        assert!(d.feed(false, t(20)));
        assert!(d.feed(true, t(30)));
        assert!(d.feed(false, t(40)));
        assert!(d.feed(false, t(99)));
        assert!(!d.feed(false, t(100)));
    }

    #[test]
    fn debounce_flapping_never_enters() {
        let mut d = Debounce::new(10, 60);
        for i in 0..20 {
            assert!(!d.feed(i % 2 == 0, t(0) + Duration::seconds(i * 6)));
        }
    }

    #[test]
    fn mode_json_shape() {
        let j = serde_json::to_string(&Mode::Paused { until: None }).unwrap();
        assert_eq!(j, r#"{"mode":"paused","until":null}"#);
        let m: Mode = serde_json::from_str(r#"{"mode":"game"}"#).unwrap();
        assert_eq!(m, Mode::Game);
    }
}
