import { test, expect, Locator, Page } from "@playwright/test";
import { addChapter, createBook, createNote, importChapters, noteRow, openChapter, registerNewUser, typeInEditor } from "./helpers";
import { binderUp, clickRow, editorOf, panesProject, ready, shows, typeIn } from "./panes-helpers";

/**
 * The collapse buttons of the sidebar, the header and the toolbar (`pages/book/bars_model.rs`):
 * nothing hides by itself; a collapsed bar gives its room to the text and leaves a handle,
 * where the pointer or the keyboard brings it up over the text, and a press expands it.
 */

const KEY = "chrome/v2/collapsed";
type Bar = "sidebar" | "header" | "toolbar";

const editor = (page: Page) => page.locator(".editor-layout");
const surface = (page: Page) => page.locator("#editor-main [data-pm-editor]");
/** The bar itself, in the scene's editor. */
const bar = (page: Page, which: Bar) =>
  which === "sidebar" ? page.locator(".book-sidebar") : editor(page).locator(`.${which}-slot > .bar`);
const handle = (page: Page, which: Bar) =>
  (which === "sidebar" ? page.locator(".book-workspace") : editor(page)).getByRole("button", {
    name: `Expand ${which}`,
    exact: true,
  }).and(page.locator(".bar-handle"));
const collapse = (page: Page, which: Bar) =>
  bar(page, which).getByRole("button", { name: `Collapse ${which}`, exact: true });

async function collapseAll(page: Page) {
  for (const which of ["sidebar", "header", "toolbar"] as const) {
    await collapse(page, which).click();
    await expect(bar(page, which)).toBeHidden();
    await expect(handle(page, which)).toBeVisible();
  }
}

/** Off every bar and handle. */
async function away(page: Page) {
  const { width, height } = page.viewportSize()!;
  await page.mouse.move(width / 2, height * 0.7);
}

const top = async (at: Locator) => (await at.boundingBox())!.y;
const line = (page: Page, n: number) => surface(page).locator("p").nth(n - 1);

/** A long scene, open; every paragraph several lines. */
async function longScene(page: Page, viewport = { width: 1440, height: 900 }) {
  await page.setViewportSize(viewport);
  await registerNewUser(page);
  const bookId = await createBook(page, "Long Lines");
  await importChapters(page, bookId, [
    {
      title: "Long",
      paragraphs: Array.from(
        { length: 60 },
        (_, i) => `Line ${i + 1} of the harbour log. ${"The tide came in over the flats while the lamps were still lit. ".repeat(4)}`,
      ),
    },
  ]);
  await openChapter(page, "Long");
  await expect(line(page, 5)).toBeVisible();
  await expect(editor(page).locator("[data-pm-readonly]")).toHaveCount(0);
  return bookId;
}

/** The first paragraph in sight, by number. */
const firstInSight = (page: Page) =>
  page.evaluate(() => {
    const view = document.querySelector(".editor-layout .editor-scroll")!.getBoundingClientRect();
    const ps = [...document.querySelectorAll("#editor-main [data-pm-editor] p")];
    return ps.findIndex((p) => p.getBoundingClientRect().bottom > view.top + 1) + 1;
  });

test("nothing hides while writing, and what used to fade by choice is not asked about", async ({ page }) => {
  await page.addInitScript(() => localStorage.setItem("chrome/v1/fade", "1"));
  await registerNewUser(page);
  await createBook(page, "Chrome Collapse Novel");
  await addChapter(page, "Chapter One");
  await openChapter(page, "Chapter One");
  await typeInEditor(page, "The chrome stays where it is.");
  await page.waitForTimeout(500);
  for (const which of ["sidebar", "header", "toolbar"] as const) {
    await expect(bar(page, which)).toBeVisible();
    await expect(bar(page, which)).toHaveCSS("opacity", "1");
    await expect(handle(page, which)).toBeHidden();
    await expect(collapse(page, which)).toHaveAttribute("aria-expanded", "true");
  }
  await page.locator("#tool-typography").click();
  await expect(page.locator("#font-preview")).toBeVisible();
  await expect(page.getByText("While writing, hide")).toHaveCount(0);
});

test("each bar collapses, gives its room to the text, and is as it was left after a reload", async ({ page }) => {
  await longScene(page);
  const room = () => editor(page).locator(".editor-scroll").boundingBox();
  let was = (await room())!;
  await collapse(page, "sidebar").click();
  await expect(bar(page, "sidebar")).toBeHidden();
  await expect.poll(async () => (await room())!.width - was.width).toBeGreaterThan(250);
  let now = (await room())!;
  for (const which of ["header", "toolbar"] as const) {
    was = now;
    await collapse(page, which).click();
    await expect(bar(page, which)).toBeHidden();
    await page.waitForTimeout(200);
    now = (await room())!;
    expect(now.height - was.height).toBeGreaterThan(20);
  }
  expect(await page.evaluate((k) => localStorage.getItem(k), KEY)).toBe("sidebar,header,toolbar");

  await page.reload();
  await expect(line(page, 1)).toBeVisible();
  for (const which of ["sidebar", "header", "toolbar"] as const) {
    await expect(bar(page, which)).toBeHidden();
    await expect(handle(page, which)).toHaveAttribute("aria-expanded", "false");
    // A press on what is left brings it back for good.
    await handle(page, which).click();
    await expect(bar(page, which)).toBeVisible();
    await expect(handle(page, which)).toBeHidden();
    await away(page);
    await page.waitForTimeout(400);
    await expect(bar(page, which)).toBeVisible();
  }
  expect(await page.evaluate((k) => localStorage.getItem(k), KEY)).toBe("");
});

test("the pointer on a handle brings its bar up over the text, which does not move; off it, it goes", async ({ page }) => {
  await longScene(page);
  await collapseAll(page);
  await away(page);
  for (const which of ["sidebar", "header", "toolbar"] as const) {
    const before = await line(page, 2).boundingBox();
    // Passing over is not resting.
    await handle(page, which).hover();
    await away(page);
    await page.waitForTimeout(300);
    await expect(bar(page, which)).toBeHidden();

    await handle(page, which).hover();
    await expect(bar(page, which)).toBeVisible();
    expect(await line(page, 2).boundingBox()).toEqual(before);
    // It stays under the pointer.
    const box = (await bar(page, which).boundingBox())!;
    await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2, { steps: 5 });
    await page.waitForTimeout(500);
    await expect(bar(page, which)).toBeVisible();
    await away(page);
    await expect(bar(page, which)).toBeHidden();
    expect(await line(page, 2).boundingBox()).toEqual(before);
  }
});

test("a toolbar that is up is used without losing the caret, and typing goes on", async ({ page }) => {
  await longScene(page);
  await collapse(page, "toolbar").click();
  await line(page, 3).click();
  await page.keyboard.press("End");
  await page.keyboard.type("AA");
  await handle(page, "toolbar").hover();
  await bar(page, "toolbar").locator("[title^=Bold]").click();
  await page.keyboard.type("BB");
  await expect(line(page, 3).locator("strong")).toHaveText("BB");
  // Expanded and collapsed again with the caret in the text: not a keystroke lost.
  await bar(page, "toolbar").getByRole("button", { name: "Expand toolbar" }).click();
  await page.keyboard.type("CC");
  await collapse(page, "toolbar").click();
  await page.keyboard.type("DD");
  await expect(line(page, 3).locator("strong")).toHaveText("BBCCDD");
});

test("by keyboard: Tab on the handle brings it up, focus in it keeps it, Escape and Enter", async ({ page }) => {
  await longScene(page);
  await collapse(page, "header").focus();
  await page.keyboard.press("Enter");
  // The keyboard is on what undoes it, and the bar stays down.
  await expect(handle(page, "header")).toBeFocused();
  await page.waitForTimeout(300);
  await expect(bar(page, "header")).toBeHidden();

  // Away and back: up; on into it: it stays; Escape: back on the handle, down.
  await page.keyboard.press("Shift+Tab");
  await page.keyboard.press("Tab");
  await expect(handle(page, "header")).toBeFocused();
  await expect(bar(page, "header")).toBeVisible();
  await bar(page, "header").locator(".editor-title-input input").focus();
  await page.waitForTimeout(400);
  await expect(bar(page, "header")).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(bar(page, "header")).toBeHidden();
  await expect(handle(page, "header")).toBeFocused();

  // The keyboard gone elsewhere, it goes.
  await page.keyboard.press("Shift+Tab");
  await page.keyboard.press("Tab");
  await expect(bar(page, "header")).toBeVisible();
  await line(page, 3).click();
  await expect(bar(page, "header")).toBeHidden();

  await handle(page, "header").focus();
  await page.keyboard.press("Enter");
  await expect(handle(page, "header")).toBeHidden();
  await expect(collapse(page, "header")).toBeFocused();
});

test("a field clicked in a bar that is up keeps it up without the pointer; Escape goes back to the text", async ({ page }) => {
  await longScene(page);
  await line(page, 3).click();
  await collapse(page, "header").click();
  await handle(page, "header").hover();
  const title = bar(page, "header").locator(".editor-title-input input");
  await title.click();
  await away(page);
  await page.waitForTimeout(500);
  await expect(bar(page, "header")).toBeVisible();
  await page.keyboard.press("End");
  await page.keyboard.type(" Night");
  await page.keyboard.press("Escape");
  await expect(bar(page, "header")).toBeHidden();
  await expect(page.locator(".binder")).toContainText("Long Night");
  await page.keyboard.type("@@");
  await expect(line(page, 3)).toContainText("@@");
});

test("the sidebar stays up while its menu or a rename is open", async ({ page }) => {
  await longScene(page);
  await collapse(page, "sidebar").click();
  await handle(page, "sidebar").hover();
  await expect(bar(page, "sidebar")).toBeVisible();
  const row = page.locator(".brow-wrap", { hasText: "Long" }).last();
  await row.hover();
  await row.locator(".bmore").first().click();
  const menu = page.locator(".bmenu");
  await expect(menu).toBeVisible();
  await away(page);
  await page.waitForTimeout(500);
  await expect(bar(page, "sidebar")).toBeVisible();
  // Escape is the menu's first.
  await page.keyboard.press("Escape");
  await expect(menu).toBeHidden();
  await away(page);
  await page.mouse.move(700, 500);
  await expect(bar(page, "sidebar")).toBeHidden();
  // Nor does a button pressed there hold it up, once the pointer has left it.
  await handle(page, "sidebar").hover();
  await page.locator(".bsec.trash").click();
  await away(page);
  await expect(bar(page, "sidebar")).toBeHidden();
  await page.keyboard.type("@@");
  await expect(surface(page)).toContainText("@@");
});

test("one column: collapsing and expanding keep the place in the text", async ({ page }) => {
  await longScene(page, { width: 1100, height: 800 });
  await editor(page).locator(".editor-scroll").evaluate((el) => (el.scrollTop = 2500));
  const at = await firstInSight(page);
  expect(at).toBeGreaterThan(5);
  for (const which of ["sidebar", "header", "toolbar"] as const) {
    await collapse(page, which).click();
    await page.waitForTimeout(250);
    expect(await firstInSight(page), `${which} collapsed`).toBe(at);
  }
  for (const which of ["toolbar", "header", "sidebar"] as const) {
    await handle(page, which).click();
    await page.waitForTimeout(250);
    expect(await firstInSight(page), `${which} expanded`).toBe(at);
  }
});

test("two columns: a bar's room goes to the columns, the same text stays in sight", async ({ page }) => {
  await page.addInitScript(() => localStorage.setItem("editor/v1/columns", "1"));
  await longScene(page);
  const scroll = editor(page).locator(".editor-scroll");
  await expect(scroll).toHaveAttribute("data-columns");
  await page.getByRole("button", { name: "Later columns" }).click();
  await page.getByRole("button", { name: "Later columns" }).click();
  const seen = () =>
    page.evaluate(() => {
      const view = document.querySelector("#editor-main")!.getBoundingClientRect();
      return [...document.querySelectorAll("#editor-main [data-pm-editor] p")]
        .map((p, i) => [i + 1, p.getClientRects()] as const)
        .filter(([, rects]) => [...rects].some((r) => r.right > view.left + 1 && r.left < view.right - 1))
        .map(([i]) => i);
    });
  await page.waitForTimeout(300);
  const [first] = await seen();
  expect(first).toBeGreaterThan(3);
  let height = (await page.locator("#editor-main").boundingBox())!.height;
  for (const which of ["header", "toolbar", "sidebar"] as const) {
    await collapse(page, which).click();
    await page.waitForTimeout(400);
    expect(await seen(), `${which} collapsed`).toContain(first);
    const now = (await page.locator("#editor-main").boundingBox())!.height;
    if (which !== "sidebar") expect(now).toBeGreaterThan(height + 20);
    height = now;
  }
  // Up, it moves no word.
  const before = await line(page, first + 1).boundingBox();
  await handle(page, "toolbar").hover();
  await expect(bar(page, "toolbar")).toBeVisible();
  expect(await line(page, first + 1).boundingBox()).toEqual(before);
  await shot(page, "two-columns-toolbar-up");
  await away(page);
  await expect(bar(page, "toolbar")).toBeHidden();
  await shot(page, "two-columns-collapsed");
  // The caret, once there is one, is what stays.
  await page.mouse.click(before!.x + 80, before!.y + 10);
  await page.keyboard.type("@@");
  for (const which of ["sidebar", "toolbar", "header"] as const) {
    await handle(page, which).click();
    await page.waitForTimeout(400);
  }
  await page.keyboard.type("@@");
  await expect(surface(page)).toContainText("@@@@");
  const caret = await page.locator("#editor-main [data-pm-caret]").boundingBox();
  const view = (await page.locator("#editor-main").boundingBox())!;
  expect(caret!.x).toBeGreaterThanOrEqual(view.x);
  expect(caret!.x).toBeLessThanOrEqual(view.x + view.width);
});

test("a finger: no hover, a tap on the handle expands for good and touches nothing under it", async ({ browser }) => {
  const context = await browser.newContext({ viewport: { width: 1000, height: 800 }, hasTouch: true, isMobile: true });
  const page = await context.newPage();
  await longScene(page, { width: 1000, height: 800 });
  for (const which of ["sidebar", "header", "toolbar"] as const) {
    await collapse(page, which).tap();
    await expect(bar(page, which)).toBeHidden();
    const box = (await handle(page, which).boundingBox())!;
    expect(Math.min(box.width, box.height)).toBeGreaterThanOrEqual(28);
    await page.waitForTimeout(500);
    await expect(bar(page, which)).toBeHidden();
  }
  await shot(page, "touch-collapsed");
  for (const which of ["toolbar", "header", "sidebar"] as const) {
    await handle(page, which).tap();
    await expect(bar(page, which)).toBeVisible();
    await expect(handle(page, which)).toBeHidden();
    await page.waitForTimeout(500);
    await expect(bar(page, which)).toBeVisible();
  }
  await context.close();
});

test("on a phone the header and toolbar collapse, the binder is the sheet it was", async ({ browser }) => {
  const context = await browser.newContext({ viewport: { width: 390, height: 800 }, hasTouch: true, isMobile: true });
  const page = await context.newPage();
  await page.addInitScript(([k]) => localStorage.setItem(k, "sidebar,header,toolbar"), [KEY]);
  await registerNewUser(page);
  const bookId = await createBook(page, "Thumbs");
  await importChapters(page, bookId, [{ title: "One", paragraphs: ["A line.", "Another."] }]);
  await page.goto(`/project/${bookId}`);
  await binderUp(page);
  await expect(page.locator(".sidebar-toggle")).toBeHidden();
  await page.locator(".brow", { hasText: "One" }).tap();
  await expect(line(page, 1)).toBeVisible();
  await expect(handle(page, "sidebar")).toBeHidden();
  await shot(page, "phone-collapsed");
  for (const which of ["header", "toolbar"] as const) {
    await handle(page, which).tap();
    await expect(bar(page, which)).toBeVisible();
  }
  await shot(page, "phone-expanded");
  await context.close();
});

test("beside other panes the header and toolbar collapse in all, and come up in one", async ({ page }) => {
  test.setTimeout(120_000);
  await panesProject(page, "Bars Of Panes");
  await clickRow(page, "Harbour");
  await ready(page, 0);
  await clickRow(page, "Cliff", "Shift");
  await shows(page, 1, "Cliff");
  const panes = [0, 1].map((n) => page.locator(".pane").nth(n));
  const slot = (n: number, which: Bar) => panes[n].locator(`.editor-layout .${which}-slot`);
  for (const which of ["header", "toolbar"] as const) {
    await slot(1, which).getByRole("button", { name: `Collapse ${which}` }).click();
    for (const n of [0, 1]) await expect(slot(n, which).locator("> .bar")).toBeHidden();
  }
  await expect(panes[0].locator(".pane-strip")).toBeVisible();
  await slot(0, "header").locator(".bar-handle").hover();
  await expect(slot(0, "header").locator("> .bar")).toBeVisible();
  await expect(slot(1, "header").locator("> .bar")).toBeHidden();
  await away(page);
  await expect(slot(0, "header").locator("> .bar")).toBeHidden();
  // The unfocused pane's toolbar can be seen when it is asked for.
  await slot(0, "toolbar").locator(".bar-handle").hover();
  await expect(slot(0, "toolbar").locator(".toolbar")).toBeVisible();
  await shot(page, "panes-toolbar-up");
  await typeIn(page, 1, " Still typing.");
  await expect(editorOf(page, 1)).toContainText("Still typing.");
});

test("a note's header and toolbar are the same bars", async ({ page }) => {
  await longScene(page);
  await collapseAll(page);
  await handle(page, "sidebar").click();
  await createNote(page, "Ines");
  const note = page.locator(".note-editor-pane");
  await noteRow(page, "Ines").locator(".brow").click();
  await expect(note.locator("[data-pm-editor]")).toBeVisible();
  await expect(note.locator(".toolbar")).toBeHidden();
  await note.locator(".toolbar-slot .bar-handle").hover();
  await expect(note.locator(".toolbar")).toBeVisible();
  await note.locator(".toolbar-slot .bar-handle").click();
  await away(page);
  await page.waitForTimeout(400);
  await expect(note.locator(".toolbar")).toBeVisible();
  await note.getByRole("button", { name: "Collapse toolbar" }).focus();
  await page.keyboard.press("Enter");
  await expect(note.locator(".toolbar-slot .bar-handle")).toBeFocused();
});

test("a selection dragged over a handle does not bring its bar up", async ({ page }) => {
  await longScene(page);
  await collapse(page, "toolbar").click();
  const from = (await line(page, 2).boundingBox())!;
  const to = (await handle(page, "toolbar").boundingBox())!;
  await page.mouse.move(from.x + 100, from.y + 10);
  await page.mouse.down();
  await page.mouse.move(from.x + 60, to.y + to.height / 2, { steps: 5 });
  await page.waitForTimeout(400);
  await expect(bar(page, "toolbar")).toBeHidden();
  await page.mouse.up();
});

test("what it looks like, in one column", async ({ page }) => {
  test.skip(!process.env.SHOT_DIR, "pictures only");
  await longScene(page);
  await shot(page, "one-expanded");
  await collapseAll(page);
  await away(page);
  await page.waitForTimeout(400);
  await shot(page, "one-collapsed");
  for (const which of ["sidebar", "header", "toolbar"] as const) {
    await handle(page, which).hover();
    await expect(bar(page, which)).toBeVisible();
    await shot(page, `one-${which}-up`);
    await away(page);
    await expect(bar(page, which)).toBeHidden();
  }
});

async function shot(page: Page, name: string) {
  if (process.env.SHOT_DIR) await page.screenshot({ path: `${process.env.SHOT_DIR}/${name}.png` });
}
