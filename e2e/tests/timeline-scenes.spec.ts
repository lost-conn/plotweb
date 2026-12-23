import { test, expect, Page } from "@playwright/test";
import { onePane } from "./panes-helpers";
import { createNote, openChapter, openTimeline } from "./helpers";
import { binderBook, menu } from "./binder-helpers";

/**
 * Phase P, P8c: scenes on the timeline (`docs/phase-p8-scene-card.md` §3, decisions 5 and
 * 8). A row per manuscript between the events and the entities, a tick per dated scene;
 * excluded and cut scenes behind a switch in the View menu; a tick opens its scene and Back
 * returns to the timeline. A cut scene is never a note there. An undated scene waits in the
 * tray, and dragging it onto the line dates its card.
 */

const BOOK = [
  { title: "Dawn", paragraphs: ["Ines counted the marker stones twice."] },
  { title: "Noon", paragraphs: ["The flats shimmered."] },
  { title: "Dusk", paragraphs: ["An alternate ending."] },
  { title: "Night", paragraphs: ["A scene that did not make it."] },
];

const chip = (page: Page, field: string) => page.locator(`.scene-card .sc-full .sc-chip[data-field=${field}]`);

/** Date the open scene from its card's *When*. */
async function date(page: Page, when: string) {
  await chip(page, "when").locator(".sc-add").click();
  const input = page.locator(".sc-picker .sc-when input");
  await input.fill(when);
  await input.press("Enter");
  await expect(page.locator(".sc-picker")).toBeHidden();
  await expect(chip(page, "when")).toContainText(when);
}

/** On a phone the card folds to a line: date the scene from its sheet. */
async function dateOnPhone(page: Page, when: string) {
  await page.locator(".sc-fold").click();
  const sheet = page.locator(".sc-sheet");
  await expect(sheet).toBeVisible();
  await sheet.locator(".sc-chip[data-field=when] .sc-add").click();
  const input = page.locator(".sc-picker .sc-when input");
  await input.fill(when);
  await input.press("Enter");
  await expect(page.locator(".sc-picker")).toBeHidden();
  await expect(sheet.locator(".sc-chip[data-field=when]")).toContainText(when);
  await sheet.locator(".sc-sheet-head .sc-picker-x").click();
  await expect(sheet).toBeHidden();
}

/** Whether excluded and cut scenes show; `flip` presses the switch first. */
async function unread(page: Page, flip: boolean, says: "true" | "false") {
  await page.locator("#tl-view-button").click();
  const toggle = page.locator("#tl-unread");
  if (flip) await toggle.click();
  await expect(toggle).toHaveAttribute("aria-checked", says);
  if (says === "false") await expect(toggle).toContainText("2 hidden");
  await page.keyboard.press("Escape");
  await expect(page.locator(".tl-pop")).toHaveCount(0);
}

const tick = (page: Page, title: string) => page.locator(`#timeline-pane .tl-hit-scene[data-title="${title}"]`);

test("date a scene from its card, see its tick, open it, and come back", async ({ page }) => {
  test.setTimeout(240_000);
  // The one-pane page's Back (with split panes on, a scene opens beside: panes-once.spec.ts).
  await onePane(page);
  await binderBook(page, "The Salt Road", BOOK);
  await openChapter(page, "Dawn");
  await date(page, "1206");
  await openChapter(page, "Noon");
  await date(page, "1208");
  await openChapter(page, "Dusk");
  await date(page, "1209");
  await openChapter(page, "Night");
  await date(page, "1207");
  await menu(page, "Dusk", "Exclude");
  await menu(page, "Night", "Cut to notes");

  // A book with dated scenes and no notes still has a timeline.
  await openTimeline(page);
  await expect(page.locator("#timeline-pane .notes-empty")).toHaveCount(0);
  await expect(page.locator("#tl-head-manuscripts")).toContainText("Manuscript");
  await expect(page.locator("#timeline-pane .tl-ms-name")).toHaveText(["The Salt Road"]);
  await expect(tick(page, "Dawn")).toHaveAttribute("role", "button");
  await expect(tick(page, "Dawn")).toHaveAttribute("aria-label", /Open scene: Dawn.*1206/);
  await expect(tick(page, "Noon")).toBeAttached();
  // Excluded and cut: hidden until asked for, and the count says so.
  await expect(tick(page, "Dusk")).toHaveCount(0);
  await expect(tick(page, "Night")).toHaveCount(0);
  await expect(page.locator("#tl-head-manuscripts .tl-status")).toHaveText("2 scenes");
  // The cut scene sits in the notes tree, but is not an event.
  await expect(page.locator("#timeline-pane .tl-event")).toHaveCount(0);

  await unread(page, false, "false");
  await unread(page, true, "true");
  await expect(tick(page, "Dusk")).toHaveAttribute("aria-label", /excluded/);
  await expect(tick(page, "Night")).toHaveAttribute("aria-label", /cut/);
  await expect(page.locator("#timeline-pane .tl-ms-name")).toHaveText(["The Salt Road"]);
  await expect(page.locator("#timeline-pane .tl-name.is-cut")).toHaveText("Cut");
  await expect(page.locator("#timeline-pane .tl-hit-scene.is-excluded")).toHaveCount(1);
  await expect(page.locator("#timeline-pane .tl-hit-scene.is-cut")).toHaveCount(1);
  await unread(page, true, "false");
  await expect(tick(page, "Dusk")).toHaveCount(0);

  // Left to right by date: Dawn (1206) before Noon (1208).
  const x = async (t: string) => (await tick(page, t).boundingBox())!.x;
  expect(await x("Dawn")).toBeLessThan(await x("Noon"));

  // A tick opens its scene; the editor's Back returns to the timeline.
  await tick(page, "Noon").click();
  await expect(page.locator(".editor-title-input input")).toHaveValue("Noon");
  await expect(page.locator("#timeline-pane")).toBeHidden();
  await expect(page.locator("#editor-main [data-pm-editor]")).toContainText("The flats shimmered.");
  await page.locator(".editor-topbar-left button").first().click();
  await expect(page.locator("#timeline-pane")).toBeVisible();
  // The open scene's tick is marked, and has the keyboard back.
  await expect(tick(page, "Noon")).toHaveClass(/is-on/);
  await expect(tick(page, "Noon")).toBeFocused();

  // By keyboard.
  await tick(page, "Dawn").focus();
  await page.keyboard.press("Enter");
  await expect(page.locator(".editor-title-input input")).toHaveValue("Dawn");

  // From the card: a dated When opens the timeline at the tick; Back to the scene.
  await chip(page, "when").locator(".sc-val").click();
  await expect(page.locator("#timeline-pane")).toBeVisible();
  await expect(tick(page, "Dawn")).toBeInViewport();
  await expect(tick(page, "Dawn")).toBeFocused();
  const back = page.locator("#timeline-back");
  await expect(back).toHaveText(/Dawn/);
  await back.click();
  await expect(page.locator(".editor-title-input input")).toHaveValue("Dawn");
  await expect(page.locator("#timeline-pane")).toBeHidden();
  // The keyboard is back on the chip it left from.
  await expect(chip(page, "when").locator(".sc-val")).toBeFocused();
  // Its ▾ still edits.
  await chip(page, "when").locator(".sc-edit").click();
  await expect(page.locator(".sc-picker .sc-when input")).toBeFocused();
  await page.keyboard.press("Escape");
  await expect(page.locator(".sc-picker")).toBeHidden();

  // An excluded scene's When: its tick shows only with excluded and cut scenes shown, so the chip
  // turns that on rather than opening a timeline without it.
  await openChapter(page, "Dusk");
  await expect(chip(page, "when").locator(".sc-val")).toHaveAttribute("aria-label", /Show on the timeline/);
  await chip(page, "when").locator(".sc-val").click();
  await expect(page.locator("#timeline-pane")).toBeVisible();
  await expect(tick(page, "Dusk")).toBeInViewport();
  await expect(tick(page, "Dusk")).toBeFocused();
});

test("scenes on one date each keep a tick of their own", async ({ page }) => {
  test.setTimeout(240_000);
  // The one-pane page's Back (with split panes on, a scene opens beside: panes-once.spec.ts).
  await onePane(page);
  await binderBook(page, "Same Day", BOOK.slice(0, 2));
  await openChapter(page, "Dawn");
  await date(page, "1206");
  await openChapter(page, "Noon");
  await date(page, "1206");
  await openTimeline(page);
  await expect(tick(page, "Dawn")).toBeVisible();
  await expect(tick(page, "Noon")).toBeVisible();
  // (Tried again while the page settles.)
  await expect(async () => {
    const [a, b] = [await tick(page, "Dawn").boundingBox(), await tick(page, "Noon").boundingBox()];
    expect(a!.x).toBeCloseTo(b!.x, 0);
    // One above the other: the two targets do not overlap.
    expect(a!.y + a!.height <= b!.y || b!.y + b!.height <= a!.y).toBe(true);
  }).toPass({ timeout: 10_000 });
  // A click on each opens that one.
  for (const title of ["Dawn", "Noon"]) {
    await tick(page, title).click();
    await expect(page.locator(".editor-title-input input")).toHaveValue(title);
    await page.locator(".editor-topbar-left button").first().click();
    await expect(page.locator("#timeline-pane")).toBeVisible();
  }
});

test("a scene's When can name another scene, and is ticked softly after it", async ({ page }) => {
  test.setTimeout(240_000);
  await binderBook(page, "Flood Year", BOOK.slice(0, 2));
  await createNote(page, "Dawn patrol");
  await openChapter(page, "Dawn");
  await date(page, "1206");
  await openChapter(page, "Noon");
  await chip(page, "when").locator(".sc-add").click();
  const input = page.locator(".sc-picker .sc-when input");
  await input.fill("after Dawn");
  await input.press("Enter");
  await expect(chip(page, "when")).toContainText("after Dawn");
  await openTimeline(page);
  // Placed only against a dated scene: a soft tick, after it.
  await expect(tick(page, "Noon")).toBeAttached();
  const x = async (t: string) => (await tick(page, t).boundingBox())!.x;
  expect(await x("Dawn")).toBeLessThanOrEqual(await x("Noon"));
  await expect(page.locator("#timeline-pane .tl-hit-scene.is-fuzzy")).toHaveCount(1);

  // A prefix a note and a scene share is the note's, as it was before scenes could be
  // named: "after Daw" is the note "Dawn patrol", not the scene "Dawn".
  await openChapter(page, "Noon");
  await chip(page, "when").locator(".sc-edit").click();
  const again = page.locator(".sc-picker .sc-when input");
  await again.fill("after Daw");
  await again.press("Enter");
  await expect(page.locator(".sc-picker")).toBeHidden();
  await expect(chip(page, "when")).toContainText("after Dawn patrol");
  // Placed against a note the timeline does not draw: no tick, so its value edits.
  await expect(chip(page, "when").locator(".sc-val")).toHaveAttribute("aria-label", /^Change When/);
});

test("an undated scene is dragged from the tray onto the line, and undone", async ({ page }) => {
  test.setTimeout(240_000);
  await onePane(page);
  await binderBook(page, "Tray Road", BOOK.slice(0, 3));
  await openChapter(page, "Dawn");
  await date(page, "1206");
  await openChapter(page, "Noon");
  await date(page, "1210");
  await openTimeline(page);
  const held = page.locator('#tl-rail .tl-held[data-title="Dusk"]');
  await expect(held).toContainText("scene, no date");
  await expect(tick(page, "Dusk")).toHaveCount(0);

  const from = (await held.boundingBox())!;
  const a = (await tick(page, "Dawn").boundingBox())!;
  const b = (await tick(page, "Noon").boundingBox())!;
  const drop = async () => {
    await page.mouse.move(from.x + 20, from.y + 10);
    await page.mouse.down();
    await page.mouse.move(from.x + 30, from.y, { steps: 3 });
    await page.mouse.move((a.x + b.x) / 2 + 9, a.y + 10, { steps: 8 });
    await expect(page.locator(".note-drag-ghost")).toHaveText(/^Dusk \u00b7 1208/);
    await page.mouse.up();
    await expect(tick(page, "Dusk")).toBeVisible();
    await expect(page.locator("#tl-rail")).toHaveCount(0);
  };
  await drop();
  await page.locator(".binder-toast-undo").click();
  await expect(held).toBeVisible();
  await expect(tick(page, "Dusk")).toHaveCount(0);
  await drop();
  // It is the scene's own When, on its card.
  await tick(page, "Dusk").click();
  await expect(page.locator(".editor-title-input input")).toHaveValue("Dusk");
  await expect(chip(page, "when")).toContainText("1208");
});

test.describe("on a phone", () => {
  test.use({ viewport: { width: 390, height: 800 }, hasTouch: true, isMobile: true });

  test("scenes are entries on the spine, in their manuscript's colour, and open", async ({ page }) => {
    test.setTimeout(180_000);
  // The one-pane page's Back (with split panes on, a scene opens beside: panes-once.spec.ts).
  await onePane(page);
    await binderBook(page, "Phone Road", BOOK.slice(0, 2));
    await openChapter(page, "Dawn");
    await dateOnPhone(page, "1206");
    await openTimeline(page);
    const entry = page.locator("#notes-timeline-spine .spine-scene", { hasText: "Dawn" });
    await expect(entry).toBeVisible();
    await expect(entry).toHaveClass(/tone-0/);
    await expect(entry).toHaveAttribute("role", "button");
    await expect(page.locator("#notes-timeline-spine .spine-year")).toHaveText(["1206"]);
    await entry.tap();
    await expect(page.locator(".editor-title-input input")).toHaveValue("Dawn");
    await page.locator(".editor-topbar-left button").first().click();
    await expect(entry).toBeVisible();
  });
});
