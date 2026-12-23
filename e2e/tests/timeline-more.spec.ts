import { test, expect, Page } from "@playwright/test";
import { openChapter, openTimeline } from "./helpers";
import { binderBook } from "./binder-helpers";
import { onePane } from "./panes-helpers";

/**
 * Scenes too close together to name are one number. Pressing it zooms until they can be
 * told apart; scenes no zoom can part (the same date) are listed (keyboard and screen
 * reader: a button with a spoken name, a list whose entries open their scene, Escape giving
 * the keyboard back).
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

test("scenes on one date are a number that lists them", async ({ page }) => {
  test.setTimeout(300_000);
  // The one-pane page's Back (with split panes on, a scene opens beside: panes-once.spec.ts).
  await onePane(page);
  await binderBook(page, "The Salt Road", BOOK);
  for (const t of TITLES) {
    await openChapter(page, t);
    await date(page, "1206");
  }
  await openTimeline(page);
  await expect(page.locator("#timeline-pane .tl-hit-scene")).toHaveCount(0);
  const more = page.locator("#timeline-pane .tl-count");
  await expect(more).toHaveText("7");
  await expect(more).toHaveAttribute("role", "button");
  await expect(more).toHaveAttribute("aria-label", /^7 scenes in The Salt Road: \w+, \w+, \w+, \w+ and 3 more/);
  await expect(page.locator("#tl-head-manuscripts .tl-status")).toHaveText("7 scenes");

  // By keyboard: Enter opens the list with the keyboard on its first entry.
  await more.focus();
  await page.keyboard.press("Enter");
  const list = page.locator("#tl-more-list");
  await expect(list).toBeVisible();
  await expect(list).toHaveAttribute("role", "dialog");
  const listed = await list.locator(".tl-more-item").allInnerTexts();
  expect([...listed].sort()).toEqual([...TITLES].sort());
  await expect(list.locator(".tl-more-item").first()).toBeFocused();
  // Tab stays in the list (a dialog): on from its last entry to its close button, and
  // back again.
  await list.locator(".tl-more-item").last().focus();
  await page.keyboard.press("Tab");
  await expect(list.locator(".tl-more-x")).toBeFocused();
  await page.keyboard.press("Shift+Tab");
  await expect(list.locator(".tl-more-item").last()).toBeFocused();
  // The whole list is on screen.
  await expect(list).toBeInViewport({ ratio: 1 });
  // Escape closes it and gives the keyboard back to the number.
  await page.keyboard.press("Escape");
  await expect(list).toHaveCount(0);
  await expect(more).toBeFocused();

  // A press outside closes it.
  await more.click();
  await expect(list).toBeVisible();
  // (The backdrop takes the press.)
  const at = await page.locator("#tl-head-manuscripts").boundingBox();
  await page.mouse.click(at!.x + 5, at!.y + at!.height / 2);
  await expect(list).toHaveCount(0);

  // A click opens it; an entry opens its scene; Back returns, to the number that holds it.
  await more.click();
  await expect(list).toBeVisible();
  await list.locator(".tl-more-item").nth(1).click();
  await expect(page.locator(".editor-title-input input")).toHaveValue(listed[1]);
  await expect(page.locator("#timeline-pane")).toBeHidden();
  await page.locator(".editor-topbar-left button").first().click();
  await expect(page.locator("#timeline-pane")).toBeVisible();
  await expect(more).toBeFocused();
  await expect(list).toHaveCount(0);
});

test("a number zooms until its scenes can be told apart", async ({ page }) => {
  test.setTimeout(300_000);
  await onePane(page);
  // Six in one spring, and one ten years on that keeps them close together.
  await binderBook(page, "The Salt Road", BOOK);
  const when = ["1206 Mar 1", "1206 Mar 9", "1206 Mar 20", "1206 Apr 2", "1206 Apr 15", "1206 May 1", "1216"];
  for (const [i, t] of TITLES.entries()) {
    await openChapter(page, t);
    await date(page, when[i]);
  }
  await openTimeline(page);
  const more = page.locator("#timeline-pane .tl-count");
  await expect(more).toHaveText("6");
  await more.focus();
  await page.keyboard.press("Enter");
  await expect(more).toHaveCount(0);
  await expect(page.locator("#tl-more-list")).toHaveCount(0);
  await expect(page.locator("#timeline-pane .tl-hit-scene .tl-lbl")).toHaveText(TITLES.slice(0, 6));
  // The keyboard goes on from the first of them.
  await expect(page.locator('#timeline-pane .tl-hit-scene[data-title="One"]')).toBeFocused();
});
