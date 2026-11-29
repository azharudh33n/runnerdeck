//! `runnerdeck` command line. Controls the running tray app (or a headless
//! `runnerdeck run`) over a named pipe, and manages setup files.

use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use runnerdeck_engine::config::{self, Config};
use runnerdeck_engine::engine::Status;
use runnerdeck_engine::history::JobRecord;
use runnerdeck_engine::ipc::{self, Request};
use runnerdeck_engine::{Mode, key, wslconfig};

#[derive(Parser)]
#[command(
    name = "runnerdeck",
    version,
    about = "Run GitHub Actions runners in Docker and give your PC priority when you need it"
)]
struct Cli {
    /// Named pipe of the running app.
    #[arg(long, global = true, hide = true)]
    pipe: Option<String>,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Run the engine without the tray (headless).
    Run {
        #[arg(long)]
        config: Option<PathBuf>,
    },
    /// Show mode, profile and jobs.
    Status {
        #[arg(long)]
        json: bool,
    },
    /// Take jobs with the full profile.
    Work,
    /// Throttle running jobs and take no new jobs.
    Game,
    /// Take no new jobs. Running jobs finish normally.
    Pause {
        /// For how long, for example 30m or 2h. Default: until `resume`.
        #[arg(long = "for", value_parser = humantime::parse_duration)]
        duration: Option<Duration>,
    },
    /// Same as `work`.
    Resume,
    /// Pick a profile, or `auto` to follow the schedule.
    Profile { name: String },
    /// Turn automatic game detection on or off.
    AutoGame {
        #[arg(value_parser = ["on", "off"])]
        state: String,
    },
    /// Recently finished jobs.
    History,
    /// Stop the job in a slot. A running job fails on GitHub.
    Cancel { slot: u32 },
    /// Check the GitHub App key, installation and runner group.
    TestGithub,
    /// Manage the stored GitHub App private key.
    Key {
        #[command(subcommand)]
        cmd: KeyCmd,
    },
    /// Config file helpers.
    Config {
        #[command(subcommand)]
        cmd: ConfigCmd,
    },
    /// Show or change %USERPROFILE%\.wslconfig.
    Wsl {
        #[command(subcommand)]
        cmd: WslCmd,
    },
}

#[derive(Subcommand)]
enum KeyCmd {
    /// Encrypt a PEM key for this Windows user and store it.
    Import { path: PathBuf },
    /// Delete the stored key.
    Remove,
    /// Is a key stored?
    Status,
}

#[derive(Subcommand)]
enum ConfigCmd {
    /// Print the config file path.
    Path,
    /// Write a config file with defaults (does not overwrite).
    Init,
    /// Print the config and its problems.
    Show,
    /// Tell the running app to read the config file again.
    Reload,
}

#[derive(Subcommand)]
enum WslCmd {
    /// Print the current settings.
    Show,
    /// Print suggested settings for this PC.
    Suggest,
    /// Write the suggested settings (backs up the old file).
    Apply,
}

#[tokio::main]
async fn main() {
    if let Err(e) = real_main().await {
        eprintln!("error: {e:#}");
        std::process::exit(1);
    }
}

async fn real_main() -> Result<()> {
    let cli = Cli::parse();
    let pipe = cli.pipe.unwrap_or_else(ipc::default_pipe_name);
    match cli.cmd {
        Cmd::Run { config } => run(config, pipe).await,
        Cmd::Status { json } => {
            let st: Status = send(&pipe, Request::Status).await?;
            if json {
                println!("{}", serde_json::to_string_pretty(&st)?);
            } else {
                print_status(&st);
            }
            Ok(())
        }
        Cmd::Work | Cmd::Resume => mode(&pipe, Mode::Work).await,
        Cmd::Game => mode(&pipe, Mode::Game).await,
        Cmd::Pause { duration } => {
            let st: Status = send(
                &pipe,
                Request::Pause {
                    for_secs: duration.map(|d| d.as_secs()),
                },
            )
            .await?;
            print_status(&st);
            Ok(())
        }
        Cmd::Profile { name } => {
            let name = (name != "auto").then_some(name);
            let st: Status = send(&pipe, Request::SetProfile { name }).await?;
            print_status(&st);
            Ok(())
        }
        Cmd::AutoGame { state } => {
            let st: Status = send(&pipe, Request::SetAutoGame { on: state == "on" }).await?;
            println!(
                "Auto game mode: {}",
                if st.auto_game { "on" } else { "off" }
            );
            Ok(())
        }
        Cmd::History => {
            let h: Vec<JobRecord> = send(&pipe, Request::History).await?;
            if h.is_empty() {
                println!("No finished jobs yet.");
            }
            for r in h {
                let when = chrono::DateTime::from_timestamp(r.ended, 0)
                    .map(|t| {
                        t.with_timezone(&chrono::Local)
                            .format("%Y-%m-%d %H:%M")
                            .to_string()
                    })
                    .unwrap_or_default();
                println!(
                    "{when}  slot {}  {:>8}  {}{}",
                    r.slot,
                    fmt_secs(r.seconds()),
                    r.runner_name,
                    if r.took_job { "" } else { "  (no job)" }
                );
            }
            Ok(())
        }
        Cmd::Cancel { slot } => {
            let _: Status = send(&pipe, Request::Cancel { slot }).await?;
            println!("Cancelled slot {slot}.");
            Ok(())
        }
        Cmd::TestGithub => {
            let msg: String = send(&pipe, Request::TestGithub).await?;
            println!("{msg}");
            Ok(())
        }
        Cmd::Key { cmd } => key_cmd(cmd),
        Cmd::Config { cmd } => config_cmd(cmd, &pipe).await,
        Cmd::Wsl { cmd } => wsl_cmd(cmd),
    }
}

async fn send<T: serde::de::DeserializeOwned>(pipe: &str, req: Request) -> Result<T> {
    let data = ipc::request(pipe, &req).await?.into_result()?;
    Ok(serde_json::from_value(data)?)
}

async fn mode(pipe: &str, mode: Mode) -> Result<()> {
    let st: Status = send(pipe, Request::SetMode { mode }).await?;
    print_status(&st);
    Ok(())
}

async fn run(config_path: Option<PathBuf>, pipe: String) -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "runnerdeck=info,runnerdeck_engine=info".into()),
        )
        .init();
    let path = config_path.unwrap_or_else(config::default_config_path);
    let first = ipc::bind(&pipe)?;
    let engine = runnerdeck_engine::real_engine(path.clone())?;
    let problems = engine.config().problems();
    if !problems.is_empty() {
        eprintln!(
            "Config {} is not ready, so no runners start yet:\n  - {}",
            path.display(),
            problems.join("\n  - ")
        );
    }
    let (tx, rx) = tokio::sync::watch::channel(false);
    let server = tokio::spawn(ipc::serve(engine.clone(), pipe, first, rx.clone()));
    let runner = {
        let e = engine.clone();
        tokio::spawn(async move { e.run(rx).await })
    };
    tokio::signal::ctrl_c().await?;
    eprintln!("Stopping. Job containers keep running and finish their jobs.");
    let _ = tx.send(true);
    let _ = runner.await;
    server.abort();
    Ok(())
}

fn key_cmd(cmd: KeyCmd) -> Result<()> {
    let path = key::default_key_path();
    match cmd {
        KeyCmd::Import { path: src } => {
            let pem = std::fs::read(&src).with_context(|| format!("read {}", src.display()))?;
            key::store(&pem, &path)?;
            println!(
                "Stored the key for this Windows user at {}.\nYou can delete {} now.",
                path.display(),
                src.display()
            );
        }
        KeyCmd::Remove => {
            key::remove(&path)?;
            println!("Removed the stored key.");
        }
        KeyCmd::Status => match key::load(&path) {
            Ok(_) => println!("A key is stored at {}.", path.display()),
            Err(e) => println!("{e:#}"),
        },
    }
    Ok(())
}

async fn config_cmd(cmd: ConfigCmd, pipe: &str) -> Result<()> {
    let path = config::default_config_path();
    match cmd {
        ConfigCmd::Path => println!("{}", path.display()),
        ConfigCmd::Init => {
            if path.exists() {
                bail!("{} already exists", path.display());
            }
            Config::default().save(&path)?;
            println!(
                "Wrote {}. Set github.app_id and github.organization (or repository).",
                path.display()
            );
        }
        ConfigCmd::Show => {
            let cfg = Config::load_or_default(&path)?;
            println!("# {}\n{}", path.display(), toml::to_string_pretty(&cfg)?);
            let p = cfg.problems();
            if p.is_empty() {
                println!("# No problems found.");
            } else {
                println!("# Problems:\n#  - {}", p.join("\n#  - "));
            }
        }
        ConfigCmd::Reload => {
            let _: Status = send(pipe, Request::ReloadConfig).await?;
            println!("Reloaded {}.", path.display());
        }
    }
    Ok(())
}

fn wsl_cmd(cmd: WslCmd) -> Result<()> {
    let path = wslconfig::default_path();
    let mut ini = wslconfig::load(&path)?;
    let cur = wslconfig::read_settings(&ini);
    let sys = sysinfo::System::new_all();
    let threads = std::thread::available_parallelism()
        .map(|n| n.get() as u32)
        .unwrap_or(4);
    let ram_gb = (sys.map(|s| s.total_memory()).unwrap_or(0) / 1024 / 1024 / 1024) as u32;
    let sug = wslconfig::suggest(threads, ram_gb);
    let show = |label: &str, s: &wslconfig::WslSettings| {
        println!("{label}");
        println!("  processors          {}", opt(s.processors));
        println!(
            "  memory              {}",
            opt(s.memory_gb.map(|g| format!("{g}GB")))
        );
        println!(
            "  swap                {}",
            opt(s.swap_gb.map(|g| format!("{g}GB")))
        );
        println!(
            "  autoMemoryReclaim   {}",
            opt(s.auto_memory_reclaim.clone())
        );
    };
    match cmd {
        WslCmd::Show => show(
            &format!(
                "{} (this PC: {threads} threads, {ram_gb} GB RAM)",
                path.display()
            ),
            &cur,
        ),
        WslCmd::Suggest => {
            show("Now:", &cur);
            show("Suggested:", &sug);
            println!(
                "Run `runnerdeck wsl apply` to write it, then `wsl --shutdown` when no jobs run."
            );
        }
        WslCmd::Apply => {
            wslconfig::apply_settings(&mut ini, &sug);
            let backup = wslconfig::save(&path, &ini)?;
            if let Some(b) = backup {
                println!("Backed up the old file to {}.", b.display());
            }
            show("Wrote:", &sug);
            println!("Takes effect after `wsl --shutdown` (this stops Docker and every job).");
        }
    }
    Ok(())
}

fn opt<T: std::fmt::Display>(v: Option<T>) -> String {
    v.map(|x| x.to_string())
        .unwrap_or_else(|| "(not set)".into())
}

fn fmt_secs(s: i64) -> String {
    if s >= 3600 {
        format!("{}h{:02}m", s / 3600, (s % 3600) / 60)
    } else if s >= 60 {
        format!("{}m{:02}s", s / 60, s % 60)
    } else {
        format!("{s}s")
    }
}

fn gb(b: u64) -> String {
    format!("{:.1} GB", b as f64 / 1024.0 / 1024.0 / 1024.0)
}

fn print_status(st: &Status) {
    let mode = match st.mode {
        Mode::Work => "Work".to_string(),
        Mode::Game => "Game".to_string(),
        Mode::Paused { until: None } => "Paused".to_string(),
        Mode::Paused { until: Some(t) } => {
            format!(
                "Paused until {}",
                t.with_timezone(&chrono::Local).format("%H:%M")
            )
        }
    };
    let detected = if st.game_detected {
        format!(" (game detected: {})", st.probe.describe())
    } else {
        String::new()
    };
    println!(
        "Mode      {mode}{detected}  ->  acting as {:?}",
        st.effective
    );
    if let Some(p) = st.profile_values {
        println!(
            "Profile   {} ({:?}): {} slots x {} CPUs x {} GB",
            st.profile, st.profile_source, p.slots, p.cpus_per_job, p.memory_gb
        );
    }
    println!(
        "Docker    {}   GitHub {}   Auto game {}",
        if st.docker_ok { "ok" } else { "NOT REACHABLE" },
        match st.github_ok {
            Some(true) => "ok",
            Some(false) => "ERROR",
            None => "not set up",
        },
        if st.auto_game { "on" } else { "off" }
    );
    for p in &st.problems {
        println!("Problem   {p}");
    }
    if let Some(e) = &st.last_error {
        println!("Last error {e}");
    }
    if st.jobs.is_empty() {
        println!("Jobs      none");
    } else {
        println!("Jobs      {} ({} busy)", st.jobs.len(), st.busy_count);
        for j in &st.jobs {
            let (cpu, mem) = j
                .stats
                .map(|s| (format!("{:.0}%", s.cpu_percent), gb(s.memory_bytes)))
                .unwrap_or_else(|| ("-".into(), "-".into()));
            println!(
                "  slot {}  {:<8} CPUs {:<10}{} {:>6} {:>8}  {}  {}",
                j.slot,
                match j.busy {
                    Some(true) => "busy",
                    Some(false) => "waiting",
                    None => "?",
                },
                j.cpuset,
                if j.throttled { "*" } else { " " },
                cpu,
                mem,
                fmt_secs(j.age_secs),
                j.runner_name
            );
        }
    }
}
