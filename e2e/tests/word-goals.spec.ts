import { expect, Page, test } from "@playwright/test";
import { addChapter, openChapter, openSheet, unsentLabels } from "./helpers";
import { binderBook, chrome, dismissToast, menu, row, showSettings } from "./binder-helpers";

/**
 * Word count goals: an optional daily and weekly goal of a manuscript, set in its view and
 * shown beside the word count. With none, nothing shows and nothing is written; with one,
 * what is written is counted here at once, kept in the project, and added up over devices.
 */

const SHOTS = process.env.WORD_GOAL_SHOTS;
const CHAPTERS = [
  { title: "Harbour", paragraphs: ["The gulls kept the harbour awake all night."] },
  { title: "Inland", paragraphs: ["Inland the salt dried white on the fences."] },
];
const goalLine = (page: Page) => page.locator(".editor-footer .editor-goal");
const view = (page: Page) => page.locator("#manuscript-view");

/** The server's fingerprint of the project document: it moves with every write of it. */
async function projectHeads(page: Page, bookId: string): Promise<string> {
  const heads = await (await page.request.get(`/api/books/${bookId}/sync/heads`)).json();
  const found = JSON.stringify(heads).match(new RegExp(`project:${bookId}[^,}]*`));
  expect(found, JSON.stringify(heads)).not.toBeNull();
  return found![0];
}

async function shot(page: Page, name: string) {
  if (SHOTS) await page.screenshot({ path: `${SHOTS}/${name}.png` });
}

async function openManuscript(page: Page, title: string) {
  await chrome(page);
  await openSheet(page);
  await row(page, title).locator(".brow").click();
  await expect(view(page)).toBeVisible();
  await showSettings(page);
}

async function setGoal(page: Page, goal: { day?: string; week?: string; added?: boolean }) {
  await view(page).locator("#word-goal-open, #word-goal-change").click();
  await expect(page.locator("#word-goal-day")).toBeFocused();
  if (goal.day !== undefined) await page.locator("#word-goal-day").fill(goal.day);
  if (goal.week !== undefined) await page.locator("#word-goal-week").fill(goal.week);
  if (goal.added !== undefined) {
    await page.locator("#word-goal-count").getByRole("radio", { name: goal.added ? "Words added only" : "Net words" }).click();
  }
}

const save = (page: Page) => page.getByRole("button", { name: "Save goal" }).click();

/** Take the last `n` characters out of the open scene, as an author does. */
async function backspace(page: Page, n: number) {
  for (let i = 0; i < n; i++) await page.keyboard.press("Backspace");
}

/** Write `text` at the end of the open scene. */
async function write(page: Page, text: string) {
  await toEnd(page);
  await page.keyboard.type(text);
}

async function toEnd(page: Page) {
  await page.locator("#editor-main [data-pm-editor]").click();
  await page.keyboard.press("Control+End");
}

/** Leave the project, which writes what was counted into it, and come back. */
async function leaveAndReturn(page: Page, bookId: string) {
  // The prose itself reaches the device's store a moment after it is typed.
  await page.waitForTimeout(1500);
  await chrome(page);
  await page.goto("/");
  await page.goto(`/project/${bookId}`);
  await expect(row(page, "Harbour")).toBeAttached({ timeout: 30_000 });
}

test("with no goal nothing is shown, and typing writes no project", async ({ page }) => {
  const bookId = await binderBook(page, "No Goal", CHAPTERS);
  await openManuscript(page, "No Goal");
  await expect(page.locator("#word-goal-open")).toBeVisible();
  await expect(page.locator(".mv-goal, .editor-goal, #word-goal-form, #word-goal-text")).toHaveCount(0);
  await page.locator("#word-goal").scrollIntoViewIfNeeded();
  await shot(page, "settings-no-goal");

  await openChapter(page, "Harbour");
  await page.waitForTimeout(3000);
  const before = await projectHeads(page, bookId);
  await write(page, " And one more line of it");
  // Past the scene's own save (3 s) and sync's debounce, then the ways out of the page.
  await page.waitForTimeout(6000);
  await expect(page.locator(".editor-word-count")).toHaveText("14 words");
  await chrome(page);
  await shot(page, "footer-no-goal");
  await expect(goalLine(page)).toHaveCount(0);
  const kept = () => page.evaluate(() => Object.keys(localStorage).filter((k) => k.startsWith("plotweb_word_goal")));
  expect(await kept()).toEqual([]);
  expect((await unsentLabels(page)).filter((l) => l.includes("project:"))).toEqual([]);
  await leaveAndReturn(page, bookId);
  await page.waitForTimeout(3000);
  expect(await projectHeads(page, bookId)).toBe(before);
  expect(await kept()).toEqual([]);
});

test("a daily goal counts what is written, both ways of counting, and goes when removed", async ({ page }) => {
  test.setTimeout(120_000);
  const bookId = await binderBook(page, "Daily", CHAPTERS);
  await openManuscript(page, "Daily");
  await setGoal(page, { day: "many" });
  await save(page);
  await expect(page.locator("#word-goal-error")).toHaveText("Give the goal as a number of words.");
  await setGoalDay(page, "500");
  await shot(page, "settings-form");
  await save(page);
  await expect(page.locator("#word-goal-text")).toHaveText("500 words a day, counting net words");
  // Set part way through the day: it starts from here.
  await expect(view(page).locator(".mv-goal")).toHaveText("0 of 500 today");
  await page.locator("#word-goal").scrollIntoViewIfNeeded();
  await shot(page, "settings-goal-set");

  await openChapter(page, "Harbour");
  await expect(goalLine(page)).toHaveText("0 of 500 today");
  await write(page, " Two boats came in late");
  await expect(goalLine(page)).toHaveText("5 of 500 today");
  await chrome(page);
  await shot(page, "footer-goal");

  // Cut three words: net goes down with them.
  await toEnd(page);
  await backspace(page, " in late".length);
  await expect(goalLine(page)).toHaveText("3 of 500 today");

  // Counting words added only, the same day's writing reads as all five.
  await openManuscript(page, "Daily");
  await setGoal(page, { added: true });
  await save(page);
  await expect(view(page).locator(".mv-goal")).toHaveText("5 of 500 today");
  await openChapter(page, "Harbour");
  await toEnd(page);
  await backspace(page, " came".length);
  await expect(page.locator(".editor-word-count")).toHaveText("10 words");
  await expect(goalLine(page)).toHaveText("5 of 500 today");

  // Counted once, whatever is left and come back to.
  await leaveAndReturn(page, bookId);
  await openChapter(page, "Harbour");
  await expect(goalLine(page)).toHaveText("5 of 500 today");

  await openManuscript(page, "Daily");
  await page.locator("#word-goal-remove").click();
  await expect(page.locator("#word-goal-open")).toBeVisible();
  await expect(page.locator(".mv-goal")).toHaveCount(0);
  await openChapter(page, "Harbour");
  await expect(goalLine(page)).toHaveCount(0);
});

async function setGoalDay(page: Page, day: string) {
  await page.locator("#word-goal-day").fill(day);
}

test("what the binder takes out and puts back counts toward net words", async ({ page }) => {
  await binderBook(page, "Weekly", CHAPTERS);
  await openManuscript(page, "Weekly");
  await setGoal(page, { week: "3,000" });
  await save(page);
  await expect(page.locator("#word-goal-text")).toHaveText("3,000 words a week, counting net words");
  await openChapter(page, "Harbour");
  await write(page, " one two three four five six seven eight nine ten");
  await expect(goalLine(page)).toHaveText("10 of 3,000 this week");
  // Inland is eight words.
  await menu(page, "Inland", "Delete");
  await expect(goalLine(page)).toHaveText("2 of 3,000 this week");
  await page.locator(".binder-toast").getByText("Undo").click();
  await expect(goalLine(page)).toHaveText("10 of 3,000 this week");
  await dismissToast(page);
});

test("two devices add up, and neither counts what the other wrote", async ({ page, browser, baseURL }) => {
  test.setTimeout(180_000);
  const bookId = await binderBook(page, "Together", CHAPTERS);
  await openManuscript(page, "Together");
  await setGoal(page, { day: "500", week: "3000" });
  await save(page);
  await openChapter(page, "Harbour");
  await write(page, " one two three four");
  await expect(goalLine(page)).toHaveText(/^4 of 500 today\s*4 of 3,000 this week$/);
  await leaveAndReturn(page, bookId);

  const state = await page.context().storageState();
  const context = await browser.newContext({ baseURL, storageState: { cookies: state.cookies, origins: [] } });
  const other = await context.newPage();
  await other.goto(`/project/${bookId}`);
  await expect(row(other, "Inland")).toBeVisible({ timeout: 30_000 });
  await openChapter(other, "Harbour");
  await expect(other.locator("#editor-main")).toContainText("three four", { timeout: 30_000 });
  await expect(goalLine(other)).toContainText("4 of 500 today", { timeout: 30_000 });
  await openChapter(other, "Inland");
  await write(other, " five six seven");
  await expect(goalLine(other)).toContainText("7 of 500 today");
  await leaveAndReturn(other, bookId);

  await openChapter(page, "Inland");
  await expect(page.locator("#editor-main")).toContainText("five six seven", { timeout: 30_000 });
  await expect(goalLine(page)).toHaveText(/^7 of 500 today\s*7 of 3,000 this week$/, { timeout: 30_000 });
  await context.close();
});

test("on a phone it is set in the manuscript view and shown in the footer", async ({ page }) => {
  await page.setViewportSize({ width: 375, height: 760 });
  await binderBook(page, "Phone", []);
  await addChapter(page, "Harbour");
  await openManuscript(page, "Phone");
  await setGoal(page, { day: "1000", week: "12000" });
  await save(page);
  await expect(view(page).locator(".mv-goal")).toBeVisible();
  await page.locator("#word-goal").scrollIntoViewIfNeeded();
  await shot(page, "phone-settings");
  const wide = await page.evaluate(() => document.documentElement.scrollWidth);
  expect(wide).toBeLessThanOrEqual(375);

  await openSheet(page);
  await openChapter(page, "Harbour");
  await write(page, "The gulls kept");
  await expect(goalLine(page)).toHaveText(/^3 of 1,000 today\s*3 of 12,000 this week$/);
  await chrome(page);
  await shot(page, "phone-footer");
  for (const part of await page.locator(".editor-word-count, .editor-goal, .goal-part, .save-indicator").all()) {
    const box = await part.boundingBox();
    expect(box && box.x >= 0 && box.x + box.width <= 375).toBeTruthy();
  }
});
