import { test, expect, Page } from "@playwright/test";
import {
  addChapter,
  createBook,
  importChapters,
  openChapter,
  registerNewUser,
  returnChrome,
  typeInEditor,
} from "./helpers";
import { clickRow, panesProject, ready, shows, typeIn } from "./panes-helpers";

/**
 * Chrome fade-away while typing in the chapter editor.
 *
 * `.book-workspace.is-writing` / `.editor-layout.is-writing` are set for as
 * long as the author is actively typing (see `editor_writing` in
 * `pages/book/mod.rs`) unless the per-device "While writing, hide" picker (Typography
 * pane, `#pw-chrome-fade`) says "Nothing". With "Sidebar only" the sidebar (and beside
 * panes the tools rail) goes and everything of the editor's stays, and only a reach for
 * the sidebar brings it back. By default, on desktop (>= 769px, the
 * default Playwright viewport used here) the `.book-sidebar` (276px) and,
 * when open, the `.editor-feedback-sidebar` (300px) collapse all the way to
 * zero width over a 320ms transition (`--pw-dur-slow`) so `.editor-content`
 * re-centers on the viewport; the `.editor-topbar` and `.toolbar` collapse to
 * zero height the same way (fading with opacity too), and so does the "Notes
 * here" row (`.chapter-backlinks`) when a chapter has any. `.editor-footer`
 * (word count + save indicator) stays fully visible and interactive
 * throughout.
 *
 * The chrome comes back on Escape, or on a pointer move into a *reveal zone*
 * near where the collapsed chrome lives at rest — a strip down the left edge,
 * a band across the top, a strip down the right edge (see
 * `pages/book/chrome_zone.rs`) — unless it is over the text there, which the chrome would
 * move from under it; pushed on past the window's edge it counts again. A move that stays over the prose in the
 * middle of the screen is a no-op — that's the whole point: reading back what
 * you just typed shouldn't un-collapse the chrome out from under you. There
 * is no idle-return timer, so once collapsed it stays collapsed indefinitely
 * while the author keeps typing, reads over the prose, or simply stops
 * touching the mouse.
 */

/** The sidebar's width when it is showing: the binder's. */
const RESTING = "276px";

const bookWorkspace = (page: Page) => page.locator(".book-workspace");
const editorLayout = (page: Page) => page.locator(".editor-layout");
const bookSidebar = (page: Page) => page.locator(".book-sidebar");
const editorTopbar = (page: Page) => page.locator(".editor-topbar");
// `.toolbar` is shared with the (always-mounted, hidden) note editor's own
// toolbar — scope to the chapter editor's `.editor-layout` the same way
// `editorContent` above scopes `.editor-content` to `#editor-main`.
const toolbar = (page: Page) => page.locator(".editor-layout .toolbar");
const editorFooter = (page: Page) => page.locator(".editor-footer");
// `.editor-content` is shared with the (always-mounted, hidden) note editor's
// `#note-editor-main` — scope to the chapter editor's own id.
const editorContent = (page: Page) => page.locator("#editor-main.editor-content");

/** Set up a book with one chapter open in the editor, ready to type into. */
async function openFreshChapter(page: Page) {
  await registerNewUser(page);
  await createBook(page, "Chrome Collapse Novel");
  await addChapter(page, "Chapter One");
  await openChapter(page, "Chapter One");
}

test("typing collapses the sidebar and centers the prose, and it stays collapsed past the old idle window", async ({
  page,
}) => {
  await openFreshChapter(page);

  await typeInEditor(page, "The chrome should get out of the way now.");

  await expect(bookWorkspace(page)).toHaveClass(/is-writing/);
  await expect(editorLayout(page)).toHaveClass(/is-writing/);

  // Past the 320ms width/opacity transition.
  await expect.poll(async () => bookSidebar(page).evaluate((el) => getComputedStyle(el).width)).toBe("0px");

  // The footer (word count + save indicator) stays fully visible the whole time.
  await expect(editorFooter(page)).toBeVisible();
  await expect(editorFooter(page)).toHaveCSS("opacity", "1");

  // With the sidebar gone, the prose column re-centers on the viewport rather
  // than staying offset into the space the sidebar used to occupy.
  const viewport = page.viewportSize();
  if (!viewport) throw new Error("no viewport size reported");
  await expect
    .poll(async () => {
      const box = await editorContent(page).boundingBox();
      if (!box) return NaN;
      const boxCenter = box.x + box.width / 2;
      return Math.abs(boxCenter - viewport.width / 2);
    })
    .toBeLessThan(8);

  // No idle timer brings the chrome back on its own — wait well past the old
  // 2.5s idle window and confirm the chrome is still collapsed.
  await page.waitForTimeout(3500);
  await expect(bookWorkspace(page)).toHaveClass(/is-writing/);
  await expect(editorLayout(page)).toHaveClass(/is-writing/);
  await expect.poll(async () => bookSidebar(page).evaluate((el) => getComputedStyle(el).width)).toBe("0px");
});

test("the topbar and toolbar collapse to zero height while writing, and restore on reveal", async ({ page }) => {
  await openFreshChapter(page);

  // Comfortably non-zero at rest.
  const restHeight = await editorTopbar(page).evaluate((el) => getComputedStyle(el).height);
  expect(parseFloat(restHeight)).toBeGreaterThan(10);

  await typeInEditor(page, "Shrink, topbar and toolbar.");
  await expect(editorLayout(page)).toHaveClass(/is-writing/);

  await expect.poll(async () => editorTopbar(page).evaluate((el) => getComputedStyle(el).height)).toBe("0px");
  await expect.poll(async () => toolbar(page).evaluate((el) => getComputedStyle(el).height)).toBe("0px");

  await returnChrome(page);
  await expect
    .poll(async () => editorTopbar(page).evaluate((el) => getComputedStyle(el).height))
    .not.toBe("0px");
  await expect.poll(async () => toolbar(page).evaluate((el) => getComputedStyle(el).height)).not.toBe("0px");
});

test("Escape brings the chrome back immediately", async ({ page }) => {
  await openFreshChapter(page);

  await typeInEditor(page, "Escape should restore the chrome.");
  await expect(bookWorkspace(page)).toHaveClass(/is-writing/);

  await page.keyboard.press("Escape");

  await expect(bookWorkspace(page)).not.toHaveClass(/is-writing/);
  await expect(editorLayout(page)).not.toHaveClass(/is-writing/);
  await expect.poll(async () => bookSidebar(page).evaluate((el) => getComputedStyle(el).width)).toBe(RESTING);
});

test("moving the mouse over the prose does not bring the chrome back", async ({ page }) => {
  await openFreshChapter(page);

  // Click (to focus the editor surface) and only THEN type, so the click's own
  // pointer position doesn't count as "the" mouse move the assertions below
  // need to be distinct from.
  const surface = page.locator("#editor-main [data-pm-editor]");
  await surface.click();
  await page.keyboard.type("Reading this back should not restore the chrome.");

  await expect(bookWorkspace(page)).toHaveClass(/is-writing/);

  const viewport = page.viewportSize();
  if (!viewport) throw new Error("no viewport size reported");
  // Well clear of the left/top/right reveal zones (see `chrome_zone.rs`:
  // 56px edge strips, a 160px top band) — squarely in the prose.
  await page.mouse.move(viewport.width / 2, viewport.height / 2);
  await page.mouse.move(viewport.width / 2 - 40, viewport.height / 2 + 60);

  await expect(bookWorkspace(page)).toHaveClass(/is-writing/);
  await expect(editorLayout(page)).toHaveClass(/is-writing/);
  await expect.poll(async () => bookSidebar(page).evaluate((el) => getComputedStyle(el).width)).toBe("0px");
});

test("moving the mouse into an edge reveal zone brings the chrome back", async ({ page }) => {
  await openFreshChapter(page);

  const surface = page.locator("#editor-main [data-pm-editor]");
  await surface.click();
  await page.keyboard.type("Reaching for the sidebar should restore the chrome.");
  await expect(bookWorkspace(page)).toHaveClass(/is-writing/);

  // Inside the left-edge strip (x <= 56px).
  await page.mouse.move(20, 400);

  await expect(bookWorkspace(page)).not.toHaveClass(/is-writing/);
  await expect(editorLayout(page)).not.toHaveClass(/is-writing/);
  await expect.poll(async () => bookSidebar(page).evaluate((el) => getComputedStyle(el).width)).toBe(RESTING);
});

test("moving the mouse into the top band brings the chrome back", async ({ page }) => {
  await openFreshChapter(page);

  const surface = page.locator("#editor-main [data-pm-editor]");
  await surface.click();
  await page.keyboard.type("Reaching for the toolbar should restore the chrome.");
  await expect(bookWorkspace(page)).toHaveClass(/is-writing/);

  const viewport = page.viewportSize();
  if (!viewport) throw new Error("no viewport size reported");
  // Inside the top band (y <= 160px), away from either edge strip.
  await page.mouse.move(viewport.width / 2, 30);

  await expect(bookWorkspace(page)).not.toHaveClass(/is-writing/);
  await expect(editorLayout(page)).not.toHaveClass(/is-writing/);
});

/** Pick what goes while writing, in the Typography pane (`"1"` both, `"sidebar"`, `"0"`). */
async function choose(page: Page, value: "1" | "sidebar" | "0") {
  await returnChrome(page);
  await page.locator('.ws-tools .tool[data-tip="Typography"]').click();
  await page.locator("#pw-chrome-fade").selectOption(value);
}

const height = (at: ReturnType<typeof toolbar>) => at.evaluate((el) => el.getBoundingClientRect().height);
const proseTop = async (page: Page) => (await page.locator("#editor-main [data-pm-editor] p").first().boundingBox())!.y;

/** Only the sidebar is gone: the header and toolbar are as they were, and take a press. */
async function onlyTheSidebarIsGone(page: Page) {
  await expect(bookWorkspace(page)).toHaveClass(/is-writing/);
  await expect(editorLayout(page)).not.toHaveClass(/is-writing/);
  await expect.poll(() => bookSidebar(page).evaluate((el) => getComputedStyle(el).width)).toBe("0px");
  for (const bar of [editorTopbar(page), toolbar(page)]) {
    await expect(bar).toHaveCSS("opacity", "1");
    await expect(bar).toHaveCSS("pointer-events", "auto");
  }
}

test("nothing to hide: typing collapses nothing", async ({ page }) => {
  await openFreshChapter(page);
  await expect(bookSidebar(page)).toBeVisible();

  await typeInEditor(page, "Turn the fade off.");
  await expect(bookWorkspace(page)).toHaveClass(/is-writing/);
  await choose(page, "0");

  await openChapter(page, "Chapter One");
  await typeInEditor(page, " Nothing should collapse now.");
  await page.waitForTimeout(500);
  await expect(bookWorkspace(page)).not.toHaveClass(/is-writing/);
  await expect(editorLayout(page)).not.toHaveClass(/is-writing/);
  await expect.poll(async () => bookSidebar(page).evaluate((el) => getComputedStyle(el).width)).toBe(RESTING);
});

test("sidebar only: the toolbar stays, the prose does not move down or up, and using it brings nothing back", async ({
  page,
}) => {
  await openFreshChapter(page);
  await choose(page, "sidebar");
  await openChapter(page, "Chapter One");
  await typeInEditor(page, "A first line.");
  await returnChrome(page);
  const bars = [await height(editorTopbar(page)), await height(toolbar(page))];
  const top = await proseTop(page);

  await page.keyboard.type(" And more.");
  await onlyTheSidebarIsGone(page);
  // Past the transition.
  await page.waitForTimeout(500);
  expect([await height(editorTopbar(page)), await height(toolbar(page))]).toEqual(bars);
  expect(Math.abs((await proseTop(page)) - top)).toBeLessThan(1);

  // The first button of the toolbar is at the window's left edge now: a trip to it, and a
  // press, is not a reach for the sidebar. Nor is one anywhere else along the top or right.
  const first = toolbar(page).locator(".rinch-action-icon").first();
  const at = (await first.boundingBox())!;
  expect(at.x).toBeLessThan(56);
  await page.mouse.move(at.x + at.width / 2, at.y + at.height / 2, { steps: 4 });
  await onlyTheSidebarIsGone(page);
  await first.click();
  await onlyTheSidebarIsGone(page);
  const viewport = page.viewportSize()!;
  await page.mouse.move(viewport.width / 2, 20);
  await page.mouse.move(viewport.width - 10, 400);
  await onlyTheSidebarIsGone(page);

  // The left edge below the toolbar is.
  await page.mouse.move(20, 400);
  await expect(bookWorkspace(page)).not.toHaveClass(/is-writing/);
  await expect.poll(() => bookSidebar(page).evaluate((el) => getComputedStyle(el).width)).toBe(RESTING);

  // And Escape.
  await typeInEditor(page, " Again.");
  await onlyTheSidebarIsGone(page);
  await returnChrome(page);
  await expect.poll(() => bookSidebar(page).evaluate((el) => getComputedStyle(el).width)).toBe(RESTING);
});

test("the choice stays across a reload (per-device, not per-session), each of the three", async ({ page }) => {
  test.setTimeout(90_000);
  await openFreshChapter(page);
  for (const value of ["sidebar", "0", "1"] as const) {
    await choose(page, value);
    // Give the fire-and-forget local-storage write (`crate::chrome_settings::persist`) a
    // moment to land before the reload that would otherwise race it.
    await page.waitForTimeout(500);
    await page.reload();
    await openChapter(page, "Chapter One");
    await typeInEditor(page, `Kept ${value}.`);
    if (value === "sidebar") {
      await onlyTheSidebarIsGone(page);
    } else if (value === "0") {
      await page.waitForTimeout(500);
      await expect(bookWorkspace(page)).not.toHaveClass(/is-writing/);
    } else {
      await expect(editorLayout(page)).toHaveClass(/is-writing/);
      await expect.poll(() => height(toolbar(page))).toBe(0);
    }
    await returnChrome(page);
    await page.locator('.ws-tools .tool[data-tip="Typography"]').click();
    await expect(page.locator("#pw-chrome-fade")).toHaveValue(value);
    await openChapter(page, "Chapter One");
  }
});

test("on a phone, sidebar only keeps the header and toolbar while writing", async ({ page }) => {
  await openFreshChapter(page);
  await choose(page, "sidebar");
  await openChapter(page, "Chapter One");
  await page.setViewportSize({ width: 390, height: 800 });
  await typeInEditor(page, "Thumbs.");
  await expect(bookWorkspace(page)).toHaveClass(/is-writing/);
  await expect(editorLayout(page)).not.toHaveClass(/is-writing/);
  await expect(editorTopbar(page)).toHaveCSS("opacity", "1");
  await expect(toolbar(page)).toHaveCSS("opacity", "1");
});

test("beside another pane, sidebar only keeps each pane's strip, header and toolbar", async ({ page }) => {
  test.setTimeout(120_000);
  await panesProject(page, "Keep The Bars");
  await clickRow(page, "Harbour");
  await ready(page, 0);
  await clickRow(page, "Cliff", "Shift");
  await shows(page, 1, "Cliff");

  const on = page.locator(".pane.on");
  const panes = [page.locator(".pane-strip").first(), on.locator(".editor-topbar:visible"), on.locator(".toolbar:visible")];

  // By default they fade with the sidebar.
  await typeIn(page, 1, " Both.");
  await expect(bookWorkspace(page)).toHaveClass(/is-writing/);
  for (const bar of panes) await expect(bar).toHaveCSS("opacity", "0");
  await expect(bookSidebar(page)).toHaveCSS("opacity", "0");

  await choose(page, "sidebar");
  await clickRow(page, "Cliff");
  await shows(page, 1, "Cliff");
  await typeIn(page, 1, " Sidebar only.");
  await expect(bookWorkspace(page)).toHaveClass(/is-writing/);
  await expect(bookSidebar(page)).toHaveCSS("opacity", "0");
  for (const bar of panes) await expect(bar).toHaveCSS("opacity", "1");

  // The toolbar is used without the sidebar coming back.
  await on.locator(".toolbar:visible .rinch-action-icon").first().click();
  await expect(bookWorkspace(page)).toHaveClass(/is-writing/);
  // The sidebar keeps its place beside panes: the top of it is a reach too.
  await page.mouse.move(20, 30);
  await expect(bookWorkspace(page)).not.toHaveClass(/is-writing/);
  await expect(bookSidebar(page)).toHaveCSS("opacity", "1");
});

test("sidebar only, mid-writing, at 1440px", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await registerNewUser(page);
  const bookId = await createBook(page, "The Harbour Log");
  await importChapters(page, bookId, [
    { title: "Harbour", paragraphs: Array.from({ length: 8 }, () => "The tide came in over the flats while the lamps were still lit.") },
  ]);
  await openChapter(page, "Harbour");
  await choose(page, "sidebar");
  await openChapter(page, "Harbour");
  await typeInEditor(page, " Writing now.");
  await onlyTheSidebarIsGone(page);
  await page.waitForTimeout(600);
  if (process.env.SHOT_DIR) await page.screenshot({ path: `${process.env.SHOT_DIR}/sidebar-only-1440.png` });
});

/** A chapter that fills the window, typed in, its chrome gone: the text is under the top band. */
async function writingInALongChapter(page: Page) {
  await registerNewUser(page);
  const bookId = await createBook(page, "Long Lines");
  await importChapters(page, bookId, [
    { title: "Long", paragraphs: Array.from({ length: 60 }, (_, i) => `Line ${i + 1} of the harbour log.`) },
  ]);
  await openChapter(page, "Long");
  await expect(line(page, 5)).toBeVisible();
  await line(page, 5).click();
  await page.keyboard.type("x");
  await expect(bookWorkspace(page)).toHaveClass(/is-writing/);
  await expect.poll(() => editorTopbar(page).evaluate((el) => getComputedStyle(el).height)).toBe("0px");
}

/** The nth paragraph (from 1). */
const line = (page: Page, n: number) => page.locator("#editor-main [data-pm-editor] p").nth(n - 1);

/** The middle of the first line of text wholly below the window's top, inside the top band. */
async function lineInTheTopBand(page: Page) {
  const box = await line(page, 1).boundingBox();
  if (!box) throw new Error("no first line");
  const at = { x: box.x + 60, y: box.y + box.height / 2 };
  expect(at.y).toBeLessThan(160);
  return at;
}

test("a press on a line near the top puts the caret in that line", async ({ page }) => {
  // The pointer on its way there used to bring the chrome back, which moved the text: the
  // press landed on the toolbar, or on another line.
  await writingInALongChapter(page);
  const at = await lineInTheTopBand(page);
  await page.mouse.move(at.x, at.y, { steps: 3 });
  await page.waitForTimeout(200); // a hand's pause before the press
  await page.mouse.down();
  await page.mouse.up();
  await page.keyboard.type("@@");
  await expect(line(page, 1)).toContainText("@@");
});

test("pushing the pointer past the text to the window's edge brings the chrome back", async ({ page }) => {
  await writingInALongChapter(page);
  const at = await lineInTheTopBand(page);
  await page.mouse.move(at.x, at.y);
  await page.waitForTimeout(400);
  await expect(bookWorkspace(page)).toHaveClass(/is-writing/);
  await page.mouse.move(at.x, 0);
  await expect(bookWorkspace(page)).not.toHaveClass(/is-writing/);
});

test("the pointer leaving the window over the text brings the chrome back", async ({ page }) => {
  await writingInALongChapter(page);
  const at = await lineInTheTopBand(page);
  await page.mouse.move(at.x, at.y);
  await expect(bookWorkspace(page)).toHaveClass(/is-writing/);
  // What the browser sends as the pointer goes out by the top, faster than a move is heard.
  await page.locator("#editor-main [data-pm-editor]").evaluate((el) =>
    el.dispatchEvent(new PointerEvent("pointerout", { bubbles: true, pointerType: "mouse", relatedTarget: null })),
  );
  await expect(bookWorkspace(page)).not.toHaveClass(/is-writing/);
});

test("a finger's tap on a line near the top puts the caret there and brings the chrome back", async ({ browser }) => {
  const context = await browser.newContext({ viewport: { width: 1000, height: 800 }, hasTouch: true });
  const page = await context.newPage();
  await writingInALongChapter(page);
  const at = await lineInTheTopBand(page);
  await page.touchscreen.tap(at.x, at.y);
  await expect(bookWorkspace(page)).not.toHaveClass(/is-writing/);
  await page.waitForTimeout(400);
  await page.keyboard.type("@@");
  await expect(line(page, 1)).toContainText("@@");
  await context.close();
});
