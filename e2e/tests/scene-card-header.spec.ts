import { test, expect, Locator, Page } from "@playwright/test";
import { createNote, importChapters, openChapter, openNote } from "./helpers";
import { binderBook } from "./binder-helpers";
import { clickRow, crumbOf, pane, paneCount, panesProject, ready, setPov } from "./panes-helpers";

/**
 * The scene card in the editor's header, beside the title (`scene_card_model::header_place`):
 * what gives way as the pane gets narrower, the synopsis on one line, and a header brought up
 * over the text while something opened from the card is in use.
 */

const TITLE = "The morning the marker stones were counted twice, and what was found under the third of them";
const SYNOPSIS =
  "Ines recounts the stones and finds two missing. She says nothing to Tamsin, who has already seen the Archivist's ledger and knows which two they are, and the tide is coming in over the flats.";

const layout = (page: Page) => page.locator(".editor-layout");
const card = (page: Page) => layout(page).locator(".scene-card");
const full = (page: Page) => card(page).locator(".sc-full");
const chip = (page: Page, field: string) => full(page).locator(`.sc-chip[data-field=${field}]`);
const syn = (page: Page) => full(page).locator(".sc-syn");
const field = (page: Page) => full(page).locator(".sc-syn-input");
const picker = (page: Page) => page.locator(".sc-picker");
const title = (page: Page) => layout(page).locator(".editor-title-input input");
const bar = (page: Page) => layout(page).locator(".header-slot > .bar");
const box = async (at: Locator) => (await at.boundingBox())!;

async function shot(page: Page, name: string) {
  if (process.env.SHOT_DIR) await page.screenshot({ path: `${process.env.SHOT_DIR}/${name}.png` });
}

/** Pick `choice` for `field`, making a note of it if there is none. */
async function pick(page: Page, name: string, choice: string) {
  await chip(page, name).locator(".sc-add").click();
  const search = picker(page).locator(".sc-search input");
  if (await search.count()) await search.fill(choice);
  await picker(page).locator(".sc-opt", { hasText: choice }).first().click();
  await expect(picker(page)).toBeHidden();
}

async function fill(page: Page) {
  await pick(page, "pov", "Ines Varga");
  await pick(page, "setting", "The Salt Flats");
  for (const name of ["Tamsin Holt", "The Archivist", "Old Benno"]) await pick(page, "cast", name);
  await pick(page, "status", "draft");
  await chip(page, "when").locator(".sc-add").click();
  await picker(page).locator(".sc-when input").fill("1206");
  await picker(page).locator(".sc-when input").press("Enter");
  await expect(picker(page)).toBeHidden();
  await syn(page).click();
  await expect(field(page)).toBeFocused();
  await page.keyboard.type(SYNOPSIS);
  await page.keyboard.press("Enter");
  await expect(syn(page)).toHaveText(SYNOPSIS);
}

async function book(page: Page, name = TITLE) {
  const bookId = await binderBook(page, "Header Road", [
    { title: name, paragraphs: Array.from({ length: 30 }, (_, i) => `Line ${i + 1}. ${"The salt ran white to the edge of the sky. ".repeat(6)}`) },
    { title: "Noon", paragraphs: ["The flats shimmered."] },
  ]);
  await openChapter(page, name);
  await expect(card(page)).toBeVisible();
  return bookId;
}

/** How many lines the chips take. */
const lines = (page: Page) =>
  full(page)
    .locator(".sc-chip")
    .evaluateAll((els) => new Set(els.map((e) => Math.round(e.getBoundingClientRect().top / 8))).size);

/** Nothing of the header stands over anything else of it, or out of it. */
async function clear(page: Page) {
  const [b, t, c, toggle] = [
    await box(bar(page)),
    await box(layout(page).locator(".editor-topbar-left")),
    await box(card(page)),
    await box(bar(page).locator(".bar-toggle")),
  ];
  expect(c.x >= t.x + t.width - 1 || c.y >= t.y + t.height - 1, "card and title").toBe(true);
  expect(c.x + c.width, "card and button").toBeLessThanOrEqual(toggle.x + 1);
  expect(t.x + t.width, "title and button").toBeLessThanOrEqual(toggle.x + 1);
  expect(c.y + c.height, "card in the bar").toBeLessThanOrEqual(b.y + b.height + 1);
  expect(toggle.x + toggle.width).toBeLessThanOrEqual(b.x + b.width);
  return { beside: c.x >= t.x + t.width - 1, title: t.width, height: b.height };
}

test("beside the title; as the pane narrows the title gives way, the chips, and then it goes under", async ({ page }) => {
  test.setTimeout(240_000);
  await page.setViewportSize({ width: 1440, height: 900 });
  await book(page);
  const at = async (width: number) => {
    await page.setViewportSize({ width, height: 900 });
    await page.waitForTimeout(300);
    return clear(page);
  };
  // Empty: the chips on one line, + Synopsis under them.
  expect((await at(1920)).beside).toBe(true);
  expect(await lines(page)).toBe(1);
  await shot(page, "card-empty-1920");
  const roomy = await at(1440);
  expect(roomy.beside).toBe(true);
  expect(await lines(page)).toBe(1);
  await shot(page, "card-empty-1440");
  // A cut title ends in "…" and is whole again to edit; the text is what it was.
  await expect(title(page)).toHaveCSS("text-overflow", "ellipsis");
  await title(page).focus();
  await expect(title(page)).toHaveCSS("text-overflow", "clip");
  await expect(title(page)).toHaveValue(TITLE);

  await page.setViewportSize({ width: 1440, height: 900 });
  await fill(page);
  const wide = await at(1920);
  expect(wide.beside).toBe(true);
  expect(await lines(page)).toBeLessThanOrEqual(2);
  await shot(page, "card-full-1920");
  const less = await at(1440);
  expect(less.beside).toBe(true);
  expect(less.title).toBeLessThanOrEqual(wide.title);
  expect(less.title).toBeGreaterThanOrEqual(240);
  expect(await lines(page)).toBeLessThanOrEqual(2);
  await shot(page, "card-full-1440");
  const narrow = await at(1000);
  expect(narrow.beside).toBe(false);
  expect(narrow.title).toBeGreaterThan(400);
  await shot(page, "card-full-1000");
  // The synopsis is one line, however long, until it is pressed.
  const line = await box(syn(page));
  expect(line.height).toBeLessThan(30);
  await expect(syn(page)).toHaveCSS("text-overflow", "ellipsis");
  await at(1440);
  const before = await box(layout(page).locator(".editor-scroll"));
  await syn(page).click();
  await expect(field(page)).toBeFocused();
  await expect(field(page)).toHaveValue(SYNOPSIS);
  // The whole of it is there to read.
  expect(await field(page).evaluate((el) => el.scrollHeight - el.clientHeight)).toBeLessThanOrEqual(2);
  await clear(page);
  await shot(page, "card-synopsis-open-1440");
  await page.keyboard.press("Escape");
  await expect(syn(page)).toHaveText(SYNOPSIS);
  await expect.poll(async () => (await box(layout(page).locator(".editor-scroll"))).height).toBe(before.height);

  // Phone: one line, a sheet.
  await page.setViewportSize({ width: 390, height: 800 });
  const fold = card(page).locator(".sc-fold");
  await expect(fold).toBeVisible();
  await expect(full(page)).toBeHidden();
  await clear(page);
  await shot(page, "card-phone");
  await fold.click();
  const sheet = page.locator(".sc-sheet");
  await expect(sheet).toHaveCSS("position", "fixed");
  await expect(sheet.locator(".sc-syn")).toHaveCSS("white-space", "pre-wrap");
  await expect.poll(async () => (await box(sheet.locator(".sc-syn"))).height).toBeGreaterThan(40);
  await page.waitForTimeout(400);
  await shot(page, "card-phone-sheet");
});

test("a chapter's card is out of the text's way: the header is one bar, and a note's is as it was", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await book(page, "Dawn");
  const { height } = await clear(page);
  expect(height).toBeLessThan(75);
  // The toolbar is right under it.
  const toolbar = await box(layout(page).locator(".toolbar-slot > .bar"));
  expect(toolbar.y - ((await box(bar(page))).y + height)).toBeLessThan(2);
  await createNote(page, "Ines Varga");
  await openNote(page, "Ines Varga");
  await expect(card(page)).toBeHidden();
  const header = page.locator(".header-slot").locator("visible=true").first();
  await expect(header).toBeVisible();
  await expect(header.locator(".scene-card")).toHaveCount(0);
});

test("a header brought up over the text stays while what the card opened is in use, then goes", async ({ page }) => {
  test.setTimeout(180_000);
  await page.setViewportSize({ width: 1440, height: 900 });
  await book(page);
  await createNote(page, "Ines Varga");
  await openChapter(page, TITLE);
  await bar(page).getByRole("button", { name: "Collapse header" }).click();
  await expect(bar(page)).toBeHidden();
  const handle = layout(page).locator(".header-slot .bar-handle");
  const away = () => page.mouse.move(700, 650);

  // By pointer: a picker, the pointer far from the bar.
  await handle.hover();
  await expect(chip(page, "pov")).toBeVisible();
  await shot(page, "card-up");
  await chip(page, "pov").locator(".sc-add").click();
  await expect(picker(page)).toBeVisible();
  await away();
  await page.waitForTimeout(600);
  await expect(bar(page)).toBeVisible();
  await expect(picker(page)).toBeVisible();
  await shot(page, "card-up-picker");
  // The picker is over the bar, whole and pressable.
  await picker(page).locator(".sc-opt", { hasText: "Ines Varga" }).first().click();
  await expect(picker(page)).toBeHidden();
  await expect(chip(page, "pov")).toContainText("Ines Varga");
  // The keyboard is back on the chip: it stays for that, until it is sent away.
  await page.locator("#editor-main [data-pm-editor] p").nth(4).click();
  await away();
  await expect(bar(page)).toBeHidden();

  // The synopsis field holds it by the keyboard; Escape closes the field, not the bar.
  await handle.hover();
  await syn(page).click();
  await expect(field(page)).toBeFocused();
  await away();
  await page.keyboard.type("Half a thought");
  await page.waitForTimeout(600);
  await expect(field(page)).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(field(page)).toHaveCount(0);
  await expect(bar(page)).toBeVisible();
  await expect(syn(page)).toBeFocused();
  await page.keyboard.press("Escape");
  await expect(bar(page)).toBeHidden();

  // By keyboard, through a picker and out of it by Escape: the bar is still there.
  await handle.focus();
  await expect(bar(page)).toBeVisible();
  await chip(page, "status").locator(".sc-add").focus();
  await page.keyboard.press("Enter");
  await expect(picker(page).locator(".sc-opt").first()).toBeFocused();
  await page.keyboard.press("Escape");
  await expect(picker(page)).toBeHidden();
  await page.waitForTimeout(300);
  await expect(bar(page)).toBeVisible();
  await expect(chip(page, "status").locator(".sc-add")).toBeFocused();
  // A second Escape is the bar's.
  await page.keyboard.press("Escape");
  await expect(bar(page)).toBeHidden();
});

test("each pane by its own width; a short one has the card's one line beside the title", async ({ page }) => {
  test.setTimeout(180_000);
  await panesProject(page, "Side Road", { width: 1920, height: 760 });
  await clickRow(page, "Cliff");
  await ready(page, 0);
  await setPov(page, 0, "Ines");
  await clickRow(page, "Harbour", "Shift");
  await ready(page, 1);
  const of = (n: number) => pane(page, n).locator(".editor-layout");
  const place = async (n: number) => {
    const [t, c, b] = [
      await box(of(n).locator(".editor-topbar-left")),
      await box(of(n).locator(".scene-card")),
      await box(of(n).locator(".header-slot .bar-toggle")),
    ];
    expect(c.x + c.width).toBeLessThanOrEqual(b.x + 1);
    return c.y >= t.y + t.height - 1 ? "below" : c.x >= t.x + t.width - 1 ? "beside" : "over";
  };
  await page.waitForTimeout(300);
  await shot(page, "panes-beside");
  expect(await place(0)).toBe("beside");
  expect(await place(1)).toBe("beside");
  // The narrow ones of three have no room for it beside the title.
  await clickRow(page, "Ford", "Shift");
  await ready(page, 2);
  await expect.poll(() => place(2)).toBe("below");
  expect(await place(0)).toBe("beside");
  await shot(page, "panes-three");
  await pane(page, 2).locator(".ps-close").click();
  await pane(page, 1).locator(".ps-close").click();
  await paneCount(page, 1);

  await clickRow(page, "Tomas", "Alt");
  await crumbOf(page, 0).click();
  await pane(page, 0).locator(".ps-split-down").click();
  await paneCount(page, 3);
  await expect(pane(page, 0)).toHaveClass(/\bis-short\b/);
  await expect(of(0).locator(".sc-fold")).toBeVisible();
  await expect(of(0).locator(".sc-fold")).toContainText("Ines");
  await expect.poll(() => place(0)).toBe("beside");
  expect((await box(of(0).locator(".header-slot > .bar"))).height).toBeLessThan(40);
  await shot(page, "pane-short");
  // It opens as the sheet, over everything.
  await of(0).locator(".sc-fold").click();
  await expect(of(0).locator(".sc-sheet")).toBeVisible();
  await page.waitForTimeout(400);
  await shot(page, "pane-short-sheet");
});

test("two columns: the same text stays first as the synopsis opens and closes", async ({ page }) => {
  await page.addInitScript(() => localStorage.setItem("editor/v1/columns", "1"));
  await page.setViewportSize({ width: 1600, height: 900 });
  const bookId = await book(page, "Dawn");
  await importChapters(page, bookId, [
    { title: "Long", paragraphs: Array.from({ length: 60 }, (_, i) => `Line ${i + 1}. ${"The salt ran white to the edge of the sky. ".repeat(8)}`) },
  ]);
  await openChapter(page, "Long");
  const pager = layout(page).locator(".columns-pager");
  await expect(pager).toBeVisible();
  await expect(layout(page).locator("[data-pm-editor]")).toContainText("Line 60.");
  await page.waitForTimeout(300);
  await shot(page, "card-two-columns");
  const first = () =>
    page.evaluate(() => {
      const view = document.querySelector("#editor-main")!.getBoundingClientRect();
      const ps = [...document.querySelectorAll("#editor-main [data-pm-editor] p")];
      return ps.findIndex((p) => [...p.getClientRects()].some((r) => r.right > view.left + 1 && r.left < view.right)) + 1;
    });
  await pager.locator("button, [role=button]").last().click();
  await expect.poll(first).toBeGreaterThan(3);
  const was = await first();
  await syn(page).click();
  await expect(field(page)).toBeFocused();
  await page.waitForTimeout(300);
  expect(Math.abs((await first()) - was)).toBeLessThanOrEqual(1);
  await shot(page, "card-two-columns-synopsis");
  await page.keyboard.press("Escape");
  await page.waitForTimeout(300);
  expect(Math.abs((await first()) - was)).toBeLessThanOrEqual(1);
});
