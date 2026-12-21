import { test, expect, Page } from "@playwright/test";
import { createNote, serverNotes, unsentLabels } from "./helpers";
import { chrome } from "./binder-helpers";
import {
  clickRow,
  closePane,
  crumbOf,
  editorOf,
  focused,
  oneEditorPerDocument,
  pane,
  paneCount,
  panesProject,
  ready,
  serverText,
  setPov,
  shows,
  storedLayout,
  typeIn,
} from "./panes-helpers";

/**
 * Split panes, stacked (phase P, P10d; `docs/phase-p10-panes.md` §4.2, §4.3, §20): Alt-click
 * and Split down put a pane below, up to three a column; each is drawn at a definite pixel
 * height; a handle between two resizes them; closing one gives its height to the pane above
 * (below for the top one) after its text is written; and a pane under 260px folds.
 */

test.use({ viewport: { width: 1440, height: 1000 }, actionTimeout: 15_000 });

async function noteId(page: Page, bookId: string, title: string): Promise<string> {
  return (await serverNotes(page, bookId, [title])).find((n) => n.title === title)!.id;
}

/** The crumbs' last parts, in reading order. */
async function titles(page: Page): Promise<string[]> {
  return page.locator(".pane .pane-crumb").evaluateAll((els) =>
    els.map((el) => {
      const parts = el.querySelectorAll(".crumb-part");
      return (parts[parts.length - 1]?.textContent ?? "").trim();
    }),
  );
}

/** Where pane `n` is drawn: its slot's box. */
async function box(page: Page, n: number) {
  const b = await page.locator(".pane-slot").nth(n).boundingBox();
  expect(b, `pane ${n} is drawn`).not.toBeNull();
  return b!;
}

test("a 3×3 grid by Alt-click and Shift-click: typed in at the bottom right, a column's middle closed inside its save", async ({ page }) => {
  test.setTimeout(300_000);
  const { bookId, scenes } = await panesProject(page, "Stack");
  for (const title of ["Quay", "Bell", "Salt", "Fog", "Gull"]) await createNote(page, title);

  // Alt-click: a pane below the one the author is in, focused; twice, and the column is full.
  await clickRow(page, "Harbour");
  await ready(page, 0);
  await expect(page.locator(".pane-strip")).toHaveCount(0);
  await clickRow(page, "Ines", "Alt");
  await paneCount(page, 2);
  await shows(page, 1, "Ines");
  await focused(page, 1);
  const [top, low] = [await box(page, 0), await box(page, 1)];
  expect(top.x).toBe(low.x);
  expect(low.y).toBeGreaterThanOrEqual(top.y + top.height - 1);
  await expect(pane(page, 1).locator(".ps-split-down")).toHaveCount(1);
  await clickRow(page, "Tomas", "Alt");
  await paneCount(page, 3);
  await shows(page, 2, "Tomas");
  await expect(page.locator(".ps-split-down"), "a column holds three").toHaveCount(0);
  await expect(page.locator(".ps-split")).toHaveCount(3);

  // Shift-click: a column of its own to the right, and Alt-clicks under it.
  await clickRow(page, "Quay", "Shift");
  await paneCount(page, 4);
  await shows(page, 3, "Quay");
  await clickRow(page, "Cliff", "Alt");
  await clickRow(page, "Bell", "Alt");
  await clickRow(page, "Salt", "Shift");
  await clickRow(page, "Fog", "Alt");
  await clickRow(page, "Ford", "Alt");
  await paneCount(page, 9);
  expect(await titles(page)).toEqual(["Harbour", "Ines", "Tomas", "Quay", "Cliff", "Bell", "Salt", "Fog", "Ford"]);
  await focused(page, 8);
  await expect(page.locator(".ps-split, .ps-split-down")).toHaveCount(0);
  await oneEditorPerDocument(page);

  // Every pane at a definite pixel size, the nine tiling the stage.
  const stage = (await page.locator("#pane-stage").boundingBox())!;
  let area = 0;
  for (let n = 0; n < 9; n++) {
    const style = (await page.locator(".pane-slot").nth(n).getAttribute("style")) ?? "";
    expect(style).toMatch(/height:\d+px/);
    const b = await box(page, n);
    area += b.width * b.height;
  }
  expect(Math.abs(area - stage.width * stage.height)).toBeLessThan(stage.width * 2);

  // A tenth: every pane is in use, so the one the author was in longest ago takes it.
  await clickRow(page, "Gull", "Alt");
  await paneCount(page, 9);
  await expect(page.locator(".pane-toast")).toContainText("All nine panes are in use, so it opened in Harbour\u2019s pane.");
  await shows(page, 0, "Gull");
  await clickRow(page, "Harbour");
  await shows(page, 0, "Harbour");

  // Ctrl+Alt+Up and Down: the pane above, the pane below, the keyboard in its text.
  await pane(page, 8).locator(".pane-crumb").click();
  await focused(page, 8);
  await page.keyboard.press("Control+Alt+ArrowUp");
  await focused(page, 7);
  await page.keyboard.press("Control+Alt+ArrowLeft");
  await focused(page, 4);
  await page.keyboard.press("Control+Alt+ArrowDown");
  await focused(page, 5);
  await page.keyboard.type("Rung.");
  await expect(editorOf(page, 5)).toContainText("Rung.");
  await page.keyboard.press("Control+Alt+ArrowRight");
  await page.keyboard.press("Control+Alt+ArrowDown");
  await focused(page, 8);

  // The bottom right: typed in, and on the server.
  await typeIn(page, 8, " Ninth pane words.");
  await expect
    .poll(() => serverText(page, bookId, "chapters", scenes[2]), { timeout: 30_000 })
    .toContain("Ford text. Ninth pane words.");

  // Typing faded the chrome. Reaching for the strip of a pane low in its column brings it
  // back, as reaching for the top of the window does.
  await expect(pane(page, 7).locator(".pane-strip")).toHaveCSS("opacity", "0");
  const reach = await box(page, 7);
  await page.mouse.move(reach.x + reach.width / 2, reach.y + reach.height / 2);
  await page.mouse.move(reach.x + reach.width / 2, reach.y + 12, { steps: 4 });
  await expect(pane(page, 7).locator(".pane-strip")).toHaveCSS("opacity", "1");

  // The middle of a column, closed straight after typing (inside its 3s): the text is kept,
  // and its height goes to the pane above, which takes the focus.
  const quay = await box(page, 3);
  const cliff = await box(page, 4);
  await typeIn(page, 4, " Closed mid-save.");
  await closePane(page, 4);
  await paneCount(page, 8);
  expect(await titles(page)).toEqual(["Harbour", "Ines", "Tomas", "Quay", "Bell", "Salt", "Fog", "Ford"]);
  await focused(page, 3);
  const grown = await box(page, 3);
  expect(Math.abs(grown.height - (quay.height + cliff.height))).toBeLessThanOrEqual(2);
  await expect
    .poll(() => serverText(page, bookId, "chapters", scenes[1]), { timeout: 30_000 })
    .toContain("Cliff text. Closed mid-save.");

  // A note in a column's middle, closed inside its 800ms: kept too.
  const fog = await noteId(page, bookId, "Fog");
  await typeIn(page, 6, "Fog on the water.");
  await closePane(page, 6);
  await paneCount(page, 7);
  await expect.poll(() => serverText(page, bookId, "notes", fog), { timeout: 30_000 }).toContain("Fog on the water.");

  // The top of a column: its height goes down.
  await closePane(page, 0);
  await paneCount(page, 6);
  expect(await titles(page)).toEqual(["Ines", "Tomas", "Quay", "Bell", "Salt", "Ford"]);
  await expect.poll(() => unsentLabels(page), { timeout: 30_000 }).toEqual([]);

  // As it was, after a reload.
  await expect
    .poll(async () => (await storedLayout(page, bookId))?.columns?.map((c: { panes: unknown[] }) => c.panes.length), {
      timeout: 5_000,
    })
    .toEqual([2, 2, 2]);
  await page.reload();
  await paneCount(page, 6);
  await shows(page, 5, "Ford");
  expect(await titles(page)).toEqual(["Ines", "Tomas", "Quay", "Bell", "Salt", "Ford"]);
  await expect(editorOf(page, 5)).toContainText("Ninth pane words.");
});

test("a row handle resizes the panes it lies between, never under the minimum", async ({ page }) => {
  test.setTimeout(180_000);
  const { bookId } = await panesProject(page, "Rows");
  await clickRow(page, "Harbour");
  await clickRow(page, "Ines", "Alt");
  await shows(page, 1, "Ines");
  const [top, low] = [await box(page, 0), await box(page, 1)];
  const grip = page.locator(".pane-grip.is-row");
  await expect(grip).toHaveCount(1);
  const g = (await grip.boundingBox())!;
  expect(Math.abs(g.y + g.height / 2 - (top.y + top.height))).toBeLessThanOrEqual(2);

  // Dragged up 150px: the top one is 150px lower, the one below as much taller.
  await page.mouse.move(g.x + g.width / 2, g.y + 3);
  await page.mouse.down();
  await page.mouse.move(g.x + g.width / 2, g.y + 3 - 150, { steps: 6 });
  await page.mouse.up();
  await expect.poll(async () => Math.round((await box(page, 0)).height)).toBe(Math.round(top.height - 150));
  expect(Math.round((await box(page, 1)).height)).toBe(Math.round(low.height + 150));
  // (Two presses within 400ms are a double click: equal heights.)
  await page.waitForTimeout(500);

  // Far past the top: held at 120px.
  const g2 = (await grip.boundingBox())!;
  await page.mouse.move(g2.x + 20, g2.y + 3);
  await page.mouse.down();
  await page.mouse.move(g2.x + 20, 5, { steps: 6 });
  await page.mouse.up();
  await expect.poll(async () => Math.round((await box(page, 0)).height)).toBe(120);

  // The keyboard moves it by 32px.
  await grip.focus();
  await page.keyboard.press("ArrowDown");
  await expect.poll(async () => Math.round((await box(page, 0)).height)).toBe(152);

  // Kept, as shares, after a reload.
  await expect.poll(async () => (await storedLayout(page, bookId))?.columns?.[0]?.panes?.[0]?.h, { timeout: 5_000 }).toBeLessThan(0.25);
  await page.reload();
  await shows(page, 1, "Ines");
  await expect.poll(async () => Math.round((await box(page, 0)).height)).toBe(152);

  // A drag let go outside the window: its release may never be heard here, and the first
  // move with no button held ends it. A release heard anywhere in the window ends it too.
  const drag = page.locator(".pane-drag");
  const g3 = (await grip.boundingBox())!;
  await page.mouse.move(g3.x + 20, g3.y + 3);
  await page.mouse.down();
  await page.mouse.move(g3.x + 20, g3.y + 43, { steps: 4 });
  await expect(drag).toHaveCount(1);
  await page.evaluate(() => window.dispatchEvent(new MouseEvent("mousemove", { clientX: 5, clientY: 5, buttons: 0 })));
  await expect(drag).toHaveCount(0);
  await page.mouse.up();
  await page.waitForTimeout(500);
  const g4 = (await grip.boundingBox())!;
  await page.mouse.move(g4.x + 20, g4.y + 3);
  await page.mouse.down();
  await page.mouse.move(g4.x + 20, g4.y + 23, { steps: 4 });
  await expect(drag).toHaveCount(1);
  await page.evaluate(() => window.dispatchEvent(new MouseEvent("mouseup", { clientX: 5, clientY: 5 })));
  await expect(drag).toHaveCount(0);
  const held = Math.round((await box(page, 0)).height);
  await page.mouse.move(g4.x + 20, g4.y + 200, { steps: 4 });
  expect(Math.round((await box(page, 0)).height), "a move after the drag ended moves nothing").toBe(held);
  await page.mouse.up();
});

test("a short pane folds: its card one line, its toolbar only while focused, its strip 28px", async ({ page }) => {
  test.setTimeout(180_000);
  await panesProject(page, "Fold", { height: 760 });
  await clickRow(page, "Cliff");
  await ready(page, 0);
  await setPov(page, 0, "Ines");
  // Below it the note, then an empty pane under Cliff: Cliff is a quarter of the column.
  await clickRow(page, "Tomas", "Alt");
  await shows(page, 1, "Tomas");
  await crumbOf(page, 0).click();
  await focused(page, 0);
  await pane(page, 0).locator(".ps-split-down").click();
  await paneCount(page, 3);
  await focused(page, 1);
  expect(await titles(page)).toEqual(["Cliff", "Empty", "Tomas"]);

  const cliff = pane(page, 0);
  expect((await box(page, 0)).height).toBeLessThan(260);
  await expect(cliff).toHaveClass(/\bis-short\b/);
  await expect(pane(page, 2)).not.toHaveClass(/\bis-short\b/);
  // The strip: one 28px line.
  expect(Math.round((await cliff.locator(".pane-strip").boundingBox())!.height)).toBe(28);
  // The card: its one line, which says what the card holds; the full card is not drawn.
  await expect(cliff.locator("#scene-card .sc-full")).toBeHidden();
  const fold = cliff.locator("#scene-card-fold");
  await expect(fold).toBeVisible();
  await expect(fold).toContainText("Ines");
  // Not focused: no toolbar, not even its room (a pane beside keeps that). Focused: its toolbar.
  const toolbar = cliff.locator(".toolbar").first();
  expect(await toolbar.evaluate((el) => getComputedStyle(el).display)).toBe("none");
  await chrome(page);
  await crumbOf(page, 0).click();
  await focused(page, 0);
  await expect(toolbar).toBeVisible();
  // Its text can still be typed in.
  await typeIn(page, 0, " Folded.");

  // Pressed, the card opens over the page, and closes again.
  await fold.click();
  const sheet = cliff.locator("#scene-card-sheet");
  await expect(sheet).toBeVisible();
  await expect(sheet.locator(".sc-chip[data-field=pov]")).toContainText("Ines");
  await sheet.locator(".sc-picker-x").click();
  await expect(sheet).toBeHidden();

  // Open, a synopsis half typed, and the window made taller: short no more, the pane draws
  // the whole card, so the dialog closes and keeps what was typed. Made low again, it does
  // not come back unasked.
  await fold.click();
  await expect(sheet).toBeVisible();
  await sheet.locator(".sc-syn").click();
  await expect(sheet.locator(".sc-syn-input")).toBeFocused();
  await page.keyboard.type("Two stones missing.");
  await page.setViewportSize({ width: 1440, height: 1300 });
  await expect(cliff).not.toHaveClass(/\bis-short\b/);
  await expect(sheet).not.toHaveClass(/\bis-open\b/);
  await expect(cliff.locator("#scene-card .sc-full .sc-syn")).toHaveText("Two stones missing.");
  await page.setViewportSize({ width: 1440, height: 760 });
  await expect(cliff).toHaveClass(/\bis-short\b/);
  await expect(sheet).not.toHaveClass(/\bis-open\b/);
  await expect(sheet).toBeHidden();

  // The empty pane below it closed, its height back: the whole card again, the strip as
  // tall as the others'.
  await closePane(page, 1);
  await paneCount(page, 2);
  await expect(cliff).not.toHaveClass(/\bis-short\b/);
  await expect(cliff.locator("#scene-card .sc-full")).toBeVisible();
  await expect(fold).toBeHidden();
  expect(Math.round((await cliff.locator(".pane-strip").boundingBox())!.height)).toBe(38);
  await expect(editorOf(page, 0)).toContainText("Folded.");
});
