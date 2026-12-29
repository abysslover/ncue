import { readFileSync, statSync } from "node:fs";
import { resolve } from "node:path";

const root = resolve(import.meta.dir, "..");
const bin = resolve(root, "target/release/ncue");

const MAX_BIN_BYTES = 1024 * 1024; // 1 MiB
const MAX_RSS_KIB = 5 * 1024; // 5 MiB

function readRss(pid: number): { rssKib: number; hwmKib: number } {
  const statusText = readFileSync(`/proc/${pid}/status`, "utf8");
  const rssMatch = statusText.match(/^VmRSS:\s+(\d+)\s+kB/m);
  const hwmMatch = statusText.match(/^VmHWM:\s+(\d+)\s+kB/m);
  return {
    rssKib: rssMatch ? Number(rssMatch[1]) : 0,
    hwmKib: hwmMatch ? Number(hwmMatch[1]) : 0,
  };
}

// 1. Check binary size <= 1 MiB
const size = statSync(bin).size;
console.log(`release binary: ${(size / 1024).toFixed(1)} KiB (${size} bytes) [budget <= ${MAX_BIN_BYTES} bytes]`);
if (size > MAX_BIN_BYTES) {
  console.error(`FAIL: binary exceeds 1 MiB budget by ${size - MAX_BIN_BYTES} bytes`);
  process.exit(1);
}

// 2. Measure --web mode steady-state RSS
const port = 18792 + Math.floor(Math.random() * 1000);
const webProc = Bun.spawn([bin, "--web", "--fg", "--no-open", "--no-probe-ssh", "--port", String(port), "--interval", "500"], {
  stdout: "pipe",
  stderr: "pipe",
});
try {
  let ok = false;
  for (let i = 0; i < 40; i++) {
    await Bun.sleep(100);
    try {
      const res = await fetch(`http://127.0.0.1:${port}/api/health`);
      if (res.ok) {
        ok = true;
        break;
      }
    } catch {
      // wait
    }
  }
  if (!ok) throw new Error("--web server did not become healthy");
  for (let i = 0; i < 4; i++) {
    const r = await fetch(`http://127.0.0.1:${port}/api/snapshot`);
    if (!r.ok) throw new Error(`/api/snapshot failed: ${r.status}`);
    await r.json();
    await Bun.sleep(250);
  }
  const { rssKib, hwmKib } = readRss(webProc.pid);
  console.log(
    `--web RSS: ${(rssKib / 1024).toFixed(2)} MiB (${rssKib} KiB), peak VmHWM: ${(hwmKib / 1024).toFixed(2)} MiB [budget <= ${MAX_RSS_KIB} KiB]`,
  );
  if (rssKib === 0 || rssKib > MAX_RSS_KIB) {
    console.error(`FAIL: --web RSS ${rssKib} KiB exceeds 5 MiB budget`);
    process.exit(1);
  }
} finally {
  webProc.kill();
  await webProc.exited;
}

// 3. Measure native X11 GUI mode RSS (if DISPLAY is available)
if (process.env.DISPLAY) {
  const guiProc = Bun.spawn([bin, "--fg", "--interval", "500"], {
    stdout: "pipe",
    stderr: "pipe",
    env: { ...process.env },
  });
  try {
    await Bun.sleep(1500);
    const { rssKib, hwmKib } = readRss(guiProc.pid);
    console.log(
      `native X11 GUI RSS: ${(rssKib / 1024).toFixed(2)} MiB (${rssKib} KiB), peak VmHWM: ${(hwmKib / 1024).toFixed(2)} MiB [budget <= ${MAX_RSS_KIB} KiB]`,
    );
    if (rssKib === 0 || rssKib > MAX_RSS_KIB) {
      console.error(`FAIL: native X11 GUI RSS ${rssKib} KiB exceeds 5 MiB budget`);
      process.exit(1);
    }
  } finally {
    guiProc.kill();
    await guiProc.exited;
  }
}

console.log("PASS: binary size <= 1 MiB and runtime RSS <= 5 MiB");
