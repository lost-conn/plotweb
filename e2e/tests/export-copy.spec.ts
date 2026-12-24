import fs from "node:fs";
import { test, expect, Download, Page } from "@playwright/test";
import {
  addChapter,
  chapterRow,
  createBook,
  openBetaReadersPane,
  registerNewUser,
  returnChrome,
  serverChapterId,
  typeInEditor,
  unsentLabels,
} from "./helpers";
import { setLevels } from "./binder-helpers";

/**
 * Getting things out of the app: the export dialog's download (which first sends what this
 * device has not sent, and refuses offline), a beta link's Copy button (which says whether
 * it copied), and a link made or saved with no name, which says so.
 */

async function readers(page: Page): Promise<string> {
  await registerNewUser(page);
  const bookId = await createBook(page, "Tide Tables");
  const made = await page.request.post(`/api/books/${bookId}/beta-links`, { data: { reader_name: "Wren" } });
  expect(made.status()).toBe(201);
  await page.reload();
  await openBetaReadersPane(page);
  return bookId;
}

const links = async (page: Page, bookId: string) =>
  (await (await page.request.get(`/api/books/${bookId}/beta-links`)).json()) as Array<Record<string, string>>;

test("copying a beta link puts its address on the clipboard and says so", async ({ page, context }) => {
  await context.grantPermissions(["clipboard-read", "clipboard-write"]);
  const bookId = await readers(page);
  const card = page.locator(".beta-link-card");
  const button = card.getByRole("button", { name: "Copy the link for Wren" });

  await button.click();
  await expect(button).toHaveText("Copied");
  await expect(card.getByRole("status")).toHaveText("Copied the link for Wren");
  const [{ token }] = await links(page, bookId);
  expect(await page.evaluate(() => navigator.clipboard.readText())).toBe(`http://localhost:3000/read/${token}`);
  // Briefly.
  await expect(button).toHaveText("");
  await expect(card.getByRole("status")).toHaveText("");

  // Refused: never claimed, and the address is there to copy by hand.
  await page.evaluate(() => {
    navigator.clipboard.writeText = () => Promise.reject(new Error("no"));
  });
  await button.click();
  await expect(card.getByRole("alert")).toContainText("Couldn't copy the link here");
  await expect(card.locator(".beta-link-url")).toHaveText(`http://localhost:3000/read/${token}`);
  await expect(button).toHaveText("");
  await expect(card.getByRole("status")).toHaveText("");
});

test("a link with no name says what is missing and takes the keyboard to the field", async ({ page }) => {
  const bookId = await readers(page);
  const sheet = page.locator(".pw-sheet-body:visible");
  const name = sheet.locator("input[placeholder='e.g. Alice, Book Club, etc.']");
  const missing = sheet.getByRole("alert").filter({ hasText: "Give the reader a name." });

  await page.getByRole("button", { name: "Create Link" }).click();
  await name.fill("   ");
  await sheet.getByRole("button", { name: "Create", exact: true }).click();
  await expect(missing).toBeVisible();
  await expect(name).toBeFocused();
  expect(await links(page, bookId)).toHaveLength(1);
  // Typing takes the line away.
  await name.pressSequentially("Bo");
  await expect(missing).toHaveCount(0);
  await sheet.getByRole("button", { name: "Cancel" }).click();

  // The sheet opens without it next time.
  await page.getByRole("button", { name: "Create Link" }).click();
  await sheet.getByRole("button", { name: "Create", exact: true }).click();
  await expect(missing).toBeVisible();
  await sheet.getByRole("button", { name: "Cancel" }).click();
  await page.getByRole("button", { name: "Create Link" }).click();
  await expect(name).toHaveValue("");
  await expect(missing).toHaveCount(0);
  await sheet.getByRole("button", { name: "Cancel" }).click();

  // The edit sheet too.
  await page.locator(".beta-link-card").getByRole("button", { name: "Edit the link for Wren" }).click();
  await name.fill("");
  await sheet.getByRole("button", { name: "Save" }).click();
  await expect(missing).toBeVisible();
  await expect(name).toBeFocused();
  expect((await links(page, bookId))[0].reader_name).toBe("Wren");
});

test("the export dialog downloads the file and closes, and shows a refusal", async ({ page }) => {
  await registerNewUser(page);
  const bookId = await createBook(page, "Tide Tables");
  await addChapter(page, "Low water");
  // The export is the server's: wait for it to have the chapter.
  await expect
    .poll(async () => ((await (await page.request.get(`/api/books/${bookId}/sections`)).json()) as unknown[]).length, {
      timeout: 30_000,
    })
    .toBe(1);
  await page.locator("#binder .brow-wrap.ms .brow").click();
  const open = () => page.locator("#manuscript-view").getByRole("button", { name: "Export" }).click();
  const sheet = page.locator(".pw-sheet-body:visible");

  await open();
  const [download] = await Promise.all([
    page.waitForEvent("download"),
    sheet.getByRole("button", { name: "Export 1 chapter" }).click(),
  ]);
  expect(download.suggestedFilename()).toMatch(/\.md$/);
  await expect(sheet).toHaveCount(0);

  await page.route("**/export?**", (route) =>
    route.fulfill({ status: 500, contentType: "application/json", body: JSON.stringify({ error: "The export failed." }) }),
  );
  await open();
  await sheet.getByRole("button", { name: "Export 1 chapter" }).click();
  await expect(sheet.getByRole("alert")).toHaveText("The export failed.");
  await expect(sheet.getByRole("button", { name: "Export 1 chapter" })).toBeVisible();
});

/** A new project on screen with nothing left to send. */
async function quietProject(page: Page): Promise<string> {
  await registerNewUser(page);
  const bookId = await createBook(page, "Tide Tables");
  await expect(page.locator("#binder .brow-wrap.ms .brow")).toBeVisible();
  await expect.poll(() => unsentLabels(page), { timeout: 30_000 }).toEqual([]);
  return bookId;
}

/** Hold every push matching `url` until the returned function is called. */
async function holdPushes(page: Page, url: RegExp): Promise<() => void> {
  let release: () => void = () => {};
  const gate = new Promise<void>((ok) => (release = ok));
  await page.route(url, async (route) => {
    if (route.request().method() === "POST") await gate;
    await route.continue().catch(() => {});
  });
  return release;
}

async function openExport(page: Page) {
  await returnChrome(page);
  await page.locator("#binder .brow-wrap.ms .brow").click();
  await page.locator("#manuscript-view").getByRole("button", { name: "Export" }).click();
}

const written = async (download: Download) => fs.readFileSync(await download.path(), "utf8");

test("a chapter just added and written is sent before the export, and is in the file", async ({ page }) => {
  const bookId = await quietProject(page);
  // Nothing of the new chapter reaches the server until released.
  const release = await holdPushes(page, new RegExp(`/api/books/${bookId}/sync/`));
  await addChapter(page, "Low water");
  await chapterRow(page, "Low water").locator(".brow").click();
  await typeInEditor(page, "The sand bar showed at noon.");
  await openExport(page);
  const sheet = page.locator(".pw-sheet-body:visible");

  let downloads = 0;
  page.on("download", () => downloads++);
  const download = page.waitForEvent("download");
  await sheet.getByRole("button", { name: "Export 1 chapter" }).click();
  await expect(sheet.locator("#export-progress")).toHaveText("Sending this device's last changes first…");
  await page.waitForTimeout(1_500);
  expect(downloads, "not asked for while the chapter is unsent").toBe(0);

  release();
  const file = await written(await download);
  expect(file).toContain("Low water");
  expect(file).toContain("The sand bar showed at noon.");
  await expect(sheet).toHaveCount(0);
  await page.unrouteAll({ behavior: "ignoreErrors" });
});

test("an export of one chapter does not wait for another's unsent text", async ({ page }) => {
  const bookId = await quietProject(page);
  await addChapter(page, "Low water");
  await addChapter(page, "High water");
  const high = await serverChapterId(page, bookId, "High water");
  const sync = new RegExp(`/sync/chapter:${high}`);
  const adopted = page.waitForResponse((r) => sync.test(r.url()) && r.ok(), { timeout: 30_000 });
  await chapterRow(page, "High water").locator(".brow").click();
  await adopted;
  await expect.poll(() => unsentLabels(page), { timeout: 30_000 }).toEqual([]);
  await page.waitForTimeout(1_000);
  const release = await holdPushes(page, sync);
  await typeInEditor(page, "Not yet sent.");
  await expect.poll(() => unsentLabels(page), { timeout: 15_000 }).toContain(`chapter:${high}`);

  await openExport(page);
  const sheet = page.locator(".pw-sheet-body:visible");
  await sheet.getByText("High water", { exact: true }).click();
  const [download] = await Promise.all([
    page.waitForEvent("download"),
    sheet.getByRole("button", { name: "Export 1 chapter" }).click(),
  ]);
  const file = await written(download);
  expect(file).toContain("Low water");
  expect(file).not.toContain("High water");
  release();
  await page.unrouteAll({ behavior: "ignoreErrors" });
});

test("offline, an export is refused and says why", async ({ page, context }) => {
  await quietProject(page);
  await addChapter(page, "Low water");
  await openExport(page);
  const sheet = page.locator(".pw-sheet-body:visible");
  let downloads = 0;
  page.on("download", () => downloads++);
  await context.setOffline(true);
  await sheet.getByRole("button", { name: "Export 1 chapter" }).click();
  await expect(sheet.getByRole("alert")).toHaveText("Exporting needs a connection. Try again when you are back online.");
  await expect(sheet.getByRole("button", { name: "Export 1 chapter" })).toBeVisible();
  expect(downloads).toBe(0);
  await context.setOffline(false);
});

test("the export sheet calls what it offers by the manuscript's own level", async ({ page }) => {
  await registerNewUser(page);
  await createBook(page, "Parted");
  await addChapter(page, "The first");
  await setLevels(page, "Parted", "Part › Chapter");
  await page.locator("#manuscript-view").getByRole("button", { name: "Export" }).click();
  const sheet = page.locator(".pw-sheet-body:visible");
  await expect(sheet).toContainText("which parts to include");
  await expect(sheet.getByText("PARTS", { exact: true })).toBeVisible();
  await expect(sheet.getByRole("button", { name: "Export 1 part" })).toBeVisible();
  await sheet.getByRole("button", { name: "None" }).click();
  await sheet.getByRole("button", { name: "Export 0 parts" }).click();
  await expect(sheet.getByRole("alert")).toHaveText("Select at least one part.");
});
