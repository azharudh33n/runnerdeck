# Changelog

## 0.1.1 (2026-11-29)

- Fix: the tray app could stop responding (and Windows closed it) when
  you changed mode from the tray, the hotkey or the dashboard while the
  tray was updating. Tray updates now run on the main thread without
  holding a lock.
- Fix: logs, job history and the stored GitHub App key moved from the
  install folder to `%LOCALAPPDATA%\dev.runnerdeck.app`, so an upgrade or
  uninstall cannot remove them.

## 0.1.0 (2026-11-29)

First release.

- Tray app with Work, Game and Paused modes, pause timers and profiles.
- Auto game mode (full-screen detection and a list of game programs) and
  the `Ctrl+Alt+G` hotkey.
- Ephemeral GitHub Actions runners in Docker with JIT registration and a
  CPU set per job.
- Dashboard: jobs, profiles, game rules, schedule, GitHub setup, WSL
  limits and activity.
- `runnerdeck` CLI over a named pipe, and a headless `runnerdeck run`.
- GitHub App key stored with Windows DPAPI.
