import { test, expect, Page } from "@playwright/test";
import { createBook, importChapters, login, logout, noteRow, openSettings, registerNewUser, serverNotes, unsentLabels } from "./helpers";
import { chrome, menu, row } from "./binder-helpers";
import { secondManuscript } from "./legacy-device";
import {
  binderUp,
  clickRow,
  closePane,
  crumbOf,
  editorOf,
  focused,
  oneEditorPerDocument,
  pane,
  paneCount,
  paneMenu,
  panesProject,
  ready,
  serverText,
  setPov,
  shows,
  splitPanes,
  storedHere,
  storedLayout,
  SWITCH,
  typeIn,
} from "./panes-helpers";

/**
 * Split panes: columns and follow mode (phase P, P10c; `docs/phase-p10-panes.md` §3, §4,
 * §7.4, §13, §19). With the "Split panes" switch on; with it off the page is what every
 * other spec of this suite drives.
 */

test.use({ viewport: { width: 1440, height: 900 }, actionTimeout: 15_000 });

async function noteId(page: Page, bookId: string, title: string): Promise<string> {
  return (await serverNotes(page, bookId, [title])).find((n) => n.title === title)!.id;
}

test("the switch: off the page is as it was, on it opens one pane with no strip", async ({ page }) => {
  test.setTimeout(120_000);
  const { bookId } = await panesProject(page, "Switch");
  await page.evaluate((k) => localStorage.setItem(k, "0"), SWITCH);
  await page.reload();
  await clickRow(page, "Harbour", "Shift");
  await expect(page.locator("#editor-main")).toContainText("Harbour text.");
  await expect(page.locator(".pane, .pane-stage, .pane-strip, #tools-rail")).toHaveCount(0);
  // Every view stays mounted, as it did before panes.
  await expect(page.locator("#timeline-pane")).toHaveCount(1);

  // The switch itself, in Settings.
  await page.goto("/");
  await openSettings(page);
  const split = page.locator("#this-device");
  await expect(split).toContainText("Split panes");
  await split.locator(".rinch-switch", { hasText: "Split panes" }).click();
  expect(await page.evaluate((k) => localStorage.getItem(k), SWITCH)).toBe("1");
  await page.goto(`/project/${bookId}`);
  await paneCount(page, 1);
  await expect(page.locator(".pane-strip")).toHaveCount(0);
});

test("never set on this device, the switch is on (P10f)", async ({ page }) => {
  // No `splitPanes`: nothing stored for the switch.
  await registerNewUser(page);
  const bookId = await createBook(page, "Default on");
  await importChapters(page, bookId, [{ title: "Harbour", paragraphs: ["Harbour text."] }]);
  await page.goto(`/project/${bookId}`);
  expect(await page.evaluate((k) => localStorage.getItem(k), SWITCH)).toBeNull();
  await clickRow(page, "Harbour");
  await paneCount(page, 1);
  await expect(page.locator(".pane-stage")).toHaveCount(1);
  await expect(page.locator(".pane .editor-content[data-surface]")).toContainText("Harbour text.");
  // And the panes' own keys: a split.
  await page.keyboard.press("Control+Alt+Shift+ArrowRight");
  await paneCount(page, 2);
});

test("split, open beside, close, and the same thing never twice", async ({ page }) => {
  test.setTimeout(120_000);
  await panesProject(page, "Split");
  await clickRow(page, "Harbour");
  await ready(page, 0);
  await expect(page.locator(".pane-strip")).toHaveCount(0);

  // Shift-click: to the right, focused.
  await clickRow(page, "Ines", "Shift");
  await paneCount(page, 2);
  await shows(page, 1, "Ines");
  await shows(page, 0, "Harbour");
  await focused(page, 1);
  await expect(crumbOf(page, 0)).toContainText("Split");
  // Both rows are marked, the focused pane's the stronger.
  await expect(row(page, "Ines")).toHaveClass(/\bsel\b/);
  await expect(row(page, "Harbour")).toHaveClass(/\bbeside\b/);

  // A click opens in the focused pane, and what is shown already is only focused.
  await clickRow(page, "Tomas");
  await shows(page, 1, "Tomas");
  await clickRow(page, "Harbour");
  await focused(page, 0);
  await paneCount(page, 2);
  await shows(page, 1, "Tomas");
  await expect(pane(page, 0)).toHaveClass(/flash-[ab]/);

  // The strip's split: a new empty pane after it, listing what was opened lately. With three
  // columns the binder is a sheet and its tools a rail.
  await pane(page, 0).locator(".ps-split").click();
  await paneCount(page, 3);
  await focused(page, 1);
  await expect(pane(page, 1).locator(".pane-empty")).toContainText("Open something from the binder.");
  await expect(pane(page, 1).locator(".is-recent")).toHaveText(["Ines"]);
  await expect(page.locator("#tools-rail")).toBeVisible();
  await expect(page.locator(".book-sidebar")).toBeHidden();
  await expect(page.locator(".ps-split")).toHaveCount(0);
  await pane(page, 1).locator(".is-recent").click();
  await shows(page, 1, "Ines");
  await oneEditorPerDocument(page);

  // Three columns in a window too low for a pane below: all three in use, so the one the
  // author was in longest ago, and it says so.
  const stageH = (await page.locator("#pane-stage").boundingBox())!.height;
  await page.setViewportSize({ width: 1440, height: 900 - stageH + 200 });
  await expect.poll(async () => (await page.locator("#pane-stage").boundingBox())!.height).toBeLessThan(240);
  await clickRow(page, "Cliff", "Shift");
  await expect(page.locator(".book-sidebar")).toBeHidden();
  await paneCount(page, 3);
  await shows(page, 2, "Cliff");
  await focused(page, 2);
  await expect(page.locator(".pane-toast")).toContainText("All three panes are in use, so it opened in Tomas\u2019s pane.");
  await page.setViewportSize({ width: 1440, height: 900 });
  await expect(page.locator(".pane-toast")).toBeHidden();

  // Three columns: no room for a fourth, so a pane of its own below the one the author is
  // in (P10d; all nine in use: panes-stack.spec.ts).
  await clickRow(page, "Tomas", "Shift");
  await expect(page.locator(".book-sidebar")).toBeHidden();
  await paneCount(page, 4);
  await shows(page, 3, "Tomas");
  await focused(page, 3);
  await expect(page.locator(".pane-toast")).toBeHidden();

  // Close: the space and the focus go to the pane above; a column's to its neighbour.
  await closePane(page, 3);
  await paneCount(page, 3);
  await focused(page, 2);
  await closePane(page, 2);
  await paneCount(page, 2);
  await focused(page, 1);
  await expect(page.locator(".book-sidebar")).toBeVisible();
  await paneMenu(page, 0, "Close others");
  await paneCount(page, 1);
  await expect(page.locator(".pane-strip")).toHaveCount(0);
  await expect(editorOf(page, 0)).toContainText("Harbour text.");
});

test("two panes typed in, each closed inside its save window: the text is kept", async ({ page }) => {
  test.setTimeout(120_000);
  const { bookId, scenes } = await panesProject(page, "Debounce");
  const ines = await noteId(page, bookId, "Ines");
  await clickRow(page, "Harbour");
  await clickRow(page, "Ines", "Shift");
  await shows(page, 1, "Ines");
  await ready(page, 0);
  await typeIn(page, 0, " Salt on the rail.");
  await typeIn(page, 1, "She counts the lamps.");
  await closePane(page, 1);
  await paneCount(page, 1);
  await typeIn(page, 0, " And again.");
  await chrome(page);
  await clickRow(page, "Cliff", "Shift");
  await shows(page, 1, "Cliff");
  await typeIn(page, 0, " Last.");
  await closePane(page, 0);
  await paneCount(page, 1);
  await expect(editorOf(page, 0)).toContainText("Cliff text.");
  await expect(editorOf(page, 0)).not.toContainText("Last.");

  await expect.poll(() => serverText(page, bookId, "chapters", scenes[0]), { timeout: 30_000 }).toContain(
    "Harbour text. Salt on the rail. And again. Last.",
  );
  await expect.poll(() => serverText(page, bookId, "notes", ines), { timeout: 30_000 }).toContain("She counts the lamps.");
  expect(await serverText(page, bookId, "chapters", scenes[1])).not.toContain("Salt");
  await expect.poll(() => unsentLabels(page), { timeout: 30_000 }).toEqual([]);

  // Opened again in another pane than the one that held it.
  await clickRow(page, "Harbour", "Shift");
  await shows(page, 1, "Harbour");
  await expect(editorOf(page, 1)).toContainText("Salt on the rail. And again. Last.");
  await typeIn(page, 1, " Reopened.");
  await expect.poll(() => serverText(page, bookId, "chapters", scenes[0]), { timeout: 30_000 }).toContain("Last. Reopened.");
});

test("typing in two panes with the server unreachable reaches it once it is back", async ({ page, context }) => {
  test.setTimeout(180_000);
  const { bookId, scenes } = await panesProject(page, "Offline");
  const ines = await noteId(page, bookId, "Ines");
  await clickRow(page, "Harbour");
  await clickRow(page, "Ines", "Shift");
  await clickRow(page, "Cliff", "Shift");
  for (const n of [0, 1, 2]) await ready(page, n);
  await expect.poll(() => unsentLabels(page), { timeout: 30_000 }).toEqual([]);

  await context.setOffline(true);
  for (let round = 1; round <= 2; round++) {
    await typeIn(page, 0, ` Harbour ${round}.`);
    await typeIn(page, 1, ` Ines ${round}.`);
    await typeIn(page, 2, ` Cliff ${round}.`);
  }
  // One of them is left for another document while nothing can be sent.
  await clickRow(page, "Ford");
  await shows(page, 2, "Ford");
  await expect.poll(async () => (await unsentLabels(page)).length, { timeout: 15_000 }).toBeGreaterThanOrEqual(3);
  await context.setOffline(false);

  await expect.poll(() => serverText(page, bookId, "chapters", scenes[0]), { timeout: 90_000 }).toContain("Harbour text. Harbour 1. Harbour 2.");
  await expect.poll(() => serverText(page, bookId, "notes", ines), { timeout: 90_000 }).toContain("Ines 1. Ines 2.");
  await expect.poll(() => serverText(page, bookId, "chapters", scenes[1]), { timeout: 90_000 }).toContain("Cliff text. Cliff 1. Cliff 2.");
  await expect.poll(() => unsentLabels(page), { timeout: 60_000 }).toEqual([]);
  for (const [i, other] of [[0, "Cliff 1"], [1, "Harbour 1"], [2, "Ines 1"]] as const) {
    expect(await serverText(page, bookId, "chapters", scenes[i])).not.toContain(other);
  }
  await page.reload();
  await shows(page, 0, "Harbour");
  await expect(editorOf(page, 0)).toContainText("Harbour text. Harbour 1. Harbour 2.");
  await expect(editorOf(page, 1)).toContainText("Ines 1. Ines 2.");
});

test("a follow pane shows the scene's POV, changes with the scene, and stops once typed in", async ({ page }) => {
  test.setTimeout(180_000);
  const { bookId } = await panesProject(page, "Follow");
  await clickRow(page, "Harbour");
  await ready(page, 0);
  await setPov(page, 0, "Ines");
  await clickRow(page, "Cliff");
  await expect(editorOf(page, 0)).toContainText("Cliff text.");
  await setPov(page, 0, "Tomas");

  // Split, and follow from the empty pane's own offer.
  await clickRow(page, "Ford");
  await expect(editorOf(page, 0)).toContainText("Ford text.");
  await clickRow(page, "Ines", "Shift");
  await shows(page, 1, "Ines");
  await paneMenu(page, 1, "POV");
  const badge = pane(page, 1).locator(".pane-badge.is-follow");
  await expect(badge).toHaveText("Ford has no POV");
  await expect(pane(page, 1).locator(".pane-badge-add")).toHaveText("+ POV");
  await shows(page, 1, "Ines");

  // Another scene, another POV: the author stays where they are.
  await pane(page, 0).locator(".pane-crumb").click();
  await focused(page, 0);
  await clickRow(page, "Cliff");
  await shows(page, 1, "Tomas");
  await expect(badge).toHaveText("Following POV of Cliff");
  await focused(page, 0);
  await clickRow(page, "Harbour");
  await shows(page, 1, "Ines");
  await expect(badge).toHaveText("Following POV of Harbour");

  // Reading in it changes nothing; the scene is still the one followed.
  await pane(page, 1).locator(".note-editor-body").click();
  await focused(page, 1);
  await expect(badge).toHaveText("Following POV of Harbour");

  // Typing in it does: it stays on what is being written, whatever the scene.
  await typeIn(page, 1, "Her hands.");
  await expect(badge).toHaveCount(0);
  await expect(page.locator(".pane-toast")).toContainText("Stopped following: you\u2019re editing Ines. Follow again from");
  await pane(page, 0).locator(".pane-crumb").click();
  await clickRow(page, "Cliff");
  await shows(page, 0, "Cliff");
  await page.waitForTimeout(600);
  await shows(page, 1, "Ines");
  await expect(editorOf(page, 1)).toContainText("Her hands.");
  const ines = await noteId(page, bookId, "Ines");
  await expect.poll(() => serverText(page, bookId, "notes", ines), { timeout: 30_000 }).toContain("Her hands.");

  // Following what another pane shows: it keeps its own, and points there.
  await paneMenu(page, 1, "POV");
  await shows(page, 1, "Tomas");
  await clickRow(page, "Tomas"); // It is the focused pane's already.
  await focused(page, 1);
  await pane(page, 0).locator(".pane-crumb").click();
  await clickRow(page, "Harbour", "Shift");
  await paneCount(page, 3);
  await shows(page, 1, "Harbour");
  await focused(page, 1);
  await shows(page, 2, "Ines");
});

test("a follow pane keeps what it shows while its target is open in another pane", async ({ page }) => {
  test.setTimeout(120_000);
  await panesProject(page, "Elsewhere");
  await clickRow(page, "Harbour");
  await ready(page, 0);
  await setPov(page, 0, "Ines");
  await clickRow(page, "Ines", "Shift");
  await clickRow(page, "Tomas", "Shift");
  await paneCount(page, 3);
  await shows(page, 2, "Tomas");
  await paneMenu(page, 2, "POV");
  const badge = pane(page, 2).locator(".pane-badge.is-follow");
  await expect(badge).toHaveText("POV Ines is open in the middle column");
  await shows(page, 2, "Tomas");
  await badge.click();
  await focused(page, 1);
  await oneEditorPerDocument(page);
  // That pane goes: the follow pane takes it up at once.
  await closePane(page, 1);
  await paneCount(page, 2);
  await shows(page, 1, "Ines");
  await expect(pane(page, 1).locator(".pane-badge.is-follow")).toHaveText("Following POV of Harbour");
  await oneEditorPerDocument(page);
});

test("Back is each pane's own, and passes over what another pane shows", async ({ page }) => {
  test.setTimeout(120_000);
  await panesProject(page, "Back");
  await clickRow(page, "Harbour");
  await ready(page, 0);
  await clickRow(page, "Ines", "Shift");
  await shows(page, 1, "Ines");
  await expect(pane(page, 1).locator(".ps-back")).toHaveCount(0);
  await clickRow(page, "Tomas");
  await shows(page, 1, "Tomas");
  await clickRow(page, "Cliff");
  await shows(page, 1, "Cliff");
  await pane(page, 1).locator(".ps-back").click();
  await shows(page, 1, "Tomas");
  // Ines shown on the left: passed over, and Back has nowhere left to go.
  await pane(page, 0).locator(".pane-crumb").click();
  await clickRow(page, "Ines");
  await shows(page, 0, "Ines");
  await expect(pane(page, 1).locator(".ps-back")).toHaveCount(0);
  await clickRow(page, "Harbour");
  await shows(page, 0, "Harbour");
  await pane(page, 1).locator(".ps-back").click();
  await shows(page, 1, "Ines");
  await focused(page, 1);
  await oneEditorPerDocument(page);
});

test("the keyboard: Ctrl+Alt+arrows, the sheet's Ctrl+B, and Bold where the text is", async ({ page }) => {
  test.setTimeout(120_000);
  await panesProject(page, "Keys");
  await clickRow(page, "Harbour");
  await clickRow(page, "Ines", "Shift");
  await clickRow(page, "Cliff", "Shift");
  for (const n of [0, 1, 2]) await ready(page, n);
  await page.keyboard.press("Control+Alt+ArrowLeft");
  await focused(page, 1);
  await page.keyboard.press("Control+Alt+ArrowLeft");
  await focused(page, 0);
  await page.keyboard.press("Control+Alt+ArrowLeft");
  await focused(page, 0);
  // The keyboard went with it.
  await page.keyboard.press("Control+End");
  await page.keyboard.type(" From the keys.");
  await expect(editorOf(page, 0)).toContainText("Harbour text. From the keys.");
  // In the text Ctrl+B is Bold.
  await page.keyboard.press("Control+b");
  await page.keyboard.type("Bold");
  await expect(editorOf(page, 0).locator("strong")).toHaveText("Bold");
  await expect(page.locator(".book-sidebar")).toBeHidden();
  // Elsewhere it is the binder.
  await chrome(page);
  await pane(page, 0).locator(".pane-crumb").click();
  await page.evaluate(() => (document.activeElement as HTMLElement | null)?.blur());
  await page.keyboard.press("Control+b");
  await expect(page.locator(".book-sidebar")).toBeVisible();
  await page.keyboard.press("Control+b");
  await expect(page.locator(".book-sidebar")).toBeHidden();
});

test("columns: definite pixels, resized by the handle, equal on a double click, kept across a reload", async ({ page }) => {
  test.setTimeout(120_000);
  const { bookId } = await panesProject(page, "Widths");
  await clickRow(page, "Harbour");
  await clickRow(page, "Ines", "Shift");
  await shows(page, 1, "Ines");
  const tracks = () => page.locator("#pane-stage").evaluate((el) => (el as HTMLElement).style.gridTemplateColumns);
  expect(await tracks()).toMatch(/^\d+px \d+px$/);
  const widths = async () => (await tracks()).match(/\d+/g)!.map(Number);
  const [left, right] = await widths();
  expect(left + right).toBe(Math.floor(1440 - 276));
  expect(Math.abs(left - right)).toBeLessThanOrEqual(1);

  const grip = (await page.locator(".pane-grip").boundingBox())!;
  const at = { x: grip.x + grip.width / 2, y: 400 };
  await page.mouse.move(at.x, at.y);
  await page.mouse.down();
  await page.mouse.move(at.x - 120, at.y, { steps: 6 });
  await page.mouse.up();
  expect(await widths()).toEqual([left - 120, right + 120]);
  // Never below the least width of a pane.
  await page.waitForTimeout(500);
  await page.mouse.move(at.x - 120, at.y);
  await page.mouse.down();
  await page.mouse.move(at.x - 600, at.y, { steps: 6 });
  await page.mouse.up();
  expect((await widths())[0]).toBe(400);

  await expect.poll(async () => (await storedLayout(page, bookId))?.columns?.length).toBe(2);
  await page.waitForTimeout(700);
  await page.reload();
  await paneCount(page, 2);
  await shows(page, 0, "Harbour");
  await shows(page, 1, "Ines");
  await focused(page, 1);
  expect((await widths())[0]).toBe(400);

  // A wider window keeps the proportions.
  await page.setViewportSize({ width: 1700, height: 900 });
  await expect.poll(async () => (await widths()).reduce((a, b) => a + b)).toBe(1700 - 276);
  await page.locator(".pane-grip").dblclick();
  await expect.poll(async () => Math.abs((await widths())[0] - (await widths())[1])).toBeLessThanOrEqual(1);
});

test("too narrow for the columns: one pane at a time, every one within reach, none lost", async ({ page }) => {
  test.setTimeout(120_000);
  const { bookId, scenes } = await panesProject(page, "Narrow");
  await clickRow(page, "Harbour");
  await clickRow(page, "Ines", "Shift");
  await clickRow(page, "Cliff", "Shift");
  for (const n of [0, 1, 2]) await ready(page, n);
  await typeIn(page, 0, " Before.");
  // As tabs (P10f, §6.2), then as a phone's stops (§6.3): every pane one press away.
  for (const [width, strip] of [
    [900, "#pane-tabs"],
    [390, "#pane-stops"],
  ] as const) {
    await page.setViewportSize({ width, height: 800 });
    await expect(page.locator(".pane:visible")).toHaveCount(1);
    await expect(pane(page, 0)).toBeVisible();
    await chrome(page);
    const tabs = page.locator(`${strip} [role=tab]`);
    await expect(tabs).toHaveCount(3);
    await expect(tabs.nth(0)).toHaveAttribute("aria-selected", "true");
    await tabs.nth(1).click();
    await expect(pane(page, 1)).toBeVisible();
    await expect(pane(page, 1)).toContainText("Ines");
    await tabs.nth(2).click();
    await expect(editorOf(page, 2)).toContainText("Cliff text.");
    await tabs.nth(0).click();
    await typeIn(page, 0, ` At ${width}.`);
    await chrome(page);
  }
  await page.setViewportSize({ width: 1440, height: 900 });
  await expect(page.locator(".pane:visible")).toHaveCount(3);
  await expect.poll(() => serverText(page, bookId, "chapters", scenes[0]), { timeout: 30_000 }).toContain(
    "Harbour text. Before. At 900. At 390.",
  );
});

test("a stored layout whose notes are gone, and one of a project this account cannot open", async ({ page }) => {
  test.setTimeout(180_000);
  const { bookId, username, password } = await panesProject(page, "Stored");
  const ines = await noteId(page, bookId, "Ines");
  await clickRow(page, "Harbour");
  await clickRow(page, "Ines", "Shift");
  await clickRow(page, "Tomas", "Shift");
  await shows(page, 2, "Tomas");
  await expect.poll(async () => (await storedLayout(page, bookId))?.columns?.length).toBe(3);
  const kept = await storedLayout(page, bookId);

  // Deleted while the project is closed here; and one pane names a node that never was.
  await page.goto("/");
  expect((await page.request.delete(`/api/books/${bookId}/notes/${ines}`)).ok()).toBeTruthy();
  kept.columns[2].panes[0].view = { node: "no-such-node" };
  await page.evaluate(([k, v]) => localStorage.setItem(k, v), [`plotweb_panes/${bookId}`, JSON.stringify(kept)]);
  await page.goto(`/project/${bookId}`);
  await paneCount(page, 3);
  await shows(page, 0, "Harbour");
  await expect(pane(page, 2).locator(".pane-empty")).toContainText("no longer in this project");
  // The device hears of the note's delete with the project, before or after the panes are up.
  await expect(pane(page, 1)).toContainText(/is in the trash|In the trash/i, { timeout: 30_000 });

  // Another account in the same browser, at the same address: nothing of it is shown, and the
  // record is left for its owner.
  await expect.poll(async () => JSON.stringify(await storedLayout(page, bookId)), { timeout: 10_000 }).not.toContain("no-such-node");
  const before = JSON.stringify(await storedLayout(page, bookId));
  await logout(page);
  const other = `other_${Date.now().toString(36)}`;
  await page.request.post("/api/auth/register", { data: { username: other, email: `${other}@example.com`, password } });
  await page.goto(`/project/${bookId}`);
  await expect(page.locator("body")).toContainText("cannot be opened", { timeout: 30_000 });
  await expect(page.locator("body")).not.toContainText("Harbour text.");
  expect(JSON.stringify(await storedLayout(page, bookId))).toBe(before);
  await page.context().clearCookies();
  await login(page, username, password);
  await expect(page).toHaveURL(/\/$/);
  await page.goto(`/project/${bookId}`);
  await paneCount(page, 3);
  await shows(page, 0, "Harbour");
});

test("a scene opened before the stored layout can be put up is there after it, beside the others", async ({ page: first, browser, baseURL }) => {
  test.setTimeout(180_000);
  const { bookId, username, password } = await panesProject(first, "Early");
  await clickRow(first, "Harbour");
  await clickRow(first, "Ines", "Shift");
  await shows(first, 1, "Ines");
  await expect.poll(async () => (await storedLayout(first, bookId))?.columns?.length).toBe(2);
  const kept = JSON.stringify(await storedLayout(first, bookId));

  // A browser with that layout and nothing else of the project, which is slow to come: its
  // scenes are listed, to read, until it does.
  const page = await (await browser.newContext({ baseURL, viewport: { width: 1440, height: 900 } })).newPage();
  await splitPanes(page);
  await login(page, username, password);
  await expect(page).toHaveURL(/\/$/);
  await page.evaluate(([k, v]) => localStorage.setItem(k, v), [`plotweb_panes/${bookId}`, kept]);
  let come!: () => void;
  const gate = new Promise<void>((ok) => (come = ok));
  await page.route(new RegExp(`/sync/project:${bookId}`), async (route) => {
    await gate;
    await route.continue();
  });
  await page.goto(`/project/${bookId}`);
  await page.locator("#plain-list .plain-row", { hasText: "Cliff" }).click({ timeout: 40_000 });
  await expect(page.locator("#editor-main").first()).toContainText("Cliff text.");
  expect(JSON.stringify(await storedLayout(page, bookId))).toBe(kept);

  come();
  await paneCount(page, 2);
  // The stored layout's focus was in Ines's pane: what was opened is there, as a click is.
  await shows(page, 0, "Harbour");
  await shows(page, 1, "Cliff");
  await focused(page, 1);
  await oneEditorPerDocument(page);
  await typeIn(page, 1, " Typed once it was.");
  await typeIn(page, 0, " And beside it.");
  const id = async (title: string) =>
    ((await (await page.request.get(`/api/books/${bookId}/chapters`)).json()) as { id: string; title: string }[]).find((c) => c.title === title)!.id;
  for (const [scene, text] of [["Cliff", "Cliff text. Typed once it was."], ["Harbour", "Harbour text. And beside it."]]) {
    await expect.poll(async () => serverText(page, bookId, "chapters", await id(scene)), { timeout: 30_000 }).toContain(text);
  }
  await page.context().close();
});

test("a note deleted here empties its pane; deleted on another device, it stays and says so", async ({ page }) => {
  test.setTimeout(180_000);
  const { bookId } = await panesProject(page, "Deleted");
  const tomas = await noteId(page, bookId, "Tomas");
  await clickRow(page, "Harbour");
  await clickRow(page, "Ines", "Shift");
  await shows(page, 1, "Ines");
  await typeIn(page, 1, "Kept in the trash.");
  await menu(page, "Ines", "Delete");
  await expect(pane(page, 1).locator(".pane-empty")).toContainText("\u201cInes\u201d is in the trash.");
  await paneCount(page, 2);
  await shows(page, 0, "Harbour");
  const ines = await noteId(page, bookId, "Tomas").then(async () => {
    const all = await page.request.get(`/api/books/${bookId}/notes`);
    return JSON.stringify(await all.json());
  });
  expect(ines).toContain("Tomas");

  await pane(page, 1).locator(".pane-empty").click();
  await clickRow(page, "Tomas");
  await shows(page, 1, "Tomas");
  expect((await page.request.delete(`/api/books/${bookId}/notes/${tomas}`)).ok()).toBeTruthy();
  await expect(pane(page, 1).locator(".pane-badge.is-trash")).toHaveText("In the trash", { timeout: 60_000 });
  // What is typed in it still goes with it.
  await typeIn(page, 1, "Typed after its delete.");
  await expect.poll(() => unsentLabels(page), { timeout: 30_000 }).toEqual([]);
  await expect(pane(page, 1)).toContainText("Typed after its delete.");
});

test("the switch turned off with three panes open and unsent text in each", async ({ page, context }) => {
  test.setTimeout(180_000);
  const { bookId, scenes } = await panesProject(page, "Off again");
  const ines = await noteId(page, bookId, "Ines");
  await clickRow(page, "Harbour");
  await clickRow(page, "Ines", "Shift");
  await clickRow(page, "Cliff", "Shift");
  for (const n of [0, 1, 2]) await ready(page, n);
  await expect.poll(() => unsentLabels(page), { timeout: 30_000 }).toEqual([]);
  await page.route(/\/sync\//, (route) => route.abort());
  await typeIn(page, 0, " Harbour unsent.");
  await typeIn(page, 1, " Ines unsent.");
  await typeIn(page, 2, " Cliff unsent.");
  await chrome(page);
  // Settings is a page of its own: leave by the rail, without a moment to save.
  await page.locator('#tools-rail .tool[aria-label="All projects"]').click();
  await openSettings(page);
  await page.locator("#this-device .rinch-switch", { hasText: "Split panes" }).click();
  await storedHere(page, [`chapter:${scenes[0]}`, `note:${ines}`, `chapter:${scenes[1]}`]);
  await page.goto("/");
  await page.unrouteAll({ behavior: "ignoreErrors" });
  const before = JSON.stringify(await storedLayout(page, bookId));
  await page.goto(`/project/${bookId}`);
  await expect(page.locator(".pane")).toHaveCount(0);
  await page.locator("#binder").waitFor();
  await row(page, "Harbour").locator(".brow").click();
  await expect(page.locator("#editor-main")).toContainText("Harbour text. Harbour unsent.");
  await row(page, "Cliff").locator(".brow").click();
  await expect(page.locator("#editor-main")).toContainText("Cliff text. Cliff unsent.");
  await noteRow(page, "Ines").locator(".brow").click();
  await expect(page.locator("#note-editor-main")).toContainText("Ines unsent.");
  await expect.poll(() => serverText(page, bookId, "chapters", scenes[0]), { timeout: 60_000 }).toContain("Harbour unsent.");
  await expect.poll(() => serverText(page, bookId, "chapters", scenes[1]), { timeout: 60_000 }).toContain("Cliff unsent.");
  await expect.poll(() => serverText(page, bookId, "notes", ines), { timeout: 60_000 }).toContain("Ines unsent.");
  await expect.poll(() => unsentLabels(page), { timeout: 60_000 }).toEqual([]);
  // The panes are kept for when it is on again, and are not this page's to change.
  expect(JSON.stringify(await storedLayout(page, bookId))).toBe(before);
  await page.evaluate((k) => localStorage.setItem(k, "1"), SWITCH);
  await page.reload();
  await paneCount(page, 3);
  await expect(editorOf(page, 0)).toContainText("Harbour text. Harbour unsent.");
  await context.clearCookies();
});

test("two tabs with different panes of one project", async ({ page, context }) => {
  test.setTimeout(180_000);
  const { bookId, scenes } = await panesProject(page, "Two tabs");
  await clickRow(page, "Harbour");
  await clickRow(page, "Ines", "Shift");
  await shows(page, 1, "Ines");
  await page.waitForTimeout(700);

  const b = await context.newPage();
  await splitPanes(b);
  await b.setViewportSize({ width: 1440, height: 900 });
  await b.goto(`/project/${bookId}`);
  await shows(b, 0, "Harbour");
  await shows(b, 1, "Ines");
  await clickRow(b, "Cliff");
  await shows(b, 1, "Cliff");
  await clickRow(b, "Ford", "Shift");
  await paneCount(b, 3);
  // The first tab's panes are its own.
  await paneCount(page, 2);
  await shows(page, 1, "Ines");

  // Harbour open in both, typed in both.
  await typeIn(b, 0, " From B.");
  await chrome(b);
  await page.bringToFront();
  await typeIn(page, 0, " From A.");
  await chrome(page);
  await closePane(page, 0);
  await expect
    .poll(() => serverText(page, bookId, "chapters", scenes[0]), { timeout: 60_000 })
    .toMatch(/From B\..*From A\.|From A\..*From B\./);
  await b.bringToFront();
  await expect(editorOf(b, 0)).toContainText("From A.", { timeout: 60_000 });
  const text = await serverText(page, bookId, "chapters", scenes[0]);
  expect(text.split("From A.").length).toBe(2);
  expect(text.split("From B.").length).toBe(2);
  await expect.poll(() => unsentLabels(page), { timeout: 60_000 }).toEqual([]);
  for (const tab of [page, b]) await expect(tab.locator("body")).not.toContainText("kept a copy");
});

test("opened again with the text of every pane unsent: each takes up its own copy from this device", async ({ page }) => {
  test.setTimeout(180_000);
  const { bookId, scenes } = await panesProject(page, "Again");
  const ines = await noteId(page, bookId, "Ines");
  await clickRow(page, "Harbour");
  await clickRow(page, "Ines", "Shift");
  await clickRow(page, "Cliff", "Shift");
  for (const n of [0, 1, 2]) await ready(page, n);
  await typeIn(page, 1, "Ines first.");
  await expect.poll(() => serverText(page, bookId, "notes", ines), { timeout: 30_000 }).toContain("Ines first.");
  await expect.poll(() => unsentLabels(page), { timeout: 30_000 }).toEqual([]);
  // The server answers everything but sync: the page opens with its text, the older one.
  await page.route(/\/sync\/(chapter|note):/, (route) => route.abort());
  await typeIn(page, 0, " Harbour kept.");
  await typeIn(page, 1, " Ines kept.");
  await typeIn(page, 2, " Cliff kept.");
  await expect.poll(async () => (await unsentLabels(page)).length, { timeout: 15_000 }).toBe(3);
  await storedHere(page, [`chapter:${scenes[0]}`, `note:${ines}`, `chapter:${scenes[1]}`]);

  await page.reload();
  await shows(page, 0, "Harbour");
  await shows(page, 1, "Ines");
  await shows(page, 2, "Cliff");
  await expect(editorOf(page, 0)).toContainText("Harbour text. Harbour kept.");
  await expect(editorOf(page, 1)).toContainText("Ines first. Ines kept.");
  await expect(editorOf(page, 2)).toContainText("Cliff text. Cliff kept.");

  await page.unrouteAll({ behavior: "ignoreErrors" });
  await typeIn(page, 0, " And on.");
  await expect.poll(() => serverText(page, bookId, "chapters", scenes[0]), { timeout: 90_000 }).toContain("Harbour text. Harbour kept. And on.");
  await expect.poll(() => serverText(page, bookId, "notes", ines), { timeout: 90_000 }).toContain("Ines first. Ines kept.");
  await expect.poll(() => serverText(page, bookId, "chapters", scenes[1]), { timeout: 90_000 }).toContain("Cliff text. Cliff kept.");
  await expect.poll(() => unsentLabels(page), { timeout: 60_000 }).toEqual([]);
  await expect(page.locator("body")).not.toContainText("kept a copy");
});

test("another tab signs in as someone else: every pane lets go, and what was typed waits for its owner", async ({ page, context, browser, baseURL }) => {
  test.setTimeout(180_000);
  const { bookId, scenes, username, password } = await panesProject(page, "Elsewhere signed");
  const away = await browser.newContext({ baseURL });
  const bob = `bob_${Date.now().toString(36)}`;
  expect((await away.request.post("/api/auth/register", { data: { username: bob, email: `${bob}@example.com`, password } })).ok()).toBeTruthy();
  await away.close();
  await clickRow(page, "Harbour");
  await clickRow(page, "Cliff", "Shift");
  for (const n of [0, 1]) await ready(page, n);
  await expect.poll(() => unsentLabels(page), { timeout: 30_000 }).toEqual([]);
  await page.route(/\/sync\/chapter:/, (route) => route.abort());
  await typeIn(page, 0, " Left before.");
  await typeIn(page, 1, " Right before.");
  await expect.poll(async () => (await unsentLabels(page)).length, { timeout: 15_000 }).toBe(2);

  const other = await context.newPage();
  await other.goto("/");
  await logout(other);
  await login(other, bob, password);
  await expect(other.locator(".dash-topbar-right .dash-logout")).toBeVisible();
  await page.bringToFront();
  await expect(page.locator("#signed-elsewhere")).toBeVisible({ timeout: 10_000 });
  await expect(page.locator("[data-pm-editor]")).toHaveCount(0);
  await expect(page.locator("body")).not.toContainText("Harbour text.");
  await page.unrouteAll({ behavior: "ignoreErrors" });
  expect((await unsentLabels(other)).sort()).toEqual([`chapter:${scenes[0]}`, `chapter:${scenes[1]}`].sort());

  await logout(other);
  await login(other, username, password);
  await expect.poll(() => serverText(other, bookId, "chapters", scenes[0]), { timeout: 60_000 }).toContain("Harbour text. Left before.");
  await expect.poll(() => serverText(other, bookId, "chapters", scenes[1]), { timeout: 60_000 }).toContain("Cliff text. Right before.");
  await expect.poll(() => unsentLabels(other), { timeout: 60_000 }).toEqual([]);
});

test("scenes of two manuscripts beside each other, each in its own fonts; the tools act on the focused one's", async ({ page }) => {
  test.setTimeout(180_000);
  const { bookId } = await panesProject(page, "Salt");
  const tide = crypto.randomUUID();
  await secondManuscript(page, bookId, { id: tide, title: "Tidewater" }, { id: crypto.randomUUID(), title: "Low water" }, await noteId(page, bookId, "Ines"));
  await page.goto(`/project/${bookId}`);
  await expect(row(page, "Low water")).toBeVisible({ timeout: 30_000 });
  await clickRow(page, "Harbour");
  await clickRow(page, "Low water", "Shift");
  await shows(page, 0, "Harbour");
  await shows(page, 1, "Low water");
  await typeIn(page, 1, "Herons waited.");
  const gap = (n: number) =>
    editorOf(page, n).locator("[data-pm-editor] p").first().evaluate((p) => getComputedStyle(p).marginBottom + "/" + getComputedStyle(p).fontSize);
  expect(await gap(0)).toBe(await gap(1));

  // Typography opens on the focused pane's manuscript, and changes that pane alone.
  await chrome(page);
  await page.locator('#tool-typography:visible, #tools-rail [aria-label="Typography"]').first().click();
  await expect(page.locator("#typography-of")).toHaveText("The typography of Tidewater.");
  const was = await gap(0);
  const options = await page.locator("#pw-paragraph-spacing option").evaluateAll((o) => o.map((x) => (x as HTMLOptionElement).value));
  await page.locator("#pw-paragraph-spacing").selectOption(options.filter((v) => v !== "").pop()!);
  await expect.poll(() => gap(1)).not.toBe(was);
  expect(await gap(0)).toBe(was);

  // The same after a reload, side by side; and the other way round for The Salt Road's.
  await page.reload();
  await shows(page, 0, "Harbour");
  await shows(page, 1, "Low water");
  await expect.poll(() => gap(1)).not.toBe(was);
  expect(await gap(0)).toBe(was);
});

for (const record of ["none", "one this build cannot read"] as const) {
  test(`opened with ${record} for a layout, the project opens in the manuscript last worked in`, async ({ page }) => {
    test.setTimeout(120_000);
    const { bookId } = await panesProject(page, "Remembered");
    const tide = crypto.randomUUID();
    await secondManuscript(page, bookId, { id: tide, title: "Tidewater" }, { id: crypto.randomUUID(), title: "Low water" }, await noteId(page, bookId, "Ines"));
    await page.goto(`/project/${bookId}`);
    await expect(row(page, "Low water")).toBeVisible({ timeout: 30_000 });
    await page.goto("/");
    await expect(page).toHaveURL(/\/$/);
    await page.evaluate(
      ([book, tide, record]) => {
        localStorage.setItem(`plotweb_open_ms/${book}`, tide);
        if (record === "none") localStorage.removeItem(`plotweb_panes/${book}`);
        else localStorage.setItem(`plotweb_panes/${book}`, "{not a layout");
      },
      [bookId, tide, record],
    );
    await page.goto(`/project/${bookId}`);
    await expect(page.locator("#manuscript-view .chapters-pane-header").first()).toContainText("Tidewater");
    await page.waitForTimeout(700);
    await expect(page.locator("#manuscript-view .chapters-pane-header").first()).toContainText("Tidewater");
    expect(await page.evaluate((b) => localStorage.getItem(`plotweb_open_ms/${b}`), bookId)).toBe(tide);
    // Its row, asked for beside: it is open already, so there is still one pane.
    await clickRow(page, "Tidewater", "Shift");
    await page.waitForTimeout(300);
    await paneCount(page, 1);
    await expect(page.locator("#manuscript-view")).toHaveCount(1);
  });
}

test("the manuscript the project opens in is not opened twice by a Shift-click made at once", async ({ page }) => {
  test.setTimeout(120_000);
  const { bookId } = await panesProject(page, "At once");
  await page.goto("/");
  await expect(page).toHaveURL(/\/$/);
  await page.evaluate((b) => {
    localStorage.removeItem(`plotweb_open_ms/${b}`);
    localStorage.removeItem(`plotweb_panes/${b}`);
  }, bookId);
  // Pressed in the turn its row first appears, before anything else can run.
  await page.addInitScript(() => {
    new MutationObserver((_, me) => {
      const row = [...document.querySelectorAll("#binder .brow-wrap")].find((r) => r.querySelector(".btitle")?.textContent === "At once");
      const brow = row?.querySelector(".brow");
      if (!brow) return;
      me.disconnect();
      queueMicrotask(() => {
        const at = brow.getBoundingClientRect();
        const how = { bubbles: true, cancelable: true, shiftKey: true, button: 0, clientX: at.x + 60, clientY: at.y + 5 };
        for (const type of ["pointerdown", "mousedown", "pointerup", "mouseup", "click"]) {
          brow.dispatchEvent(type.startsWith("pointer") ? new PointerEvent(type, { ...how, pointerType: "mouse", pointerId: 1 }) : new MouseEvent(type, how));
        }
        (window as unknown as { __pressed: boolean }).__pressed = true;
      });
    }).observe(document, { childList: true, subtree: true });
  });
  await page.goto(`/project/${bookId}`);
  await expect.poll(() => page.evaluate(() => (window as unknown as { __pressed?: boolean }).__pressed)).toBe(true);
  await page.waitForTimeout(500);
  await expect(page.locator("#manuscript-view")).toHaveCount(1);
  expect(await page.locator(".pane").count()).toBeLessThanOrEqual(1);
});

test("signed out with panes open and text unsent: stored, marked, and sent when back", async ({ page }) => {
  test.setTimeout(180_000);
  const { bookId, scenes, username, password } = await panesProject(page, "Sign out");
  await clickRow(page, "Harbour");
  await clickRow(page, "Cliff", "Shift");
  for (const n of [0, 1]) await ready(page, n);
  await expect.poll(() => unsentLabels(page), { timeout: 30_000 }).toEqual([]);
  await page.route(/\/sync\//, (route) => route.abort());
  await typeIn(page, 0, " Left.");
  await typeIn(page, 1, " Right.");
  await chrome(page);
  // Sign out is on the page only in the tools rail: two columns too narrow for the binder.
  await page.setViewportSize({ width: 1040, height: 800 });
  await page.locator('#tools-rail [aria-label="Sign out"]').click();
  await expect(page).toHaveURL(/\/login/);
  expect((await unsentLabels(page)).sort()).toEqual([`chapter:${scenes[0]}`, `chapter:${scenes[1]}`].sort());
  await page.unrouteAll({ behavior: "ignoreErrors" });
  await login(page, username, password);
  await expect.poll(() => unsentLabels(page), { timeout: 60_000 }).toEqual([]);
  expect(await serverText(page, bookId, "chapters", scenes[0])).toContain("Harbour text. Left.");
  expect(await serverText(page, bookId, "chapters", scenes[1])).toContain("Cliff text. Right.");
  await page.goto(`/project/${bookId}`);
  await shows(page, 0, "Harbour");
  await shows(page, 1, "Cliff");
  await expect(editorOf(page, 1)).toContainText("Cliff text. Right.");
});

test("the tools open beside the scene, and the rail has them all", async ({ page }) => {
  test.setTimeout(120_000);
  await panesProject(page, "Tools");
  await clickRow(page, "Harbour");
  await clickRow(page, "Ines", "Shift");
  await shows(page, 1, "Ines");
  await pane(page, 0).locator(".pane-crumb").click();
  await page.locator("#tool-timeline").click();
  await paneCount(page, 3);
  await focused(page, 1);
  await expect(pane(page, 1).locator("#timeline-pane")).toBeVisible();
  const rail = page.locator("#tools-rail");
  // P10c's ten, the Layout presets (P10e) and Connections.
  await expect(rail.locator(".tool")).toHaveCount(12);
  await expect(rail.locator('[aria-label="Connections"]')).toBeVisible();
  // From a tool's pane another takes its place, never the scene's.
  await rail.locator('[aria-label="History"]').click();
  await paneCount(page, 3);
  await expect(pane(page, 1)).toContainText("History");
  await expect(page.locator("#timeline-pane")).toHaveCount(0);
  await shows(page, 0, "Harbour");
  await shows(page, 2, "Ines");
  await binderUp(page);
  await expect(page.locator(".book-sidebar")).toBeVisible();
  await page.locator(".sidebar-backdrop").click({ position: { x: 1200, y: 400 } });
  await expect(page.locator(".book-sidebar")).toBeHidden();
});
