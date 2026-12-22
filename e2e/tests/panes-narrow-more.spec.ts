import { test, expect, CDPSession, Page } from "@playwright/test";
import { openChapter } from "./helpers";
import { binderBook, chrome, row } from "./binder-helpers";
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
  setWhen,
  shows,
  typeIn,
} from "./panes-helpers";

/**
 * Narrow screens, the second look (phase P, P10f; `docs/phase-p10-panes.md` §22.4): where the
 * keyboard goes as tabs and stops change places, how a press on a stop ends, and what a
 * changing width does to a menu or a drag. The drawings themselves are `panes-narrow.spec.ts`.
 */

test.use({ actionTimeout: 15_000 });

const tabs = (page: Page) => page.locator("#pane-tabs [role=tab]");
const stops = (page: Page) => page.locator("#pane-stops [role=tab]");
/** The stop (or tab) in front. */
const front = (page: Page) => page.locator('[role=tab][aria-selected="true"]');

/** Harbour, Ines and Cliff in three panes, then the window made `width` wide. */
async function three(page: Page, name: string, width: number) {
  const made = await panesProject(page, name, { width: 1280, height: 800 });
  await clickRow(page, "Harbour");
  await clickRow(page, "Ines", "Shift");
  await clickRow(page, "Cliff", "Shift");
  for (const n of [0, 1, 2]) await ready(page, n);
  await page.setViewportSize({ width, height: 800 });
  await chrome(page);
  return made;
}

/** Hold the pointer down on stop `n` for `ms`. */
async function hold(page: Page, n: number, ms: number, button: "left" | "right" | "middle" = "left") {
  const b = (await stops(page).nth(n).boundingBox())!;
  await page.mouse.move(b.x + 20, b.y + 20);
  await page.mouse.down({ button });
  await page.waitForTimeout(ms);
  await page.mouse.up({ button });
}

/** A finger on stop `n`, as the browser itself sends it. */
async function finger(page: Page, cdp: CDPSession, n: number) {
  const b = (await stops(page).nth(n).boundingBox())!;
  await cdp.send("Input.dispatchTouchEvent", {
    type: "touchStart",
    touchPoints: [{ x: b.x + 30, y: b.y + 26, id: 1 }],
  });
}

async function touchScreen(page: Page) {
  const cdp = await page.context().newCDPSession(page);
  await cdp.send("Emulation.setTouchEmulationEnabled", { enabled: true, maxTouchPoints: 1 });
  return cdp;
}

test("stops: a key that brings another pane to the front takes the keyboard there", async ({ page }) => {
  test.setTimeout(180_000);
  await three(page, "Stop keys", 390);
  await stops(page).nth(0).click();
  await focused(page, 0);
  await editorOf(page, 0).locator("[data-pm-editor]").click();
  await page.keyboard.press("Control+End");
  await page.keyboard.press("Control+Alt+ArrowRight");
  await focused(page, 1);
  await page.keyboard.press("Control+End");
  await page.keyboard.type(" Second.");
  await expect(editorOf(page, 1)).toContainText("Second.");
  await focused(page, 1);
  await expect(editorOf(page, 0)).toHaveText("Harbour text.");
  // Enter on a stop, by a key too.
  await chrome(page);
  await stops(page).nth(1).focus();
  await page.keyboard.press("Home");
  await focused(page, 0);
  await page.keyboard.press("Enter");
  await page.waitForTimeout(200);
  await page.keyboard.press("Control+End");
  await page.keyboard.type(" First.");
  await expect(editorOf(page, 0)).toHaveText("Harbour text. First.");
});

test("on a touch screen a pane left for another never keeps the keyboard", async ({ browser, baseURL }) => {
  test.setTimeout(240_000);
  const context = await browser.newContext({
    baseURL, serviceWorkers: "block", viewport: { width: 1280, height: 800 }, isMobile: true, hasTouch: true,
  });
  const page = await context.newPage();
  page.setDefaultTimeout(15_000);
  await three(page, "Touch keys", 390);
  /** Type with nothing asked of the page first: no pane but the one in front may hear it. */
  const stray = async (at: number) => {
    await page.waitForTimeout(300);
    await page.keyboard.type("ZZZ");
    await page.waitForTimeout(300);
    await focused(page, at);
    for (const el of await page.locator(".pane:not([aria-current=true]) .editor-content[data-surface]").all()) {
      expect(await el.textContent()).not.toContain("ZZZ");
    }
  };
  // A stop tapped.
  await stops(page).nth(0).tap();
  await editorOf(page, 0).locator("[data-pm-editor]").tap();
  await chrome(page);
  await stops(page).nth(1).tap();
  await stray(1);
  // A tab tapped, a tab closed, a split, a preset.
  await page.setViewportSize({ width: 900, height: 800 });
  await editorOf(page, 1).locator("[data-pm-editor]").tap();
  await chrome(page);
  await tabs(page).nth(2).tap();
  await stray(2);
  await editorOf(page, 2).locator("[data-pm-editor]").tap();
  await chrome(page);
  await page.locator("#pane-tabs .pane-tab-x").nth(2).tap();
  await paneCount(page, 2);
  await focused(page, 1);
  await stray(1);
  await editorOf(page, 1).locator("[data-pm-editor]").tap();
  await chrome(page);
  await pane(page, 1).locator(".ps-split").tap();
  await focused(page, 2);
  await stray(2);
  await tabs(page).nth(0).tap();
  await editorOf(page, 0).locator("[data-pm-editor]").tap();
  await preset(page, "Three columns");
  await stray(0);
  await context.close();
});

test("a touch the browser takes over, or let go beside the stop, closes nothing", async ({ page }) => {
  test.setTimeout(180_000);
  await three(page, "Cancelled", 390);
  await stops(page).nth(0).click();
  await focused(page, 0);
  const cdp = await touchScreen(page);
  await finger(page, cdp, 1);
  await page.waitForTimeout(60);
  await cdp.send("Input.dispatchTouchEvent", { type: "touchCancel", touchPoints: [] });
  await page.waitForTimeout(1000);
  await expect(stops(page)).toHaveCount(3);
  // Let go somewhere else, with no move heard on the way.
  await stops(page).nth(1).evaluate((el) => {
    const r = el.getBoundingClientRect();
    const send = (on: Element, type: string, x: number, y: number) =>
      on.dispatchEvent(new PointerEvent(type, {
        bubbles: true, cancelable: true, composed: true, isPrimary: true, pointerId: 71, pointerType: "touch",
        button: 0, buttons: type === "pointerup" ? 0 : 1, clientX: x, clientY: y,
      }));
    send(el, "pointerdown", r.x + 20, r.y + 20);
    send(document.body, "pointerup", 100, 300);
  });
  await page.waitForTimeout(1000);
  await expect(stops(page)).toHaveCount(3);
  // And one held is still a long press, whose pane in front stays there.
  await finger(page, cdp, 1);
  await expect(stops(page)).toHaveText(["Harbour", "Cliff"]);
  await cdp.send("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
  await expect(front(page)).toHaveText("Harbour");
  await focused(page, 0);
});

test("a long press on another stop closes it and goes back to the pane in front", async ({ page }) => {
  test.setTimeout(180_000);
  await three(page, "Long press", 390);
  await stops(page).nth(0).click();
  await focused(page, 0);
  await hold(page, 2, 800);
  await expect(stops(page)).toHaveText(["Harbour", "Ines"]);
  await expect(front(page)).toHaveText("Harbour");
  // The keyboard with it, where there is one.
  await page.waitForTimeout(300);
  await page.keyboard.press("Control+End");
  await page.keyboard.type(" Still here.");
  await expect(editorOf(page, 0)).toHaveText("Harbour text. Still here.");
  // The stop in front, held: its neighbour takes its place, as ever.
  await chrome(page);
  await hold(page, 0, 800);
  await paneCount(page, 1);
  await expect(editorOf(page, 0)).not.toContainText("Harbour");
});

test("a long press among more stops than fit; the other buttons are no long press", async ({ page }) => {
  test.setTimeout(180_000);
  await panesProject(page, "Many", { width: 1440, height: 900 });
  await clickRow(page, "Harbour");
  for (const title of ["Cliff", "Ford", "Ines", "Tomas"]) await clickRow(page, title, "Alt");
  await paneCount(page, 5);
  await page.setViewportSize({ width: 390, height: 800 });
  await chrome(page);
  await stops(page).nth(1).click();
  await focused(page, 1);
  const before = await front(page).textContent();
  await hold(page, 2, 800, "right");
  await hold(page, 2, 800, "middle");
  await expect(stops(page)).toHaveCount(5);
  await hold(page, 2, 800);
  await expect(stops(page)).toHaveCount(4);
  await expect(front(page)).toHaveText(before!);
  await focused(page, 1);
});

test("closing a tab behind the one being written in leaves the keyboard there", async ({ page }) => {
  test.setTimeout(180_000);
  await three(page, "Behind", 900);
  await tabs(page).nth(0).click();
  await focused(page, 0);
  await editorOf(page, 0).locator("[data-pm-editor]").click();
  await page.keyboard.press("Control+End");
  await page.keyboard.type(" one");
  await expect(editorOf(page, 0)).toContainText("one");
  await chrome(page);
  await page.locator("#pane-tabs .pane-tab-x").nth(2).click();
  await expect(tabs(page)).toHaveCount(2);
  await page.waitForTimeout(300);
  await page.keyboard.type(" two");
  await expect(editorOf(page, 0)).toHaveText("Harbour text. one two");
  // From its title field, the title field.
  await chrome(page);
  const title = pane(page, 0).locator(".editor-title-input input");
  await title.click();
  await page.keyboard.press("End");
  await page.locator("#pane-tabs .pane-tab-x").nth(1).click();
  await paneCount(page, 1);
});

// On Linux a middle click pastes the selection into whatever has the keyboard.
test("a middle click on a tab, its × or a stop pastes nothing into the scene", async ({ page }) => {
  test.setTimeout(180_000);
  await three(page, "Middle", 900);
  await tabs(page).nth(0).click();
  await focused(page, 0);
  const select = async () => {
    await chrome(page);
    await pane(page, 0).locator(".editor-title-input input").click({ clickCount: 3 });
    await editorOf(page, 0).locator("[data-pm-editor]").click();
  };
  await select();
  await page.locator("#pane-tabs .pane-tab-x").nth(1).click({ button: "middle" });
  await tabs(page).nth(1).click({ button: "middle" });
  await page.waitForTimeout(500);
  await expect(editorOf(page, 0)).toHaveText("Harbour text.");
  await page.setViewportSize({ width: 390, height: 800 });
  await select();
  await stops(page).nth(1).click({ button: "middle" });
  await page.waitForTimeout(500);
  await expect(editorOf(page, 0)).toHaveText("Harbour text.");
  await expect(stops(page)).toHaveCount(3);
});

for (const width of [390, 900]) {
  test(`a tab or stop pressed with a word half composed stays in front, and the word where it was (${width}px)`, async ({ page }) => {
    test.setTimeout(180_000);
    await three(page, "Composing", width);
    const strip = width === 390 ? stops(page) : tabs(page);
    await strip.nth(0).click();
    await focused(page, 0);
    await editorOf(page, 0).locator("[data-pm-editor]").click();
    await page.keyboard.press("Control+End");
    const cdp = await page.context().newCDPSession(page);
    await cdp.send("Input.imeSetComposition", { text: "かな", selectionStart: 2, selectionEnd: 2 });
    await strip.nth(1).click();
    await page.waitForTimeout(600);
    await focused(page, 1);
    await expect(front(page)).toHaveText("Ines");
    // What the documents hold (the engine keeps the word shown while composing beside it).
    const text = (n: number) => editorOf(page, n).locator("[data-pm-type=paragraph]");
    await expect(text(0)).toHaveText("Harbour text.かな");
    // What is typed next is the pane in front's, and nothing of the word is left over.
    await page.keyboard.type("Next.");
    await expect(text(1)).toHaveText("Next.");
    await expect(text(0)).toHaveText("Harbour text.かな");
    // And back, the caret is where the word ended.
    await chrome(page);
    await strip.nth(0).click();
    await focused(page, 0);
    await page.waitForTimeout(300);
    await page.keyboard.type("!");
    await expect(text(0)).toHaveText("Harbour text.かな!");
  });
}

test("the stops and the messages above them keep clear of the phone's own bar", async ({ page }) => {
  test.setTimeout(180_000);
  await three(page, "Safe area", 390);
  const cdp = await page.context().newCDPSession(page);
  await cdp.send("Emulation.setSafeAreaInsetsOverride" as never, { insets: { bottom: 34, bottomMax: 34 } } as never);
  await editorOf(page, 2).locator("[data-pm-editor]").click();
  await page.keyboard.press("Control+Alt+Shift+ArrowRight");
  await expect(page.locator(".pane-toast")).toBeVisible();
  const bar = (await page.locator("#pane-stops").boundingBox())!;
  const stop = (await stops(page).nth(0).boundingBox())!;
  const toast = (await page.locator(".pane-toast").boundingBox())!;
  const stage = (await page.locator(".pane:visible").boundingBox())!;
  expect(Math.round(bar.y + bar.height)).toBe(800);
  expect(stop.y + stop.height).toBeLessThanOrEqual(800 - 34);
  expect(stop.height).toBeGreaterThanOrEqual(44);
  expect(toast.y + toast.height).toBeLessThanOrEqual(bar.y);
  expect(stage.y + stage.height).toBeLessThanOrEqual(bar.y + 1);
});

test("zoomed in with two fingers, the stops stay", async ({ browser, baseURL }) => {
  test.setTimeout(180_000);
  const context = await browser.newContext({
    baseURL, serviceWorkers: "block", viewport: { width: 1280, height: 800 }, isMobile: true, hasTouch: true,
  });
  const page = await context.newPage();
  page.setDefaultTimeout(15_000);
  await three(page, "Pinched", 390);
  await expect(stops(page)).toHaveCount(3);
  const cdp = await context.newCDPSession(page);
  await cdp.send("Emulation.setPageScaleFactor", { pageScaleFactor: 2 });
  await expect.poll(() => page.evaluate(() => window.visualViewport!.scale)).toBeGreaterThan(1.5);
  await page.waitForTimeout(500);
  await expect(stops(page)).toHaveCount(3);
  await context.close();
});

test("a refused long press says why, and the next click on that stop is heard", async ({ page }) => {
  test.setTimeout(180_000);
  await panesProject(page, "Refused", { width: 1280, height: 800 });
  await clickRow(page, "Harbour");
  await ready(page, 0);
  // This device's store fails from here on: what is typed in Cliff is nowhere else.
  await page.evaluate(() => {
    const no = () => { throw new DOMException("no", "UnknownError"); };
    IDBDatabase.prototype.transaction = no as never;
  });
  await clickRow(page, "Cliff", "Shift");
  await shows(page, 1, "Cliff");
  await typeIn(page, 1, " Nowhere else.");
  await page.setViewportSize({ width: 390, height: 800 });
  await chrome(page);
  await stops(page).nth(0).click();
  await focused(page, 0);
  await hold(page, 1, 800);
  await expect(page.locator(".pane-toast")).toContainText("holds text that could not be saved");
  await expect(stops(page)).toHaveCount(2);
  await focused(page, 0);
  // A click with no press before it (a screen reader's).
  await page.waitForTimeout(400);
  await stops(page).nth(1).evaluate((el) => (el as HTMLElement).click());
  await focused(page, 1);
});

// ── What the new default had not been tried with ─────────────────────────────

test.describe("on a phone", () => {
  test.use({ viewport: { width: 390, height: 800 }, hasTouch: true, isMobile: true });

  test("a scene opened from the timeline's spine goes Back to it", async ({ page }) => {
    test.setTimeout(180_000);
    await binderBook(page, "Phone Road", [
      { title: "Dawn", paragraphs: ["Dawn text."] },
      { title: "Noon", paragraphs: ["Noon text."] },
    ]);
    await openChapter(page, "Dawn");
    await page.locator(".sc-fold").click();
    const sheet = page.locator(".sc-sheet");
    await sheet.locator(".sc-chip[data-field=when] .sc-add").click();
    await page.locator(".sc-picker .sc-when input").fill("1206");
    await page.locator(".sc-picker .sc-when input").press("Enter");
    await sheet.locator(".sc-sheet-head .sc-picker-x").click();
    await expect(sheet).toBeHidden();
    await binderUp(page);
    await page.locator('.ws-tools .tool[data-tip="Timeline"]').click();
    const entry = page.locator("#notes-timeline-spine .spine-scene", { hasText: "Dawn" });
    await entry.tap();
    await expect(page.locator(".editor-title-input input")).toHaveValue("Dawn");
    await paneCount(page, 1);
    await page.locator(".editor-topbar-left button").first().click();
    await expect(entry).toBeVisible();
    await paneCount(page, 1);
  });
});

/** Drag `from` onto the right edge of the only pane. */
async function toTheRight(page: Page, from: { x: number; y: number }) {
  await page.mouse.move(from.x, from.y);
  await page.mouse.down();
  await page.mouse.move(from.x + 6, from.y, { steps: 2 });
  await expect(page.locator("#pane-drops")).toBeAttached();
  const p = (await pane(page, 0).boundingBox())!;
  await page.mouse.move(p.x + p.width * 0.92, p.y + p.height * 0.5, { steps: 8 });
  await expect(page.locator(".pane-drop.is-right")).toHaveCount(1);
  await page.mouse.up();
  await expect(page.locator("#pane-drops")).toHaveCount(0);
}

test("with one pane open, a card and a tick dropped on its edge open beside it", async ({ page }) => {
  test.setTimeout(180_000);
  await panesProject(page, "One pane");
  await clickRow(page, "Harbour");
  await ready(page, 0);
  await setWhen(page, 0, "1206");
  const middle = async (sel: string) => {
    const b = (await page.locator(sel).first().boundingBox())!;
    return { x: b.x + b.width / 2, y: b.y + b.height / 2 };
  };
  // A card of the manuscript view.
  await clickRow(page, "One pane");
  await expect(page.locator("#manuscript-view")).toBeVisible();
  await paneCount(page, 1);
  await toTheRight(page, await middle("#manuscript-view [draggable=true]:has-text('Cliff')"));
  await paneCount(page, 2);
  await shows(page, 1, "Cliff");
  await focused(page, 1);
  // A tick of the timeline.
  await preset(page, "Single");
  await paneCount(page, 1);
  await page.locator('.ws-tools .tool[data-tip="Timeline"]').click();
  await expect(page.locator("#timeline-pane")).toBeVisible();
  await paneCount(page, 1);
  await toTheRight(page, await middle('#timeline-pane .tl-hit-scene[data-title="Harbour"]'));
  await paneCount(page, 2);
  await expect(pane(page, 0).locator("#timeline-pane")).toBeVisible();
  await shows(page, 1, "Harbour");
});

test("across 1000px and 768px with a sigil menu open: the menu still completes, in the same note", async ({ page }) => {
  test.setTimeout(180_000);
  await panesProject(page, "Sigils", { width: 1280, height: 800 });
  await clickRow(page, "Harbour");
  await clickRow(page, "Ines", "Shift");
  await shows(page, 1, "Ines");
  const menu = page.locator(".sigil-menu");
  const choice = menu.locator(".sigil-row").first();
  let had = "";
  for (const width of [900, 390, 900, 1280]) {
    // On a line of its own: the menu opens at the caret.
    await typeIn(page, 1, "So:");
    await page.keyboard.press("Enter");
    await page.keyboard.type("@Cli");
    await expect(choice).toBeVisible();
    await page.setViewportSize({ width, height: 800 });
    await focused(page, 1);
    await expect(pane(page, 1)).toBeVisible();
    // Still open and on the screen, or put away: never left where nothing is.
    await page.waitForTimeout(400);
    if (await choice.isVisible()) {
      const b = (await choice.boundingBox())!;
      expect(b.x).toBeGreaterThanOrEqual(0);
      expect(b.x + b.width).toBeLessThanOrEqual(width);
      await choice.click();
    } else {
      await page.keyboard.type("ff ");
    }
    await expect(choice).toBeHidden();
    await typeIn(page, 1, " on.");
    const now = (await editorOf(page, 1).textContent())!;
    expect(now.length).toBeGreaterThan(had.length);
    had = now;
  }
  await expect(editorOf(page, 0)).toHaveText("Harbour text.");
});

test("across 1000px and 768px in the middle of a drag: it ends cleanly, and nothing is lost", async ({ page }) => {
  test.setTimeout(180_000);
  await panesProject(page, "Mid drag", { width: 1280, height: 800 });
  await clickRow(page, "Harbour");
  await clickRow(page, "Ines", "Shift");
  await shows(page, 1, "Ines");
  for (const width of [900, 390]) {
    await page.setViewportSize({ width: 1280, height: 800 });
    const s = (await row(page, "Cliff").locator(".brow").boundingBox())!;
    await page.mouse.move(s.x + s.width / 2, s.y + s.height / 2);
    await page.mouse.down();
    await page.mouse.move(s.x + s.width / 2 + 6, s.y + s.height / 2, { steps: 2 });
    await expect(page.locator("#pane-drops")).toBeAttached();
    await page.setViewportSize({ width, height: 800 });
    // The targets are drawn for the panes as they are now: only the one in front.
    await expect(page.locator(".pane:visible")).toHaveCount(1);
    const p = (await page.locator(".pane:visible").boundingBox())!;
    await page.mouse.move(p.x + p.width * 0.4, p.y + p.height * 0.4, { steps: 5 });
    await expect(page.locator(".pane-drop.is-here")).toHaveCount(1);
    await page.mouse.up();
    await expect(page.locator("#pane-drops")).toHaveCount(0);
    await shows(page, 1, "Cliff");
    await paneCount(page, 2);
    await page.setViewportSize({ width: 1280, height: 800 });
    await clickRow(page, "Harbour");
    await focused(page, 0);
    await pane(page, 1).locator(".pane-crumb").click();
    await clickRow(page, "Ines");
    await shows(page, 1, "Ines");
  }
});

