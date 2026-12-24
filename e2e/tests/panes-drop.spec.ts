import { test, expect, Page, Locator } from "@playwright/test";
import { returnChrome, serverNotes } from "./helpers";
import { chrome, row } from "./binder-helpers";
import {
  binderUp,
  clickRow,
  crumbOf,
  editorOf,
  focused,
  oneEditorPerDocument,
  layoutTool,
  openWith,
  pane,
  paneCount,
  panesProject,
  preset,
  serverText,
  setPov,
  shows,
  storedLayout,
  typeIn,
} from "./panes-helpers";

/**
 * Edge drops, presets and the panes' keys (phase P, P10e; `docs/phase-p10-panes.md` §5).
 *
 * - A binder row dragged over a pane offers its targets: the right 30% a new pane right of
 *   it while there are fewer than three columns, the bottom 30% one below it while its column
 *   has fewer than three panes (the right one wins where both are), anywhere else the pane
 *   itself. A row some pane shows offers none: that pane is outlined "Open here", and a drop
 *   anywhere focuses it.
 * - The four presets keep every pane they can in reading order, fill what is left from their
 *   list (never what a kept pane shows), and close the rest through the panes' own close,
 *   each written out first.
 * - Every one of these has its way by keyboard.
 */

/** Where in `target` (fractions of its box) a point is. */
async function at(target: Locator, fx: number, fy: number) {
  const box = await target.boundingBox();
  if (!box) throw new Error("no box");
  return { x: box.x + box.width * fx, y: box.y + box.height * fy };
}

/** Pick the row titled `title` up and carry it over pane `n` at (fx, fy) of its box, not
 * letting go. */
async function carry(page: Page, title: string, n: number, fx: number, fy: number) {
  await binderUp(page);
  const s = await row(page, title).locator(".brow").boundingBox();
  if (!s) throw new Error(`no row ${title}`);
  const cx = s.x + s.width / 2;
  const cy = s.y + s.height / 2;
  await page.mouse.move(cx, cy);
  await page.mouse.down();
  await page.mouse.move(cx + 6, cy, { steps: 2 });
  await page.waitForTimeout(50);
  await expect(page.locator("#pane-drops")).toBeAttached();
  const p = await at(pane(page, n), fx, fy);
  await page.mouse.move(p.x, p.y, { steps: 8 });
}

/** Drop the row titled `title` on pane `n` at (fx, fy). */
async function dropOn(page: Page, title: string, n: number, fx: number, fy: number) {
  await carry(page, title, n, fx, fy);
  await page.mouse.up();
  await expect(page.locator("#pane-drops")).toHaveCount(0);
}

/** Pane `n`'s target while a row is carried over it. */
function target(page: Page, n: number) {
  return page.locator(".pane-drop").nth(n);
}

/** The only pane (drawn with no strip) holds `title`. */
async function alone(page: Page, title: string) {
  await paneCount(page, 1);
  await expect(editorOf(page, 0)).toContainText(`${title} text.`, { timeout: 15_000 });
}

test("a row dropped on a pane's right edge, its bottom edge, or its middle", async ({ page }) => {
  test.setTimeout(180_000);
  const { bookId } = await panesProject(page, "Edges");
  await clickRow(page, "Harbour");
  await alone(page, "Harbour");

  // The right edge: a new pane to the right, holding Cliff, focused.
  await carry(page, "Cliff", 0, 0.9, 0.5);
  await expect(target(page, 0)).toHaveClass(/\bis-right\b/);
  await page.mouse.up();
  await paneCount(page, 2);
  await shows(page, 0, "Harbour");
  await shows(page, 1, "Cliff");
  await focused(page, 1);
  // Nothing moved in the binder.
  await expect(page.locator("#binder > .brows").first().locator(".btitle")).toHaveText(["Edges", "Harbour", "Cliff", "Ford"]);

  // The bottom edge of the left pane: one below it.
  await dropOn(page, "Ines", 0, 0.4, 0.9);
  await paneCount(page, 3);
  await shows(page, 0, "Harbour");
  await shows(page, 1, "Ines");
  await shows(page, 2, "Cliff");
  await focused(page, 1);
  await expect
    .poll(async () => (await storedLayout(page, bookId))?.columns.map((c: { panes: unknown[] }) => c.panes.length))
    .toEqual([2, 1]);

  // Where both are, the right one wins.
  await carry(page, "Tomas", 0, 0.9, 0.9);
  await expect(target(page, 0)).toHaveClass(/\bis-right\b/);
  // The middle: the pane itself.
  const mid = await at(pane(page, 2), 0.4, 0.4);
  await page.mouse.move(mid.x, mid.y, { steps: 6 });
  await expect(target(page, 2)).toHaveClass(/\bis-here\b/);
  await expect(target(page, 0)).not.toHaveClass(/\bis-(right|below|here)\b/);
  await page.mouse.up();
  await paneCount(page, 3);
  await shows(page, 2, "Tomas");
  await focused(page, 2);
  await oneEditorPerDocument(page);
});

test("no edge without room, and a row some pane shows is focused there", async ({ page }) => {
  test.setTimeout(180_000);
  await panesProject(page, "At the cap");
  await clickRow(page, "Harbour");
  await clickRow(page, "Cliff", "Shift");
  await clickRow(page, "Ford", "Shift");
  await paneCount(page, 3);

  // Three columns: the right edge is no target, the bottom edge is.
  await carry(page, "Ines", 1, 0.9, 0.5);
  await expect(target(page, 1)).toHaveClass(/\bis-here\b/);
  await expect(target(page, 1)).not.toHaveClass(/\bis-right\b/);
  const low = await at(pane(page, 1), 0.5, 0.9);
  await page.mouse.move(low.x, low.y, { steps: 4 });
  await expect(target(page, 1)).toHaveClass(/\bis-below\b/);

  // Harbour is open: no targets anywhere, its pane says so, a drop anywhere focuses it.
  await page.mouse.up();
  await paneCount(page, 4);
  await shows(page, 2, "Ines");
  await carry(page, "Harbour", 3, 0.5, 0.9);
  await expect(page.locator(".pane-drop.is-open-here")).toHaveCount(1);
  await expect(target(page, 0)).toHaveClass(/\bis-open-here\b/);
  await expect(target(page, 0).locator(".pd-label")).toHaveText("Open here");
  await expect(page.locator(".pane-drop.is-right, .pane-drop.is-below, .pane-drop.is-here")).toHaveCount(0);
  await page.mouse.up();
  await paneCount(page, 4);
  await focused(page, 0);
  await shows(page, 3, "Ford");
  await oneEditorPerDocument(page);
});

test("a preset closes a pane with unsaved text through its close, and the text is kept", async ({ page }) => {
  test.setTimeout(180_000);
  const { bookId, scenes } = await panesProject(page, "Preset flush");
  await clickRow(page, "Harbour");
  await clickRow(page, "Cliff", "Shift");
  await clickRow(page, "Ford", "Shift");
  await paneCount(page, 3);
  await typeIn(page, 2, " Typed just now.");
  // Inside the debounce: Harbour's pane focused, then Single.
  await page.keyboard.press("Control+Alt+ArrowLeft");
  await page.keyboard.press("Control+Alt+ArrowLeft");
  await focused(page, 0);
  await preset(page, "Single");
  await paneCount(page, 1);
  await alone(page, "Harbour");
  await expect.poll(() => serverText(page, bookId, "chapters", scenes[2]), { timeout: 30_000 }).toContain("Typed just now.");

  // Side by side: one more place, filled by the POV follow pane.
  await preset(page, "Side by side");
  await paneCount(page, 2);
  await shows(page, 0, "Harbour");
  await expect(pane(page, 1).locator(".pane-badge.is-follow")).toBeVisible();
  await expect.poll(async () => (await storedLayout(page, bookId))?.columns[1]?.panes[0].follow).toBe("pov");
  await expect(page.locator('#preset-pop')).toHaveCount(0);
});

test("a preset never fills a place with what a kept pane shows or follows", async ({ page }) => {
  test.setTimeout(180_000);
  const { bookId, scenes } = await panesProject(page, "Preset fills");
  await clickRow(page, "Harbour");
  await alone(page, "Harbour");
  await setPov(page, 0, "Ines");
  const ines = (await serverNotes(page, bookId, ["Ines"])).find((n) => n.title === "Ines")!.id as string;
  // The scene, and its POV followed beside it.
  await openWith(page, bookId, [{ view: { node: scenes[0] } }, { view: { node: ines }, follow: "pov" }], {
    focus: 1,
    source: 1,
  });
  await shows(page, 0, "Harbour");
  await shows(page, 1, "Ines");
  await preset(page, "Three columns");
  await paneCount(page, 3);
  // Kept in reading order; the POV place skipped (a kept pane follows it), the timeline's filled.
  await shows(page, 0, "Harbour");
  await shows(page, 1, "Ines");
  await expect(pane(page, 2).locator("#timeline-pane")).toBeVisible();
  await expect
    .poll(async () =>
      (await storedLayout(page, bookId))?.columns.map((c: { panes: { follow?: string }[] }) => c.panes[0].follow ?? null),
    )
    .toEqual([null, "pov", "when"]);
  // Again: nothing new is made, nothing shown twice.
  await preset(page, "Three columns");
  await paneCount(page, 3);
  await expect(page.locator("#timeline-pane")).toHaveCount(1);
  await expect(page.locator(".pane-badge.is-follow")).toHaveCount(2);
  await oneEditorPerDocument(page);
});

test("by keyboard alone: split, open right or below, presets, close and follow", async ({ page }) => {
  test.setTimeout(180_000);
  const { bookId } = await panesProject(page, "Keys");
  await clickRow(page, "Harbour");
  await alone(page, "Harbour");
  await setPov(page, 0, "Ines");
  await editorOf(page, 0).locator("[data-pm-editor]").click();

  // Ctrl+Alt+Shift+→: an empty pane right of the focused one.
  await page.keyboard.press("Control+Alt+Shift+ArrowRight");
  await paneCount(page, 2);
  await focused(page, 1);
  await expect(pane(page, 1).locator(".pane-empty")).toBeVisible();
  // Ctrl+Alt+Shift+↓: an empty pane below the focused one.
  await page.keyboard.press("Control+Alt+Shift+ArrowDown");
  await paneCount(page, 3);
  await focused(page, 2);
  await expect(pane(page, 2).locator(".pane-empty")).toBeVisible();
  await expect.poll(async () => (await storedLayout(page, bookId))?.columns[1]?.panes.length).toBe(2);
  // Ctrl+Alt+W held down: the system repeats it, and one pane goes, not every one.
  await page.keyboard.down("Control");
  await page.keyboard.down("Alt");
  await page.keyboard.down("KeyW");
  await page.keyboard.down("KeyW");
  await page.keyboard.down("KeyW");
  await page.keyboard.up("KeyW");
  await page.keyboard.up("Alt");
  await page.keyboard.up("Control");
  await paneCount(page, 2);
  await focused(page, 1);
  // Ctrl+Alt+W again: it goes.
  await page.keyboard.press("Control+Alt+KeyW");
  await paneCount(page, 1);
  await focused(page, 0);

  // A row's ⋯ menu, by keys: Open in new pane ▸ Below.
  await returnChrome(page);
  await binderUp(page);
  const more = row(page, "Cliff").locator(".bmore");
  await more.focus();
  await page.keyboard.press("Enter");
  const below = page.locator("#binder .bmenu .bmi", { hasText: /^Below$/ });
  await below.focus();
  await page.keyboard.press("Enter");
  await paneCount(page, 2);
  await shows(page, 1, "Cliff");
  await focused(page, 1);
  await expect.poll(async () => (await storedLayout(page, bookId))?.columns.length).toBe(1);

  // Ctrl+Alt+↑ back to Harbour, then Ctrl+Alt+Shift+↓ and Ctrl+Alt+W again.
  await editorOf(page, 1).locator("[data-pm-editor]").click();
  await page.keyboard.press("Control+Alt+ArrowUp");
  await focused(page, 0);

  // The Layout tool by keys: Three columns.
  await (await layoutTool(page)).focus();
  await page.keyboard.press("Enter");
  // Each preset's name fits its button (found on the desktop: they ran into each other).
  const fits = await page.locator("#preset-pop .preset").evaluateAll((els) =>
    els.map((el) => {
      const name = el.querySelector(".preset-name") as HTMLElement;
      return name.scrollWidth <= el.clientWidth;
    }),
  );
  expect(fits).toEqual([true, true, true, true]);
  const three = page.locator('#preset-pop .preset[aria-label="Layout: Three columns"]');
  await three.focus();
  await page.keyboard.press(" ");
  await paneCount(page, 3);
  await shows(page, 0, "Harbour");
  await focused(page, 0);

  // The letters do what the arrows do, for a system that keeps the arrows (GNOME).
  await editorOf(page, 0).locator("[data-pm-editor]").click();
  await focused(page, 0);
  await page.keyboard.press("Control+Alt+KeyK");
  await focused(page, 1);
  await page.keyboard.press("Control+Alt+KeyH");
  await focused(page, 0);

  // Ctrl+Alt+F on the follow pane: it stops following; again: it follows the POV.
  await crumbOf(page, 2).click();
  await page.keyboard.press("Control+Alt+KeyF");
  await expect(pane(page, 2).locator(".pane-badge.is-follow")).toHaveCount(0);
  await page.keyboard.press("Control+Alt+KeyF");
  await expect(pane(page, 2).locator(".pane-badge.is-follow")).toBeVisible();
  await oneEditorPerDocument(page);
});

test("the letter chords split and close where the arrows are the system's", async ({ page }) => {
  test.setTimeout(180_000);
  await panesProject(page, "Letters");
  await clickRow(page, "Harbour");
  await alone(page, "Harbour");
  await editorOf(page, 0).locator("[data-pm-editor]").click();
  await page.keyboard.press("Control+Alt+Shift+KeyK");
  await paneCount(page, 2);
  await focused(page, 1);
  await page.keyboard.press("Control+Alt+Shift+KeyJ");
  await paneCount(page, 3);
  await focused(page, 2);
  await page.keyboard.press("Control+Alt+KeyU");
  await focused(page, 1);
  await page.keyboard.press("Control+Alt+KeyJ");
  await focused(page, 2);
  await page.keyboard.press("Control+Alt+KeyH");
  await focused(page, 0);
  await page.keyboard.press("Control+Alt+KeyK");
  await focused(page, 1);
});

test("a row drawn again mid-drag (renamed on another device) still ends the drag", async ({ page }) => {
  test.setTimeout(180_000);
  const { bookId, scenes } = await panesProject(page, "Redrawn");
  await clickRow(page, "Harbour");
  await alone(page, "Harbour");
  await carry(page, "Cliff", 0, 0.5, 0.5);
  await expect(page.locator(".pane-drop.is-here")).toHaveCount(1);
  // Another device renames Cliff; this page hears it at its next project round, and the
  // row being dragged is drawn again (its `ondragend` with the old one).
  const res = await page.request.put(`/api/books/${bookId}/chapters/${scenes[1]}`, { data: { title: "Cliff two" } });
  expect(res.ok()).toBeTruthy();
  await expect(row(page, "Cliff two")).toHaveCount(1, { timeout: 60_000 });
  // Let go over the binder's foot: no pane, no row.
  const foot = await at(page.locator(".book-sidebar"), 0.5, 0.97);
  await page.mouse.move(foot.x, foot.y, { steps: 6 });
  await page.mouse.up();
  await expect(page.locator("#pane-drops")).toHaveCount(0);
  // A press reaches the pane again.
  const mid = await at(pane(page, 0), 0.5, 0.5);
  const hit = await page.evaluate(({ x, y }) => document.elementFromPoint(x, y)?.className ?? "", mid);
  expect(String(hit)).not.toContain("pane-drop");
  await paneCount(page, 1);
});

test("AltGr text (Windows sends it as Ctrl+Alt) is typed, not taken as a pane key", async ({ page }) => {
  test.setTimeout(180_000);
  await panesProject(page, "AltGr");
  await clickRow(page, "Harbour");
  await clickRow(page, "Cliff", "Shift");
  await paneCount(page, 2);
  await editorOf(page, 1).locator("[data-pm-editor]").click();
  await focused(page, 1);
  // A Czech, Slovak, Hungarian or Croatian AltGr+W types `|`, AltGr+F `[`, as Windows
  // Chrome reports them.
  await page.evaluate(() => {
    const target = document.activeElement ?? document.body;
    // …and an accented letter some layout types with AltGr on a pane key's place.
    for (const [key, code] of [["|", "KeyW"], ["[", "KeyF"], ["å", "KeyW"], ["é", "KeyF"], ["ł", "KeyH"]]) {
      target.dispatchEvent(new KeyboardEvent("keydown", { key, code, ctrlKey: true, altKey: true, bubbles: true, cancelable: true }));
      target.dispatchEvent(new KeyboardEvent("keyup", { key, code, ctrlKey: true, altKey: true, bubbles: true }));
    }
  });
  await page.waitForTimeout(300);
  await paneCount(page, 2);
  await focused(page, 1);
  await expect(pane(page, 1).locator(".pane-badge.is-follow")).toHaveCount(0);
});

test("the keyboard: a row's ⋯ shows while it has it, and Escape from the presets gives it back", async ({ page }) => {
  test.setTimeout(180_000);
  await panesProject(page, "Focus");
  await clickRow(page, "Harbour");
  await alone(page, "Harbour");
  await editorOf(page, 0).locator("[data-pm-editor]").click();
  await page.keyboard.press("Control+Alt+Shift+ArrowRight");
  await paneCount(page, 2);
  // Out of the pointer's way, so only the keyboard can show the ⋯.
  await page.mouse.move(2, 2);
  await binderUp(page);
  const more = row(page, "Cliff").locator(".bmore");
  await more.focus();
  await page.keyboard.press("Shift+Tab");
  await page.keyboard.press("Tab");
  await expect(more).toBeFocused();
  await expect(more).toHaveCSS("opacity", "1");
  await returnChrome(page);
  const tool = await layoutTool(page);
  await tool.focus();
  await page.keyboard.press("Enter");
  // The keyboard is in the presets (on the one in use).
  await expect(page.locator('#preset-pop .preset[aria-label="Layout: Side by side"]')).toBeFocused();
  await page.keyboard.press("Escape");
  await expect(page.locator("#preset-pop")).toHaveCount(0);
  await expect(tool).toBeFocused();
});
