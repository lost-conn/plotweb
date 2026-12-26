import { test as base, expect, Browser, BrowserContext, Page } from "@playwright/test";
import {
  addChapter,
  binderReady,
  chapterTitles,
  createBook,
  createNote,
  deleteChapter,
  dragChapter,
  importChapters,
  login,
  noteRow,
  openBetaReadersPane,
  openChapter,
  openNote,
  registerNewUser,
  renameChapter,
  returnChrome,
  seedNote,
  serverChapterId,
  uniqueUser,
  unsentLabels,
} from "./helpers";
import { menu, row } from "./binder-helpers";
import { FLIPS, GIT } from "./switches";
import { realBuild, Site } from "./site";

/**
 * A day without a connection: the real app from its own host (`site.ts`), which is then
 * taken away altogether, page and API alike, and brought back. `app-shell.spec.ts` has what
 * the service worker does, `open-offline.spec.ts` who is signed in.
 */

base.skip(FLIPS || GIT, "on the ordinary server: run `npm test`");

const test = base.extend<{ site: Site; context: BrowserContext }>({
  site: async ({}, use) => {
    const site = await new Site().up();
    site.files = realBuild();
    await use(site);
    await site.down();
  },
  context: async ({ browser, site }, use) => {
    const context = await browser.newContext({ baseURL: site.url, viewport: { width: 1400, height: 900 } });
    await use(context);
    await context.close();
  },
});

const EDITOR = "#editor-main [data-pm-editor]";
const NOTE = "#note-editor-main [data-pm-editor]";
const offline = (page: Page) => page.locator("#opened-offline");

/** The bodies this device stores. */
const storedBodies = (page: Page) =>
  page.evaluate(async () => {
    const found = new Set<string>();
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
        for (const k of keys) {
          const doc = /^((?:chapter|note|node):[0-9a-f-]+)\/server-fingerprint$/.exec(String(k));
          if (doc) found.add(doc[1]);
        }
      }
      db.close();
    }
    return found.size;
  });

/** A project "Salt" (One, Two, Three; the note Mara), opened once: nothing of it but its page. */
async function salt(page: Page) {
  const user = await registerNewUser(page, uniqueUser("day"));
  const id = await createBook(page, "Salt");
  const ids = await importChapters(page, id, [
    { title: "One", paragraphs: ["Salt is what the sea leaves. A lantern."] },
    { title: "Two", paragraphs: ["Nobody opened this here. A lantern."] },
    { title: "Three", paragraphs: ["Nor this. One lantern, two lanterns."] },
  ]);
  await seedNote(page, id, "Mara", "Mara keeps the light.");
  await page.goto(`/project/${id}`);
  await binderReady(page);
  await expect(noteRow(page, "Mara")).toBeVisible({ timeout: 15_000 });
  // Long before the first minute is over, and without any of it being opened.
  await expect.poll(() => storedBodies(page), { timeout: 25_000 }).toBe(4);
  // And the app itself.
  await expect.poll(() => page.evaluate(async () => !!(await caches.match("/current", { cacheName: "plotweb-meta" }))), { timeout: 60_000 }).toBe(true);
  return { user, id, ids };
}

async function gone(page: Page, site: Site) {
  await site.down();
  await page.goto("/");
  await expect(offline(page)).toBeVisible({ timeout: 20_000 });
  await page.locator(".shelf .bk", { hasText: "Salt" }).first().click();
  await binderReady(page);
}

async function back(page: Page, site: Site) {
  await site.up();
  await page.evaluate(() => window.dispatchEvent(new Event("online")));
  await expect(offline(page)).toHaveCount(0, { timeout: 20_000 });
}

async function write(page: Page, editor: string, words: string) {
  await page.locator(editor).click();
  await page.keyboard.press("Control+End");
  await page.keyboard.type(words);
}

const content = async (page: Page, id: string, kind: string, node: string) =>
  JSON.stringify((await (await page.request.get(`/api/books/${id}/${kind}/${node}`)).json()).content ?? "");

test("a project opened once is all here: chapters and notes never opened, read, searched and replaced in", async ({ page, site }) => {
  test.setTimeout(240_000);
  const { id, ids } = await salt(page);
  await gone(page, site);
  await openChapter(page, "Two");
  await expect(page.locator(EDITOR)).toContainText("Nobody opened this here.");
  await returnChrome(page);
  await openNote(page, "Mara");
  await expect(page.locator(NOTE)).toContainText("Mara keeps the light.");
  await returnChrome(page);

  await openChapter(page, "One");
  await page.keyboard.press("Control+Shift+F");
  await page.locator("#find-query").fill("lantern");
  await expect(page.locator(".find-count")).toContainText("4", { timeout: 15_000 });
  await expect(page.locator(".find-group")).toHaveCount(3);
  await page.locator("#find-replace").fill("lamp");
  await page.getByRole("button", { name: "Replace all in book" }).click();
  await page.locator(".rinch-modal__body:visible, [role=dialog]:visible").getByRole("button", { name: /Replace/ }).last().click();
  await expect(page.locator(".find-count")).toHaveText("No matches", { timeout: 30_000 });
  await page.keyboard.press("Escape");

  await back(page, site);
  for (const node of ids) {
    await expect.poll(() => content(page, id, "chapters", node), { timeout: 40_000 }).toContain("lamp");
    expect(await content(page, id, "chapters", node)).not.toContain("lantern");
  }
  await expect.poll(() => unsentLabels(page), { timeout: 20_000 }).toEqual([]);
});

/** Another device of the same account, at the test server itself. */
async function elsewhere(browser: Browser, user: { username: string; password: string }) {
  const context = await browser.newContext({ baseURL: "http://localhost:3000", viewport: { width: 1400, height: 900 } });
  const page = await context.newPage();
  await page.goto("/login");
  await login(page, user.username, user.password);
  await expect(page.locator(".shelf .bk", { hasText: "Salt" }).first()).toBeVisible({ timeout: 15_000 });
  return page;
}

test("a day's work with no server, and another device's meanwhile: both end the same, with all of it", async ({ page, site, browser }) => {
  test.setTimeout(300_000);
  const { user, id, ids } = await salt(page);
  await gone(page, site);

  // Here: text in a chapter never opened, a new chapter and note with text, a rename, a
  // move, a deletion.
  await openChapter(page, "Two");
  await write(page, EDITOR, " Written on the train.");
  await returnChrome(page);
  await addChapter(page, "Four");
  await openChapter(page, "Four");
  await write(page, EDITOR, "Begun on the train.");
  await returnChrome(page);
  await createNote(page, "Harbour");
  await openNote(page, "Harbour");
  await write(page, NOTE, "Noted on the train.");
  await returnChrome(page);
  await renameChapter(page, "One", "Salt marsh");
  await dragChapter(page, "Four", "before", "Two");
  await expect.poll(() => chapterTitles(page)).toEqual(["Salt marsh", "Four", "Two", "Three"]);
  await deleteChapter(page, "Three");

  // There: the same chapter, the first one, and a note.
  const other = await elsewhere(browser, user);
  await other.goto(`/project/${id}`);
  await openChapter(other, "Two");
  await write(other, EDITOR, " Written at the desk.");
  await returnChrome(other);
  await openChapter(other, "One");
  await write(other, EDITOR, " Added at the desk.");
  await returnChrome(other);
  await createNote(other, "Tides");
  await expect.poll(() => unsentLabels(other), { timeout: 20_000 }).toEqual([]);

  // A start in between loses none of it.
  await page.reload();
  await binderReady(page);
  expect(await chapterTitles(page)).toEqual(["Salt marsh", "Four", "Two"]);

  await back(page, site);
  for (const device of [page, other]) {
    await expect.poll(() => chapterTitles(device), { timeout: 90_000 }).toEqual(["Salt marsh", "Four", "Two"]);
    for (const note of ["Harbour", "Tides", "Mara"]) await expect(noteRow(device, note)).toBeVisible({ timeout: 30_000 });
  }
  await expect.poll(() => unsentLabels(page), { timeout: 30_000 }).toEqual([]);
  const four = await serverChapterId(page, id, "Four");
  const two = await content(page, id, "chapters", ids[1]);
  for (const words of ["Nobody opened this here.", "Written on the train.", "Written at the desk."]) {
    expect(two.split(words).length - 1, words).toBe(1);
  }
  expect(await content(page, id, "chapters", ids[0])).toContain("Added at the desk.");
  expect(await content(page, id, "chapters", four)).toContain("Begun on the train.");
  for (const device of [page, other]) {
    await openChapter(device, "Two");
    for (const words of ["Written on the train.", "Written at the desk."]) {
      await expect(device.locator(EDITOR)).toContainText(words, { timeout: 70_000 });
    }
    await expect(device.locator(".rescued")).toHaveCount(0);
  }
  await other.context().close();
});

test("what needs the server says so: versions, reader links, preview, export, a new project", async ({ page, site }) => {
  test.setTimeout(240_000);
  await salt(page);
  await gone(page, site);
  await page.locator("[aria-label=History]:visible").first().click();
  await expect(page.locator("#history-failed:visible")).toContainText("Versions are kept on the server");
  await expect(page.locator("#history-failed:visible")).toContainText("could not be reached");
  await expect(page.locator("body")).not.toContainText("No history available.");

  await openBetaReadersPane(page);
  await expect(page.locator(".beta-links-none:visible").first()).toContainText("kept on the server");

  // Refused at once: the page has not heard from the server.
  await row(page, "Salt").locator(".brow").click();
  await page.getByRole("button", { name: "Export", exact: true }).first().click();
  const sheet = page.locator(".pw-sheet-body:visible");
  await sheet.getByRole("button", { name: /^Export/ }).last().click();
  await expect(sheet).toContainText("Exporting needs a connection.", { timeout: 5_000 });
  await page.keyboard.press("Escape");
  await expect(sheet).toHaveCount(0);
  await page.getByRole("button", { name: "Import", exact: true }).first().click();
  const chooser = page.waitForEvent("filechooser");
  await sheet.getByText("Click to select file").click();
  await (await chooser).setFiles({ name: "x.md", mimeType: "text/markdown", buffer: Buffer.from("# A\n\nb\n") });
  await expect(sheet).toContainText("PlotWeb could not be reached.");
  await expect(sheet).not.toContainText("JsValue");
  await page.keyboard.press("Escape");
  await expect(sheet).toHaveCount(0);
  await menu(page, "Salt", "Draft 2 from this manuscript");
  await sheet.getByRole("button", { name: "Make the copy" }).click();
  await expect(sheet).toContainText("Duplicating needs a connection.", { timeout: 5_000 });
  await page.keyboard.press("Escape");
  await expect(sheet).toHaveCount(0);

  // The project's own settings are the server's: what was typed stays.
  await page.locator(".book-sidebar .ws-book").click();
  await sheet.locator("input[placeholder='Project title']").fill("Salted");
  await sheet.getByRole("button", { name: "Save" }).click();
  await expect(page.locator("#book-settings-error")).toContainText("The settings were not saved.");
  await expect(sheet.locator("input[placeholder='Project title']")).toHaveValue("Salted");
  // The versions come by themselves once asked for again with a connection.
  await back(page, site);
  await sheet.getByRole("button", { name: "Save" }).click();
  await expect(sheet).toHaveCount(0, { timeout: 15_000 });
  await expect(page.locator(".ws-book-title")).toHaveText("Salted");
  await page.locator("[aria-label=History]:visible").first().click();
  await expect(page.locator("#history-failed")).toHaveCount(0);
});

test("a connection that hangs does not keep the text from the author", async ({ page, site }) => {
  test.setTimeout(240_000);
  const { ids } = await salt(page);
  // Every request is taken and none answered.
  await page.context().route(/\/api\//, () => {});
  const from = Date.now();
  await openChapter(page, "Two");
  await expect(page.locator(EDITOR)).toContainText("Nobody opened this here.", { timeout: 10_000 });
  expect(Date.now() - from).toBeLessThan(15_000);
  expect(ids.length).toBe(3);
  await page.context().unrouteAll({ behavior: "ignoreErrors" });
});
