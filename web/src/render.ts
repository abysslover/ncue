import { buildProcessTree, escHtml, filterAndSortProcs, filterStorage, fmtKib, fmtMib, fmtUptime, heatColor, pctLevel, storagePctLevel } from "./format.ts";
import type { DashboardSnapshot, GpuInfo, LocalSnapshot, ProcViewMode, RemoteNodeSnapshot, SortKey, StorageMount } from "./types.ts";

export interface UiState {
  activeTab: "local" | "cluster" | string;
  sortBy: SortKey;
  query: string;
  groupFilter: string | null;
  paused: boolean;
  viewMode: ProcViewMode;
  expandAll: boolean;
  expandedPids: Set<number>;
}

export function renderNodeStrip(
  container: HTMLElement,
  snap: DashboardSnapshot,
  activeTab: string,
): void {
  const localMemPct = snap.local.mem.total_kib > 0
    ? ((snap.local.mem.used_kib / snap.local.mem.total_kib) * 100).toFixed(0)
    : "0";
  const parts: string[] = [];

  parts.push(
    `<button type="button" role="tab" aria-selected="${activeTab === "local" ? "true" : "false"}" class="node-pill ${activeTab === "local" ? "active" : ""}" data-tab="local" data-node-tip="local">` +
      `<span class="st online" aria-hidden="true"></span>` +
      `<strong>${escHtml(snap.local.hostname)}</strong>` +
      `<span class="mono muted">CPU ${snap.local.cpu_total_pct.toFixed(0)}% · MEM ${localMemPct}%</span>` +
      `</button>`,
  );

  if (snap.nodes.length > 0) {
    const onlineCnt = snap.nodes.filter((n) => n.status === "online").length;
    parts.push(
      `<button type="button" role="tab" aria-selected="${activeTab === "cluster" ? "true" : "false"}" class="node-pill ${activeTab === "cluster" ? "active" : ""}" data-tab="cluster">` +
        `<strong>Cluster</strong>` +
        `<span class="mono muted">${onlineCnt}/${snap.nodes.length}</span>` +
        `</button>`,
    );
  }

  for (const n of snap.nodes) {
    const activeTag = n.active_sessions > 0
      ? `<span class="tag">SSH×${n.active_sessions}</span>`
      : n.slurm
      ? `<span class="tag">SLURM</span>`
      : "";
    const meta = n.status === "online"
      ? n.slurm
        ? `${n.slurm.nodes.length}N · ${n.slurm.running_jobs}R/${n.slurm.pending_jobs}PD`
        : `CPU ${n.cpu_pct.toFixed(0)}% · ${fmtKib(n.mem_used_kib)}`
      : n.status;
    parts.push(
      `<button type="button" role="tab" aria-selected="${activeTab === n.alias ? "true" : "false"}" class="node-pill ${activeTab === n.alias ? "active" : ""}" data-tab="${escHtml(n.alias)}" data-node-tip="${escHtml(n.alias)}">` +
        `<span class="st ${escHtml(n.status)}" aria-hidden="true"></span>` +
        `<span>${escHtml(n.alias)}</span>` +
        activeTag +
        `<span class="mono muted">${escHtml(meta)}</span>` +
        `</button>`,
    );
  }

  container.innerHTML = parts.join("");
}

export function remoteAsLocal(node: RemoteNodeSnapshot): LocalSnapshot {
  return {
    hostname: node.hostname ? `${node.alias} (${node.hostname})` : node.alias,
    kernel: node.kernel || `SSH · ${node.status}${node.latency_ms ? ` · ${node.latency_ms}ms` : ""}`,
    cpu_model: node.cpu_model,
    uptime_sec: node.uptime_sec,
    load_1: node.load_1,
    load_5: node.load_5 ?? node.load_1,
    load_15: node.load_15 ?? node.load_1,
    cpu_total_pct: node.cpu_pct,
    cpu_cores_pct: [],
    mem: {
      total_kib: node.mem_total_kib,
      used_kib: node.mem_used_kib,
      available_kib: node.mem_available_kib || Math.max(0, node.mem_total_kib - node.mem_used_kib),
      cached_kib: node.mem_cached_kib || 0,
      buffers_kib: 0,
      swap_total_kib: node.swap_total_kib || 0,
      swap_used_kib: node.swap_used_kib || 0,
    },
    proc_total: node.proc_total || node.processes.length,
    proc_running: node.proc_running || 0,
    command_groups: node.command_groups || [],
    processes: node.processes || [],
    storage: node.storage ?? [],
  };
}

export function renderLocalDashboard(
  snap: DashboardSnapshot,
  state: UiState,
  overrideHost?: { local: LocalSnapshot; gpus: GpuInfo[]; remote?: RemoteNodeSnapshot },
): void {
  const l = overrideHost ? overrideHost.local : snap.local;
  const gpus = overrideHost ? overrideHost.gpus : snap.gpus;
  const remoteOnline = overrideHost?.remote ? overrideHost.remote.status === "online" : true;
  const remoteCores = overrideHost?.remote ? Math.max(1, overrideHost.remote.cpu_count || 1) : l.cpu_cores_pct.length;

  // Header badges
  setText("hostBadge", `${l.hostname} · ${l.kernel}`);
  setText("uptimeBadge", remoteOnline ? `up ${fmtUptime(l.uptime_sec)}` : `${overrideHost?.remote?.status || "offline"}`);
  setText("selfRssBadge", `ncue ${(snap.self_rss_kib / 1024).toFixed(2)} MiB`);

  // Memory KPI
  const memPct = l.mem.total_kib > 0 ? (l.mem.used_kib / l.mem.total_kib) * 100 : 0;
  const cachePct = l.mem.total_kib > 0
    ? Math.min(100 - memPct, ((l.mem.cached_kib + l.mem.buffers_kib) / l.mem.total_kib) * 100)
    : 0;
  setText("memPct", remoteOnline ? `${memPct.toFixed(1)}%` : "--%");
  setText("memAbs", remoteOnline ? `${fmtKib(l.mem.used_kib)} / ${fmtKib(l.mem.total_kib)}` : "-- / --");
  setText("memMeta", remoteOnline ? `avail ${fmtKib(l.mem.available_kib)}` : (overrideHost?.remote?.status || "offline"));
  setText("memSwap", remoteOnline ? `Swap ${fmtKib(l.mem.swap_used_kib)} / ${fmtKib(l.mem.swap_total_kib)}` : "Swap -- / --");
  const topGroup = l.command_groups[0];
  setText("memTopHog", topGroup ? `Top: ${topGroup.name} (${fmtKib(topGroup.rss_kib)})` : "Top: --");

  const usedBar = document.getElementById("memUsedBar");
  if (usedBar) {
    usedBar.style.width = remoteOnline ? `${Math.min(100, memPct).toFixed(1)}%` : "0%";
    const lvl = pctLevel(memPct);
    usedBar.className = `bar-fill used ${lvl === "ok" ? "" : lvl}`;
  }
  const cachedBar = document.getElementById("memCachedBar");
  if (cachedBar) cachedBar.style.width = remoteOnline ? `${Math.max(0, cachePct).toFixed(1)}%` : "0%";

  // CPU KPI
  setText("cpuPct", remoteOnline ? `${l.cpu_total_pct.toFixed(1)}%` : "--%");
  setText("cpuLoad", remoteOnline ? `load ${l.load_1.toFixed(2)} ${l.load_5.toFixed(2)} ${l.load_15.toFixed(2)}` : "load --");
  setText("cpuTasks", remoteOnline ? `${l.proc_total} tasks (${l.proc_running} run)` : "waiting...");
  const coreGrid = document.getElementById("coreGrid");
  if (coreGrid) {
    if (l.cpu_cores_pct.length > 0) {
      coreGrid.innerHTML = l.cpu_cores_pct
        .map((pct, i) => {
          const h = Math.max(4, Math.min(100, pct));
          return `<div class="core-cell mono" title="CPU ${i}: ${pct.toFixed(1)}%">` +
            `<div class="core-fill" style="height:${h}%;background:${heatColor(pct)}"></div>` +
            `<span>${Math.round(pct)}</span></div>`;
        })
        .join("");
    } else if (remoteOnline) {
      const pct = Math.min(100, Math.max(0, l.cpu_total_pct));
      coreGrid.innerHTML =
        `<div class="remote-cpu-wrap">` +
        `<div class="bar-track"><div class="bar-fill" style="width:${pct.toFixed(1)}%;background:${heatColor(pct)}"></div></div>` +
        `<div class="muted mono" style="font-size:11px;margin-top:4px">Remote host total (${remoteCores} vCPU)</div>` +
        `</div>`;
    } else {
      coreGrid.innerHTML = `<div class="muted mono" style="font-size:11px">No live telemetry (host ${escHtml(overrideHost?.remote?.status || "offline")})</div>`;
    }
  }

  // GPU KPI
  const gpuList = document.getElementById("gpuList");
  if (gpus.length === 0) {
    if (!remoteOnline) {
      const st = overrideHost?.remote?.status || "offline";
      setText("gpuSummary", st);
      if (gpuList) gpuList.innerHTML = `<div class="muted mono">Host is ${escHtml(st)}</div>`;
    } else {
      setText("gpuSummary", "no GPU");
      if (gpuList) gpuList.innerHTML = `<div class="muted mono">No GPU detected</div>`;
    }
  } else {
    const totalUsed = gpus.reduce((s, g) => s + g.mem_used_mib, 0);
    const totalCap = gpus.reduce((s, g) => s + g.mem_total_mib, 0);
    setText("gpuSummary", `${gpus.length} GPU · ${fmtMib(totalUsed)} / ${fmtMib(totalCap)}`);
    if (gpuList) {
      gpuList.innerHTML = gpus
        .map((g) => {
          const vramPct = g.mem_total_mib > 0 ? (g.mem_used_mib / g.mem_total_mib) * 100 : 0;
          const chips = g.processes
            .slice(0, 6)
            .map(
              (p) =>
                `<button type="button" class="gpu-chip mono" data-pid="${p.pid}" data-gpu-pid="${g.index}:${p.pid}" title="${escHtml(p.user)} [${escHtml(p.kind)}] · click to filter PID">${p.pid}:${escHtml(p.comm)} (${fmtMib(p.mem_mib)} ${escHtml(p.kind)})</button>`,
            )
            .join("");
          const fan = g.fan_pct !== null ? `<span>FAN ${g.fan_pct}%</span>` : "";
          return `<div class="gpu-item">` +
            `<div class="gpu-top">` +
            `<span class="gpu-name">GPU${g.index} ${escHtml(g.name)}</span>` +
            `<span class="mono"><strong>${g.util_pct}%</strong> · ${g.mem_used_mib}/${g.mem_total_mib} MiB</span>` +
            `</div>` +
            `<div class="bar-track"><div class="bar-fill gpu" style="width:${Math.min(100, vramPct).toFixed(1)}%"></div></div>` +
            `<div class="gpu-stats mono">` +
            `<span>${g.temp_c}°C</span>` +
            `<span>${g.power_w.toFixed(0)}/${g.power_limit_w.toFixed(0)}W</span>` +
            `${fan}` +
            `</div>` +
            (chips ? `<div class="gpu-procs">${chips}</div>` : "") +
            `</div>`;
        })
        .join("");
    }
  }

  // Command Memory Groups (HOST | GPU split)
  const groupList = document.getElementById("groupList");
  const maxHostRss = Math.max(1, ...l.command_groups.map((g) => g.rss_kib));
  const maxGpuMib = Math.max(1, ...l.command_groups.map((g) => g.gpu_mem_mib));
  setText("groupHint", state.groupFilter ? `Filtered: ${state.groupFilter} (click to clear)` : "HOST (cyan) | GPU (purple) · click to filter");
  if (groupList) {
    groupList.innerHTML = l.command_groups
      .map((g) => {
        const hostW = g.rss_kib > 0 ? Math.max(2, (g.rss_kib / maxHostRss) * 100) : 0;
        const gpuW = g.gpu_mem_mib > 0 ? Math.max(2, (g.gpu_mem_mib / maxGpuMib) * 100) : 0;
        const sel = state.groupFilter === g.name ? "selected" : "";
        const gpuBadge = g.gpu_mem_mib > 0
          ? `<span class="gpu-val">G:${fmtMib(g.gpu_mem_mib)}${g.gpu_kind ? ` <span class="kind-pill">${escHtml(g.gpu_kind)}${g.gpu_devs ? ` ${escHtml(g.gpu_devs)}` : ""}</span>` : ""}</span>`
          : `<span class="muted">G:-</span>`;
        return `<div class="group-row ${sel}" role="button" tabindex="0" data-group="${escHtml(g.name)}" data-tip-title="${escHtml(`${g.name} (×${g.count}, top PID ${g.top_pid})`)}" data-tip-stats="${escHtml(`HOST ${fmtKib(g.rss_kib)} (${g.mem_pct.toFixed(1)}%) | GPU ${g.gpu_mem_mib > 0 ? `${fmtMib(g.gpu_mem_mib)} ${g.gpu_kind}` : "-"} | CPU ${g.cpu_pct.toFixed(1)}%`)}" data-tip-cwd="${escHtml(g.sample_cwd)}" data-tip-cmd="${escHtml(g.sample_cmd)}">` +
          `<div class="group-top">` +
          `<span class="group-name mono">${escHtml(g.name)} <span class="muted">×${g.count}</span></span>` +
          `<span class="group-meta mono"><strong class="host-val">H:${fmtKib(g.rss_kib)}</strong> <span class="muted">|</span> ${gpuBadge}</span>` +
          `</div>` +
          `<div class="split-bar">` +
          `<div class="split-half"><div class="fill-host" style="width:${hostW.toFixed(1)}%"></div></div>` +
          `<span class="split-div"></span>` +
          `<div class="split-half"><div class="fill-gpu" style="width:${gpuW.toFixed(1)}%"></div></div>` +
          `</div>` +
          `<div class="group-sample mono" title="${escHtml(g.sample_cmd)}">CPU ${g.cpu_pct.toFixed(1)}% · ${escHtml(g.sample_cmd)}</div>` +
          `</div>`;
      })
      .join("");
  }

  // Process Tree (collapsed by default), Flat Table, or Storage (df)
  const clearBtn = document.getElementById("clearFilterBtn");
  if (clearBtn) {
    clearBtn.hidden = state.viewMode === "storage"
      ? !state.query
      : !state.groupFilter && !state.query;
  }
  const procTableWrap = document.getElementById("procTableWrap");
  const storageView = document.getElementById("storageView");
  const procPanelSub = document.getElementById("procPanelSub");

  if (state.viewMode === "storage") {
    setText("procPanelTitle", "STORAGE (DF)");
    const mounts: StorageMount[] = l.storage ?? [];
    const filtered = filterStorage(mounts, state.query);
    if (procPanelSub) {
      if (!remoteOnline) {
        procPanelSub.textContent = `Host is ${overrideHost?.remote?.status || "offline"}`;
      } else if (mounts.length > 0) {
        const totalCap = mounts.reduce((s, m) => s + (m.total_kib > 0 ? m.total_kib : 0), 0);
        const totalUsed = mounts.reduce((s, m) => s + (m.used_kib > 0 ? m.used_kib : 0), 0);
        const countLabel = state.query.trim()
          ? `${filtered.length}/${mounts.length} vols`
          : `${mounts.length} ${mounts.length === 1 ? "vol" : "vols"}`;
        procPanelSub.textContent = `${countLabel} · ${fmtKib(totalUsed)} / ${fmtKib(totalCap)} · df (10s refresh)`;
      } else {
        procPanelSub.textContent = "0 vols · df (10s refresh)";
      }
      procPanelSub.hidden = false;
    }
    if (procTableWrap) procTableWrap.hidden = true;
    if (storageView) {
      storageView.hidden = false;
      renderStorageView(storageView, mounts, filtered, state.query, remoteOnline, overrideHost?.remote?.status);
    }
    return;
  }

  if (procPanelSub) procPanelSub.hidden = true;
  if (procTableWrap) procTableWrap.hidden = false;
  if (storageView) storageView.hidden = true;
  setText("procPanelTitle", state.viewMode === "tree" ? "PROCESS TREE (CLICK TO EXPAND)" : "PROCESSES (FLAT)");

  const tbody = document.getElementById("procBody");
  if (tbody) {
    const maxRss = Math.max(1, ...l.processes.map((p) => p.rss_kib));
    if (state.viewMode === "tree") {
      const rows = buildProcessTree(
        l.processes,
        state.sortBy,
        state.expandedPids,
        state.expandAll,
        state.query,
        state.groupFilter,
      );
      tbody.innerHTML = rows
        .map((r) => {
          const p = r.proc;
          const memPct = l.mem.total_kib > 0 ? (r.displayRssKib / l.mem.total_kib) * 100 : p.mem_pct;
          const rssClass = memPct >= 15 ? "hot-val" : memPct >= 5 ? "warn-val" : "";
          const cpuClass = r.displayCpuPct >= 80 ? "hot-val" : r.displayCpuPct >= 25 ? "warn-val" : "";
          const barW = Math.min(100, (r.displayRssKib / maxRss) * 100);
          const gpuCell = r.displayGpuMib > 0
            ? `${fmtMib(r.displayGpuMib)}${r.displayGpuKind ? ` <span class="kind-pill">${escHtml(r.displayGpuKind)}</span>` : ""}`
            : "-";
          const glyph = r.hasChildren ? (r.isExpanded ? "▾" : "▸") : "·";
          const indent = r.depth * 14;
          const cnt = r.hasChildren && !r.isExpanded ? `<span class="tree-cnt">+${r.descendants}</span>` : "";
          const tipTitle = `PID ${p.pid} (PPID ${p.ppid}) · ${p.comm} · ${p.user}`;
          const tipStats = `HOST ${fmtKib(p.rss_kib)} (tree ${fmtKib(r.displayRssKib)}) | GPU ${gpuCell.replace(/<[^>]+>/g, "")} | CPU ${p.cpu_pct.toFixed(1)}%`;
          return `<tr class="${r.hasChildren ? "tree-row" : ""}" ${r.hasChildren ? `tabindex="0" aria-expanded="${r.isExpanded}" data-tree-pid="${p.pid}"` : ""} data-tip-title="${escHtml(tipTitle)}" data-tip-stats="${escHtml(tipStats)}" data-tip-cwd="${escHtml(p.cwd)}" data-tip-cmd="${escHtml(p.cmdline)}">` +
            `<td class="num mono muted">${p.pid}</td>` +
            `<td class="mono muted">${escHtml(p.user)}</td>` +
            `<td class="cmd-cell"><div class="cmd-main mono" style="padding-left:${indent}px"><span class="tree-toggle">${glyph}</span>${escHtml(p.comm)}${cnt}</div></td>` +
            `<td class="num mono ${rssClass}"><div class="rss-wrap"><span>${fmtKib(r.displayRssKib)} <small class="muted">${memPct.toFixed(1)}%</small></span><div class="mini-bar"><div style="width:${barW.toFixed(1)}%"></div></div></div></td>` +
            `<td class="num mono muted">${p.swap_kib > 0 ? fmtKib(p.swap_kib) : "-"}</td>` +
            `<td class="num mono ${cpuClass}">${r.displayCpuPct.toFixed(1)}</td>` +
            `<td class="num mono ${r.displayGpuMib > 0 ? "gpu-val" : "muted"}">${gpuCell}</td>` +
            `<td class="num mono muted">${p.threads}</td>` +
            `</tr>`;
        })
        .join("");
    } else {
      const procs = filterAndSortProcs(l.processes, state.query, state.groupFilter, state.sortBy);
      tbody.innerHTML = procs
        .map((p) => {
          const rssClass = p.mem_pct >= 15 ? "hot-val" : p.mem_pct >= 5 ? "warn-val" : "";
          const cpuClass = p.cpu_pct >= 80 ? "hot-val" : p.cpu_pct >= 25 ? "warn-val" : "";
          const barW = Math.min(100, (p.rss_kib / maxRss) * 100);
          const args = p.cmdline !== p.comm ? `<div class="cmd-args mono">${escHtml(p.cmdline)}</div>` : "";
          const gpuCell = p.gpu_mem_mib > 0
            ? `${fmtMib(p.gpu_mem_mib)}${p.gpu_kind ? ` <span class="kind-pill">${escHtml(p.gpu_kind)}</span>` : ""}`
            : "-";
          const tipTitle = `PID ${p.pid} (PPID ${p.ppid}) · ${p.comm} · ${p.user}`;
          const tipStats = `HOST ${fmtKib(p.rss_kib)} (${p.mem_pct.toFixed(1)}%) | GPU ${p.gpu_mem_mib > 0 ? `${fmtMib(p.gpu_mem_mib)} ${p.gpu_kind}` : "-"} | CPU ${p.cpu_pct.toFixed(1)}%`;
          return `<tr data-tip-title="${escHtml(tipTitle)}" data-tip-stats="${escHtml(tipStats)}" data-tip-cwd="${escHtml(p.cwd)}" data-tip-cmd="${escHtml(p.cmdline)}">` +
            `<td class="num mono muted">${p.pid}</td>` +
            `<td class="mono muted">${escHtml(p.user)}</td>` +
            `<td class="cmd-cell"><div class="cmd-main mono">${escHtml(p.comm)}</div>${args}</td>` +
            `<td class="num mono ${rssClass}"><div class="rss-wrap"><span>${fmtKib(p.rss_kib)} <small class="muted">${p.mem_pct.toFixed(1)}%</small></span><div class="mini-bar"><div style="width:${barW.toFixed(1)}%"></div></div></div></td>` +
            `<td class="num mono muted">${p.swap_kib > 0 ? fmtKib(p.swap_kib) : "-"}</td>` +
            `<td class="num mono ${cpuClass}">${p.cpu_pct.toFixed(1)}</td>` +
            `<td class="num mono ${p.gpu_mem_mib > 0 ? "gpu-val" : "muted"}">${gpuCell}</td>` +
            `<td class="num mono muted">${p.threads}</td>` +
            `</tr>`;
        })
        .join("");
    }
  }
}

function firstSlurmNode(nodelist: string): string | null {
  const s = nodelist.trim();
  if (!s || s.startsWith("(") || s === "N/A") return null;
  const first = s.split(",")[0]?.trim() || "";
  const idx = first.indexOf("[");
  if (idx > 0) {
    const prefix = first.slice(0, idx);
    const inner = first.slice(idx + 1).split("]")[0] || "";
    const item = (inner.split(",")[0] || "").split("-")[0] || "";
    return item ? `${prefix}${item}` : null;
  }
  return first || null;
}

export function renderRemoteBanner(container: HTMLElement, node: RemoteNodeSnapshot): void {
  const sshCmd = node.jump_host
    ? `ssh -o BatchMode=yes -J ${node.jump_host} ${node.target} true`
    : `ssh -o BatchMode=yes ${node.alias} true`;
  const errHtml = node.error
    ? `<div class="err-box mono">Probe error: ${escHtml(node.error)}<div class="err-hint">Hint: verify passwordless SSH (<code>${escHtml(sshCmd)}</code>) or click Re-Probe.</div></div>`
    : node.status === "offline"
    ? `<div class="err-box mono">Host offline.<div class="err-hint">Hint: verify passwordless SSH (<code>${escHtml(sshCmd)}</code>) or click Re-Probe.</div></div>`
    : "";
  const viaBadge = node.jump_host
    ? ` <span class="badge mono">via ${escHtml(node.jump_host)}</span>`
    : "";
  const slurmBadge = node.slurm
    ? ` <span class="badge ok">SLURM ${node.slurm.nodes.length}N · ${node.slurm.running_jobs}R/${node.slurm.pending_jobs}PD</span>`
    : "";
  const backBtn = node.jump_host
    ? `<button type="button" class="btn small" data-tab="${escHtml(node.jump_host)}">← ${escHtml(node.jump_host)}</button>`
    : "";

  container.innerHTML =
    `<section class="card remote-head">` +
    `<div class="remote-title"><strong style="font-size:15px">SSH: ${escHtml(node.alias)}</strong>${viaBadge}` +
    `<span class="badge mono">${escHtml(node.hostname || node.target)}</span>` +
    `<span class="badge mono">${escHtml(node.status)}${node.latency_ms ? ` · ${node.latency_ms}ms` : ""}</span>` +
    (node.active_sessions > 0 ? `<span class="badge ok">SSH×${node.active_sessions} active</span>` : "") +
    `${slurmBadge}` +
    `</div>` +
    `<div style="display:flex;gap:8px;flex-wrap:wrap">` +
    `${backBtn}` +
    `<button type="button" class="btn small" data-probe="${escHtml(node.alias)}">Re-Probe</button>` +
    `<button type="button" class="btn small" data-tab="local">Back to Local</button>` +
    `</div>` +
    `</section>${errHtml}`;
}

export function renderSlurmBand(container: HTMLElement, node: RemoteNodeSnapshot): void {
  if (!node.slurm) {
    container.hidden = true;
    container.innerHTML = "";
    return;
  }
  const sl = node.slurm;
  const nodeRows = sl.nodes
    .map((sn) => {
      const stUp = sn.state.toUpperCase();
      const stCls = stUp.includes("DOWN") || stUp.includes("DRAIN") || stUp.includes("FAIL")
        ? "hot-val"
        : stUp.includes("MIX") || stUp.includes("RESV")
        ? "warn-val"
        : stUp.includes("ALLOC")
        ? "gpu-val"
        : "";
      const gpuCell = sn.gpu_total > 0 ? `${sn.gpu_used}/${sn.gpu_total}` : "-";
      const sshTag = sn.ssh_ok ? ` <span class="badge ok">SSH</span>` : "";
      const tipTitle = `Slurm Node: ${sn.name} · ${sn.partitions} · ${sn.state}`;
      const tipStats = `CPU ${sn.cpu_alloc}/${sn.cpu_total} (load ${sn.cpu_load.toFixed(2)}) | MEM ${(sn.mem_alloc_mib / 1024).toFixed(1)}/${(sn.mem_total_mib / 1024).toFixed(1)}G (free ${(sn.mem_free_mib / 1024).toFixed(1)}G) | GRES ${sn.gres || "-"}`;
      return `<tr class="tree-row" tabindex="0" data-jump-head="${escHtml(node.alias)}" data-jump-node="${escHtml(sn.name)}" data-tip-title="${escHtml(tipTitle)}" data-tip-stats="${escHtml(tipStats)}" data-tip-cwd="${escHtml(`ssh -J ${node.alias} ${sn.name}`)}" data-tip-cmd="Click or press Enter to inspect live processes via ProxyJump">` +
        `<td class="mono"><strong>${escHtml(sn.name)}</strong>${sshTag}</td>` +
        `<td class="mono muted">${escHtml(sn.partitions)}</td>` +
        `<td class="mono ${stCls}">${escHtml(sn.state)}</td>` +
        `<td class="num mono">${sn.cpu_alloc}/${sn.cpu_total}</td>` +
        `<td class="num mono muted">${sn.cpu_load.toFixed(2)}</td>` +
        `<td class="num mono">${(sn.mem_alloc_mib / 1024).toFixed(1)}/${(sn.mem_total_mib / 1024).toFixed(1)}G</td>` +
        `<td class="num mono ${sn.gpu_used > 0 ? "gpu-val" : "muted"}">${gpuCell}</td>` +
        `</tr>`;
    })
    .join("");

  const jobRows = sl.jobs.length > 0
    ? sl.jobs
        .map((j) => {
          const where = j.state === "PD" ? `(${j.reason})` : j.nodelist;
          const targetNode = j.state !== "PD" ? firstSlurmNode(j.nodelist) : null;
          const jumpAttrs = targetNode
            ? ` class="tree-row" tabindex="0" data-jump-head="${escHtml(node.alias)}" data-jump-node="${escHtml(targetNode)}" data-job-id="${escHtml(j.job_id)}"`
            : "";
          const tipTitle = `Job ${j.job_id}: ${j.name} · ${j.user} · ${j.state}`;
          const tipStats = `PART ${j.partition} | CPU ${j.cpus} | MEM ${j.mem} | GPU ${j.gpus || "-"} | TIME ${j.elapsed}/${j.time_limit} | NODE ${where}`;
          return `<tr${jumpAttrs} data-tip-title="${escHtml(tipTitle)}" data-tip-stats="${escHtml(tipStats)}" data-tip-cwd="${escHtml(j.work_dir)}" data-tip-cmd="${escHtml(targetNode ? `Click or press Enter to inspect ${targetNode} via ProxyJump` : `Pending: ${j.reason}`)}">` +
            `<td class="mono muted">${escHtml(j.job_id)}</td>` +
            `<td class="mono">${escHtml(j.user)}</td>` +
            `<td class="mono muted">${escHtml(j.partition)}</td>` +
            `<td class="mono ${j.state === "PD" ? "warn-val" : ""}">${escHtml(j.state)}</td>` +
            `<td class="num mono">${escHtml(j.elapsed)}</td>` +
            `<td class="num mono">${j.cpus}</td>` +
            `<td class="num mono">${escHtml(j.mem)}</td>` +
            `<td class="num mono ${j.gpus > 0 ? "gpu-val" : "muted"}">${j.gpus || "-"}</td>` +
            `<td class="mono">${escHtml(where)}</td>` +
            `<td class="mono">${escHtml(j.name)}</td>` +
            `</tr>`;
        })
        .join("")
    : `<tr><td colspan="10" class="muted mono">(no active or pending Slurm jobs)</td></tr>`;

  container.hidden = false;
  container.innerHTML =
    `<section class="slurm-grid">` +
    `<article class="panel">` +
    `<div class="panel-head"><span>SLURM NODES (click → ProxyJump)</span>` +
    `<span class="mono muted">CPU ${sl.alloc_cpus}/${sl.total_cpus} · MEM ${(sl.alloc_mem_mib / 1024).toFixed(0)}/${(sl.total_mem_mib / 1024).toFixed(0)}G · GPU ${sl.used_gpus}/${sl.total_gpus}</span></div>` +
    `<div class="table-wrap slurm-wrap"><table><thead><tr>` +
    `<th>NODE</th><th>PART</th><th>STATE</th><th class="num">CPU</th><th class="num">LOAD</th><th class="num">MEM</th><th class="num">GPU</th>` +
    `</tr></thead><tbody>${nodeRows}</tbody></table></div></article>` +
    `<article class="panel">` +
    `<div class="panel-head"><span>SLURM JOBS (${sl.running_jobs} RUN / ${sl.pending_jobs} PEND · click → ProxyJump)</span>` +
    `<span class="mono muted">avail CPU ${sl.avail_cpus} · MEM ${(sl.avail_mem_mib / 1024).toFixed(0)}G · GPU ${sl.avail_gpus}</span></div>` +
    `<div class="table-wrap slurm-wrap"><table><thead><tr>` +
    `<th>JOBID</th><th>USER</th><th>PART</th><th>ST</th><th class="num">TIME</th><th class="num">CPU</th><th class="num">MEM</th><th class="num">G</th><th>NODE</th><th>NAME</th>` +
    `</tr></thead><tbody>${jobRows}</tbody></table></div></article>` +
    `</section>`;
}

export function renderClusterView(container: HTMLElement, snap: DashboardSnapshot): void {
  const localGpu = snap.gpus.length > 0
    ? `${snap.gpus.length}× ${fmtMib(snap.gpus.reduce((s, g) => s + g.mem_used_mib, 0))}/${fmtMib(snap.gpus.reduce((s, g) => s + g.mem_total_mib, 0))}`
    : "-";
  const localTop = snap.local.command_groups[0]
    ? `${snap.local.command_groups[0].name} (${fmtKib(snap.local.command_groups[0].rss_kib)})`
    : "-";

  const rows: string[] = [];
  rows.push(
    `<tr class="tree-row" tabindex="0" data-tab="local" data-node-tip="local">` +
      `<td><strong>${escHtml(snap.local.hostname)}</strong> <span class="badge ok">LOCAL</span></td>` +
      `<td class="mono">online</td>` +
      `<td class="num mono">0ms</td>` +
      `<td class="num mono">${snap.local.cpu_total_pct.toFixed(1)}%</td>` +
      `<td class="num mono">${fmtKib(snap.local.mem.used_kib)} / ${fmtKib(snap.local.mem.total_kib)}</td>` +
      `<td class="mono">${escHtml(localGpu)}</td>` +
      `<td class="mono">${escHtml(localTop)}</td>` +
      `<td></td>` +
      `</tr>`,
  );

  for (const n of snap.nodes) {
    const gpuStr = n.gpus.length > 0
      ? `${n.gpus.length}× ${fmtMib(n.gpus.reduce((s, g) => s + g.mem_used_mib, 0))}/${fmtMib(n.gpus.reduce((s, g) => s + g.mem_total_mib, 0))}`
      : n.slurm
      ? `SLURM ${n.slurm.nodes.length}N (${n.slurm.running_jobs}R/${n.slurm.pending_jobs}PD)`
      : "-";
    const topStr = n.top_procs[0]
      ? `${n.top_procs[0].comm} (${fmtKib(n.top_procs[0].rss_kib)})`
      : n.error || "-";
    const memStr = n.mem_total_kib > 0 ? `${fmtKib(n.mem_used_kib)} / ${fmtKib(n.mem_total_kib)}` : "-";
    rows.push(
      `<tr class="tree-row" tabindex="0" data-tab="${escHtml(n.alias)}" data-node-tip="${escHtml(n.alias)}">` +
        `<td><strong>${escHtml(n.alias)}</strong>` +
        (n.active_sessions > 0 ? ` <span class="badge ok">SSH×${n.active_sessions}</span>` : "") +
        `</td>` +
        `<td class="mono">${escHtml(n.status)}</td>` +
        `<td class="num mono muted">${n.latency_ms ? `${n.latency_ms}ms` : "-"}</td>` +
        `<td class="num mono">${n.status === "online" ? `${n.cpu_pct.toFixed(1)}%` : "-"}</td>` +
        `<td class="num mono">${memStr}</td>` +
        `<td class="mono">${escHtml(gpuStr)}</td>` +
        `<td class="mono muted">${escHtml(topStr)}</td>` +
        `<td class="num"><button type="button" class="btn small" data-probe="${escHtml(n.alias)}">Probe</button></td>` +
        `</tr>`,
    );
  }

  container.innerHTML =
    `<section class="panel"><div class="panel-head"><span>ALL NODES (LOCAL + SSH)</span>` +
    `<button type="button" class="btn small" id="clusterProbeAll">Probe All SSH Nodes</button></div>` +
    `<div class="table-wrap"><table><thead><tr>` +
    `<th>NODE</th><th>STATUS</th><th class="num">RTT</th><th class="num">CPU%</th><th class="num">MEMORY</th><th>GPU</th><th>TOP MEMORY CMD</th><th></th>` +
    `</tr></thead><tbody>${rows.join("")}</tbody></table></div></section>`;
}

function renderStorageView(
  container: HTMLElement,
  allMounts: StorageMount[],
  filtered: StorageMount[],
  query: string,
  remoteOnline: boolean,
  remoteStatus?: string,
): void {
  if (!remoteOnline) {
    const st = remoteStatus || "offline";
    container.innerHTML = `<div class="storage-empty muted mono">Host is ${escHtml(st)}</div>`;
    return;
  }
  if (allMounts.length === 0) {
    container.innerHTML = `<div class="storage-empty muted mono">No storage mounts reported</div>`;
    return;
  }
  if (filtered.length === 0) {
    container.innerHTML = `<div class="storage-empty muted mono">No mounts matching &quot;${escHtml(query.trim())}&quot;</div>`;
    return;
  }

  const head =
    `<div class="storage-head">` +
    `<span>MOUNT</span><span>FS</span><span>USAGE</span>` +
    `<span class="num">USED / TOTAL</span><span class="num">FREE</span><span>DEVICE</span>` +
    `</div>`;

  const rows = filtered
    .map((m) => {
      const pct = Number.isFinite(m.used_pct) ? Math.max(0, Math.min(100, m.used_pct)) : 0;
      const lvl = storagePctLevel(pct);
      const pctCls = lvl === "hot" ? "hot-val" : lvl === "warn" ? "warn-val" : "ok-val";
      const fsLabel = m.fs_type || "unknown";
      const srcLabel = m.source || "-";
      const tipTitle = `${m.mount} (${fsLabel})`;
      const tipStats = `Used ${fmtKib(m.used_kib)} (${pct.toFixed(1)}%) | Free ${fmtKib(m.avail_kib)} | Total ${fmtKib(m.total_kib)}`;
      const tipMount = `${m.mount} · fs ${fsLabel}`;
      return `<div class="storage-row" tabindex="0" data-mount="${escHtml(m.mount)}" data-tip-title="${escHtml(tipTitle)}" data-tip-stats="${escHtml(tipStats)}" data-tip-l1="device" data-tip-cwd="${escHtml(srcLabel)}" data-tip-l2="mount" data-tip-cmd="${escHtml(tipMount)}">` +
        `<div class="st-mount mono" title="${escHtml(m.mount)}">${escHtml(m.mount)}</div>` +
        `<div class="st-fs mono"><span class="fs-pill" title="${escHtml(fsLabel)}">${escHtml(fsLabel)}</span></div>` +
        `<div class="st-usage">` +
        `<div class="bar-track storage-bar"><div class="bar-fill ${lvl}" style="width:${pct.toFixed(1)}%"></div></div>` +
        `<span class="st-pct num mono ${pctCls}">${pct.toFixed(1)}%</span>` +
        `</div>` +
        `<div class="st-cap num mono">${fmtKib(m.used_kib)} <span class="muted">/ ${fmtKib(m.total_kib)}</span></div>` +
        `<div class="st-free num mono muted">${fmtKib(m.avail_kib)}</div>` +
        `<div class="st-dev mono muted" title="${escHtml(srcLabel)}">${escHtml(srcLabel)}</div>` +
        `</div>`;
    })
    .join("");

  container.innerHTML = `${head}<div class="storage-list">${rows}</div>`;
}

function summarizeGpuModels(gpus: GpuInfo[]): string {
  const counts: Array<{ name: string; count: number; mem: number }> = [];
  for (const g of gpus) {
    const colonIdx = g.name.indexOf(":");
    let clean = (colonIdx >= 0 ? g.name.slice(colonIdx + 1) : g.name).trim();
    clean = clean.replace(/^NVIDIA GeForce /i, "").replace(/^NVIDIA /i, "");
    const existing = counts.find((c) => c.name === clean && c.mem === g.mem_total_mib);
    if (existing) existing.count += 1;
    else counts.push({ name: clean, count: 1, mem: g.mem_total_mib });
  }
  return counts
    .map((c) => `${c.count > 1 ? `${c.count}× ` : ""}${c.name}${c.mem > 0 ? ` (${fmtMib(c.mem)})` : ""}`)
    .join(", ");
}

function renderSpecBar(
  tag: string,
  tagCls: string,
  spec: string,
  value: string,
  pct: number,
  barCls: string,
  secondaryPct = 0,
): string {
  const p1 = Math.max(0, Math.min(100, Number.isFinite(pct) ? pct : 0));
  const p2 = Math.max(0, Math.min(100 - p1, Number.isFinite(secondaryPct) ? secondaryPct : 0));
  return `<div class="ns-row">` +
    `<div class="ns-row-top mono">` +
    `<span class="ns-tag ${tagCls}">${escHtml(tag)}</span>` +
    `<span class="ns-spec">${escHtml(spec)}</span>` +
    `<span class="ns-val">${escHtml(value)}</span>` +
    `</div>` +
    `<div class="bar-track ns-bar">` +
    `<div class="bar-fill ${barCls}" style="width:${p1.toFixed(1)}%"></div>` +
    (p2 > 0 ? `<div class="bar-fill cached" style="width:${p2.toFixed(1)}%"></div>` : "") +
    `</div></div>`;
}

function renderGpuSpecsHtml(gpus: GpuInfo[]): string {
  if (gpus.length === 0) {
    return `<div class="ns-foot-line mono muted">GPU  None (CPU-only host)</div>`;
  }
  if (gpus.length <= 4) {
    return gpus
      .map((g) => {
        const pct = g.mem_total_mib > 0 ? (g.mem_used_mib / g.mem_total_mib) * 100 : 0;
        const barCls = pct >= 90 ? "hot" : pct >= 75 ? "warn" : "gpu";
        const temp = g.temp_c > 0 ? ` ${g.temp_c}°C` : "";
        const pwr = g.power_limit_w > 0
          ? ` ${g.power_w.toFixed(0)}/${g.power_limit_w.toFixed(0)}W`
          : g.power_w > 0
          ? ` ${g.power_w.toFixed(0)}W`
          : "";
        const cap = g.mem_total_mib > 0 ? ` (${fmtMib(g.mem_total_mib)})` : "";
        return renderSpecBar(
          `GPU${g.index}`,
          "gpu-val",
          `${g.name}${cap}`,
          `${fmtMib(g.mem_used_mib)}/${fmtMib(g.mem_total_mib)} · U:${g.util_pct}%${temp}${pwr}`,
          pct,
          barCls,
        );
      })
      .join("");
  }

  const totalUsed = gpus.reduce((s, g) => s + g.mem_used_mib, 0);
  const totalCap = gpus.reduce((s, g) => s + g.mem_total_mib, 0);
  const vramPct = totalCap > 0 ? (totalUsed / totalCap) * 100 : 0;
  const avgUtil = Math.round(gpus.reduce((s, g) => s + g.util_pct, 0) / gpus.length);
  const maxTemp = Math.max(...gpus.map((g) => g.temp_c || 0));
  const sumPwr = gpus.reduce((s, g) => s + (g.power_w || 0), 0);
  const barCls = vramPct >= 90 ? "hot" : vramPct >= 75 ? "warn" : "gpu";
  const summaryBar = renderSpecBar(
    "GPUS",
    "gpu-val",
    `${summarizeGpuModels(gpus)} · total ${fmtMib(totalCap)}`,
    `${fmtMib(totalUsed)}/${fmtMib(totalCap)} (${vramPct.toFixed(0)}%) · avgU:${avgUtil}% · max${maxTemp}°C · ${sumPwr.toFixed(0)}W`,
    vramPct,
    barCls,
  );
  const chips = gpus
    .slice(0, 8)
    .map((g) => {
      const gpct = g.mem_total_mib > 0 ? (g.mem_used_mib / g.mem_total_mib) * 100 : 0;
      const cls = gpct >= 90 ? "hot" : gpct >= 75 ? "warn" : "gpu";
      return `<div class="ns-gpu-chip mono">` +
        `<div class="ns-gpu-chip-lbl">#${g.index} ${g.util_pct}% ${fmtMib(g.mem_used_mib)}</div>` +
        `<div class="bar-track ns-mini-bar"><div class="bar-fill ${cls}" style="width:${Math.min(100, gpct).toFixed(1)}%"></div></div>` +
        `</div>`;
    })
    .join("");
  const extra = gpus.length > 8
    ? `<div class="ns-foot-line mono gpu-val">+${gpus.length - 8} more GPUs</div>`
    : "";
  return `${summaryBar}<div class="ns-gpu-grid">${chips}</div>${extra}`;
}

function renderDiskSummaryHtml(mounts?: StorageMount[]): string {
  if (!mounts || mounts.length === 0) return "";
  const parts = mounts
    .slice(0, 3)
    .map((m) => `${m.mount} ${m.used_pct.toFixed(0)}% (${fmtKib(m.used_kib)}/${fmtKib(m.total_kib)})`);
  const extra = mounts.length > 3 ? ` +${mounts.length - 3}` : "";
  return `<div class="ns-foot-line mono ok-val">DISK  ${escHtml(parts.join(" · "))}${extra}</div>`;
}

export function renderNodeSpecCardHtml(snap: DashboardSnapshot, nodeKey: string): string {
  if (nodeKey === "local") {
    const l = snap.local;
    const cores = Math.max(1, l.cpu_cores_pct.length);
    const cpuSpec = l.cpu_model ? `${l.cpu_model} (${cores}c)` : `${cores} cores`;
    const cpuLvl = pctLevel(l.cpu_total_pct);
    const memPct = l.mem.total_kib > 0 ? (l.mem.used_kib / l.mem.total_kib) * 100 : 0;
    const cacheKib = (l.mem.cached_kib || 0) + (l.mem.buffers_kib || 0);
    const cachePct = l.mem.total_kib > 0 ? Math.min(100 - memPct, (cacheKib / l.mem.total_kib) * 100) : 0;
    const memBarCls = memPct >= 85 ? "hot" : memPct >= 70 ? "warn" : "used";

    let body = "";
    body += renderSpecBar(
      "CPU",
      "ns-tag-cpu",
      cpuSpec,
      `${l.cpu_total_pct.toFixed(1)}% · load ${l.load_1.toFixed(2)} ${l.load_5.toFixed(2)}`,
      l.cpu_total_pct,
      cpuLvl === "ok" ? "ok" : cpuLvl,
    );
    body += renderSpecBar(
      "RAM",
      "ok-val",
      `${fmtKib(l.mem.total_kib)} total · avail ${fmtKib(l.mem.available_kib)} · cache ${fmtKib(cacheKib)}`,
      `${fmtKib(l.mem.used_kib)}/${fmtKib(l.mem.total_kib)} (${memPct.toFixed(0)}%)`,
      memPct,
      memBarCls,
      cachePct,
    );
    if (l.mem.swap_total_kib > 0) {
      const swPct = (l.mem.swap_used_kib / l.mem.swap_total_kib) * 100;
      body += renderSpecBar(
        "SWAP",
        "muted",
        `${fmtKib(l.mem.swap_total_kib)} total`,
        `${fmtKib(l.mem.swap_used_kib)}/${fmtKib(l.mem.swap_total_kib)} (${swPct.toFixed(0)}%)`,
        swPct,
        swPct >= 75 ? "warn" : "used",
      );
    }
    body += renderGpuSpecsHtml(snap.gpus);
    const disk = renderDiskSummaryHtml(l.storage);

    return `<div class="ns-card">` +
      `<div class="ns-head">` +
      `<span class="ns-title mono"><span class="st online"></span>${escHtml(l.hostname)} <span class="badge ok">LOCAL</span></span>` +
      `<span class="badge ok mono">ONLINE · up ${escHtml(fmtUptime(l.uptime_sec))}</span>` +
      `</div>` +
      `<div class="ns-meta mono">kernel ${escHtml(l.kernel)} · ${l.proc_total} tasks (${l.proc_running} run)</div>` +
      `<div class="ns-body">${body}</div>` +
      (disk ? `<div class="ns-foot">${disk}</div>` : "") +
      `</div>`;
  }

  const n = snap.nodes.find((item) => item.alias === nodeKey);
  if (!n) return "";

  const hostTitle = n.hostname && n.hostname !== n.alias
    ? `${n.alias} (${n.hostname})`
    : n.target !== n.alias
    ? `${n.alias} (${n.target})`
    : n.alias;
  const badgeCls = n.status === "online" ? "ok" : n.status === "probing" ? "warn-badge" : n.status === "offline" ? "err-badge" : "";
  const badgeTxt = n.status === "online"
    ? `ONLINE${n.latency_ms ? ` ${n.latency_ms}ms` : ""} · up ${fmtUptime(n.uptime_sec)}`
    : n.status.toUpperCase();

  const metaParts: string[] = [];
  if (n.target !== n.alias) metaParts.push(`addr ${n.target}`);
  if (n.jump_host) metaParts.push(`via ${n.jump_host}`);
  if (n.user) metaParts.push(`user ${n.user}`);
  if (n.kernel) metaParts.push(`kernel ${n.kernel}`);
  if (n.active_sessions > 0) metaParts.push(`SSH×${n.active_sessions}`);
  const metaLine = metaParts.length > 0 ? metaParts.join(" · ") : `source: ${n.source}`;

  let body = "";
  const footLines: string[] = [];

  if (n.status === "online") {
    const cores = Math.max(1, n.cpu_count || 1);
    const cpuSpec = n.cpu_model ? `${n.cpu_model} (${cores}c)` : `${cores} cores`;
    const cpuLvl = pctLevel(n.cpu_pct);
    body += renderSpecBar(
      "CPU",
      "ns-tag-cpu",
      cpuSpec,
      `${n.cpu_pct.toFixed(1)}% · load ${n.load_1.toFixed(2)} ${(n.load_5 ?? n.load_1).toFixed(2)}`,
      n.cpu_pct,
      cpuLvl === "ok" ? "ok" : cpuLvl,
    );
    if (n.mem_total_kib > 0) {
      const memPct = (n.mem_used_kib / n.mem_total_kib) * 100;
      const cachePct = Math.min(100 - memPct, ((n.mem_cached_kib || 0) / n.mem_total_kib) * 100);
      const avail = n.mem_available_kib > 0 ? n.mem_available_kib : Math.max(0, n.mem_total_kib - n.mem_used_kib);
      const memBarCls = memPct >= 85 ? "hot" : memPct >= 70 ? "warn" : "used";
      body += renderSpecBar(
        "RAM",
        "ok-val",
        `${fmtKib(n.mem_total_kib)} total · avail ${fmtKib(avail)} · cache ${fmtKib(n.mem_cached_kib || 0)}`,
        `${fmtKib(n.mem_used_kib)}/${fmtKib(n.mem_total_kib)} (${memPct.toFixed(0)}%)`,
        memPct,
        memBarCls,
        cachePct,
      );
    }
    if (n.swap_total_kib > 0) {
      const swPct = (n.swap_used_kib / n.swap_total_kib) * 100;
      body += renderSpecBar(
        "SWAP",
        "muted",
        `${fmtKib(n.swap_total_kib)} total`,
        `${fmtKib(n.swap_used_kib)}/${fmtKib(n.swap_total_kib)} (${swPct.toFixed(0)}%)`,
        swPct,
        swPct >= 75 ? "warn" : "used",
      );
    }
    body += renderGpuSpecsHtml(n.gpus);
    if (n.slurm) {
      const sl = n.slurm;
      footLines.push(
        `<div class="ns-foot-line mono ns-tag-cpu">SLURM ${sl.nodes.length}N (${sl.running_jobs}R/${sl.pending_jobs}PD) · CPU ${sl.alloc_cpus}/${sl.total_cpus} · MEM ${(sl.alloc_mem_mib / 1024).toFixed(0)}/${(sl.total_mem_mib / 1024).toFixed(0)}G · GPU ${sl.used_gpus}/${sl.total_gpus}</div>`,
      );
    }
    const disk = renderDiskSummaryHtml(n.storage);
    if (disk) footLines.push(disk);
  } else {
    if (n.error) {
      footLines.push(`<div class="ns-foot-line mono hot-val">ERROR  ${escHtml(n.error)}</div>`);
    }
    footLines.push(
      `<div class="ns-foot-line mono muted">${
        n.status === "probing"
          ? "Probing SSH host for live CPU, GPU, memory &amp; disk specs..."
          : "Not probed yet — click node to inspect live CPU, GPU, memory &amp; disk specs"
      }</div>`,
    );
  }

  return `<div class="ns-card">` +
    `<div class="ns-head">` +
    `<span class="ns-title mono"><span class="st ${escHtml(n.status)}"></span>${escHtml(hostTitle)}</span>` +
    `<span class="badge mono ${badgeCls}">${escHtml(badgeTxt)}</span>` +
    `</div>` +
    `<div class="ns-meta mono">${escHtml(metaLine)}</div>` +
    (body ? `<div class="ns-body">${body}</div>` : "") +
    (footLines.length > 0 ? `<div class="ns-foot">${footLines.join("")}</div>` : "") +
    `</div>`;
}

function setText(id: string, value: string): void {
  const el = document.getElementById(id);
  if (el && el.textContent !== value) el.textContent = value;
}
