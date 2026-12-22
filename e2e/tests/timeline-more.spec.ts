import { test, expect, Page } from "@playwright/test";
import { openChapter, openTimeline } from "./helpers";
import { binderBook } from "./binder-helpers";
import { onePane } from "./panes-helpers";

/**
 * Phase P, P8d: a manuscript row on the timeline stops at five lines of scene ticks; the
 * scenes past them sit behind a "+N" target that lists them (keyboard and screen reader:
 * a button with a spoken name, a list whose entries open their scene, Escape giving the
 * keyboard back).
 */

const TITLES = ["One", "Two", "Three", "Four", "Five", "Six", "Seven"];
const BOOK = TITLES.map((title) => ({ title, paragraphs: [`Scene ${title}.`] }));

async function date(page: Page, when: string) {
  await page.locator(".scene-card .sc-full .sc-chip[data-field=when] .sc-add").click();
  const input = page.locator(".sc-picker .sc-when input");
  await input.fill(when);
  await input.press("Enter");
  await expect(page.locator(".sc-picker")).toBeHidden();
}

test("seven scenes on one date: five ticks and a +2 that lists the other two", async ({ page }) => {
  test.setTimeout(300_000);
  // The one-pane page's Back (with split panes on, a scene opens beside: panes-once.spec.ts).
  await onePane(page);
  await binderBook(page, "The Salt Road", BOOK);
  for (const t of TITLES) {
    await openChapter(page, t);
    await date(page, "1206");
  }
  await openTimeline(page);
  const ticks = page.locator("#timeline-pane .tl-hit-scene");
  await expect(ticks).toHaveCount(5);
  const more = page.locator("#timeline-pane .tl-hit-more");
  await expect(more).toHaveCount(1);
  await expect(more).toHaveAttribute("role", "button");
  await expect(more).toHaveAttribute("aria-label", /^2 more scenes in The Salt Road: \w+, \w+$/);
  await expect(more).toHaveAttribute("aria-expanded", "false");
  await expect(page.locator("#timeline-pane .tl-more .tl-more-label")).toHaveText("+2");
  // Every scene is on the drawing or behind the +N, once.
  const onTicks = await ticks.evaluateAll((els) => els.map((e) => e.getAttribute("data-title")));
  const behind = ((await more.getAttribute("aria-label")) ?? "").split(": ")[1].split(", ");
  expect([...onTicks, ...behind].sort()).toEqual([...TITLES].sort());
  await expect(page.locator("#timeline-pane .tl-status")).toContainText("7 scenes");

  // By keyboard: Enter opens the list with the keyboard on its first entry.
  await more.focus();
  await page.keyboard.press("Enter");
  const list = page.locator("#tl-more-list");
  await expect(list).toBeVisible();
  await expect(list).toHaveAttribute("role", "dialog");
  await expect(more).toHaveAttribute("aria-expanded", "true");
  await expect(list.locator(".tl-more-item")).toHaveText(behind);
  await expect(list.locator(".tl-more-item").first()).toBeFocused();
  // Tab stays in the list (a dialog): on from its last entry to its close button, and
  // back again.
  await page.keyboard.press("Tab");
  await expect(list.locator(".tl-more-item").last()).toBeFocused();
  await page.keyboard.press("Tab");
  await expect(list.locator(".tl-more-x")).toBeFocused();
  await page.keyboard.press("Shift+Tab");
  await expect(list.locator(".tl-more-item").last()).toBeFocused();
  // The whole list is inside the drawing, whichever way it opened.
  const inside = async () => {
    const l = await list.boundingBox();
    const d = await page.locator("#timeline-pane .tl-hits").boundingBox();
    return !!l && !!d && l.y >= d.y - 1 && l.y + l.height <= d.y + d.height + 1;
  };
  expect(await inside()).toBe(true);
  // Escape closes it and gives the keyboard back to the +N.
  await page.keyboard.press("Escape");
  await expect(list).toHaveCount(0);
  await expect(more).toBeFocused();
  await expect(more).toHaveAttribute("aria-expanded", "false");

  // A press outside closes it.
  await more.click();
  await expect(list).toBeVisible();
  // (The backdrop takes the press: a mouse press where the status line is.)
  const at = await page.locator("#timeline-pane .tl-status").boundingBox();
  await page.mouse.click(at!.x + 5, at!.y + at!.height / 2);
  await expect(list).toHaveCount(0);
  await expect(more).toHaveAttribute("aria-expanded", "false");

  // A click opens it; an entry opens its scene; Back returns, to the +N that lists it.
  await more.click();
  await expect(list).toBeVisible();
  await list.locator(".tl-more-item").nth(1).click();
  await expect(page.locator(".editor-title-input input")).toHaveValue(behind[1]);
  await expect(page.locator("#timeline-pane")).toBeHidden();
  await page.locator(".editor-topbar-left button").first().click();
  await expect(page.locator("#timeline-pane")).toBeVisible();
  await expect(more).toBeFocused();
  await expect(list).toHaveCount(0);
});
