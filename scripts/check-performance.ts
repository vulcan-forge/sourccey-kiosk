import { readFile, readdir, stat } from "node:fs/promises";
import { resolve, relative, sep } from "node:path";
import { gzipSync } from "node:zlib";

const root = resolve(import.meta.dir, "../out");
const html = await readFile(resolve(root, "index.html"), "utf8");
const failures: string[] = [];

// Count the actual initial document's resources, not every route's chunks.
const scripts = [...html.matchAll(/<script\b[^>]*\bsrc="([^"]+)"/g)].map(
  (match) => match[1],
);
const styles = [...html.matchAll(/<link\b[^>]*>/g)]
  .map((match) => match[0])
  .filter((tag) => /\brel="stylesheet"/.test(tag))
  .map((tag) => tag.match(/\bhref="([^"]+)"/)?.[1])
  .filter((path): path is string => Boolean(path));

async function assetBytes(url: string): Promise<{ raw: number; gzip: number }> {
  if (!url.startsWith("/") || url.startsWith("//"))
    throw new Error(`Non-local startup asset: ${url}`);
  const path = resolve(root, `.${decodeURIComponent(url.split("?")[0])}`);
  if (!path.startsWith(`${root}${sep}`))
    throw new Error(`Asset escapes export: ${url}`);
  const content = await readFile(path);
  return { raw: content.byteLength, gzip: gzipSync(content).byteLength };
}

async function total(urls: string[]) {
  const sizes = await Promise.all([...new Set(urls)].map(assetBytes));
  return sizes.reduce(
    (sum, size) => ({ raw: sum.raw + size.raw, gzip: sum.gzip + size.gzip }),
    { raw: 0, gzip: 0 },
  );
}

const js = await total(scripts);
const css = await total(styles);
const documentBytes = Buffer.byteLength(html);
const budgets = {
  javascriptGzip: 200 * 1024,
  cssGzip: 12 * 1024,
  html: 32 * 1024,
};
if (!scripts.length || !styles.length)
  failures.push(
    "Initial scripts or styles were not detected; review the budget checker.",
  );
if (!html.includes("Hello, Sourccey."))
  failures.push("Home screen must be present in the initial HTML.");
if (js.gzip > budgets.javascriptGzip)
  failures.push("Initial JavaScript exceeds 200 KiB gzip.");
if (css.gzip > budgets.cssGzip)
  failures.push("Initial CSS exceeds 12 KiB gzip.");
if (documentBytes > budgets.html) failures.push("Initial HTML exceeds 32 KiB.");
if (/<(?:script|link|img)\b[^>]*(?:src|href)="(?:https?:)?\/\//i.test(html))
  failures.push("Startup assets must be local.");

async function exportedFiles(dir: string): Promise<string[]> {
  const files = await readdir(dir, { withFileTypes: true });
  const entries = await Promise.all(
    files.map(async (entry) => {
      const path = resolve(dir, entry.name);
      return entry.isDirectory() ? exportedFiles(path) : [path];
    }),
  );
  return entries.flat();
}
const files = await exportedFiles(root);
const maps = files.filter((file) => file.endsWith(".map"));
if (maps.length)
  failures.push(
    `Production source maps found: ${maps.map((file) => relative(root, file)).join(", ")}`,
  );
const bytes = (await Promise.all(files.map((file) => stat(file)))).reduce(
  (sum, entry) => sum + entry.size,
  0,
);
const kib = (size: number) => `${(size / 1024).toFixed(1)} KiB`;
console.table({
  "Initial JavaScript": {
    raw: kib(js.raw),
    gzip: kib(js.gzip),
    budget: "200 KiB gzip",
  },
  "Initial CSS": {
    raw: kib(css.raw),
    gzip: kib(css.gzip),
    budget: "12 KiB gzip",
  },
  "Initial HTML": {
    raw: kib(documentBytes),
    gzip: kib(gzipSync(html).byteLength),
    budget: "32 KiB raw",
  },
  "Entire export": { raw: kib(bytes), gzip: "—", budget: "reported only" },
});
if (failures.length) {
  console.error(failures.join("\n"));
  process.exit(1);
}
console.log(
  "Startup budgets passed. These asset sizes are not Raspberry Pi boot-time measurements.",
);
