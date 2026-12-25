import { test, expect, Locator, Page } from "@playwright/test";
import { serverNotes } from "./helpers";
import { chrome, menu, row } from "./binder-helpers";
import {
  binderUp,
  clickRow,
  editorOf,
  focused,
  pane,
  paneCount,
  panesProject,
  preset,
  ready,
  serverText,
  setPov,
  shows,
  storedLayout,
  typeIn,
} from "./panes-helpers";

/**
 * Narrow screens (phase P, P10f; `docs/phase-p10-panes.md` §6, §11, §22). One layout, drawn
 * three ways by the width alone: columns, tabs (769–999px, or where the columns do not fit)
 * and a phone's stops (≤768px). Narrowing a window or turning a tablet flushes, closes and
 * drops nothing; only the drawing changes.
 */

test.use({ actionTimeout: 15_000 });

/** The tab strip's tabs (as tabs) and the phone's stops. */
const tabs = (page: Page) => page.locator("#pane-tabs [role=tab]");
const stops = (page: Page) => page.locator("#pane-stops [role=tab]");

/** The panes drawn now. */
const drawn = (page: Page) => page.locator(".pane:visible");

/** Tab (or stop) `n` of `list` is the selected one, and its pane the one drawn. */
async function selected(list: Locator, page: Page, n: number) {
  await expect(list.nth(n)).toHaveAttribute("aria-selected", "true");
  await expect(page.locator('[role=tab][aria-selected="true"]')).toHaveCount(1);
  await focused(page, n);
  await expect(drawn(page)).toHaveCount(1);
  await expect(pane(page, n)).toBeVisible();
}

/** What the layout stored on this device holds: each pane's id and view, column by column. */
async function shape(page: Page, bookId: string) {
  const l = await storedLayout(page, bookId);
  return (l?.columns ?? []).map((c: { panes: Array<{ id: number; view: unknown }> }) =>
    c.panes.map((p) => JSON.stringify([p.id, p.view])),
  );
}

/** Harbour, Ines and Cliff in three columns at 1280px, Cliff's pane focused. */
async function threeColumns(page: Page, name: string) {
  const made = await panesProject(page, name, { width: 1280, height: 800 });
  await clickRow(page, "Harbour");
  await clickRow(page, "Ines", "Shift");
  await clickRow(page, "Cliff", "Shift");
  for (const n of [0, 1, 2]) await ready(page, n);
  await expect(drawn(page)).toHaveCount(3);
  await expect(page.locator("#pane-tabs, #pane-stops")).toHaveCount(0);
  await expect.poll(async () => (await shape(page, made.bookId)).length).toBe(3);
  return made;
}

test("one layout as columns, tabs and stops: switching keeps unsaved text, a width loses nothing", async ({ page }) => {
  test.setTimeout(240_000);
  const { bookId, scenes } = await threeColumns(page, "Widths");
  const ines = (await serverNotes(page, bookId, ["Ines"])).find((n) => n.title === "Ines")!.id;
  const kept = await shape(page, bookId);

  // 900px: tabs, in reading order, the focused pane's selected; the binder beside them.
  await page.setViewportSize({ width: 900, height: 800 });
  await expect(tabs(page)).toHaveText(["Harbour", "Ines", "Cliff"]);
  await expect(page.locator("#pane-tabs")).toHaveAttribute("role", "tablist");
  await selected(tabs(page), page, 2);
  await expect(page.locator(".book-sidebar")).not.toHaveClass(/is-sheet/);
  await expect(page.locator(".book-sidebar")).toBeVisible();
  await expect(pane(page, 2)).toHaveAttribute("role", "tabpanel");
  // Typed into, and left for another tab at once, inside the scene's 3s save.
  await typeIn(page, 2, " At 900.");
  await chrome(page);
  await tabs(page).nth(0).click();
  await selected(tabs(page), page, 0);
  await tabs(page).nth(2).click();
  await selected(tabs(page), page, 2);
  await expect(editorOf(page, 2)).toContainText("Cliff text. At 900.");
  expect(await shape(page, bookId)).toEqual(kept);

  // 390px, a phone: the same panes as stops along the bottom, the tabs gone.
  await page.setViewportSize({ width: 390, height: 800 });
  await expect(page.locator("#pane-tabs")).toHaveCount(0);
  await expect(stops(page)).toHaveText(["Harbour", "Ines", "Cliff"]);
  await selected(stops(page), page, 2);
  const bar = (await page.locator("#pane-stops").boundingBox())!;
  expect(Math.round(bar.y + bar.height)).toBe(800);
  // A note typed into (a note's editor keeps the chrome), and left for another stop.
  await stops(page).nth(1).click();
  await selected(stops(page), page, 1);
  await typeIn(page, 1, " On a phone.");
  await expect(stops(page)).toHaveCount(3);
  await stops(page).nth(0).click();
  await selected(stops(page), page, 0);
  // A scene: the stops are put away while the author writes, and come back with the chrome.
  await stops(page).nth(2).click();
  await typeIn(page, 2, " At 390.");
  await expect(page.locator("#pane-stops")).toHaveCount(0);
  await chrome(page);
  await expect(stops(page)).toHaveCount(3);
  await stops(page).nth(0).click();
  await selected(stops(page), page, 0);
  expect(await shape(page, bookId)).toEqual(kept);

  // 360px: still the stops.
  await page.setViewportSize({ width: 360, height: 760 });
  await expect(stops(page)).toHaveCount(3);
  await stops(page).nth(1).click();
  await expect(editorOf(page, 1)).toContainText("On a phone.");

  // Wide again: every column back, as it was.
  await page.setViewportSize({ width: 1280, height: 800 });
  await expect(drawn(page)).toHaveCount(3);
  await expect(page.locator("#pane-tabs, #pane-stops")).toHaveCount(0);
  expect(await shape(page, bookId)).toEqual(kept);
  await expect.poll(() => serverText(page, bookId, "chapters", scenes[1]), { timeout: 30_000 }).toContain("Cliff text. At 900. At 390.");
  await expect.poll(() => serverText(page, bookId, "notes", ines), { timeout: 30_000 }).toContain("On a phone.");
});

test("as tabs: a split is the tab after it, the keys move along the strip, Delete and × close", async ({ page }) => {
  test.setTimeout(180_000);
  await panesProject(page, "Tab keys", { width: 900, height: 800 });
  await clickRow(page, "Harbour");
  await ready(page, 0);
  // One pane: no strip.
  await expect(page.locator("#pane-tabs")).toHaveCount(0);
  await clickRow(page, "Ines", "Shift");
  await expect(tabs(page)).toHaveText(["Harbour", "Ines"]);
  await selected(tabs(page), page, 1);

  // A split from the first tab: a tab after it, empty and selected.
  await tabs(page).nth(0).click();
  await selected(tabs(page), page, 0);
  await chrome(page);
  await pane(page, 0).locator(".ps-split").click();
  await expect(tabs(page)).toHaveText(["Harbour", "Empty", "Ines"]);
  await selected(tabs(page), page, 1);
  await paneCount(page, 3);

  // The keys, on the strip (the WAI-ARIA tabs pattern): the keyboard goes with the selection.
  await tabs(page).nth(1).focus();
  await page.keyboard.press("ArrowRight");
  await selected(tabs(page), page, 2);
  await expect(tabs(page).nth(2)).toBeFocused();
  await page.keyboard.press("ArrowRight");
  await selected(tabs(page), page, 0);
  await page.keyboard.press("End");
  await selected(tabs(page), page, 2);
  await page.keyboard.press("Home");
  await selected(tabs(page), page, 0);
  await expect(tabs(page).nth(0)).toBeFocused();
  await expect(tabs(page).nth(0)).toHaveAttribute("tabindex", "0");
  await expect(tabs(page).nth(1)).toHaveAttribute("tabindex", "-1");
  // Enter puts the keyboard in the pane's text.
  await page.keyboard.press("Enter");
  await page.waitForTimeout(200);
  await page.keyboard.press("Control+End");
  await page.keyboard.type(" Keys.");
  await expect(editorOf(page, 0)).toContainText("Harbour text. Keys.");
  // Ctrl+Alt+→ from the text: the next tab.
  await page.keyboard.press("Control+Alt+ArrowRight");
  await selected(tabs(page), page, 1);
  // Delete on the empty tab closes it.
  await chrome(page);
  await tabs(page).nth(1).focus();
  await page.keyboard.press("Delete");
  await expect(tabs(page)).toHaveText(["Harbour", "Ines"]);
  // The × on a tab.
  await page.locator("#pane-tabs .pane-tab-x").nth(1).click();
  await paneCount(page, 1);
  await expect(page.locator("#pane-tabs")).toHaveCount(0);
  await expect(editorOf(page, 0)).toContainText("Harbour text. Keys.");
});

test("as tabs: a follow pane is retargeted while its tab is hidden; presets and drops make tabs", async ({ page }) => {
  test.setTimeout(240_000);
  await panesProject(page, "Tab follow", { width: 1280, height: 800 });
  await clickRow(page, "Harbour");
  await setPov(page, 0, "Ines");
  await clickRow(page, "Cliff");
  await setPov(page, 0, "Tomas");
  await clickRow(page, "Harbour");
  await ready(page, 0);
  // Side by side: a POV follow pane, showing Ines.
  await preset(page, "Side by side");
  await expect(pane(page, 1).locator(".pane-badge.is-follow")).toContainText("Following POV of Harbour");

  await page.setViewportSize({ width: 900, height: 800 });
  await expect(tabs(page)).toHaveText(["Harbour", "Ines"]);
  await expect(tabs(page).nth(1).locator(".pane-tab-follow")).toHaveCount(1);
  await expect(tabs(page).nth(0).locator(".pane-tab-follow")).toHaveCount(0);
  await tabs(page).nth(0).click();
  await selected(tabs(page), page, 0);
  // Another scene in the pane in front: the follow pane behind it follows.
  await clickRow(page, "Cliff");
  await shows(page, 0, "Cliff");
  await expect(tabs(page)).toHaveText(["Cliff", "Tomas"]);
  await tabs(page).nth(1).click();
  await shows(page, 1, "Tomas");

  // A preset, as tabs: three places, three tabs.
  await preset(page, "Three columns");
  await expect(tabs(page)).toHaveCount(3);
  // (Stored a moment after it changes.)
  const bookId = page.url().match(/project\/([^/?#]+)/)![1];
  await expect.poll(async () => (await storedLayout(page, bookId))?.columns?.length).toBe(3);

  // A row dropped on the right of the pane in front: a tab after it.
  await preset(page, "Single");
  await expect(page.locator("#pane-tabs")).toHaveCount(0);
  await clickRow(page, "Ford", "Shift");
  await expect(tabs(page)).toHaveCount(2);
  await tabs(page).nth(0).click();
  await binderUp(page);
  const box = (await row(page, "Harbour").locator(".brow").boundingBox())!;
  await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
  await page.mouse.down();
  await page.mouse.move(box.x + box.width / 2 + 6, box.y + box.height / 2, { steps: 2 });
  const front = (await page.locator(".pane:visible").boundingBox())!;
  await page.mouse.move(front.x + front.width * 0.92, front.y + front.height * 0.5, { steps: 8 });
  await expect(page.locator(".pane-drop.is-right")).toHaveCount(1);
  await page.mouse.up();
  await expect(tabs(page)).toHaveCount(3);
  await selected(tabs(page), page, 1);
  await shows(page, 1, "Harbour");
});

test("on a phone: the binder sheet over the stop in front, a POV chip jumps to its stop, a long press closes one", async ({ page }) => {
  test.setTimeout(240_000);
  await panesProject(page, "Phone", { width: 1280, height: 800 });
  await clickRow(page, "Harbour");
  await setPov(page, 0, "Ines");
  await clickRow(page, "Tomas", "Shift");
  await shows(page, 1, "Tomas");

  await page.setViewportSize({ width: 390, height: 800 });
  await expect(stops(page)).toHaveText(["Harbour", "Tomas"]);
  // No split on a phone: the strip offers none, and the keys say why.
  await chrome(page);
  await expect(pane(page, 1).locator(".ps-split, .ps-split-down")).toHaveCount(0);
  await editorOf(page, 1).locator("[data-pm-editor]").click();
  await page.keyboard.press("Control+Alt+Shift+ArrowRight");
  await expect(page.locator(".pane-toast")).toContainText("opens beside");
  // Its message sits above the stops, never over one (found covering the stop it named).
  const toast = (await page.locator(".pane-toast").boundingBox())!;
  const bar = (await page.locator("#pane-stops").boundingBox())!;
  expect(toast.y + toast.height).toBeLessThanOrEqual(bar.y);
  await paneCount(page, 2);

  // The binder, the bottom sheet over the stop in front (Tomas); a row opens there.
  await stops(page).nth(0).click();
  await selected(stops(page), page, 0);
  await binderUp(page);
  const sheet = page.locator(".book-sidebar");
  await expect(sheet).not.toHaveClass(/is-sheet/);
  const sb = (await sheet.boundingBox())!;
  expect(Math.round(sb.y + sb.height)).toBe(800);
  expect(Math.round(sb.width)).toBe(390);
  await expect(pane(page, 0)).toBeVisible();
  await row(page, "Cliff").locator(".brow").click();
  await expect(sheet).not.toHaveClass(/\bopen\b/);
  await shows(page, 0, "Cliff");
  await expect(stops(page)).toHaveText(["Cliff", "Tomas"]);
  await binderUp(page);
  await row(page, "Harbour").locator(".brow").click();
  await shows(page, 0, "Harbour");

  // The scene's POV chip, from its card's sheet: Ines in a stop of her own, beside.
  const front = pane(page, 0);
  await front.locator(".sc-fold").click();
  await front.locator(".sc-sheet .sc-chip[data-field=pov] [role=button]").first().click();
  // Beside: the stop after the one it was opened from.
  await expect(stops(page)).toHaveText(["Harbour", "Ines", "Tomas"]);
  await selected(stops(page), page, 1);
  // Again from Harbour's stop: it jumps to the stop that has her, and makes none.
  await stops(page).nth(0).click();
  await selected(stops(page), page, 0);
  await front.locator(".sc-fold").click();
  await front.locator(".sc-sheet .sc-chip[data-field=pov] [role=button]").first().click();
  await selected(stops(page), page, 1);
  await expect(stops(page)).toHaveCount(3);
  // And a row's Open beside, on what a stop shows: that stop.
  await stops(page).nth(0).click();
  await binderUp(page);
  await menu(page, "Tomas", "Open beside");
  await selected(stops(page), page, 2);
  await expect(stops(page)).toHaveCount(3);

  // A long press closes a stop; a tap only selects. The pointer was last on another stop,
  // and the finger lands with no move first, then trembles: the leave of that other stop
  // comes after the press, and must not call it off (found on the desktop, by hand).
  const harbour = (await stops(page).nth(0).boundingBox())!;
  await page.mouse.move(harbour.x + harbour.width / 2, harbour.y + harbour.height / 2);
  const finger = (type: string, dx = 0) =>
    stops(page).nth(2).evaluate(
      (el, [type, dx]) => {
        const r = el.getBoundingClientRect();
        el.dispatchEvent(
          new PointerEvent(type as string, {
            bubbles: true, cancelable: true, composed: true, isPrimary: true,
            pointerId: 71, pointerType: "touch", button: type === "pointermove" ? -1 : 0,
            buttons: type === "pointerup" ? 0 : 1,
            clientX: r.x + r.width / 2 + (dx as number), clientY: r.y + r.height / 2,
          }),
        );
      },
      [type, dx] as [string, number],
    );
  await finger("pointerdown");
  await finger("pointermove", 2);
  await expect(stops(page)).toHaveText(["Harbour", "Ines"]);
  // The finger lifts where the stop was: nothing more.
  await page.evaluate(() =>
    document.body.dispatchEvent(
      new PointerEvent("pointerup", { bubbles: true, isPrimary: true, pointerId: 71, pointerType: "touch", clientX: 5, clientY: 300 }),
    ),
  );
  await paneCount(page, 2);
  await stops(page).nth(1).click();
  await selected(stops(page), page, 1);
  await expect(stops(page)).toHaveCount(2);
});

test("more than four stops scroll sideways, and the one in front is in view", async ({ page }) => {
  test.setTimeout(180_000);
  await panesProject(page, "Many stops", { width: 1440, height: 900 });
  await clickRow(page, "Harbour");
  for (const title of ["Cliff", "Ford", "Ines", "Tomas"]) await clickRow(page, title, "Alt");
  await paneCount(page, 5);
  await page.setViewportSize({ width: 390, height: 800 });
  await expect(stops(page)).toHaveCount(5);
  const bar = page.locator("#pane-stops");
  const widths = await bar.evaluate((el) => [el.scrollWidth, el.clientWidth]);
  expect(widths[0]).toBeGreaterThan(widths[1]);
  // Four to a screen.
  const one = (await stops(page).nth(0).boundingBox())!;
  expect(Math.round(one.width)).toBeLessThanOrEqual(Math.ceil(390 / 4));
  await bar.evaluate((el) => (el.scrollLeft = 0));
  await stops(page).nth(0).click();
  await selected(stops(page), page, 0);
  await stops(page).nth(4).focus();
  await page.keyboard.press("Home");
  await selected(stops(page), page, 0);
  await expect(stops(page).nth(0)).toBeFocused();
  await page.keyboard.press("ArrowLeft");
  await selected(stops(page), page, 4);
  const last = (await stops(page).nth(4).boundingBox())!;
  expect(last.x + last.width).toBeLessThanOrEqual(391);
});
