import { test, expect, Page } from "@playwright/test";
import { openBetaReadersPane } from "./helpers";
import { binderBook, drag, menu, row, setLevels, showSettings, stopAt } from "./binder-helpers";

/**
 * How far a beta link reads (`link_stop.rs`, the server's `beta_limits.rs`): up to and
 * including a chapter or scene at any depth, which the limit then follows.
 */

const BOOK = "The Salt Road";
const TITLES = ["Harbour", "Mudflats", "Gulls", "Inland", "Upriver"];

/** Harbour › Mudflats, Gulls; Inland; Upriver. */
async function nested(page: Page): Promise<string> {
  const bookId = await binderBook(page, BOOK, TITLES.map((title) => ({ title, paragraphs: [`${title} text.`] })));
  await setLevels(page, BOOK, "Part, Chapter");
  await drag(page, "Mudflats", { title: "Harbour", frac: 0.5 });
  await drag(page, "Gulls", { title: "Mudflats", frac: 0.9 });
  await expect.poll(() => tops(page, bookId), { timeout: 20_000 }).toEqual(["Harbour", "Inland", "Upriver"]);
  return bookId;
}

/** The parts, as the server has them. */
const tops = async (page: Page, bookId: string) =>
  ((await (await page.request.get(`/api/books/${bookId}/chapters`)).json()) as { title: string }[]).map((s) => s.title);

type Listed = { id: string; token: string; reader_name: string; max_chapter_index: number | null };
const link = async (page: Page, bookId: string, name: string) =>
  ((await (await page.request.get(`/api/books/${bookId}/beta-links`)).json()) as Listed[]).find((l) => l.reader_name === name)!;

/** The titles a reader of link `name` gets. */
const reads = async (page: Page, bookId: string, name: string) => {
  const { token } = await link(page, bookId, name);
  const view = await (await page.request.get(`/api/beta/${token}`)).json();
  return (view.chapters as { title: string }[]).map((c) => c.title);
};

const card = (page: Page, name: string) => page.locator(".beta-link-card").filter({ hasText: name });
const sheet = (page: Page) => page.locator(".pw-sheet-body:visible");

async function make(page: Page, name: string, stop?: string) {
  await page.getByRole("button", { name: "Create Link" }).click();
  await sheet(page).locator("input[placeholder='e.g. Alice, Book Club, etc.']").fill(name);
  if (stop) await stopAt(page, "beta-stop", stop);
  await sheet(page).getByRole("button", { name: "Create", exact: true }).click();
  await expect(sheet(page)).toHaveCount(0);
}

test("a link stops inside a part, follows its chapter, and says when that is gone", async ({ page }) => {
  test.setTimeout(180_000);
  await page.setViewportSize({ width: 1440, height: 900 });
  const bookId = await nested(page);
  await openBetaReadersPane(page);

  await page.getByRole("button", { name: "Create Link" }).click();
  await page.locator("#beta-stop").click();
  const places = sheet(page).getByRole("option");
  await expect(places.locator(".link-stop-title")).toHaveText(["Whole manuscript", ...TITLES]);
  await page.screenshot({ path: "test-results/picker-desktop.png" });
  await page.locator("#beta-stop").click();
  await sheet(page).getByRole("button", { name: "Cancel" }).click();

  await make(page, "Wren", "Mudflats");
  await expect(card(page, "Wren")).toContainText("Access: up to Mudflats");
  expect(await reads(page, bookId, "Wren")).toEqual(["Harbour", "Mudflats"]);
  // An older server would show no part that is not wholly within it.
  expect((await link(page, bookId, "Wren")).max_chapter_index).toBe(-1);

  // Moved, the limit goes with it: what is before it is open, and nothing after.
  await drag(page, "Mudflats", { title: "Gulls", frac: 0.9 });
  await expect.poll(() => reads(page, bookId, "Wren"), { timeout: 20_000 }).toEqual(["Harbour", "Gulls", "Mudflats"]);

  // In the trash: the last one before it, and the card says so by itself.
  await menu(page, "Mudflats", "Delete");
  await expect(card(page, "Wren").locator(".beta-link-gone")).toContainText(
    "\u201cMudflats\u201d, where this link stopped, is not in the manuscript any more. The link stops after \u201cGulls\u201d now",
    { timeout: 20_000 },
  );
  await expect(card(page, "Wren")).toContainText("Access: up to Gulls");
  expect(await reads(page, bookId, "Wren")).toEqual(["Harbour", "Gulls"]);
  await page.screenshot({ path: "test-results/card-gone.png" });
  await card(page, "Wren").getByRole("button", { name: "Edit the link for Wren" }).click();
  await expect(page.locator("#beta-edit-stop")).toContainText("Mudflats (not in the manuscript any more)");
  // Saved without choosing, it is as it was.
  await sheet(page).getByRole("button", { name: "Save" }).click();
  await expect(sheet(page)).toHaveCount(0);
  expect(await reads(page, bookId, "Wren")).toEqual(["Harbour", "Gulls"]);

  await card(page, "Wren").getByRole("button", { name: "Edit the link for Wren" }).click();
  await stopAt(page, "beta-edit-stop", "Inland");
  await sheet(page).getByRole("button", { name: "Save" }).click();
  await expect(card(page, "Wren")).toContainText("Access: up to Inland");
  await expect(card(page, "Wren").locator(".beta-link-gone")).toHaveCount(0);
  expect(await reads(page, bookId, "Wren")).toEqual(["Harbour", "Gulls", "Inland"]);
});

test("a link with a count keeps it, and a pinned one is chosen from its own copy", async ({ page }) => {
  test.setTimeout(180_000);
  await page.setViewportSize({ width: 1440, height: 900 });
  const bookId = await nested(page);
  const make = (data: object) => page.request.post(`/api/books/${bookId}/beta-links`, { data });
  expect((await make({ reader_name: "Ada", max_chapter_index: 1 })).ok()).toBeTruthy();
  expect((await make({ reader_name: "Quill", max_chapter_index: null, pinned_commit: "HEAD" })).ok()).toBeTruthy();
  await page.reload();
  await openBetaReadersPane(page);
  await expect(card(page, "Ada")).toContainText("Access: up to Inland");
  // Its name changed, and nothing else.
  await card(page, "Ada").getByRole("button", { name: "Edit the link for Ada" }).click();
  await expect(page.locator("#beta-edit-stop")).toContainText("Up to Inland");
  await sheet(page).locator("input[placeholder='e.g. Alice, Book Club, etc.']").fill("Ada Two");
  await sheet(page).getByRole("button", { name: "Save" }).click();
  await expect(card(page, "Ada Two")).toHaveCount(1);
  await expect(sheet(page)).toHaveCount(0);
  // Still the first two parts, whichever they are.
  await drag(page, "Upriver", { title: "Harbour", frac: 0.1 });
  await expect.poll(() => reads(page, bookId, "Ada Two"), { timeout: 20_000 }).toEqual(["Upriver", "Harbour", "Mudflats", "Gulls"]);
  await expect(card(page, "Ada Two")).toContainText("Access: up to Harbour", { timeout: 20_000 });

  // The copy is in the order it was pinned in.
  await card(page, "Quill").getByRole("button", { name: "Edit the link for Quill" }).click();
  await page.locator("#beta-edit-stop").click();
  await expect(sheet(page).locator(".link-stop-title")).toHaveText(["Whole manuscript", ...TITLES]);
  await page.locator("#beta-edit-stop").click();
  await stopAt(page, "beta-edit-stop", "Gulls");
  await sheet(page).getByRole("button", { name: "Save" }).click();
  await expect(card(page, "Quill")).toContainText("Access: up to Gulls");
  expect(await reads(page, bookId, "Quill")).toEqual(["Harbour", "Mudflats", "Gulls"]);
});

test("new links start where the manuscript says, and ask once that is gone", async ({ page }) => {
  test.setTimeout(180_000);
  await page.setViewportSize({ width: 1440, height: 900 });
  const bookId = await nested(page);
  await row(page, BOOK).locator(".brow").click();
  await showSettings(page);
  await stopAt(page, "link-default-stop", "Mudflats");
  const group = page.locator("#ms-beta-readers");
  await group.getByRole("button", { name: "Create Link" }).click();
  await expect(page.locator("#beta-stop")).toContainText("Up to Mudflats");
  await sheet(page).locator("input[placeholder='e.g. Alice, Book Club, etc.']").fill("Wren");
  await sheet(page).getByRole("button", { name: "Create", exact: true }).click();
  await expect(sheet(page)).toHaveCount(0);
  expect(await reads(page, bookId, "Wren")).toEqual(["Harbour", "Mudflats"]);

  await menu(page, "Mudflats", "Delete");
  await expect(page.locator("#link-default-gone")).toBeVisible();
  await page.screenshot({ path: "test-results/default-gone.png" });
  await group.getByRole("button", { name: "Create Link" }).click();
  await expect(page.locator("#beta-stop")).toContainText("Choose");
  await sheet(page).locator("input[placeholder='e.g. Alice, Book Club, etc.']").fill("Bo");
  await sheet(page).getByRole("button", { name: "Create", exact: true }).click();
  await expect(sheet(page).getByRole("alert")).toContainText("Choose where the reader stops.");
  await stopAt(page, "beta-stop", "Harbour");
  await sheet(page).getByRole("button", { name: "Create", exact: true }).click();
  await expect(sheet(page)).toHaveCount(0);
  await expect.poll(() => reads(page, bookId, "Bo"), { timeout: 20_000 }).toEqual(["Harbour", "Gulls"]);
});

test("a phone: the outline is chosen from in the sheet", async ({ page }) => {
  test.setTimeout(120_000);
  await page.setViewportSize({ width: 1280, height: 844 });
  await nested(page);
  await page.setViewportSize({ width: 390, height: 844 });
  await page.reload();
  await openBetaReadersPane(page);
  await page.getByRole("button", { name: "Create Link" }).click();
  await page.locator("#beta-stop").click();
  await expect(sheet(page).getByRole("option")).toHaveCount(6);
  expect(await sheet(page).evaluate((el) => el.scrollWidth - el.clientWidth)).toBeLessThanOrEqual(0);
  await page.screenshot({ path: "test-results/picker-phone.png" });
  await sheet(page).getByRole("option", { name: "Gulls" }).click();
  await expect(page.locator("#beta-stop")).toContainText("Up to Gulls");
});
