// Shared helpers for the dashboard and popover.
// In the app, window.__TAURI__ is injected. Opened in a plain browser (for
// UI checks), a small demo backend answers instead.

const tauri = window.__TAURI__;
export const invoke = tauri ? tauri.core.invoke : (cmd, args) => demoInvoke(cmd, args);
export const listen = tauri ? tauri.event.listen : async () => () => {};

export function esc(s) {
  return String(s ?? "").replace(/[&<>"']/g, (c) => ({
    "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;",
  })[c]);
}

export function gb(bytes) {
  return (bytes / 1024 / 1024 / 1024).toFixed(1) + " GB";
}

export function dur(secs) {
  secs = Math.max(0, Math.round(secs));
  if (secs >= 3600) return `${Math.floor(secs / 3600)}h ${String(Math.floor((secs % 3600) / 60)).padStart(2, "0")}m`;
  if (secs >= 60) return `${Math.floor(secs / 60)}m ${String(secs % 60).padStart(2, "0")}s`;
  return `${secs}s`;
}

export function clock(iso) {
  return new Date(iso).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
}

/** Tone and label for the current state. */
export function describe(st) {
  if (!st.docker_ok) return { tone: "error", label: "Docker not reachable" };
  if (st.github_ok === false) return { tone: "error", label: "GitHub error" };
  const m = st.mode;
  if (st.effective === "paused") {
    return { tone: "paused", label: m.until ? `Paused until ${clock(m.until)}` : "Paused" };
  }
  if (st.effective === "game") {
    return { tone: "game", label: st.reason === "game_detected" ? `Game · ${st.probe.process || st.probe.fullscreen || "detected"}` : "Game" };
  }
  return { tone: "work", label: "Work" };
}

export function jobState(j) {
  if (j.busy === true) return "busy";
  if (j.busy === false) return "waiting";
  return "starting";
}

/** Percent of the job's own CPUs in use. */
export function cpuShare(j) {
  if (!j.stats) return 0;
  const n = cpuCount(j.cpuset) || 1;
  return Math.min(100, j.stats.cpu_percent / n);
}

export function cpuCount(set) {
  let n = 0;
  for (const part of String(set || "").split(",")) {
    const [a, b] = part.split("-").map(Number);
    if (Number.isFinite(a)) n += Number.isFinite(b) ? b - a + 1 : 1;
  }
  return n;
}

// ---- demo backend (browser preview only) ---------------------------------

const demo = {
  mode: { mode: "work" },
  profile: null,
  auto: true,
  config: {
    github: { app_id: 123456, organization: "acme", repository: null, private_key_path: null, runner_group: "Default", host_label: "my-pc", labels: ["homelab"], api_url: "https://api.github.com" },
    runner: { image: "runnerdeck-job:local", network: "runnerdeck_jobs", privileged: true, pids_limit: 32768, shm_size_mb: 2048, jit_env: "JIT_CONFIG" },
    profile: "balanced",
    profiles: { light: { slots: 2, cpus_per_job: 4, memory_gb: 8 }, balanced: { slots: 3, cpus_per_job: 8, memory_gb: 16 }, full: { slots: 4, cpus_per_job: 8, memory_gb: 16 } },
    game: { cpus_per_job: 2, auto_detect: true, detect_fullscreen: true, processes: ["cs2.exe"], enter_after_secs: 10, exit_after_secs: 60, pause_new_jobs: true },
    schedule: [{ start: "01:00", end: "08:00", profile: "full", days: [] }],
  },
};

function demoStatus() {
  const game = demo.mode.mode === "game";
  const eff = demo.mode.mode === "paused" ? "paused" : game ? "game" : "work";
  const name = demo.profile || demo.config.profile;
  const p = demo.config.profiles[name];
  const sets = ["0-7", "8-15", "16-23", "0-1,24-29"];
  const thr = ["6-7", "14-15", "22-23", "28-29"];
  const jobs = Array.from({ length: p.slots }, (_, i) => ({
    slot: i + 1, container: `runnerdeck-my-pc-${i + 1}`, runner_name: `my-pc-${i + 1}-3fa9c0${i}`,
    runner_id: 100 + i, cpuset: eff === "game" ? thr[i] : sets[i], base_cpuset: sets[i],
    throttled: eff === "game", busy: i < 2 ? true : false, running: true, age_secs: 600 * (i + 1),
    stats: { cpu_percent: i < 2 ? (eff === "game" ? 190 : 760) : 2, memory_bytes: (i < 2 ? 9.5 : 0.4) * 2 ** 30, memory_limit: p.memory_gb * 2 ** 30 },
  }));
  const problems = [];
  if (!demo.config.github.app_id) problems.push("github.app_id is not set");
  if (!demo.config.github.organization && !demo.config.github.repository) problems.push("set github.organization or github.repository");
  return {
    version: "0.1.0", mode: demo.mode, effective: eff, reason: "manual", profile: name,
    profile_source: demo.profile ? "manual" : "default", profile_values: p, auto_game: demo.config.game.auto_detect,
    game_detected: false, probe: { fullscreen: null, process: null }, jobs, busy_count: 2, ncpu: 30,
    docker_ok: true, github_ok: problems.length ? null : true, problems, last_error: null,
    events: [
      { time: new Date().toISOString(), level: "info", message: "Slot 2: started runner my-pc-2-3fa9c01 on CPUs 8-15", notify: false },
      { time: new Date(Date.now() - 6e5).toISOString(), level: "warn", message: "GitHub runner list: timed out", notify: false },
    ],
    host: { cpu_percent: 58, memory_used: 74 * 2 ** 30, memory_total: 128 * 2 ** 30 },
  };
}

async function demoInvoke(cmd, args = {}) {
  switch (cmd) {
    case "get_status": return demoStatus();
    case "set_mode": demo.mode = args.mode; return demoStatus();
    case "pause_for": demo.mode = { mode: "paused", until: args.secs ? new Date(Date.now() + args.secs * 1000).toISOString() : null }; return demoStatus();
    case "set_profile": demo.profile = args.name; return demoStatus();
    case "set_auto_game": demo.config.game.auto_detect = args.on; return demoStatus();
    case "get_config": return structuredClone(demo.config);
    case "save_config": demo.config = args.config; return demoStatus().problems;
    case "config_path": return "C:\\Users\\you\\AppData\\Roaming\\runnerdeck\\config.toml";
    case "test_github": throw "GitHub is not set up (browser preview)";
    case "key_status": return { stored: false, path: "C:\\Users\\you\\AppData\\Local\\runnerdeck\\app-key.dpapi", using_file: null };
    case "import_key": return "Key stored (preview)";
    case "cancel_job": return demoStatus();
    case "get_history": return [{ runner_name: "my-pc-1-aa01", slot: 1, started: Date.now() / 1000 - 4000, ended: Date.now() / 1000 - 1200, took_job: true }];
    case "wsl_get": return { path: "C:\\Users\\you\\.wslconfig", exists: true, current: { processors: 30, memory_gb: 112, swap_gb: 8, auto_memory_reclaim: null }, suggested: { processors: 24, memory_gb: 96, swap_gb: 8, auto_memory_reclaim: "dropCache" }, host_threads: 32, host_ram_gb: 128, docker_cpus: 30 };
    case "wsl_save": return "Saved (preview).";
    case "get_autostart": return false;
    case "set_autostart": return args.on;
    default: return null;
  }
}
