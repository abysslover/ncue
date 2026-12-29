import { escHtml } from "./format.ts";
import { remoteAsLocal, renderClusterView, renderLocalDashboard, renderNodeStrip, renderRemoteBanner, type UiState } from "./render.ts";
import type { DashboardSnapshot, SortKey } from "./types.ts";

const state: UiState = {
  activeTab: "local",
  sortBy: "mem",
  query: "",
  groupFilter: null,
  paused: false,
  treeMode: true,
  expandAll: false,
  expandedPids: new Set<number>(),
};

let latest: DashboardSnapshot | null = null;
let es: EventSource | null = null;

function redraw(): void {
  if (!latest) return;
  const strip = document.getElementById("nodeStrip");
  if (strip) renderNodeStrip(strip, latest, state.activeTab);

  const localEl = document.getElementById("localView")!;
  const remoteEl = document.getElementById("remoteView")!;
  const clusterEl = document.getElementById("clusterView")!;

  if (state.activeTab === "local") {
    localEl.hidden = false;
    remoteEl.hidden = true;
    clusterEl.hidden = true;
    renderLocalDashboard(latest, state);
  } else if (state.activeTab === "cluster") {
    localEl.hidden = true;
    remoteEl.hidden = true;
    clusterEl.hidden = false;
    renderClusterView(clusterEl, latest);
  } else {
    const node = latest.nodes.find((n) => n.alias === state.activeTab);
    if (!node) {
      if (state.activeTab.includes("/")) {
        // Pending newly requested ProxyJump node until next SSE tick arrives
        remoteEl.hidden = false;
        localEl.hidden = true;
        clusterEl.hidden = true;
        remoteEl.innerHTML = `<section class="card remote-head"><div><strong>SSH: ${escHtml(state.activeTab)}</strong> <span class="badge mono">probing via ProxyJump...</span></div><button class="btn small" data-tab="local">Back to Local</button></section>`;
        return;
      }
      state.activeTab = "local";
      redraw();
      return;
    }
    // Render the selected SSH node using the exact same unified dashboard layout as local
    remoteEl.hidden = false;
    localEl.hidden = false;
    clusterEl.hidden = true;
    renderRemoteBanner(remoteEl, node);
    renderLocalDashboard(latest, state, {
      local: remoteAsLocal(node),
      gpus: node.gpus,
      remote: node,
    });
  }
}

async function probeNode(alias: string): Promise<void> {
  try {
    await fetch(`/api/probe?host=${encodeURIComponent(alias)}`, { method: "POST" });
  } catch {
    // ignore transient offline/network errors
  }
}

async function probeAll(): Promise<void> {
  try {
    await fetch("/api/probe-all", { method: "POST" });
  } catch {
    // ignore transient offline/network errors
  }
}

function setLiveIndicator(mode: "live" | "paused" | "err"): void {
  const dot = document.getElementById("liveDot");
  const txt = document.getElementById("liveStateText");
  if (dot) dot.className = mode === "live" ? "dot" : `dot ${mode}`;
  if (txt) {
    txt.textContent = mode === "live" ? "LIVE" : mode === "paused" ? "PAUSED" : "RECONNECT";
    txt.className = `badge mono ${mode === "live" ? "ok" : mode === "paused" ? "warn-badge" : "err-badge"}`;
  }
}

function connectSse(): void {
  if (es) es.close();
  es = new EventSource("/events");
  es.onopen = () => {
    if (!state.paused) setLiveIndicator("live");
  };
  es.onmessage = (ev) => {
    if (state.paused) return;
    // Preserve active text selection so 1s updates never wipe PID/cmd copy drags
    const sel = window.getSelection?.();
    if (sel && sel.toString().length > 0) return;
    try {
      latest = JSON.parse(ev.data) as DashboardSnapshot;
      redraw();
    } catch {
      // ignore malformed frame
    }
  };
  es.onerror = () => {
    setLiveIndicator("err");
  };
}

function wireEvents(): void {
  // Node strip clicks
  document.addEventListener("click", (e) => {
    const target = e.target as HTMLElement | null;
    if (!target) return;

    const probeBtn = target.closest<HTMLElement>("[data-probe]");
    if (probeBtn?.dataset.probe) {
      void probeNode(probeBtn.dataset.probe);
      return;
    }

    if (target.id === "clusterProbeAll") {
      void probeAll();
      return;
    }

    const jumpRow = target.closest<HTMLElement>("[data-jump-head][data-jump-node]");
    if (jumpRow?.dataset.jumpHead && jumpRow.dataset.jumpNode) {
      const jumpAlias = `${jumpRow.dataset.jumpHead}/${jumpRow.dataset.jumpNode}`;
      state.activeTab = jumpAlias;
      state.groupFilter = null;
      state.expandedPids.clear();
      void probeNode(jumpAlias);
      redraw();
      return;
    }

    const tabBtn = target.closest<HTMLElement>("[data-tab]");
    if (tabBtn?.dataset.tab) {
      const next = tabBtn.dataset.tab;
      if (state.activeTab !== next) {
        state.activeTab = next;
        state.groupFilter = null;
        state.expandedPids.clear();
      }
      // Probe selected SSH node immediately so unified view has fresh telemetry
      if (next !== "local" && next !== "cluster") {
        void probeNode(next);
      }
      redraw();
      return;
    }

    const groupRow = target.closest<HTMLElement>("[data-group]");
    if (groupRow?.dataset.group) {
      const name = groupRow.dataset.group;
      state.groupFilter = state.groupFilter === name ? null : name;
      redraw();
      return;
    }

    const treeRow = target.closest<HTMLElement>("[data-tree-pid]");
    if (treeRow?.dataset.treePid) {
      const pid = Number(treeRow.dataset.treePid);
      if (state.expandAll) {
        state.expandAll = false;
        state.expandedPids.clear();
      } else if (state.expandedPids.has(pid)) {
        state.expandedPids.delete(pid);
      } else {
        state.expandedPids.add(pid);
      }
      redraw();
      return;
    }

    const gpuChip = target.closest<HTMLElement>("[data-pid]");
    if (gpuChip?.dataset.pid) {
      const input = document.getElementById("searchInput") as HTMLInputElement | null;
      state.query = gpuChip.dataset.pid;
      state.groupFilter = null;
      if (input) input.value = state.query;
      redraw();
    }
  });

  // Sort buttons
  const sortSeg = document.getElementById("sortSeg");
  sortSeg?.addEventListener("click", (e) => {
    const btn = (e.target as HTMLElement).closest<HTMLButtonElement>("button[data-sort]");
    if (!btn?.dataset.sort) return;
    state.sortBy = btn.dataset.sort as SortKey;
    for (const b of sortSeg.querySelectorAll("button")) {
      b.classList.toggle("active", b === btn);
    }
    redraw();
  });

  // Interval buttons
  const intervalSeg = document.getElementById("intervalSeg");
  intervalSeg?.addEventListener("click", (e) => {
    const btn = (e.target as HTMLElement).closest<HTMLButtonElement>("button[data-ms]");
    if (!btn?.dataset.ms) return;
    for (const b of intervalSeg.querySelectorAll("button")) {
      b.classList.toggle("active", b === btn);
    }
    void fetch(`/api/config?interval=${encodeURIComponent(btn.dataset.ms)}`, { method: "POST" });
  });

  // Search box
  const searchInput = document.getElementById("searchInput") as HTMLInputElement | null;
  searchInput?.addEventListener("input", () => {
    state.query = searchInput.value;
    redraw();
  });

  // Tree / Flat & Expand-All buttons
  const treeBtn = document.getElementById("treeModeBtn");
  const expBtn = document.getElementById("expandAllBtn");
  treeBtn?.addEventListener("click", () => {
    state.treeMode = !state.treeMode;
    treeBtn.textContent = state.treeMode ? "Tree" : "Flat";
    treeBtn.classList.toggle("active", state.treeMode);
    if (expBtn) expBtn.hidden = !state.treeMode;
    redraw();
  });
  expBtn?.addEventListener("click", () => {
    state.expandAll = !state.expandAll;
    if (!state.expandAll) state.expandedPids.clear();
    expBtn.textContent = state.expandAll ? "-All" : "+All";
    expBtn.classList.toggle("active", state.expandAll);
    redraw();
  });

  // Floating hover tooltip (cwd + cmdline)
  const tip = document.getElementById("hoverTip");
  document.addEventListener("mousemove", (e) => {
    if (!tip) return;
    const el = (e.target as HTMLElement | null)?.closest<HTMLElement>("[data-tip-title]");
    if (!el) {
      tip.hidden = true;
      return;
    }
    const cwd = el.dataset.tipCwd || "(permission denied or unavailable)";
    const cmd = el.dataset.tipCmd || "";
    tip.innerHTML =
      `<div class="tip-title mono">${escHtml(el.dataset.tipTitle || "")}</div>` +
      `<div class="tip-stats mono">${escHtml(el.dataset.tipStats || "")}</div>` +
      `<div class="tip-cwd mono">cwd: ${escHtml(cwd)}</div>` +
      `<div class="tip-cmd mono">cmd: ${escHtml(cmd)}</div>`;
    tip.hidden = false;
    const x = e.clientX + 16 + tip.offsetWidth > window.innerWidth - 10
      ? Math.max(10, e.clientX - tip.offsetWidth - 16)
      : e.clientX + 16;
    const y = e.clientY + 18 + tip.offsetHeight > window.innerHeight - 10
      ? Math.max(10, e.clientY - tip.offsetHeight - 14)
      : e.clientY + 18;
    tip.style.left = `${x}px`;
    tip.style.top = `${y}px`;
  });

  // Clear filter
  document.getElementById("clearFilterBtn")?.addEventListener("click", () => {
    state.query = "";
    state.groupFilter = null;
    if (searchInput) searchInput.value = "";
    redraw();
  });

  // Probe all SSH
  document.getElementById("probeAllBtn")?.addEventListener("click", () => {
    void probeAll();
    if (latest && latest.nodes.length > 0 && state.activeTab === "local") {
      state.activeTab = "cluster";
      redraw();
    }
  });

  // Pause / Resume
  const pauseBtn = document.getElementById("pauseBtn");
  pauseBtn?.addEventListener("click", () => {
    state.paused = !state.paused;
    pauseBtn.textContent = state.paused ? "Resume" : "Pause";
    pauseBtn.classList.toggle("active", state.paused);
    setLiveIndicator(state.paused ? "paused" : "live");
  });

  // Help modal toggle
  const helpModal = document.getElementById("helpModal");
  const toggleHelp = (force?: boolean) => {
    if (!helpModal) return;
    helpModal.hidden = force !== undefined ? !force : !helpModal.hidden;
  };
  document.getElementById("helpBtn")?.addEventListener("click", () => toggleHelp());
  document.getElementById("closeHelpBtn")?.addEventListener("click", () => toggleHelp(false));

  // Keyboard shortcuts & keyboard activation for accessible rows
  document.addEventListener("keydown", (e) => {
    const active = document.activeElement as HTMLElement | null;
    const inInput = active?.tagName === "INPUT" || active?.tagName === "TEXTAREA";

    if (e.key === "Escape") {
      if (helpModal && !helpModal.hidden) {
        toggleHelp(false);
        return;
      }
      if (inInput) {
        active.blur();
      }
      if (state.query || state.groupFilter) {
        state.query = "";
        state.groupFilter = null;
        if (searchInput) searchInput.value = "";
        redraw();
      }
      return;
    }

    if ((e.key === "Enter" || e.key === " ") && !inInput && active?.matches("[data-group], [data-tree-pid], [data-jump-head]")) {
      e.preventDefault();
      active.click();
      return;
    }

    if (inInput) return;

    if (e.key === "/") {
      e.preventDefault();
      searchInput?.focus();
    } else if (e.key === "?" || e.key === "h") {
      e.preventDefault();
      toggleHelp();
    } else if (e.key === " ") {
      e.preventDefault();
      pauseBtn?.click();
    } else if (e.key === "t") {
      treeBtn?.click();
    } else if (e.key === "e") {
      expBtn?.click();
    }
  });
}

wireEvents();
// Initial immediate fetch while SSE connects
void fetch("/api/snapshot")
  .then((r) => r.json())
  .then((data: DashboardSnapshot) => {
    latest = data;
    redraw();
  })
  .catch(() => {});
connectSse();
// Keep actively viewed SSH node fresh every 3s
setInterval(() => {
  if (!state.paused && state.activeTab !== "local" && state.activeTab !== "cluster") {
    void probeNode(state.activeTab);
  }
}, 3000);
