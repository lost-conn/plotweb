import { expect, Browser, Page } from "@playwright/test";
import { typeInEditor } from "./helpers";
import { binderBook, menu, moveTo, row, serverSections, setLevels, typeTitle } from "./binder-helpers";

export const BOOK = "Salt Road";

/** A passage long enough to fill several screens of the reader, opening with `start`. */
export function passage(start: string, sentences: number): string {
  return `${start} ${"The tide went out and the road came up white behind it, mile after mile. ".repeat(sentences)}`.trim();
}

/**
 * Part One › One ("The first chapter opens here…") › Dawn, Dusk; then Two. Returns the sections'
 * ids by title.
 */
export async function novel(
  page: Page,
  long = false,
  scenes = { Dawn: "The dawn boat landed early.", Dusk: "The dusk boat never came." },
): Promise<{ bookId: string; ids: Record<string, string> }> {
  const bookId = await binderBook(page, BOOK, [
    { title: "One", paragraphs: [passage("The first chapter opens here.", long ? 40 : 1)] },
    { title: "Two", paragraphs: ["The second chapter opens here."] },
  ]);
  await setLevels(page, BOOK, "Part › Chapter › Scene");
  // The + on the manuscript's row: at the top of this stack, a part.
  await page.locator("#binder .badd").click();
  await typeTitle(page, "Part One");
  await moveTo(page, "One", "Part One");
  for (const [title, text] of Object.entries(scenes)) {
    await menu(page, "One", "New scene inside");
    await typeTitle(page, title);
    await row(page, title).locator(".brow").click();
    await expect(page.locator(".editor-title-input input")).toHaveValue(title);
    await typeInEditor(page, text);
  }
  await moveTo(page, "Two", "Part One");
  await expect
    .poll(() => serverSections(page, bookId), { timeout: 30_000 })
    .toEqual(["Part One", "One", "Dawn", "Dusk", "Two"]);
  const sections = async () =>
    (await (await page.request.get(`/api/books/${bookId}/sections`)).json()) as { id: string; title: string; content: string }[];
  // Each scene whole, the one left for the next too: sent within seconds of leaving it, not by
  // the sweep a minute later.
  for (const [title, text] of Object.entries(scenes)) {
    await expect
      .poll(async () => (await sections()).find((s) => s.title === title)?.content ?? "", { timeout: 15_000 })
      .toContain(text.slice(-12));
  }
  return { bookId, ids: Object.fromEntries((await sections()).map((s) => [s.title, s.id])) };
}

export async function openContents(page: Page) {
  await page.locator(".reader-topbar .rinch-action-icon:visible, .reader-mobile-topbar .rinch-action-icon:visible").first().click();
  await expect(page.locator(".reader-contents.open")).toBeVisible();
}

export async function contents(page: Page): Promise<string[]> {
  return (await page.locator(".reader-chapter-item").allInnerTexts()).map((t) => t.replace(/\s+/g, " ").trim());
}

export async function openPage(page: Page, title: string) {
  await openContents(page);
  await page.locator(".reader-chapter-item:not(.part)", { hasText: title }).click();
  await expect(page.locator(".reader-contents.open")).toHaveCount(0);
}

/** The page's pieces in order: a section's text, "—" for a break, "# title" for a title. */
export async function pieces(page: Page): Promise<string[]> {
  return page.locator("#reader-content").evaluate((root) =>
    Array.from(root.children).map((el) => {
      if (el.tagName === "HR") return "—";
      const text = (el.textContent ?? "").trim();
      return el.classList.contains("rd-section") ? text : `# ${text}`;
    }),
  );
}

/** Select (words on the open screen) from the first `from` (or the `nth`) to the end of the first `to` and let go of the mouse. */
export async function select(page: Page, from: string, to = from, nth = 0) {
  await page.evaluate(
    async ([from, to, nth]) => {
      const root = document.querySelector("#reader-content")!;
      // A page turn slides: the box is placed by where the words are.
      await Promise.all(root.getAnimations().map((a) => a.finished));
      const find = (text: string) => {
        const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
        let left = nth;
        for (let n = walker.nextNode(); n; n = walker.nextNode()) {
          for (let at = -1; (at = (n.textContent ?? "").indexOf(text, at + 1)) >= 0; ) {
            if (left-- === 0) return { node: n, at };
          }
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
    [from, to, nth] as const,
  );
}

export async function comment(page: Page, text: string) {
  await expect(page.locator(".feedback-tooltip.visible")).toBeVisible();
  await page.locator("#feedback-tooltip-textarea").fill(text);
  await page.locator(".feedback-tooltip-actions").getByRole("button", { name: "Submit" }).click();
}

export async function asReader(browser: Browser, token: string, size?: { width: number; height: number }) {
  const context = await browser.newContext({ baseURL: "http://localhost:3000", viewport: size });
  const reader = await context.newPage();
  await reader.goto(`/read/${token}`);
  await expect(reader.locator(".reader-workspace")).toBeVisible({ timeout: 15_000 });
  return { context, reader };
}
