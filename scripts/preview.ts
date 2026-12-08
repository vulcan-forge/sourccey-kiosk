import { createHash } from "node:crypto";
import { resolve, sep } from "node:path";

const root = resolve(import.meta.dir, "../out");
const config = await Bun.file(
  resolve(import.meta.dir, "../src-tauri/tauri.conf.json"),
).json();
const port = Number(process.env.PORT ?? 1420);
if (!Number.isInteger(port) || port < 1 || port > 65535)
  throw new Error("PORT must be an integer between 1 and 65535.");
if (!(await Bun.file(resolve(root, "index.html")).exists()))
  throw new Error("Run bun run build before previewing the static export.");

// Tauri hashes embedded Next.js scripts when bundling. Mirror that CSP behavior
// in the browser preview so production inline bootstrap scripts are tested too.
function cspFor(html: string): string {
  const hashes = [...html.matchAll(/<script\b([^>]*)>([\s\S]*?)<\/script>/g)]
    .filter((match) => !/\bsrc=/.test(match[1]))
    .map(
      (match) =>
        `'sha256-${createHash("sha256").update(match[2]).digest("base64")}'`,
    );
  return config.app.security.csp.replace(
    "script-src 'self'",
    `script-src 'self' ${[...new Set(hashes)].join(" ")}`,
  );
}

const server = Bun.serve({
  hostname: "127.0.0.1",
  port,
  async fetch(request) {
    if (request.method !== "GET" && request.method !== "HEAD")
      return new Response(null, { status: 405 });
    let pathname: string;
    try {
      pathname = decodeURIComponent(new URL(request.url).pathname);
    } catch {
      return new Response("Bad request", { status: 400 });
    }
    const filePath = resolve(
      root,
      `.${pathname.endsWith("/") ? `${pathname}index.html` : pathname}`,
    );
    if (!filePath.startsWith(`${root}${sep}`))
      return new Response("Forbidden", { status: 403 });
    let file = Bun.file(filePath);
    let status = 200;
    if (!(await file.exists())) {
      file = Bun.file(resolve(root, "404.html"));
      status = 404;
    }
    const headers = new Headers({
      "X-Content-Type-Options": "nosniff",
      "Referrer-Policy": "no-referrer",
      "Cache-Control": pathname.startsWith("/_next/static/")
        ? "public, max-age=31536000, immutable"
        : "no-cache",
    });
    if (file.type.startsWith("text/html"))
      headers.set("Content-Security-Policy", cspFor(await file.text()));
    return new Response(request.method === "HEAD" ? null : file, {
      status,
      headers,
    });
  },
});
console.log(`Static production preview: ${server.url}`);
