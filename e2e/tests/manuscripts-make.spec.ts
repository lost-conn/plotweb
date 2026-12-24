import { test, expect, Browser, Page } from "@playwright/test";
import { createBetaLink, createBook, importChapters, openSheet, registerNewUser, typeInEditor } from "./helpers";
import { chrome, menu, row, typeTitle } from "./binder-helpers";
import { asReader, contents, openContents } from "./reader-helpers";

/**
 * Phase P, P9d: making and deleting manuscripts (`docs/phase-p9-manuscripts.md` §3.1,
 * §3.2, Q1, Q9). New manuscript from the + beside Manuscript (its stack set in the dialog, every
 * other setting copied), written in on two devices; deleted while a beta link reads it
 * (the reader is told, plainly), restored (the link reads again); a file imported as a
 * new manuscript and into an existing one; the dialog is a bottom sheet on a phone.
 */

const BOOK = [
  { title: "Harbour", paragraphs: ["The gulls kept the harbour awake all night."] },
  { title: "Inland", paragraphs: ["Inland the salt dried white on the fences."] },
];

type Summary = { id: string; title: string; word_count: number };

async function manuscripts(page: Page, bookId: string): Promise<Summary[]> {
  return (await (await page.request.get(`/api/books/${bookId}`)).json()).manuscripts ?? [];
}

async function sections(page: Page, bookId: string, ms: string): Promise<Array<{ title: string; content: string }>> {
  return (await (await page.request.get(`/api/books/${bookId}/sections?manuscript=${ms}`)).json()) as Array<{ title: string; content: string }>;
}

const view = (page: Page) => page.locator("#manuscript-view");
const header = (page: Page) => view(page).locator(".chapters-pane-header").first();
const newManuscriptButton = (page: Page) => page.locator("#tool-new-manuscript");
const visibleSheet = (page: Page) => page.locator(".pw-sheet-body:visible");

/** Make a manuscript with the + beside Manuscript. */
async function newManuscript(page: Page, title: string, stack?: string) {
  await chrome(page);
  await openSheet(page);
  await newManuscriptButton(page).click();
  const sheet = visibleSheet(page);
  await expect(sheet.locator("#new-manuscript")).toBeVisible();
  await sheet.locator("input[placeholder='A title']").fill(title);
  if (stack !== undefined) await sheet.locator("input[placeholder='Chapter › Scene']").fill(stack);
  await sheet.getByRole("button", { name: "Make manuscript" }).click();
  await expect(visibleSheet(page)).toHaveCount(0);
}

/** A project "The Salt Road" (Harbour, Inland), open, and its owner's credentials. */
async function saltRoad(page: Page): Promise<{ bookId: string; username: string; password: string }> {
  const { username, password } = await registerNewUser(page);
  const bookId = await createBook(page, "The Salt Road");
  await importChapters(page, bookId, BOOK);
  await page.goto(`/project/${bookId}`);
  await expect(row(page, "Inland")).toBeVisible({ timeout: 30_000 });
  return { bookId, username, password };
}

async function secondDevice(browser: Browser, username: string, password: string): Promise<Page> {
  const context = await browser.newContext({ baseURL: "http://localhost:3000" });
  const page = await context.newPage();
  await page.goto("/login");
  await page.locator("input[placeholder='Your username']").fill(username);
  await page.locator("input[placeholder='Your password']").fill(password);
  await page.getByRole("button", { name: "Sign in" }).click();
  await expect(page).toHaveURL(/\/$/, { timeout: 15_000 });
  return page;
}

/** Choose a file in the open import sheet (its picker is a file input it clicks). */
async function chooseFile(page: Page, name: string, text: string) {
  const sheet = visibleSheet(page);
  const [chooser] = await Promise.all([page.waitForEvent("filechooser"), sheet.getByText("Click to select file").click()]);
  await chooser.setFiles({ name, mimeType: "text/markdown", buffer: Buffer.from(text) });
}

test("make Tidewater, write in it on two devices, delete it under a beta reader, restore it", async ({ page, browser }) => {
  test.setTimeout(360_000);
  const { bookId, username, password } = await saltRoad(page);
  const primary = (await manuscripts(page, bookId))[0].id;

  // New manuscript: its stack set in the dialog (it starts with The Salt Road's).
  await chrome(page);
  await newManuscriptButton(page).click();
  await expect(visibleSheet(page).locator("input[placeholder='Chapter › Scene']")).toHaveValue("Chapter");
  await expect(visibleSheet(page)).toContainText("copied from The Salt Road");
  await visibleSheet(page).getByRole("button", { name: "Make manuscript" }).click();
  await expect(visibleSheet(page).locator("#new-manuscript-error")).toHaveText("Give the manuscript a title.");
  await visibleSheet(page).locator("input[placeholder='A title']").fill("Tidewater");
  await visibleSheet(page).locator("input[placeholder='Chapter › Scene']").fill("Chapter › Scene");
  await visibleSheet(page).getByRole("button", { name: "Make manuscript" }).click();
  await expect(visibleSheet(page)).toHaveCount(0);

  // It is the open one, its view in front, and the binder has a row for each under one header.
  await expect(header(page)).toContainText("Tidewater");
  await expect(page.locator("#level-stack")).toHaveText("Chapter › Scene");
  await expect(page.locator("#binder .bsec-label", { hasText: "Manuscript" })).toHaveCount(1);
  await expect(row(page, "Tidewater")).toHaveClass(/\bsel\b/);
  await expect(page.locator("#binder .badd")).toHaveCount(2);
  await expect.poll(async () => (await manuscripts(page, bookId)).map((m) => m.title), { timeout: 30_000 }).toEqual(["The Salt Road", "Tidewater"]);
  const tide = (await manuscripts(page, bookId)).find((m) => m.title === "Tidewater")!.id;

  // A chapter in it, written on this device...
  await row(page, "Tidewater").locator(".badd").click();
  await typeTitle(page, "Low water");
  await row(page, "Low water").locator(".brow").click();
  await expect(page.locator(".editor-title-input input")).toHaveValue("Low water");
  await typeInEditor(page, "Herons waited by the sluice.");
  await expect.poll(async () => (await sections(page, bookId, tide)).map((s) => s.content).join(" "), { timeout: 30_000 }).toContain("sluice");

  // ...and on another.
  const other = await secondDevice(browser, username, password);
  await other.goto(`/project/${bookId}`);
  await expect(row(other, "Low water")).toBeVisible({ timeout: 30_000 });
  await row(other, "Low water").locator(".brow").click();
  await expect(other.locator("#editor-main")).toContainText("sluice", { timeout: 30_000 });
  await other.locator("#editor-main").click();
  await other.keyboard.press("Control+End");
  await other.keyboard.type(" The tide turned at noon.");
  await expect.poll(async () => (await sections(page, bookId, tide)).map((s) => s.content).join(" "), { timeout: 30_000 }).toContain("noon");
  await expect(page.locator("#editor-main")).toContainText("noon", { timeout: 30_000 });
  await other.context().close();

  // A beta link reading Tidewater.
  await chrome(page);
  await row(page, "Tidewater").locator(".brow").click();
  await row(page, "Tidewater").locator(".breaders").click();
  await expect(page.locator("#beta-links-for")).toHaveText("A new link reads Tidewater.");
  const token = await createBetaLink(page, bookId, "Wren", "Tidewater");
  const { context, reader } = await asReader(browser, token);
  await openContents(reader);
  expect((await contents(reader)).join(" | ")).toContain("Low water");

  // Deleted, asked first: what goes, and what its link does.
  await menu(page, "Tidewater", "Delete manuscript");
  const confirm = page.locator("#delete-manuscript");
  await expect(confirm).toBeVisible();
  await expect(confirm).toContainText("Tidewater (");
  await expect(confirm).toContainText("1 chapter) moves to the trash with everything in it.");
  await expect(confirm).toContainText("Its beta link stops working until you restore it.");
  await expect(confirm).toContainText("Feedback is kept.");
  await page.getByRole("button", { name: "Delete manuscript", exact: true }).click();
  await expect(confirm).toBeHidden();
  await expect(page.locator(".binder-toast")).toContainText("Tidewater moved to the trash.");
  await expect(page.locator("#binder .badd")).toHaveCount(1);
  // The pane showing Beta readers keeps it (split panes, on by default since P10f), and
  // the manuscript's view is The Salt Road's.
  await expect(page.locator(".pane .chapters-pane-header", { hasText: "Beta Readers" })).toHaveCount(1);
  await chrome(page);
  await row(page, "The Salt Road").locator(".brow").click();
  await expect(header(page)).toContainText("The Salt Road");
  await expect.poll(async () => (await manuscripts(page, bookId)).map((m) => m.id), { timeout: 30_000 }).toEqual([primary]);

  // The reader is told plainly, not shown an error: mid-read, at the next page it
  // fetches (its contents are still open from above)...
  await reader.locator(".reader-chapter-item:not(.part)", { hasText: "Low water" }).click();
  await expect(reader.locator(".reader-error")).toContainText("The author has taken this manuscript down for now.", { timeout: 15_000 });
  // ...and on opening the link again.
  await reader.reload();
  await expect(reader.locator(".reader-error")).toContainText("The author has taken this manuscript down for now.", { timeout: 15_000 });

  // Its trash row: History (read-only) and Restore.
  await chrome(page);
  await page.locator("#binder-trash").click();
  const trashed = row(page, "Tidewater");
  await expect(trashed.locator(".brestore", { hasText: "History" })).toBeVisible();
  await trashed.locator(".brestore", { hasText: "History" }).click();
  await expect(page.locator("#history-trashed")).toContainText("Tidewater is in the trash.");
  await chrome(page);
  await row(page, "Tidewater").locator(".brestore", { hasText: "Restore" }).click();
  await expect(page.locator("#binder .badd")).toHaveCount(2);
  await expect.poll(async () => (await manuscripts(page, bookId)).length, { timeout: 30_000 }).toBe(2);
  await expect(page.locator("#history-trashed")).toHaveCount(0);

  // The link reads again.
  await reader.reload();
  await expect(reader.locator(".reader-workspace")).toBeVisible({ timeout: 15_000 });
  await openContents(reader);
  await reader.locator(".reader-chapter-item:not(.part)", { hasText: "Low water" }).click();
  await expect(reader.locator("#reader-content")).toContainText("noon", { timeout: 15_000 });
  await context.close();
});

test("a file imported as a new manuscript, and into an existing one", async ({ page }) => {
  test.setTimeout(240_000);
  const { bookId } = await saltRoad(page);
  await newManuscript(page, "Tidewater", "Chapter › Scene");
  await expect.poll(async () => (await manuscripts(page, bookId)).length, { timeout: 30_000 }).toBe(2);
  const tide = (await manuscripts(page, bookId)).find((m) => m.title === "Tidewater")!.id;

  // As a new manuscript, its settings copied from the open one (Tidewater).
  await expect(header(page)).toContainText("Tidewater");
  await view(page).getByRole("button", { name: "Import" }).first().click();
  const sheet = visibleSheet(page);
  await expect(sheet.locator("#import-into .mv-opt.on")).toHaveText("Into Tidewater");
  await expect(sheet.locator("#import-into .mv-opt")).toHaveText(["Into The Salt Road", "Into Tidewater", "As a new manuscript"]);
  await sheet.locator("#import-into .mv-opt", { hasText: "As a new manuscript" }).click();
  const [preview] = await Promise.all([
    page.waitForRequest((r) => r.url().includes("/import/preview")),
    chooseFile(page, "Lantern Moths.md", "# Moth one\n\nWings at the lamp.\n\n# Moth two\n\nDust on the sill.\n"),
  ]);
  expect(preview.url()).toContain("new_manuscript=true");
  expect(preview.url()).toContain(`like=${tide}`);
  await sheet.getByRole("button", { name: "Import 2 Chapters" }).click();
  await expect(visibleSheet(page)).toHaveCount(0, { timeout: 30_000 });
  await expect.poll(async () => (await manuscripts(page, bookId)).map((m) => m.title), { timeout: 30_000 }).toEqual(["The Salt Road", "Tidewater", "Lantern Moths"]);
  const moths = (await manuscripts(page, bookId)).find((m) => m.title === "Lantern Moths")!.id;
  expect((await sections(page, bookId, moths)).map((s) => s.title)).toEqual(["Moth one", "Moth two"]);
  // It opens once this device has it, with Tidewater's stack.
  await expect(header(page)).toContainText("Lantern Moths", { timeout: 30_000 });
  await expect(page.locator("#level-stack")).toHaveText("Chapter › Scene");
  await expect(row(page, "Moth two")).toBeVisible();

  // Into an existing one: Tidewater, picked in the dialog.
  await view(page).getByRole("button", { name: "Import" }).first().click();
  await expect(sheet.locator("#import-into .mv-opt.on")).toHaveText("Into Lantern Moths");
  await sheet.locator("#import-into .mv-opt", { hasText: "Into Tidewater" }).click();
  await chooseFile(page, "neap.md", "# Neap\n\nSlack water at the bar.\n");
  await sheet.getByRole("button", { name: "Import 1 Chapters" }).click();
  await expect(visibleSheet(page)).toHaveCount(0, { timeout: 30_000 });
  await expect.poll(async () => (await sections(page, bookId, tide)).map((s) => s.title), { timeout: 30_000 }).toEqual(["Neap"]);
  expect((await sections(page, bookId, moths)).map((s) => s.title)).toEqual(["Moth one", "Moth two"]);
  expect((await manuscripts(page, bookId)).length).toBe(3);
});

test("the last manuscript can be deleted: no manuscript yet, and the + makes one", async ({ page }) => {
  test.setTimeout(180_000);
  const { bookId } = await saltRoad(page);
  await menu(page, "The Salt Road", "Delete manuscript");
  await expect(page.locator("#delete-manuscript")).toContainText("The Salt Road (16 words, 2 chapters) moves to the trash");
  await expect(page.locator("#delete-manuscript")).not.toContainText("beta link");
  await page.getByRole("button", { name: "Delete manuscript", exact: true }).click();
  await expect(page.locator("#binder-no-manuscript")).toHaveText("No manuscript yet.");
  await expect(page.locator("#no-manuscript")).toBeVisible();
  await expect.poll(async () => (await manuscripts(page, bookId)).length, { timeout: 30_000 }).toBe(0);

  // The empty header's + makes one.
  const add = page.locator("#binder > .bsec .bsec-add[title='New manuscript']");
  await expect(add).toBeVisible();
  await add.click();
  const sheet = visibleSheet(page);
  await expect(sheet.locator("input[placeholder='Chapter › Scene']")).toHaveValue("Chapter");
  await sheet.locator("input[placeholder='A title']").fill("Second Start");
  await sheet.getByRole("button", { name: "Make manuscript" }).click();
  await expect(header(page)).toContainText("Second Start");
  await expect(page.locator("#no-manuscript")).toBeHidden();
  await expect.poll(async () => (await manuscripts(page, bookId)).map((m) => m.title), { timeout: 30_000 }).toEqual(["Second Start"]);
});

for (const width of [390, 360]) {
  test.describe(`phone ${width}`, () => {
    test.use({ viewport: { width, height: 800 }, hasTouch: true, isMobile: true });

    test(`New manuscript is a bottom sheet, and each manuscript's row its + (${width})`, async ({ page }) => {
      test.setTimeout(180_000);
      const { bookId } = await saltRoad(page);
      await openSheet(page);
      await newManuscriptButton(page).click();
      // The binder's sheet gives way to the dialog's, which sits on the bottom edge.
      await expect(page.locator(".book-sidebar")).not.toHaveClass(/\bopen\b/);
      const drawer = page.locator(".pw-sheet .rinch-drawer:visible");
      await expect(drawer).toHaveCount(1);
      // (Once it has slid in.)
      await expect.poll(async () => {
        const box = await drawer.boundingBox();
        return box ? [Math.round(box.width), Math.round(box.y + box.height)] : null;
      }).toEqual([width, 800]);
      const sheet = visibleSheet(page);
      await sheet.locator("input[placeholder='A title']").fill("Tidewater");
      await sheet.locator("input[placeholder='Chapter › Scene']").fill("Chapter › Scene");
      await sheet.getByRole("button", { name: "Make manuscript" }).click();
      await expect(header(page)).toContainText("Tidewater");
      await expect.poll(async () => (await manuscripts(page, bookId)).length, { timeout: 30_000 }).toBe(2);

      // Both manuscripts' rows, each with its + inside the screen.
      await openSheet(page);
      await expect(page.locator("#binder .bsec-label", { hasText: "Manuscript" })).toHaveCount(1);
      const adds = page.locator("#binder .badd[title^='New chapter in']");
      await expect(adds).toHaveCount(2);
      for (const add of await adds.all()) {
        const b = await add.boundingBox();
        expect(b).not.toBeNull();
        expect(b!.x + b!.width).toBeLessThanOrEqual(width);
      }
    });
  });
}
