import { existsSync, readFileSync } from "node:fs";
import { homedir, userInfo } from "node:os";
import { resolve } from "node:path";

const gateStart = performance.now();
const root = resolve(import.meta.dir, "..");

interface GateOptions {
  fast: boolean;
  full: boolean;
  budget: boolean;
}

interface StepResult {
  name: string;
  ok: boolean;
  durationMs: number;
  detail: string;
  stdout: string;
  stderr: string;
}

function parseArgs(argv: string[]): GateOptions {
  let fast = false;
  let full = false;
  let budget = false;
  for (const arg of argv) {
    if (arg === "--fast") {
      fast = true;
    } else if (arg === "--full") {
      full = true;
      budget = true;
    } else if (arg === "--budget") {
      budget = true;
    } else if (arg === "-h" || arg === "--help") {
      console.log(
        [
          "Usage: bun run gate [--fast | --budget | --full]",
          "  --fast    (default) web build + typecheck + web test + cargo clippy + cargo test",
          "  --budget  include fast Linux release build + <=1 MiB / <=5 MiB RSS budget check",
          "  --full    include full parallel Linux+Windows release build + budget check",
        ].join("\n"),
      );
      process.exit(0);
    } else {
      throw new Error(`unknown argument: ${arg}`);
    }
  }
  return { fast: fast || !full, full, budget };
}

function detectRealHome(): string {
  try {
    if (typeof process.getuid === "function" && existsSync("/etc/passwd")) {
      const uid = String(process.getuid());
      for (const line of readFileSync("/etc/passwd", "utf8").split("\n")) {
        const cols = line.split(":");
        if (cols.length >= 6 && cols[2] === uid && existsSync(cols[5])) {
          return cols[5];
        }
      }
    }
    const h = userInfo().homedir;
    if (h && existsSync(h)) return h;
  } catch {
    // fallback below
  }
  return process.env.HOME || homedir() || "";
}

function buildBaseEnv(): Record<string, string | undefined> {
  const realHome = detectRealHome();
  const rustupHome = process.env.RUSTUP_HOME || resolve(realHome, ".rustup");
  const cargoHome = process.env.CARGO_HOME || resolve(realHome, ".cargo");
  return {
    RUSTUP_HOME: rustupHome,
    CARGO_HOME: cargoHome,
    PATH: `${resolve(cargoHome, "bin")}:${process.env.PATH || ""}`,
  };
}

async function runStep(
  name: string,
  cmd: string[],
  env: Record<string, string | undefined>,
  summarize?: (stdout: string, stderr: string) => string,
): Promise<StepResult> {
  const t0 = performance.now();
  const proc = Bun.spawn(cmd, {
    cwd: root,
    env: { ...process.env, ...env },
    stdout: "pipe",
    stderr: "pipe",
  });
  const [stdout, stderr, exitCode] = await Promise.all([
    new Response(proc.stdout).text(),
    new Response(proc.stderr).text(),
    proc.exited,
  ]);
  const durationMs = performance.now() - t0;
  const ok = exitCode === 0;
  const detail = ok && summarize ? summarize(stdout, stderr) : ok ? "ok" : `exit=${exitCode}`;
  return { name, ok, durationMs, detail, stdout, stderr };
}

function summarizeBunTest(stdout: string, stderr: string): string {
  const combined = `${stdout}\n${stderr}`;
  const passMatch = combined.match(/(\d+)\s+pass/);
  const failMatch = combined.match(/(\d+)\s+fail/);
  if (passMatch) {
    const pass = Number(passMatch[1]);
    const fail = failMatch ? Number(failMatch[1]) : 0;
    return `${pass} passed, ${fail} failed`;
  }
  return "ok";
}

function summarizeCargoTest(stdout: string, stderr: string): string {
  const combined = `${stdout}\n${stderr}`;
  const re = /test result:\s+\w+\.\s+(\d+)\s+passed;\s+(\d+)\s+failed;\s+(\d+)\s+ignored;/g;
  let passed = 0;
  let failed = 0;
  let ignored = 0;
  let suites = 0;
  for (const m of combined.matchAll(re)) {
    passed += Number(m[1]);
    failed += Number(m[2]);
    ignored += Number(m[3]);
    suites++;
  }
  if (suites > 0) {
    return `${passed} passed, ${failed} failed, ${ignored} ignored (${suites} suites)`;
  }
  return "ok";
}

function summarizeWebBuild(stdout: string): string {
  const m = stdout.match(/total embedded web payload:\s+(\d+)\s+bytes\s+\(([^)]+)\)/);
  return m ? `${m[1]}B gz (${m[2]})` : "ok";
}

function summarizeBudget(stdout: string): string {
  const binMatch = stdout.match(/release binary[^:]*:\s+([\d.]+)\s+KiB/);
  const rssMatch = stdout.match(/--web RSS:\s+([\d.]+)\s+MiB/);
  const parts: string[] = [];
  if (binMatch) parts.push(`bin ${binMatch[1]} KiB`);
  if (rssMatch) parts.push(`web RSS ${rssMatch[1]} MiB`);
  return parts.length > 0 ? parts.join(", ") : "ok";
}

function summarizeRelease(stdout: string): string {
  const sizes: string[] = [];
  for (const m of stdout.matchAll(/^PASS\s+(\S+):\s+([\d.]+)\s+KiB/gm)) {
    const shortName = m[1].includes("linux") ? "linux" : "win";
    sizes.push(`${shortName} ${m[2]} KiB`);
  }
  return sizes.length > 0 ? sizes.join(", ") : "ok";
}

const opts = parseArgs(process.argv.slice(2));
const baseEnv = buildBaseEnv();
const results: StepResult[] = [];

// Step 1: content-idempotent web build (ensures web/dist/*.gz exist before cargo)
const webBuild = await runStep("web-build", ["bun", "run", "build"], baseEnv, summarizeWebBuild);
results.push(webBuild);

if (webBuild.ok) {
  // Step 2: run web checks in parallel with Rust clippy -> Rust test (no Cargo lock contention)
  const [typecheckRes, webTestRes, rustSteps] = await Promise.all([
    runStep("typecheck", ["bun", "run", "typecheck"], baseEnv),
    runStep("web-test", ["bun", "run", "test"], baseEnv, summarizeBunTest),
    (async (): Promise<StepResult[]> => {
      const clippy = await runStep(
        "rust-clippy",
        ["cargo", "clippy", "--all-targets", "--", "-D", "warnings"],
        baseEnv,
        () => "0 warnings",
      );
      if (!clippy.ok) return [clippy];
      const cargoTest = await runStep(
        "rust-test",
        ["cargo", "test"],
        baseEnv,
        summarizeCargoTest,
      );
      return [clippy, cargoTest];
    })(),
  ]);
  results.push(typecheckRes, webTestRes, ...rustSteps);
}

const coreOk = results.every((r) => r.ok);

if (coreOk && opts.budget) {
  const releaseArgs = opts.full
    ? ["bun", "run", "scripts/release.ts"]
    : ["bun", "run", "scripts/release.ts", "--fast", "--linux-only"];
  const releaseLabel = opts.full ? "release-full" : "release-fast";
  const releaseRes = await runStep(releaseLabel, releaseArgs, baseEnv, summarizeRelease);
  results.push(releaseRes);

  if (releaseRes.ok) {
    const budgetArgs = opts.full
      ? ["bun", "run", "scripts/budget.ts"]
      : ["bun", "run", "scripts/budget.ts", "--fast"];
    const budgetRes = await runStep(
      "budget",
      budgetArgs,
      { ...baseEnv, DISPLAY: "" },
      summarizeBudget,
    );
    results.push(budgetRes);
  }
}

const totalMs = performance.now() - gateStart;
const modeTag = opts.full ? "full" : opts.budget ? "fast+budget" : "fast";
console.log(`\n==> ncue gate summary (mode=${modeTag})`);
for (const r of results) {
  const tag = r.ok ? "PASS" : "FAIL";
  const sec = `${(r.durationMs / 1000).toFixed(2)}s`.padStart(6);
  console.log(`  ${tag}  ${r.name.padEnd(13)} ${sec}  ${r.detail}`);
}
console.log(`  TOTAL ${"".padEnd(12)} ${`${(totalMs / 1000).toFixed(2)}s`.padStart(6)}`);

const failed = results.filter((r) => !r.ok);
if (failed.length > 0) {
  for (const f of failed) {
    console.error(`\n--- FAIL: ${f.name} ---`);
    if (f.stdout.trim()) console.error(f.stdout.trimEnd());
    if (f.stderr.trim()) console.error(f.stderr.trimEnd());
  }
  process.exit(1);
}
