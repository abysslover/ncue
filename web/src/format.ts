import type { ProcessInfo, SortKey, StorageMount } from "./types.ts";

const KIB_MIB = 1024;
const KIB_GIB = 1024 * 1024;
const KIB_TIB = 1024 * 1024 * 1024;

export function fmtKib(kib: number): string {
  if (!Number.isFinite(kib) || kib <= 0) return "0M";
  if (kib >= KIB_TIB) return `${(kib / KIB_TIB).toFixed(kib >= 100 * KIB_TIB ? 0 : 1)}T`;
  if (kib >= KIB_GIB) return `${(kib / KIB_GIB).toFixed(kib >= 100 * KIB_GIB ? 0 : 1)}G`;
  if (kib >= KIB_MIB) return `${(kib / KIB_MIB).toFixed(kib >= 100 * KIB_MIB ? 0 : 1)}M`;
  return `${Math.round(kib)}K`;
}

export function fmtMib(mib: number): string {
  if (!Number.isFinite(mib) || mib <= 0) return "-";
  if (mib >= 1024) return `${(mib / 1024).toFixed(1)}G`;
  return `${Math.round(mib)}M`;
}

export function fmtUptime(sec: number): string {
  if (!Number.isFinite(sec) || sec <= 0) return "0m";
  const d = Math.floor(sec / 86400);
  const h = Math.floor((sec % 86400) / 3600);
  const m = Math.floor((sec % 3600) / 60);
  if (d > 0) return `${d}d ${String(h).padStart(2, "0")}h${String(m).padStart(2, "0")}m`;
  if (h > 0) return `${h}h ${String(m).padStart(2, "0")}m`;
  return `${m}m`;
}

export function escHtml(s: string): string {
  return s
    .replaceAll("&", "&amp;")
    .replaceAll("<", "&lt;")
    .replaceAll(">", "&gt;")
    .replaceAll('"', "&quot;");
}

export function pctLevel(pct: number): "ok" | "warn" | "hot" {
  if (pct >= 85) return "hot";
  if (pct >= 60) return "warn";
  return "ok";
}

export function storagePctLevel(pct: number): "ok" | "warn" | "hot" {
  if (pct >= 85) return "hot";
  if (pct >= 70) return "warn";
  return "ok";
}

export function filterStorage(mounts: StorageMount[], query: string): StorageMount[] {
  const q = query.trim().toLowerCase();
  if (!q) return mounts.slice();
  return mounts.filter((m) =>
    m.mount.toLowerCase().includes(q) ||
    m.source.toLowerCase().includes(q) ||
    m.fs_type.toLowerCase().includes(q)
  );
}

export function heatColor(pct: number): string {
  if (pct >= 85) return "#ef4444";
  if (pct >= 60) return "#f59e0b";
  if (pct >= 30) return "#38bdf8";
  return "#22c55e";
}

export function filterAndSortProcs(
  procs: ProcessInfo[],
  query: string,
  groupFilter: string | null,
  sortBy: SortKey,
): ProcessInfo[] {
  const q = query.trim().toLowerCase();
  const filtered = procs.filter((p) => {
    if (groupFilter && p.comm !== groupFilter) return false;
    if (!q) return true;
    return (
      p.comm.toLowerCase().includes(q) ||
      p.cmdline.toLowerCase().includes(q) ||
      p.cwd.toLowerCase().includes(q) ||
      p.user.toLowerCase().includes(q) ||
      String(p.pid).includes(q)
    );
  });

  return filtered.sort((a, b) => {
    switch (sortBy) {
      case "cpu":
        return b.cpu_pct - a.cpu_pct || b.rss_kib - a.rss_kib;
      case "gpu":
        return b.gpu_mem_mib - a.gpu_mem_mib || b.rss_kib - a.rss_kib;
      case "pid":
        return a.pid - b.pid;
      case "mem":
      default:
        return (b.rss_kib + b.gpu_mem_mib * 1024) - (a.rss_kib + a.gpu_mem_mib * 1024) || b.cpu_pct - a.cpu_pct;
    }
  });
}

export interface TreeRow {
  proc: ProcessInfo;
  depth: number;
  hasChildren: boolean;
  isExpanded: boolean;
  descendants: number;
  displayRssKib: number;
  displayGpuMib: number;
  displayGpuKind: string;
  displayCpuPct: number;
  matches: boolean;
}

function isVirtualContainer(p: ProcessInfo): boolean {
  return p.pid <= 2 || (p.comm === "systemd" && p.cmdline.includes("--user"));
}

export function buildProcessTree(
  procs: ProcessInfo[],
  sortBy: SortKey,
  expanded: Set<number>,
  expandAll: boolean,
  query: string,
  groupFilter: string | null,
): TreeRow[] {
  const byPid = new Map<number, ProcessInfo>();
  for (const p of procs) byPid.set(p.pid, p);

  const children = new Map<number, ProcessInfo[]>();
  const roots: ProcessInfo[] = [];

  for (const p of procs) {
    if (isVirtualContainer(p)) continue;
    let ppid = p.ppid;
    let attached = false;
    for (let hop = 0; hop < 8; hop++) {
      const parent = byPid.get(ppid);
      if (!parent || ppid === p.pid) break;
      if (isVirtualContainer(parent)) {
        ppid = parent.ppid;
        continue;
      }
      const list = children.get(ppid) ?? [];
      list.push(p);
      children.set(ppid, list);
      attached = true;
      break;
    }
    if (!attached) roots.push(p);
  }

  const q = query.trim().toLowerCase();
  const hasFilter = Boolean(q || groupFilter);
  const selfMatch = (p: ProcessInfo): boolean => {
    if (groupFilter && p.comm !== groupFilter) return false;
    if (!q) return true;
    return (
      p.comm.toLowerCase().includes(q) ||
      p.cmdline.toLowerCase().includes(q) ||
      p.cwd.toLowerCase().includes(q) ||
      p.user.toLowerCase().includes(q) ||
      String(p.pid).includes(q)
    );
  };

  interface SubStats {
    rss: number;
    gpu: number;
    cpu: number;
    hasC: boolean;
    hasG: boolean;
    desc: number;
    matches: boolean;
  }
  const stats = new Map<number, SubStats>();
  const visiting = new Set<number>();

  const calc = (p: ProcessInfo): SubStats => {
    const cached = stats.get(p.pid);
    if (cached) return cached;
    if (visiting.has(p.pid)) {
      return { rss: p.rss_kib, gpu: p.gpu_mem_mib, cpu: p.cpu_pct, hasC: false, hasG: false, desc: 0, matches: selfMatch(p) };
    }
    visiting.add(p.pid);
    const st: SubStats = {
      rss: p.rss_kib,
      gpu: p.gpu_mem_mib,
      cpu: p.cpu_pct,
      hasC: p.gpu_kind.includes("C"),
      hasG: p.gpu_kind.includes("G"),
      desc: 0,
      matches: selfMatch(p),
    };
    for (const k of children.get(p.pid) ?? []) {
      const ks = calc(k);
      st.rss += ks.rss;
      st.gpu += ks.gpu;
      st.cpu += ks.cpu;
      st.hasC = st.hasC || ks.hasC;
      st.hasG = st.hasG || ks.hasG;
      st.desc += 1 + ks.desc;
      st.matches = st.matches || ks.matches;
    }
    visiting.delete(p.pid);
    stats.set(p.pid, st);
    return st;
  };

  for (const p of procs) {
    if (!isVirtualContainer(p)) calc(p);
  }

  const cmp = (a: ProcessInfo, b: ProcessInfo): number => {
    const sa = stats.get(a.pid)!;
    const sb = stats.get(b.pid)!;
    switch (sortBy) {
      case "cpu":
        return sb.cpu - sa.cpu || sb.rss - sa.rss;
      case "gpu":
        return sb.gpu - sa.gpu || sb.rss - sa.rss;
      case "pid":
        return a.pid - b.pid;
      case "mem":
      default:
        return (sb.rss + sb.gpu * 1024) - (sa.rss + sa.gpu * 1024) || a.pid - b.pid;
    }
  };

  const out: TreeRow[] = [];
  const emitted = new Set<number>();
  const emit = (p: ProcessInfo, depth: number) => {
    if (emitted.has(p.pid)) return;
    emitted.add(p.pid);
    const st = stats.get(p.pid)!;
    if (hasFilter && !st.matches) return;
    const kids = (children.get(p.pid) ?? []).filter((k) => !hasFilter || stats.get(k.pid)!.matches).sort(cmp);
    const hasChildren = kids.length > 0;
    const isExpanded = hasChildren && (expandAll || hasFilter || expanded.has(p.pid));
    const collapsed = hasChildren && !isExpanded;
    const kind = collapsed
      ? st.hasC && st.hasG ? "C+G" : st.hasC ? "C" : st.hasG ? "G" : ""
      : p.gpu_kind;
    out.push({
      proc: p,
      depth,
      hasChildren,
      isExpanded,
      descendants: st.desc,
      displayRssKib: collapsed ? st.rss : p.rss_kib,
      displayGpuMib: collapsed ? st.gpu : p.gpu_mem_mib,
      displayGpuKind: kind,
      displayCpuPct: collapsed ? st.cpu : p.cpu_pct,
      matches: selfMatch(p),
    });
    if (isExpanded) {
      for (const k of kids) emit(k, depth + 1);
    }
  };

  for (const r of roots.filter((p) => !hasFilter || stats.get(p.pid)!.matches).sort(cmp)) {
    emit(r, 0);
  }
  return out;
}
