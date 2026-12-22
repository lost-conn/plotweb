import { expect, Locator, Page } from "@playwright/test";
import { createNote, importChapters, registerNewUser } from "./helpers";
import { chrome, row } from "./binder-helpers";

/** Shared by the split-pane specs (phase P, P10c; `docs/phase-p10-panes.md` §3, §4, §19). */

/** The per-device "Split panes" switch (`plotweb-web/src/panes_settings.rs`). */
export const SWITCH = "panes/v1/split";

/** Turn split panes on for this browser, before the app reads the switch (on by default
 * since P10f: this says so, for a device that has never been told). Left alone once the
 * page has one, so a spec can turn it off. */
export async function splitPanes(page: Page) {
  await page.addInitScript((key) => {
    if (localStorage.getItem(key) === null) localStorage.setItem(key, "1");
  }, SWITCH);
}

/** Turn split panes off for this browser (on by default since P10f), for a spec of the page
 * as it is with the switch off: one pane, whose Back returns from a scene opened from a note
 * or the timeline to where it was opened from. */
export async function onePane(page: Page) {
  await page.addInitScript((key) => localStorage.setItem(key, "0"), SWITCH);
}

/** Pane `n`, in reading order (0 is the leftmost; a column's panes top to bottom). */
export function pane(page: Page, n: number): Locator {
  return page.locator(".pane").nth(n);
}

/** Pane `n`'s text editor. */
export function editorOf(page: Page, n: number): Locator {
  return pane(page, n).locator(".editor-content[data-surface]");
}

/** Pane `n`'s strip: its path, without the save dot or the badge. */
export function crumbOf(page: Page, n: number): Locator {
  return pane(page, n).locator(".pane-crumb");
}

export async function paneCount(page: Page, n: number) {
  await expect(page.locator(".pane")).toHaveCount(n);
}

/** Pane `n` is the focused one. */
export async function focused(page: Page, n: number) {
  await expect(pane(page, n)).toHaveAttribute("aria-current", "true");
  await expect(page.locator('.pane[aria-current="true"]')).toHaveCount(1);
}

/** Bring the binder up if it is a sheet that is down. */
export async function binderUp(page: Page) {
  await chrome(page);
  const bar = page.locator(".book-sidebar");
  const phone = (page.viewportSize()?.width ?? 1280) <= 768;
  const classes = (await bar.getAttribute("class")) ?? "";
  if ((phone || /\bis-sheet\b/.test(classes)) && !/\bopen\b/.test(classes)) {
    if (phone) await page.locator(".mobile-topbar .rinch-action-icon").first().click();
    else await page.locator("#tools-rail .tool").first().click();
  }
  await expect(bar).toBeVisible();
}

/** Click the binder row titled `title`, `held` with a key (Alt: a pane below, P10d). */
export async function clickRow(page: Page, title: string, held?: "Shift" | "Control" | "Alt") {
  await binderUp(page);
  await row(page, title).locator(".brow").click(held ? { modifiers: [held] } : {});
}

/** Type at the end of pane `n`'s text. */
export async function typeIn(page: Page, n: number, text: string) {
  const at = editorOf(page, n);
  await at.locator("[data-pm-editor]").click();
  await expect(at.locator("[data-pm-readonly]")).toHaveCount(0);
  await page.keyboard.press("Control+End");
  await page.keyboard.type(text);
  await expect(at).toContainText(text.trim());
}

/** Everything typed into `docs` (`chapter:…`, `note:…`) so far is stored on this device. Each
 * key is written on its own, under the document's lock (`doc_lock.rs`), so this waits its
 * turn behind them. An unsent marker says only that the first of them is stored. */
export async function storedHere(page: Page, docs: string[]) {
  await page.evaluate(async (docs) => {
    for (const doc of docs) await navigator.locks.request(`plotweb-store/${doc}`, () => undefined);
  }, docs);
}

/** Pane `n` shows `title`, its text in and ready to be typed in. */
export async function shows(page: Page, n: number, title: string) {
  await expect(crumbOf(page, n).locator(".crumb-part").last()).toHaveText(title, { timeout: 15_000 });
  await ready(page, n);
}

/** Pane `n`'s editor holds its document. */
export async function ready(page: Page, n: number) {
  await expect(editorOf(page, n).locator("[data-pm-editor]")).toBeVisible({ timeout: 15_000 });
  await expect(editorOf(page, n).locator("[data-pm-readonly]")).toHaveCount(0, { timeout: 15_000 });
}

/** Pick `item` in pane `n`'s ⋯ menu. */
export async function paneMenu(page: Page, n: number, item: string) {
  await chrome(page);
  await pane(page, n).locator(".ps-more").click();
  await pane(page, n).locator(".pane-menu-item", { hasText: new RegExp(`^${item}$`) }).click();
}

export async function closePane(page: Page, n: number) {
  await chrome(page);
  await pane(page, n).locator(".ps-close").click();
}

/** Every editor on the page, with the document it holds: no document twice. */
export async function oneEditorPerDocument(page: Page) {
  const held = await page
    .locator(".editor-content[data-surface]")
    .evaluateAll((els) => els.map((el) => [el.getAttribute("data-surface") ?? "", el.getAttribute("data-doc") ?? ""]));
  const docs = held.map(([, doc]) => doc).filter((d) => d !== "");
  expect(new Set(docs).size, `documents held: ${JSON.stringify(held)}`).toBe(docs.length);
  expect(new Set(held.map(([s]) => s)).size, `surfaces: ${JSON.stringify(held)}`).toBe(held.length);
}

/** The pane layout kept on this device for `bookId`. */
export const storedLayout = (page: Page, bookId: string) =>
  page.evaluate((id) => JSON.parse(localStorage.getItem(`plotweb_panes/${id}`) ?? "null"), bookId);

/** A project with split panes on: the scenes Harbour, Cliff and Ford, the notes Ines and Tomas. */
export async function panesProject(page: Page, name: string, opts: { width?: number; height?: number } = {}) {
  await page.setViewportSize({ width: opts.width ?? 1440, height: opts.height ?? 900 });
  await splitPanes(page);
  const who = await registerNewUser(page);
  const made = await page.request.post("/api/books", { data: { title: name, description: "" } });
  expect(made.ok()).toBeTruthy();
  const bookId = (await made.json()).id as string;
  await page.goto(`/project/${bookId}`);
  const scenes = await importChapters(page, bookId, [
    { title: "Harbour", paragraphs: ["Harbour text."] },
    { title: "Cliff", paragraphs: ["Cliff text."] },
    { title: "Ford", paragraphs: ["Ford text."] },
  ]);
  await createNote(page, "Ines");
  await createNote(page, "Tomas");
  return { bookId, scenes, ...who };
}

/** Give the scene in pane `n` this POV (or setting), through its card. */
export async function setPov(page: Page, n: number, note: string, field: "pov" | "setting" = "pov") {
  await chrome(page);
  const chip = pane(page, n).locator(`.scene-card .sc-full .sc-chip[data-field=${field}]`);
  await chip.locator(".sc-add").click();
  const picker = pane(page, n).locator(".sc-picker");
  await expect(picker).toBeVisible();
  await picker.locator(".sc-opt", { hasText: note }).first().click();
  await expect(picker).toBeHidden();
  await expect(chip).toContainText(note);
}

/** Date the scene in pane `n` through its card. */
export async function setWhen(page: Page, n: number, when: string) {
  await chrome(page);
  const chip = pane(page, n).locator(".scene-card .sc-full .sc-chip[data-field=when]");
  await chip.locator(".sc-add").click();
  const input = pane(page, n).locator(".sc-picker .sc-when input");
  await input.fill(when);
  await input.press("Enter");
  await expect(pane(page, n).locator(".sc-picker")).toBeHidden();
  await expect(chip).toContainText(when);
}

/** Open the project with this layout stored for it: a column for each of `panes`, whose ids
 * are 1, 2, 3 in order. */
export async function openWith(
  page: Page,
  bookId: string,
  panes: Array<{ view: unknown; follow?: "pov" | "setting" | "when" }>,
  at: { focus: number; source: number | null },
) {
  // Not from the project itself, which writes its own layout out as it is left.
  await page.goto("/");
  await expect(page).toHaveURL(/\/$/);
  const columns = panes.map((p, i) => ({ w: 1 / panes.length, panes: [{ id: i + 1, h: 1, ...p }] }));
  await page.evaluate(
    ([k, v]) => localStorage.setItem(k, v),
    [`plotweb_panes/${bookId}`, JSON.stringify({ v: 1, ...at, next: panes.length + 1, columns })],
  );
  await page.goto(`/project/${bookId}`);
}

/** The text the server holds for a scene or a note. */
export async function serverText(page: Page, bookId: string, kind: "chapters" | "notes", id: string): Promise<string> {
  return JSON.stringify(await (await page.request.get(`/api/books/${bookId}/${kind}/${id}`)).json());
}

/** The Layout tool (P10e): in the tools strip under the binder, or in the rail where the
 * binder is a sheet. */
export async function layoutTool(page: Page): Promise<Locator> {
  await chrome(page);
  const strip = page.locator("#tool-layout");
  return (await strip.isVisible()) ? strip : page.locator('#tools-rail [aria-label="Layout"]');
}

/** Pick preset `name` from the Layout tool. */
export async function preset(page: Page, name: string) {
  await (await layoutTool(page)).click();
  await page.locator(`#preset-pop .preset[aria-label="Layout: ${name}"]`).click();
  await expect(page.locator("#preset-pop")).toHaveCount(0);
}
