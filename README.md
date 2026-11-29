<p align="center">
  <img src="assets/logo-256.png" width="96" alt="runnerdeck logo">
</p>

<h1 align="center">runnerdeck</h1>

<p align="center">
  Self-hosted GitHub Actions runners that step aside when you game.
</p>

<p align="center">
  <a href="https://github.com/azharudh33n/runnerdeck/actions/workflows/ci.yml"><img src="https://github.com/azharudh33n/runnerdeck/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
  <a href="https://github.com/azharudh33n/runnerdeck/releases/latest"><img src="https://img.shields.io/github/v/release/azharudh33n/runnerdeck?color=2ea043" alt="Latest release"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-blue" alt="MIT license"></a>
  <img src="https://img.shields.io/badge/platform-Windows%2010%20%7C%2011-0078d4" alt="Windows 10 and 11">
</p>

runnerdeck is a Windows tray app. It keeps single-use GitHub Actions
runners ready in Docker Desktop. When you start a game, it throttles the
running jobs to a few CPUs and stops taking new jobs. When the game ends,
CI goes back to full speed.

<p align="center">
  <img src="docs/dashboard.png" width="760" alt="runnerdeck dashboard">
  &nbsp;
  <img src="docs/popover.png" width="220" alt="runnerdeck tray popover">
</p>

## Features

- **Ephemeral runners.** Each job runs in a new container with a
  single-use (JIT) registration. The container is deleted after the job.
- **Modes.** Work (take jobs), Game (throttle running jobs, take no new
  jobs) and Paused (take no new jobs). Pause for 30 minutes to 4 hours, or
  until you resume.
- **Auto game mode.** Detects full-screen games and the programs you list,
  and switches to Game mode by itself.
- **Hotkey.** `Ctrl+Alt+G` toggles Game mode.
- **CPU sets, not CPU quotas.** Each job gets its own CPUs with
  `--cpuset-cpus`, so `nproc` inside the job reports the real number.
  Tools like `pytest -n auto` and `make -j$(nproc)` start the right number
  of workers.
- **Profiles and schedule.** Light, balanced and full profiles (slots × CPUs
  × memory). Schedule rules switch profiles at set times, for example full
  speed overnight.
- **Safe pause.** Waiting runners are unregistered when you pause. GitHub
  refuses to delete a busy runner, so a job that just started is not
  killed.
- **WSL limits.** Shows your `.wslconfig` next to suggested values and
  writes them with a backup.
- **CLI.** `runnerdeck status`, `game`, `pause --for 1h`, `work` and more,
  over a named pipe that only your Windows user can write to.

## Security

> **Never use these runners for public repositories.** A pull request from
> a fork can run any code on a self-hosted runner, and that code runs on
> your PC. Use a runner group that only private repositories can use.

- Job containers run privileged by default, so each job can have its own
  Docker engine. A privileged container can take control of the Docker VM.
  Run only workflows you trust. Turn off "Own Docker engine per job" if
  your jobs do not need Docker.
- The GitHub App key is encrypted for your Windows user with DPAPI. It is
  never written to the config file.
- See [SECURITY.md](SECURITY.md) to report a problem.

## Requirements

- Windows 10 or 11, x64
- Docker Desktop with the WSL 2 backend
- A GitHub App installed on your organization or repository
  ([setup guide](docs/github-app.md))

## Install

1. Download the installer from
   [Releases](https://github.com/azharudh33n/runnerdeck/releases/latest):
   `runnerdeck_<version>_x64-setup.exe` (per-user, no admin) or
   `runnerdeck_<version>_x64_en-US.msi`. The installers are not code-signed
   yet, so Windows SmartScreen can warn: choose **More info → Run anyway**.
   Check the file against `SHA256SUMS.txt` on the release page.
2. Build the job image (once, about 20 GB):

   ```powershell
   docker build -t runnerdeck-job:local job-image
   ```

3. Start runnerdeck from the Start menu. The Settings tab opens.
4. Enter the App ID and your organization (or `owner/repo`), pick the
   `.pem` key file, and click **Test connection**.
5. Click **Save**. Runners start within a few seconds.

## Use

| Action | Tray | CLI |
|---|---|---|
| Show jobs | Left-click the icon | `runnerdeck status` |
| Game mode | Right-click → Game, or `Ctrl+Alt+G` | `runnerdeck game` |
| Pause for 1 hour | Right-click → Pause for → 1 hour | `runnerdeck pause --for 1h` |
| Back to work | Right-click → Work | `runnerdeck work` |
| Profile | Right-click → Profile | `runnerdeck profile light` (or `auto`) |
| Recent jobs | Dashboard → Activity | `runnerdeck history` |

Tray icon colours: green is Work, yellow is Game, grey is Paused, red is an
error (Docker not reachable or a GitHub problem). Each bar in the icon is a
job slot; a bright bar is a busy runner.

To run without the tray (for example on a server), use
`runnerdeck run`.

## Configuration

Settings are in `%APPDATA%\runnerdeck\config.toml`. The dashboard edits
this file. See [config.example.toml](config.example.toml) for every
option. Logs, job history and the stored key are in
`%LOCALAPPDATA%\dev.runnerdeck.app`.

## Build from source

```powershell
cargo test --workspace
cargo build --release -p runnerdeck
npx @tauri-apps/cli build      # in app/src-tauri; makes the MSI and setup exe
```

The live Docker test starts two small Alpine containers and removes them:

```powershell
cargo test -p runnerdeck-engine --test live_docker -- --ignored
```

If the build fails with `LNK1104` because the path is too long, set
`CARGO_TARGET_DIR` to a short folder such as `C:\rdt`.

## How it works

```
tray app (Tauri) ──┬── engine ── Docker Engine API (named pipe) ── job containers
runnerdeck CLI ────┘      └──── GitHub REST API (GitHub App, JIT runners)
```

The engine checks every 3 seconds. It keeps each slot filled with a job
container, applies the CPU set for the current mode, unregisters waiting
runners when it must not take jobs, and removes offline runners of this PC
every 15 minutes.

## License

MIT. See [LICENSE](LICENSE).
