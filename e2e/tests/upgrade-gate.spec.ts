import { test, expect, Page, APIRequestContext } from "@playwright/test";
import * as fs from "fs";
import * as path from "path";
import {
  addChapter,
  createBook,
  openChapter,
  openSettings,
  registerNewUser,
  returnChrome,
  typeInEditor,
} from "./helpers";

/**
 * Phase P, slice P0: the upgrade gate and the devices list.
 *
 * When a book needs a newer client than this one, every sync endpoint for it answers
 * `426`. The client must then hold the book — stop syncing it, keep every edit on the
 * device, never replace its copy — and say so. After an update (here: the gate lifted
 * and the page reloaded) the held work must reach the server.
 *
 * The gate is driven through the rules file the launch script points
 * `PLOTWEB_REQUIRE_SCHEMA` at (`<state>/require-schema`), so it can be switched on for
 * one book created at runtime and off again without restarting the server.
 */

/** The throwaway state directory the launch script published. */
function stateDir(): string {
  return fs.readFileSync(path.join(__dirname, "..", ".e2e-state"), "utf8").trim();
}

function gateFile(): string {
  return path.join(stateDir(), "require-schema");
}

/** Require a newer client schema than any build speaks today for `bookId`. */
function gateOn(bookId: string) {
  fs.writeFileSync(gateFile(), `${bookId}=99\n`);
}

function gateOff() {
  fs.rmSync(gateFile(), { force: true });
}

async function chapterContent(
  request: APIRequestContext,
  bookId: string,
  title: string,
): Promise<string> {
  const list = await request.get(`/api/books/${bookId}/chapters`);
  expect(list.ok()).toBeTruthy();
  const chapters: { id: string; title: string }[] = await list.json();
  const chapter = chapters.find((c) => c.title === title);
  expect(chapter, `chapter ${title}`).toBeTruthy();
  const res = await request.get(`/api/books/${bookId}/chapters/${chapter!.id}`);
  expect(res.ok()).toBeTruthy();
  return JSON.stringify((await res.json()).content ?? "");
}

async function openSyncingDevice(browser: any, baseURL: string): Promise<Page> {
  const context = await browser.newContext();
  await context.addInitScript(() => {
    window.localStorage.setItem("plotweb_sync", "1");
  });
  const page = await context.newPage();
  await page.goto(baseURL);
  return page;
}

test("Settings lists this device with its version and schema", async ({ page, baseURL }) => {
  await page.goto(baseURL!);
  await registerNewUser(page);
  await openSettings(page);

  const section = page.locator(".devices-section");
  await expect(section.getByRole("heading", { name: "Devices" })).toBeVisible();
  const row = section.locator(".device-row", { hasText: "This device" });
  await expect(row).toHaveCount(1);
  await expect(row).toContainText("Web browser");
  await expect(row).toContainText(/Version \d+\.\d+\.\d+ · schema 1/);
  await expect(row.locator(".device-badge.update")).toHaveCount(0);
  await expect(section).toContainText("Every device is on the current version.");
});

test.describe("on a cut-over server", () => {
  // The hold only matters where sync is the one writer of a body, which is a cut-over
  // book; run with `npm run test:cutover`.
  test.skip(
    !process.env.PLOTWEB_E2E_CUTOVER,
    "requires a cut-over server — run `npm run test:cutover`",
  );

  test.afterEach(() => gateOff());

  test("a book that needs a newer PlotWeb is held: banner, nothing lost, synced after the update", async ({
    browser,
    baseURL,
  }) => {
    test.setTimeout(180_000);
    gateOff();

    const page = await openSyncingDevice(browser, baseURL!);
    await registerNewUser(page);
    const bookId = await createBook(page, "Held Novel");
    await addChapter(page, "One");
    await openChapter(page, "One");

    await typeInEditor(page, "Before the gate.");
    await expect
      .poll(() => chapterContent(page.request, bookId, "One"), { timeout: 30_000 })
      .toContain("Before the gate.");
    await expect(page.locator(".upgrade-banner")).toHaveCount(0);

    // The server now needs a newer client for this book.
    gateOn(bookId);
    await typeInEditor(page, " Written while held.");

    const banner = page.locator(".upgrade-banner");
    await expect(banner).toBeVisible({ timeout: 20_000 });
    await expect(banner).toContainText("This book needs a newer PlotWeb. Update to keep syncing");
    await expect(banner).toContainText(/unsent changes to \d+ documents? are kept on this device/);
    // "Saved" would claim the server has it.
    await expect(page.locator(".save-indicator")).toHaveText("Saved on this device", {
      timeout: 15_000,
    });

    // Held, so the server never got it — and the client is not hammering it either.
    await page.waitForTimeout(4000);
    expect(await chapterContent(page.request, bookId, "One")).not.toContain("Written while held.");

    // A reload with the gate still on: the edit comes back from this device's store, and
    // the book is held again at its first request.
    await page.reload();
    await openChapter(page, "One");
    await expect(page.locator("#editor-main")).toContainText("Written while held.");
    await expect(page.locator(".upgrade-banner")).toBeVisible({ timeout: 20_000 });
    await expect(page.locator(".upgrade-banner")).toContainText(/unsent changes to \d+ documents? are kept/);
    expect(await chapterContent(page.request, bookId, "One")).not.toContain("Written while held.");

    // "Updated": the gate is lifted and the page reloaded. The held work reaches the server.
    gateOff();
    await page.reload();
    await openChapter(page, "One");
    await expect(page.locator("#editor-main")).toContainText("Written while held.");
    await expect
      .poll(() => chapterContent(page.request, bookId, "One"), { timeout: 30_000 })
      .toContain("Written while held.");
    await expect(page.locator(".upgrade-banner")).toHaveCount(0);
  });

  test("a held edit to a chapter that is closed reaches the server after the update, and no sweep fetches over it", async ({
    browser,
    baseURL,
  }) => {
    // Past one sweep interval (60s) after the reload, plus the setup.
    test.setTimeout(240_000);
    gateOff();

    const page = await openSyncingDevice(browser, baseURL!);
    await registerNewUser(page);
    const bookId = await createBook(page, "Closed Held Chapter");
    await addChapter(page, "Alpha");
    await addChapter(page, "Beta");
    await openChapter(page, "Alpha");
    await typeInEditor(page, "Alpha before.");
    await expect
      .poll(() => chapterContent(page.request, bookId, "Alpha"), { timeout: 30_000 })
      .toContain("Alpha before.");

    // Held: edit Alpha, then leave it for Beta. Alpha's edit now lives only on this
    // device, with no editor open to carry it.
    gateOn(bookId);
    await typeInEditor(page, " Alpha while held.");
    await expect(page.locator(".upgrade-banner")).toBeVisible({ timeout: 20_000 });
    await expect(page.locator(".save-indicator")).toHaveText("Saved on this device", {
      timeout: 15_000,
    });
    await returnChrome(page);
    await openChapter(page, "Beta");
    expect(await chapterContent(page.request, bookId, "Alpha")).not.toContain("Alpha while held.");

    // The update. Alpha is never opened again: delivery on book open has to carry it.
    gateOff();
    await page.reload();
    await openChapter(page, "Beta");
    await expect
      .poll(() => chapterContent(page.request, bookId, "Alpha"), { timeout: 30_000 })
      .toContain("Alpha while held.");

    // Past a sweep: it must not have fetched the server's copy over this device's (and
    // what it would fetch now contains the held edit anyway).
    await page.waitForTimeout(65_000);
    await returnChrome(page);
    await openChapter(page, "Alpha");
    await expect(page.locator("#editor-main")).toContainText("Alpha before. Alpha while held.");
    expect(await chapterContent(page.request, bookId, "Alpha")).toContain("Alpha while held.");
  });
});
