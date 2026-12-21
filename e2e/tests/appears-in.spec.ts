import { test, expect, Page } from "@playwright/test";
import { createNote, openChapter, openNote, serverNotes, unsentLabels } from "./helpers";
import { binderBook, menu, row } from "./binder-helpers";
import { secondManuscript } from "./legacy-device";
import { onePane } from "./panes-helpers";

/**
 * Phase P, P8c: a note's "Appears in" (`docs/phase-p8-scene-card.md` §4.1). Every scene
 * whose card names the note, in every manuscript (binder order), then cut scenes; each
 * says where it is and how the note is in it (POV / setting / with), excluded and cut
 * ones kept and said; the heading counts only the scenes a reader meets. Clicking an
 * entry opens the scene, and Back returns to the note.
 */

const BOOK = [
  { title: "Dawn", paragraphs: ["Ines counted the marker stones twice."] },
  { title: "Noon", paragraphs: ["The flats shimmered."] },
  { title: "Dusk", paragraphs: ["An alternate ending."] },
  { title: "Night", paragraphs: ["A scene that did not make it."] },
];

const chip = (page: Page, field: string) => page.locator(`.scene-card .sc-full .sc-chip[data-field=${field}]`);

async function pick(page: Page, field: string, choice: string) {
  await chip(page, field).locator(".sc-add").click();
  const picker = page.locator(".sc-picker");
  await expect(picker).toBeVisible();
  await picker.locator(".sc-opt", { hasText: choice }).first().click();
  await expect(picker).toBeHidden();
  await expect(chip(page, field).filter({ hasText: choice })).toBeVisible();
}

/** On a phone the card folds to a line: set the POV from its sheet. */
async function pickOnPhone(page: Page, field: string, choice: string) {
  await page.locator(".sc-fold").click();
  const sheet = page.locator(".sc-sheet");
  await expect(sheet).toBeVisible();
  await sheet.locator(`.sc-chip[data-field=${field}] .sc-add`).click();
  const picker = page.locator(".sc-picker");
  await picker.locator(".sc-opt", { hasText: choice }).first().click();
  await expect(picker).toBeHidden();
  await sheet.locator(".sc-sheet-head .sc-picker-x").click();
  await expect(sheet).toBeHidden();
}

const appears = (page: Page) => page.locator("#note-appears");

/** The server's heads for the book's project. */
async function projectHeads(page: Page, bookId: string): Promise<string[]> {
  const heads = await (await page.request.get(`/api/books/${bookId}/sync/heads`)).json();
  return heads[`project:${bookId}`] ?? [];
}

/** Wait until this device has nothing of the project left to send. */
async function settled(page: Page) {
  await expect
    .poll(async () => (await unsentLabels(page)).filter((l) => l.startsWith("project:")), { timeout: 30_000 })
    .toEqual([]);
}

/** Date the open note by typing into its time field (as `notes-calendar.spec.ts`). */
async function setTime(page: Page, text: string, reads: string) {
  await page.locator("[data-facet=when]").click();
  const input = page.locator("#note-time-editor input");
  await expect(input).toBeVisible();
  await input.fill(text);
  await input.press("Enter");
  await expect(page.locator("#note-time-editor")).toBeHidden();
  await expect(page.locator("[data-facet=when]")).toHaveText(reads);
}

/** Date the open scene from its card's *When*. */
async function dateScene(page: Page, when: string) {
  await chip(page, "when").locator(".sc-add").click();
  const input = page.locator(".sc-picker .sc-when input");
  await input.fill(when);
  await input.press("Enter");
  await expect(page.locator(".sc-picker")).toBeHidden();
  await expect(chip(page, "when")).toContainText(when);
}

test("a character in two manuscripts, with an excluded and a cut scene, and the counts", async ({ page }) => {
  test.setTimeout(240_000);
  // The one-pane page's Back (with split panes on, a scene opens beside: panes-once.spec.ts).
  await onePane(page);
  const bookId = await binderBook(page, "The Salt Road", BOOK);
  await createNote(page, "Ines Varga");
  await createNote(page, "Tamsin Holt");

  await openChapter(page, "Dawn");
  await pick(page, "pov", "Ines Varga");
  await openChapter(page, "Noon");
  await pick(page, "cast", "Ines Varga");
  await openChapter(page, "Dusk");
  await pick(page, "pov", "Ines Varga");
  await openChapter(page, "Night");
  await pick(page, "pov", "Ines Varga");
  await menu(page, "Dusk", "Exclude");
  await menu(page, "Night", "Cut to notes");

  // A note no card names has no "Appears in" at all.
  await openNote(page, "Tamsin Holt");
  await expect(appears(page)).toHaveCount(0);

  // Opening the note reads; it writes nothing: nothing of the project left unsent here,
  // and the server's project unmoved, a push debounce and more after it opened.
  await settled(page);
  const before = await projectHeads(page, bookId);
  expect(before.length).toBeGreaterThan(0);
  await openNote(page, "Ines Varga");
  await expect(appears(page)).toBeVisible();
  await expect(appears(page).locator(".note-rail-heading")).toHaveText("Appears in 2 scenes · POV in 1");
  await page.waitForTimeout(3_000);
  expect((await unsentLabels(page)).filter((l) => l.startsWith("project:"))).toEqual([]);
  expect(await projectHeads(page, bookId)).toEqual(before);

  // A second manuscript, made outside the UI (P9 makes them), with Ines as POV.
  const ines = (await serverNotes(page, bookId, ["Ines Varga"])).find((n) => n.title === "Ines Varga")!.id as string;
  await secondManuscript(page, bookId, { id: crypto.randomUUID(), title: "Tidewater" }, { id: crypto.randomUUID(), title: "Low water" }, ines);
  await page.goto(`/project/${bookId}`);
  await expect(row(page, "Dawn")).toBeVisible({ timeout: 30_000 });
  // The server takes it (the push is accepted): two manuscripts.
  await expect
    .poll(async () => ((await (await page.request.get(`/api/books/${bookId}`)).json()).manuscripts ?? []).length, { timeout: 30_000 })
    .toBe(2);

  await openNote(page, "Ines Varga");
  await expect(appears(page).locator(".note-rail-heading")).toHaveText("Appears in 3 scenes · POV in 2");
  // Manuscripts in binder order, then cut scenes; each entry says where and how.
  await expect(appears(page).locator(".note-scenes-ms")).toHaveText(["The Salt Road", "Tidewater", "Not in a manuscript"]);
  const entries = appears(page).locator(".note-scene");
  await expect(entries.locator(".note-rail-label")).toHaveText(["Dawn", "Noon", "Dusk", "Low water", "Night"]);
  await expect(entries.locator(".note-scene-detail")).toHaveText([
    "Chapter 1 · POV",
    "Chapter 2 · with",
    "Chapter · POV · excluded",
    "Chapter 1 · POV",
    "POV · cut",
  ]);
  // Excluded and cut are said in words and dimmed, and every entry is a named button.
  await expect(entries.nth(2)).toHaveClass(/is-unread/);
  await expect(entries.nth(4)).toHaveClass(/is-unread/);
  await expect(entries.nth(0)).toHaveAttribute("role", "button");
  await expect(entries.nth(0)).toHaveAttribute("aria-label", "Open scene Dawn, Chapter 1, POV");
  await expect(entries.nth(2)).toHaveAttribute("aria-label", /excluded/);

  // An entry opens its scene; Back returns to the note, the keyboard on that entry.
  await entries.nth(1).click();
  await expect(page.locator(".editor-title-input input")).toHaveValue("Noon");
  await page.locator(".editor-topbar-left button").first().click();
  await expect(page.locator(".note-editor-topbar-left")).toContainText("Ines Varga");
  await expect(appears(page)).toBeVisible();
  await expect(entries.nth(1)).toBeFocused();

  // By keyboard too: the scene in the other manuscript.
  await appears(page).locator(".note-scene", { hasText: "Low water" }).focus();
  await page.keyboard.press("Enter");
  await expect(page.locator(".editor-title-input input")).toHaveValue("Low water");
  await page.locator(".editor-topbar-left button").first().click();
  await expect(page.locator(".note-editor-topbar-left")).toContainText("Ines Varga");

  // Opened from the binder since, the same scene's Back goes where it always did.
  await entries.nth(0).click();
  await expect(page.locator(".editor-title-input input")).toHaveValue("Dawn");
  await openChapter(page, "Dawn");
  await page.locator(".editor-topbar-left button").first().click();
  await expect(page.locator("#manuscript-view")).toBeVisible();
  await page.waitForTimeout(500);
  await expect(page.locator(".note-editor-topbar-left")).toBeHidden();
});

test("an event lists the scenes during it, by date; a note is placed against notes only", async ({ page }) => {
  test.setTimeout(240_000);
  // The one-pane page's Back (with split panes on, a scene opens beside: panes-once.spec.ts).
  await onePane(page);
  await binderBook(page, "Survey Year", BOOK.slice(0, 3));
  await createNote(page, "Royal Survey");
  await createNote(page, "Rumour");
  await openChapter(page, "Dawn");
  await dateScene(page, "1208");
  await openChapter(page, "Noon");
  await dateScene(page, "1206");
  await openChapter(page, "Dusk");
  await dateScene(page, "1220");

  await openNote(page, "Royal Survey");
  await expect(page.locator("#note-during")).toHaveCount(0);
  await setTime(page, "1205 – 1210", "1205 – 1210");
  const during = page.locator("#note-during");
  await expect(during).toBeVisible();
  await expect(during.locator(".note-rail-heading")).toHaveText("Scenes during this event, by date");
  // Inside the event as the ribbon draws it, earliest first; Dusk (1220) is after it.
  await expect(during.locator(".note-scene .note-rail-label")).toHaveText(["Noon", "Dawn"]);
  await expect(during.locator(".note-scene-detail")).toHaveText(["Chapter 2", "Chapter 1"]);
  await during.locator(".note-scene", { hasText: "Dawn" }).click();
  await expect(page.locator(".editor-title-input input")).toHaveValue("Dawn");
  // Back to a note that is slow to come back: its entry still gets the keyboard once
  // the note is drawn, not the page.
  const slow = "**/api/books/*/notes/*";
  await page.route(slow, async (route) => {
    if (route.request().method() === "GET") await new Promise((r) => setTimeout(r, 600));
    await route.continue();
  });
  await page.locator(".editor-topbar-left button").first().click();
  await expect(page.locator(".note-editor-topbar-left")).toContainText("Royal Survey");
  await expect(during.locator(".note-scene", { hasText: "Dawn" })).toBeFocused();
  await page.unroute(slow);

  // A note's own time names notes only: the ribbon could not draw one placed against a
  // scene, so a scene's title is refused (the scene card's *When* is where it is offered).
  await openNote(page, "Rumour");
  await page.locator("[data-facet=when]").click();
  const input = page.locator("#note-time-editor input");
  await input.fill("after Noon");
  await input.press("Enter");
  await expect(page.locator("#note-time-editor .note-time-preview")).toHaveText("No note is called “Noon”.");
  await expect(page.locator("#note-time-editor")).toBeVisible();
  await page.locator("#note-time-cancel button").click();
  await expect(page.locator("#note-time-editor")).toBeHidden();
  // A note's name still works there.
  await setTime(page, "after Royal Survey", "after Royal Survey");
});

test.describe("on a phone", () => {
  test.use({ viewport: { width: 390, height: 800 }, hasTouch: true, isMobile: true });

  test("the rail sits under the note and its entries open their scenes", async ({ page }) => {
    test.setTimeout(180_000);
    await binderBook(page, "Phone Road", BOOK.slice(0, 2));
    await createNote(page, "Ines Varga");
    await openChapter(page, "Dawn");
    await pickOnPhone(page, "pov", "Ines Varga");
    await openNote(page, "Ines Varga");
    await expect(appears(page).locator(".note-rail-heading")).toHaveText("Appears in 1 scene · POV in 1");
    const body = await page.locator("#note-editor-main").boundingBox();
    const rail = await appears(page).boundingBox();
    expect(rail!.y).toBeGreaterThan(body!.y);
    await appears(page).locator(".note-scene").first().tap();
    await expect(page.locator(".editor-title-input input")).toHaveValue("Dawn");
  });
});
