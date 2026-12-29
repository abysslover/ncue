import { describe, expect, test } from "bun:test";
import { escHtml, filterAndSortProcs, fmtKib, fmtMib, fmtUptime } from "../../web/src/format.ts";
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
      { pid: 10, user: "alice", comm: "python3", cmdline: "python3 train.py", state: "R", threads: 4, rss_kib: 500_000, swap_kib: 0, mem_pct: 5, cpu_pct: 12, gpu_mem_mib: 8000, gpu_kind: "C", gpu_devs: "G0" },
      { pid: 20, user: "bob", comm: "chrome", cmdline: "chrome --gpu", state: "S", threads: 8, rss_kib: 1_200_000, swap_kib: 0, mem_pct: 12, cpu_pct: 5, gpu_mem_mib: 200, gpu_kind: "C+G", gpu_devs: "G0" },
      { pid: 30, user: "alice", comm: "rustc", cmdline: "rustc main.rs", state: "R", threads: 16, rss_kib: 400_000, swap_kib: 0, mem_pct: 4, cpu_pct: 180, gpu_mem_mib: 0, gpu_kind: "", gpu_devs: "" },
    ];

    expect(filterAndSortProcs(procs, "", null, "mem").map((p) => p.pid)).toEqual([20, 10, 30]);
    expect(filterAndSortProcs(procs, "", null, "cpu").map((p) => p.pid)).toEqual([30, 10, 20]);
    expect(filterAndSortProcs(procs, "", null, "gpu").map((p) => p.pid)).toEqual([10, 20, 30]);
    expect(filterAndSortProcs(procs, "alice", null, "mem").map((p) => p.pid)).toEqual([10, 30]);
    expect(filterAndSortProcs(procs, "", "chrome", "mem").map((p) => p.pid)).toEqual([20]);
  });
});
