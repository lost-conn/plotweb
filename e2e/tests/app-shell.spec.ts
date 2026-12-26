import * as fs from "fs";
import * as path from "path";
import { test as base, expect, Page } from "@playwright/test";
import { FLIPS, GIT } from "./switches";
import { Build, realBuild, Site, smallBuild } from "./site";

/**
 * The app kept on the device by its service worker (`plotweb-web/sw.js`): what opens with no
 * server is always one whole build, whatever a deploy, a proxy or a full disk does. Mostly
 * with small builds that say which one runs; the real one at the end.
 */

base.skip(FLIPS || GIT, "on the ordinary server: run `npm test`");

const test = base.extend<{ site: Site }>({
  site: async ({}, use) => {
    const site = await new Site().up();
    await use(site);
    await site.down();
  },
});

const runs = (page: Page, build: string) => expect(page.locator("#runs")).toHaveText(build, { timeout: 15_000 });

/** The build this browser would open with no server. */
const current = (page: Page) =>
  page.evaluate(async () => {
    const found = await caches.match("/current", { cacheName: "plotweb-meta" });
    return found ? (await found.json()).js : null;
  });

const isKept = (page: Page, build: Build) =>
  expect.poll(() => current(page), { timeout: 20_000, message: `${build.name} is kept` }).toBe(build.js);

/** Everything stored: `cache name -> paths`. */
const stored = (page: Page) =>
  page.evaluate(async () => {
    const out: Record<string, string[]> = {};
    for (const name of await caches.keys()) {
      if (name === "plotweb-fonts") continue;
      out[name] = (await (await caches.open(name)).keys()).map((r) => new URL(r.url).pathname);
    }
    return out;
  });
const builds = async (page: Page) => Object.keys(await stored(page)).filter((n) => n.startsWith("plotweb-build-"));

/** `build` was visited once, and is kept. */
async function visited(page: Page, site: Site, build: Build) {
  site.files = build.files;
  await page.goto(site.url);
  await runs(page, build.name);
  await isKept(page, build);
}

test("one visit, and the app opens with no server, at any of its addresses", async ({ page, site }) => {
  const a = smallBuild("A");
  await visited(page, site, a);
  await site.down();
  await page.goto(site.url);
  await runs(page, "A");
  await page.goto(`${site.url}/project/0b9e3c1a-1111-4222-8333-444455556666`);
  await runs(page, "A");
  await expect(page.evaluate(() => fetch("/favicon.png").then((r) => r.status))).resolves.toBe(200);
});

test("a deploy is there at the next load, whole, and replaces the one before", async ({ page, site }) => {
  const [a, b] = [smallBuild("A"), smallBuild("B")];
  await visited(page, site, a);
  site.files = b.files;
  site.asked = [];
  await page.reload();
  await runs(page, "B");
  await isKept(page, b);
  // Its files were downloaded once: what the page asked for is what was stored.
  expect(site.asked.filter((p) => p === b.wasm)).toHaveLength(1);
  // The load told the worker which build it runs: nothing needs the first now.
  await page.reload();
  await expect.poll(() => builds(page)).toHaveLength(1);
  await site.down();
  await page.reload();
  await runs(page, "B");
});

for (const how of ["404", "the app's page", "other bytes", "none"] as const) {
  test(`a deploy with a file missing (${how}) leaves the last whole one, online and off`, async ({ page, site }) => {
    const [a, b] = [smallBuild("A"), smallBuild("B")];
    await visited(page, site, a);
    site.files = new Map(b.files);
    if (how === "the app's page") site.files.delete(b.wasm);
    if (how === "other bytes") site.files.set(b.wasm, Buffer.from("wasm of B, but cut sh"));
    site.instead = (req, res) => {
      if (req.url !== b.wasm || (how !== "404" && how !== "none")) return false;
      if (how === "404") res.writeHead(404, { "content-type": "text/plain" }).end("no");
      else res.destroy();
      return true;
    };
    await page.reload();
    // Wrong bytes are only known once they are all here; the next load knows.
    if (how !== "other bytes") await runs(page, "A");
    await page.waitForTimeout(1000);
    expect(await current(page)).toBe(a.js);
    await site.down();
    await page.reload();
    await runs(page, "A");

    // The rest of it arrives, and it is taken.
    await site.up();
    site.instead = null;
    site.files = b.files;
    await page.reload();
    await runs(page, "B");
    await isKept(page, b);
  });
}

test("a deploy that breaks off halfway: the last whole one opens, and the rest is fetched later", async ({ page, site }) => {
  const [a, b] = [smallBuild("A"), smallBuild("B")];
  await visited(page, site, a);
  site.files = b.files;
  let cut = 0;
  site.instead = (req, res) => {
    if (req.url !== b.wasm) return false;
    cut++;
    res.writeHead(200, { "content-type": "application/wasm", "content-length": String(b.files.get(b.wasm)!.length) });
    res.write(b.files.get(b.wasm)!.subarray(0, 1000));
    setTimeout(() => res.destroy(), 200);
    return true;
  };
  await page.reload();
  await expect.poll(() => cut).toBeGreaterThan(0);
  await page.waitForTimeout(1000);
  expect(await current(page)).toBe(a.js);
  await site.down();
  await page.reload();
  await runs(page, "A");
  await site.up();
  site.instead = null;
  site.asked = [];
  await page.reload();
  await runs(page, "B");
  await isKept(page, b);
  // Its other files were stored the first time.
  expect(site.asked).not.toContain(b.js);
});

for (const [what, status, body] of [
  ["a proxy's 502", 502, "<html><h1>Bad gateway</h1></html>"],
  ["somebody's sign-in page", 200, "<html><title>Hotel wifi</title><form><input name=room></form></html>"],
] as const) {
  test(`${what} is not the app: the app opens, and stays`, async ({ page, site }) => {
    const a = smallBuild("A");
    // Before there is anything to open, it is shown as it is.
    site.files = a.files;
    let broken = false;
    site.instead = (_req, res) => {
      if (broken) res.writeHead(status, { "content-type": "text/html" }).end(body);
      return broken;
    };
    await visited(page, site, a);
    broken = true;
    await page.reload();
    await runs(page, "A");
    await page.reload();
    await runs(page, "A");
    await site.down();
    await page.reload();
    await runs(page, "A");
  });
}

test("a server that does not answer is not waited for longer than a few seconds", async ({ page, site }) => {
  const a = smallBuild("A");
  await visited(page, site, a);
  site.instead = () => true; // Takes the request and says nothing.
  await page.reload();
  await runs(page, "A");
});

test("a file opened by itself is the file, and is not taken for the app", async ({ page, site }) => {
  const a = smallBuild("A");
  await visited(page, site, a);
  const answer = await page.goto(`${site.url}/icons/icon-192.png`);
  expect(answer!.headers()["content-type"]).toBe("image/png");
  await site.down();
  await page.goto(site.url);
  await runs(page, "A");
});

test("a tab open over a deploy keeps its build until it is closed", async ({ page, context, site }) => {
  const [a, b] = [smallBuild("A"), smallBuild("B")];
  await visited(page, site, a);
  await page.reload();
  await runs(page, "A");
  site.files = b.files; // The server has none of A's files now.
  const other = await context.newPage();
  await other.goto(site.url);
  await runs(other, "B");
  await isKept(other, b);
  expect(await builds(other)).toHaveLength(2);
  const still = (p: Page, js: string) => p.evaluate((u) => fetch(u).then((r) => r.headers.get("content-type")), js);
  expect(await still(page, a.js)).toContain("javascript");
  await page.close();
  await other.reload();
  await runs(other, "B");
  await expect.poll(() => builds(other)).toHaveLength(1);
});

test("nothing is stored but what the build names: no answer of the API, no other file", async ({ page, site }) => {
  const a = smallBuild("A");
  a.files.set("/extra.txt", Buffer.from("hello"));
  await visited(page, site, a);
  await page.reload();
  await runs(page, "A");
  await page.evaluate(async () => {
    await fetch("/api/auth/me");
    await fetch("/api/fonts");
    await fetch("/extra.txt");
  });
  await page.waitForTimeout(500);
  const all = Object.entries(await stored(page));
  const paths = all.filter(([n]) => n !== "plotweb-meta").flatMap(([, p]) => p);
  expect(paths.sort()).toEqual(
    ["/", "/assets/logo.png", "/favicon.png", "/icons/apple-touch-icon.png", "/manifest.webmanifest", a.js, a.wasm].sort(),
  );
});

test("no room for a new build: it runs, the last whole one stays, and nothing half fetched is left", async ({ page, context, site }) => {
  const [a, b] = [smallBuild("A"), smallBuild("B")];
  await visited(page, site, a);
  const cdp = await context.newCDPSession(page);
  await cdp.send("Storage.overrideQuotaForOrigin", { origin: site.url, quotaSize: 600_000 });
  site.files = b.files;
  await page.reload();
  await runs(page, "B");
  await page.waitForTimeout(1000);
  expect(await current(page)).toBe(a.js);
  expect(await builds(page)).toHaveLength(1);
  await site.down();
  await page.reload();
  await runs(page, "A");
  await cdp.send("Storage.overrideQuotaForOrigin", { origin: site.url });
  // It tries again after a while, or once the browser has started it anew, as here.
  await cdp.send("ServiceWorker.enable");
  await cdp.send("ServiceWorker.stopAllWorkers");
  await site.up();
  await page.reload();
  await runs(page, "B");
  await isKept(page, b);
});

test("a browser that refuses to store anything still runs the app", async ({ page, site }) => {
  const a = smallBuild("A");
  const refusing = `Object.defineProperty(self, "caches", { get() { throw new DOMException("no", "SecurityError"); } });\n`;
  a.files.set("/sw.js", Buffer.concat([Buffer.from(refusing), a.files.get("/sw.js")!]));
  site.files = a.files;
  await page.goto(site.url);
  await runs(page, "A");
  await page.waitForFunction(() => !!navigator.serviceWorker.controller);
  await page.reload();
  await runs(page, "A");
});

test.describe("moving over from the worker before", () => {
  /** `name` as it was served then: the old worker, and a page that only registers it. */
  function before(name: string): Build {
    const build = smallBuild(name);
    const html = build.files.get("/index.html")!.toString();
    const old = html.replace(/<script>(?:(?!<script>)[\s\S])*serviceWorker[\s\S]*?<\/script>/, `<script>
      window.addEventListener('load', () => navigator.serviceWorker.register('/sw.js'));
    </script>`);
    expect(old).not.toContain("loaded");
    build.files.set("/index.html", Buffer.from(old));
    build.files.set("/sw.js", fs.readFileSync(path.join(__dirname, "fixtures", "sw-v1.js")));
    return build;
  }
  async function installed(page: Page, site: Site, build: Build) {
    site.files = build.files;
    await page.goto(site.url);
    await runs(page, build.name);
    await page.waitForFunction(() => !!navigator.serviceWorker.controller);
    await page.reload();
    await runs(page, build.name);
  }

  test("the new build is kept at the first visit, and what the old one kept goes with its tabs", async ({ page, context, site }) => {
    const [a, b] = [before("A"), smallBuild("B")];
    await installed(page, site, a);
    site.files = b.files;
    const other = await context.newPage();
    await other.goto(site.url);
    await runs(other, "B");
    await isKept(other, b);
    // The first tab says nothing of what it runs: its files stay.
    expect((await stored(other))["plotweb-v1"]).toContain(a.js);
    await page.close();
    await other.reload();
    await expect.poll(async () => Object.keys(await stored(other)).includes("plotweb-v1")).toBe(false);
    await site.down();
    await other.reload();
    await runs(other, "B");
  });

  test("a bad page the old one took for the app is not opened again", async ({ page, site }) => {
    const [a, b] = [before("A"), smallBuild("B")];
    await installed(page, site, a);
    site.instead = (req, res) => {
      if (req.url !== "/") return false;
      res.writeHead(502, { "content-type": "text/html" }).end("<h1>Bad gateway</h1>");
      return true;
    };
    await page.reload();
    await expect(page.locator("h1")).toHaveText("Bad gateway");
    site.instead = null;
    site.files = b.files;
    await page.reload();
    await runs(page, "B");
    await isKept(page, b);
    await site.down();
    await page.reload();
    await runs(page, "B");
  });
});

test("the real build: its page names every file it needs, and all of them are kept", async ({ page, site }) => {
  test.setTimeout(120_000);
  site.files = realBuild();
  await page.goto(site.url);
  await expect(page.locator("input[placeholder='Your username']")).toBeVisible({ timeout: 60_000 });
  await expect.poll(() => current(page), { timeout: 60_000 }).not.toBeNull();
  const [build] = Object.entries(await stored(page)).filter(([n]) => n.startsWith("plotweb-build-"));
  // Asked for by the system when the app is installed, or by nobody: not needed to run it.
  const apart = ["/sw.js", "/index.html", "/assets/icon.png", "/icons/icon-192.png", "/icons/icon-512.png", "/icons/maskable-512.png"];
  const needed = [...site.files.keys()].filter((f) => !apart.includes(f));
  expect(build[1].filter((p) => p !== "/").sort()).toEqual(needed.sort());
  await site.down();
  await page.reload();
  await expect(page.locator("input[placeholder='Your username']")).toBeVisible({ timeout: 60_000 });
});
