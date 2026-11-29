import { invoke, listen, esc, gb, dur, clock, describe, jobState, cpuShare } from "./common.js";

const $ = (id) => document.getElementById(id);
let status = null;
let config = null;
const DAYS = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"];

// ---- tabs ----------------------------------------------------------------

function openTab(name) {
  for (const b of document.querySelectorAll("#tabs button")) b.classList.toggle("on", b.dataset.tab === name);
  for (const s of document.querySelectorAll("section.tab")) s.classList.toggle("on", s.id === `tab-${name}`);
  if (name === "wsl") loadWsl();
  if (name === "events") loadHistory();
  if (name === "settings") loadKeyState();
}
$("tabs").addEventListener("click", (e) => {
  const t = e.target.closest("button[data-tab]");
  if (t) openTab(t.dataset.tab);
});
listen("open-tab", (e) => openTab(e.payload));

function flash(id, text, ok = true) {
  const el = $(id);
  el.textContent = text;
  el.className = "msg " + (ok ? "ok" : "bad");
}

// ---- mode ----------------------------------------------------------------

$("modes").addEventListener("click", async (e) => {
  const b = e.target.closest("button[data-mode]");
  if (!b) return;
  const m = b.dataset.mode;
  status = m === "paused"
    ? await invoke("pause_for", { secs: null })
    : await invoke("set_mode", { mode: { mode: m } });
  render();
});
$("pauseFor").addEventListener("change", async (e) => {
  const v = e.target.value;
  if (!v) return;
  status = await invoke("pause_for", { secs: Number(v) });
  e.target.value = "";
  render();
});

// ---- status rendering ----------------------------------------------------

function render() {
  if (!status) return;
  const st = status;
  const d = describe(st);
  for (const b of document.querySelectorAll("#modes button")) {
    b.classList.toggle("on", b.dataset.mode === st.mode.mode);
  }
  const gh = st.github_ok === true ? ["work", "GitHub ok"] : st.github_ok === false ? ["error", "GitHub error"] : ["plain", "GitHub not set up"];
  $("chips").innerHTML = [
    `<span class="chip ${d.tone}">${esc(d.label)}</span>`,
    `<span class="chip ${st.docker_ok ? "work" : "error"}">Docker ${st.docker_ok ? "ok" : "down"}</span>`,
    `<span class="chip ${gh[0]}">${gh[1]}</span>`,
    `<span class="chip plain">Auto game ${st.auto_game ? "on" : "off"}</span>`,
  ].join("");

  const probs = [...st.problems];
  $("problems").innerHTML = probs.length
    ? `<div class="banner"><strong>Setup needed before runners start:</strong><ul>${probs.map((p) => `<li>${esc(p)}</li>`).join("")}</ul></div>`
    : st.last_error
      ? `<div class="banner"><strong>Last error:</strong> ${esc(st.last_error)}</div>`
      : "";

  const p = st.profile_values;
  const used = st.jobs.reduce((a, j) => a + (j.stats ? j.stats.cpu_percent / 100 : 0), 0);
  const mem = st.jobs.reduce((a, j) => a + (j.stats ? j.stats.memory_bytes : 0), 0);
  $("stats").innerHTML = [
    ["Profile", `${esc(st.profile)}`, p ? `${p.slots} × ${p.cpus_per_job} CPUs × ${p.memory_gb} GB · ${st.profile_source}` : ""],
    ["Jobs", `${st.busy_count} busy / ${st.jobs.length}`, `${st.jobs.filter((j) => j.throttled).length} throttled`],
    ["CI CPU", `${used.toFixed(1)} CPUs`, `of ${st.ncpu || "?"} in the Docker VM`],
    ["CI memory", gb(mem), ""],
    ["This PC", `${st.host.cpu_percent.toFixed(0)}% CPU`, st.host.memory_total ? `${gb(st.host.memory_used)} / ${gb(st.host.memory_total)} RAM` : ""],
  ].map(([l, v, s]) => `<div class="stat"><div class="label">${l}</div><div class="value">${v}</div><div class="muted small">${s}</div></div>`).join("");

  $("jobsNote").textContent = st.effective === "game" ? "Throttled CPUs are marked *" : "";
  if (!st.jobs.length) {
    $("jobs").innerHTML = `<div class="empty">${st.effective === "work" ? "No job containers yet." : "No jobs. New jobs start when you switch back to Work."}</div>`;
  } else {
    $("jobs").innerHTML = `<table><thead><tr><th>Slot</th><th>State</th><th>CPUs</th><th>CPU use</th><th class="num">Memory</th><th class="num">Age</th><th>Runner</th><th></th></tr></thead><tbody>${
      st.jobs.map((j) => {
        const share = cpuShare(j);
        return `<tr>
          <td>${j.slot}</td>
          <td>${jobState(j)}</td>
          <td class="mono">${esc(j.cpuset)}${j.throttled ? " *" : ""}</td>
          <td><div class="bar ${share > 85 ? "hot" : ""}" title="${j.stats ? j.stats.cpu_percent.toFixed(0) + "%" : ""}"><i style="width:${share.toFixed(0)}%"></i></div></td>
          <td class="num">${j.stats ? gb(j.stats.memory_bytes) : "-"}</td>
          <td class="num">${dur(j.age_secs)}</td>
          <td class="mono">${esc(j.runner_name)}</td>
          <td><button class="danger" data-cancel="${j.slot}">Cancel</button></td>
        </tr>`;
      }).join("")
    }</tbody></table>`;
  }

  $("events").innerHTML = st.events.length
    ? st.events.map((e) => `<li><span class="t">${clock(e.time)}</span><span class="${e.level}">${esc(e.message)}</span></li>`).join("")
    : `<li class="muted">Nothing yet.</li>`;

  const act = $("activeProfile");
  if (config && document.activeElement !== act) {
    act.value = st.profile_source === "manual" ? st.profile : "";
  }
}

$("jobs").addEventListener("click", async (e) => {
  const b = e.target.closest("button[data-cancel]");
  if (!b) return;
  const slot = Number(b.dataset.cancel);
  const j = status.jobs.find((x) => x.slot === slot);
  const warn = j && j.busy ? "\n\nThis runner is running a job. The job fails on GitHub." : "";
  if (!confirm(`Stop the runner in slot ${slot}?${warn}`)) return;
  try {
    status = await invoke("cancel_job", { slot });
    render();
  } catch (err) {
    alert(err);
  }
});

async function poll() {
  try {
    status = await invoke("get_status");
    render();
  } catch (e) {
    console.error(e);
  }
}

// ---- config forms --------------------------------------------------------

async function loadConfig() {
  config = await invoke("get_config");
  fillProfiles();
  fillRules();
  fillSettings();
}

async function saveConfig(msgId) {
  try {
    const problems = await invoke("save_config", { config });
    flash(msgId, problems.length ? `Saved. Still needed: ${problems.join("; ")}` : "Saved.", problems.length === 0);
    await loadConfig();
    poll();
  } catch (e) {
    flash(msgId, String(e), false);
  }
}

function profileOptions(sel, withAuto) {
  const names = Object.keys(config.profiles);
  return (withAuto ? `<option value="">Automatic</option>` : "") +
    names.map((n) => `<option value="${esc(n)}"${n === sel ? " selected" : ""}>${esc(n)}</option>`).join("");
}

function fillProfiles() {
  const rows = Object.entries(config.profiles).map(([name, p]) => `<tr>
    <td><input data-f="name" value="${esc(name)}"></td>
    <td><input data-f="slots" type="number" min="0" max="32" value="${p.slots}"></td>
    <td><input data-f="cpus_per_job" type="number" min="1" max="128" value="${p.cpus_per_job}"></td>
    <td><input data-f="memory_gb" type="number" min="1" max="1024" value="${p.memory_gb}"></td>
    <td><button class="danger" data-del>Remove</button></td></tr>`);
  $("profileRows").innerHTML = rows.join("");
  $("defaultProfile").innerHTML = profileOptions(config.profile, false);
  $("activeProfile").innerHTML = profileOptions(status && status.profile_source === "manual" ? status.profile : "", true);
}

function readProfiles() {
  const out = {};
  for (const tr of $("profileRows").querySelectorAll("tr")) {
    const v = (f) => tr.querySelector(`[data-f=${f}]`).value.trim();
    const name = v("name");
    if (!name) continue;
    out[name] = { slots: Number(v("slots")), cpus_per_job: Number(v("cpus_per_job")), memory_gb: Number(v("memory_gb")) };
  }
  return out;
}

$("profileRows").addEventListener("click", (e) => {
  if (e.target.closest("[data-del]")) e.target.closest("tr").remove();
});
$("addProfile").addEventListener("click", () => {
  $("profileRows").insertAdjacentHTML("beforeend", `<tr>
    <td><input data-f="name" value="custom"></td><td><input data-f="slots" type="number" value="2"></td>
    <td><input data-f="cpus_per_job" type="number" value="4"></td><td><input data-f="memory_gb" type="number" value="8"></td>
    <td><button class="danger" data-del>Remove</button></td></tr>`);
});
$("saveProfiles").addEventListener("click", async () => {
  config.profiles = readProfiles();
  config.profile = $("defaultProfile").value in config.profiles ? $("defaultProfile").value : Object.keys(config.profiles)[0];
  await saveConfig("profilesMsg");
});
$("activeProfile").addEventListener("change", async (e) => {
  try {
    status = await invoke("set_profile", { name: e.target.value || null });
    render();
  } catch (err) {
    flash("profilesMsg", String(err), false);
  }
});

function fillRules() {
  const g = config.game;
  $("g_auto").checked = g.auto_detect;
  $("g_full").checked = g.detect_fullscreen;
  $("g_proc").value = g.processes.join("\n");
  $("g_cpus").value = g.cpus_per_job;
  $("g_pause").checked = g.pause_new_jobs;
  $("g_enter").value = g.enter_after_secs;
  $("g_exit").value = g.exit_after_secs;
  $("ruleRows").innerHTML = config.schedule.map(ruleRow).join("");
}

function ruleRow(r) {
  return `<tr>
    <td><input data-f="start" type="time" value="${esc(r.start)}"></td>
    <td><input data-f="end" type="time" value="${esc(r.end)}"></td>
    <td><select data-f="profile">${profileOptions(r.profile, false)}</select></td>
    <td><input data-f="days" placeholder="mon, tue" value="${esc(r.days.join(", "))}"></td>
    <td><button class="danger" data-del>Remove</button></td></tr>`;
}

$("ruleRows").addEventListener("click", (e) => {
  if (e.target.closest("[data-del]")) e.target.closest("tr").remove();
});
$("addRule").addEventListener("click", () => {
  $("ruleRows").insertAdjacentHTML("beforeend", ruleRow({ start: "01:00", end: "08:00", profile: Object.keys(config.profiles).at(-1), days: [] }));
});
$("saveRules").addEventListener("click", async () => {
  const days = (s) => s.split(/[\s,]+/).map((d) => d.trim().toLowerCase()).filter(Boolean);
  const bad = [];
  config.schedule = [...$("ruleRows").querySelectorAll("tr")].map((tr) => {
    const v = (f) => tr.querySelector(`[data-f=${f}]`).value.trim();
    const r = { start: v("start"), end: v("end"), profile: v("profile"), days: days(v("days")) };
    for (const d of r.days) if (!DAYS.includes(d.slice(0, 3))) bad.push(d);
    return r;
  });
  if (bad.length) return flash("rulesMsg", `Unknown day: ${bad.join(", ")}`, false);
  config.game = {
    ...config.game,
    auto_detect: $("g_auto").checked,
    detect_fullscreen: $("g_full").checked,
    processes: $("g_proc").value.split(/\r?\n/).map((s) => s.trim()).filter(Boolean),
    cpus_per_job: Math.max(1, Number($("g_cpus").value) || 1),
    pause_new_jobs: $("g_pause").checked,
    enter_after_secs: Math.max(0, Number($("g_enter").value) || 0),
    exit_after_secs: Math.max(0, Number($("g_exit").value) || 0),
  };
  await saveConfig("rulesMsg");
});

function fillSettings() {
  const g = config.github;
  $("s_app").value = g.app_id || "";
  $("s_scope").value = g.repository ? "repository" : "organization";
  $("s_owner").value = g.repository || g.organization || "";
  $("s_group").value = g.runner_group;
  $("s_host").value = g.host_label;
  $("s_labels").value = g.labels.join(", ");
  $("s_api").value = g.api_url;
  const r = config.runner;
  $("r_image").value = r.image;
  $("r_net").value = r.network || "";
  $("r_priv").checked = r.privileged;
}

$("saveGh").addEventListener("click", async () => {
  const owner = $("s_owner").value.trim();
  const repo = $("s_scope").value === "repository";
  config.github = {
    ...config.github,
    app_id: Number($("s_app").value) || 0,
    organization: !repo && owner ? owner : null,
    repository: repo && owner ? owner : null,
    runner_group: $("s_group").value.trim() || "Default",
    host_label: $("s_host").value.trim().toLowerCase().replace(/[^a-z0-9-]+/g, "-") || "pc",
    labels: $("s_labels").value.split(",").map((s) => s.trim()).filter(Boolean),
    api_url: $("s_api").value.trim() || "https://api.github.com",
  };
  await saveConfig("ghMsg");
});
$("testGh").addEventListener("click", async () => {
  flash("ghMsg", "Testing…", true);
  try {
    flash("ghMsg", await invoke("test_github"), true);
  } catch (e) {
    flash("ghMsg", String(e), false);
  }
  poll();
});
$("s_keyfile").addEventListener("change", async (e) => {
  const f = e.target.files[0];
  if (!f) return;
  try {
    const pem = await f.text();
    flash("ghMsg", await invoke("import_key", { pem }), true);
  } catch (err) {
    flash("ghMsg", String(err), false);
  }
  e.target.value = "";
  loadKeyState();
});
async function loadKeyState() {
  const k = await invoke("key_status");
  $("s_keystate").textContent = k.using_file
    ? `Using file ${k.using_file}`
    : k.stored ? "A key is stored." : "No key stored yet.";
  $("s_keystate").className = "small " + (k.stored || k.using_file ? "msg ok" : "msg bad");
}

$("saveRunner").addEventListener("click", async () => {
  config.runner = {
    ...config.runner,
    image: $("r_image").value.trim(),
    network: $("r_net").value.trim() || null,
    privileged: $("r_priv").checked,
  };
  await saveConfig("runnerMsg");
});

$("a_autostart").addEventListener("change", async (e) => {
  e.target.checked = await invoke("set_autostart", { on: e.target.checked });
});
$("a_logs").addEventListener("click", () => invoke("open_logs"));
$("e_logs").addEventListener("click", () => invoke("open_logs"));

// ---- WSL -----------------------------------------------------------------

let wsl = null;
const WSL_FIELDS = [
  ["processors", "Processors", "number"],
  ["memory_gb", "Memory (GB)", "number"],
  ["swap_gb", "Swap (GB)", "number"],
  ["auto_memory_reclaim", "Give memory back (autoMemoryReclaim)", "select"],
];

async function loadWsl() {
  try {
    wsl = await invoke("wsl_get");
  } catch (e) {
    $("wslInfo").textContent = String(e);
    return;
  }
  $("wslInfo").textContent = `${wsl.path}${wsl.exists ? "" : " (does not exist yet)"} · This PC: ${wsl.host_threads} threads, ${wsl.host_ram_gb} GB RAM · Docker VM now: ${wsl.docker_cpus || "?"} CPUs`;
  fillWsl(wsl.current);
}

function fillWsl(vals) {
  const show = (v) => (v === null || v === undefined ? "(not set)" : v);
  $("wslRows").innerHTML = WSL_FIELDS.map(([k, label, kind]) => {
    const input = kind === "select"
      ? `<select data-k="${k}">${["", "dropCache", "gradual", "disabled"].map((o) => `<option value="${o}"${(vals[k] || "") === o ? " selected" : ""}>${o || "(not set)"}</option>`).join("")}</select>`
      : `<input type="number" min="1" data-k="${k}" value="${vals[k] ?? ""}">`;
    return `<tr><td>${label}</td><td>${esc(show(wsl.current[k]))}</td><td>${esc(show(wsl.suggested[k]))}</td><td>${input}</td></tr>`;
  }).join("");
}

$("wslUseSuggested").addEventListener("click", () => wsl && fillWsl(wsl.suggested));
$("wslSave").addEventListener("click", async () => {
  const s = {};
  for (const [k, , kind] of WSL_FIELDS) {
    const v = $("wslRows").querySelector(`[data-k=${k}]`).value.trim();
    s[k] = v === "" ? null : kind === "number" ? Number(v) : v;
  }
  if (!confirm("Write these settings to .wslconfig? The old file is backed up first.")) return;
  try {
    flash("wslMsg", await invoke("wsl_save", { settings: s }), true);
    loadWsl();
  } catch (e) {
    flash("wslMsg", String(e), false);
  }
});

// ---- history -------------------------------------------------------------

async function loadHistory() {
  const h = await invoke("get_history");
  $("history").innerHTML = h.length
    ? `<table><thead><tr><th>Ended</th><th>Slot</th><th class="num">Ran for</th><th>Runner</th></tr></thead><tbody>${
      h.map((r) => `<tr><td>${new Date(r.ended * 1000).toLocaleString()}</td><td>${r.slot}</td><td class="num">${dur(r.ended - r.started)}</td><td class="mono">${esc(r.runner_name)}${r.took_job ? "" : ' <span class="muted">(no job)</span>'}</td></tr>`).join("")
    }</tbody></table>`
    : `<div class="empty">No finished jobs yet.</div>`;
}

// ---- start ---------------------------------------------------------------

(async () => {
  await poll();
  await loadConfig();
  $("a_path").textContent = await invoke("config_path");
  $("a_autostart").checked = await invoke("get_autostart");
  const tab = new URLSearchParams(location.search).get("tab");
  if (tab) openTab(tab);
  setInterval(poll, 1500);
})();
