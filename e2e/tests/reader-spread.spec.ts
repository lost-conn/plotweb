import { test, expect, Page } from "@playwright/test";
import { createBetaLink, createBook, importChapters, registerNewUser } from "./helpers";
import { asReader, comment, openPage, passage, select } from "./reader-helpers";

/**
 * The reader's two-column spread: where the window has room for two whole pages of text the
 * reader shows two at once and turns by two; anywhere narrower it is the single column it
 * always was. A screen is one column of the same text either way, so a stored place, a
 * bookmark and the page counter mean the same in both.
 */

const WIDE = { width: 1440, height: 900 };
const NARROW = { width: 1200, height: 900 };

const folio = (p: Page) => p.locator(".reader-folio-row > span").nth(1);

/** `[first, last, of]` from "3 / 9" or "3–4 / 9". */
async function shown(p: Page): Promise<[number, number, number]> {
  const text = (await folio(p).textContent()) ?? "";
  const m = /^(\d+)(?:–(\d+))? \/ (\d+)$/.exec(text.trim());
  if (!m) throw new Error(`unreadable page counter: ${text}`);
  return [Number(m[1]), Number(m[2] ?? m[1]), Number(m[3])];
}

/** Turn once and wait for the slide to end. */
async function turned(p: Page, how: () => Promise<void>, to: string | RegExp) {
  await how();
  await expect(folio(p)).toHaveText(to);
  await p.locator("#reader-content").evaluate((el) => Promise.all(el.getAnimations().map((a) => a.finished)));
}

/** The numbered sentences in sight, by the column they stand in (0, 1), in reading order. */
async function inSight(p: Page): Promise<number[][]> {
  return p.locator("#reader-content").evaluate(async (root) => {
    await Promise.all(root.getAnimations().map((a) => a.finished));
    const frame = root.parentElement!.getBoundingClientRect();
    const columns: number[][] = [];
    const lefts: number[] = [];
    const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
    for (let n = walker.nextNode(); n; n = walker.nextNode()) {
      for (const m of (n.textContent ?? "").matchAll(/No\. (\d+)/g)) {
        const range = document.createRange();
        range.setStart(n, m.index!);
        range.setEnd(n, m.index! + m[0].length);
        const r = range.getClientRects()[0];
        if (r.left < frame.left - 1 || r.right > frame.right + 1) continue;
        const column = r.left < (frame.left + frame.right) / 2 ? 0 : 1;
        lefts.push(r.left);
        (columns[column] ??= []).push(Number(m[1]));
      }
    }
    return columns;
  });
}

const numbered = (from: number, to: number) =>
  Array.from({ length: to - from + 1 }, (_, i) => passage(`No. ${from + i} is said here.`, 2));

/** One long chapter and one of a few lines, read through a beta link. */
async function book(page: Page): Promise<string> {
  await registerNewUser(page);
  const bookId = await createBook(page, "An Open Book");
  await importChapters(page, bookId, [
    { title: "Long", paragraphs: numbered(1, 60) },
    { title: "Short", paragraphs: ["Only a few words stand here."] },
  ]);
  return createBetaLink(page, bookId, "Wide Reader");
}

test("a wide window shows two columns and turns by two; a narrow one is as it was", async ({ page, browser }) => {
  const token = await book(page);
  const { context, reader } = await asReader(browser, token, WIDE);
  try {
    await openPage(reader, "Long");
    await expect(folio(reader)).toHaveText(/^1–2 \/ \d+$/);
    const [, , of] = await shown(reader);
    expect(of).toBeGreaterThan(5);
    const [left, right] = await inSight(reader);
    expect(left[0]).toBe(1);
    // The right column goes on where the left one ends.
    expect(right[0]).toBe(left[left.length - 1] + 1);

    // The keys and the margins turn both.
    await turned(reader, () => reader.keyboard.press("ArrowRight"), `3–4 / ${of}`);
    expect((await inSight(reader))[0][0]).toBe(right[right.length - 1] + 1);
    await turned(reader, () => reader.locator(".reader-turn.r").click(), `5–6 / ${of}`);
    await turned(reader, () => reader.keyboard.press("ArrowLeft"), `3–4 / ${of}`);
    await turned(reader, () => reader.locator(".reader-turn.l").click(), `1–2 / ${of}`);

    // To the end, and over to the next chapter: less than a column of text there.
    for (let first = 3; first <= of; first += 2) {
      await turned(reader, () => reader.keyboard.press("ArrowRight"), first < of ? `${first}–${first + 1} / ${of}` : `${of} / ${of}`);
    }
    expect((await inSight(reader)).flat().pop()).toBe(60);
    await turned(reader, () => reader.keyboard.press("ArrowRight"), "1 / 1");
    await expect(reader.locator("#reader-content")).toContainText("Only a few words");
    await expect(reader.locator(".reader-turn.r")).toHaveClass(/disabled/);
    // Back onto the last spread, not into the middle of one.
    const last = of % 2 === 0 ? `${of - 1}–${of} / ${of}` : `${of} / ${of}`;
    await turned(reader, () => reader.keyboard.press("ArrowLeft"), last);
  } finally {
    await context.close();
  }

  const narrow = await asReader(browser, token, NARROW);
  try {
    await openPage(narrow.reader, "Long");
    await expect(folio(narrow.reader)).toHaveText(/^1 \/ \d\d+$|^1 \/ [2-9]$/);
    await expect(narrow.reader.locator(".reader-page-frame")).not.toHaveAttribute("data-page");
    const [, , of] = await shown(narrow.reader);
    await turned(narrow.reader, () => narrow.reader.keyboard.press("ArrowRight"), `2 / ${of}`);
    expect(await inSight(narrow.reader)).toHaveLength(1);
  } finally {
    await narrow.context.close();
  }
});

test("crossing the width keeps the place, and a bookmark is the same place in both", async ({ page, browser }) => {
  const token = await book(page);
  const { context, reader } = await asReader(browser, token, WIDE);
  try {
    await openPage(reader, "Long");
    await expect(folio(reader)).toHaveText(/^1–2 \/ \d+$/);
    const [, , of] = await shown(reader);
    await turned(reader, () => reader.keyboard.press("ArrowRight"), `3–4 / ${of}`);
    const spread = await inSight(reader);

    // Narrower: the left column alone, the same text on the same page of as many.
    await reader.setViewportSize(NARROW);
    await expect(folio(reader)).toHaveText(`3 / ${of}`);
    await expect.poll(() => inSight(reader)).toEqual([spread[0]]);
    await turned(reader, () => reader.keyboard.press("ArrowRight"), `4 / ${of}`);
    expect((await inSight(reader)).flat()).toEqual(spread[1]);

    // Bookmarked on the right-hand page, one column.
    await reader.locator(".reader-topbar .rinch-action-icon").last().click();
    const mark = reader.locator(".reader-bookmark-label");

    // Wider again: the spread that page is in.
    await reader.setViewportSize(WIDE);
    await expect(folio(reader)).toHaveText(`3–4 / ${of}`);
    await expect.poll(() => inSight(reader)).toEqual(spread);

    await turned(reader, () => reader.keyboard.press("ArrowRight"), `5–6 / ${of}`);
    await reader.locator(".reader-topbar .rinch-action-icon").first().click();
    await mark.first().click();
    await expect(folio(reader)).toHaveText(`3–4 / ${of}`);

    // And opened again, at the place it was left.
    await reader.reload();
    await expect(folio(reader)).toHaveText(`3–4 / ${of}`);
  } finally {
    await context.close();
  }
});

test("a comment is made and read in the right-hand column", async ({ page, browser }) => {
  const token = await book(page);
  const { context, reader } = await asReader(browser, token, WIDE);
  try {
    await openPage(reader, "Long");
    await expect(folio(reader)).toHaveText(/^1–2 \/ \d+$/);
    const [, right] = await inSight(reader);
    const words = `No. ${right[1]} is said here`;
    await select(reader, words);
    await comment(reader, "Said on the right.");
    const mark = reader.locator("mark.rd-mark", { hasText: words });
    await expect(mark).toBeVisible();
    await mark.click();
    // The sidebar leaves room for one column: the one the words are in.
    await expect(reader.locator(".reader-fb-card")).toContainText("Said on the right.");
    await expect(folio(reader)).toHaveText(/^2 \/ \d+$/);
    expect((await inSight(reader)).flat()).toEqual(right);
    // Closed again: the spread that column is in.
    await reader.locator(".reader-topbar .reader-fb-toggle").click();
    await expect(folio(reader)).toHaveText(/^1–2 \/ \d+$/);
    expect((await inSight(reader))[1]).toEqual(right);
  } finally {
    await context.close();
  }
});
