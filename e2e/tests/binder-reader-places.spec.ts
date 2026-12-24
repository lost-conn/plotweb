import { test, expect, Page } from "@playwright/test";
import { createBetaLink } from "./helpers";
import { chrome, menu, moveTo, row, typeTitle } from "./binder-helpers";
import { BOOK, asReader, comment, contents, novel, openContents, openPage, passage, select } from "./reader-helpers";

/**
 * Where a reader is in a chapter with scenes (`docs/phase-p7-binder.md` §10.5): the place
 * holds when the page is laid out differently, every screen can be reached whatever was
 * left on the page, and nothing of a closed reader answers for the next.
 */

// How many screens a chapter takes depends on the font, so Google's are left out: whether
// they arrive in time is not what is tested (a late one is played below).
test.use({
  launchOptions: {
    args: ["--host-resolver-rules=MAP *.googleapis.com ~NOTFOUND, MAP *.gstatic.com ~NOTFOUND"],
  },
});

const PHONE = { width: 390, height: 780 };
const DESKTOP = { width: 1280, height: 800 };

/** The folio's "3 / 14". */
async function screen(page: Page): Promise<[number, number]> {
  const [at, total] = (await page.locator(".reader-folio-row span").nth(1).innerText()).split("/").map(Number);
  return [at, total];
}

/** Turn to the last screen, each turn showing the next. */
async function toTheEnd(page: Page): Promise<number> {
  const [, total] = await screen(page);
  for (let i = (await screen(page))[0]; i < total; i++) {
    await page.keyboard.press("ArrowRight");
    expect(await screen(page)).toEqual([i + 1, total]);
  }
  return total;
}

/** Whether any of `words` is on the open screen. */
async function onScreen(page: Page, words: string): Promise<boolean> {
  return page.evaluate(async (words) => {
    const root = document.querySelector("#reader-content")!;
    await Promise.all(root.getAnimations().map((a) => a.finished));
    const frame = document.querySelector("#reader-viewport")!.getBoundingClientRect();
    const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
    for (let n = walker.nextNode(); n; n = walker.nextNode()) {
      const at = (n.textContent ?? "").indexOf(words);
      if (at < 0) continue;
      const range = document.createRange();
      range.setStart(n, at);
      range.setEnd(n, at + words.length);
      return Array.from(range.getClientRects()).some((r) => r.left >= frame.left - 1 && r.right <= frame.right + 1);
    }
    throw new Error(`not in the page: ${words}`);
  }, words);
}

/** Everything that went wrong in the page: a wasm panic is an uncaught error and a log line. */
function problems(page: Page): string[] {
  const seen: string[] = [];
  page.on("pageerror", (e) => seen.push(String(e)));
  page.on("console", (m) => {
    if (/panicked|freed signal/.test(m.text())) seen.push(m.text());
  });
  return seen;
}

test("a comment on a line of dialogue leaves the whole chapter readable", async ({ page, browser }) => {
  test.setTimeout(180_000);
  const { bookId, ids } = await novel(page, true, {
    Dawn: "“Yes,” she said. “No,” said Ann — “never.” “Yes,” he said, “but quietly…”",
    Dusk: "The dusk boat never came.",
  });
  const token = await createBetaLink(page, bookId, "Alice");
  for (const [selected_text, context_block] of [
    ["“Yes,”", "— “never.” “Yes,” he said"],
    ["— “never.”", ""],
  ]) {
    const left = await page.request.post(`/api/beta/${token}/feedback`, {
      data: { chapter_id: ids.Dawn, selected_text, context_block, comment: "Who speaks?" },
    });
    expect(left.ok()).toBe(true);
  }
  const { context, reader } = await asReader(browser, token, PHONE);
  try {
    const seen = problems(reader);
    await openPage(reader, "One");
    await expect.poll(async () => (await screen(reader))[1]).toBeGreaterThan(3);
    const total = await toTheEnd(reader);
    expect(await onScreen(reader, "never came")).toBe(true);
    // The second "Yes," is the one the comment was left on.
    await expect(reader.locator("mark.rd-mark")).toHaveText(["— “never.”", "“Yes,”"]);
    expect(await reader.locator("mark.rd-mark").last().evaluate((m) => m.nextSibling?.textContent)).toContain("he said");
    // The contents still work.
    await openPage(reader, "Two");
    await expect(reader.locator("#reader-content")).toContainText("The second chapter opens here.");
    await reader.keyboard.press("ArrowLeft");
    await expect.poll(() => screen(reader)).toEqual([total, total]);
    expect(seen).toEqual([]);

    // The author goes to it in the editor.
    const author = problems(page);
    await page.goto(`/project/${bookId}`);
    await page.locator("#binder .brow", { hasText: "Dawn" }).click({ timeout: 30_000 });
    await expect(page.locator(".editor-title-input input")).toHaveValue("Dawn");
    await page.locator(".editor-topbar .rinch-action-icon").last().click();
    const rail = page.locator(".editor-feedback-sidebar.visible");
    await rail.getByText("“Yes,”").first().click();
    await expect(page.locator("#editor-main .feedback-highlight")).toHaveText("“Yes,”");
    // The one the comment was left on, here too.
    const before = await page.locator("#editor-main .feedback-highlight").evaluate((words) => {
      const range = document.createRange();
      range.setStart(words.closest("p")!, 0);
      range.setEndBefore(words);
      return range.toString();
    });
    expect(before).toContain("never");
    expect(author).toEqual([]);
  } finally {
    await context.close();
  }
});

test("a place in a scene holds at another width, and laying the page out again never moves it", async ({ page, browser }) => {
  test.setTimeout(180_000);
  const { bookId, ids } = await novel(page, true, {
    Dawn: `${passage("The dawn boat landed early.", 90)} There the dawn ends.`,
    Dusk: passage("The dusk boat never came.", 12),
  });
  const token = await createBetaLink(page, bookId, "Alice");
  const place = async () => {
    const view = await (await page.request.get(`/api/beta/${token}`)).json();
    return [view.last_chapter_id, view.last_page] as [string, number];
  };
  const { context, reader: phone } = await asReader(browser, token, PHONE);
  try {
    await openPage(phone, "One");
    await expect.poll(async () => (await screen(phone))[1]).toBeGreaterThan(5);
    while (!(await onScreen(phone, "There the dawn ends."))) await phone.keyboard.press("ArrowRight");
    const there = await screen(phone);
    await expect.poll(async () => (await place())[0]).toBe(ids.Dawn);
    await expect.poll(async () => (await place())[1]).toBeGreaterThan(2);
    const saved = await place();

    // A wider screen: the end of the same scene, not its start, and nothing saved for it.
    const desktop = await asReader(browser, token, DESKTOP);
    try {
      await expect(desktop.reader.locator("#reader-content")).toContainText("The dusk boat", { timeout: 15_000 });
      await expect.poll(async () => (await screen(desktop.reader))[1]).toBeGreaterThan(3);
      expect((await screen(desktop.reader))[1]).toBeLessThan(there[1]);
      await expect.poll(() => onScreen(desktop.reader, "There the dawn ends.")).toBe(true);
      await desktop.reader.waitForTimeout(1_500); // past the second layout and the debounce
      expect(await onScreen(desktop.reader, "There the dawn ends.")).toBe(true);
      expect(await place()).toEqual(saved);
    } finally {
      await desktop.context.close();
    }
    await phone.reload();
    await expect.poll(() => screen(phone), { timeout: 15_000 }).toEqual(there);

    // The same in one tab.
    await phone.setViewportSize(DESKTOP);
    await expect.poll(async () => (await screen(phone))[1]).toBeLessThan(there[1]);
    expect(await onScreen(phone, "There the dawn ends.")).toBe(true);
    await phone.waitForTimeout(1_000);
    expect(await place()).toEqual(saved);
    await phone.setViewportSize(PHONE);
    await expect.poll(() => screen(phone)).toEqual(there);

    // A web font that arrives late: more screens, all of them there, and the place kept.
    await phone.evaluate(async () => {
      const style = document.createElement("style");
      style.textContent = "#reader-content p { letter-spacing: 4px; }";
      document.head.append(style);
      document.fonts.dispatchEvent(new Event("loadingdone"));
    });
    await expect.poll(async () => (await screen(phone))[1]).toBeGreaterThan(there[1]);
    expect((await screen(phone))[0]).toBeGreaterThan(1);
    await phone.waitForTimeout(1_000);
    expect(await place()).toEqual(saved);
    // So does a picture.
    const [, before] = await screen(phone);
    await phone.evaluate(() => {
      const img = document.createElement("img");
      img.src = `data:image/svg+xml,${encodeURIComponent(
        '<svg xmlns="http://www.w3.org/2000/svg" width="200" height="600"><rect width="200" height="600"/></svg>',
      )}`;
      document.querySelector("#reader-content .rd-section:last-child")!.append(img);
    });
    await expect.poll(async () => (await screen(phone))[1]).toBeGreaterThan(before);
    await toTheEnd(phone);
  } finally {
    await context.close();
  }
});

test("a part whose scenes stand in it opens on its title and counts as a chapter", async ({ page, browser }) => {
  test.setTimeout(180_000);
  const { bookId, ids } = await novel(page, false, {
    Dawn: "The dawn boat landed early.",
    Dusk: passage("The dusk boat never came.", 12),
  });
  const PART = "Part Two, in Which the Tide Goes Out Along the Salt Road and Is Not Seen to Return Before the Winter";
  await page.locator("#binder .badd").click();
  await typeTitle(page, PART);
  await moveTo(page, "Dusk", PART);
  const pages = async () =>
    (await (await page.request.get(`/api/books/${bookId}/reader`)).json()).pages as { id: string; sections: string[] }[];
  await expect.poll(async () => (await pages()).at(-1)!.sections.length, { timeout: 30_000 }).toBe(2);
  const part = (await pages()).at(-1)!.id;
  const token = await createBetaLink(page, bookId, "Alice");

  for (const size of [{ width: 740, height: 360 }, { width: 640, height: 300 }, PHONE]) {
    const { context, reader } = await asReader(browser, token, size);
    try {
      await openContents(reader);
      expect(await contents(reader)).toEqual(["Part One", "1. One", "2. Two", `3. ${PART}`]);
      await expect(reader.locator(".reader-contents-header").first()).toHaveText(/Contents\s*3/);
      await reader.locator(".reader-chapter-item", { hasText: PART }).click();
      await expect(reader.locator("#reader-content .rd-title-page")).toBeVisible();
      await expect.poll(async () => (await screen(reader))[1]).toBeGreaterThan(1);
      const title = () => onScreen(reader, "Part Two, in Which");
      await reader.waitForTimeout(1_000); // past the second layout and the debounce
      expect(await screen(reader), JSON.stringify(size)).toEqual([1, (await screen(reader))[1]]);
      expect(await title()).toBe(true);
      await expect(reader.locator(".reader-folio-row")).toContainText("CH 3 OF 3");
      // And again on coming back, and when the page is laid out again.
      await reader.reload();
      await expect(reader.locator("#reader-content .rd-title-page")).toBeVisible({ timeout: 15_000 });
      await expect.poll(async () => (await screen(reader))[1]).toBeGreaterThan(1);
      expect(await title()).toBe(true);
      await reader.keyboard.press("ArrowRight");
      expect((await screen(reader))[0]).toBe(2);
      await reader.keyboard.press("ArrowLeft");
      await reader.setViewportSize({ width: size.width + 40, height: size.height });
      await reader.waitForTimeout(500);
      expect((await screen(reader))[0]).toBe(1);
      expect(await title()).toBe(true);
      await toTheEnd(reader);
      const view = async () => (await (await reader.request.get(`/api/beta/${token}`)).json()).last_chapter_id;
      await expect.poll(view).toBe(ids.Dusk);
      await reader.request.put(`/api/beta/${token}/progress`, { data: { chapter_id: part, page: 0 } });
    } finally {
      await context.close();
    }
  }
});

test("a closed reader leaves nothing behind that selecting text can trip over", async ({ page }) => {
  test.setTimeout(180_000);
  const { bookId } = await novel(page);
  const token = await createBetaLink(page, bookId, "Alice");
  const seen = problems(page);
  await page.goto(`/read/${token}`);
  await openPage(page, "One");
  await expect(page.locator("#reader-content")).toContainText("The first chapter");
  await select(page, "first chapter");
  await expect(page.locator(".feedback-tooltip.visible")).toBeVisible();
  await page.locator(".feedback-tooltip-actions").getByRole("button", { name: "Cancel" }).click();
  await openContents(page);
  await page.getByRole("button", { name: "← Dashboard" }).click();

  // In the same tab: a book, its preview, and the link again.
  await page.locator(".shelf .bk", { hasText: BOOK }).first().click();
  await page.locator("#binder .brow", { hasText: "Dusk" }).click({ timeout: 30_000 });
  await page.locator("#editor-main [data-pm-editor]").getByText("The dusk boat").dblclick();
  await chrome(page);
  await row(page, "Dusk").hover();
  await row(page, "Dusk").locator(".bprev").click();
  await openPage(page, "One");
  await expect(page.locator("#reader-content")).toContainText("The dawn boat");
  await select(page, "dawn boat");
  const touch = () =>
    page.evaluate(() =>
      document.querySelector("#reader-content .rd-section")!.dispatchEvent(
        new TouchEvent("touchend", { bubbles: true, changedTouches: [] }),
      ),
    );
  await touch();
  await page.waitForTimeout(300);
  await page.keyboard.press("ArrowRight");
  expect(seen).toEqual([]);
});

test("a second comment leaves the first where it is, on words the page has twice", async ({ page, browser }) => {
  test.setTimeout(180_000);
  const { bookId } = await novel(page, false, {
    Dawn: "The bell rang. Nobody came to the door. The bell rang.",
    Dusk: "The dusk boat never came.",
  });
  const token = await createBetaLink(page, bookId, "Alice");
  const { context, reader } = await asReader(browser, token, DESKTOP);
  try {
    await openPage(reader, "One");
    await expect(reader.locator("#reader-content")).toContainText("Nobody came to the door.");
    const marks = reader.locator("mark.rd-mark");
    await select(reader, "The bell rang.");
    await comment(reader, "Which bell?");
    await expect(marks).toHaveText(["The bell rang."]);
    await select(reader, "Nobody came");
    await comment(reader, "Sad.");
    await expect(marks.filter({ hasText: "Nobody came" })).toHaveCount(1);
    // The page is marked again for the second comment: the first stays on the words it
    // was left on, and the same words further down stay plain.
    await expect(marks).toHaveText(["The bell rang.", "Nobody came"]);
  } finally {
    await context.close();
  }
});
