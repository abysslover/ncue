import {
  copyFileSync,
  existsSync,
  mkdirSync,
  readFileSync,
  renameSync,
  statSync,
  unlinkSync,
  writeFileSync,
} from "node:fs";
import { homedir, userInfo } from "node:os";
import { resolve } from "node:path";

const totalStart = performance.now();
const root = resolve(import.meta.dir, "..");
const distDir = resolve(root, "dist");
const MAX_BIN_BYTES = 1024 * 1024; // 1 MiB budget

interface ReleaseOptions {
  fast: boolean;
  buildLinux: boolean;
  buildWin: boolean;
  sequential: boolean;
}

interface TargetBuildResult {
  name: string;
  artifactPath: string;
  sizeBytes: number;
  sha256Hex: string;
  durationMs: number;
}

function parseArgs(argv: string[]): ReleaseOptions {
  let fast = false;
  let linuxOnly = false;
  let winOnly = false;
  let sequential = false;

  for (const arg of argv) {
    if (arg === "--fast") {
      fast = true;
    } else if (arg === "--linux-only") {
      linuxOnly = true;
    } else if (arg === "--win-only") {
      winOnly = true;
    } else if (arg === "--sequential") {
      sequential = true;
    } else if (arg === "-h" || arg === "--help") {
      console.log(
        [
          "Usage: bun run scripts/release.ts [options]",
          "  --fast         Use [profile.release-fast] (thin LTO + 16 CGUs + incremental + rust-lld)",
          "  --linux-only   Build only dist/ncue-linux-x86_64",
          "  --win-only     Build only dist/ncue-windows-x86_64.exe",
          "  --sequential   Build Linux and Windows sequentially instead of in parallel",
        ].join("\n"),
      );
      process.exit(0);
    } else {
      throw new Error(`unknown argument: ${arg}`);
    }
  }

  if (linuxOnly && winOnly) {
    throw new Error("--linux-only and --win-only are mutually exclusive");
  }

  return {
    fast,
    buildLinux: !winOnly,
    buildWin: !linuxOnly,
    sequential,
  };
}

function copyFileAtomic(src: string, dst: string): void {
  const tmp = `${dst}.tmp.${process.pid}.${Math.random().toString(36).slice(2, 8)}`;
  try {
    copyFileSync(src, tmp);
    renameSync(tmp, dst);
  } catch (err) {
    try {
      if (existsSync(tmp)) unlinkSync(tmp);
    } catch {
      // ignore cleanup failure
    }
    throw err;
  }
}

function sha256(path: string): string {
  const hasher = new Bun.CryptoHasher("sha256");
  hasher.update(readFileSync(path));
  return hasher.digest("hex");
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

function resolveRustToolchain(): {
  rustupHome: string;
  cargoHome: string;
  useNightlyBuildStd: boolean;
  rustLld: string;
  gccLdDir: string;
  hasLinuxLld: boolean;
} {
  const realHome = detectRealHome();
  const rustupHome = process.env.RUSTUP_HOME || resolve(realHome, ".rustup");
  const cargoHome = process.env.CARGO_HOME || resolve(realHome, ".cargo");
  const nightlyToolchain = resolve(rustupHome, "toolchains/nightly-x86_64-unknown-linux-gnu");
  const nightlyStdSrc = resolve(nightlyToolchain, "lib/rustlib/src/rust/library/std");
  const useNightlyBuildStd =
    process.env.NCUE_STABLE_ONLY !== "1" && existsSync(nightlyStdSrc);
  const activeToolchain = useNightlyBuildStd
    ? nightlyToolchain
    : resolve(rustupHome, "toolchains/stable-x86_64-unknown-linux-gnu");
  const binDir = resolve(activeToolchain, "lib/rustlib/x86_64-unknown-linux-gnu/bin");
  const rustLld = resolve(binDir, "rust-lld");
  const gccLdDir = resolve(binDir, "gcc-ld");
  const hasLinuxLld = existsSync(resolve(gccLdDir, "ld.lld"));
  return { rustupHome, cargoHome, useNightlyBuildStd, rustLld, gccLdDir, hasLinuxLld };
}

async function runAsync(
  label: string,
  cmd: string[],
  env: Record<string, string | undefined>,
  streamDirect: boolean,
): Promise<number> {
  const t0 = performance.now();
  const proc = Bun.spawn(cmd, {
    cwd: root,
    env: { ...process.env, ...env },
    stdout: streamDirect ? "inherit" : "pipe",
    stderr: streamDirect ? "inherit" : "pipe",
  });

  if (streamDirect) {
    const exitCode = await proc.exited;
    if (exitCode !== 0) {
      throw new Error(`[${label}] command failed (${exitCode}): ${cmd.join(" ")}`);
    }
    return performance.now() - t0;
  }

  const [stdout, stderr, exitCode] = await Promise.all([
    new Response(proc.stdout).text(),
    new Response(proc.stderr).text(),
    proc.exited,
  ]);
  const elapsed = performance.now() - t0;
  if (exitCode !== 0) {
    if (stdout.trim()) console.error(`--- [${label}] stdout ---\n${stdout.trimEnd()}`);
    if (stderr.trim()) console.error(`--- [${label}] stderr ---\n${stderr.trimEnd()}`);
    throw new Error(`[${label}] command failed (${exitCode}): ${cmd.join(" ")}`);
  }
  const warningLines = stderr
    .split("\n")
    .filter((l) => l.includes("warning:") || l.includes("warning["));
  if (warningLines.length > 0) {
    console.warn(`[${label}] warnings:\n${warningLines.join("\n")}`);
  }
  return elapsed;
}

function fmtSec(ms: number): string {
  return `${(ms / 1000).toFixed(2)}s`;
}

const opts = parseArgs(process.argv.slice(2));
mkdirSync(distDir, { recursive: true });

const { rustupHome, cargoHome, useNightlyBuildStd, rustLld, gccLdDir, hasLinuxLld } =
  resolveRustToolchain();
const targetRoot = process.env.CARGO_TARGET_DIR
  ? resolve(process.env.CARGO_TARGET_DIR)
  : resolve(root, "target");

const baseEnv: Record<string, string | undefined> = {
  RUSTUP_HOME: rustupHome,
  CARGO_HOME: cargoHome,
  PATH: `${resolve(cargoHome, "bin")}:${process.env.PATH || ""}`,
};

const profileName = opts.fast ? "release-fast" : "release";
const profileArgs = opts.fast ? ["--profile", "release-fast"] : ["--release"];
const modeLabel = useNightlyBuildStd
  ? `nightly build-std + immediate-abort (${profileName})`
  : `stable (${profileName})`;

// 1) Build embedded TypeScript web UI (content-idempotent)
console.log("==> Building embedded TypeScript web UI");
const webMs = await runAsync("web", ["bun", "run", "build"], baseEnv, true);

const linuxTarget = "x86_64-unknown-linux-gnu";
const winTarget = "x86_64-pc-windows-gnu";

const nightlyCommonFlags = [
  "-Z",
  "unstable-options",
  "-C",
  "panic=immediate-abort",
  "-Z",
  "location-detail=none",
  "-Z",
  "fmt-debug=none",
];

const linuxLldFlags = hasLinuxLld
  ? ["-C", `link-arg=-B${gccLdDir}`, "-C", "link-arg=-fuse-ld=lld"]
  : [];

const runParallel = opts.buildLinux && opts.buildWin && !opts.sequential;

async function buildLinux(streamDirect: boolean): Promise<TargetBuildResult> {
  const linuxTargetDir = targetRoot;
  console.log(
    `==> Building Linux x86_64 (${modeLabel}${hasLinuxLld ? ", rust-lld" : ""})`,
  );

  const linuxRustflags = [
    ...(useNightlyBuildStd ? nightlyCommonFlags : []),
    "-C",
    "force-unwind-tables=no",
    ...linuxLldFlags,
    "-C",
    "link-arg=-Wl,--gc-sections,--as-needed",
  ].join(" ");

  const cmd = useNightlyBuildStd
    ? [
        "cargo",
        "+nightly",
        "build",
        ...profileArgs,
        "--target",
        linuxTarget,
        "-Z",
        "build-std=std,panic_abort",
        "-Z",
        "build-std-features=optimize_for_size",
      ]
    : ["cargo", "build", ...profileArgs, "--target", linuxTarget];

  const durationMs = await runAsync(
    "linux",
    cmd,
    {
      ...baseEnv,
      CARGO_TARGET_DIR: linuxTargetDir,
      CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUSTFLAGS: linuxRustflags,
    },
    streamDirect,
  );

  const linuxSrc = resolve(linuxTargetDir, linuxTarget, profileName, "ncue");
  const linuxDst = resolve(distDir, "ncue-linux-x86_64");
  copyFileAtomic(linuxSrc, linuxDst);

  // Mirror to <targetRoot>/release/ncue so budget.ts and scripts work seamlessly
  const mirrorDir = resolve(linuxTargetDir, "release");
  mkdirSync(mirrorDir, { recursive: true });
  copyFileAtomic(linuxSrc, resolve(mirrorDir, "ncue"));

  const sizeBytes = statSync(linuxDst).size;
  if (sizeBytes > MAX_BIN_BYTES) {
    throw new Error(
      `ncue-linux-x86_64 exceeds 1 MiB budget: ${sizeBytes} bytes (${(sizeBytes / 1024).toFixed(1)} KiB)`,
    );
  }
  return {
    name: "ncue-linux-x86_64",
    artifactPath: linuxDst,
    sizeBytes,
    sha256Hex: sha256(linuxDst),
    durationMs,
  };
}

async function buildWindows(streamDirect: boolean): Promise<TargetBuildResult> {
  // Use a dedicated target subdir so Windows cross-build runs concurrently with Linux without Cargo lock contention
  const winTargetDir = resolve(targetRoot, "win-cross");
  console.log(`==> Building Windows x86_64 (${modeLabel})`);

  const mingwRoot =
    process.env.NCUE_MINGW_SYSROOT ||
    resolve(detectRealHome(), ".local/share/ncue-mingw-sysroot/root");
  const mingwBin = resolve(mingwRoot, "usr/bin");
  const mingwLib = resolve(mingwRoot, "usr/x86_64-w64-mingw32/lib");
  const gccLib = resolve(mingwRoot, "usr/lib/gcc/x86_64-w64-mingw32/13-win32");

  const winLinkerFlags =
    existsSync(rustLld) && existsSync(mingwLib) && existsSync(gccLib)
      ? [
          "-C",
          "linker-flavor=ld.lld",
          "-C",
          `linker=${rustLld}`,
          "-C",
          "link-self-contained=yes",
          "-L",
          `native=${mingwLib}`,
          "-L",
          `native=${gccLib}`,
        ]
      : [];

  const winRustflags = [
    ...(useNightlyBuildStd ? nightlyCommonFlags : []),
    ...winLinkerFlags,
  ].join(" ");

  const cmd = useNightlyBuildStd
    ? [
        "cargo",
        "+nightly",
        "build",
        ...profileArgs,
        "--target",
        winTarget,
        "-Z",
        "build-std=std,panic_abort",
        "-Z",
        "build-std-features=optimize_for_size",
      ]
    : ["cargo", "build", ...profileArgs, "--target", winTarget];

  const durationMs = await runAsync(
    "windows",
    cmd,
    {
      ...baseEnv,
      CARGO_TARGET_DIR: winTargetDir,
      PATH: existsSync(mingwBin) ? `${mingwBin}:${baseEnv.PATH}` : baseEnv.PATH,
      ...(winRustflags
        ? { CARGO_TARGET_X86_64_PC_WINDOWS_GNU_RUSTFLAGS: winRustflags }
        : {}),
    },
    streamDirect,
  );

  const winSrc = resolve(winTargetDir, winTarget, profileName, "ncue.exe");
  const winDst = resolve(distDir, "ncue-windows-x86_64.exe");
  copyFileAtomic(winSrc, winDst);

  const sizeBytes = statSync(winDst).size;
  if (sizeBytes > MAX_BIN_BYTES) {
    throw new Error(
      `ncue-windows-x86_64.exe exceeds 1 MiB budget: ${sizeBytes} bytes (${(sizeBytes / 1024).toFixed(1)} KiB)`,
    );
  }
  return {
    name: "ncue-windows-x86_64.exe",
    artifactPath: winDst,
    sizeBytes,
    sha256Hex: sha256(winDst),
    durationMs,
  };
}

let linuxRes: TargetBuildResult | undefined;
let winRes: TargetBuildResult | undefined;

if (runParallel) {
  console.log("==> Running Linux + Windows builds in parallel");
  [linuxRes, winRes] = await Promise.all([buildLinux(false), buildWindows(false)]);
} else {
  if (opts.buildLinux) linuxRes = await buildLinux(true);
  if (opts.buildWin) winRes = await buildWindows(true);
}

// 4) Budget summary & SHA256SUMS.txt
const builtResults = [linuxRes, winRes].filter(
  (r): r is TargetBuildResult => r !== undefined,
);
for (const r of builtResults) {
  const kib = (r.sizeBytes / 1024).toFixed(1);
  console.log(
    `PASS  ${r.name}: ${kib} KiB (${r.sizeBytes} bytes) <= 1024 KiB  sha256=${r.sha256Hex.slice(0, 12)}...`,
  );
}

const canonicalArtifacts = [
  { name: "ncue-linux-x86_64", path: resolve(distDir, "ncue-linux-x86_64") },
  { name: "ncue-windows-x86_64.exe", path: resolve(distDir, "ncue-windows-x86_64.exe") },
];
const sums: string[] = [];
for (const a of canonicalArtifacts) {
  if (existsSync(a.path)) {
    const built = builtResults.find((r) => r.name === a.name);
    const h = built ? built.sha256Hex : sha256(a.path);
    sums.push(`${h}  ${a.name}`);
  }
}
writeFileSync(resolve(distDir, "SHA256SUMS.txt"), `${sums.join("\n")}\n`);

const totalMs = performance.now() - totalStart;
console.log(
  `\n==> Timing breakdown (profile=${profileName}, parallel=${runParallel ? "yes" : "no"}, linker=${hasLinuxLld ? "rust-lld" : "default"})`,
);
console.log(`    web     : ${fmtSec(webMs)}`);
if (linuxRes) {
  console.log(
    `    linux   : ${fmtSec(linuxRes.durationMs)}  (${(linuxRes.sizeBytes / 1024).toFixed(1)} KiB)`,
  );
}
if (winRes) {
  console.log(
    `    windows : ${fmtSec(winRes.durationMs)}  (${(winRes.sizeBytes / 1024).toFixed(1)} KiB)`,
  );
}
if (runParallel && linuxRes && winRes) {
  const seqEst = webMs + linuxRes.durationMs + winRes.durationMs;
  const saved = Math.max(0, seqEst - totalMs);
  console.log(`    total   : ${fmtSec(totalMs)}  (saved ${fmtSec(saved)} via parallel cross-build)`);
} else {
  console.log(`    total   : ${fmtSec(totalMs)}`);
}
console.log(`==> Release artifacts ready in ${distDir}`);
