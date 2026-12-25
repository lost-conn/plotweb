import { test, expect, Browser, BrowserContext, Page } from "@playwright/test";
import * as fs from "fs";
import * as path from "path";
import {
  binderReady,
  chapterRow,
  importChapters,
  createBook,
  login,
  noteRow,
  openChapter,
  openNote,
  registerNewUser,
  seedNote,
  serverNotes,
  typeInEditor,
  unsentLabels,
} from "./helpers";
import { chrome } from "./binder-helpers";
import { FLIPS, GIT } from "./switches";

/**
 * One text the server can no longer read (a bad disk, a write cut short) must not take the
 * project with it: `docs` in CLAUDE.md, "A body the server cannot read". The project opens,
 * the damaged text is said to be unreadable where it would be, and a device that holds it
 * puts it back, the damaged bytes kept.
 */

test.skip(FLIPS || GIT, "on the ordinary server: run `npm test`");

const CHAPTER = "#editor-main [data-pm-editor]";
const NOTE = "#note-editor-main [data-pm-editor]";
const DAMAGE = "no document at all, these bytes";

/** The server's canonical store (never a developer's own: the launch script publishes it). */
function store(): string {
  return path.join(fs.readFileSync(path.join(__dirname, "..", ".e2e-state"), "utf8").trim(), "crdt");
}

/** Overwrite the server's stored copy of one body, as damage on its disk would. */
function damage(doc: string) {
  const prefix = doc.replace(":", "%3A") + "%2F";
  const files = fs.readdirSync(store()).filter((f) => f.startsWith(prefix) && f.endsWith("%2Fsnapshot"));
  expect(files, `one stored copy of ${doc}`).toHaveLength(1);
  fs.writeFileSync(path.join(store(), files[0]), DAMAGE);
}

/** Whether the damaged bytes of `doc` are still where they were, and whether set aside. */
function bytesOf(doc: string) {
  const name = doc.replace(":", "%3A");
  const damaged = fs
    .readdirSync(store())
    .filter((f) => f.endsWith("snapshot") && f.includes(name))
    .filter((f) => fs.readFileSync(path.join(store(), f), "utf8") === DAMAGE);
  return {
    live: damaged.some((f) => f.startsWith(name)),
    kept: damaged.some((f) => f.startsWith("_quarantine")),
  };
}

const textOf = async (page: Page, book: string, what: string) => {
  const r = await page.request.get(`/api/books/${book}/${what}`);
  return r.ok() ? JSON.stringify((await r.json()).content) : `${r.status()}`;
};

/** A project of two chapters and a note, each opened once on this device; then its page left. */
async function project(page: Page) {
  const user = await registerNewUser(page);
  const book = await createBook(page, "The Salt Road");
  const chapters = await importChapters(page, book, [
    { title: "Harbour", paragraphs: ["Salt on the wind."] },
    { title: "Inland", paragraphs: ["The road climbs."] },
  ]);
  await seedNote(page, book, "Tides", "Twice a day.");
  const [note] = await serverNotes(page, book, ["Tides"]);
  await page.reload();
  await binderReady(page);
  await openChapter(page, "Harbour");
  await expect(page.locator(CHAPTER)).toContainText("Salt on the wind.");
  await openChapter(page, "Inland");
  await openNote(page, "Tides");
  await expect(page.locator(NOTE)).toContainText("Twice a day.");
  // Held here, and nothing of it unsent.
  await page.waitForTimeout(3000);
  await expect.poll(() => unsentLabels(page), { timeout: 20_000 }).toEqual([]);
  await page.goto("about:blank");
  return { user, book, harbour: chapters[0], inland: chapters[1], note: note.id as string };
}

async function freshDevice(browser: Browser, baseURL: string, user: { username: string; password: string }) {
  const context: BrowserContext = await browser.newContext();
  const page = await context.newPage();
  await page.goto(baseURL);
  await login(page, user.username, user.password);
  await expect(page.getByText(user.username).first()).toBeVisible();
  return page;
}

test("a device that holds the text puts it back, with nothing unsent and without opening it", async ({ page }) => {
  test.setTimeout(120_000);
  const p = await project(page);
  damage(`chapter:${p.harbour}`);
  damage(`note:${p.note}`);
  expect(await textOf(page, p.book, `chapters/${p.harbour}`)).toBe("500");

  await page.goto(`/project/${p.book}`);
  await binderReady(page);
  await expect(chapterRow(page, "Harbour")).toBeVisible();
  await expect(noteRow(page, "Tides")).toBeVisible();
  await expect.poll(() => textOf(page, p.book, `chapters/${p.harbour}`), { timeout: 30_000 }).toContain("Salt on the wind.");
  await expect.poll(() => textOf(page, p.book, `notes/${p.note}`), { timeout: 30_000 }).toContain("Twice a day.");
  await expect(page.locator(".structure-notice")).toContainText("put back from this device");
  expect(bytesOf(`chapter:${p.harbour}`)).toEqual({ live: false, kept: true });
  expect(bytesOf(`note:${p.note}`)).toEqual({ live: false, kept: true });
  await expect.poll(() => unsentLabels(page), { timeout: 20_000 }).toEqual([]);
});

test("a chapter opened from this device's copy is edited as ever, and the server has it again", async ({ page }) => {
  test.setTimeout(120_000);
  const p = await project(page);
  damage(`chapter:${p.harbour}`);
  await page.goto(`/project/${p.book}`);
  await binderReady(page);
  await openChapter(page, "Harbour");
  await expect(page.locator(CHAPTER)).toContainText("Salt on the wind.");
  await typeInEditor(page, " Gulls");
  await expect.poll(() => textOf(page, p.book, `chapters/${p.harbour}`), { timeout: 30_000 }).toContain("Gulls");
  const text = await textOf(page, p.book, `chapters/${p.harbour}`);
  expect(text.split("Salt on the wind.").length, text).toBe(2);
  await chrome(page);
  await openChapter(page, "Inland");
  await expect(page.locator(CHAPTER)).toContainText("The road climbs.");
});

test("a device without the text opens the project, says so, and never writes over it", async ({ page, browser, baseURL }) => {
  test.setTimeout(180_000);
  const p = await project(page);
  damage(`chapter:${p.harbour}`);
  damage(`note:${p.note}`);

  const other = await freshDevice(browser, baseURL!, p.user);
  await other.goto(`/project/${p.book}`);
  await binderReady(other);
  await openChapter(other, "Inland");
  await expect(other.locator(CHAPTER)).toContainText("The road climbs.");

  await chapterRow(other, "Harbour").locator(".brow").click();
  const missing = other.locator(".text-unreadable:visible");
  await expect(missing).toContainText("can\u2019t be read");
  await expect(other.locator(CHAPTER)).toBeHidden();
  await expect(other.locator(".editor-word-count")).not.toContainText("0 words");
  await expect(other.locator(".sc-chip.words:visible")).toContainText("\u2014");
  // Nothing to format, so nothing to format it with.
  await expect(other.locator(".toolbar:visible")).toHaveCount(0);
  // Whatever is pressed now goes nowhere.
  await missing.click();
  await other.keyboard.type("typed into nothing");
  await noteRow(other, "Tides").locator(".brow").click();
  await expect(missing).toContainText("can\u2019t be read");
  await expect(other.locator(NOTE)).toBeHidden();
  await expect(other.locator(".toolbar:visible")).toHaveCount(0);
  // The healthy ones go on working.
  await openChapter(other, "Inland");
  await expect(other.locator(".toolbar:visible")).toHaveCount(1);
  await typeInEditor(other, " Higher");
  await expect.poll(() => textOf(other, p.book, `chapters/${p.inland}`), { timeout: 30_000 }).toContain("Higher");
  await chrome(other);
  await chapterRow(other, "Harbour").locator(".brow").click();
  await expect(missing).toBeVisible();
  await other.waitForTimeout(3000);
  for (const doc of [`chapter:${p.harbour}`, `note:${p.note}`]) {
    expect(bytesOf(doc)).toEqual({ live: true, kept: false });
  }

  // The device that has it opens the project: here it is again, by itself.
  await page.goto(`/project/${p.book}`);
  await binderReady(page);
  await expect(other.locator(CHAPTER)).toContainText("Salt on the wind.", { timeout: 90_000 });
  await expect(missing).toHaveCount(0);
  await expect(other.locator(".toolbar:visible")).toHaveCount(1);
  await expect(other.locator(CHAPTER)).not.toContainText("typed into nothing");
  await other.context().close();
});

test("a version restored over a damaged text loses nothing a device still holds", async ({ page }) => {
  test.setTimeout(300_000);
  const p = await project(page);
  const versions = async () => (await (await page.request.get(`/api/books/${p.book}/history`)).json()) as { oid: string; message: string }[];
  await expect.poll(async () => (await versions()).length, { timeout: 120_000, intervals: [3_000] }).toBeGreaterThan(0);
  const version = (await versions())[0].oid;

  // Written since, held by this device and by the server; then the server's copy breaks.
  await page.goto(`/project/${p.book}`);
  await binderReady(page);
  await openChapter(page, "Harbour");
  await expect(page.locator(CHAPTER)).toContainText("Salt on the wind.");
  await typeInEditor(page, " Newer words.");
  await expect.poll(() => textOf(page, p.book, `chapters/${p.harbour}`), { timeout: 30_000 }).toContain("Newer words.");
  await expect.poll(() => unsentLabels(page), { timeout: 20_000 }).toEqual([]);
  await page.goto("about:blank");
  damage(`chapter:${p.harbour}`);

  const r = await page.request.post(`/api/books/${p.book}/history/${version}/restore`, { data: {} });
  expect(r.status(), await r.text()).toBe(200);
  expect(bytesOf(`chapter:${p.harbour}`)).toEqual({ live: false, kept: true });
  const restored = await textOf(page, p.book, `chapters/${p.harbour}`);
  expect(restored).toContain("Salt on the wind.");
  expect(restored).not.toContain("Newer words.");
  expect((await versions()).some((v) => v.message.includes("\u201cHarbour\u201d could not be read"))).toBe(true);

  // The device meets the ordinary refusal: the version is shown, and its own copy kept.
  const refused = page.waitForResponse((x) => x.url().includes(`/sync/chapter:${p.harbour}`) && x.status() === 409, { timeout: 60_000 });
  await page.goto(`/project/${p.book}`);
  await binderReady(page);
  await openChapter(page, "Harbour");
  await refused;
  await expect(page.getByText("never reached the server")).toBeVisible({ timeout: 30_000 });
  await expect(page.locator(CHAPTER)).not.toContainText("Newer words.");
  await page.getByRole("button", { name: /View .*Harbour/ }).click();
  await expect(page.getByText(/Newer words\./).last()).toBeVisible();
  const after = await textOf(page, p.book, `chapters/${p.harbour}`);
  expect(after.split("Salt on the wind").length, after).toBe(2);
});
