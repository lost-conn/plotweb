import { test, expect, Page } from "@playwright/test";
import { createBook, createNote, importChapters, openChapter, registerNewUser, returnChrome } from "./helpers";
import { onePane } from "./panes-helpers";

/**
 * The experimental two-column editor (Settings → This device): off, a scene is the one
 * scrolling column it always was; on, a pane wide enough shows two columns as tall as the
 * pane and turns them, and the caret, the keys and Find work across both.
 */

const KEY = "editor/v1/columns";
const WIDE = { width: 1440, height: 900 };

const surface = "#editor-main [data-pm-editor]";
const pager = (page: Page) => page.locator(".columns-pager span");

type Caret = { column: number; x: number; top: number; bottom: number; seen: boolean };

/** Where the caret is drawn: its column on the screen, its place in that column, and
 * whether it is in sight. */
async function caret(page: Page): Promise<Caret> {
  return page.evaluate(async () => {
    // As painted: a caret that moved is scrolled to within the frame.
    for (let i = 0; i < 2; i++) await new Promise((r) => requestAnimationFrame(r));
    const view = document.querySelector("#editor-main")!.getBoundingClientRect();
    const r = document.querySelector("#editor-main [data-pm-caret]")!.getBoundingClientRect();
    const half = view.width / 2;
    const column = Math.floor((r.left - view.left) / half);
    return {
      column,
      x: r.left - view.left - column * half,
      top: r.top - view.top,
      bottom: r.bottom - view.top,
      seen: r.left >= view.left && r.right <= view.right + 1 && r.top >= view.top - 1 && r.bottom <= view.bottom + 1,
    };
  });
}

/** The paragraphs ("No. 7 …") whose first words are in sight, by column. */
async function inSight(page: Page): Promise<number[][]> {
  return page.evaluate((sel) => {
    const view = document.querySelector("#editor-main")!.getBoundingClientRect();
    const out: number[][] = [[], []];
    for (const p of document.querySelectorAll(`${sel} p`)) {
      const m = /^No\. (\d+)/.exec(p.textContent ?? "");
      const r = p.getClientRects()[0];
      if (!m || !r || r.left < view.left || r.right > view.right || r.top > view.bottom) continue;
      out[r.left < view.left + view.width / 2 ? 0 : 1].push(Number(m[1]));
    }
    return out;
  }, surface);
}

/** The middle of the words `text`, on the screen. */
async function wordsAt(page: Page, text: string): Promise<{ x: number; y: number; left: number; right: number }> {
  return page.evaluate(
    ([sel, text]) => {
      const walker = document.createTreeWalker(document.querySelector(sel)!, NodeFilter.SHOW_TEXT);
      for (let n = walker.nextNode(); n; n = walker.nextNode()) {
        const at = (n.textContent ?? "").indexOf(text);
        if (at < 0) continue;
        const range = document.createRange();
        range.setStart(n, at);
        range.setEnd(n, at + text.length);
        const r = range.getClientRects()[0];
        return { x: (r.left + r.right) / 2, y: (r.top + r.bottom) / 2, left: r.left, right: r.right };
      }
      throw new Error(`not in the scene: ${text}`);
    },
    [surface, text],
  );
}

const lorem = "The tide went out and the road came up white behind it, mile after mile of it, and nobody walked there. ";
const paragraphs = Array.from({ length: 40 }, (_, i) => `No. ${i + 1} opens here. ${lorem.repeat(3).trim()}`);

/** The scene open takes typing: until its text is attached the editor is read-only. */
async function opened(page: Page) {
  await expect(page.locator("#editor-main [data-pm-editor]")).toBeVisible();
  await expect(page.locator("#editor-main [data-pm-readonly]")).toHaveCount(0, { timeout: 15_000 });
}

async function scene(page: Page, columns: boolean, texts = paragraphs) {
  await page.setViewportSize(WIDE);
  if (columns) await page.addInitScript(([k]) => localStorage.setItem(k, "1"), [KEY]);
  await registerNewUser(page);
  const bookId = await createBook(page, "Two Columns");
  const ids = await importChapters(page, bookId, [
    { title: "One", paragraphs: texts },
    { title: "Two", paragraphs: ["Another scene, a short one."] },
  ]);
  await openChapter(page, "One");
  await expect(page.locator(surface)).toContainText(texts[0].slice(0, 12));
  await opened(page);
  return { bookId, id: ids[0] };
}

test("the switch is off, says it is experimental, and changes nothing until it is on", async ({ page }) => {
  await scene(page, false);
  await expect(page.locator(".editor-scroll")).not.toHaveAttribute("data-columns");
  await expect(page.locator(".columns-pager")).toHaveCount(0);
  const before = await page.locator("#editor-main").boundingBox();
  expect(before!.height).toBeGreaterThan(3000);

  await page.goto("/settings");
  const toggle = page.locator("#this-device .rinch-switch", { hasText: "Two columns in the editor (experimental)" });
  await expect(toggle.locator("input")).not.toBeChecked();
  await toggle.click();
  expect(await page.evaluate((k) => localStorage.getItem(k), KEY)).toBe("1");
  await page.goBack();
  await openChapter(page, "One");
  await expect(page.locator(".editor-scroll")).toHaveAttribute("data-columns");
  await expect(pager(page)).toHaveText(/^1–2 \/ \d+$/);
});

test("a click, the arrows, Home and End work across the two columns", async ({ page }) => {
  await scene(page, true);
  await expect(pager(page)).toHaveText(/^1–2 \/ \d+$/);
  const [left, right] = await inSight(page);
  expect(left[0]).toBe(1);
  expect(right[0]).toBe(left[left.length - 1] + 1);

  // A click in the right column puts the caret there, and typing goes in at it.
  const at = await wordsAt(page, `No. ${right[1]} opens`);
  await page.mouse.click(at.right, at.y);
  await expect.poll(async () => (await caret(page)).column).toBe(1);
  await page.keyboard.type("X");
  await expect(page.locator(surface)).toContainText(`No. ${right[1]} opensX here.`);
  await page.keyboard.press("Backspace");

  // Down from the first line, line by line: down the left column, then the right, each
  // press one line on, and over to the next spread.
  const first = await wordsAt(page, "No. 1 opens");
  await page.mouse.click(first.x, first.y);
  await expect.poll(async () => (await caret(page)).column).toBe(0);
  const start = await caret(page);
  let was = start;
  let turns = 0;
  for (let i = 0; i < 90 && turns < 2; i++) {
    await page.keyboard.press("ArrowDown");
    const now = await caret(page);
    expect(now.seen, `press ${i}: ${JSON.stringify(now)}`).toBe(true);
    if (now.column !== was.column) {
      turns += 1;
      expect(now.column).toBe(turns % 2);
      expect(was.bottom).toBeGreaterThan(600 - 60);
      expect(now.top).toBeLessThan(80);
    } else {
      expect(now.top - was.top, `press ${i}`).toBeGreaterThan(20);
      expect(now.top - was.top, `press ${i}`).toBeLessThan(45);
    }
    was = now;
  }
  expect(turns).toBe(2);
  await expect(pager(page)).toHaveText(/^3–4 \/ \d+$/);
  // And one line up is the foot of the right-hand column of the spread before.
  await page.keyboard.press("ArrowUp");
  await expect(pager(page)).toHaveText(/^1–2 \/ \d+$/);
  const foot = await caret(page);
  expect([foot.column, foot.seen, foot.top > 500]).toEqual([1, true, true]);

  // End and Home on a column's last line stay on it.
  await page.keyboard.press("End");
  const end = await caret(page);
  expect([end.column, Math.abs(end.top - foot.top) < 3, end.x > foot.x + 40]).toEqual([1, true, true]);
  await page.keyboard.press("Home");
  const home = await caret(page);
  expect([home.column, Math.abs(home.top - foot.top) < 3, home.x < 60]).toEqual([1, true, true]);

  // Also on a line that wraps into the next column.
  const view = (await page.locator("#editor-main").boundingBox())!;
  await page.mouse.click(view.x + 60, view.y + foot.top + 10);
  await expect.poll(async () => (await caret(page)).column).toBe(0);
  const wraps = await caret(page);
  await page.keyboard.press("End");
  const edge = await caret(page);
  expect([edge.column, Math.abs(edge.top - wraps.top) < 3, edge.x > 300]).toEqual([0, true, true]);
  await page.keyboard.press("ArrowDown");
  const over = await caret(page);
  expect([over.column, over.top < 80, over.x > 300]).toEqual([1, true, true]);
  await page.mouse.click(view.x + view.width / 2 + 60, view.y + foot.top + 10);
  await expect.poll(async () => (await caret(page)).column).toBe(1);

  // Page Down is a spread, at the same height.
  await page.keyboard.press("PageDown");
  await expect(pager(page)).toHaveText(/^3–4 \/ \d+$/);
  const down = await caret(page);
  expect([down.column, down.seen, Math.abs(down.top - foot.top) < 40]).toEqual([1, true, true]);
  await page.keyboard.press("Control+End");
  await expect(pager(page)).toHaveText(/^(\d+–)?(\d+) \/ \2$/);
  expect((await caret(page)).seen).toBe(true);
  await page.keyboard.press("Control+Home");
  await expect(pager(page)).toHaveText(/^1–2 \/ \d+$/);
});

test("a selection runs from one column into the next, by mouse and by keys", async ({ page }) => {
  await scene(page, true);
  const [left, right] = await inSight(page);
  const from = await wordsAt(page, `No. ${left[left.length - 1]} opens`);
  const to = await wordsAt(page, `No. ${right[0]} opens`);
  await page.mouse.move(from.left + 1, from.y);
  await page.mouse.down();
  await page.mouse.move(from.x, from.y + 5, { steps: 3 });
  await page.mouse.move(to.right, to.y, { steps: 6 });
  await page.mouse.up();
  await page.keyboard.type("Q");
  // The paragraph at the foot of the left column went, and the right one's first words.
  await expect(page.locator(surface)).not.toContainText(`No. ${left[left.length - 1]} opens`);
  await expect(page.locator(surface)).toContainText("Q here. The tide");
  await page.keyboard.press("Control+z");
  await expect(page.locator(surface)).toContainText(`No. ${left[left.length - 1]} opens`);

  // Shift and Down, over the foot of the right-hand column: what is selected to is shown.
  const near = await wordsAt(page, `No. ${right[right.length - 1]} opens`);
  await page.mouse.click(near.left + 1, near.y);
  for (let i = 0; i < 12; i++) await page.keyboard.press("Shift+ArrowDown");
  await expect(pager(page)).toHaveText(/^3–4 \/ \d+$/);
  await page.keyboard.press("Delete");
  await expect(page.locator(surface)).not.toContainText(`No. ${right[right.length - 1]} opens`);
});

test("typing off the end of a column goes on in the next, in sight, and is saved", async ({ page }) => {
  const { bookId, id } = await scene(page, true, ["No. 1 opens here."]);
  await expect(pager(page)).toHaveText("1 / 1");
  await page.locator(surface).click({ position: { x: 60, y: 12 } });
  await page.keyboard.press("Control+End");
  const box = await page.locator("#editor-main").boundingBox();
  const seen = new Set<string>();
  for (let i = 0; i < 60; i++) {
    await page.keyboard.press("Enter");
    await page.keyboard.type(`Line ${i}`);
    const now = await caret(page);
    expect(now.seen, `line ${i}: ${JSON.stringify(now)}`).toBe(true);
    seen.add(`${now.column}`);
  }
  expect([...seen].sort()).toEqual(["0", "1"]);
  await expect(pager(page)).toHaveText(/^3(–4)? \/ [34]$/);
  // The chrome faded and nothing moved.
  await expect(page.locator(".book-workspace")).toHaveClass(/is-writing/);
  await expect(page.locator(".editor-topbar")).toHaveCSS("opacity", "0");
  expect(await page.locator("#editor-main").boundingBox()).toEqual(box);
  await returnChrome(page);
  await expect
    .poll(async () => (await (await page.request.get(`/api/books/${bookId}/chapters/${id}`)).json()).content, { timeout: 20_000 })
    .toContain("Line 59");
});

test("Find, the wheel and the arrows turn whole spreads", async ({ page }) => {
  const texts = [...paragraphs];
  texts[33] = texts[33].replace("nobody walked", "a wyvern walked");
  await scene(page, true, texts);
  await expect(pager(page)).toHaveText(/^1–2 \/ \d+$/);
  const [, right] = await inSight(page);
  await page.mouse.move(700, 500);
  await page.mouse.wheel(0, 120);
  await expect(pager(page)).toHaveText(/^3–4 \/ \d+$/);
  expect((await inSight(page))[0][0]).toBe(right[right.length - 1] + 1);
  await page.waitForTimeout(400);
  await page.mouse.wheel(0, -120);
  await expect(pager(page)).toHaveText(/^1–2 \/ \d+$/);
  await page.getByRole("button", { name: "Later columns" }).click();
  await expect(pager(page)).toHaveText(/^3–4 \/ \d+$/);

  await page.keyboard.press("Control+f");
  await page.locator("#find-query").fill("wyvern");
  await page.locator(".find-panel .find-hit").first().click();
  await expect
    .poll(async () => {
      const view = (await page.locator("#editor-main").boundingBox())!;
      const hit = await page.locator("#editor-main .pm-search-hit-current").boundingBox();
      return !!hit && hit.x >= view.x && hit.x + hit.width <= view.x + view.width;
    })
    .toBe(true);
  // On a spread, not between two.
  const off = await page.locator("#editor-main").evaluate((el) => el.scrollLeft % el.clientWidth);
  expect(off).toBe(0);
});

test("a narrower window goes back to one column and keeps the place", async ({ page }) => {
  await scene(page, true);
  await expect(pager(page)).toHaveText(/^1–2 \/ \d+$/);
  await page.getByRole("button", { name: "Later columns" }).click();
  await page.getByRole("button", { name: "Later columns" }).click();
  await expect(pager(page)).toHaveText(/^5–6 \/ \d+$/);
  const top = (await inSight(page))[0][0];

  await page.setViewportSize({ width: 1000, height: 900 });
  await expect(page.locator(".editor-scroll")).not.toHaveAttribute("data-columns");
  await expect(page.locator(".columns-pager")).toHaveCount(0);
  await expect(page.getByText(`No. ${top} opens`)).toBeInViewport();
  expect(await page.locator(".editor-scroll").evaluate((el) => el.scrollTop)).toBeGreaterThan(500);

  await page.setViewportSize(WIDE);
  await expect(page.locator(".editor-scroll")).toHaveAttribute("data-columns");
  await expect.poll(async () => (await inSight(page)).flat()).toContain(top);

  // The caret, where there is one in sight, is what is kept.
  const at = await wordsAt(page, `No. ${top} opens`);
  await page.mouse.click(at.x, at.y);
  await page.setViewportSize({ width: 1000, height: 900 });
  await expect(page.locator(".editor-scroll")).not.toHaveAttribute("data-columns");
  await expect(page.getByText(`No. ${top} opens`)).toBeInViewport();
});

test("a chip's note and back again is the same spread; another scene is read from its start", async ({ page }) => {
  await onePane(page);
  const { bookId } = await scene(page, true);
  await createNote(page, "Ines Varga");
  await page.goto(`/project/${bookId}`);
  await openChapter(page, "One");
  await expect(pager(page)).toHaveText(/^1–2 \/ \d+$/);
  const pov = page.locator(".scene-card .sc-full .sc-chip[data-field=pov]");
  await pov.locator(".sc-add").click();
  await page.locator(".sc-picker .sc-opt", { hasText: "Ines Varga" }).first().click();
  await page.getByRole("button", { name: "Later columns" }).click();
  await expect(pager(page)).toHaveText(/^3–4 \/ \d+$/);
  const before = await inSight(page);

  await pov.locator(".sc-val").click();
  await expect(page.locator("#note-editor-main [data-pm-editor]")).toBeVisible();
  // The note is one column, and its keys are its own.
  await page.locator("#note-editor-main [data-pm-editor]").click();
  await page.keyboard.type("one");
  await page.keyboard.press("Enter");
  await page.keyboard.type("two");
  await page.keyboard.press("ArrowUp");
  await page.keyboard.press("End");
  await page.keyboard.type("!");
  await expect(page.locator("#note-editor-main [data-pm-editor]")).toContainText("one!");
  await returnChrome(page);
  await page.locator(".note-editor-topbar-left .rinch-action-icon").first().click();
  await expect(page.locator(surface)).toContainText("No. 1 opens");
  await expect(pager(page)).toHaveText(/^3–4 \/ \d+$/);
  await expect.poll(() => inSight(page)).toEqual(before);

  await openChapter(page, "Two");
  await expect(page.locator(surface)).toContainText("Another scene");
  await expect(pager(page)).toHaveText("1 / 1");
  await openChapter(page, "One");
  await expect(page.locator(surface)).toContainText("No. 1 opens");
  await expect(pager(page)).toHaveText(/^1–2 \/ \d+$/);
});

for (const [value, opacity] of [["1", "0"], ["sidebar", "1"]] as const) {
  test(`writing in columns, "While writing, hide" ${value}: the bars' opacity is ${opacity}, no word moves`, async ({ page }) => {
    await onePane(page);
    await scene(page, true);
    await page.locator('.ws-tools .tool[data-tip="Typography"]').click();
    await page.locator("#pw-chrome-fade").selectOption(value);
    await openChapter(page, "One");
    await opened(page);
    await expect(pager(page)).toHaveText(/^1–2 \/ \d+$/);
    const words = await wordsAt(page, "No. 1 opens");
    await page.mouse.click(words.right, words.y);
    const before = [await wordsAt(page, "No. 1 opens"), await wordsAt(page, "No. 2 opens")];
    await page.keyboard.type("x");
    await expect(page.locator(".book-workspace")).toHaveClass(/is-writing/);
    // The sidebar fades where it stands, whatever the choice; the bars only by default.
    await expect(page.locator(".book-sidebar")).toHaveCSS("opacity", "0");
    for (const bar of [".editor-topbar", ".toolbar", ".scene-card"]) {
      await expect(page.locator(bar).first()).toHaveCSS("opacity", opacity);
    }
    const after = [await wordsAt(page, "No. 1 opens"), await wordsAt(page, "No. 2 opens")];
    after.forEach((at, i) => {
      expect(Math.abs(at.left - before[i].left)).toBeLessThan(1);
      expect(Math.abs(at.y - before[i].y)).toBeLessThan(1);
    });
  });
}
