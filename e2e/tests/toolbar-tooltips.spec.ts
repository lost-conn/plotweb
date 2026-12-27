import { test, expect, Locator, Page } from "@playwright/test";
import { addChapter, createBook, createNote, openChapter, openNote, registerNewUser, returnChrome } from "./helpers";

/**
 * Every button of the editor toolbar says what it is: a `title` tooltip (the browser draws it on
 * web, rinch on the desktop) and an accessible name without the chord. A chord is shown only
 * where the editor's keymap has one, and what is shown does what the button does.
 */

/** `[name, chord]` for every button, in the toolbar's order. */
const BUTTONS: Array<[string, string]> = [
  ["Bold", "Ctrl+B"],
  ["Italic", "Ctrl+I"],
  ["Underline", "Ctrl+U"],
  ["Strikethrough", ""],
  ["Code", ""],
  ["Text preset", ""],
  ["Heading 1", ""],
  ["Heading 2", ""],
  ["Heading 3", ""],
  ["Quote", ""],
  ["Bulleted list", ""],
  ["Numbered list", ""],
  ["Scene break", ""],
  ["Indent", ""],
  ["Outdent", ""],
  ["Align left", ""],
  ["Align center", ""],
  ["Align right", ""],
  ["Justify", ""],
  ["Undo", "Ctrl+Z"],
  ["Redo", "Ctrl+Shift+Z"],
  ["Insert image", ""],
];

const titleOf = ([name, chord]: [string, string]) => (chord ? `${name} (${chord})` : name);

/** Every button of the toolbar in `within` has its tooltip and its name. */
async function allNamed(within: Locator) {
  const buttons = within.locator(".toolbar:visible button");
  await expect(buttons).toHaveCount(BUTTONS.length);
  for (const [i, button] of BUTTONS.entries()) {
    await expect(buttons.nth(i)).toHaveAttribute("title", titleOf(button));
    await expect(buttons.nth(i)).toHaveAttribute("aria-label", button[0]);
    await expect(buttons.nth(i)).toHaveAccessibleName(button[0]);
  }
  // Nothing around a button says something else (the nearest `title` is the one shown).
  await expect(within.locator(".toolbar:visible :not(button)[title]")).toHaveCount(0);
}

async function chapter(page: Page): Promise<Locator> {
  await registerNewUser(page);
  await createBook(page, "Tooltips");
  await addChapter(page, "Chapter One");
  await openChapter(page, "Chapter One");
  const editor = page.locator("#editor-main");
  await expect(editor.locator("[data-pm-editor]")).toBeVisible();
  await expect(editor.locator("[data-pm-readonly]")).toHaveCount(0);
  return editor;
}

test("every button of both editors' toolbars has a tooltip and a name", async ({ page }) => {
  await chapter(page);
  await allNamed(page.locator(".editor-layout"));

  await createNote(page, "Lantern");
  await openNote(page, "Lantern");
  await expect(page.locator("#note-editor-main [data-pm-readonly]")).toHaveCount(0);
  await allNamed(page.locator(".note-edit-tools:visible"));
});

test("the tooltips stay as the buttons light and go out", async ({ page }) => {
  const editor = await chapter(page);
  const tools = page.locator(".editor-layout");
  await editor.locator("[data-pm-editor]").click();
  await page.keyboard.type("words");

  // Each button with a state, one after another: lit (all but `left`, lit already) then off or
  // replaced by the next.
  const toggles = ["Bold", "Italic", "Underline", "Strikethrough", "Code", "Heading 1", "Heading 2",
    "Heading 3", "Quote", "Bulleted list", "Numbered list", "Align center", "Align right", "Justify",
    "Align left"];
  for (const name of toggles) {
    await returnChrome(page);
    const button = tools.getByRole("button", { name, exact: true });
    await button.click();
    await expect(button).toHaveClass(/rinch-action-icon--light/);
    await returnChrome(page);
    await allNamed(tools);
  }
});

test("each chord a tooltip shows does what its button does", async ({ page }) => {
  const editor = await chapter(page);
  const tools = page.locator(".editor-layout");
  const text = editor.locator("[data-pm-editor]");
  await text.click();

  const chordOf = async (name: string) => {
    const title = await tools.getByRole("button", { name, exact: true }).getAttribute("title");
    const chord = /\((.+)\)$/.exec(title ?? "")?.[1];
    expect(chord, `${name}'s tooltip shows a chord`).toBeTruthy();
    return chord!.replace("Ctrl", "Control");
  };

  for (const [name, tag] of [["Bold", "strong"], ["Italic", "em"], ["Underline", "u"]]) {
    const chord = await chordOf(name);
    await page.keyboard.press(chord);
    await page.keyboard.type(name);
    await page.keyboard.press(chord);
    await page.keyboard.type(" ");
    await expect(text.locator(tag)).toHaveText(name);
  }

  const whole = "Bold Italic Underline";
  await expect(text).toContainText(whole);
  // Undo takes something back, redo brings exactly it again.
  const before = await text.innerText();
  await page.keyboard.press(await chordOf("Undo"));
  await expect.poll(() => text.innerText()).not.toBe(before);
  await page.keyboard.press(await chordOf("Redo"));
  await expect.poll(() => text.innerText()).toBe(before);
});
