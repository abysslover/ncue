import { escHtml } from "./format.ts";
import {
  remoteAsLocal,
  renderClusterView,
  renderLocalDashboard,
  renderNodeSpecCardHtml,
  renderNodeStrip,
  renderRemoteBanner,
  renderSlurmBand,
  type UiState,
} from "./render.ts";
import type { DashboardSnapshot, ProcViewMode, SortKey } from "./types.ts";

const state: UiState = {
  activeTab: "local",
  sortBy: "mem",
  query: "",
  groupFilter: null,
  paused: false,
  viewMode: "tree",
  expandAll: false,
  expandedPids: new Set<number>(),
};

let latest: DashboardSnapshot | null = null;
let es: EventSource | null = null;
let statusTimer: ReturnType<typeof setTimeout> | null = null;
let helpPrevFocus: HTMLElement | null = null;
let tipPinnedKey: string | null = null;
let restoringFocus = false;
let lastPointerType = "";

interface FocusKey {
  scopeId: string | null;
  selector: string;
}

function cssEsc(v: string): string {
  return typeof CSS !== "undefined" && typeof CSS.escape === "function"
    ? CSS.escape(v)
    : v.replace(/["\\]/g, "\\$&");
}

function captureFocus(): FocusKey | null {
  const el = document.activeElement as HTMLElement | null;
  if (!el || el === document.body || el === document.documentElement) return null;
  const scope = el.closest<HTMLElement>("#nodeStrip, #remoteView, #slurmBand, #localView, #clusterView");
  const scopeId = scope?.id ?? null;
  if (el.id) return { scopeId: null, selector: `#${cssEsc(el.id)}` };
  if (el.dataset.jumpHead && el.dataset.jumpNode) {
    const job = el.dataset.jobId ? `[data-job-id="${cssEsc(el.dataset.jobId)}"]` : "";
    return {
      scopeId,
      selector: `[data-jump-head="${cssEsc(el.dataset.jumpHead)}"][data-jump-node="${cssEsc(el.dataset.jumpNode)}"]${job}`,
    };
  }
  const keys: Array<[keyof DOMStringMap, string]> = [
    ["tab", "data-tab"],
    ["group", "data-group"],
    ["treePid", "data-tree-pid"],
    ["mount", "data-mount"],
    ["gpuPid", "data-gpu-pid"],
    ["pid", "data-pid"],
    ["probe", "data-probe"],
  ];
  for (const [k, attr] of keys) {
    const val = el.dataset[k];
    if (val !== undefined) return { scopeId, selector: `[${attr}="${cssEsc(val)}"]` };
  }
  return null;
}

function restoreFocus(key: FocusKey | null): void {
  if (!key) return;
  const cur = document.activeElement;
  if (cur && cur !== document.body && cur !== document.documentElement && cur.isConnected) return;
  const root: ParentNode = (key.scopeId ? document.getElementById(key.scopeId) : null) ?? document;
  const next = root.querySelector<HTMLElement>(key.selector);
  if (next && !next.closest("[hidden]")) {
    restoringFocus = true;
    try {
      next.focus({ preventScroll: true });
    } finally {
      restoringFocus = false;
    }
  }
}

function showStatus(msg: string, kind: "warn" | "err" = "warn"): void {
  const el = document.getElementById("actionStatus");
  if (!el) return;
  el.textContent = msg;
  el.className = `badge mono ${kind === "err" ? "err-badge" : "warn-badge"}`;
  el.hidden = false;
  if (statusTimer) clearTimeout(statusTimer);
  statusTimer = setTimeout(() => {
    el.hidden = true;
  }, 4000);
}

function syncIntervalUi(ms: number): void {
  const seg = document.getElementById("intervalSeg");
  if (!seg) return;
  for (const b of seg.querySelectorAll<HTMLButtonElement>("button[data-ms]")) {
    b.classList.toggle("active", Number(b.dataset.ms) === ms);
  }
}

function syncViewModeUi(): void {
  const seg = document.getElementById("viewModeSeg");
  if (seg) {
    for (const b of seg.querySelectorAll<HTMLButtonElement>("button[data-mode]")) {
      const active = b.dataset.mode === state.viewMode;
      b.classList.toggle("active", active);
      b.setAttribute("aria-pressed", active ? "true" : "false");
    }
  }
  const expBtn = document.getElementById("expandAllBtn");
  if (expBtn) expBtn.hidden = state.viewMode !== "tree";
  const sortSeg = document.getElementById("sortSeg");
  if (sortSeg) sortSeg.hidden = state.viewMode === "storage";
  const searchInput = document.getElementById("searchInput") as HTMLInputElement | null;
  if (searchInput) {
    searchInput.placeholder = state.viewMode === "storage"
      ? "Filter mount / device / fs..."
      : "Filter cmd / cwd / pid...";
  }
}

function setViewMode(mode: ProcViewMode): void {
  if (state.viewMode === mode) return;
  state.viewMode = mode;
  syncViewModeUi();
  redraw();
}

function setSort(sort: SortKey): void {
  state.sortBy = sort;
  const sortSeg = document.getElementById("sortSeg");
  if (sortSeg) {
    for (const b of sortSeg.querySelectorAll<HTMLButtonElement>("button[data-sort]")) {
      b.classList.toggle("active", b.dataset.sort === sort);
    }
  }
  redraw();
}

function redraw(): void {
  if (!latest) return;
  const focusKey = captureFocus();

  syncIntervalUi(latest.interval_ms);
  const strip = document.getElementById("nodeStrip");
  if (strip) renderNodeStrip(strip, latest, state.activeTab);

  const localEl = document.getElementById("localView")!;
  const remoteEl = document.getElementById("remoteView")!;
  const slurmEl = document.getElementById("slurmBand")!;
  const clusterEl = document.getElementById("clusterView")!;

  if (state.activeTab === "local") {
    localEl.hidden = false;
    remoteEl.hidden = true;
    slurmEl.hidden = true;
    clusterEl.hidden = true;
    renderLocalDashboard(latest, state);
  } else if (state.activeTab === "cluster") {
    localEl.hidden = true;
    remoteEl.hidden = true;
    slurmEl.hidden = true;
    clusterEl.hidden = false;
    renderClusterView(clusterEl, latest);
  } else {
    const node = latest.nodes.find((n) => n.alias === state.activeTab);
    if (!node) {
      if (state.activeTab.includes("/")) {
        // Pending newly requested ProxyJump node until next SSE tick arrives
        remoteEl.hidden = false;
        localEl.hidden = true;
        slurmEl.hidden = true;
        clusterEl.hidden = true;
        remoteEl.innerHTML = `<section class="card remote-head"><div class="remote-title"><strong>SSH: ${escHtml(state.activeTab)}</strong> <span class="badge mono">probing via ProxyJump...</span></div><button type="button" class="btn small" data-tab="local">Back to Local</button></section>`;
        restoreFocus(focusKey);
        return;
      }
      state.activeTab = "local";
      redraw();
      return;
    }
    // Render compact remote header above KPIs, KPIs at top, Slurm band below KPIs
    remoteEl.hidden = false;
    localEl.hidden = false;
    clusterEl.hidden = true;
    renderRemoteBanner(remoteEl, node);
    renderSlurmBand(slurmEl, node);
    renderLocalDashboard(latest, state, {
      local: remoteAsLocal(node),
      gpus: node.gpus,
      remote: node,
    });
  }

  restoreFocus(focusKey);
}

async function probeNode(alias: string): Promise<void> {
  try {
    const res = await fetch(`/api/probe?host=${encodeURIComponent(alias)}`, { method: "POST" });
    if (!res.ok) {
      showStatus(`Probe ${alias} failed (HTTP ${res.status})`, "err");
    }
  } catch {
    showStatus(`Probe ${alias} failed (network error)`, "err");
  }
}

async function probeAll(): Promise<void> {
  if (latest && latest.nodes.length === 0) {
    showStatus("No SSH hosts configured (~/.ssh/config)", "warn");
    return;
  }
  try {
    const res = await fetch("/api/probe-all", { method: "POST" });
    if (!res.ok) {
      showStatus(`Probe SSH failed (HTTP ${res.status})`, "err");
    }
  } catch {
    showStatus("Probe SSH failed (network error)", "err");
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
  const tip = document.getElementById("hoverTip");
  const isCoarse = () => window.matchMedia?.("(pointer: coarse)").matches ?? false;

  const hideTip = () => {
    tipPinnedKey = null;
    if (!tip) return;
    tip.hidden = true;
    tip.classList.remove("pinned");
  };

  const showTip = (el: HTMLElement, clientX?: number, clientY?: number, pinned = false) => {
    if (!tip) return;
    if (el.dataset.nodeTip) {
      if (!latest) return;
      const html = renderNodeSpecCardHtml(latest, el.dataset.nodeTip);
      if (!html) {
        tip.hidden = true;
        return;
      }
      tip.innerHTML = html;
      tip.classList.add("node-spec-tip");
    } else {
      const l1 = el.dataset.tipL1 || "cwd";
      const l2 = el.dataset.tipL2 || "cmd";
      const v1 = el.dataset.tipCwd || "(permission denied or unavailable)";
      const v2 = el.dataset.tipCmd || "";
      tip.innerHTML =
        `<div class="tip-title mono">${escHtml(el.dataset.tipTitle || "")}</div>` +
        `<div class="tip-stats mono">${escHtml(el.dataset.tipStats || "")}</div>` +
        `<div class="tip-cwd mono">${escHtml(l1)}: ${escHtml(v1)}</div>` +
        `<div class="tip-cmd mono">${escHtml(l2)}: ${escHtml(v2)}</div>`;
      tip.classList.remove("node-spec-tip");
    }
    tip.classList.toggle("pinned", pinned);
    tip.hidden = false;

    let x: number;
    let y: number;
    if (clientX !== undefined && clientY !== undefined) {
      x = clientX + 16 + tip.offsetWidth > window.innerWidth - 10
        ? Math.max(10, clientX - tip.offsetWidth - 16)
        : clientX + 16;
      y = clientY + 18 + tip.offsetHeight > window.innerHeight - 10
        ? Math.max(10, clientY - tip.offsetHeight - 14)
        : clientY + 18;
    } else {
      const r = el.getBoundingClientRect();
      x = Math.min(Math.max(10, r.left), Math.max(10, window.innerWidth - tip.offsetWidth - 10));
      y = r.bottom + 8 + tip.offsetHeight > window.innerHeight - 10
        ? Math.max(10, r.top - tip.offsetHeight - 8)
        : Math.max(10, r.bottom + 8);
    }
    tip.style.left = `${x}px`;
    tip.style.top = `${y}px`;
  };

  document.addEventListener("pointerdown", (e) => {
    lastPointerType = e.pointerType;
  });

  // Delegated click handlers
  document.addEventListener("click", (e) => {
    const target = e.target as HTMLElement | null;
    if (!target) return;
    const touchTap = isCoarse() || lastPointerType === "touch";

    if (tip && !tip.hidden && target.closest("#hoverTip")) {
      hideTip();
      return;
    }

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
      hideTip();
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
      hideTip();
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
      if (state.groupFilter && state.viewMode === "storage") {
        state.viewMode = "tree";
        syncViewModeUi();
      }
      if (touchTap) {
        tipPinnedKey = groupRow.dataset.tipTitle || "";
        showTip(groupRow, undefined, undefined, true);
      }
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
      if (touchTap) {
        tipPinnedKey = treeRow.dataset.tipTitle || "";
        showTip(treeRow, undefined, undefined, true);
      }
      redraw();
      return;
    }

    const gpuChip = target.closest<HTMLElement>("[data-pid]");
    if (gpuChip?.dataset.pid) {
      const input = document.getElementById("searchInput") as HTMLInputElement | null;
      state.query = gpuChip.dataset.pid;
      state.groupFilter = null;
      if (state.viewMode === "storage") {
        state.viewMode = "tree";
        syncViewModeUi();
      }
      if (input) input.value = state.query;
      redraw();
      return;
    }

    // Touch / coarse-pointer tap-to-toggle tooltip on rows with cwd/cmd details
    if (touchTap) {
      const tipEl = target.closest<HTMLElement>("[data-tip-title]");
      if (!tipEl) {
        hideTip();
      } else {
        const key = tipEl.dataset.tipTitle || "";
        if (tipPinnedKey === key) {
          hideTip();
        } else {
          tipPinnedKey = key;
          showTip(tipEl, undefined, undefined, true);
        }
      }
    }
  });

  // Sort buttons
  const sortSeg = document.getElementById("sortSeg");
  sortSeg?.addEventListener("click", (e) => {
    const btn = (e.target as HTMLElement).closest<HTMLButtonElement>("button[data-sort]");
    if (!btn?.dataset.sort) return;
    setSort(btn.dataset.sort as SortKey);
  });

  // Interval buttons
  const intervalSeg = document.getElementById("intervalSeg");
  intervalSeg?.addEventListener("click", (e) => {
    const btn = (e.target as HTMLElement).closest<HTMLButtonElement>("button[data-ms]");
    if (!btn?.dataset.ms) return;
    for (const b of intervalSeg.querySelectorAll("button")) {
      b.classList.toggle("active", b === btn);
    }
    void fetch(`/api/config?interval=${encodeURIComponent(btn.dataset.ms)}`, { method: "POST" })
      .then((res) => {
        if (!res.ok) showStatus(`Interval update failed (HTTP ${res.status})`, "err");
      })
      .catch(() => {
        showStatus("Interval update failed (network error)", "err");
      });
  });

  // Search box
  const searchInput = document.getElementById("searchInput") as HTMLInputElement | null;
  searchInput?.addEventListener("input", () => {
    state.query = searchInput.value;
    redraw();
  });

  // Tree / Flat / Storage mode switch & Expand-All button
  const viewModeSeg = document.getElementById("viewModeSeg");
  const expBtn = document.getElementById("expandAllBtn");
  viewModeSeg?.addEventListener("click", (e) => {
    const btn = (e.target as HTMLElement).closest<HTMLButtonElement>("button[data-mode]");
    if (!btn?.dataset.mode) return;
    hideTip();
    setViewMode(btn.dataset.mode as ProcViewMode);
  });
  expBtn?.addEventListener("click", () => {
    if (state.viewMode !== "tree") return;
    state.expandAll = !state.expandAll;
    if (!state.expandAll) state.expandedPids.clear();
    expBtn.textContent = state.expandAll ? "-All" : "+All";
    expBtn.classList.toggle("active", state.expandAll);
    redraw();
  });
  syncViewModeUi();

  // Floating hover tooltip (mouse hover + keyboard focusin/focusout)
  document.addEventListener("mousemove", (e) => {
    if (!tip || tipPinnedKey) return;
    const el = (e.target as HTMLElement | null)?.closest<HTMLElement>("[data-node-tip], [data-tip-title]");
    if (!el) {
      tip.hidden = true;
      return;
    }
    showTip(el, e.clientX, e.clientY, false);
  });

  document.addEventListener("focusin", (e) => {
    const el = (e.target as HTMLElement | null)?.closest<HTMLElement>("[data-node-tip], [data-tip-title]");
    if (el) {
      if (!restoringFocus || (tip && !tip.hidden)) showTip(el);
    } else if (!restoringFocus && !tipPinnedKey && tip) {
      tip.hidden = true;
    }
  });

  document.addEventListener("focusout", () => {
    if (!tipPinnedKey && tip) tip.hidden = true;
  });

  // Clear filter
  document.getElementById("clearFilterBtn")?.addEventListener("click", () => {
    state.query = "";
    state.groupFilter = null;
    if (searchInput) searchInput.value = "";
    redraw();
  });

  // Probe all SSH
  const probeAllBtn = document.getElementById("probeAllBtn");
  probeAllBtn?.addEventListener("click", () => {
    if (latest && latest.nodes.length === 0) {
      showStatus("No SSH hosts configured (~/.ssh/config)", "warn");
      return;
    }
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

  // Help modal toggle with focus management and backdrop close
  const helpModal = document.getElementById("helpModal");
  const closeHelpBtn = document.getElementById("closeHelpBtn");
  const toggleHelp = (force?: boolean) => {
    if (!helpModal) return;
    const willOpen = force !== undefined ? force : helpModal.hidden;
    if (willOpen === !helpModal.hidden) return;
    if (willOpen) {
      helpPrevFocus = document.activeElement as HTMLElement | null;
      helpModal.hidden = false;
      closeHelpBtn?.focus({ preventScroll: true });
    } else {
      helpModal.hidden = true;
      if (helpPrevFocus && helpPrevFocus.isConnected && !helpPrevFocus.closest("[hidden]")) {
        helpPrevFocus.focus({ preventScroll: true });
      }
      helpPrevFocus = null;
    }
  };
  document.getElementById("helpBtn")?.addEventListener("click", () => toggleHelp());
  closeHelpBtn?.addEventListener("click", () => toggleHelp(false));
  helpModal?.addEventListener("click", (e) => {
    if (e.target === helpModal) toggleHelp(false);
  });

  // Keyboard shortcuts & keyboard activation for accessible rows/chips/tabs
  document.addEventListener("keydown", (e) => {
    const active = document.activeElement as HTMLElement | null;
    const inInput = active?.tagName === "INPUT" || active?.tagName === "TEXTAREA";

    if (e.key === "Escape") {
      if (helpModal && !helpModal.hidden) {
        toggleHelp(false);
        return;
      }
      if (tip && !tip.hidden) {
        hideTip();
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

    if (
      (e.key === "Enter" || e.key === " ") &&
      !inInput &&
      active?.matches("[data-group], [data-tree-pid], [data-jump-head], [data-jump-node], [data-pid], [data-tab]")
    ) {
      e.preventDefault();
      active.click();
      return;
    }

    if ((e.key === "Enter" || e.key === " ") && active?.tagName === "BUTTON") {
      return;
    }

    if (inInput || e.ctrlKey || e.metaKey || e.altKey) return;

    const key = e.key.toLowerCase();
    if (e.key === "/") {
      e.preventDefault();
      searchInput?.focus();
    } else if (e.key === "?" || key === "h") {
      e.preventDefault();
      toggleHelp();
    } else if (e.key === " ") {
      e.preventDefault();
      pauseBtn?.click();
    } else if (key === "t") {
      hideTip();
      setViewMode(state.viewMode === "tree" ? "flat" : "tree");
    } else if (key === "d") {
      hideTip();
      setViewMode("storage");
    } else if (key === "e") {
      if (state.viewMode === "tree") expBtn?.click();
    } else if (e.key === "1") {
      if (state.activeTab !== "local") {
        state.activeTab = "local";
        state.groupFilter = null;
        state.expandedPids.clear();
        hideTip();
        redraw();
      }
    } else if (e.key === "2") {
      if (latest && latest.nodes.length > 0) {
        if (state.activeTab !== "cluster") {
          state.activeTab = "cluster";
          state.groupFilter = null;
          state.expandedPids.clear();
          hideTip();
          redraw();
        }
      } else {
        showStatus("No SSH hosts configured (~/.ssh/config)", "warn");
      }
    } else if (key === "m") {
      setSort("mem");
    } else if (key === "c") {
      setSort("cpu");
    } else if (key === "g") {
      setSort("gpu");
    } else if (key === "p") {
      setSort("pid");
    } else if (key === "s") {
      probeAllBtn?.click();
    } else if (e.key === "Backspace") {
      e.preventDefault();
      if (state.query || state.groupFilter) {
        state.query = "";
        state.groupFilter = null;
        if (searchInput) searchInput.value = "";
        redraw();
      } else if (state.activeTab !== "local") {
        const slash = state.activeTab.indexOf("/");
        if (slash > 0) {
          const head = state.activeTab.slice(0, slash);
          state.activeTab = head;
          state.groupFilter = null;
          state.expandedPids.clear();
          hideTip();
          void probeNode(head);
          redraw();
        } else {
          state.activeTab = "local";
          state.groupFilter = null;
          state.expandedPids.clear();
          hideTip();
          redraw();
        }
      }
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
