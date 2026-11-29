//! runnerdeck engine: runs ephemeral GitHub Actions runners in Docker on a
//! Windows desktop, and gives the desktop priority when you need it.

pub mod config;
pub mod cpuset;
pub mod detect;
pub mod docker;
pub mod engine;
pub mod github;
pub mod history;
pub mod ipc;
pub mod key;
pub mod mode;
pub mod schedule;
pub mod wslconfig;

pub use config::Config;
pub use engine::{Engine, Event, Level, RealEngine, Status, real_engine};
pub use mode::{Effective, Mode};
