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
  serverChapterId,
  typeInEditor,
} from "./helpers";
import { stateDir } from "./switches";

/** The schema this build reports (`plotweb_common::client::CLIENT_SCHEMA`). */
const CLIENT_SCHEMA = Number(
  /pub const CLIENT_SCHEMA: u32 = (\d+);/.exec(
    fs.readFileSync(path.join(__dirname, "..", "..", "crates", "plotweb-common", "src", "client.rs"), "utf8"),
  )![1],
);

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

/**
 * A syncing device. `schema1` plays a build from before phase P, slice P3 (the client's
 * test override, `localStorage.plotweb_client_schema`, which can only lower the schema).
 */
async function openSyncingDevice(browser: any, baseURL: string, schema1 = false): Promise<Page> {
  const context = await browser.newContext();
  await context.addInitScript((schema1: boolean) => {
    window.localStorage.setItem("plotweb_sync", "1");
    if (schema1) window.localStorage.setItem("plotweb_client_schema", "1");
  }, schema1);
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
  await expect(row).toContainText(new RegExp(`Version \\d+\\.\\d+\\.\\d+ · schema ${CLIENT_SCHEMA}`));
  await expect(row.locator(".device-badge.update")).toHaveCount(0);
  await expect(section).toContainText("Every device is on the current version.");
});

test.describe("a held book", () => {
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
    // The chapter reaches the server with the device's next project
    // sync; `chapterContent` reads it from the server's list.
    await serverChapterId(page, bookId, "One");
    await expect
      .poll(() => chapterContent(page.request, bookId, "One"), { timeout: 30_000 })
      .toContain("Before the gate.");
    await expect(page.locator(".upgrade-banner")).toHaveCount(0);

    // The server now needs a newer client for this book.
    gateOn(bookId);
    await typeInEditor(page, " Written while held.");

    const banner = page.locator(".upgrade-banner");
    await expect(banner).toBeVisible({ timeout: 20_000 });
    await expect(banner).toContainText("This project needs a newer PlotWeb. Update to keep syncing");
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

  test("a build from before the binder is held on every book: banner, readable, edits kept, REST writes refused", async ({
    browser,
    baseURL,
  }) => {
    // No rules file here: an ordinary book requires the client that has the binder
    // (schema 4, P7d). The device writes, then plays a build that reports schema 3.
    test.setTimeout(180_000);
    gateOff();

    const page = await openSyncingDevice(browser, baseURL!);
    await registerNewUser(page);
    const bookId = await createBook(page, "Older Build");
    await addChapter(page, "One");
    await openChapter(page, "One");
    await typeInEditor(page, "Before the older build.");
    await serverChapterId(page, bookId, "One");
    await expect
      .poll(() => chapterContent(page.request, bookId, "One"), { timeout: 30_000 })
      .toContain("Before the older build.");

    await page.evaluate(() => window.localStorage.setItem("plotweb_client_schema", "3"));
    await page.reload();
    await openChapter(page, "One");
    await expect(page.locator("#editor-main")).toContainText("Before the older build.");
    const banner = page.locator(".upgrade-banner");
    await expect(banner).toBeVisible({ timeout: 20_000 });
    await expect(banner).toContainText("This project needs a newer PlotWeb. Update to keep syncing");
    await typeInEditor(page, " Written while held.");
    // The save is "on this device", never "failed", and the banner says why.
    await expect(page.locator(".save-indicator")).toHaveText("Saved on this device", {
      timeout: 15_000,
    });
    await expect(page.getByText("Save failed")).toHaveCount(0);
    await page.waitForTimeout(4000);
    expect(await chapterContent(page.request, bookId, "One")).not.toContain("Written while held.");

    // An old client's REST writes are refused too; its reads still answer.
    const write = await page.request.post(`/api/books/${bookId}/chapters`, {
      data: { title: "No" },
      headers: { "x-plotweb-client": "schema=3; version=old; platform=test; device=e2e-old" },
    });
    expect(write.status()).toBe(426);
    expect((await write.json()).required_schema).toBe(4);
    expect((await page.request.get(`/api/books/${bookId}/chapters`)).ok()).toBeTruthy();

    // A reload: still held, the edit still on this device, never "failed".
    await page.reload();
    await openChapter(page, "One");
    await expect(page.locator("#editor-main")).toContainText("Written while held.");
    await expect(page.locator(".upgrade-banner")).toBeVisible({ timeout: 20_000 });
    await expect(page.getByText("Save failed")).toHaveCount(0);

    // The update: the work held on this device reaches the server.
    await page.evaluate(() => window.localStorage.removeItem("plotweb_client_schema"));
    await page.reload();
    await openChapter(page, "One");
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
    await serverChapterId(page, bookId, "Alpha");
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
