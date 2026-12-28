import type { ProcessInfo, SortKey } from "./types.ts";

export function fmtKib(kib: number): string {
  if (!Number.isFinite(kib) || kib <= 0) return "0M";
  if (kib >= 1024 * 1024) return `${(kib / (1024 * 1024)).toFixed(1)}G`;
  if (kib >= 1024) return `${(kib / 1024).toFixed(kib >= 100 * 1024 ? 0 : 1)}M`;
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
        return b.rss_kib - a.rss_kib || b.cpu_pct - a.cpu_pct;
    }
  });
}
