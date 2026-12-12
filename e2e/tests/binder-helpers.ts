import { expect, Locator, Page } from "@playwright/test";
import * as fs from "fs";
import * as path from "path";
import { createBook, importChapters, registerNewUser } from "./helpers";

/** Bring the chrome back if typing collapsed it (the binder is the sidebar). */
export async function chrome(page: Page) {
  const ws = page.locator(".book-workspace");
  if (/is-writing/.test((await ws.getAttribute("class")) ?? "")) {
    await page.keyboard.press("Escape");
    await expect(ws).not.toHaveClass(/is-writing/);
  }
}

/**
 * Shared by the binder specs (phase P, P7c). A binder book is project-backed and named
 * in the binder file (`PLOTWEB_BINDER_BOOKS=@<state>/binder-books`, see
 * `scripts/run-test-server.sh`). These run on a cut-over server only: `npm run
 * test:cutover` flags each book through the projects file, `npm run test:projects`
 * has every book project-backed from birth.
 */

export const NEEDS_CUTOVER = "requires a cut-over server — run `npm run test:cutover` or `npm run test:projects`";

function stateFile(name: string): string {
  const state = fs.readFileSync(path.join(__dirname, "..", ".e2e-state"), "utf8").trim();
  return path.join(state, name);
}

/** Switch the binder on for `bookId` (and make it project-backed, unless every book is). */
export function binderOn(bookId: string) {
  if (!process.env.PLOTWEB_E2E_PROJECTS) fs.appendFileSync(stateFile("projects-books"), `${bookId}\n`);
  fs.appendFileSync(stateFile("binder-books"), `${bookId}\n`);
}

export function binderReset() {
  if (!process.env.PLOTWEB_E2E_PROJECTS) fs.rmSync(stateFile("projects-books"), { force: true });
  fs.rmSync(stateFile("binder-books"), { force: true });
}

/** A new user's book holding `chapters`, its binder on, open. */
export async function binderBook(
  page: Page,
  name: string,
  chapters: Array<{ title: string; paragraphs: string[] }>,
): Promise<string> {
  await registerNewUser(page);
  const bookId = await createBook(page, name);
  if (chapters.length) await importChapters(page, bookId, chapters);
  binderOn(bookId);
  await expect
    .poll(async () => (await (await page.request.get(`/api/books/${bookId}`)).json()).binder ?? false, { timeout: 30_000 })
    .toBe(true);
  await page.goto(`/project/${bookId}`);
  await expect(page.locator("#binder")).toBeVisible({ timeout: 30_000 });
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

/** Set the manuscript's level stack from the manuscript view. */
export async function setLevels(page: Page, manuscriptTitle: string, levels: string) {
  await row(page, manuscriptTitle).locator(".brow").click();
  await expect(page.locator("#manuscript-view")).toBeVisible();
  await page.locator("#level-stack-input").fill(levels);
  await page.locator("#manuscript-view").getByRole("button", { name: "Set levels" }).click();
  await expect(page.locator("#level-stack")).toHaveText(levels.split(/\s*[›>,]\s*/).join(" › "));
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
