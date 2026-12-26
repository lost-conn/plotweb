import { test, expect, Page } from "@playwright/test";
import {
  createBetaLink,
  createBook,
  importChapters,
  openBetaReadersPane,
  openChapter,
  openFeedbackSidebar,
  registerNewUser,
  returnChrome,
} from "./helpers";

/**
 * Clicking a comment's quote scrolls to the words and highlights them for about two
 * seconds. The highlight is the editor's own (a decoration, as Find's marks are): it used
 * to be `<mark>`s put into the editor's DOM behind its back, after which the editor drew
 * into text nodes that were no longer on the page. What was typed was saved and not shown,
 * or shown twice.
 *
 * So every test here says what is on screen, and what is on the server.
 */

// Short enough that each stays one line, whatever is typed into it: Home and End go by lines.
const FIRST = "The harbour bell rang twice before anyone moved.";
const SECOND = "Moonlight fell on the silver lake that night.";
const CLIFF = "Nothing grew on the cliff path.";

const editor = (page: Page) => page.locator("#editor-main [data-pm-editor]");
const highlight = (page: Page) => page.locator("#editor-main .feedback-highlight");
const quote = (page: Page, comment: string) =>
  page.locator(".editor-feedback-sidebar .feedback-card", { hasText: comment }).locator(".feedback-quote");

/** The open scene's paragraphs, as the page has them. */
const shown = (page: Page) => editor(page).locator("p").evaluateAll((ps) => ps.map((p) => p.textContent));

/** What is highlighted now, in order. */
const highlighted = async (page: Page) => (await highlight(page).allTextContents()).join("|");

type Doc = { text?: string; type?: string; content?: Doc[] };

/** A scene's paragraphs, as the server has them. */
async function onServer(page: Page, bookId: string, chapter: string): Promise<string[]> {
  const { content } = (await (await page.request.get(`/api/books/${bookId}/chapters/${chapter}`)).json()) as {
    content: string;
  };
  const text = (node: Doc): string => node.text ?? (node.content ?? []).map(text).join("");
  return content.startsWith("{") ? (JSON.parse(content) as Doc).content!.map(text) : [content];
}

/** The scene reads `paragraphs`, on screen at once and on the server once it has synced. */
async function reads(page: Page, bookId: string, chapter: string, paragraphs: string[]) {
  expect(await shown(page)).toEqual(paragraphs);
  await expect.poll(() => onServer(page, bookId, chapter), { timeout: 20_000 }).toEqual(paragraphs);
}

/**
 * A project with the scene Harbour (`paragraphs`) and the scene Cliff, and a reader's
 * comment on each of `quotes` in Harbour, named after its place in the list: "Note 0", ….
 * Harbour is open, its comments beside it.
 */
async function commentedScene(page: Page, quotes: string[], paragraphs = [FIRST, SECOND]) {
  await registerNewUser(page);
  const bookId = await createBook(page, "Quoted");
  const [harbour, cliff] = await importChapters(page, bookId, [
    { title: "Harbour", paragraphs },
    { title: "Cliff", paragraphs: [CLIFF] },
  ]);
  const token = await createBetaLink(page, bookId, "Ana");
  for (const [i, selected_text] of quotes.entries()) {
    const made = await page.request.post(`/api/beta/${token}/feedback`, {
      data: { chapter_id: harbour, selected_text, context_block: "", comment: `Note ${i}` },
    });
    expect(made.ok()).toBeTruthy();
  }
  await page.goto(`/project/${bookId}`);
  await openChapter(page, "Harbour");
  await expect(editor(page)).toContainText("harbour bell");
  await openFeedbackSidebar(page);
  return { bookId, harbour, cliff };
}

/** Put the caret at the end of paragraph `i`, by clicking there. */
async function caretAtEndOf(page: Page, i: number) {
  await editor(page).locator("p").nth(i).click();
  await page.keyboard.press("End");
}

test("text typed after a quote that starts its paragraph was shown is drawn, once", async ({ page }) => {
  const { bookId, harbour } = await commentedScene(page, ["Moonlight fell"]);
  await quote(page, "Note 0").click();
  await expect.poll(() => highlighted(page)).toBe("Moonlight fell");
  await expect(highlight(page)).toHaveCount(0);

  await caretAtEndOf(page, 1);
  await page.keyboard.type(" Typed.");
  await reads(page, bookId, harbour, [FIRST, `${SECOND} Typed.`]);
});

for (const [where, words] of [
  ["in the middle of", "silver lake"],
  ["at the start of", "Moonlight fell"],
  ["at the end of", "that night."],
  ["that is the whole of", SECOND],
]) {
  test(`typing in the paragraph while a quote ${where} it is highlighted draws the text once`, async ({ page }) => {
    const { bookId, harbour } = await commentedScene(page, [words]);
    await quote(page, "Note 0").click();
    await expect.poll(() => highlighted(page)).toBe(words);

    await caretAtEndOf(page, 1);
    await page.keyboard.type(" Typed.");
    await page.keyboard.press("Home");
    await page.keyboard.type("Then ");
    const typed = [FIRST, `Then ${SECOND} Typed.`];
    // While it is highlighted: still those words and no others.
    expect(await highlighted(page)).toBe(words);
    expect(await shown(page)).toEqual(typed);
    // And after.
    await expect(highlight(page)).toHaveCount(0);
    await page.keyboard.press("End");
    await page.keyboard.type(" More.");
    await reads(page, bookId, harbour, [FIRST, `Then ${SECOND} Typed. More.`]);
  });
}

test("typing inside the highlighted words, and undoing it", async ({ page }) => {
  const { bookId, harbour } = await commentedScene(page, ["silver lake"]);
  await caretAtEndOf(page, 1);
  await page.keyboard.type(" Before.");
  await returnChrome(page);
  await quote(page, "Note 0").click();
  await expect.poll(() => highlighted(page)).toBe("silver lake");

  await highlight(page).click(); // The caret lands between two of its letters.
  await page.keyboard.type("X");
  await expect.poll(() => highlighted(page)).toMatch(/^s[ilver Xlak]+e$/);
  expect((await shown(page))[1]!.replace("X", "")).toBe(`${SECOND} Before.`);
  await expect(highlight(page)).toHaveCount(0);
  expect((await shown(page))[1]!.replace("X", "")).toBe(`${SECOND} Before.`);

  // The highlight came and went in between, and neither is a step to undo.
  await page.keyboard.press("Control+z");
  expect(await shown(page)).toEqual([FIRST, `${SECOND} Before.`]);
  await page.keyboard.press("Control+z");
  await reads(page, bookId, harbour, [FIRST, SECOND]);
});

test("a quote across bold and italic text, and across paragraphs", async ({ page }) => {
  const { bookId, harbour } = await commentedScene(
    page,
    ["fell on the silver lake that", "anyone moved.\n\nMoonlight fell"],
    [FIRST, "Moonlight fell **on the** silver *lake* that night."],
  );
  await quote(page, "Note 0").click();
  await expect.poll(() => highlighted(page)).toBe("fell |on the| silver |lake| that");
  await expect(editor(page).locator("strong")).toHaveText("on the");
  await expect(editor(page).locator("em")).toHaveText("lake");
  await editor(page).locator("strong").click();
  await page.keyboard.press("Home");
  await page.keyboard.type("Then ");
  await page.keyboard.press("End");
  await page.keyboard.type(" Typed.");
  expect(await shown(page)).toEqual([FIRST, `Then ${SECOND} Typed.`]);
  await expect(highlight(page)).toHaveCount(0);
  await reads(page, bookId, harbour, [FIRST, `Then ${SECOND} Typed.`]);
  await expect(editor(page).locator("strong")).toHaveText("on the");
  await expect(editor(page).locator("em")).toHaveText("lake");

  // "Then" stands in the second quote now: the highlight is of the passage as it is.
  await returnChrome(page);
  await quote(page, "Note 1").click();
  await expect.poll(() => highlighted(page)).toBe("anyone moved.|Then Moonlight fell");
});

test("another scene opened while a quote is highlighted has no highlight, and both draw what is typed", async ({
  page,
}) => {
  const { bookId, harbour, cliff } = await commentedScene(page, ["Moonlight fell"]);
  await quote(page, "Note 0").click();
  await expect.poll(() => highlighted(page)).toBe("Moonlight fell");
  await openChapter(page, "Cliff");
  await expect(editor(page)).toContainText(CLIFF);
  await expect(highlight(page)).toHaveCount(0);
  await caretAtEndOf(page, 0);
  await page.keyboard.type(" Typed.");
  // Past the moment the highlight would have ended.
  await page.waitForTimeout(2000);
  await page.keyboard.type(" More.");
  await reads(page, bookId, cliff, [`${CLIFF} Typed. More.`]);

  await returnChrome(page);
  await openChapter(page, "Harbour");
  await expect(editor(page)).toContainText("harbour bell");
  await caretAtEndOf(page, 1);
  await page.keyboard.type(" Back.");
  await reads(page, bookId, harbour, [FIRST, `${SECOND} Back.`]);
});

for (const reducedMotion of ["no-preference", "reduce"] as const) {
  test(`the highlight is seen, and leaves nothing (motion: ${reducedMotion})`, async ({ page }) => {
    await page.emulateMedia({ reducedMotion });
    await commentedScene(page, ["silver lake"]);
    await quote(page, "Note 0").click();
    await expect(highlight(page)).toHaveCSS("background-color", "rgb(9, 146, 104)");
    await expect(highlight(page)).toHaveCount(0);
    expect(await shown(page)).toEqual([FIRST, SECOND]);
  });
}

test("a second quote takes the highlight, for as long as the first had it", async ({ page }) => {
  const { bookId, harbour } = await commentedScene(page, ["rang twice", "silver lake"]);
  await quote(page, "Note 0").click();
  await expect.poll(() => highlighted(page)).toBe("rang twice");
  await page.waitForTimeout(1200);
  await quote(page, "Note 1").click();
  await expect.poll(() => highlighted(page)).toBe("silver lake");
  // The first one's two seconds are over; this one's are not.
  await page.waitForTimeout(1200);
  expect(await highlighted(page)).toBe("silver lake");
  await expect(highlight(page)).toHaveCount(0, { timeout: 2000 });
  // Highlighting wrote nothing.
  await reads(page, bookId, harbour, [FIRST, SECOND]);
  await expect(page.locator(".editor-footer")).toContainText("Saved");
});

test("Find's marks stay while a quote over them is highlighted, and after", async ({ page }) => {
  await commentedScene(page, ["the silver lake"]);
  await page.keyboard.press("Control+f");
  await page.locator("#find-query").fill("silver");
  const hit = page.locator("#editor-main .pm-search-hit");
  await expect(hit).toHaveText(["silver"]);
  await quote(page, "Note 0").click();
  await expect.poll(() => highlighted(page)).toBe("the |silver| lake");
  await expect(hit).toHaveText(["silver"]);
  await expect(highlight(page)).toHaveCount(0);
  await expect(hit).toHaveText(["silver"]);
});

test("a comment opened from the readers' page opens its scene at the quote", async ({ page }) => {
  // Long enough that the quote is far below the fold.
  const filler = Array.from({ length: 40 }, (_, i) => `Paragraph ${i}. The tide went out over the shingle.`);
  const { bookId } = await commentedScene(page, ["silver lake"], [FIRST, ...filler, SECOND, ...filler]);
  await openChapter(page, "Cliff");
  await expect(editor(page)).toContainText(CLIFF);
  await page.goto(`/project/${bookId}`);
  await openBetaReadersPane(page);
  await page.locator(".feedback-quote", { hasText: "silver lake" }).first().click();

  await expect.poll(() => highlighted(page)).toBe("silver lake");
  await expect(highlight(page)).toBeInViewport();
  // About a third of the way down the scene's column, and only that column moved.
  const place = await page.evaluate(() => {
    const mark = document.querySelector("#editor-main .feedback-highlight")!;
    const column = mark.closest(".editor-scroll")!;
    const box = column.getBoundingClientRect();
    let moved = 0;
    for (let el = column.parentElement; el; el = el.parentElement) moved += el.scrollTop + el.scrollLeft;
    return { at: (mark.getBoundingClientRect().top - box.top) / box.height, moved };
  });
  expect(place.at).toBeGreaterThan(0.2);
  expect(place.at).toBeLessThan(0.45);
  expect(place.moved).toBe(0);
  await expect(highlight(page)).toHaveCount(0);
});
