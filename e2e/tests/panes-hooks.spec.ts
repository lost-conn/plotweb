import { test, expect, Page } from "@playwright/test";
import { serverNotes, unsentLabels } from "./helpers";
import { chrome, menu, row, typeTitle } from "./binder-helpers";
import {
  clickRow,
  closePane,
  crumbOf,
  editorOf,
  pane,
  paneCount,
  paneMenu,
  panesProject,
  ready,
  serverText,
  setPov,
  shows,
  typeIn,
} from "./panes-helpers";

/**
 * A pane outlives what opened it (phase P, P10c; `docs/phase-p10-panes.md` §19.4). What a
 * pane's editor calls back belongs to the page, not to the row, chip or button that was
 * clicked: those are drawn again whenever what they say changes, and everything made in
 * their scope goes with them.
 */

test.use({ serviceWorkers: "block", viewport: { width: 1440, height: 900 }, actionTimeout: 15_000 });

/** Type in pane `n`, and the page hears of it: its save dot says "Unsaved" meanwhile. */
async function heard(page: Page, n: number, text: string) {
  await pane(page, n).evaluate((el) => {
    const dot = el.querySelector(".pane-dot")!;
    const w = window as unknown as { __dots: string[]; __watch?: MutationObserver };
    w.__watch?.disconnect();
    w.__dots = [];
    w.__watch = new MutationObserver(() => w.__dots.push(dot.getAttribute("title") ?? ""));
    w.__watch.observe(dot, { attributes: true });
  });
  await typeIn(page, n, text);
  await expect
    .poll(() => page.evaluate(() => (window as unknown as { __dots: string[] }).__dots), {
      message: `the page hears typing in pane ${n}`,
      timeout: 2_000,
    })
    .toContain("Unsaved");
}

/** Nothing typed in pane `n` still waits for its save. */
const settled = (page: Page, n: number) =>
  expect(pane(page, n).locator(".pane-dot")).toHaveAttribute("title", "Saved", { timeout: 15_000 });

async function rename(page: Page, from: string, to: string) {
  await menu(page, from, "Rename");
  await typeTitle(page, to);
}

test("a scene opened by Shift-click is heard after its own row, and another's, is drawn again", async ({ page }) => {
  test.setTimeout(120_000);
  await panesProject(page, "Rows");
  await clickRow(page, "Harbour");
  await clickRow(page, "Cliff", "Shift");
  await shows(page, 1, "Cliff");
  await heard(page, 1, " One.");
  await settled(page, 1);
  await setPov(page, 1, "Ines");
  await heard(page, 1, " Two.");

  // Opened from Ford's row, showing Cliff's scene by the time Ford's changes.
  await settled(page, 1);
  await closePane(page, 1);
  await paneCount(page, 1);
  await clickRow(page, "Ford", "Shift");
  await shows(page, 1, "Ford");
  await clickRow(page, "Cliff");
  await shows(page, 1, "Cliff");
  await rename(page, "Ford", "The ford");
  await heard(page, 1, " Three.");
});

test("a pane made by Split right is heard from its first key, and once the other is closed", async ({ page }) => {
  test.setTimeout(120_000);
  await panesProject(page, "Split");
  await clickRow(page, "Harbour");
  await clickRow(page, "Cliff", "Shift");
  await shows(page, 1, "Cliff");
  await pane(page, 1).locator(".ps-split").click();
  await paneCount(page, 3);
  await clickRow(page, "Ford");
  await shows(page, 2, "Ford");
  await heard(page, 2, " One.");
  await settled(page, 2);
  await closePane(page, 1);
  await paneCount(page, 2);
  await shows(page, 1, "Ford");
  await heard(page, 1, " Two.");
});

test("a note opened from the POV chip is heard, sigils too, once the scene's pane has moved on", async ({ page }) => {
  test.setTimeout(120_000);
  await panesProject(page, "Chip");
  await clickRow(page, "Harbour");
  await ready(page, 0);
  await setPov(page, 0, "Ines");
  await pane(page, 0).locator(".scene-card .sc-full .sc-chip[data-field=pov] .sc-val").click();
  await paneCount(page, 2);
  await shows(page, 1, "Ines");
  await crumbOf(page, 0).click();
  await clickRow(page, "Tomas");
  await shows(page, 0, "Tomas");
  await heard(page, 1, "She knows ");
  await page.keyboard.type("@Har");
  await expect(page.locator(".sigil-menu .sigil-row").first()).toBeVisible();
});

test("typing pins a follow pane whose row was renamed", async ({ page }) => {
  test.setTimeout(120_000);
  await panesProject(page, "Pinned");
  await clickRow(page, "Cliff");
  await expect(editorOf(page, 0)).toContainText("Cliff text.");
  await setPov(page, 0, "Tomas");
  await clickRow(page, "Harbour");
  await expect(editorOf(page, 0)).toContainText("Harbour text.");
  await setPov(page, 0, "Ines");
  await clickRow(page, "Ines", "Shift");
  await shows(page, 1, "Ines");
  await paneMenu(page, 1, "POV");
  await rename(page, "Ines", "Ines Varga");
  await expect(pane(page, 1).locator(".pane-badge")).toHaveCount(1);
  await typeIn(page, 1, "Typed by the author.");
  await expect(pane(page, 1).locator(".pane-badge")).toHaveCount(0);
  await crumbOf(page, 0).click();
  await clickRow(page, "Cliff");
  await shows(page, 0, "Cliff");
  await shows(page, 1, "Ines Varga");
  await expect(editorOf(page, 1)).toContainText("Typed by the author.");
});

/** From the next load on, this device's store cannot say which build wrote its bodies, so
 * no body stored here can be opened. */
async function storageFails(page: Page) {
  await page.addInitScript(() => {
    const get = IDBObjectStore.prototype.get;
    IDBObjectStore.prototype.get = function (key: IDBValidKey | IDBKeyRange) {
      if (sessionStorage.getItem("__storage_fails") && String(key) === "local-store/body-version") {
        throw new DOMException("the disk is not there", "UnknownError");
      }
      return get.call(this, key);
    };
  });
  await page.evaluate(() => sessionStorage.setItem("__storage_fails", "1"));
  await page.reload();
}

test("with this device's storage failing a pane says so at once, and typed text keeps its pane open", async ({ page }) => {
  test.setTimeout(120_000);
  await panesProject(page, "Failing");
  await clickRow(page, "Harbour");
  await storageFails(page);
  await clickRow(page, "Harbour");
  await ready(page, 0);
  await clickRow(page, "Cliff", "Shift");
  await shows(page, 1, "Cliff");
  // Before a key is pressed: what is shown is the server's copy, and may be the older.
  await expect(pane(page, 1).locator(".save-indicator")).toContainText("could not open its copy");
  await setPov(page, 1, "Ines");
  await typeIn(page, 1, " A paragraph nobody stored.");
  await expect(pane(page, 1).locator(".save-indicator")).toContainText("Unsaved \u2014 couldn\u2019t be opened for saving");
  await closePane(page, 1);
  await expect(page.locator(".pane-toast")).toContainText("holds text that could not be saved");
  await paneCount(page, 2);
  await expect(editorOf(page, 1)).toContainText("A paragraph nobody stored.");
});

for (const edited of ["text", "title"] as const) {
  test(`a note trashed on another device, its ${edited} changed here, is closed: its text is saved`, async ({ page }) => {
    test.setTimeout(180_000);
    const { bookId } = await panesProject(page, "Trashed elsewhere");
    const ines = (await serverNotes(page, bookId, ["Ines"])).find((n) => n.title === "Ines")!.id as string;
    await clickRow(page, "Harbour");
    await clickRow(page, "Ines", "Shift");
    await shows(page, 1, "Ines");
    await typeIn(page, 1, "Before.");
    await settled(page, 1);
    await expect.poll(() => unsentLabels(page), { timeout: 60_000 }).toEqual([]);
    expect((await page.request.delete(`/api/books/${bookId}/notes/${ines}`)).ok()).toBeTruthy();
    await expect(pane(page, 1).locator(".pane-badge.is-trash")).toBeVisible({ timeout: 60_000 });
    await typeIn(page, 1, " After.");
    const line = pane(page, 1).locator(".note-save-indicator");
    if (edited === "title") {
      await pane(page, 1).locator("input").first().fill("Renamed in the trash");
      await expect(line).toHaveText("Text saved \u2014 the title or colour couldn\u2019t be");
    } else {
      await expect(line).toHaveText("Saved");
    }
    await closePane(page, 1);
    await paneCount(page, 1);
    await expect.poll(() => unsentLabels(page), { timeout: 60_000 }).toEqual([]);
    // Nothing was set aside, and the text is there once the note is restored.
    await page.locator("#binder-trash").click();
    await chrome(page);
    await row(page, "Ines").hover();
    await row(page, "Ines").getByText("Restore").click();
    await expect(row(page, "Ines").getByText("Restore")).toHaveCount(0);
    await clickRow(page, "Ines", "Shift");
    await shows(page, 1, "Ines");
    await expect(editorOf(page, 1)).toContainText("Before. After.");
  });
}

/** A text has the keyboard (the engine types for every editor through one field). It is
 * given a moment after the press, sooner than anyone types, but not than a test does. */
const hasKeyboard = (page: Page) =>
  expect.poll(() => page.evaluate(() => document.activeElement?.tagName)).toBe("TEXTAREA");

test("the pane that takes the focus of a closed one takes the typing too", async ({ page }) => {
  test.setTimeout(120_000);
  const { bookId, scenes } = await panesProject(page, "Closed");
  await clickRow(page, "Harbour");
  await clickRow(page, "Cliff", "Shift");
  await shows(page, 1, "Cliff");
  await typeIn(page, 1, " In Cliff.");
  await closePane(page, 1);
  await paneCount(page, 1);
  await hasKeyboard(page);
  await page.keyboard.type("Straight on. ");
  await expect(editorOf(page, 0)).toContainText("Straight on.");
  await expect.poll(() => serverText(page, bookId, "chapters", scenes[0]), { timeout: 30_000 }).toContain("Straight on.");
  expect(await serverText(page, bookId, "chapters", scenes[1])).not.toContain("Straight on.");
});

test("the pane Close others keeps takes the typing", async ({ page }) => {
  test.setTimeout(120_000);
  await panesProject(page, "Others");
  await clickRow(page, "Harbour");
  await clickRow(page, "Cliff", "Shift");
  await shows(page, 1, "Cliff");
  await paneMenu(page, 0, "Close others");
  await paneCount(page, 1);
  await hasKeyboard(page);
  await page.keyboard.type("Straight on. ");
  await expect(editorOf(page, 0)).toContainText("Straight on.");
});

test("on a touch screen closing a pane does not bring the keyboard up", async ({ browser, baseURL }) => {
  test.setTimeout(120_000);
  const context = await browser.newContext({
    baseURL,
    serviceWorkers: "block",
    viewport: { width: 1280, height: 800 },
    isMobile: true,
    hasTouch: true,
  });
  const page = await context.newPage();
  await panesProject(page, "Touch", { width: 1280, height: 800 });
  await clickRow(page, "Harbour");
  await clickRow(page, "Cliff", "Shift");
  await shows(page, 1, "Cliff");
  await pane(page, 1).locator(".ps-close").click();
  await paneCount(page, 1);
  // The keyboard of a browser follows the focus of a field it can type in.
  await page.waitForTimeout(300);
  expect(await page.evaluate(() => document.activeElement?.matches("input, textarea, [contenteditable]"))).toBeFalsy();
  await context.close();
});
