import { test, expect, Locator, Page } from "@playwright/test";
import {
  createBetaLink,
  createBook,
  feedbackButton,
  importChapters,
  openBetaReadersPane,
  openChapter,
  openFeedbackSidebar,
  registerNewUser,
} from "./helpers";

/**
 * The feedback rail of the scene editor: closed until it is asked for, opened and closed by
 * its button and its ✕ at every width, its room the text's.
 */

const layout = (page: Page) => page.locator(".editor-layout");
const rail = (page: Page) => page.locator(".editor-feedback-sidebar");
const room = async (page: Page) => (await layout(page).locator(".editor-scroll").boundingBox())!;
const surface = (page: Page) => page.locator("#editor-main [data-pm-editor]");
const close = (page: Page) => rail(page).getByRole("button", { name: "Close feedback" });
const LATE = "Line 30 of the harbour log";

async function commentedScene(page: Page, viewport = { width: 1440, height: 900 }) {
  await page.setViewportSize(viewport);
  await registerNewUser(page);
  const bookId = await createBook(page, "Rail Lines");
  const [long] = await importChapters(page, bookId, [
    {
      title: "Long",
      paragraphs: Array.from(
        { length: 40 },
        (_, i) => `Line ${i + 1} of the harbour log. ${"The tide came in over the flats while the lamps were still lit. ".repeat(4)}`,
      ),
    },
    { title: "Quiet", paragraphs: ["Nobody has said a thing."] },
  ]);
  const token = await createBetaLink(page, bookId, "Ana");
  const made = await page.request.post(`/api/beta/${token}/feedback`, {
    data: { chapter_id: long, selected_text: LATE, context_block: "", comment: "Which log?" },
  });
  expect(made.ok()).toBeTruthy();
  await page.goto(`/project/${bookId}`);
  await openChapter(page, "Long");
  await expect(surface(page)).toContainText("Line 1 of");
  await expect(layout(page).locator("[data-pm-readonly]")).toHaveCount(0);
  return bookId;
}

/** The paragraphs with any of their text in sight, by number. */
const inSight = (page: Page) =>
  page.evaluate(() => {
    const box = document.querySelector("#editor-main")!.getBoundingClientRect();
    const pane = document.querySelector(".editor-layout .editor-scroll")!.getBoundingClientRect();
    return [...document.querySelectorAll("#editor-main [data-pm-editor] p")]
      .map((p, i) => [i + 1, [...p.getClientRects()]] as const)
      .filter(([, rects]) =>
        rects.some((r) => r.right > box.left + 1 && r.left < box.right - 1 && r.bottom > pane.top + 1 && r.top < pane.bottom - 1),
      )
      .map(([i]) => i);
  });

test("closed until asked for; on a wide window its button and its cross close it, and the text has the room", async ({ page }) => {
  await commentedScene(page);
  await expect(rail(page)).toBeHidden();
  const wide = await room(page);

  await openFeedbackSidebar(page);
  await expect(rail(page)).toBeVisible();
  expect(wide.width - (await room(page)).width).toBeCloseTo(300, 0);
  await openFeedbackSidebar(page, false);
  await expect(rail(page)).toBeHidden();
  expect((await room(page)).width).toBe(wide.width);

  // The cross, with the caret in the text: the next key typed goes there.
  await openFeedbackSidebar(page);
  await surface(page).locator("p").nth(1).click();
  await close(page).click();
  await expect(rail(page)).toBeHidden();
  await page.keyboard.type("@@");
  await expect(surface(page).locator("p").nth(1)).toContainText("@@");
  // And from a reply half typed: to the text too.
  await openFeedbackSidebar(page);
  await rail(page).locator("textarea").click();
  await close(page).click();
  await expect(rail(page)).toBeHidden();
  // The keyboard is given back a moment after the rail is gone.
  await expect.poll(() => page.evaluate(() => !!document.activeElement?.closest(".feedback-reply-input"))).toBe(false);
  await page.keyboard.type("%%");
  await expect(surface(page)).toContainText("%%");
});

test("one column: the same text stays at the top as it opens and closes", async ({ page }) => {
  await commentedScene(page, { width: 1100, height: 800 });
  await layout(page).locator(".editor-scroll").evaluate((el) => (el.scrollTop = 2500));
  const [at] = await inSight(page);
  expect(at).toBeGreaterThan(5);
  await openFeedbackSidebar(page);
  await page.waitForTimeout(250);
  expect((await inSight(page))[0]).toBe(at);
  await close(page).click();
  await page.waitForTimeout(250);
  expect((await inSight(page))[0]).toBe(at);
});

test("two columns: laid out again for the room, the same text in sight", async ({ page }) => {
  await page.addInitScript(() => localStorage.setItem("editor/v1/columns", "1"));
  await commentedScene(page, { width: 1600, height: 900 });
  await expect(layout(page).locator(".editor-scroll")).toHaveAttribute("data-columns");
  await page.getByRole("button", { name: "Later columns" }).click();
  await page.waitForTimeout(300);
  const [first] = await inSight(page);
  expect(first).toBeGreaterThan(3);
  await openFeedbackSidebar(page);
  await page.waitForTimeout(400);
  expect(await inSight(page)).toContain(first);
  await close(page).click();
  await page.waitForTimeout(400);
  expect(await inSight(page)).toContain(first);
});

test("a comment opened from the beta readers pane opens it, the words in sight", async ({ page }) => {
  await commentedScene(page);
  await openBetaReadersPane(page);
  await page.locator(".feedback-card", { hasText: "Which log?" }).locator(".feedback-quote").click();
  await expect(rail(page)).toBeVisible();
  await expect.poll(() => inSight(page)).toContain(30);
});

test("the rail goes to the bottom, the footer is under the text only", async ({ page }) => {
  const box = async (at: Locator) => (await at.boundingBox())!;
  const footer = layout(page).locator(".editor-footer");
  await page.addInitScript(() => localStorage.setItem("editor/v1/columns", "1"));
  await commentedScene(page, { width: 1600, height: 900 });
  await expect(page.locator(".columns-pager")).toBeVisible();
  const [text, was] = [await room(page), await box(footer)];
  // Closed: right under the text, centred on it.
  expect(was.y).toBeCloseTo(text.y + text.height, 0);
  expect(was.x + was.width / 2).toBeCloseTo(text.x + text.width / 2, 0);
  for (const width of [1600, 1100]) {
    await page.setViewportSize({ width, height: 900 });
    if (await rail(page).isHidden()) await openFeedbackSidebar(page);
    await page.waitForTimeout(300);
    const [r, all] = [await box(rail(page)), await box(layout(page))];
    expect(r.y + r.height).toBeCloseTo(all.y + all.height, 0);
    for (const part of [footer, footer.locator(".save-indicator"), footer.locator(".editor-word-count")]) {
      const at = await box(part);
      expect(at.x + at.width).toBeLessThanOrEqual(r.x);
      expect(at.y + at.height).toBeLessThanOrEqual(all.y + all.height + 1);
    }
    await shot(page, `rail-open-${width}`);
  }
});

test("its button is at the right end of the toolbar, in sight however narrow, and only with feedback", async ({ page }) => {
  await commentedScene(page);
  const toolbar = layout(page).locator(".toolbar-slot > .bar");
  await expect(toolbar.getByRole("button", { name: "Feedback" })).toBeVisible();
  await expect(feedbackButton(page)).toHaveCount(1);
  for (const width of [1440, 820, 600, 390]) {
    await page.setViewportSize({ width, height: 800 });
    await expect(async () => {
      const [b, t, bar] = [
        (await feedbackButton(page).boundingBox())!,
        (await toolbar.locator(".toolbar").boundingBox())!,
        (await toolbar.boundingBox())!,
      ];
      expect(bar.x + bar.width, `${width}`).toBeLessThanOrEqual(width);
      expect(b.x, `${width}`).toBeGreaterThanOrEqual(t.x + t.width - 1);
      expect(b.x + b.width, `${width}`).toBeLessThanOrEqual(bar.x + bar.width);
    }).toPass({ timeout: 5000 });
    await shot(page, `toolbar-${width}`);
  }
  // On a phone it opens the sheet.
  await feedbackButton(page).click();
  await expect(rail(page)).toHaveCSS("position", "fixed");
  await expect(rail(page)).toBeVisible();
  await shot(page, "rail-phone");
  await close(page).click();
  await expect(rail(page)).toBeHidden();

  // Pressed, it leaves the caret in the text.
  await page.setViewportSize({ width: 1440, height: 900 });
  await surface(page).locator("p").nth(1).click();
  await feedbackButton(page).click();
  await page.keyboard.type("@@");
  await expect(surface(page).locator("p").nth(1)).toContainText("@@");
  // Collapsed, the toolbar brings it up with it.
  await toolbar.getByRole("button", { name: "Collapse toolbar" }).click();
  await expect(feedbackButton(page)).toBeHidden();
  await layout(page).locator(".toolbar-slot .bar-handle").hover();
  await feedbackButton(page).click();
  await expect(rail(page)).toBeHidden();

  await openChapter(page, "Quiet");
  await expect(surface(page)).toContainText("Nobody has said");
  await expect(feedbackButton(page)).toHaveCount(0);
});

test("with no toolbar to stand in, the button is in the header", async ({ page }) => {
  const bookId = await commentedScene(page);
  await page.route(`**/api/books/${bookId}`, async (route) => {
    const res = await route.fetch();
    const book = await res.json();
    delete book.binder;
    await route.fulfill({ response: res, json: book });
  });
  await page.goto(`/project/${bookId}`);
  await page.locator("#plain-list .plain-row", { hasText: "Long" }).click();
  await expect(surface(page)).toContainText("Line 1 of");
  await expect(layout(page).locator(".toolbar-slot")).toBeHidden();
  await expect(layout(page).locator(".header-slot").getByRole("button", { name: "Feedback" })).toBeVisible();
  await openFeedbackSidebar(page);
  await shot(page, "read-only");
  await openFeedbackSidebar(page, false);
  await page.unrouteAll({ behavior: "ignoreErrors" });
});

async function shot(page: Page, name: string) {
  if (process.env.SHOT_DIR) await page.screenshot({ path: `${process.env.SHOT_DIR}/${name}.png` });
}
