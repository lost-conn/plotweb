/**
 * P10a: typing latency with N live editors (docs/phase-p10-panes.md §9, "P10a results").
 *
 * `npm run test:perf`. Seeds a project of nine 5,000-word scenes (a fresh one for every run),
 * then for each N in P10A_NS (default 1,3,6,9) opens `/perf-panes?n=N` (the harness compiled in with
 * `--features perf-harness`: N chapter editors, each attached to its own stored body and
 * synced) in a 1920x1080 page, while a second device (another browser context) types a word
 * every 700 ms into two of those scenes (for N >= 3). It clicks into the first pane, types
 * P10A_WARMUP characters (not measured), then P10A_CHARS at 10 per second, and times each
 * keystroke from its `keydown` timestamp to the end of the next rendered frame
 * (`requestAnimationFrame`, then a `MessageChannel` task: after style, layout and paint).
 * The Event Timing API's durations (>= 16 ms) are kept beside it as a check, with long tasks,
 * the sync requests made while typing, the JS heap and the wasm memory.
 *
 * `P10A_READ=1` adds Q8's fallback at N = 9: one live editor and eight read views, typing
 * timed the same way, then a click into each read view timed to the frame that shows its
 * editor, and typing there.
 *
 * Results: one JSON per run under P10A_OUT (default `e2e/perf/results/`), and a summary
 * line per run on stdout. `P10A_SEED_ONLY=1` seeds and writes `seed.json` there (for the
 * desktop run, which types itself); `P10A_REMOTE_SECONDS=n` with `P10A_SEED` plays only the
 * other device for n seconds (beside a desktop run).
 */
import { Browser, BrowserContext, Page, expect, test } from "@playwright/test";
import { execFileSync } from "child_process";
import * as fs from "fs";
import * as path from "path";

const OUT = process.env.P10A_OUT ?? path.join(__dirname, "results");
const NS = (process.env.P10A_NS ?? "1,3,6,9").split(",").map(Number);
// The defaults are what docs/phase-p10-panes.md §17 measured: two runs of 1,200 keys per N.
const RUNS = Number(process.env.P10A_RUNS ?? 2);
const CHARS = Number(process.env.P10A_CHARS ?? 1200);
// `fr` (the default, as measured on the web) or `px`: how the harness sizes its grid tracks.
const TRACKS = process.env.P10A_TRACKS ?? "fr";
const WARMUP = Number(process.env.P10A_WARMUP ?? 50);
const PERIOD_MS = 100;
const SCENES = 9;
const WORDS_PER_SCENE = 5000;
const PASSWORD = "password123";

type Seed = { username: string; password: string; book: string };

test.describe.configure({ mode: "serial" });

// ── Seeding ───────────────────────────────────────────────────────────────────

/** Deterministic prose: dictionary words in sentences and ~100-word paragraphs. */
function scene(index: number): string[] {
  const vocab = (
    "the of and a to in was she he it her his that with for on as at by from they had " +
    "not but were this all which when one there would their what so out up into about " +
    "time over only back could after other down through before then like more water " +
    "tide salt road harbour stone marker lantern bell night morning wind rope boat shore " +
    "village river mother brother sister captain stranger letter window door table " +
    "quiet slowly again already almost never always under behind between beyond across " +
    "remembered waited counted carried watched turned listened answered reached opened " +
    "cold grey narrow heavy bright small old long dark silver broken careful patient " +
    "Ines Tamsin Varga Halloran Tidewater Saltmere"
  ).split(" ");
  let s = 0x9e3779b9 ^ (index * 7919);
  const rand = () => {
    s ^= s << 13;
    s ^= s >>> 17;
    s ^= s << 5;
    return (s >>> 0) / 0xffffffff;
  };
  const paragraphs: string[] = [];
  let words = 0;
  while (words < WORDS_PER_SCENE) {
    const sentences: string[] = [];
    let inPara = 0;
    while (inPara < 90 + Math.floor(rand() * 30)) {
      const len = 6 + Math.floor(rand() * 14);
      const w: string[] = [];
      for (let i = 0; i < len; i++) w.push(vocab[Math.floor(rand() * vocab.length)]);
      w[0] = w[0][0].toUpperCase() + w[0].slice(1);
      sentences.push(w.join(" ") + (rand() < 0.15 ? "," : "."));
      inPara += len;
    }
    paragraphs.push(sentences.join(" "));
    words += inPara;
  }
  return paragraphs;
}

async function seed(browser: Browser): Promise<Seed> {
  const ctx = await browser.newContext();
  const username = `p10a_${Date.now().toString(36)}`;
  const reg = await ctx.request.post("/api/auth/register", {
    data: { username, email: `${username}@example.com`, password: PASSWORD },
  });
  expect(reg.ok(), await reg.text()).toBeTruthy();
  const made = await ctx.request.post("/api/books", { data: { title: "The Salt Road", description: "" } });
  expect(made.ok(), await made.text()).toBeTruthy();
  const book = ((await made.json()) as { id: string }).id;
  const markdown = Array.from({ length: SCENES }, (_, i) =>
    [`# Scene ${i + 1}`, ...scene(i)].join("\n\n"),
  ).join("\n\n");
  const imp = await ctx.request.post(`/api/books/${book}/import/confirm`, {
    multipart: { file: { name: "seed.md", mimeType: "text/markdown", buffer: Buffer.from(markdown) } },
  });
  expect(imp.ok(), await imp.text()).toBeTruthy();
  await ctx.close();
  return { username, password: PASSWORD, book };
}

async function signedIn(browser: Browser, s: Seed): Promise<BrowserContext> {
  const ctx = await browser.newContext({ viewport: { width: 1920, height: 1080 } });
  const r = await ctx.request.post("/api/auth/login", { data: { username: s.username, password: s.password } });
  expect(r.ok(), await r.text()).toBeTruthy();
  return ctx;
}

// ── Instruments (in the page, before the app) ───────────────────────────────────

const INSTRUMENT = () => {
  const w = window as unknown as Record<string, unknown[]>;
  w.__lat = [];
  w.__sw = [];
  w.__evt = [];
  w.__lt = [];
  // `done(t1, tr)`: t1 after the next frame's style, layout and paint; tr that frame's
  // begin time (the rAF timestamp). `tr - t0` is how long the key waited for a frame to
  // begin: negative when the key was handled inside a frame that had already begun (Chrome
  // runs rAF-aligned input there), so `t1 - tr` is only an upper bound on the frame's work.
  const afterPaint = (done: (t1: number, tr: number) => void) =>
    requestAnimationFrame((tr) => {
      const ch = new MessageChannel();
      ch.port1.onmessage = () => done(performance.now(), tr);
      ch.port2.postMessage(0);
    });
  addEventListener(
    "keydown",
    (e) => {
      const t0 = e.timeStamp;
      const th = performance.now();
      afterPaint((t1, tr) => w.__lat.push({ t0, th, tr, t1 }));
    },
    true,
  );
  addEventListener(
    "pointerdown",
    (e) => {
      const t0 = e.timeStamp;
      const pane = (e.target as Element)?.closest?.("[data-pane]")?.getAttribute("data-pane");
      afterPaint((t1) => {
        const ed = document.querySelector(`[data-pane="${pane}"] [data-pm-editor]`);
        w.__sw.push({ pane, t0, t1, editor: !!ed, paragraphs: ed ? ed.querySelectorAll("p").length : 0 });
      });
    },
    true,
  );
  try {
    new PerformanceObserver((l) => {
      for (const e of l.getEntries() as PerformanceEventTiming[])
        w.__evt.push({
          name: e.name,
          start: e.startTime,
          dur: e.duration,
          wait: e.processingStart - e.startTime,
          run: e.processingEnd - e.processingStart,
          paint: e.startTime + e.duration - e.processingEnd,
        });
    }).observe({ type: "event", durationThreshold: 16, buffered: true } as PerformanceObserverInit);
    new PerformanceObserver((l) => {
      for (const e of l.getEntries()) w.__lt.push({ start: e.startTime, dur: e.duration });
    }).observe({ type: "longtask", buffered: true });
  } catch {
    /* older engines: the rAF clock above still runs */
  }
};

// ── Stats ──────────────────────────────────────────────────────────────────────

function pct(sorted: number[], p: number): number {
  if (!sorted.length) return NaN;
  const i = Math.min(sorted.length - 1, Math.ceil((p / 100) * sorted.length) - 1);
  return sorted[Math.max(0, i)];
}
function stats(xs: number[]) {
  const s = [...xs].sort((a, b) => a - b);
  const r = (x: number) => Math.round(x * 10) / 10;
  return { n: s.length, p50: r(pct(s, 50)), p95: r(pct(s, 95)), p99: r(pct(s, 99)), max: r(s[s.length - 1] ?? NaN) };
}

// ── Driving a page ────────────────────────────────────────────────────────────

async function openHarness(ctx: BrowserContext, s: Seed, query: string): Promise<Page> {
  const page = await ctx.newPage();
  await page.addInitScript(INSTRUMENT);
  await page.goto(`/perf-panes?book=${s.book}&tracks=${TRACKS}&${query}`);
  await page.waitForFunction(
    () => {
      const p = (window as never as { __p10a?: { ready?: number; refused?: number } }).__p10a;
      return p?.ready === 1 || p?.refused === 1;
    },
    null,
    { timeout: 180_000 },
  );
  const refused = await page.evaluate(() => (window as never as { __p10a?: { refused?: number } }).__p10a?.refused === 1);
  expect(refused, "the harness refuses accounts it did not seed (p10a_…)").toBe(false);
  return page;
}

/** What the typist types: five sentences, then Enter (a new paragraph), as prose is written.
 *  The desktop plan in `perf_panes.rs` types the same. */
const SENTENCE = "The tide came in over the marker stones while she waited, counting the bells. ";
const TEXT = SENTENCE.repeat(5).trimEnd() + "\n";

/** Type `count` characters at 10 a second on an absolute schedule. */
async function type(page: Page, count: number, from = 0) {
  const start = Date.now();
  for (let i = 0; i < count; i++) {
    const due = start + i * PERIOD_MS;
    const wait = due - Date.now();
    if (wait > 0) await page.waitForTimeout(wait);
    const c = TEXT[(from + i) % TEXT.length];
    await page.keyboard.press(c === " " ? "Space" : c === "\n" ? "Enter" : c);
  }
}

async function take(page: Page) {
  return page.evaluate(() => {
    const w = window as unknown as Record<string, unknown[]>;
    const out = { lat: w.__lat, evt: w.__evt, lt: w.__lt, sw: w.__sw };
    w.__lat = [];
    w.__evt = [];
    w.__lt = [];
    w.__sw = [];
    return out as { lat: { t0: number; th: number; tr: number; t1: number }[]; evt: { name: string; dur: number; wait: number; run: number; paint: number }[]; lt: { dur: number }[]; sw: { pane: string; t0: number; t1: number; editor: boolean; paragraphs: number }[] };
  });
}

async function memory(page: Page) {
  return page.evaluate(() => ({
    jsHeap: (performance as never as { memory?: { usedJSHeapSize: number } }).memory?.usedJSHeapSize ?? null,
    wasm: (window as never as { __p10a?: { wasmBytes?: number } }).__p10a?.wasmBytes ?? null,
  }));
}

/** The machine's state: load, and (Linux laptops) whether it runs on mains or battery and
 *  the power profile, which change latency more than N does. */
async function load(): Promise<{ load1: number; procs: number; mains?: boolean; profile?: string }> {
  const avg = fs.readFileSync("/proc/loadavg", "utf8").split(" ");
  const out: { load1: number; procs: number; mains?: boolean; profile?: string } = {
    load1: Number(avg[0]),
    procs: Number(avg[3].split("/")[0]),
  };
  try {
    const dir = "/sys/class/power_supply";
    for (const d of fs.readdirSync(dir)) {
      if (fs.readFileSync(path.join(dir, d, "type"), "utf8").trim() === "Mains")
        out.mains = fs.readFileSync(path.join(dir, d, "online"), "utf8").trim() === "1";
    }
  } catch {
    /* not Linux, or no power supply class */
  }
  try {
    out.profile = execFileSync("powerprofilesctl", ["get"], { encoding: "utf8" }).trim();
  } catch {
    /* no power-profiles-daemon */
  }
  return out;
}

function write(name: string, data: unknown) {
  fs.mkdirSync(OUT, { recursive: true });
  fs.writeFileSync(path.join(OUT, name), JSON.stringify(data, null, 1));
}

/** The other device: types a word every 700 ms into `panes` (chapter indices). */
async function remote(browser: Browser, s: Seed, panes: number[]): Promise<BrowserContext | null> {
  if (!panes.length) return null;
  const ctx = await signedIn(browser, s);
  await openHarness(ctx, s, `panes=${panes.join(",")}&role=remote&every=700`);
  return ctx;
}

async function run(browser: Browser, n: number, read: boolean, label: string) {
  // A fresh project every run: what earlier runs typed must not make this one's scenes longer.
  const s = await seed(browser);
  const others = n >= 3 ? [n - 2, n - 1] : [];
  const other = await remote(browser, s, others);
  const ctx = await signedIn(browser, s);
  const syncs: number[] = [];
  const t = Date.now();
  const page = await ctx.newPage();
  page.on("request", (r) => {
    if (r.url().includes("/sync/")) syncs.push(Date.now());
  });
  await page.close();
  const p = await openHarness(ctx, s, `n=${n}${read ? "&mode=read" : ""}`);
  p.on("request", (r) => {
    if (r.url().includes("/sync/")) syncs.push(Date.now());
  });
  const open = await p.evaluate(() => (window as never as { __p10a: Record<string, number> }).__p10a);
  const opened = Date.now() - t;
  await p.waitForTimeout(3000);
  // Into the second paragraph of the first pane.
  await p.locator('[data-pane="0"] [data-pm-editor] p').nth(1).click();
  await type(p, WARMUP);
  await p.waitForTimeout(1000);
  await take(p);
  const loadBefore = await load();
  const typingFrom = Date.now();
  await type(p, CHARS, WARMUP);
  await p.waitForTimeout(1000);
  const typed = await take(p);
  const typingMs = Date.now() - typingFrom;
  const loadAfter = await load();
  const syncDuring = syncs.filter((x) => x >= typingFrom && x <= typingFrom + typingMs).length;
  const mem = await memory(p);
  // The typing reached the server, and the other device's words reached this page.
  await p.waitForTimeout(3000);
  const chapters = (await (await ctx.request.get(`/api/books/${s.book}/chapters`)).json()) as { id: string }[];
  const first = (await (await ctx.request.get(`/api/books/${s.book}/chapters/${chapters[0].id}`)).json()) as {
    content: string;
  };
  const serverHasTyping = first.content.includes("counting the bells");
  const remoteArrived = others.length
    ? await p.evaluate((k) => (document.querySelector(`[data-pane="${k}"]`)?.textContent ?? "").match(/zephyr|juniper/) !== null, n - 1)
    : null;
  if (label.endsWith("r1")) await p.screenshot({ path: path.join(OUT, `${label}.png`) });

  const lat = typed.lat.map((x) => x.t1 - x.t0);
  const result: Record<string, unknown> = {
    label,
    n,
    read,
    chars: CHARS,
    open: { ...open, wallMs: opened },
    latency: stats(lat),
    handlerToPaint: stats(typed.lat.map((x) => x.t1 - x.th)),
    // Where the time goes, around the frame's begin time (see `afterPaint`).
    split: {
      toFrame: stats(typed.lat.map((x) => x.tr - x.t0)),
      inFrame: stats(typed.lat.map((x) => x.t1 - x.tr)),
    },
    eventTiming: (() => {
      const kd = typed.evt.filter((e) => e.name === "keydown");
      return {
        over16: typed.evt.length,
        keydown: stats(kd.map((e) => e.dur)),
        keydownRun: stats(kd.map((e) => e.run)),
        keydownToPaint: stats(kd.map((e) => e.paint)),
      };
    })(),
    longTasks: { count: typed.lt.length, total: Math.round(typed.lt.reduce((a, b) => a + b.dur, 0)) },
    syncRequestsPerMinute: Math.round((syncDuring * 60_000) / typingMs),
    serverHasTyping,
    remoteArrived,
    memory: mem,
    load: { before: loadBefore, after: loadAfter },
    raw: lat.map((x) => Math.round(x * 10) / 10),
  };

  if (read) {
    const switches: unknown[] = [];
    const after: number[] = [];
    for (let k = 1; k < n; k++) {
      await p.waitForTimeout(1500);
      await take(p);
      await p.locator(`[data-pane="${k}"] .p10a-read`).click({ position: { x: 200, y: 80 } });
      await expect(p.locator(`[data-pane="${k}"] [data-pm-editor]`)).toBeVisible();
      await p.waitForTimeout(1000);
      const sw = (await take(p)).sw;
      switches.push(...sw.map((x) => ({ ...x, ms: x.t1 - x.t0 })));
      await type(p, 40);
      await p.waitForTimeout(500);
      after.push(...(await take(p)).lat.map((x) => x.t1 - x.t0));
    }
    result.switches = { toPaint: stats((switches as { ms: number }[]).map((x) => x.ms)), each: switches };
    result.afterSwitch = stats(after);
  }

  write(`${label}.json`, result);
  const l = result.latency as ReturnType<typeof stats>;
  console.log(
    `[p10a] ${label}: n=${n}${read ? " read" : ""} p50=${l.p50} p95=${l.p95} p99=${l.p99} max=${l.max} (${l.n} keys) ` +
      `open=${JSON.stringify(open)} syncs/min=${result.syncRequestsPerMinute} load=${loadBefore.load1}->${loadAfter.load1} ` +
      `heap=${mem.jsHeap} wasm=${mem.wasm} server=${serverHasTyping} remote=${remoteArrived}` +
      (read ? ` switch=${JSON.stringify((result.switches as { toPaint: unknown }).toPaint)} after=${JSON.stringify(result.afterSwitch)}` : ""),
  );
  await ctx.close();
  await other?.close();
}

// ── The runs ──────────────────────────────────────────────────────────────────

// The server must be serving the harness build (`plotweb-web/dist-perf/`, whose marker
// `run-test-server.sh` writes), not the suite's `dist/`: a reused server could be either.
test.beforeAll(async ({ request }) => {
  const marker = await request.get("/p10a-harness.txt");
  expect(
    (await marker.text()).trim(),
    "the server on :3000 is not serving plotweb-web/dist-perf (start it with PLOTWEB_E2E_PERF=1)",
  ).toBe("perf-harness");
});

test("seed only", async ({ browser }) => {
  test.skip(!process.env.P10A_SEED_ONLY, "P10A_SEED_ONLY=1");
  const seeded = await seed(browser);
  write("seed.json", seeded);
  console.log(`[p10a] seed ${JSON.stringify(seeded)}`);
});

test("remote device only", async ({ browser }) => {
  const seconds = Number(process.env.P10A_REMOTE_SECONDS ?? 0);
  test.skip(!seconds || !process.env.P10A_SEED, "P10A_REMOTE_SECONDS=n with P10A_SEED=<seed.json>");
  const seeded: Seed = JSON.parse(fs.readFileSync(process.env.P10A_SEED!, "utf8"));
  const panes = (process.env.P10A_REMOTE_PANES ?? "7,8").split(",").map(Number);
  const ctx = await remote(browser, seeded, panes);
  console.log(`[p10a] remote device typing into ${panes} for ${seconds}s`);
  await new Promise((r) => setTimeout(r, seconds * 1000));
  await ctx?.close();
});

for (const n of NS) {
  for (let r = 1; r <= RUNS; r++) {
    test(`n=${n} run ${r}`, async ({ browser }) => {
      test.skip(!!process.env.P10A_SEED_ONLY || !!process.env.P10A_REMOTE_SECONDS || !!process.env.P10A_READ_ONLY);
      await run(browser, n, false, `web-n${n}-r${r}`);
    });
  }
}

for (let r = 1; r <= RUNS; r++) {
  test(`read views n=9 run ${r}`, async ({ browser }) => {
    test.skip(!(process.env.P10A_READ || process.env.P10A_READ_ONLY), "P10A_READ=1");
    await run(browser, 9, true, `web-read-n9-r${r}`);
  });
}
