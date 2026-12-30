import { copyFileSync, existsSync, mkdirSync, readFileSync, renameSync, statSync, unlinkSync, writeFileSync } from "node:fs";
import { homedir, userInfo } from "node:os";
import { resolve } from "node:path";

const root = resolve(import.meta.dir, "..");
const distDir = resolve(root, "dist");
const MAX_BIN_BYTES = 1024 * 1024; // 1 MiB budget

function run(cmd: string[], env: Record<string, string | undefined> = {}): void {
  const proc = Bun.spawnSync(cmd, {
    cwd: root,
    env: { ...process.env, ...env },
    stdout: "inherit",
    stderr: "inherit",
  });
  if (proc.exitCode !== 0) {
    throw new Error(`command failed (${proc.exitCode}): ${cmd.join(" ")}`);
  }
}

function copyFileAtomic(src: string, dst: string): void {
  const tmp = `${dst}.tmp.${process.pid}`;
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
  const rustLld = resolve(
    activeToolchain,
    "lib/rustlib/x86_64-unknown-linux-gnu/bin/rust-lld",
  );
  return { rustupHome, cargoHome, useNightlyBuildStd, rustLld };
}

mkdirSync(distDir, { recursive: true });

const { rustupHome, cargoHome, useNightlyBuildStd, rustLld } = resolveRustToolchain();
const baseEnv = {
  RUSTUP_HOME: rustupHome,
  CARGO_HOME: cargoHome,
  PATH: `${resolve(cargoHome, "bin")}:${process.env.PATH || ""}`,
};

// 1) Build embedded TypeScript web UI
console.log("==> Building embedded TypeScript web UI");
run(["bun", "run", "build"], baseEnv);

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

// 2) Build Linux x86_64 release binary
console.log(
  `==> Building Linux x86_64 release (${useNightlyBuildStd ? "nightly build-std + immediate-abort" : "stable"})`,
);
let linuxSrc: string;
if (useNightlyBuildStd) {
  const linuxRustflags = [
    ...nightlyCommonFlags,
    "-C",
    "force-unwind-tables=no",
    "-C",
    "link-arg=-Wl,--gc-sections,--as-needed",
  ].join(" ");
  run(
    [
      "cargo",
      "+nightly",
      "build",
      "--release",
      "--target",
      linuxTarget,
      "-Z",
      "build-std=std,panic_abort",
      "-Z",
      "build-std-features=optimize_for_size",
    ],
    {
      ...baseEnv,
      CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUSTFLAGS: linuxRustflags,
    },
  );
  linuxSrc = resolve(root, `target/${linuxTarget}/release/ncue`);
  // Also copy to target/release/ncue so budget.ts and scripts work seamlessly
  mkdirSync(resolve(root, "target/release"), { recursive: true });
  copyFileAtomic(linuxSrc, resolve(root, "target/release/ncue"));
} else {
  run(["cargo", "build", "--release"], baseEnv);
  linuxSrc = resolve(root, "target/release/ncue");
}
const linuxDst = resolve(distDir, "ncue-linux-x86_64");
copyFileAtomic(linuxSrc, linuxDst);

// 3) Cross-compile Windows x86_64 release binary
console.log(
  `==> Building Windows x86_64 release (${useNightlyBuildStd ? "nightly build-std + immediate-abort" : "stable"})`,
);
const mingwRoot =
  process.env.NCUE_MINGW_SYSROOT ||
  resolve(detectRealHome(), ".local/share/ncue-mingw-sysroot/root");
const mingwBin = resolve(mingwRoot, "usr/bin");
const mingwLib = resolve(mingwRoot, "usr/x86_64-w64-mingw32/lib");
const gccLib = resolve(mingwRoot, "usr/lib/gcc/x86_64-w64-mingw32/13-win32");
const winEnv = {
  ...baseEnv,
  PATH: existsSync(mingwBin) ? `${mingwBin}:${baseEnv.PATH}` : baseEnv.PATH,
};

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

if (useNightlyBuildStd) {
  const winRustflags = [...nightlyCommonFlags, ...winLinkerFlags].join(" ");
  run(
    [
      "cargo",
      "+nightly",
      "build",
      "--release",
      "--target",
      winTarget,
      "-Z",
      "build-std=std,panic_abort",
      "-Z",
      "build-std-features=optimize_for_size",
    ],
    {
      ...winEnv,
      CARGO_TARGET_X86_64_PC_WINDOWS_GNU_RUSTFLAGS: winRustflags,
    },
  );
} else {
  run(["cargo", "build", "--release", "--target", winTarget], {
    ...winEnv,
    ...(winLinkerFlags.length > 0
      ? { CARGO_TARGET_X86_64_PC_WINDOWS_GNU_RUSTFLAGS: winLinkerFlags.join(" ") }
      : {}),
  });
}

const winSrc = resolve(root, `target/${winTarget}/release/ncue.exe`);
const winDst = resolve(distDir, "ncue-windows-x86_64.exe");
copyFileAtomic(winSrc, winDst);

// 4) Budget checks & SHA256SUMS
const artifacts = [
  { name: "ncue-linux-x86_64", path: linuxDst },
  { name: "ncue-windows-x86_64.exe", path: winDst },
];

const sums: string[] = [];
for (const a of artifacts) {
  const size = statSync(a.path).size;
  const kib = (size / 1024).toFixed(1);
  if (size > MAX_BIN_BYTES) {
    throw new Error(`${a.name} exceeds 1 MiB budget: ${size} bytes (${kib} KiB)`);
  }
  const h = sha256(a.path);
  sums.push(`${h}  ${a.name}`);
  console.log(`PASS  ${a.name}: ${kib} KiB (${size} bytes) <= 1024 KiB  sha256=${h.slice(0, 12)}...`);
}

writeFileSync(resolve(distDir, "SHA256SUMS.txt"), `${sums.join("\n")}\n`);
console.log(`==> Release artifacts ready in ${distDir}`);
