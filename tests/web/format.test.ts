import { describe, expect, test } from "bun:test";
import { buildProcessTree, escHtml, filterAndSortProcs, fmtKib, fmtMib, fmtUptime } from "../../web/src/format.ts";
import type { ProcessInfo } from "../../web/src/types.ts";

describe("format helpers", () => {
  test("fmtKib scales K / M / G cleanly", () => {
    expect(fmtKib(0)).toBe("0M");
    expect(fmtKib(512)).toBe("512K");
    expect(fmtKib(24 * 1024)).toBe("24.0M");
    expect(fmtKib(256 * 1024)).toBe("256M");
    expect(fmtKib(2.5 * 1024 * 1024)).toBe("2.5G");
  });

  test("fmtMib formats GPU VRAM", () => {
    expect(fmtMib(0)).toBe("-");
    expect(fmtMib(512)).toBe("512M");
    expect(fmtMib(4096)).toBe("4.0G");
  });

  test("fmtUptime formats days/hours/minutes", () => {
    expect(fmtUptime(125)).toBe("2m");
    expect(fmtUptime(3660)).toBe("1h 01m");
    expect(fmtUptime(90060)).toBe("1d 01h01m");
  });

  test("escHtml escapes dangerous chars", () => {
    expect(escHtml(`<script>"&"</script>`)).toBe("&lt;script&gt;&quot;&amp;&quot;&lt;/script&gt;");
  });

  test("filterAndSortProcs filters by group & query and sorts by mem/cpu/gpu", () => {
    const procs: ProcessInfo[] = [
      { pid: 10, ppid: 1, user: "alice", comm: "python3", cmdline: "python3 train.py", cwd: "/work/train", state: "R", threads: 4, rss_kib: 500_000, swap_kib: 0, mem_pct: 5, cpu_pct: 12, gpu_mem_mib: 8000, gpu_kind: "C", gpu_devs: "G0" },
      { pid: 20, ppid: 1, user: "bob", comm: "chrome", cmdline: "chrome --gpu", cwd: "/home/bob", state: "S", threads: 8, rss_kib: 1_200_000, swap_kib: 0, mem_pct: 12, cpu_pct: 5, gpu_mem_mib: 200, gpu_kind: "C+G", gpu_devs: "G0" },
      { pid: 30, ppid: 20, user: "alice", comm: "rustc", cmdline: "rustc main.rs", cwd: "/work/ncue", state: "R", threads: 16, rss_kib: 400_000, swap_kib: 0, mem_pct: 4, cpu_pct: 180, gpu_mem_mib: 0, gpu_kind: "", gpu_devs: "" },
    ];

    expect(filterAndSortProcs(procs, "", null, "mem").map((p) => p.pid)).toEqual([10, 20, 30]);
    expect(filterAndSortProcs(procs, "", null, "cpu").map((p) => p.pid)).toEqual([30, 10, 20]);
    expect(filterAndSortProcs(procs, "", null, "gpu").map((p) => p.pid)).toEqual([10, 20, 30]);
    expect(filterAndSortProcs(procs, "alice", null, "mem").map((p) => p.pid)).toEqual([10, 30]);
    expect(filterAndSortProcs(procs, "/work/ncue", null, "mem").map((p) => p.pid)).toEqual([30]);
    expect(filterAndSortProcs(procs, "", "chrome", "mem").map((p) => p.pid)).toEqual([20]);

    // Tree starts collapsed and rolls up child memory
    const collapsed = buildProcessTree(procs, "mem", new Set(), false, "", null);
    expect(collapsed.map((r) => r.proc.pid)).toEqual([10, 20]);
    expect(collapsed[1].hasChildren).toBe(true);
    expect(collapsed[1].descendants).toBe(1);
    expect(collapsed[1].displayRssKib).toBe(1_600_000);

    const expanded = buildProcessTree(procs, "mem", new Set([20]), false, "", null);
    expect(expanded.map((r) => r.proc.pid)).toEqual([10, 20, 30]);
    expect(expanded[2].depth).toBe(1);
  });

  test("buildProcessTree unwraps up to 8 virtual container hops (parity with src/tree.rs)", () => {
    const mk = (pid: number, ppid: number, comm: string, cmdline: string, rss_kib: number): ProcessInfo => ({
      pid,
      ppid,
      user: "alice",
      comm,
      cmdline,
      cwd: "/work",
      state: "S",
      threads: 1,
      rss_kib,
      swap_kib: 0,
      mem_pct: 1,
      cpu_pct: 1,
      gpu_mem_mib: 0,
      gpu_kind: "",
      gpu_devs: "",
    });

    // 7 virtual containers between root (100) and worker (200) -> attaches at hop 7 (< 8)
    const chain7: ProcessInfo[] = [mk(100, 1, "sshd", "sshd: alice", 20_000)];
    for (let i = 1; i <= 7; i++) {
      chain7.push(mk(100 + i, 100 + i - 1, "systemd", "/lib/systemd/systemd --user", 5_000));
    }
    chain7.push(mk(200, 107, "worker", "worker --run", 100_000));

    const collapsed7 = buildProcessTree(chain7, "mem", new Set(), false, "", null);
    expect(collapsed7.map((r) => r.proc.pid)).toEqual([100]);
    expect(collapsed7[0].hasChildren).toBe(true);
    expect(collapsed7[0].descendants).toBe(1);
    expect(collapsed7[0].displayRssKib).toBe(120_000);

    const expanded7 = buildProcessTree(chain7, "mem", new Set([100]), false, "", null);
    expect(expanded7.map((r) => [r.proc.pid, r.depth])).toEqual([[100, 0], [200, 1]]);

    // 8 virtual containers exceeds 8-hop limit -> worker stays an independent root
    const chain8 = [...chain7.slice(0, 8), mk(108, 107, "systemd", "/lib/systemd/systemd --user", 5_000), mk(200, 108, "worker", "worker --run", 100_000)];
    const collapsed8 = buildProcessTree(chain8, "mem", new Set(), false, "", null);
    expect(collapsed8.map((r) => r.proc.pid)).toEqual([200, 100]);
  });
});
