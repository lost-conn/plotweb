import * as crypto from "crypto";
import * as fs from "fs";
import * as http from "http";
import { AddressInfo, Socket } from "net";
import * as path from "path";

/**
 * A web host in front of the test server, so that a spec can deploy to it, break it and take
 * it away: what the service worker (`plotweb-web/sw.js`) has to live with. `/api/` goes on to
 * the test server on :3000.
 */

const DIST = path.join(__dirname, "..", "..", "plotweb-web", "dist");
const TYPES: Record<string, string> = {
  ".html": "text/html",
  ".js": "text/javascript",
  ".wasm": "application/wasm",
  ".png": "image/png",
  ".webmanifest": "application/manifest+json",
};

export type Files = Map<string, Buffer>;

function distFiles(dir = DIST, under = "/"): Files {
  const out: Files = new Map();
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const at = path.join(dir, entry.name);
    if (entry.isDirectory()) for (const [k, v] of distFiles(at, `${under}${entry.name}/`)) out.set(k, v);
    else out.set(under + entry.name, fs.readFileSync(at));
  }
  return out;
}

/** The app as Trunk built it. */
export const realBuild = (): Files => distFiles();

const digest = (b: Buffer) => `sha384-${crypto.createHash("sha384").update(b).digest("base64")}`;

export interface Build {
  name: string;
  files: Files;
  js: string;
  wasm: string;
}

/**
 * A build with the page Trunk wrote, naming a small app of its own: it fetches its wasm as
 * the real one does and then says on the page which build runs (`#runs`).
 */
export function smallBuild(name: string): Build {
  const files = distFiles();
  const names = [...files.keys()];
  const oldJs = names.find((n) => /^\/plotweb-web-[0-9a-f]+\.js$/.test(n))!;
  const oldWasm = names.find((n) => n.endsWith("_bg.wasm"))!;
  const hash = crypto.createHash("sha256").update(name).digest("hex").slice(0, 16);
  const [js, wasm] = [`/plotweb-web-${hash}.js`, `/plotweb-web-${hash}_bg.wasm`];
  const code = Buffer.from(`export default async function ({ module_or_path }) {
    const answer = await fetch(module_or_path);
    const text = new TextDecoder().decode(await answer.arrayBuffer());
    if (!text.startsWith("wasm of ${name}")) throw new Error("another build's wasm");
    document.body.innerHTML = '<div id="runs">${name}</div>';
  }`);
  const binary = Buffer.from(`wasm of ${name} `.padEnd(300_000, "."));
  let html = files.get("/index.html")!.toString();
  for (const [from, to, bytes] of [[oldJs, js, code], [oldWasm, wasm, binary]] as const) {
    html = html.replace(digest(files.get(from)!), digest(bytes)).replaceAll(from, to);
    files.delete(from);
    files.set(to, bytes);
  }
  if (!html.includes(digest(code)) || !html.includes(digest(binary))) {
    throw new Error("Trunk's page does not name its files and digests as sw.js expects");
  }
  files.set("/index.html", Buffer.from(html));
  return { name, files, js, wasm };
}

type Answer = (req: http.IncomingMessage, res: http.ServerResponse) => boolean;

export class Site {
  files: Files = new Map();
  /** Paths asked for, `/api/` apart. */
  asked: string[] = [];
  /** Answers instead of the files, if it says so. */
  instead: Answer | null = null;
  private server?: http.Server;
  private sockets = new Set<Socket>();
  private port = 0;

  get url() {
    return `http://localhost:${this.port}`;
  }

  async up() {
    const server = http.createServer((req, res) => this.answer(req, res));
    server.on("connection", (s) => {
      this.sockets.add(s);
      s.on("close", () => this.sockets.delete(s));
    });
    await new Promise<void>((done, failed) => {
      server.once("error", failed);
      server.listen(this.port, "localhost", done);
    });
    this.port = (server.address() as AddressInfo).port;
    this.server = server;
    return this;
  }

  /** Nothing listens any more: no answer to anything. */
  async down() {
    const server = this.server;
    this.server = undefined;
    if (!server) return;
    const closed = new Promise((done) => server.close(done));
    for (const s of this.sockets) s.destroy();
    await closed;
  }

  private answer(req: http.IncomingMessage, res: http.ServerResponse) {
    const at = new URL(req.url!, this.url).pathname;
    if (at.startsWith("/api/")) {
      const on = http.request(
        { host: "localhost", port: 3000, path: req.url, method: req.method, headers: { ...req.headers, "x-plotweb-client": req.headers["x-plotweb-client"] ?? "" } },
        (r) => {
          res.writeHead(r.statusCode!, r.headers);
          r.pipe(res);
        },
      );
      on.on("error", () => res.destroy());
      req.pipe(on);
      return;
    }
    this.asked.push(at);
    if (this.instead?.(req, res)) return;
    const body = this.files.get(at);
    // As the host does: a path that is no file is the app's.
    const sent = body ?? this.files.get("/index.html")!;
    const type = body ? TYPES[path.extname(at)] ?? "application/octet-stream" : "text/html";
    res.writeHead(200, { "content-type": type, vary: "origin, accept-encoding" });
    res.end(sent);
  }
}
