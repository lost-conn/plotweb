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
  seedNote,
  serverNotes,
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
  return { bookId, doc, onServer };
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

// ── Typing before the document is in the editor ──────────────────────────────
//
// A scene or note that is opened shows the text the server sent, then the document stored
// here takes its place, once the store and the document's lock answer. What was typed in
// between went with the text it was typed into: shown, called "Saved", and gone. The editor
// takes no typing until its document is in it, and all of it from then on, with no click.

/** Everything in this browser's store whose key starts with `prefix`. */
const keysUnder = (page: Page, prefix: string) =>
  page.evaluate(async (prefix) => {
    const found: string[] = [];
    for (const { name } of await indexedDB.databases()) {
      const db = await new Promise<IDBDatabase>((ok, no) => {
        const open = indexedDB.open(name!);
        open.onsuccess = () => ok(open.result);
        open.onerror = () => no(open.error);
      });
      for (const store of Array.from(db.objectStoreNames)) {
        const keys = await new Promise<IDBValidKey[]>((ok, no) => {
          const all = db.transaction(store).objectStore(store).getAllKeys();
          all.onsuccess = () => ok(all.result);
          all.onerror = () => no(all.error);
        });
        found.push(...keys.map(String).filter((k) => k.startsWith(prefix)));
      }
      db.close();
    }
    return found;
  }, prefix);

/** What `pane` holds, markup included, without the caret drawn over it. */
const holds = (pane: ReturnType<typeof editor>) =>
  pane.locator("[data-pm-editor]").evaluate((el) => {
    const copy = el.cloneNode(true) as Element;
    copy.querySelectorAll("[data-pm-caret]").forEach((caret) => caret.remove());
    return copy.innerHTML;
  });

/** Type and format in every way the page offers, into an editor that takes none of it. */
async function tryToEdit(page: Page, pane: ReturnType<typeof editor>) {
  const text = await holds(pane);
  const toolbar = page.locator(".toolbar:visible");
  await toolbar.getByRole("button", { name: "Heading 1" }).click();
  await pane.locator("[data-pm-editor]").click();
  await page.keyboard.press("Control+End");
  await page.keyboard.type("Typed early.");
  for (const key of ["Enter", "Backspace", "Control+b", "Control+z", "Control+Shift+KeyE"]) await page.keyboard.press(key);
  await page.evaluate(() => {
    const data = new DataTransfer();
    data.setData("text/plain", "Pasted early.");
    document.activeElement!.dispatchEvent(new ClipboardEvent("paste", { clipboardData: data, bubbles: true, cancelable: true }));
  });
  await page.keyboard.insertText("Composed early.");
  expect(await holds(pane)).toBe(text);
}

for (const kind of ["scene", "note"] as const) {
  for (const waits of ["its stored copy is read", "another tab holds its lock"] as const) {
    test(`a ${kind} takes typing as soon as its document is in, and none before, while ${waits}`, async ({ page }) => {
      test.setTimeout(120_000);
      const { bookId, doc: scene } = await project(page);
      const [ines] = await serverNotes(page, bookId, ["Ines"]);
      const pane = kind === "scene" ? editor(page) : page.locator("#note-editor-main");
      const says = page.locator(kind === "scene" ? ".save-indicator" : ".note-save-indicator");
      const doc = kind === "scene" ? scene : `note:${ines.id}`;
      const onServer = async () =>
        JSON.stringify(
          await (
            await page.request.get(`/api/books/${bookId}/${kind === "scene" ? "chapters" : "notes"}/${doc.split(":")[1]}`)
          ).json(),
        );
      const open = (page: Page) => (kind === "scene" ? openChapter(page, "Harbour") : openNote(page, "Ines"));
      if (kind === "note") {
        // Something stored for it to show.
        await open(page);
        await pane.locator("[data-pm-editor]").click();
        await page.keyboard.type("Start. Synced.");
        await returnChrome(page);
        await expect.poll(onServer, { timeout: 30_000 }).toContain("Synced.");
        await expect.poll(() => unsentLabels(page), { timeout: 30_000 }).not.toContain(doc);
      }
      await openChapter(page, "Cliff");
      await expect(editor(page)).toContainText("Cliff text.");

      let letGo: () => Promise<unknown>;
      if (waits === "its stored copy is read") {
        await hold(page, doc, 0);
        letGo = () => release(page, doc);
      } else {
        await page.evaluate(
          (doc) =>
            new Promise<void>((held) => {
              void navigator.locks.request(`plotweb-store/${doc}`, () => {
                held();
                return new Promise<void>((done) => (window.__idb.release = done));
              });
            }),
          doc,
        );
        letGo = () => release(page, doc);
      }
      await open(page);
      await expect(pane).toContainText("Start. Synced.");
      if (waits === "its stored copy is read") await held(page);

      await tryToEdit(page, pane);
      // It says what it is doing once that takes a while, and "Saved" of nothing typed.
      await expect(says).toHaveText("Opening\u2026");
      await page.waitForTimeout(3500); // Past both autosaves, which would say "Saved".
      await expect(says).toHaveText("Opening\u2026");

      // No click: the editor kept the keyboard, and the caret its place.
      await letGo();
      await expect(says).toHaveText("Saved");
      await page.keyboard.type(" Typed after.");
      await expect(pane).toContainText("Start. Synced. Typed after.");
      await expect.poll(onServer, { timeout: 30_000 }).toContain("Start. Synced. Typed after.");
      expect((await onServer()).split("Typed after.").length).toBe(2);
      expect(await onServer()).not.toContain("early");
      await expect.poll(() => unsentLabels(page), { timeout: 15_000 }).not.toContain(doc);
      await expect(says).toHaveText("Saved");
      expect(await keysUnder(page, "_rescue/")).toEqual([]);
      await page.reload();
      await open(page);
      await expect(pane).toContainText("Start. Synced. Typed after.");
    });
  }
}

test("nothing is typed into what a scene's fetched text is about to replace", async ({ page }) => {
  test.setTimeout(120_000);
  const { bookId, doc, onServer } = await project(page);
  const held: Array<() => void> = [];
  const hold = () =>
    page.route(new RegExp(`/api/books/[^/]+/chapters/${doc.split(":")[1]}$`), async (route) => {
      await new Promise<void>((go) => held.push(go));
      await route.continue();
    });
  // The page's first scene: an empty editor with nothing behind it, opened by the page's
  // stored layout as it loads (split panes are on by default since P10f, and the layout
  // left with Harbour in its pane). Then over another scene, opened by its row.
  for (const before of ["nothing", "Cliff"]) {
    if (before === "nothing") {
      await hold();
      await page.reload();
    } else {
      await page.reload();
      await openChapter(page, "Cliff");
      await expect(editor(page)).toContainText("Cliff text.");
      await expect.poll(() => unsentLabels(page), { timeout: 30_000 }).toEqual([]);
      await hold();
      await openChapter(page, "Harbour");
    }
    await expect.poll(() => held.length).toBe(1);
    await editor(page).locator("[data-pm-editor]").click();
    await page.keyboard.type("Typed early.");
    await expect(editor(page)).not.toContainText("early");
    await expect(page.locator(".save-indicator")).toHaveText("Opening\u2026");
    held.pop()!();
    await page.unrouteAll({ behavior: "wait" });
    await expect(editor(page)).toContainText("Start. Synced.");
    await expect(page.locator(".save-indicator")).toHaveText("Saved");
    await page.keyboard.type(`After ${before}. `);
    await expect.poll(onServer, { timeout: 30_000 }).toContain(`After ${before}. `);
    await returnChrome(page);
  }
  expect(await onServer()).not.toContain("early");
  const chapters = await (await page.request.get(`/api/books/${bookId}/sections`)).json();
  expect(JSON.stringify(chapters)).not.toContain("early");
});

test("a note with no body yet takes its first text once it is open", async ({ page }) => {
  test.setTimeout(120_000);
  const { bookId } = await project(page);
  const made = await page.request.post(`/api/books/${bookId}/notes`, { data: { title: "Bare" } });
  const doc = `note:${(await made.json()).id}`;
  await page.reload();
  await hold(page, doc, 0);
  await openNote(page, "Bare");
  await held(page);
  const pane = page.locator("#note-editor-main");
  await tryToEdit(page, pane);
  await release(page, doc);
  await expect(page.locator(".note-save-indicator")).toHaveText("Saved");
  await page.keyboard.type("Its first text.");
  await expect(pane).toContainText("Its first text.");
  const onServer = async () =>
    JSON.stringify(await (await page.request.get(`/api/books/${bookId}/notes/${doc.split(":")[1]}`)).json());
  await expect.poll(onServer, { timeout: 30_000 }).toContain("Its first text.");
  expect(await onServer()).not.toContain("early");
  expect(await keysUnder(page, "_rescue/")).toEqual([]);
});

test("a note opened again takes no typing while it is fetched", async ({ page }) => {
  test.setTimeout(120_000);
  const { bookId } = await project(page);
  const [ines] = await serverNotes(page, bookId, ["Ines"]);
  const doc = `note:${ines.id}`;
  const pane = page.locator("#note-editor-main");
  // Its attach fails, so clicking its row loads it again into the pane that shows it.
  await page.evaluate((doc) => (window.__idb.fail = `${doc}/`), doc);
  await openNote(page, "Ines");
  await expect(pane.locator("[data-pm-readonly]")).toHaveCount(0); // It has ended.
  await page.evaluate(() => (window.__idb.fail = undefined));
  let go!: () => void;
  const gate = new Promise<void>((ok) => (go = ok));
  await page.route(`**/notes/${ines.id}`, async (route) => {
    await gate;
    await route.continue();
  });
  await noteRow(page, "Ines").locator(".brow").click();
  await expect(page.locator(".note-save-indicator")).toHaveText("Opening\u2026");
  await tryToEdit(page, pane);
  go();
  await expect(pane.locator("[data-pm-readonly]")).toHaveCount(0);
  await page.keyboard.type("Typed after.");
  await expect(pane).toContainText("Typed after.");
  await expect(page.locator(".note-save-indicator")).toHaveText("Saved");
  await expect
    .poll(async () => (await page.request.get(`/api/books/${bookId}/notes/${ines.id}`)).text(), { timeout: 30_000 })
    .toContain("Typed after.");
});

// A node this device has nothing of to show instead: the book is on its old document, so it is
// a plain list of what the server names, and each row's text is the server's or nothing.
for (const kind of ["scene", "note"] as const) {
  test(`a ${kind} whose fetch fails does not go on opening, and its row opens it again`, async ({ page }) => {
    test.setTimeout(120_000);
    await wrapStore(page);
    await registerNewUser(page);
    const bookId = (await (await page.request.post("/api/books", { data: { title: "Unheld", description: "" } })).json()).id;
    await page.request.post(`/api/books/${bookId}/import/confirm`, {
      multipart: { file: { name: "seed.md", mimeType: "text/markdown", buffer: Buffer.from("# Harbour\n\nServed text.") } },
    });
    await seedNote(page, bookId, "Ines", "Served text.");
    await page.route(`**/api/books/${bookId}`, async (route) => {
      const response = await route.fetch();
      const { model: _model, binder: _binder, ...book } = await response.json();
      await route.fulfill({ response, json: book });
    });
    await page.route(/\/sync\//, (route) => route.abort());
    await page.goto(`/project/${bookId}`);
    const row = page.locator("#plain-list .plain-row", { hasText: kind === "scene" ? "Harbour" : "Ines" });
    const pane = page.locator(kind === "scene" ? "#editor-main" : "#note-editor-main");
    const says = page.locator(kind === "scene" ? ".save-indicator" : ".note-save-indicator");
    // Its attach fails, so its row loads it again into the pane that shows it. (A note's first
    // fetch leaves the pane on what it showed.)
    const id = await row.getAttribute("data-id", { timeout: 30_000 });
    await page.evaluate((doc) => (window.__idb.fail = doc), `${kind === "scene" ? "chapter" : "note"}:${id}/`);
    await row.click();
    await expect(pane).toContainText("Served text.");
    await page.waitForTimeout(500);
    await page.evaluate(() => (window.__idb.fail = undefined));

    let fail!: () => void;
    const gate = new Promise<void>((ok) => (fail = ok));
    const url = kind === "scene" ? /\/chapters\/[0-9a-f-]+$/ : /\/notes\/[0-9a-f-]+$/;
    await page.route(url, async (route) => {
      await gate;
      await route.abort();
    });
    await row.click();
    await expect(says).toHaveText("Opening\u2026");
    fail();
    await expect(page.locator(".structure-notice")).toContainText("could not be opened");
    await expect(says).not.toHaveText("Opening\u2026");
    await page.unroute(url);
    const again = page.waitForResponse((r) => url.test(new URL(r.url()).pathname) && r.ok());
    await row.click();
    await again;
    await expect(pane).toContainText("Served text.");
    await expect(says).not.toHaveText("Opening\u2026");
  });
}

test("an editor whose attach failed can be typed into, and is not called saved", async ({ page }) => {
  test.setTimeout(120_000);
  const { doc } = await project(page);
  await openNote(page, "Ines");
  await page.evaluate((doc) => {
    window.__idb.fail = `${doc}/`;
  }, doc);
  await openChapter(page, "Harbour");
  await expect(editor(page)).toContainText("Synced.");
  await expect(editor(page).locator("[data-pm-readonly]")).toHaveCount(0);
  await editor(page).locator("[data-pm-editor]").click();
  await page.keyboard.type("Typed with no document. ");
  await expect(editor(page)).toContainText("Typed with no document.");
  const says = page.locator(".save-indicator");
  await expect(says).toContainText("Unsaved");
  await page.waitForTimeout(3500);
  await expect(says).toContainText("Unsaved");
});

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
