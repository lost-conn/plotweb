import { test, expect, Locator, Page } from "@playwright/test";
import { binderBook, chrome, menu, row } from "./binder-helpers";
import { asReader, novel, openPage } from "./reader-helpers";
import { createBetaLink, createNote, openSheet, serverChapterId } from "./helpers";

/**
 * The sidebar's tools sit beside what they act on: Timeline on the Notes header, Typography
 * on the project's title, New manuscript on the Manuscript header, a manuscript's beta
 * readers and new chapter on its own row, the preview on every chapter and scene. The strip
 * at the bottom keeps what acts on no one thing above it. (Several manuscripts:
 * manuscripts.spec.ts; the tools rail: panes.spec.ts; no binder: no-binder.spec.ts.)
 */

const BOOK = [
  { title: "Harbour", paragraphs: ["The harbour at dawn was loud with gulls and rope."] },
  { title: "Inland", paragraphs: ["Inland the salt dried white on the fences."] },
];

/** Move the keyboard onto `button` as Tab would, and press `key`. */
async function press(page: Page, button: Locator, key: "Enter" | "Space") {
  await expect(button).toHaveAttribute("tabindex", "0");
  await expect(button).toHaveAttribute("role", "button");
  await expect(button).toHaveAttribute("aria-label", /\S/);
  await button.focus();
  await page.keyboard.press(key);
}

const opacity = (at: Locator) => at.evaluate((e) => Number(getComputedStyle(e).opacity));
const box = async (at: Locator) => (await at.boundingBox())!;

/** A comment on `quote` through the beta link `token`. */
async function says(page: Page, token: string, chapter: string, quote: string, comment: string) {
  const sent = await page.request.post(`/api/beta/${token}/feedback`, {
    data: { chapter_id: chapter, selected_text: quote, context_block: quote, comment },
  });
  expect(sent.ok(), await sent.text()).toBeTruthy();
}

test("the strip keeps four tools, all of them inside it, and the others work by keyboard where they are", async ({ page }) => {
  test.setTimeout(120_000);
  await binderBook(page, "The Salt Road", BOOK);
  const strip = page.locator(".ws-tools");
  expect(await strip.locator(".tool").evaluateAll((t) => t.map((x) => x.getAttribute("data-tip")))).toEqual([
    "Layout",
    "History",
    "Theme",
    "All projects",
  ]);
  const side = await box(page.locator(".book-sidebar"));
  for (const tool of await strip.locator(".tool").all()) {
    const b = await box(tool);
    expect(b.x + b.width).toBeLessThanOrEqual(side.x + side.width);
    await expect(tool).toHaveAttribute("tabindex", "0");
  }

  await press(page, page.locator("#tool-timeline"), "Space");
  await expect(page.locator("#timeline-pane")).toBeVisible();
  await press(page, page.locator("#tool-typography"), "Enter");
  await expect(page.locator("#pw-paragraph-spacing")).toBeVisible();
  // The title it sits on opens the project's settings; the button does not.
  await expect(page.locator(".pw-sheet-body:visible")).toHaveCount(0);
  await press(page, row(page, "The Salt Road").locator(".breaders"), "Enter");
  await expect(page.getByRole("heading", { name: "Beta Readers" })).toBeVisible();

  await press(page, page.locator("#tool-new-manuscript"), "Enter");
  await expect(page.locator(".pw-sheet-body:visible input[placeholder='A title']")).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(page.locator(".pw-sheet-body:visible")).toHaveCount(0);

  // A new chapter from the manuscript's row: made in it, the row neither opened nor folded.
  await press(page, row(page, "The Salt Road").locator(".badd"), "Space");
  const name = page.locator("#binder input#chapter-inline-title");
  await expect(name).toBeFocused();
  await name.fill("Upriver");
  await name.press("Enter");
  await expect(row(page, "Upriver")).toBeVisible();
  await expect(row(page, "Harbour")).toBeVisible();
  await expect(page.locator("#manuscript-view:visible")).toHaveCount(0);
});

test("a chapter's preview takes its word count's place, and opens the reader at it", async ({ page }) => {
  test.setTimeout(120_000);
  const bookId = await binderBook(page, "The Salt Road", BOOK);
  const inland = row(page, "Inland");
  const [preview, words] = [inland.locator(".bprev"), inland.locator(".bw")];
  await expect(words).toHaveText("8");
  await page.mouse.move(900, 400);
  expect(await opacity(preview)).toBe(0);
  const before = [await box(inland), await box(inland.locator(".btitle")), await box(words)];

  await inland.hover();
  await expect.poll(() => opacity(preview)).toBe(1);
  await expect(words).toBeHidden();
  expect([await box(inland), await box(inland.locator(".btitle")), (await words.evaluate((e) => {
    const { x, y, width, height } = e.getBoundingClientRect();
    return { x, y, width, height };
  }))]).toEqual(before);
  // It stands over the count, not beside it.
  const over = await box(preview);
  expect(Math.abs(over.x + over.width - (before[2].x + before[2].width))).toBeLessThanOrEqual(6);

  // The same under the keyboard, on another row than the pointer's.
  await page.mouse.move(900, 400);
  await expect(words).toBeVisible();
  await preview.focus();
  await page.keyboard.press("Shift+Tab");
  await page.keyboard.press("Tab");
  await expect(preview).toBeFocused();
  await expect.poll(() => opacity(preview)).toBe(1);
  await expect(words).toBeHidden();
  await expect(inland).not.toHaveClass(/\bsel\b/);
  await page.keyboard.press("Enter");
  await expect(page).toHaveURL(new RegExp(`/preview/${bookId}\\?section=[^&]+$`));
  await expect(page.locator("#reader-content")).toContainText("Inland the salt dried", { timeout: 15_000 });

  // The address opens the same again, and the one without a section the contents, as ever.
  await page.reload();
  await expect(page.locator("#reader-content")).toContainText("Inland the salt dried", { timeout: 15_000 });
  await page.goto(`/preview/${bookId}`);
  await openPage(page, "Harbour");
  await expect(page.locator("#reader-content")).toContainText("gulls");
});

test("a scene's preview opens its chapter's page at the scene, and what no reader sees has none", async ({ page }) => {
  test.setTimeout(180_000);
  await novel(page, true);
  await chrome(page);
  await row(page, "Dusk").hover();
  await row(page, "Dusk").locator(".bprev").click();
  await expect(page.locator("#reader-content")).toContainText("The dusk boat", { timeout: 15_000 });
  // The scene is on the screen shown, which is not the page's first.
  const shown = (words: string) =>
    page.evaluate(async (words) => {
      const root = document.querySelector("#reader-content")!;
      await Promise.all(root.getAnimations().map((a) => a.finished));
      const frame = document.querySelector("#reader-viewport")!.getBoundingClientRect();
      const p = [...root.querySelectorAll("p")].find((p) => p.textContent!.includes(words))!;
      return [...p.getClientRects()].some((r) => r.left >= frame.left - 1 && r.right <= frame.right + 1);
    }, words);
  await expect.poll(() => shown("The dusk boat never came.")).toBe(true);
  expect(await shown("The first chapter opens here.")).toBe(false);

  await page.goBack();
  await expect(row(page, "Dusk")).toBeVisible({ timeout: 30_000 });
  await createNote(page, "Ines");
  await expect(row(page, "Two").locator(".bprev")).toHaveCount(1);
  await menu(page, "Two", /^\s*Exclude/);
  await expect(row(page, "Two").locator(".bprev")).toHaveCount(0);
  await expect(row(page, "Ines").locator(".bprev")).toHaveCount(0);
  await menu(page, "Dusk", "Delete");
  await page.locator("#binder-trash").click();
  await expect(row(page, "Dusk").locator(".brestore")).toBeVisible();
  await expect(row(page, "Dusk").locator(".bprev")).toHaveCount(0);
  // Nor in their menus.
  await row(page, "Ines").hover();
  await row(page, "Ines").locator(".bmore").click();
  await expect(page.locator("#binder .bmenu .bmi", { hasText: "Rename" })).toBeVisible();
  await expect(page.locator("#binder .bmenu .bmi", { hasText: "Preview" })).toHaveCount(0);
});

test("the beta readers button counts the feedback waiting, as it comes and is resolved", async ({ page, browser }) => {
  test.setTimeout(120_000);
  const bookId = await binderBook(page, "The Salt Road", BOOK);
  const harbour = await serverChapterId(page, bookId, "Harbour");
  const token = await createBetaLink(page, bookId, "Wren");
  await page.reload();
  const readers = row(page, "The Salt Road").locator(".breaders");
  await expect(readers).toHaveAttribute("aria-label", "Beta readers of The Salt Road");
  // A link is not something waiting.
  await expect(readers.locator(".badge")).toHaveCount(0);

  const { context, reader } = await asReader(browser, token);
  await says(reader, token, harbour, "loud with gulls", "Too loud?");
  await says(reader, token, harbour, "and rope", "Whose rope?");
  await context.close();
  await page.mouse.move(900, 400);
  await expect(readers.locator(".badge")).toHaveText("2");
  await expect(readers.locator(".badge")).toBeVisible();
  await expect(readers).toHaveAttribute("title", "Beta readers: 2 comments waiting");
  await expect(readers).toHaveAttribute("aria-label", "Beta readers of The Salt Road: 2 comments waiting");

  // Nothing is asked of the server for it but what the page asks for once.
  const asked: string[] = [];
  page.on("request", (r) => /\/feedback$/.test(new URL(r.url()).pathname) && asked.push(r.method()));
  await page.reload();
  await expect(readers.locator(".badge")).toHaveText("2");
  expect(asked.filter((m) => m === "GET")).toHaveLength(1);

  const waiting = (await (await page.request.get(`/api/books/${bookId}/feedback`)).json()) as { id: string }[];
  for (const [i, left] of [[0, "1"], [1, null]] as const) {
    const done = await page.request.put(`/api/books/${bookId}/feedback/${waiting[i].id}/resolve`);
    expect(done.ok()).toBeTruthy();
    if (left) await expect(readers.locator(".badge")).toHaveText(left);
    else await expect(readers.locator(".badge")).toHaveCount(0);
  }
});

test("Sign out is in Settings", async ({ page }) => {
  await binderBook(page, "The Salt Road", BOOK);
  await page.locator('.ws-tools .tool[data-tip="All projects"]').click();
  await expect(page.getByRole("button", { name: "Sign out" })).toBeVisible();
  await page.locator(".dash-topbar-right .dash-settings").click();
  await page.locator("#settings-sign-out").getByRole("button", { name: "Sign out" }).click();
  await expect(page).toHaveURL(/\/login/);
});

test.describe("phone", () => {
  test.use({ viewport: { width: 390, height: 800 }, hasTouch: true, isMobile: true });

  test("everything is in the sheet, and the preview in the row's menu", async ({ page }) => {
    test.setTimeout(120_000);
    const bookId = await binderBook(page, "The Salt Road", BOOK);
    await openSheet(page);
    const harbour = row(page, "Harbour");
    await expect(harbour.locator(".bprev")).toBeHidden();
    const root = row(page, "The Salt Road");
    const tools = ["#tool-typography", "#tool-new-manuscript", "#tool-timeline", "#tool-new-note"].map((id) => page.locator(id));
    tools.push(root.locator(".breaders"), root.locator(".badd"));
    for (const tip of ["History", "Theme", "All projects"]) tools.push(page.locator(`.ws-tools .tool[data-tip="${tip}"]`));
    for (const tool of tools) {
      await expect(tool).toBeVisible();
      const b = await box(tool);
      expect(b.x + b.width).toBeLessThanOrEqual(390);
      expect(b.y + b.height).toBeLessThanOrEqual(800);
    }

    await page.locator("#tool-timeline").tap();
    await expect(page.locator(".book-sidebar")).not.toHaveClass(/\bopen\b/);
    await expect(page.locator("#timeline-pane")).toBeVisible();
    await openSheet(page);
    await root.locator(".breaders").tap();
    await expect(page.locator(".book-sidebar")).not.toHaveClass(/\bopen\b/);
    await expect(page.getByRole("heading", { name: "Beta Readers" })).toBeVisible();

    await openSheet(page);
    await harbour.locator(".bmore").tap();
    await page.locator("#binder .bmenu .bmi", { hasText: "Preview as reader" }).tap();
    await expect(page).toHaveURL(new RegExp(`/preview/${bookId}\\?section=`));
    await expect(page.locator("#reader-content")).toContainText("gulls", { timeout: 15_000 });
  });
});
