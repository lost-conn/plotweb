import { test, expect, Page } from "@playwright/test";
import { createBook, createNote, importChapters, noteRow, openChapter, renameNote, returnChrome, unsentLabels } from "./helpers";
import { binderBook, menu, row, serverSections } from "./binder-helpers";
import { FLIPS, GIT } from "./switches";

/**
 * This device cannot store the author's work for a while (its storage is full): nothing is
 * lost, it is stored as soon as it can be with no further edit, it is sent meanwhile, and
 * the author is told while it lasts (`local_book::Persister`, `unstored.rs`).
 */

test.skip(FLIPS || GIT, "on the ordinary server: run `npm test`");

const BOOK = ["One", "Two", "Three"].map((title) => ({ title, paragraphs: [`${title}.`] }));
const KEPT = "plotweb_typing/";
const PROJECT_SYNC = /\/sync\/project:/;

/** From `full` on, in every page of the context, no key `full` matches can be stored. */
async function fillable(page: Page) {
  await page.context().addInitScript(() => {
    const put = IDBObjectStore.prototype.put;
    IDBObjectStore.prototype.put = function (this: IDBObjectStore, value: unknown, key?: IDBValidKey) {
      const full = localStorage.getItem("test_full");
      if (full && new RegExp(full).test(String(key))) {
        (window as any).refused = ((window as any).refused ?? 0) + 1;
        throw new DOMException("The storage is full.", "QuotaExceededError");
      }
      return put.call(this, value, key);
    };
  });
}

const full = (page: Page, keys = "^project:") => page.evaluate((k) => localStorage.setItem("test_full", k), keys);
const room = (page: Page) => page.evaluate(() => localStorage.removeItem("test_full"));
const refused = (page: Page) => expect.poll(() => page.evaluate(() => (window as any).refused ?? 0)).toBeGreaterThan(0);
const kept = (page: Page) =>
  page.evaluate((p) => Object.keys(localStorage).filter((k) => k.startsWith(p)).length, KEPT);
const told = (page: Page) => page.locator(".not-stored");

/** Nothing is left waiting: no entry, nothing marked unsent, nothing said. */
async function settled(page: Page) {
  await expect.poll(() => kept(page)).toBe(0);
  await expect.poll(() => unsentLabels(page), { timeout: 20_000 }).toEqual([]);
  await expect(told(page)).toHaveCount(0);
}

async function rename(page: Page, title: string, to: string) {
  await menu(page, title, "Rename");
  const input = page.locator("#binder input#chapter-inline-title");
  await expect(input).toBeFocused();
  await input.fill(to);
  await input.press("Enter");
}

/** To the dashboard inside the app: the page is not loaded again. */
async function leave(page: Page) {
  await page.locator('.ws-tools .tool[data-tip="All projects"]').click();
  await expect(page.locator(".shelf .bk").first()).toBeVisible();
}

const open = (page: Page, title: string) =>
  page.locator(".shelf .bk", { has: page.locator(".bk-meta-title", { hasText: title }) }).first().click();

test("a rename the device could not store is stored once it can be, with no other edit", async ({ page }) => {
  test.setTimeout(120_000);
  await fillable(page);
  await binderBook(page, "Full", BOOK);
  await createNote(page, "Ada");
  await settled(page);
  // The server out of reach throughout: an exchange with it would store the project again.
  await page.route(PROJECT_SYNC, (route) => route.abort());
  await full(page);
  await renameNote(page, "Ada", "Ada Lovelace");
  await refused(page);
  await expect(told(page)).toHaveCount(1);
  await expect(told(page)).toContainText("the server doesn\u2019t have them");
  await room(page);
  await expect(told(page)).toHaveCount(0, { timeout: 70_000 });
  expect(await kept(page)).toBe(0);
  // Nothing is kept over this reload: what shows after it is what the device had stored.
  await page.evaluate((prefix) => {
    const set = Storage.prototype.setItem;
    Storage.prototype.setItem = function (key: string, value: string) {
      if (!key.startsWith(prefix)) set.call(this, key, value);
    };
  }, KEPT);
  await page.reload();
  await expect(noteRow(page, "Ada Lovelace")).toBeVisible({ timeout: 30_000 });
});

test("the message says when the server has what this device cannot store", async ({ page }) => {
  test.setTimeout(120_000);
  await fillable(page);
  await binderBook(page, "Told", BOOK);
  await settled(page);
  await page.route(PROJECT_SYNC, (route) => route.abort());
  await full(page);
  await rename(page, "One", "First");
  await expect(told(page)).toContainText("the server doesn\u2019t have them");
  await page.unroute(PROJECT_SYNC);
  await expect(told(page)).toContainText("The server has them", { timeout: 40_000 });
  await expect(told(page)).toHaveCount(1);
  await room(page);
  await expect(told(page)).toHaveCount(0, { timeout: 70_000 });
  await settled(page);
});

test("leaving for the dashboard and coming back keeps it, and the server gets it", async ({ page }) => {
  test.setTimeout(120_000);
  await fillable(page);
  const id = await binderBook(page, "Back", BOOK);
  await settled(page);
  await page.route(PROJECT_SYNC, (route) => route.abort());
  await full(page);
  await rename(page, "One", "First");
  await refused(page);
  await leave(page);
  await expect(told(page)).toHaveCount(1);
  await open(page, "Back");
  await expect(row(page, "Two")).toBeVisible({ timeout: 30_000 });
  await expect(row(page, "First")).toBeVisible();
  await page.unroute(PROJECT_SYNC);
  await expect.poll(() => serverSections(page, id), { timeout: 60_000 }).toEqual(["First", "Two", "Three"]);
  await room(page);
  await expect(told(page)).toHaveCount(0, { timeout: 70_000 });
  await settled(page);
});

test("opening another project keeps it, and the server gets it", async ({ page }) => {
  test.setTimeout(120_000);
  await fillable(page);
  const id = await binderBook(page, "Left", BOOK);
  await settled(page);
  await leave(page);
  const other = await createBook(page, "Other");
  await importChapters(page, other, [{ title: "Elsewhere", paragraphs: ["x"] }]);
  await leave(page);
  await open(page, "Left");
  await expect(row(page, "One")).toBeVisible({ timeout: 30_000 });
  await page.route(PROJECT_SYNC, (route) => route.abort());
  await full(page, `^project:${id}`);
  await rename(page, "One", "First");
  await refused(page);
  await leave(page);
  await open(page, "Other");
  await expect(row(page, "Elsewhere")).toBeVisible({ timeout: 30_000 });
  await page.unroute(PROJECT_SYNC);
  // Still not storable here: sent all the same.
  await expect.poll(() => serverSections(page, id), { timeout: 60_000 }).toEqual(["First", "Two", "Three"]);
  await room(page);
  await expect(told(page)).toHaveCount(0, { timeout: 70_000 });
  await settled(page);
});

test("signing out keeps it for the next sign-in", async ({ page }) => {
  test.setTimeout(120_000);
  await fillable(page);
  const id = await binderBook(page, "Out", BOOK);
  const { username } = await (await page.request.get("/api/auth/me")).json();
  await settled(page);
  await page.route(PROJECT_SYNC, (route) => route.abort());
  await full(page);
  await rename(page, "One", "First");
  await refused(page);
  await leave(page);
  await page.locator(".dash-topbar-right .dash-logout").click();
  await expect(page).toHaveURL(/\/login/);
  await expect(told(page)).toHaveCount(0);
  await room(page);
  await page.unroute(PROJECT_SYNC);
  await page.locator("input[placeholder='Your username']").fill(username);
  await page.locator("input[placeholder='Your password']").fill("password123");
  await page.getByRole("button", { name: "Sign in" }).click();
  await expect(page.locator(".shelf .bk").first()).toBeVisible();
  await expect.poll(() => serverSections(page, id), { timeout: 40_000 }).toEqual(["First", "Two", "Three"]);
  await settled(page);
});

test("a change kept over a reload is taken in as soon as there is room", async ({ page }) => {
  test.setTimeout(120_000);
  await fillable(page);
  const id = await binderBook(page, "Again", BOOK);
  await settled(page);
  await page.route(PROJECT_SYNC, (route) => route.abort());
  await full(page);
  await rename(page, "One", "First");
  await refused(page);
  await page.goto("/");
  await expect(page.locator(".shelf .bk").first()).toBeVisible();
  await refused(page);
  expect(await kept(page)).toBe(1);
  await page.unroute(PROJECT_SYNC);
  await room(page);
  // Its project is not opened, nor the page loaded, again.
  await expect.poll(() => serverSections(page, id), { timeout: 70_000 }).toEqual(["First", "Two", "Three"]);
  await settled(page);
});

test("words the device could not store are not lost by leaving the chapter", async ({ page }) => {
  test.setTimeout(150_000);
  await fillable(page);
  const id = await binderBook(page, "Words", BOOK);
  const editor = page.locator("#editor-main [data-pm-editor]");
  await openChapter(page, "One");
  await page.waitForTimeout(2_500);
  await settled(page);
  await page.route(/\/sync\//, (route) => route.abort());
  await full(page, "^chapter:");
  await editor.click();
  await page.keyboard.press("Control+End");
  await page.keyboard.type(" Written with no room.");
  await refused(page);
  await expect(told(page)).toHaveCount(1);
  await returnChrome(page);
  await openChapter(page, "Two");
  await expect(editor).toContainText("Two.");
  await openChapter(page, "One");
  await expect(editor).toContainText("Written with no room.");
  await returnChrome(page);
  await openChapter(page, "Two");
  await expect(editor).toContainText("Two.");
  await page.unroute(/\/sync\//);
  const text = async () => JSON.stringify(await (await page.request.get(`/api/books/${id}/sections`)).json());
  await expect.poll(text, { timeout: 60_000 }).toContain("Written with no room.");
  await room(page);
  await expect(told(page)).toHaveCount(0, { timeout: 70_000 });
  await settled(page);
  expect((await text()).split("Written with no room.").length).toBe(2);
  await page.route(/\/sync\//, (route) => route.abort());
  await page.reload();
  await openChapter(page, "One");
  await expect(editor).toContainText("Written with no room.");
});
