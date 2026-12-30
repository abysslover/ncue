import { existsSync, mkdirSync, readFileSync, renameSync, unlinkSync, writeFileSync } from "node:fs";
import { resolve } from "node:path";

const t0 = performance.now();
const root = resolve(import.meta.dir, "..");
const webDir = resolve(root, "web");
const distDir = resolve(webDir, "dist");
mkdirSync(distDir, { recursive: true });

function writeIfChanged(outPath: string, nextBytes: Uint8Array): boolean {
  if (existsSync(outPath)) {
    const prevBytes = readFileSync(outPath);
    if (Buffer.compare(prevBytes, nextBytes) === 0) {
      return false;
    }
  }
  const tmpPath = `${outPath}.tmp.${process.pid}`;
  try {
    writeFileSync(tmpPath, nextBytes);
    renameSync(tmpPath, outPath);
  } catch (err) {
    try {
      if (existsSync(tmpPath)) unlinkSync(tmpPath);
    } catch {
      // ignore cleanup failure
    }
    throw err;
  }
  return true;
}

const built = await Bun.build({
  entrypoints: [resolve(webDir, "src/main.ts")],
  target: "browser",
  format: "esm",
  minify: true,
  sourcemap: "none",
});

if (!built.success) {
  for (const log of built.logs) {
    console.error(log);
  }
  process.exit(1);
}

const appJs = await built.outputs[0].text();
const rawCss = readFileSync(resolve(webDir, "styles.css"), "utf8");
const minCss = rawCss
  .replace(/\/\*[\s\S]*?\*\//g, "")
  .replace(/\s+/g, " ")
  .replace(/\s*([{:;,}])\s*/g, "$1")
  .trim();

const rawHtml = readFileSync(resolve(webDir, "index.html"), "utf8");
const minHtml = rawHtml
  .replace(/<!--[\s\S]*?-->/g, "")
  .replace(/>\s+</g, "><")
  .trim();

const files: Array<[string, string]> = [
  ["index.html", minHtml],
  ["styles.css", minCss],
  ["app.js", appJs],
];

let totalGz = 0;
let updatedCount = 0;
for (const [name, content] of files) {
  const bytes = new TextEncoder().encode(content);
  const gz = Bun.gzipSync(bytes, { level: 9 });
  const outPath = resolve(distDir, `${name}.gz`);
  const changed = writeIfChanged(outPath, gz);
  if (changed) updatedCount++;
  totalGz += gz.byteLength;
  console.log(
    `${changed ? "built" : "unchanged"} web/dist/${name}.gz (${bytes.byteLength}B -> ${gz.byteLength}B gz)`,
  );
}

const elapsedMs = Math.round(performance.now() - t0);
console.log(
  `total embedded web payload: ${totalGz} bytes (${updatedCount}/${files.length} updated, ${elapsedMs}ms)`,
);
