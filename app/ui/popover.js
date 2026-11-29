import { invoke, listen, esc, gb, dur, describe, jobState, cpuShare } from "./common.js";

const $ = (id) => document.getElementById(id);
let status = null;

function render() {
  const st = status;
  if (!st) return;
  const d = describe(st);
  $("state").innerHTML = `<span class="chip ${d.tone}">${esc(d.label)}</span>`;
  const p = st.profile_values;
  $("sub").textContent = st.problems.length
    ? "Setup needed: open Settings"
    : `${st.profile}${p ? ` · ${p.slots} × ${p.cpus_per_job} CPUs` : ""} · ${st.busy_count}/${st.jobs.length} busy · PC ${st.host.cpu_percent.toFixed(0)}% CPU`;
  for (const b of document.querySelectorAll("#modes button")) {
    b.classList.toggle("on", b.dataset.mode === st.mode.mode);
  }
  $("jobs").innerHTML = st.jobs.length
    ? st.jobs.map((j) => {
      const share = cpuShare(j);
      return `<div class="pop-job">
        <div class="row"><span>Slot ${j.slot} · ${jobState(j)}${j.throttled ? " · throttled" : ""}</span><span class="muted small">${dur(j.age_secs)}</span></div>
        <div class="row muted small"><span class="mono">CPUs ${esc(j.cpuset)}</span><span>${j.stats ? `${j.stats.cpu_percent.toFixed(0)}% · ${gb(j.stats.memory_bytes)}` : ""}</span></div>
        <div class="bar ${share > 85 ? "hot" : ""}"><i style="width:${share.toFixed(0)}%"></i></div>
      </div>`;
    }).join("")
    : `<div class="empty">No job containers.</div>`;
}

async function poll() {
  try {
    status = await invoke("get_status");
    render();
  } catch (e) {
    console.error(e);
  }
}

$("modes").addEventListener("click", async (e) => {
  const b = e.target.closest("button[data-mode]");
  if (!b) return;
  status = b.dataset.mode === "paused"
    ? await invoke("pause_for", { secs: null })
    : await invoke("set_mode", { mode: { mode: b.dataset.mode } });
  render();
});
$("dash").addEventListener("click", () => invoke("show_dashboard", { tab: "jobs" }));
$("settings").addEventListener("click", () => invoke("show_dashboard", { tab: "settings" }));
listen("refresh", poll);

poll();
setInterval(() => {
  if (document.visibilityState === "visible") poll();
}, 1500);
