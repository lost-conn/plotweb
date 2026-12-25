import { expect, Locator, Page } from "@playwright/test";
import { createBook, importChapters, registerNewUser } from "./helpers";

/** Bring the chrome back if typing collapsed it (the binder is the sidebar). */
export async function chrome(page: Page) {
  const ws = page.locator(".book-workspace");
  if (/is-writing/.test((await ws.getAttribute("class")) ?? "")) {
    await page.keyboard.press("Escape");
    await expect(ws).not.toHaveClass(/is-writing/);
  }
}

/** Shared by the binder specs (phase P, P7c). */

/** A new user's book holding `chapters`, its binder on, open. */
export async function binderBook(
  page: Page,
  name: string,
  chapters: Array<{ title: string; paragraphs: string[] }>,
): Promise<string> {
  await registerNewUser(page);
  const bookId = await createBook(page, name);
  if (chapters.length) await importChapters(page, bookId, chapters);
  await page.goto(`/project/${bookId}`);
  await expect(page.locator("#binder")).toBeAttached({ timeout: 30_000 });
  if (chapters.length) await expect(row(page, chapters[chapters.length - 1].title)).toBeVisible({ timeout: 30_000 });
  return bookId;
}

function exact(title: string): RegExp {
  return new RegExp(`^${title.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}$`);
}

/** The binder row (`.brow-wrap`) titled `title`. */
export function row(page: Page, title: string): Locator {
  return page.locator("#binder .brow-wrap").filter({ has: page.locator(".btitle", { hasText: exact(title) }) }).first();
}

/** The binder's sections: 0 manuscript, 1 notes, 2 trash (when open). */
export function area(page: Page, n: 0 | 1 | 2): Locator {
  return page.locator("#binder > .brows").nth(n);
}

export async function titlesIn(page: Page, n: 0 | 1 | 2): Promise<string[]> {
  return (await area(page, n).locator(".btitle").allTextContents()).map((t) => t.trim());
}

export async function numeral(page: Page, title: string): Promise<string> {
  return ((await row(page, title).locator(".bnum").textContent()) ?? "").trim();
}

export function toast(page: Page): Locator {
  return page.locator(".binder-toast");
}

export async function dismissToast(page: Page) {
  if (await toast(page).isVisible()) await toast(page).locator(".binder-toast-x").click();
  await expect(toast(page)).toBeHidden();
}

export type DropOn = { title: string; frac: number } | "notes" | "trash";

async function pointOf(page: Page, on: DropOn): Promise<{ x: number; y: number }> {
  let box;
  let frac = 0.5;
  if (on === "notes") box = await page.locator("#binder > .bsec").nth(1).boundingBox();
  else if (on === "trash") box = await page.locator("#binder-trash").boundingBox();
  else {
    box = await row(page, on.title).locator(".brow").boundingBox();
    frac = on.frac;
  }
  if (!box) throw new Error(`no drop target ${JSON.stringify(on)}`);
  return { x: box.x + box.width / 2, y: box.y + box.height * frac };
}

/** A mouse drag of the row titled `from` onto `on` (rinch's synthetic DnD, as notes-dnd). */
export async function drag(page: Page, from: string, on: DropOn) {
  await chrome(page);
  const s = await row(page, from).locator(".brow").boundingBox();
  if (!s) throw new Error(`no row ${from}`);
  const cx = s.x + s.width / 2;
  const cy = s.y + s.height / 2;
  await page.mouse.move(cx, cy);
  await page.mouse.down();
  await page.mouse.move(cx + 6, cy, { steps: 2 });
  await page.waitForTimeout(50);
  const p = await pointOf(page, on);
  await page.mouse.move(p.x, p.y, { steps: 8 });
  await page.mouse.up();
}

/** Open a row's ⋯ menu and pick `item`. */
export async function menu(page: Page, title: string, item: string | RegExp) {
  await chrome(page);
  await row(page, title).hover();
  await row(page, title).locator(".bmore").click();
  await page.locator("#binder .bmenu .bmi", { hasText: item }).first().click();
}

/** Rename the row being renamed (after a create or "Rename"). */
export async function typeTitle(page: Page, title: string) {
  const input = page.locator("#binder input#chapter-inline-title");
  await expect(input).toBeFocused();
  await input.fill(title);
  await input.press("Enter");
  await expect(row(page, title)).toBeVisible();
}

/** Move `title` into `dest` through Move to…. */
export async function moveTo(page: Page, title: string, dest: string | RegExp) {
  await menu(page, title, "Move to");
  const dialog = page.locator(".binder-moveto");
  await expect(dialog).toBeVisible();
  await dialog.locator(".bdest", { hasText: dest }).first().click();
  await expect(dialog).toBeHidden();
}

/** The manuscript page's Settings on show: its tab, where the pane is too narrow for them to
 * stand beside the cards. */
export async function showSettings(page: Page) {
  await expect(page.locator("#manuscript-view")).toBeVisible();
  const settings = page.locator('#manuscript-view [data-half="settings"]');
  if (!(await settings.isVisible())) await page.locator("#manuscript-view").getByRole("tab", { name: "Settings" }).click();
  await expect(settings).toBeVisible();
}

/** The manuscript page's cards on show, as [`showSettings`]. */
export async function showContent(page: Page) {
  await expect(page.locator("#manuscript-view")).toBeVisible();
  const content = page.locator('#manuscript-view [data-half="content"]');
  if (!(await content.isVisible())) await page.locator("#manuscript-view").getByRole("tab", { name: "Content" }).click();
  await expect(content).toBeVisible();
}

/** Set the manuscript's level stack from the manuscript view, and leave its cards on show. */
export async function setLevels(page: Page, manuscriptTitle: string, levels: string) {
  await row(page, manuscriptTitle).locator(".brow").click();
  await showSettings(page);
  await page.locator("#level-stack-input").fill(levels);
  await page.locator("#manuscript-view").getByRole("button", { name: "Set levels" }).click();
  await expect(page.locator("#level-stack")).toHaveText(levels.split(/\s*[›>,]\s*/).join(" › "));
  await showContent(page);
}

/** Choose where a beta link's reader stops, in the field `id`: a title, or "Whole manuscript". */
export async function stopAt(page: Page, id: string, title: string) {
  const field = page.locator(`#${id}`);
  await field.click();
  const list = page.locator(".link-stop", { has: field });
  await list.getByRole("option").filter({ has: page.locator(".link-stop-title", { hasText: exact(title) }) }).click();
  await expect(list.getByRole("listbox")).toHaveCount(0);
  await expect(field).toHaveText(new RegExp(title === "Whole manuscript" ? title : `^Up to ${title}`));
}

/** The included sections the server serves (reading order). */
export async function serverSections(page: Page, bookId: string): Promise<string[]> {
  const res = await page.request.get(`/api/books/${bookId}/sections`);
  expect(res.ok()).toBeTruthy();
  return ((await res.json()) as { title: string }[]).map((c) => c.title);
}

export async function serverWords(page: Page, bookId: string): Promise<number> {
  return (await (await page.request.get(`/api/books/${bookId}`)).json()).word_count as number;
}
