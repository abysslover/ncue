import { readFileSync, statSync } from "node:fs";
import { resolve } from "node:path";

const root = resolve(import.meta.dir, "..");
const bin = resolve(root, "target/release/ncue");

const MAX_BIN_BYTES = 1024 * 1024; // 1 MiB
const MAX_RSS_KIB = 5 * 1024; // 5 MiB

const size = statSync(bin).size;
console.log(`release binary: ${(size / 1024).toFixed(1)} KiB (${size} bytes) [budget <= ${MAX_BIN_BYTES} bytes]`);
if (size > MAX_BIN_BYTES) {
  console.error(`FAIL: binary exceeds 1 MiB budget by ${size - MAX_BIN_BYTES} bytes`);
  process.exit(1);
}

// Launch `--web --no-open --port 0` (via ephemeral port 18792) and measure live VmRSS + /api/snapshot validity
const port = 18792 + Math.floor(Math.random() * 1000);
const proc = Bun.spawn([bin, "--web", "--no-open", "--port", String(port), "--interval", "500"], {
  stdout: "pipe",
  stderr: "pipe",
});

try {
  let health: { ok: boolean; self_rss_kib: number } | null = null;
  for (let i = 0; i < 40; i++) {
    await Bun.sleep(100);
    try {
      const res = await fetch(`http://127.0.0.1:${port}/api/health`);
      if (res.ok) {
        health = (await res.json()) as { ok: boolean; self_rss_kib: number };
        break;
      }
    } catch {
      // wait for bind
    }
  }
  if (!health?.ok) {
    throw new Error("ncue server did not become healthy");
  }

  // Exercise /api/snapshot and / several times to reflect steady-state RSS
  for (let i = 0; i < 5; i++) {
    const htmlRes = await fetch(`http://127.0.0.1:${port}/`);
    if (!htmlRes.ok) throw new Error(`GET / failed: ${htmlRes.status}`);
    const snapRes = await fetch(`http://127.0.0.1:${port}/api/snapshot`);
    const snap = (await snapRes.json()) as {
      local: { hostname: string; command_groups: unknown[]; processes: unknown[] };
      gpus: unknown[];
      nodes: unknown[];
    };
    if (!snap.local.hostname || snap.local.processes.length === 0) {
      throw new Error("snapshot missing local telemetry");
    }
    await Bun.sleep(250);
  }

  const statusText = readFileSync(`/proc/${proc.pid}/status`, "utf8");
  const rssMatch = statusText.match(/^VmRSS:\s+(\d+)\s+kB/m);
  const hwmMatch = statusText.match(/^VmHWM:\s+(\d+)\s+kB/m);
  const rssKib = rssMatch ? Number(rssMatch[1]) : 0;
  const hwmKib = hwmMatch ? Number(hwmMatch[1]) : 0;

  console.log(
    `steady-state RSS: ${(rssKib / 1024).toFixed(2)} MiB (${rssKib} KiB), peak VmHWM: ${(hwmKib / 1024).toFixed(2)} MiB (${hwmKib} KiB) [budget <= ${MAX_RSS_KIB} KiB]`,
  );

  if (rssKib === 0 || rssKib > MAX_RSS_KIB) {
    console.error(`FAIL: RSS ${rssKib} KiB exceeds 5 MiB (${MAX_RSS_KIB} KiB) budget`);
    process.exit(1);
  }
  console.log("PASS: binary size <= 1 MiB and runtime RSS <= 5 MiB");
} finally {
  proc.kill();
  await proc.exited;
}
