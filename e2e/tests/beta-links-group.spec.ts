import { test, expect, Locator, Page } from "@playwright/test";
import { createNote, openBetaReadersPane, serverNotes } from "./helpers";
import { binderBook, row, stopAt } from "./binder-helpers";
import { secondManuscript } from "./legacy-device";
import { clickRow, focused, paneCount, splitPanes } from "./panes-helpers";

/**
 * Beta readers in a manuscript's Settings (`beta_links.rs`): its own links, the same list and
 * the same sheets as the Beta readers page, and what a new link to it starts from (synced
 * with the project; links already made keep what they have).
 */

const BOOK = "The Salt Road";
const CHAPTERS = ["Harbour", "Inland", "Upriver"].map((title) => ({ title, paragraphs: [`${title} text.`] }));

type Link = {
  id: string;
  reader_name: string;
  max_chapter_index: number | null;
  limit?: { node?: string; after?: string; gone?: string };
  pinned_commit: string | null;
  active: boolean;
  manuscript_id?: string;
};

const links = async (page: Page, bookId: string) =>
  (await (await page.request.get(`/api/books/${bookId}/beta-links`)).json()) as Link[];
const link = async (page: Page, bookId: string, name: string) => (await links(page, bookId)).find((l) => l.reader_name === name);

const group = (page: Page) => page.locator("#ms-beta-readers");
const card = (at: Page | Locator, name: string) => at.locator(".beta-link-card").filter({ hasText: name });
const sheet = (page: Page) => page.locator(".pw-sheet-body:visible");
const limit = (page: Page) => page.locator("#link-default-stop");
const start = (page: Page, name: "Live" | "Pinned") => page.locator("#link-default-pinned").getByRole("radio", { name });

async function openGroup(page: Page, title = BOOK) {
  await clickRow(page, title);
  const settings = page.locator("#manuscript-view").getByRole("tab", { name: "Settings" });
  if (await settings.isVisible()) await settings.click();
  await expect(group(page)).toBeVisible();
}

async function make(page: Page, name: string) {
  await sheet(page).locator("input[placeholder='e.g. Alice, Book Club, etc.']").fill(name);
  await sheet(page).getByRole("button", { name: "Create", exact: true }).click();
  await expect(sheet(page)).toHaveCount(0);
}

test("a new link starts from the manuscript's defaults, and the links made before keep theirs", async ({ page, browser }) => {
  test.setTimeout(150_000);
  await page.setViewportSize({ width: 1440, height: 900 });
  const bookId = await binderBook(page, BOOK, CHAPTERS);
  const made = await page.request.post(`/api/books/${bookId}/beta-links`, { data: { reader_name: "Ada", max_chapter_index: null } });
  expect(made.ok()).toBeTruthy();
  await page.reload();
  await openGroup(page);
  await expect(card(group(page), "Ada")).toContainText("Access: all chapters");
  await expect(card(group(page), "Ada")).toContainText("Live");
  await expect(limit(page)).toContainText("Whole manuscript");
  await expect(start(page, "Live")).toHaveAttribute("aria-checked", "true");

  // By keyboard: Escape leaves it as it was, Enter takes the place it is on.
  const places = group(page).getByRole("option");
  await limit(page).focus();
  await page.keyboard.press("Enter");
  await expect(places).toHaveText(["Whole manuscript", "1Harbour", "2Inland", "3Upriver"]);
  await expect(places.first()).toBeFocused();
  await page.keyboard.press("End");
  await expect(places.last()).toBeFocused();
  await page.keyboard.press("Escape");
  await expect(places).toHaveCount(0);
  await expect(limit(page)).toBeFocused();
  await expect(limit(page)).toContainText("Whole manuscript");
  await page.keyboard.press("Enter");
  await expect(places.first()).toBeFocused();
  await page.keyboard.press("ArrowDown");
  await page.keyboard.press("ArrowDown");
  await page.keyboard.press("Enter");
  await expect(limit(page)).toBeFocused();
  await expect(limit(page)).toContainText("Up to Inland");
  await page.keyboard.press("Tab");
  // By keyboard: on into the choice beside it.
  await expect(start(page, "Live")).toBeFocused();
  await page.keyboard.press("Tab");
  await page.keyboard.press("Enter");
  await expect(start(page, "Pinned")).toHaveAttribute("aria-checked", "true");

  // The form starts there, from here and from the page.
  await group(page).getByRole("button", { name: "Create Link" }).click();
  await expect(page.locator("#beta-stop")).toContainText("Up to Inland");
  await expect(sheet(page).getByRole("checkbox", { name: "Pin to current version" })).toHaveAttribute("aria-checked", "true");
  await expect(sheet(page).getByRole("checkbox", { name: "Allow downloads" })).toHaveAttribute("aria-checked", "false");
  const asked = page.waitForRequest((r) => r.method() === "POST" && r.url().endsWith("/beta-links"));
  await make(page, "Wren");
  // With one manuscript the request names none.
  expect((await asked).postDataJSON()).not.toHaveProperty("manuscript_id");
  await expect(card(group(page), "Wren")).toContainText("Access: up to Inland");
  await expect(card(group(page), "Wren")).toContainText("Pinned");
  const wren = (await link(page, bookId, "Wren"))!;
  expect(wren.max_chapter_index).toBe(1);
  expect(wren.pinned_commit).toBeTruthy();
  expect(await link(page, bookId, "Ada")).toMatchObject({ max_chapter_index: null, pinned_commit: null });

  await openBetaReadersPane(page);
  await page.getByRole("button", { name: "Create Link" }).click();
  await expect(page.locator("#beta-stop")).toContainText("Up to Inland");
  // Only a start: this one reads it all, live.
  // Escape in the list closes it, not the sheet.
  await page.locator("#beta-stop").click();
  await page.keyboard.press("Escape");
  await expect(sheet(page).getByRole("listbox")).toHaveCount(0);
  await expect(page.locator("#beta-stop")).toBeVisible();
  await stopAt(page, "beta-stop", "Whole manuscript");
  await sheet(page).getByRole("checkbox", { name: "Pin to current version" }).click();
  await make(page, "Bo");
  expect(await link(page, bookId, "Bo")).toMatchObject({ max_chapter_index: null, pinned_commit: null });

  // Changed, they change no link; and another device has them.
  await openGroup(page);
  await stopAt(page, "link-default-stop", "Harbour");
  await start(page, "Live").click();
  expect(await link(page, bookId, "Wren")).toEqual(wren);
  const other = await browser.newContext({ storageState: { cookies: await page.context().cookies(), origins: [] } });
  const second = await other.newPage();
  await expect(async () => {
    await second.goto(`/project/${bookId}`);
    await openGroup(second);
    await expect(limit(second)).toContainText("Up to Harbour", { timeout: 3_000 });
    await expect(start(second, "Live")).toHaveAttribute("aria-checked", "true");
  }).toPass({ timeout: 45_000 });
  await other.close();
});

test("the group and the page side by side stay in step, and share one sheet", async ({ page }) => {
  test.setTimeout(150_000);
  await page.setViewportSize({ width: 1600, height: 900 });
  await splitPanes(page);
  const bookId = await binderBook(page, BOOK, CHAPTERS);
  await page.request.post(`/api/books/${bookId}/beta-links`, { data: { reader_name: "Ada", max_chapter_index: 0 } });
  await page.reload();
  await openGroup(page);
  await page.keyboard.press("Control+Alt+Shift+ArrowRight");
  await paneCount(page, 2);
  await openBetaReadersPane(page);
  await expect(page.locator(".beta-link-card")).toHaveCount(2);
  // Half as wide, the manuscript's settings are behind their tab.
  await page.locator("#manuscript-view").getByRole("tab", { name: "Settings" }).click();
  const here = group(page);
  const there = page.locator(".pane", { has: page.getByRole("heading", { name: "Beta Readers", exact: true, level: 3 }) });
  await expect(card(here, "Ada")).toHaveCount(1);
  await expect(card(there, "Ada")).toHaveCount(1);

  // Every button has a tooltip and a name of its own.
  for (const [tip, name] of [
    ["Edit link", "Edit the link for Ada"],
    ["Copy link", "Copy the link for Ada"],
    ["Pause link", "Pause the link for Ada"],
    ["Delete link", "Delete the link for Ada"],
  ]) {
    for (const place of [here, there]) {
      await expect(place.getByRole("button", { name, exact: true })).toHaveAttribute("title", tip);
    }
  }

  // Paused in the one with the keyboard, which it keeps, resumed in the other.
  await here.getByRole("button", { name: "Pause the link for Ada" }).focus();
  await page.keyboard.press("Enter");
  await expect(here.getByRole("button", { name: "Resume the link for Ada" })).toBeFocused();
  await expect(card(here, "Ada")).toContainText("Inactive");
  await expect(card(there, "Ada")).toContainText("Inactive");
  expect((await link(page, bookId, "Ada"))!.active).toBe(false);
  await there.getByRole("button", { name: "Resume the link for Ada" }).click();
  await expect(card(here, "Ada")).not.toContainText("Inactive");
  await expect.poll(async () => (await link(page, bookId, "Ada"))!.active).toBe(true);

  // Edited here: one sheet, and both say it.
  await here.getByRole("button", { name: "Edit the link for Ada" }).click();
  await expect(sheet(page)).toHaveCount(1);
  await expect(page.locator("#beta-edit-stop")).toContainText("Up to Harbour");
  await stopAt(page, "beta-edit-stop", "Upriver");
  await sheet(page).getByRole("button", { name: "Save" }).click();
  await expect(sheet(page)).toHaveCount(0);
  await expect(card(here, "Ada")).toContainText("up to Upriver");
  await expect(card(there, "Ada")).toContainText("up to Upriver");
  expect((await link(page, bookId, "Ada"))!.max_chapter_index).toBe(2);

  // Made there, deleted here.
  await there.getByRole("button", { name: "Create Link" }).click();
  await expect(sheet(page)).toHaveCount(1);
  await make(page, "Wren");
  await expect(card(here, "Wren")).toHaveCount(1);
  await here.getByRole("button", { name: "Delete the link for Wren" }).click();
  await expect(card(here, "Wren")).toHaveCount(0);
  await expect(card(there, "Wren")).toHaveCount(0);
  await expect.poll(async () => (await links(page, bookId)).length).toBe(1);

  // A failure is said by both lists the link is in, and the link stays.
  await page.route("**/beta-links/*", (route) => (route.request().method() === "DELETE" ? route.fulfill({ status: 500, json: { error: "no" } }) : route.continue()));
  await here.getByRole("button", { name: "Delete the link for Ada" }).click();
  await expect(here.getByRole("alert")).toBeVisible();
  await expect(there.getByRole("alert")).toBeVisible();
  await expect(card(here, "Ada")).toHaveCount(1);

  // The page is open: the group's link to it goes there, and opens no other.
  await page.locator("#ms-beta-readers-open").click();
  await paneCount(page, 2);
  await focused(page, 1);
});

test("two manuscripts: each its own links and defaults", async ({ page }) => {
  test.setTimeout(150_000);
  await page.setViewportSize({ width: 1600, height: 900 });
  await splitPanes(page);
  const bookId = await binderBook(page, BOOK, CHAPTERS);
  await createNote(page, "Ines");
  const ines = (await serverNotes(page, bookId, ["Ines"])).find((n) => n.title === "Ines")!.id as string;
  const tide = crypto.randomUUID();
  await secondManuscript(page, bookId, { id: tide, title: "Tidewater" }, { id: crypto.randomUUID(), title: "Low water" }, ines);
  await page.goto(`/project/${bookId}`);
  await expect(row(page, "Low water")).toBeVisible({ timeout: 30_000 });
  // Named by none, as every link from before there were several.
  await page.request.post(`/api/books/${bookId}/beta-links`, { data: { reader_name: "Ada" } });
  await page.reload();

  await openGroup(page);
  await expect(group(page).locator(".beta-link-name")).toHaveText(["Ada"]);
  // Which one goes without saying here.
  await expect(group(page).locator(".beta-link-ms")).toHaveCount(0);
  // Counted in what its top level is called.
  await page.locator("#level-stack-input").fill("Part, Chapter");
  await page.locator("#level-stack-input").press("Enter");
  await expect(card(group(page), "Ada")).toContainText("Access: all parts");
  await stopAt(page, "link-default-stop", "Upriver");
  await openGroup(page, "Tidewater");
  await expect(limit(page)).toContainText("Whole manuscript");
  await expect(group(page).locator(".beta-links-none")).toBeVisible();
  await start(page, "Pinned").click();
  await expect(start(page, "Pinned")).toHaveAttribute("aria-checked", "true");

  await group(page).getByRole("button", { name: "Create Link" }).click();
  await expect(page.locator("#beta-stop")).toContainText("Whole manuscript");
  await page.locator("#beta-stop").click();
  await expect(sheet(page).getByRole("option")).toHaveText(["Whole manuscript", "1Low water"]);
  await page.locator("#beta-stop").click();
  await expect(sheet(page).getByRole("checkbox", { name: "Pin to current version" })).toHaveAttribute("aria-checked", "true");
  await make(page, "Wren");
  await expect(group(page).locator(".beta-link-name")).toHaveText(["Wren"]);
  expect((await link(page, bookId, "Wren"))!.manuscript_id).toBe(tide);

  await openGroup(page);
  await expect(group(page).locator(".beta-link-name")).toHaveText(["Ada"]);
  await expect(limit(page)).toContainText("Up to Upriver");
  await expect(start(page, "Live")).toHaveAttribute("aria-checked", "true");

  // The page lists both, each with its manuscript.
  await page.locator("#ms-beta-readers-open").click();
  await expect(page.getByRole("heading", { name: "Beta Readers" })).toBeVisible();
  await expect(page.locator("#beta-links-for")).toHaveText(`A new link reads ${BOOK}.`);
  await expect(card(page, "Wren").locator(".beta-link-ms")).toHaveText("Tidewater");
  await expect(card(page, "Ada").locator(".beta-link-ms")).toHaveText(BOOK);
});

test("a phone: the group fits, long names too, and works", async ({ page }) => {
  test.setTimeout(120_000);
  await page.setViewportSize({ width: 1280, height: 844 });
  const bookId = await binderBook(page, BOOK, CHAPTERS);
  const long = "The Thursday evening reading circle of Lower Harbourside and district";
  await page.request.post(`/api/books/${bookId}/beta-links`, { data: { reader_name: long, max_chapter_index: 1, pinned_commit: "HEAD" } });
  await page.setViewportSize({ width: 390, height: 844 });
  await page.reload();
  await openGroup(page);
  const settings = page.locator('#manuscript-view [data-half="settings"]');
  expect(await settings.evaluate((el) => el.scrollWidth - el.clientWidth)).toBeLessThanOrEqual(0);
  for (const name of ["Edit", "Copy", "Pause", "Delete"]) {
    const button = group(page).getByRole("button", { name: `${name} the link for ${long}` });
    await button.scrollIntoViewIfNeeded();
    await expect(button).toBeInViewport({ ratio: 1 });
  }
  await stopAt(page, "link-default-stop", "Inland");
  await group(page).getByRole("button", { name: "Create Link" }).click();
  await expect(page.locator("#beta-stop")).toContainText("Up to Inland");
  // Each place is big enough for a finger, and within the sheet.
  await page.locator("#beta-stop").click();
  const place = sheet(page).getByRole("option", { name: "Harbour" });
  const box = (await place.boundingBox())!;
  expect(box.height).toBeGreaterThanOrEqual(40);
  expect(box.x).toBeGreaterThanOrEqual(0);
  expect(box.x + box.width).toBeLessThanOrEqual(390);
  await place.click();
  await expect(page.locator("#beta-stop")).toContainText("Up to Harbour");
  await make(page, "Wren");
  await expect(card(group(page), "Wren")).toContainText("Access: up to Harbour");
});
