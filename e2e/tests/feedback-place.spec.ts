import { test, expect, Browser, Page } from "@playwright/test";
import {
  createBetaLink,
  createBook,
  importChapters,
  openChapter,
  openFeedbackSidebar,
  registerNewUser,
  returnChrome,
} from "./helpers";
import { asReader, comment, openPage, select } from "./reader-helpers";

/**
 * A comment keeps its place while the author works on (`plotweb_common::feedback_place`): on
 * the reader's page as the server says, in the author's editor as the editor finds it.
 */

const BELLS = "The bell rang. The bell rang. The bell rang.";
const LAKE = "Moonlight fell on the silver lake that night.";
const CHANGED = "This passage has changed.";

const editor = (page: Page) => page.locator("#editor-main [data-pm-editor]");
const card = (page: Page, said: string) => page.locator(".editor-feedback-sidebar .feedback-card", { hasText: said });
const words = (of: { allTextContents(): Promise<string[]> }) => async () => (await of.allTextContents()).join("|");

/** Harbour, read by Ana, who has left `quotes` (the words, which of them, what she says). */
async function commented(page: Page, browser: Browser, quotes: [string, number, string][]) {
  await registerNewUser(page);
  const bookId = await createBook(page, "Placed");
  const [harbour] = await importChapters(page, bookId, [{ title: "Harbour", paragraphs: [BELLS, LAKE, "Nobody came."] }]);
  const token = await createBetaLink(page, bookId, "Ana");
  const { context, reader } = await asReader(browser, token, { width: 1200, height: 800 });
  await openPage(reader, "Harbour");
  await expect(reader.locator("#reader-content")).toContainText("Moonlight");
  for (const [quote, nth, said] of quotes) {
    await select(reader, quote, quote, nth);
    await comment(reader, said);
    await expect(reader.locator(".feedback-tooltip.visible")).toHaveCount(0);
  }
  await expect(reader.locator("mark.rd-mark")).toHaveCount(quotes.length);
  await page.goto(`/project/${bookId}`);
  await openChapter(page, "Harbour");
  await expect(editor(page)).toContainText("Moonlight");
  await openFeedbackSidebar(page);
  return { bookId, harbour, token, context, reader };
}

/** Select `of` in the author's editor with the keyboard: `from` characters into paragraph `i`. */
async function selectIn(page: Page, i: number, from: number, length: number) {
  await editor(page).locator("p").nth(i).click();
  await page.keyboard.press("Home");
  for (let n = 0; n < from; n++) await page.keyboard.press("ArrowRight");
  for (let n = 0; n < length; n++) await page.keyboard.press("Shift+ArrowRight");
}

/** The reader's page, opened again once the server has `text`. */
async function readAgain(page: Page, reader: Page, bookId: string, harbour: string, text: string) {
  await expect
    .poll(async () => (await page.request.get(`/api/books/${bookId}/chapters/${harbour}`)).text(), { timeout: 20_000 })
    .toContain(text);
  await reader.reload();
  await openPage(reader, "Harbour");
  await expect(reader.locator("#reader-content")).toContainText(text);
}

/** How much text of its paragraph stands before the mark. */
const before = (reader: Page) =>
  reader.locator("mark.rd-mark").evaluate((mark) => {
    const range = document.createRange();
    range.selectNodeContents(mark.closest("p")!);
    range.setEndBefore(mark);
    return range.toString();
  });

test("of several identical words the one selected is marked, on both sides, whatever is written before it", async ({ page, browser }) => {
  const { bookId, harbour, context, reader } = await commented(page, browser, [["bell", 1, "This one."]]);
  try {
    expect(await before(reader)).toBe("The bell rang. The ");
    await selectIn(page, 0, 0, 0);
    await page.keyboard.type("At noon a bell. ");
    await readAgain(page, reader, bookId, harbour, "At noon");
    await expect(reader.locator("mark.rd-mark")).toHaveText("bell");
    expect(await before(reader)).toBe("At noon a bell. The bell rang. The ");

    await returnChrome(page);
    await card(page, "This one.").locator(".feedback-quote").click();
    const lit = page.locator("#editor-main .feedback-highlight");
    await expect(lit).toHaveText("bell");
    const left = await lit.evaluate((el) => {
      const range = document.createRange();
      range.selectNodeContents(el.closest("p")!);
      range.setEndBefore(el);
      return range.toString();
    });
    expect(left).toBe("At noon a bell. The bell rang. The ");
    await expect(card(page, "This one.")).not.toContainText(CHANGED);
  } finally {
    await context.close();
  }
});

test("a reworded passage is marked as it is now, and a deleted one where it was", async ({ page, browser }, info) => {
  const { bookId, harbour, context, reader } = await commented(page, browser, [["silver lake that", 0, "Lovely."]]);
  const mine = card(page, "Lovely.");
  const theirs = reader.locator(".reader-fb-card");
  try {
    // "lake" becomes "sea": said beside the comment without anything being pressed.
    await selectIn(page, 1, LAKE.indexOf("lake"), "lake".length);
    await page.keyboard.type("sea");
    await expect(mine).toContainText(CHANGED);
    await expect(mine.locator(".feedback-quote")).toContainText("silver lake that");
    await returnChrome(page);
    await mine.locator(".feedback-quote").click();
    await expect.poll(words(page.locator("#editor-main .feedback-highlight"))).toBe("silver sea that");
    await page.screenshot({ path: info.outputPath("author-reworded.png") });
    await readAgain(page, reader, bookId, harbour, "silver sea");
    await expect(reader.locator("mark.rd-mark")).toHaveText("silver sea that");
    await reader.locator(".reader-fb-toggle:visible").click();
    await expect(theirs).toContainText(CHANGED);
    await expect(theirs).toContainText("silver lake that");
    await reader.screenshot({ path: info.outputPath("reader-reworded.png") });

    // Written back: as it was.
    await selectIn(page, 1, LAKE.indexOf("lake"), "sea".length);
    await page.keyboard.type("lake");
    await expect(mine).not.toContainText(CHANGED);

    await selectIn(page, 1, LAKE.indexOf("silver"), "silver lake that ".length);
    await page.keyboard.press("Delete");
    await expect(mine).toContainText(CHANGED);
    await returnChrome(page);
    await mine.locator(".feedback-quote").click();
    await expect(page.locator("#editor-main .feedback-spot-after")).toBeVisible();
    expect(await editor(page).locator("p").nth(1).textContent()).toBe("Moonlight fell on the night.");
    await page.screenshot({ path: info.outputPath("author-deleted.png") });
    await expect(page.locator("#editor-main .feedback-spot-after")).toHaveCount(0);
    await readAgain(page, reader, bookId, harbour, "on the night");
    await expect(reader.locator("mark.rd-mark-spot")).toHaveCount(1);
    expect(await before(reader)).toMatch(/^Moonlight fell on the ?$/);
    await reader.locator(".reader-fb-toggle:visible").click();
    await expect(theirs).toContainText(CHANGED);
    await theirs.locator(".reader-fb-said").click();
    await expect(theirs).toHaveClass(/current/);
    await reader.screenshot({ path: info.outputPath("reader-deleted.png") });
    // The spot leads to the comment as an underline does.
    await reader.locator(".reader-fb-toggle:visible").click();
    await reader.locator("mark.rd-mark-spot").click();
    await expect(theirs).toHaveClass(/current/);
  } finally {
    await context.close();
  }
});

test("a paragraph joined, split or made a list keeps its comment, by its words", async ({ page, browser }) => {
  const { bookId, harbour, context, reader } = await commented(page, browser, [["silver lake that", 0, "Lovely."]]);
  const lit = () => words(page.locator("#editor-main .feedback-highlight"))();
  const leads = async () => {
    await returnChrome(page);
    await card(page, "Lovely.").locator(".feedback-quote").click();
    await expect.poll(lit).toBe("silver lake that");
    await expect(page.locator("#editor-main .feedback-highlight")).toHaveCount(0);
    await expect(card(page, "Lovely.")).not.toContainText(CHANGED);
  };
  try {
    await selectIn(page, 1, 0, 0);
    await page.keyboard.press("Backspace");
    await expect(editor(page).locator("p")).toHaveCount(2);
    await leads();
    await readAgain(page, reader, bookId, harbour, "rang.Moonlight");
    await expect(reader.locator("mark.rd-mark")).toHaveText("silver lake that");
    // The keyboard is the text's again, after the card's.
    await editor(page).locator("p").nth(1).click();
    await page.keyboard.press("Control+z");
    await expect(editor(page).locator("p")).toHaveCount(3);
    await selectIn(page, 1, 10, 0);
    await page.keyboard.press("Enter");
    await expect(editor(page).locator("p")).toHaveCount(4);
    await leads();
  } finally {
    await context.close();
  }
});
