// PlotWeb's service worker: the app itself, kept on the device, so that it opens with no
// server. (The author's work is not here: it is in IndexedDB, and `src/session.rs` opens it.)
//
// A *build* is one index.html and every file it names: Trunk writes the hashed names and
// their digests into it, so index.html is the list, and nothing has to be written at build
// time or kept in step by hand. A build is kept in a cache of its own, its page put there
// last; a cache with a page in it is whole.
//
//   no answer / not our page / not all its files are there      the server's page is ours
//        │                                                          │ same build ▶ shown
//        ▼                                                          ▼ a new one
//   the last whole build is shown ◀── a file is missing ── its files are asked for ▶ shown
//                                                                   │ all stored and right
//                                                                   ▼
//                                            it becomes the current one, in one write;
//                                            builds no open tab was loaded from are dropped
//
// - The server is asked first at every page load, so a deploy reaches people at their next
//   one. What the new page then asks for is the download that is being stored, not another.
// - A build that is not whole is never shown from here and replaces nothing. What was
//   fetched of it stays for the next try, unless the device has no room: then it is thrown
//   away (the room is the author's) and the last whole one stays.
// - Only files a build names are ever stored. `/api/` is not even looked at.
// - The typefaces the page asks Google for are kept as they come: the app's own, and those
//   of the books opened here. Without them it still works, in the device's faces.
// - Everything that touches the caches may fail (a browser that refuses storage): then the
//   network answers, as if this worker were not there.

const META = 'plotweb-meta'; // Which build is current, and which tab was loaded from which.
const BUILD = 'plotweb-build-';
const FONTS = 'plotweb-fonts';
const LEGACY = 'plotweb-v1'; // The worker before this one kept everything it saw in it.
const PAGE = '/'; // The key of a build's index.html.
const CURRENT = '/current';
const TAB = '/tab/';

/** With a whole build here, how long the server may take before that one is shown. */
const PATIENCE_MS = 5000;
/** How long an install waits for the first build (it goes on after that). */
const INSTALL_MS = 30000;
/** Never take the last of the device's room for this. */
const ROOM = 60 * 1024 * 1024;
/** How long a stylesheet of typefaces, which holds up the page, may take to come. */
const FONT_CSS_MS = 4000;
const FONTS_KEPT = 150;
/** A tab being opened is not listed yet: until it speaks, its record is kept this long. */
const OPENING_MS = 120000;

const sleep = (ms, value) => new Promise((r) => setTimeout(() => r(value), ms));

// ── Builds ───────────────────────────────────────────────────────────────────

/** The build whose page `text` is (it came with `headers`), or null if it is no page of ours. */
async function buildOf(text, headers) {
  const digests = new Map();
  for (const [link] of text.matchAll(/<link\b[^>]*>/g)) {
    const href = /\bhref="([^"]+)"/.exec(link);
    const digest = /\bintegrity="([^"]+)"/.exec(link);
    if (href && digest) digests.set(href[1], digest[1]);
  }
  const files = new Map(); // Path -> digest, or null.
  const named = /["'](\/?[\w-][\w./-]*\.(?:js|wasm|css|png|svg|ico|webmanifest|ttf|woff2?))["']/g;
  for (const [, name] of text.matchAll(named)) {
    const path = name.startsWith('/') ? name : `/${name}`;
    if (path !== '/sw.js') files.set(path, digests.get(name) || null);
  }
  const paths = [...files.keys()];
  const js = paths.find((p) => p.endsWith('.js'));
  if (!js || !paths.some((p) => p.endsWith('.wasm'))) return null;
  const hash = await crypto.subtle.digest('SHA-256', new TextEncoder().encode(text));
  const id = [...new Uint8Array(hash).slice(0, 10)].map((b) => b.toString(16).padStart(2, '0')).join('');
  return { id, text, headers, files, js };
}

/** Whether `response` can be the file at `path` (a host may answer a missing one with a page). */
function plausible(path, response) {
  if (!response || response.status !== 200) return false;
  const type = response.headers.get('content-type') || '';
  if (path.endsWith('.wasm')) return type.includes('wasm');
  if (path.endsWith('.js')) return type.includes('javascript');
  return !type.includes('text/html');
}

async function matches(digest, bytes) {
  const found = digest && /^sha(256|384|512)-(\S+)/.exec(digest);
  if (!found) return true;
  const hash = new Uint8Array(await crypto.subtle.digest(`SHA-${found[1]}`, bytes));
  return btoa(String.fromCharCode(...hash)) === found[2];
}

/** `body` with those of the `headers` it came with that still hold for it. */
function kept(body, from) {
  const headers = new Headers(from);
  // The body is decoded already, and is asked for by its path alone.
  for (const name of ['content-encoding', 'content-length', 'vary']) headers.delete(name);
  return new Response(body, { status: 200, headers });
}

// ── What is stored ───────────────────────────────────────────────────────────

const HOW = { ignoreVary: true };

async function readJson(key) {
  try {
    const found = await (await caches.open(META)).match(key, HOW);
    return found ? await found.json() : null;
  } catch {
    return null;
  }
}

async function writeJson(key, value) {
  await (await caches.open(META)).put(key, new Response(JSON.stringify(value)));
}

/** The page of the current build, or, before there is one, the page the old worker kept. */
async function storedPage() {
  try {
    const current = await readJson(CURRENT);
    const whole = current && (await (await caches.open(BUILD + current.id)).match(PAGE, HOW));
    if (whole) return { id: current.id, js: current.js, text: await whole.text(), headers: whole.headers };
    // Only if it is a page of ours: the old worker kept whatever answered. `has` first, as
    // opening a cache makes it.
    if (await caches.has(LEGACY)) {
      const old = await (await caches.open(LEGACY)).match('/index.html', HOW);
      const build = old && (await buildOf(await old.text(), old.headers));
      if (build) return { ...build, id: null };
    }
  } catch {
    // No storage.
  }
  return null;
}

/** The file at `path` as kept: of the tab's own build, else of the current, else of any. */
async function storedFile(path, js) {
  try {
    const current = await readJson(CURRENT);
    const names = (await caches.keys()).filter((n) => n.startsWith(BUILD) || n === LEGACY);
    const newest = current && BUILD + current.id;
    names.sort((a, b) => (b === newest) - (a === newest));
    let found = null;
    for (const name of names) {
      const cache = await caches.open(name);
      const file = await cache.match(path, HOW);
      if (!file) continue;
      if (!js || (await cache.match(js, HOW))) return { file, name, newest: name === newest };
      found = found || { file, name, newest: name === newest };
    }
    return found;
  } catch {
    return null;
  }
}

// ── Storing a build ──────────────────────────────────────────────────────────

/** Builds being fetched, by id: `files` (path -> its response), `there`, `done`. */
const fetching = new Map();
/** Files whose bytes were wrong: not to be taken from the browser's own cache again. */
const distrusted = new Set();
/** When the device had no room for these: not fetched for nothing at every page load. */
const tooBig = new Map();
const TRY_AGAIN_MS = 600000;

async function ask(path) {
  const get = (cache) => fetch(path, { cache, credentials: 'same-origin' }).catch(() => null);
  const hashed = !distrusted.has(path);
  const response = await get(hashed ? 'default' : 'reload');
  if (plausible(path, response) || !hashed) return response;
  return get('reload');
}

async function hasRoom() {
  try {
    const { quota, usage } = await navigator.storage.estimate();
    return !(quota - usage < ROOM);
  } catch {
    return true;
  }
}

/**
 * Fetch and keep `build`, unless it is kept. `there`: whether every file it names was
 * answered with something that can be it. `done`: whether it is whole and current now.
 */
function keep(build) {
  const running = fetching.get(build.id);
  if (running) return running;
  const entry = { files: new Map(), js: build.js };
  entry.asked = (async () => {
    let have = new Set();
    try {
      if (await caches.has(BUILD + build.id)) {
        const keys = await (await caches.open(BUILD + build.id)).keys();
        have = new Set(keys.map((request) => new URL(request.url).pathname));
      } else {
        await dropUnfinished();
        if (Date.now() - (tooBig.get(build.id) || 0) < TRY_AGAIN_MS || !(await hasRoom())) return null;
        await caches.open(BUILD + build.id);
      }
    } catch {
      return null;
    }
    for (const path of build.files.keys()) if (!have.has(path)) entry.files.set(path, ask(path));
    return have;
  })();
  entry.there = entry.asked.then(async () => {
    const answers = await Promise.all([...entry.files].map(async ([path, r]) => plausible(path, await r)));
    return answers.every(Boolean);
  });
  entry.done = entry.asked
    .then((have) => have && locked(() => store(build, entry, have)))
    .catch((e) => {
      console.warn('PlotWeb: this version is not kept for offline use yet:', e);
      return false;
    })
    .finally(() => fetching.delete(build.id));
  fetching.set(build.id, entry);
  return entry;
}

/** One at a time, whichever version of this worker is at it. */
const locked = (f) => (navigator.locks ? navigator.locks.request('plotweb-shell', f) : f());

async function store(build, entry, have) {
  const name = BUILD + build.id;
  const cache = await caches.open(name);
  // Each is stored as it comes, so what is here already is not fetched again next time.
  const failed = [];
  for (const [path, answer] of entry.files) {
    const response = await answer;
    try {
      if (!plausible(path, response)) throw new Error(`${path}: ${response ? response.status : 'no answer'}`);
      const bytes = await response.clone().arrayBuffer();
      if (!(await matches(build.files.get(path), bytes))) {
        distrusted.add(path);
        throw new Error(`${path}: not the file this version names`);
      }
      distrusted.delete(path);
      await cache.put(path, kept(bytes, response.headers));
    } catch (e) {
      if (e && e.name === 'QuotaExceededError') {
        tooBig.set(build.id, Date.now());
        if (!have.has(PAGE)) await caches.delete(name);
        throw e;
      }
      failed.push(e);
    }
  }
  if (failed.length) throw failed[0];
  await cache.put(PAGE, kept(build.text, build.headers));
  // A newer one was asked for meanwhile, and this was thrown away.
  if (!(await caches.has(name))) return false;
  await writeJson(CURRENT, { id: build.id, js: build.js });
  await tidy();
  return true;
}

/** Make room before a new build: what was fetched of any other that never became whole, and
 *  in the old worker's cache, which kept every version there ever was, all but the last two
 *  (its page names one of them; a tab may still run the other). */
async function dropUnfinished() {
  for (const other of await caches.keys()) {
    if (!other.startsWith(BUILD)) continue;
    if (!(await (await caches.open(other)).match(PAGE, HOW))) await caches.delete(other);
  }
  if (!(await caches.has(LEGACY))) return;
  const old = await caches.open(LEGACY);
  const kept = await old.keys(); // Oldest first.
  for (const type of ['.js', '.wasm']) {
    const files = kept.filter((request) => new URL(request.url).pathname.endsWith(type));
    for (const request of files.slice(0, -2)) await old.delete(request);
  }
}

/** Drop every build that is neither current nor the one some open tab was loaded from. */
async function tidy() {
  const current = await readJson(CURRENT);
  if (!current) return;
  const open = new Set(
    (await self.clients.matchAll({ includeUncontrolled: true, type: 'window' })).map((c) => c.id),
  );
  const meta = await caches.open(META);
  const used = new Set();
  for (const request of await meta.keys()) {
    const path = new URL(request.url).pathname;
    if (!path.startsWith(TAB)) continue;
    const tab = await readJson(path);
    const id = path.slice(TAB.length);
    if (tab && (open.has(id) || (!tab.up && Date.now() - tab.at < OPENING_MS))) {
      used.add(tab.js);
      open.delete(id);
    } else {
      await meta.delete(request);
    }
  }
  used.delete(current.js); // Those have it.
  for (const name of await caches.keys()) {
    // A tab that never said what it was loaded from is one from before this worker.
    if (name === LEGACY ? open.size : !name.startsWith(BUILD) || name === BUILD + current.id) continue;
    const cache = await caches.open(name);
    // What was fetched of one that is not whole is for the next try ([`dropUnfinished`]).
    if (name !== LEGACY && !(await cache.match(PAGE, HOW))) continue;
    const needed = await Promise.all([...used].map((js) => cache.match(js, HOW)));
    if (!needed.some(Boolean)) await caches.delete(name);
  }
}

/** Tab `id` was loaded from the build of `js`. `up`: it runs, and is listed until it is gone. */
const noteTab = (id, js, up) => (id ? writeJson(TAB + id, { js, up, at: Date.now() }).catch(() => {}) : null);

// ── Answering ────────────────────────────────────────────────────────────────

/** What the server says to a page load: `{ build }`, `{ response }` (not a page of ours),
 *  or null (no answer). */
async function askPage(request) {
  let response;
  try {
    response = await fetch(request);
    if ((response.headers.get('content-type') || '').includes('text/html')) {
      // By what it holds, not by its status: a host may call the app's own pages 404.
      const build = response.status < 500 && (await buildOf(await response.clone().text(), response.headers));
      if (build) return { build };
    }
  } catch {
    return null; // Or it broke off.
  }
  return { response };
}

async function openPage(event) {
  const { request } = event;
  const id = event.resultingClientId;
  const show = async (shown) => {
    await noteTab(id, shown.js);
    return kept(shown.text, shown.headers);
  };
  const asked = askPage(request);
  // Whatever is shown, a new build that was answered is kept.
  event.waitUntil(asked.then((answer) => answer && answer.build && keep(answer.build).done));

  const here = await storedPage();
  // What the old worker kept may lack files: only for when there is no answer at all.
  const whole = here && here.id;
  const answer = await (whole ? Promise.race([asked, sleep(PATIENCE_MS, null)]) : asked);
  if (answer && answer.build) {
    const { build } = answer;
    if (whole && here.id !== build.id) {
      const there = await Promise.race([keep(build).there, sleep(PATIENCE_MS, false)]);
      if (!there) return show(here);
    }
    return show(build);
  }
  if (answer) {
    const { response } = answer;
    // Sent elsewhere, or a file opened by itself: not the app's to answer.
    const file = /\.\w+$/.test(new URL(request.url).pathname);
    if (!here || file || response.type === 'opaqueredirect') return response;
  }
  return here ? show(here) : Response.error();
}

async function openFile(event, path) {
  const tab = event.clientId && (await readJson(TAB + event.clientId));
  const stored = await storedFile(path, tab && tab.js);
  if (stored) {
    // A name with no hash in it may hold something new.
    if (stored.newest && !/-[0-9a-f]{8,}(_bg)?\.\w+$/.test(path)) {
      event.waitUntil(renew(path, stored.name).catch(() => {}));
    }
    return stored.file;
  }
  for (const entry of fetching.values()) {
    await entry.asked;
    const response = entry.files.has(path) && (await entry.files.get(path));
    if (plausible(path, response)) return response.clone();
  }
  return fetch(event.request);
}

async function renew(path, name) {
  const response = await fetch(path, { cache: 'no-cache', credentials: 'same-origin' });
  if (plausible(path, response) && (await caches.has(name))) {
    await (await caches.open(name)).put(path, kept(await response.arrayBuffer(), response.headers));
  }
}

/** A typeface, or the stylesheet that names it: from here if it is here. */
async function openFont(event) {
  const { request } = event;
  const asked = fetch(request).then(
    (response) => {
      if (response.ok) event.waitUntil(keepFont(request.url, response.clone()).catch(() => {}));
      return response;
    },
    () => null,
  );
  event.waitUntil(asked);
  const css = request.destination === 'style';
  let found = null;
  try {
    found = (await caches.has(FONTS)) && (await (await caches.open(FONTS)).match(request.url, HOW));
  } catch {
    // No storage.
  }
  if (found) return found;
  const nothing = css && sleep(FONT_CSS_MS, new Response('', { headers: { 'content-type': 'text/css' } }));
  return (await (css ? Promise.race([asked, nothing]) : asked)) || Response.error();
}

async function keepFont(url, response) {
  const cache = await caches.open(FONTS);
  await cache.put(url, response);
  const keys = await cache.keys(); // Oldest first.
  await Promise.all(keys.slice(0, -FONTS_KEPT).map((request) => cache.delete(request)));
}

/** Keep what the server has now, if it is not kept. */
async function refresh() {
  const answer = await askPage(new Request(PAGE, { cache: 'no-cache' }));
  if (answer && answer.build) await keep(answer.build).done;
}

self.addEventListener('install', (event) => {
  // Not whole within that time, or not at all: this worker is still better than none, and
  // tries again (the page asks it to once it runs).
  const kept = refresh().catch(() => {});
  event.waitUntil(Promise.race([kept, sleep(INSTALL_MS)]).then(() => self.skipWaiting()));
});

self.addEventListener('activate', (event) => event.waitUntil(self.clients.claim()));

self.addEventListener('message', (event) => {
  // From index.html: the build the tab was loaded from, when it opens and now and again.
  if (!event.data || typeof event.data.loaded !== 'string') return;
  const noted = noteTab(event.source && event.source.id, event.data.loaded, true);
  event.waitUntil(
    Promise.resolve(noted)
      .then(refresh)
      .then(() => locked(tidy))
      .catch(() => {}),
  );
});

self.addEventListener('fetch', (event) => {
  const { request } = event;
  const url = new URL(request.url);
  if (request.method !== 'GET') return;
  if (/^https:\/\/fonts\.(googleapis|gstatic)\.com$/.test(url.origin)) {
    // One asked for without CORS can be neither read nor counted: left to the browser.
    if (request.mode === 'cors') event.respondWith(openFont(event));
    return;
  }
  if (url.origin !== self.location.origin) return;
  if (url.pathname.startsWith('/api/')) return;
  if (request.mode === 'navigate') event.respondWith(openPage(event));
  else event.respondWith(openFile(event, url.pathname));
});
