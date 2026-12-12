import { test, expect, Browser, Page } from "@playwright/test";
import { createBetaLink, typeInEditor } from "./helpers";
import {
  NEEDS_CUTOVER,
  binderBook,
  binderReset,
  chrome,
  menu,
  moveTo,
  row,
  serverSections,
  setLevels,
  typeTitle,
} from "./binder-helpers";

/**
 * Reader pages (`docs/phase-p7-binder.md` §10): a Part › Chapter › Scene manuscript reads
 * as chapters, each with its scenes in it, under its parts' title pages, in Preview and
 * through a beta link, and a comment left on a scene lands on that scene.
 */

test.skip(!process.env.PLOTWEB_E2E_CUTOVER, NEEDS_CUTOVER);
test.afterEach(() => binderReset());

const BOOK = "Salt Road";

/** A passage long enough to fill several screens of the reader, opening with `start`. */
function passage(start: string, sentences: number): string {
  return `${start} ${"The tide went out and the road came up white behind it, mile after mile. ".repeat(sentences)}`.trim();
}

/**
 * Part One › One ("The first chapter opens here…") › Dawn, Dusk; then Two. Returns the sections'
 * ids by title.
 */
async function novel(page: Page, long = false): Promise<{ bookId: string; ids: Record<string, string> }> {
  const bookId = await binderBook(page, BOOK, [
    { title: "One", paragraphs: [passage("The first chapter opens here.", long ? 40 : 1)] },
    { title: "Two", paragraphs: ["The second chapter opens here."] },
  ]);
  await setLevels(page, BOOK, "Part › Chapter › Scene");
  // The + beside Manuscript: at the top of this stack, a part.
  await page.locator("#binder > .bsec").first().locator("[title='New chapter']").click();
  await typeTitle(page, "Part One");
  await moveTo(page, "One", "Part One");
  for (const [title, text] of [
    ["Dawn", "The dawn boat landed early."],
    ["Dusk", "The dusk boat never came."],
  ]) {
    await menu(page, "One", "New scene inside");
    await typeTitle(page, title);
    await row(page, title).locator(".brow").click();
    await expect(page.locator(".editor-title-input input")).toHaveValue(title);
    await typeInEditor(page, text);
    await chrome(page);
  }
  await moveTo(page, "Two", "Part One");
  await expect
    .poll(() => serverSections(page, bookId), { timeout: 30_000 })
    .toEqual(["Part One", "One", "Dawn", "Dusk", "Two"]);
  const sections = async () =>
    (await (await page.request.get(`/api/books/${bookId}/sections`)).json()) as { id: string; title: string; content: string }[];
  await expect
    .poll(async () => (await sections()).find((s) => s.title === "Dusk")?.content ?? "", { timeout: 30_000 })
    .toContain("never came");
  return { bookId, ids: Object.fromEntries((await sections()).map((s) => [s.title, s.id])) };
}

async function openContents(page: Page) {
  await page.locator(".reader-topbar .rinch-action-icon:visible, .reader-mobile-topbar .rinch-action-icon:visible").first().click();
  await expect(page.locator(".reader-contents.open")).toBeVisible();
}

async function contents(page: Page): Promise<string[]> {
  return (await page.locator(".reader-chapter-item").allInnerTexts()).map((t) => t.replace(/\s+/g, " ").trim());
}

async function openPage(page: Page, title: string) {
  await openContents(page);
  await page.locator(".reader-chapter-item:not(.part)", { hasText: title }).click();
  await expect(page.locator(".reader-contents.open")).toHaveCount(0);
}

/** The page's pieces in order: a section's text, "—" for a break, "# title" for a title. */
async function pieces(page: Page): Promise<string[]> {
  return page.locator("#reader-content").evaluate((root) =>
    Array.from(root.children).map((el) => {
      if (el.tagName === "HR") return "—";
      const text = (el.textContent ?? "").trim();
      return el.classList.contains("rd-section") ? text : `# ${text}`;
    }),
  );
}

/** Select (words on the open screen) from the first `from` to the end of the first `to` and let go of the mouse. */
async function select(page: Page, from: string, to = from) {
  await page.evaluate(
    async ([from, to]) => {
      const root = document.querySelector("#reader-content")!;
      // A page turn slides: the box is placed by where the words are.
      await Promise.all(root.getAnimations().map((a) => a.finished));
      const find = (text: string) => {
        const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
        for (let n = walker.nextNode(); n; n = walker.nextNode()) {
          const at = (n.textContent ?? "").indexOf(text);
          if (at >= 0) return { node: n, at };
        }
        throw new Error(`not in the page: ${text}`);
      };
      const start = find(from);
      const end = find(to);
      const range = document.createRange();
      range.setStart(start.node, start.at);
      range.setEnd(end.node, end.at + to.length);
      const sel = window.getSelection()!;
      sel.removeAllRanges();
      sel.addRange(range);
      end.node.parentElement!.dispatchEvent(new MouseEvent("mouseup", { bubbles: true, cancelable: true }));
    },
    [from, to],
  );
}

async function comment(page: Page, text: string) {
  await expect(page.locator(".feedback-tooltip.visible")).toBeVisible();
  await page.locator("#feedback-tooltip-textarea").fill(text);
  await page.locator(".feedback-tooltip-actions").getByRole("button", { name: "Submit" }).click();
}

async function asReader(browser: Browser, token: string, size?: { width: number; height: number }) {
  const context = await browser.newContext({ baseURL: "http://localhost:3000", viewport: size });
  const reader = await context.newPage();
  await reader.goto(`/read/${token}`);
  await expect(reader.locator(".reader-workspace")).toBeVisible({ timeout: 15_000 });
  return { context, reader };
}

test("Preview reads a nested manuscript as chapters under their part, and the settings change it", async ({ page }) => {
  test.setTimeout(180_000);
  const { bookId } = await novel(page);
  // A binder book refuses a write from a client that does not say its schema.
  const put = await page.request.put(`/api/books/${bookId}`, {
    headers: { "x-plotweb-client": "schema=99; version=e2e; platform=test; device=e2e-harness" },
    data: { font_settings: { h1: "Lora" } },
  });
  expect(put.ok()).toBe(true);
  const lora = /^"?Lora"?,/;

  await page.goto(`/preview/${bookId}`);
  await openContents(page);
  await expect(page.locator(".reader-chapter-item.part")).toHaveCSS("font-family", lora);
  // Scenes are not entries; the part is a heading, and only chapters are numbered.
  expect(await contents(page)).toEqual(["Part One", "1. One", "2. Two"]);
  await expect(page.locator(".reader-chapter-item.part")).toHaveText("Part One");
  await page.locator(".reader-chapter-item.part").click();
  await expect(page.locator("#reader-content .rd-title-page h1")).toHaveText("Part One");
  await expect(page.locator("#reader-content .rd-title-page h1")).toHaveCSS("font-family", lora);
  await expect(page.locator("#reader-content")).not.toContainText("empty");
  await expect(page.locator(".reader-folio-row")).not.toContainText("CH");

  // The next page is the chapter, whole: its text, a break, each scene.
  await page.keyboard.press("ArrowRight");
  await expect(page.locator("#reader-content")).toContainText("The first chapter opens here.");
  const [own, ...scenes] = await pieces(page);
  expect(own).toContain("The first chapter opens here.");
  expect(scenes).toEqual(["—", "The dawn boat landed early.", "—", "The dusk boat never came."]);
  await expect(page.locator(".reader-folio-row")).toContainText("CH 1 OF 2");
  await expect(page.locator("body")).not.toContainText("Dawn");
  await page.keyboard.press("ArrowRight");
  await expect(page.locator("#reader-content")).toContainText("The second chapter opens here.");
  await page.keyboard.press("ArrowLeft");
  await expect(page.locator("#reader-content")).toContainText("The dusk boat");

  // Show the titles: the toggle goes by the name of the level below the page's.
  await page.goto(`/project/${bookId}`);
  await expect(page.locator("#binder")).toBeVisible({ timeout: 30_000 });
  await row(page, BOOK).locator(".brow").click();
  await expect(page.locator("#page-level .mv-opt.on")).toHaveText("Chapter");
  await page.locator("#show-titles").getByText("Show scene titles to readers").click();
  const server = async () => (await page.request.get(`/api/books/${bookId}/reader`)).json();
  const { id: one } = ((await server()).pages as { id: string; title: string }[]).find((p) => p.title === "One")!;
  await expect
    .poll(async () => JSON.stringify(await (await page.request.get(`/api/books/${bookId}/reader/pages/${one}`)).json()), {
      timeout: 30_000,
    })
    .toContain("Dawn");
  await page.goto(`/preview/${bookId}`);
  await openPage(page, "One");
  await expect(page.locator("#reader-content")).toContainText("Dusk");
  expect((await pieces(page)).slice(1)).toEqual([
    "# Dawn", "The dawn boat landed early.", "# Dusk", "The dusk boat never came.",
  ]);

  // A page a part: everything in it is one page, and the toggle names what is below.
  await page.goto(`/project/${bookId}`);
  await expect(page.locator("#binder")).toBeVisible({ timeout: 30_000 });
  await row(page, BOOK).locator(".brow").click();
  await page.locator("#page-level .mv-opt", { hasText: "Part" }).click();
  await expect(page.locator("#show-titles")).toContainText("Show chapter and scene titles to readers");
  await expect.poll(async () => (await server()).pages.length, { timeout: 30_000 }).toBe(1);
  // The deepest level leaves nothing to show the titles of.
  await page.locator("#page-level .mv-opt", { hasText: "Scene" }).click();
  await expect(page.locator("#show-titles")).toHaveCount(0);
  // One level: nothing to choose.
  await setLevels(page, BOOK, "Chapter");
  await expect(page.locator("#reader-pages")).toHaveCount(0);
});

test("a beta reader comments on a scene inside a chapter, and keeps their place by scene", async ({ page, browser }) => {
  test.setTimeout(90_000);
  const { bookId, ids } = await novel(page, true);
  const token = await createBetaLink(page, bookId, "Alice");
  const { context, reader } = await asReader(browser, token);
  const feedback = async () =>
    (await (await reader.request.get(`/api/beta/${token}/feedback`)).json()) as {
      chapter_id: string;
      selected_text: string;
      comment: string;
    }[];
  try {
    await openContents(reader);
    expect(await contents(reader)).toEqual(["Part One", "1. One", "2. Two"]);
    await reader.locator(".reader-chapter-item:not(.part)", { hasText: "One" }).click();
    await expect(reader.locator("#reader-content")).toContainText("The dusk boat");

    // To the end of the chapter, where its scenes are.
    const screen = async () =>
      (await reader.locator(".reader-folio-row span").nth(1).innerText()).split("/").map((n) => Number(n));
    await expect.poll(async () => (await screen())[1]).toBeGreaterThan(2);
    const [, total] = await screen();
    for (let i = 1; i < total; i++) await reader.keyboard.press("ArrowRight");
    expect(await screen()).toEqual([total, total]);

    // On a scene: the comment names the scene, and its mark is on that scene's words.
    await select(reader, "dusk boat");
    await comment(reader, "Where is it?");
    await expect.poll(async () => (await feedback()).map((f) => [f.chapter_id, f.selected_text])).toEqual([
      [ids.Dusk, "dusk boat"],
    ]);
    const marks = (section: number) => reader.locator(`.rd-section[data-section="${section}"] mark.rd-mark`);
    await expect(marks(2)).toHaveText("dusk boat");

    // Across a scene break: the first scene's part of the quote, on the first scene.
    await select(reader, "landed early.", " never came.");
    await comment(reader, "Nice turn.");
    await expect
      .poll(async () => (await feedback()).find((f) => f.comment === "Nice turn."))
      .toMatchObject({ chapter_id: ids.Dawn, selected_text: "landed early." });
    await expect(marks(1)).toHaveText("landed early.");

    // The author sees each where it was left.
    const rail = (await (await page.request.get(`/api/books/${bookId}/feedback`)).json()) as { chapter_id: string }[];
    expect(rail.map((f) => f.chapter_id).sort()).toEqual([ids.Dawn, ids.Dusk].sort());
    await page.goto(`/project/${bookId}`);
    await row(page, "Dusk").locator(".brow").click({ timeout: 30_000 });
    await expect(page.locator(".editor-title-input input")).toHaveValue("Dusk");
    await page.locator(".editor-topbar .rinch-action-icon").last().click();
    await expect(page.locator(".editor-feedback-sidebar.visible")).toContainText("Where is it?");
    await expect(page.locator(".editor-feedback-sidebar.visible")).not.toContainText("Nice turn.");

    // The place they left is kept by section: the one at the top of the screen and how far
    // into it they are. Where the lines fall, that is the end of the chapter's own text or
    // the scene that opens the screen.
    // Wait for the save (debounced), then come back.
    const place = async () => {
      const view = (await (await reader.request.get(`/api/beta/${token}`)).json()) as {
        last_chapter_id: string;
        last_page: number;
      };
      return [view.last_chapter_id, view.last_page];
    };
    await expect
      .poll(async () => (await place()).join(":"))
      .toMatch(new RegExp(`^(${ids.One}:${total - 1}|${ids.Dawn}:0)$`));
    await reader.locator(".reader-topbar .rinch-action-icon").last().click(); // bookmark it
    await reader.reload();
    await expect(reader.locator("#reader-content")).toContainText("The dusk boat", { timeout: 15_000 });
    await expect.poll(screen).toEqual([total, total]);

    // What a tab from before pages left behind: a scene, with a page it had alone.
    await reader.request.put(`/api/beta/${token}/progress`, { data: { chapter_id: ids.Dusk, page: 7 } });
    await reader.reload();
    await expect.poll(screen, { timeout: 15_000 }).toEqual([total, total]);

    // A bookmark opens the same place from another chapter.
    await openPage(reader, "Two");
    await expect(reader.locator("#reader-content")).toContainText("The second chapter opens here.");
    await openContents(reader);
    await reader.locator(".reader-bookmark-label").click();
    await expect.poll(screen).toEqual([total, total]);
  } finally {
    await context.close();
  }
});

for (const width of [390, 360]) {
  test(`the reader fits a phone ${width} wide`, async ({ page, browser }) => {
    test.setTimeout(180_000);
    const { bookId } = await novel(page);
    const token = await createBetaLink(page, bookId, "Alice");
    const { context, reader } = await asReader(browser, token, { width, height: 780 });
    try {
      await openContents(reader);
      expect(await contents(reader)).toEqual(["Part One", "1. One", "2. Two"]);
      await reader.locator(".reader-chapter-item.part").click();
      const title = reader.locator("#reader-content .rd-title-page h1");
      await expect(title).toBeVisible();
      const box = (await title.boundingBox())!;
      expect(box.x).toBeGreaterThanOrEqual(0);
      expect(box.x + box.width).toBeLessThanOrEqual(width);
      await reader.locator(".reader-turn.r").click();
      await expect(reader.locator("#reader-content")).toContainText("The first chapter opens here.");
      // A break, centred in the column, not across it.
      const rule = (await reader.locator("#reader-content hr.rd-break").first().boundingBox())!;
      expect(rule.width).toBeLessThan(width / 2);
      const overflow = await reader.evaluate(() => document.documentElement.scrollWidth - window.innerWidth);
      expect(overflow).toBeLessThanOrEqual(0);
    } finally {
      await context.close();
    }

    // The settings, on the same phone.
    await page.setViewportSize({ width, height: 780 });
    await page.goto(`/project/${bookId}`);
    await expect(page.locator("#page-level")).toBeVisible({ timeout: 30_000 });
    for (const el of await page.locator("#reader-pages > *").all()) {
      const b = (await el.boundingBox())!;
      expect(b.x + b.width).toBeLessThanOrEqual(width);
    }
  });
}
