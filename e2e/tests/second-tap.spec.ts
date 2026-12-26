import { test, expect, Locator, Page } from "@playwright/test";
import { crumbOf, editorOf, pane, panesProject, ready, serverText } from "./panes-helpers";
import { openSheet } from "./helpers";
import { row } from "./binder-helpers";

/**
 * A phone: what a finger does while a scene is still opening. The row, card or entry it
 * tapped is gone by the time it lifts, so the second tap of a double tap, and the mouse
 * press a browser makes up after any tap, land on what took its place: the text (which
 * takes the keyboard, and raises the soft one), its scene card, its toolbar. Neither was
 * meant for that (`src/pages/book/tap_through.rs`).
 *
 * The scene's own requests are held back, so every tap here is made while it loads.
 */
test.use({ hasTouch: true, isMobile: true, viewport: { width: 390, height: 800 }, serviceWorkers: "block" });

const LATE = 1200;

/** Hold every body back by what `late` answers for that request. */
async function hold(page: Page, late: () => number) {
  await page.route(/\/api\/books\/[^/]+\/(chapters|notes)\/[^/]+$|\/sync\/(chapter|note):/, async (route) => {
    await new Promise((done) => setTimeout(done, late()));
    await route.continue().catch(() => {});
  });
}

async function middle(what: Locator) {
  const box = (await what.boundingBox())!;
  return { x: box.x + box.width / 2, y: box.y + Math.min(box.height / 2, 30) };
}

async function tap(page: Page, what: Locator) {
  const at = await middle(what);
  await page.touchscreen.tap(at.x, at.y);
  return at;
}

const rowOf = (page: Page, title: string) => row(page, title).locator(".brow");

/** The binder's sheet up and still. */
async function sheetUp(page: Page) {
  await openSheet(page);
  await page.waitForTimeout(300);
}

const typing = (page: Page) => page.evaluate(() => document.activeElement?.hasAttribute("data-pm-capture") ?? false);

/** Every time the editor was given the keyboard since `watchKeyboard`. */
async function watchKeyboard(page: Page) {
  await page.evaluate(() => {
    const w = window as unknown as { __raised: number };
    w.__raised = 0;
    window.addEventListener("focusin", (e) => {
      if ((e.target as Element).hasAttribute("data-pm-capture")) w.__raised += 1;
    }, true);
  });
}
const raised = (page: Page) => page.evaluate(() => (window as unknown as { __raised: number }).__raised);

for (const [gap, slower] of [[0, 1], [80, 1], [250, 1], [80, 6]]) {
  const how = `${gap} ms apart${slower > 1 ? `, a processor ${slower} times slower` : ""}`;
  test(`a binder row tapped twice opens its scene and nothing else (${how})`, async ({ page }) => {
    test.setTimeout(60_000);
    await panesProject(page, "Twice", { width: 390, height: 800 });
    // The page is then still busy opening the scene as the second tap is made.
    const cdp = await page.context().newCDPSession(page);
    await cdp.send("Emulation.setCPUThrottlingRate", { rate: slower });
    await hold(page, () => LATE);
    await watchKeyboard(page);
    for (const [title, text] of [["Harbour", "Harbour text."], ["Ford", "Ford text."], ["Ines", ""]]) {
      await sheetUp(page);
      const at = await tap(page, rowOf(page, title));
      await page.waitForTimeout(gap);
      await page.touchscreen.tap(at.x, at.y);
      await expect(page.locator(".book-sidebar")).not.toHaveClass(/\bopen\b/);
      await ready(page, 0);
      await expect(editorOf(page, 0)).toContainText(text);
      expect(await raised(page), `${title}: the keyboard`).toBe(0);
      await expect(page.locator(".sc-sheet")).toBeHidden();
    }
    // A tap in the text once it is there is the text's.
    await page.waitForTimeout(500);
    await tap(page, editorOf(page, 0).locator("[data-pm-editor]"));
    expect(await typing(page)).toBe(true);
    await page.keyboard.type("Hers.");
    await expect(editorOf(page, 0)).toContainText("Hers.");
  });
}

test("one tap, or two, on a card does not go through to the text", async ({ page }) => {
  await panesProject(page, "Cards", { width: 390, height: 800 });
  // The scene before is on the page as the card is let go of: its text is what is hit.
  await sheetUp(page);
  await tap(page, rowOf(page, "Harbour"));
  await ready(page, 0);
  await hold(page, () => LATE);
  await watchKeyboard(page);
  for (const taps of [1, 2]) {
    for (const title of ["Harbour", "Cliff", "Ford"]) {
      await sheetUp(page);
      await tap(page, page.locator("#binder .brow").first());
      const card = page.locator("#manuscript-view .mv-card", { hasText: title });
      await expect(card).toBeVisible();
      await page.waitForTimeout(500);
      const at = await tap(page, card);
      if (taps === 2) {
        await page.waitForTimeout(90);
        await page.touchscreen.tap(at.x, at.y);
      }
      await ready(page, 0);
      await expect(editorOf(page, 0)).toContainText(`${title} text.`);
      expect(await raised(page), `${title}, ${taps} tap(s): the keyboard`).toBe(0);
    }
  }
});

test("a card's chip and a timeline entry tapped twice open one thing each", async ({ page }) => {
  await panesProject(page, "Chip", { width: 390, height: 800 });
  await sheetUp(page);
  await tap(page, rowOf(page, "Harbour"));
  await ready(page, 0);
  const sheet = page.locator(".sc-sheet");
  const picker = page.locator(".sc-picker");
  await page.locator(".sc-fold").click();
  await sheet.locator(".sc-chip[data-field=pov] .sc-add").click();
  await picker.locator(".sc-search input").fill("ines");
  await picker.locator(".sc-opt", { hasText: "Ines" }).first().click();
  await expect(picker).toBeHidden();
  await sheet.locator(".sc-chip[data-field=when] .sc-add").click();
  await picker.locator(".sc-when input").fill("1206");
  await picker.locator(".sc-when input").press("Enter");
  await expect(picker).toBeHidden();
  await hold(page, () => LATE);
  await page.waitForTimeout(500);
  await watchKeyboard(page);

  const twice = async (x: number, y: number) => {
    await page.touchscreen.tap(x, y);
    await page.waitForTimeout(80);
    await page.touchscreen.tap(x, y);
  };
  const pov = await middle(sheet.locator(".sc-chip[data-field=pov] .sc-val"));
  await twice(pov.x, pov.y);
  const front = page.locator('.pane[aria-current="true"]');
  await expect(sheet.locator("visible=true")).toHaveCount(0);
  await expect(front.locator(".note-editor-topbar-left")).toContainText("Ines", { timeout: 15_000 });
  await page.waitForTimeout(LATE);
  expect(await raised(page), "the chip: the keyboard").toBe(0);

  await sheetUp(page);
  await tap(page, page.locator("#tool-timeline"));
  const entry = page.locator("#notes-timeline-spine .spine-scene", { hasText: "Harbour" });
  await expect(entry).toBeVisible();
  await page.waitForTimeout(500);
  const at = await middle(entry);
  await twice(at.x, at.y);
  await expect(front.locator(".editor-title-input input")).toHaveValue("Harbour");
  await page.waitForTimeout(LATE);
  expect(await raised(page), "the entry: the keyboard").toBe(0);
  await expect(sheet.locator("visible=true")).toHaveCount(0);
});

test("a tap elsewhere, or a little later, is a tap in the text", async ({ page }) => {
  await panesProject(page, "Meant", { width: 390, height: 800 });
  await hold(page, () => LATE);
  await sheetUp(page);
  const at = await tap(page, rowOf(page, "Harbour"));
  await page.waitForTimeout(60);
  await page.touchscreen.tap(at.x, at.y - 150);
  expect(await typing(page), "elsewhere, at once").toBe(true);
  // The text is not in yet and the caret is: what is typed once it is lands in it.
  await ready(page, 0);
  await page.keyboard.type("Now. ");
  await expect(editorOf(page, 0)).toContainText("Now.");

  await page.keyboard.press("Escape");
  await sheetUp(page);
  const again = await tap(page, rowOf(page, "Ford"));
  await page.waitForTimeout(600);
  await page.touchscreen.tap(again.x, again.y);
  expect(await typing(page), "the same place, later").toBe(true);
});

test("another row while the first loads: the late answer changes nothing", async ({ page }) => {
  const { bookId, scenes } = await panesProject(page, "Other row", { width: 390, height: 800 });
  // Only the first scene is late: its answer comes after the second's.
  let first = true;
  await hold(page, () => (first ? ((first = false), 2500) : 100));
  await sheetUp(page);
  await tap(page, rowOf(page, "Harbour"));
  await page.waitForTimeout(150);
  await sheetUp(page);
  await tap(page, rowOf(page, "Ford"));
  await ready(page, 0);
  await expect(editorOf(page, 0)).toContainText("Ford text.");
  await page.waitForTimeout(500);
  await tap(page, editorOf(page, 0).locator("[data-pm-editor]"));
  await page.keyboard.press("Control+End");
  await page.keyboard.type(" Before.");
  await page.waitForTimeout(2600);
  await page.keyboard.type(" After.");
  await expect(editorOf(page, 0)).toContainText("Ford text. Before. After.");
  await expect.poll(() => serverText(page, bookId, "chapters", scenes[2]), { timeout: 20_000 }).toContain("Ford text. Before. After.");
  expect(await serverText(page, bookId, "chapters", scenes[0])).not.toMatch(/Before|After/);
});

test("stops and Back while a scene loads show the pane and the view asked for", async ({ page }) => {
  const { bookId, scenes } = await panesProject(page, "Stops", { width: 390, height: 800 });
  await sheetUp(page);
  await tap(page, rowOf(page, "Harbour"));
  await ready(page, 0);
  await sheetUp(page);
  await row(page, "Ford").locator(".bmore").tap();
  await hold(page, () => LATE);
  await page.locator("#binder .bmenu .bmi", { hasText: "Open beside" }).tap();
  const stop = (title: string) => page.locator("#pane-stops [role=tab]", { hasText: title });
  await tap(page, stop("Harbour"));
  await expect(pane(page, 0)).toBeVisible();
  await expect(pane(page, 1)).toBeHidden();
  await tap(page, stop("Ford"));
  await tap(page, stop("Ford"));
  await expect(pane(page, 1)).toBeVisible();
  await ready(page, 1);
  await expect(editorOf(page, 1)).toContainText("Ford text.");

  // Cliff in Ford's pane, and Back before Cliff's text is in.
  await sheetUp(page);
  await tap(page, rowOf(page, "Cliff"));
  await expect(crumbOf(page, 1)).toContainText("Cliff");
  await page.waitForTimeout(450);
  const back = await tap(page, pane(page, 1).locator(".ps-back"));
  await page.waitForTimeout(80);
  await page.touchscreen.tap(back.x, back.y);
  await expect(crumbOf(page, 1)).toContainText("Ford");
  await page.waitForTimeout(2 * LATE);
  await ready(page, 1);
  await expect(editorOf(page, 1)).toContainText("Ford text.");
  await tap(page, editorOf(page, 1).locator("[data-pm-editor]"));
  await page.keyboard.press("Control+End");
  await page.keyboard.type(" Kept.");
  await expect.poll(() => serverText(page, bookId, "chapters", scenes[2]), { timeout: 20_000 }).toContain("Ford text. Kept.");
  expect(await serverText(page, bookId, "chapters", scenes[1])).not.toContain("Kept");
});
