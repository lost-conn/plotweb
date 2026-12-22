import { test, expect, Locator, Page } from "@playwright/test";
import { createNote } from "./helpers";
import { clickRow, editorOf, pane, panesProject, ready, shows } from "./panes-helpers";

/**
 * The sigil menu (`@`, `$`, `#` in a note) around the text it is for: choosing a row leaves
 * the keyboard in the editor, and the menu stays inside the window wherever the caret is, in
 * one pane, in a pane beside another, in a tab and on a phone.
 */

const LONG = "Tomasina keeper of the northern light";

const menu = (page: Page) => page.locator(".sigil-menu:visible");

/** The scene Harbour, or the note Ines, open in the page's one pane (which has no title strip). */
async function openHarbour(page: Page) {
  await clickRow(page, "Harbour");
  await expect(editorOf(page, 0)).toContainText("Harbour text.");
}
async function openInes(page: Page) {
  await clickRow(page, "Ines");
  await expect(pane(page, 0).locator(".note-editor-topbar-left")).toContainText("Ines");
  await ready(page, 0);
}

/** The keyboard at the end of `editor`'s text. */
async function writeIn(page: Page, editor: Locator) {
  await editor.locator("[data-pm-editor]").click();
  await page.keyboard.press("Control+End");
}

/** Where the painted caret is. */
async function caretX(page: Page): Promise<number> {
  const box = await page.locator("[data-pm-caret]:visible").first().boundingBox();
  if (!box) throw new Error("no caret");
  return box.x;
}

/** Type until the caret is within `room` px of the end of `editor`'s line, then a sigil. */
async function sigilAtTheLinesEnd(page: Page, editor: Locator, room: number) {
  await writeIn(page, editor);
  const box = (await editor.locator("[data-pm-editor]").boundingBox())!;
  for (let i = 0; i < 200 && (await caretX(page)) < box.x + box.width - room; i++) await page.keyboard.type("i");
  await page.keyboard.type(" @T");
  await expect(menu(page)).toBeVisible();
}

async function insideTheWindow(page: Page) {
  const box = (await menu(page).boundingBox())!;
  const { width, height } = page.viewportSize()!;
  expect(box.x, "left").toBeGreaterThanOrEqual(0);
  expect(box.y, "top").toBeGreaterThanOrEqual(0);
  expect(box.x + box.width, "right").toBeLessThanOrEqual(width);
  expect(box.y + box.height, "bottom").toBeLessThanOrEqual(height);
  return box;
}

test("choosing a row with the mouse leaves the keyboard in the note", async ({ page }) => {
  await panesProject(page, "Sigil Keys");
  await openInes(page);
  await writeIn(page, editorOf(page, 0));
  for (const part of ["glyph", "label", "kind"]) {
    await page.keyboard.type("met @Tom");
    await menu(page).locator(`.sigil-row-${part}`).first().click();
    await expect(menu(page)).toHaveCount(0);
    await page.keyboard.type(`at ${part}, `);
  }
  await expect(editorOf(page, 0)).toContainText("met @Tomas at glyph, met @Tomas at label, met @Tomas at kind,");
});

for (const how of ["mouse", "finger"]) {
  test.describe(how, () => {
    test.use({ hasTouch: how === "finger" });

    test("the row pressed is the one taken, with a word half composed", async ({ page }) => {
      await panesProject(page, "Sigil Composed");
      await openInes(page);
      await writeIn(page, editorOf(page, 0));
      const cdp = await page.context().newCDPSession(page);
      // The press writes the word first, which narrows the list it is pressed in.
      for (const pick of ["Tomas", "Cliff"]) {
        await page.keyboard.type("met @");
        await expect(menu(page)).toBeVisible();
        await cdp.send("Input.imeSetComposition", { text: "Tom", selectionStart: 3, selectionEnd: 3 });
        const row = menu(page).locator(".sigil-row", { hasText: pick });
        await (how === "finger" ? row.tap() : row.click());
        await expect(menu(page)).toHaveCount(0);
        await page.keyboard.type(`took ${pick}. `);
        await expect(editorOf(page, 0)).toContainText(`met @${pick} took ${pick}.`);
      }
    });
  });
}

test("choosing a row beside another pane leaves the keyboard in that note", async ({ page }) => {
  await panesProject(page, "Sigil Keys Beside");
  await openHarbour(page);
  await clickRow(page, "Ines", "Shift");
  await shows(page, 1, "Ines");
  await writeIn(page, editorOf(page, 1));
  await page.keyboard.type("met @Tom");
  await menu(page).locator(".sigil-row").first().click();
  await page.keyboard.type("at dawn");
  await expect(editorOf(page, 1)).toContainText("met @Tomas at dawn");
  await expect(editorOf(page, 0)).not.toContainText("dawn");
});

test("the menu stays in the window in a pane at its right edge", async ({ page }) => {
  await panesProject(page, "Sigil Edge");
  await createNote(page, LONG);
  await openHarbour(page);
  await clickRow(page, "Ines", "Shift");
  await shows(page, 1, "Ines");
  await sigilAtTheLinesEnd(page, editorOf(page, 1), 60);
  await insideTheWindow(page);
});

for (const [where, width, height] of [["a tab", 860, 800], ["a phone", 390, 844]] as const) {
  test(`the menu stays in the window in ${where}`, async ({ page }) => {
    await panesProject(page, "Sigil Edge");
    await createNote(page, LONG);
    await openHarbour(page);
    await clickRow(page, "Ines", "Shift");
    await shows(page, 1, "Ines");
    await page.setViewportSize({ width, height });
    const at = page.locator(".pane:visible .editor-content[data-mode=note]");
    await expect(at).toBeVisible();
    await sigilAtTheLinesEnd(page, at, 60);
    await insideTheWindow(page);
    await menu(page).locator(".sigil-row").first().click();
    await page.keyboard.type("on");
    await expect(at).toContainText(/@\S+ on/);
  });
}

test("with no room under the line the menu goes above it", async ({ page }) => {
  await panesProject(page, "Sigil Low", { height: 420 });
  await openInes(page);
  await writeIn(page, editorOf(page, 0));
  await page.keyboard.type("met @T");
  await expect(menu(page)).toBeVisible();
  const caret = (await page.locator("[data-pm-caret]:visible").first().boundingBox())!;
  const box = await insideTheWindow(page);
  expect(box.y + box.height, "clear of the line being typed").toBeLessThanOrEqual(caret.y + 1);
});
