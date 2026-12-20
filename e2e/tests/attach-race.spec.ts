import { test, expect, Page } from "@playwright/test";
import {
  chapterRow,
  createBook,
  createNote,
  importChapters,
  noteRow,
  openChapter,
  openNote,
  registerNewUser,
  returnChrome,
  unsentLabels,
} from "./helpers";

/**
 * A pane that moves on while a scene is still being attached (phase P, P10b; review round
 * 1, `docs/phase-p10-panes.md` §18 item 19).
 *
 * Opening a scene puts the device's stored copy in the editor and then compacts it: the
 * edits in its log are folded into one snapshot, read from the editor, and the log is swept.
 * Every store call in between is a real wait, and the author may have clicked something else
 * by then. The compaction used to take the editor's snapshot all the same: the next
 * document's, or none yet, in place of the scene's text, the unsent edits swept with the
 * log.
 *
 * The race is held open, not timed: the page's IndexedDB is wrapped so that one read of one
 * document is answered only when the test says so, and the network is let through the same
 * way.
 */

test.use({ serviceWorkers: "block" }); // One would fetch out of `page.route`'s sight.

declare global {
  interface Window {
    __idb: { key: string; nth: number; seen: number; held: boolean; release?: () => void; fail?: string };
  }
}

/** Wrap the page's IndexedDB reads (before the app opens it). */
async function wrapStore(page: Page) {
  await page.addInitScript(() => {
    window.__idb = { key: "", nth: -1, seen: 0, held: false };
    const get = IDBObjectStore.prototype.get;
    IDBObjectStore.prototype.get = function (key: IDBValidKey | IDBKeyRange) {
      const gate = window.__idb;
      if (gate.fail && String(key).startsWith(gate.fail)) throw new DOMException("refused by the test", "UnknownError");
      const request = get.call(this, key);
      if (String(key) !== gate.key || gate.seen++ !== gate.nth) return request;
      // This one: its answer waits for `release`.
      let handler: ((this: IDBRequest, event: Event) => unknown) | null = null;
      let answer: Event | null = null;
      let open = false;
      Object.defineProperty(request, "onsuccess", { get: () => handler, set: (h) => (handler = h) });
      request.addEventListener("success", (event) => {
        if (open) handler?.call(request, event);
        else answer = event;
      });
      gate.release = () => {
        open = true;
        if (answer) handler?.call(request, answer);
      };
      gate.held = true;
      return request;
    };
  });
}

/** Hold the `nth` read of `doc`'s manifest from now on. */
const hold = (page: Page, doc: string, nth: number) =>
  page.evaluate(([key, nth]) => {
    window.__idb = { key, nth, seen: 0, held: false };
  }, [`${doc}/manifest`, nth] as const);
const held = (page: Page) => expect.poll(() => page.evaluate(() => window.__idb.held), { timeout: 15_000 }).toBe(true);
/** Let it go, and wait for every step that holds or waits for `doc`'s lock to end. */
const release = (page: Page, doc: string) =>
  page.evaluate(async (doc) => {
    window.__idb.release!();
    await navigator.locks.request(`plotweb-store/${doc}`, async () => {});
  }, doc);

/**
 * The attach reads the manifest twice to load the stored copy (0, 1), twice more in its
 * compaction before it asks the editor for a snapshot (2, 3), and once to publish that
 * snapshot (4).
 */
const IN_COMPACTION = 2;

const editor = (page: Page) => page.locator("#editor-main");

async function type(page: Page, text: string) {
  await editor(page).locator("[data-pm-editor]").click();
  await page.keyboard.press("Control+End");
  await page.keyboard.type(` ${text}`);
  await expect(editor(page)).toContainText(text);
  await returnChrome(page);
}

/**
 * Type `text` into the open scene with nothing of it reaching the server, then `leave` it:
 * it is in the stored copy's log, on this device only. Returns what lets the server answer.
 *
 * Resolves once the scene's delivery as a closed body has read the store and waits for the
 * server, so that what reads the document next is the attach.
 */
async function typeUnsent(page: Page, doc: string, text: string, leave: (page: Page) => Promise<void>) {
  let open!: () => void;
  const opened = new Promise<void>((r) => (open = r));
  let asked = 0;
  await page.route(new RegExp(`/sync/${doc}`), async (route) => {
    asked++;
    await opened;
    await route.continue();
  });
  await type(page, text);
  // The editor's own exchange, 1.5s after the last key; the delivery's comes as long after
  // the scene is left.
  await expect.poll(() => asked, { timeout: 15_000 }).toBe(1);
  await leave(page);
  await expect.poll(() => asked, { timeout: 15_000 }).toBe(2);
  return open;
}

/** A project with the scenes Harbour and Cliff and the note Ines, Harbour synced. */
async function project(page: Page) {
  await wrapStore(page);
  await registerNewUser(page);
  const bookId = await createBook(page, "Attach race");
  const [harbour] = await importChapters(page, bookId, [
    { title: "Harbour", paragraphs: ["Start."] },
    { title: "Cliff", paragraphs: ["Cliff text."] },
  ]);
  await createNote(page, "Ines");
  const onServer = async () =>
    JSON.stringify(await (await page.request.get(`/api/books/${bookId}/chapters/${harbour}`)).json());
  await openChapter(page, "Harbour");
  await expect(editor(page)).toContainText("Start.");
  await type(page, "Synced.");
  await expect.poll(onServer, { timeout: 30_000 }).toContain("Synced.");
  const doc = `chapter:${harbour}`;
  await expect.poll(() => unsentLabels(page), { timeout: 30_000 }).not.toContain(doc);
  return { doc, onServer };
}

for (const away of ["note", "scene"] as const) {
  const leave = async (page: Page) => {
    await returnChrome(page);
    if (away === "note") await openNote(page, "Ines");
    else {
      await openChapter(page, "Cliff");
      await expect(editor(page)).toContainText("Cliff text.");
    }
  };

  test(`unsent typing survives its scene being left for a ${away} while it is attached`, async ({ page }) => {
    test.setTimeout(120_000);
    const { doc, onServer } = await project(page);

    const open = await typeUnsent(page, doc, "Typed and unsent.", leave);

    await hold(page, doc, IN_COMPACTION);
    await chapterRow(page, "Harbour").locator(".brow").click();
    await held(page);
    await leave(page);
    await release(page, doc);

    await openChapter(page, "Harbour");
    await expect(editor(page)).toContainText("Start. Synced. Typed and unsent.");
    await expect(editor(page)).not.toContainText("Cliff text.");
    open();
    await expect.poll(onServer, { timeout: 60_000 }).toContain("Typed and unsent.");
    expect(await onServer()).not.toContain("Cliff text.");
  });

  test(`typing while a scene is attached is sent though the pane left for a ${away}`, async ({ page }) => {
    test.setTimeout(120_000);
    const { doc, onServer } = await project(page);
    await leave(page);

    await hold(page, doc, IN_COMPACTION);
    await chapterRow(page, "Harbour").locator(".brow").click();
    await held(page);
    await type(page, "Typed during it.");
    await leave(page);
    await release(page, doc);

    // Without the scene being opened again, and well before the sweep that runs each minute.
    await expect.poll(onServer, { timeout: 20_000 }).toContain("Typed during it.");
    await expect.poll(() => unsentLabels(page), { timeout: 15_000 }).not.toContain(doc);
    await openChapter(page, "Harbour");
    await expect(editor(page)).toContainText("Start. Synced. Typed during it.");
  });

  test(`unsent typing and typing while a scene is attached are there on coming back from a ${away}`, async ({ page }) => {
    test.setTimeout(120_000);
    const { doc, onServer } = await project(page);
    const open = await typeUnsent(page, doc, "Typed and unsent.", leave);

    await hold(page, doc, IN_COMPACTION);
    await chapterRow(page, "Harbour").locator(".brow").click();
    await held(page);
    await type(page, "Typed during it.");
    await leave(page);
    // Back before the first attach is over: the second one waits for it, then reads.
    await chapterRow(page, "Harbour").locator(".brow").click();
    await expect(editor(page)).toContainText("Synced.");
    await release(page, doc);

    await expect(editor(page)).toContainText("Start. Synced. Typed and unsent. Typed during it.");
    await type(page, "And after.");
    open();
    await expect.poll(onServer, { timeout: 60_000 }).toContain("Typed and unsent. Typed during it. And after.");
  });
}

test("a scene whose attach failed is attached when it is opened again", async ({ page }) => {
  test.setTimeout(120_000);
  const { doc, onServer } = await project(page);
  await openNote(page, "Ines");
  await page.evaluate((doc) => {
    window.__idb.fail = `${doc}/`;
  }, doc);
  await openChapter(page, "Harbour");
  await expect(editor(page)).toContainText("Synced.");
  await page.waitForTimeout(500);
  await page.evaluate(() => {
    window.__idb.fail = undefined;
  });
  const again = page.waitForResponse((r) => r.url().endsWith(`/chapters/${doc.split(":")[1]}`));
  await chapterRow(page, "Harbour").locator(".brow").click();
  await again;
  await expect(editor(page)).toContainText("Synced.");
  await page.waitForTimeout(500);
  await type(page, "Typed after the retry.");
  await expect.poll(onServer, { timeout: 20_000 }).toContain("Typed after the retry.");
});

test("a note still being fetched does not pull the pane off the scene clicked after it", async ({ page }) => {
  await project(page);
  let open!: () => void;
  const opened = new Promise<void>((r) => (open = r));
  let asked = false;
  await page.route(/\/notes\/[0-9a-f-]{36}$/, async (route) => {
    asked = true;
    await opened;
    await route.continue();
  });
  await noteRow(page, "Ines").locator(".brow").click();
  await expect.poll(() => asked).toBe(true);
  await chapterRow(page, "Harbour").locator(".brow").click();
  const answered = page.waitForResponse(/\/notes\/[0-9a-f-]{36}$/);
  open();
  await answered;
  await page.waitForTimeout(500);
  await expect(page.locator("#note-editor-main")).toHaveCount(0);
  await expect(editor(page)).toContainText("Synced.");
});
