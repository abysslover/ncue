import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { resolve } from "node:path";

const root = resolve(import.meta.dir, "..");
const webDir = resolve(root, "web");
const distDir = resolve(webDir, "dist");
mkdirSync(distDir, { recursive: true });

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
for (const [name, content] of files) {
  const bytes = new TextEncoder().encode(content);
  const gz = Bun.gzipSync(bytes, { level: 9 });
  writeFileSync(resolve(distDir, `${name}.gz`), gz);
  totalGz += gz.byteLength;
  console.log(`built web/dist/${name}.gz (${bytes.byteLength}B -> ${gz.byteLength}B gz)`);
}
console.log(`total embedded web payload: ${totalGz} bytes`);
