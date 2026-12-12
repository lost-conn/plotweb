import { test, expect } from "@playwright/test";
import { typeInEditor } from "./helpers";
import { NEEDS_CUTOVER, binderBook, binderReset, menu, row, serverSections, serverWords, setLevels, typeTitle } from "./binder-helpers";

/**
 * Phase P, P7c: the hidden-text audit (`docs/phase-p7-binder.md` §2.1, §7 "Hidden
 * text"). A scene nested under a chapter is manuscript text like any chapter's: Find
 * finds it, the reader preview shows it, and the dashboard counts it. A surface that
 * read the top-level chapter list would miss all three.
 */

test.skip(!process.env.PLOTWEB_E2E_CUTOVER, NEEDS_CUTOVER);
test.afterEach(() => binderReset());

const WORD = "zephyrine";

test("a nested scene is found by Find, shown in Preview and counted on the dashboard", async ({ page }) => {
  test.setTimeout(180_000);
  const bookId = await binderBook(page, "Hidden Text", [
    { title: "One", paragraphs: ["Plain words in chapter one."] },
    { title: "Two", paragraphs: ["Plain words in chapter two."] },
  ]);
  const before = await serverWords(page, bookId);
  await setLevels(page, "Hidden Text", "Chapter › Scene");
  await menu(page, "One", "New scene inside");
  await typeTitle(page, "Undertow");
  await row(page, "Undertow").locator(".brow").click();
  await expect(page.locator(".editor-title-input input")).toHaveValue("Undertow");
  await typeInEditor(page, `The ${WORD} light came off the water.`);
  await expect.poll(() => serverSections(page, bookId), { timeout: 30_000 }).toEqual(["One", "Undertow", "Two"]);

  // Dashboard: the count includes the scene's words.
  await expect.poll(() => serverWords(page, bookId), { timeout: 30_000 }).toBeGreaterThan(before);
  const want = await serverWords(page, bookId);
  expect(want).toBe(before + 7);
  await expect(async () => {
    await page.goto("/");
    await expect(
      page.locator(".shelf .bk", { has: page.locator(".bk-meta-title", { hasText: "Hidden Text" }) }).first().locator(".bk-meta-stats"),
    ).toContainText(`${want} words`, { timeout: 2_000 });
  }).toPass({ timeout: 30_000 });

  // Find, over the whole book, from another chapter: the scene is searched too.
  await page.goto(`/project/${bookId}`);
  await expect(row(page, "Two")).toBeVisible({ timeout: 30_000 });
  await row(page, "Two").locator(".brow").click();
  await expect(page.locator(".editor-title-input input")).toHaveValue("Two");
  await page.keyboard.press("Control+Shift+F");
  await expect(page.locator(".find-panel")).toBeVisible();
  await page.locator("#find-query").fill(WORD);
  await expect(
    page.locator(".find-panel .find-group").filter({ has: page.locator(".find-group-title", { hasText: "Undertow" }) }),
  ).toBeVisible({ timeout: 15_000 });

  // Preview: the scene reads inside its chapter (`binder-reader-pages.spec.ts`).
  await page.goto(`/preview/${bookId}`);
  await expect(page.getByText("Preview", { exact: true }).first()).toBeVisible();
  const scene = await page.request.get(`/api/books/${bookId}/sections`);
  const sections = (await scene.json()) as { id: string; title: string; content: string }[];
  expect(sections.map((s) => s.title)).toEqual(["One", "Undertow", "Two"]);
  expect(sections[1].content).toContain(WORD);
  await page.locator(".reader-topbar .rinch-action-icon").first().click();
  await page.locator(".reader-chapter-item", { hasText: "One" }).click();
  await expect(page.locator("#reader-content")).toContainText(WORD, { timeout: 15_000 });
});
