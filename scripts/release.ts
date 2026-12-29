import { copyFileSync, existsSync, mkdirSync, readFileSync, statSync, writeFileSync } from "node:fs";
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

function sha256(path: string): string {
  const hasher = new Bun.CryptoHasher("sha256");
  hasher.update(readFileSync(path));
  return hasher.digest("hex");
}

function resolveRustToolchain(): { rustupHome: string; cargoHome: string; rustLld: string } {
  const realHome = existsSync("/home/vincent/.rustup") ? "/home/vincent" : process.env.HOME || "";
  const rustupHome = process.env.RUSTUP_HOME || resolve(realHome, ".rustup");
  const cargoHome = process.env.CARGO_HOME || resolve(realHome, ".cargo");
  const rustLld = resolve(
    rustupHome,
    "toolchains/stable-x86_64-unknown-linux-gnu/lib/rustlib/x86_64-unknown-linux-gnu/bin/rust-lld",
  );
  return { rustupHome, cargoHome, rustLld };
}

mkdirSync(distDir, { recursive: true });

const { rustupHome, cargoHome, rustLld } = resolveRustToolchain();
const baseEnv = {
  RUSTUP_HOME: rustupHome,
  CARGO_HOME: cargoHome,
  PATH: `${resolve(cargoHome, "bin")}:${process.env.PATH || ""}`,
};

// 1) Build embedded TypeScript web UI
console.log("==> Building embedded TypeScript web UI");
run(["bun", "run", "build"], baseEnv);

// 2) Build Linux x86_64 release binary
console.log("==> Building Linux x86_64 release");
run(["cargo", "build", "--release"], baseEnv);
const linuxSrc = resolve(root, "target/release/ncue");
const linuxDst = resolve(distDir, "ncue-linux-x86_64");
copyFileSync(linuxSrc, linuxDst);

// 3) Cross-compile Windows x86_64 release binary
console.log("==> Building Windows x86_64 release");
const mingwRoot =
  process.env.NCUE_MINGW_SYSROOT || "/home/vincent/.local/share/ncue-mingw-sysroot/root";
const mingwLib = resolve(mingwRoot, "usr/x86_64-w64-mingw32/lib");
const gccLib = resolve(mingwRoot, "usr/lib/gcc/x86_64-w64-mingw32/13-win32");

const winTarget = "x86_64-pc-windows-gnu";
if (existsSync(rustLld) && existsSync(mingwLib) && existsSync(gccLib)) {
  const rustflags = [
    "-C",
    "linker-flavor=ld.lld",
    `-C`,
    `linker=${rustLld}`,
    "-C",
    "link-self-contained=yes",
    "-L",
    `native=${mingwLib}`,
    "-L",
    `native=${gccLib}`,
  ].join(" ");
  run(["cargo", "build", "--release", "--target", winTarget], {
    ...baseEnv,
    CARGO_TARGET_X86_64_PC_WINDOWS_GNU_RUSTFLAGS: rustflags,
  });
} else {
  // Fallback to native system mingw-w64 gcc if installed
  run(["cargo", "build", "--release", "--target", winTarget], baseEnv);
}

const winSrc = resolve(root, `target/${winTarget}/release/ncue.exe`);
const winDst = resolve(distDir, "ncue-windows-x86_64.exe");
copyFileSync(winSrc, winDst);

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
