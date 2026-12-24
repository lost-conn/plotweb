import { test, expect, Locator, Page } from "@playwright/test";
import { addChapter, createBook, createNote, openChapter, openNote, registerNewUser, returnChrome } from "./helpers";
import { clickRow, editorOf, focused, pane, panesProject, ready, shows, typeIn } from "./panes-helpers";

/**
 * A formatting button takes the press, not the keyboard (`editor_toolbar`): Bold, then a
 * word, makes a bold word, and the next thing typed after any button lands at the caret.
 *
 * The keyboard is the engine's hidden field (`[data-pm-capture]`), which every editor types
 * through. The buttons have no names yet, so they are found by their place in the toolbar.
 */

const B = {
  bold: 0,
  italic: 1,
  underline: 2,
  strike: 3,
  code: 4,
  h1: 5,
  h2: 6,
  h3: 7,
  quote: 8,
  bullets: 9,
  numbers: 10,
  indent: 12,
  outdent: 13,
  left: 14,
  center: 15,
  right: 16,
  justify: 17,
  undo: 18,
  redo: 19,
} as const;
type Name = keyof typeof B;

const MARKS: Array<[Name, string]> = [
  ["bold", "strong"],
  ["italic", "em"],
  ["underline", "u"],
  ["strike", "s"],
  ["code", "code"],
];

const button = (within: Locator, name: Name) => within.locator(".toolbar:visible button").nth(B[name]);

const lit = (at: Locator) => expect(at).toHaveClass(/rinch-action-icon--light/);
const unlit = (at: Locator) => expect(at).not.toHaveClass(/rinch-action-icon--light/);

/** The keyboard is in the text. */
const inTheText = (page: Page) => expect(page.locator("[data-pm-capture]")).toBeFocused();

/** `text`'s words in `editor`, each with whether it is drawn inside a `tag`. */
async function marked(editor: Locator, tag: string): Promise<string> {
  return editor.locator("[data-pm-editor]").evaluate((root, tag) => {
    const walk = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
    let out = "";
    let was = false;
    for (let n = walk.nextNode(); n; n = walk.nextNode()) {
      if (!n.parentElement?.closest("[data-pm-type]") || n.parentElement.closest("[data-pm-preedit]")) continue;
      const on = !!n.parentElement.closest(tag);
      if (on !== was) out += on ? "[" : "]";
      was = on;
      out += n.textContent;
    }
    return out + (was ? "]" : "");
  }, tag);
}

/** A project with Chapter One open, its (empty) text ready. */
async function chapter(page: Page): Promise<Locator> {
  await registerNewUser(page);
  await createBook(page, "Toolbar");
  await addChapter(page, "Chapter One");
  await openChapter(page, "Chapter One");
  const editor = page.locator("#editor-main");
  await expect(editor.locator("[data-pm-editor]")).toBeVisible();
  await expect(editor.locator("[data-pm-readonly]")).toHaveCount(0);
  return editor;
}

test.describe("with the mouse", () => {
  test.setTimeout(90_000);

  for (const [name, tag] of MARKS) {
    test(`${name}, a word, ${name} again: that word alone, in the chapter editor`, async ({ page }) => {
      const editor = await chapter(page);
      const press = button(page.locator(".editor-layout"), name);
      await editor.locator("[data-pm-editor]").click();
      await page.keyboard.type("one ");

      await returnChrome(page);
      await press.click();
      await inTheText(page);
      await lit(press);
      // Nothing is written yet, so nothing is hidden or saved: the lit button can be seen.
      await expect(page.locator(".book-workspace")).not.toHaveClass(/is-writing/);
      await page.keyboard.type("two");
      await expect.poll(() => marked(editor, tag)).toBe("one [two]");

      await returnChrome(page);
      await press.click();
      await inTheText(page);
      await unlit(press);
      await page.keyboard.type(" three");
      await expect.poll(() => marked(editor, tag)).toBe("one [two] three");
    });
  }

  test("two marks pressed one after the other are both on the next word", async ({ page }) => {
    const editor = await chapter(page);
    const tools = page.locator(".editor-layout");
    await editor.locator("[data-pm-editor]").click();
    await button(tools, "bold").click();
    await button(tools, "italic").click();
    await lit(button(tools, "bold"));
    await lit(button(tools, "italic"));
    await page.keyboard.type("both");
    await expect.poll(() => marked(editor, "strong")).toBe("[both]");
    await expect.poll(() => marked(editor, "em")).toBe("[both]");
  });

  test("the note editor's toolbar too", async ({ page }) => {
    await registerNewUser(page);
    await createBook(page, "Toolbar");
    await createNote(page, "Lantern");
    await openNote(page, "Lantern");
    const editor = page.locator("#note-editor-main");
    await expect(editor.locator("[data-pm-readonly]")).toHaveCount(0);
    const tools = page.locator(".note-edit-tools:visible");
    await editor.locator("[data-pm-editor]").click();
    for (const [name, tag] of MARKS) {
      const before = await marked(editor, tag);
      await button(tools, name).click();
      await inTheText(page);
      await lit(button(tools, name));
      await page.keyboard.type("x");
      await expect.poll(() => marked(editor, tag)).toBe(`${before}[x]`);
      await button(tools, name).click();
      await inTheText(page);
      await unlit(button(tools, name));
      await page.keyboard.type("y");
      await expect.poll(() => marked(editor, tag)).toBe(`${before}[x]y`);
    }
  });

  test("block buttons, undo and redo leave the caret where it was", async ({ page }) => {
    const editor = await chapter(page);
    const tools = page.locator(".editor-layout");
    await editor.locator("[data-pm-editor]").click();
    await page.keyboard.type("ab");
    await page.keyboard.press("ArrowLeft");
    let text = "ab";
    let typed = 0;
    const blocks: Name[] = [
      ...(["h1", "h2", "h3", "h3", "center", "right", "justify", "left"] as Name[]),
      ...(["indent", "outdent", "bullets", "bullets", "numbers", "numbers", "quote"] as Name[]),
    ];
    for (const name of blocks) {
      await returnChrome(page);
      await button(tools, name).click();
      await inTheText(page);
      // The caret stays between what was typed last and the "b".
      await page.keyboard.type(String(typed++ % 10));
      text = `a${Array.from({ length: typed }, (_, i) => i % 10).join("")}b`;
      await expect(editor.locator("[data-pm-editor] [data-pm-type]").first(), name).toHaveText(text);
    }
    await returnChrome(page);
    await button(tools, "undo").click();
    await inTheText(page);
    await expect(editor.locator("[data-pm-editor]")).not.toContainText(text);
    await returnChrome(page);
    await button(tools, "redo").click();
    await inTheText(page);
    await expect(editor.locator("[data-pm-editor]")).toContainText(text);
    await page.keyboard.type("!");
    await expect(editor.locator("[data-pm-editor]")).toContainText("!");
  });

  test("a selection survives a press, and is what the next button acts on", async ({ page }) => {
    const editor = await chapter(page);
    const tools = page.locator(".editor-layout");
    await editor.locator("[data-pm-editor]").click();
    await page.keyboard.type("one two");
    await page.keyboard.press("Control+Shift+ArrowLeft");
    await returnChrome(page);
    await button(tools, "bold").click();
    await inTheText(page);
    await returnChrome(page);
    await button(tools, "italic").click();
    await inTheText(page);
    await expect.poll(() => marked(editor, "strong")).toBe("one [two]");
    await expect.poll(() => marked(editor, "em")).toBe("one [two]");
    await page.keyboard.type("2");
    await expect(editor.locator("[data-pm-editor]")).toHaveText("one 2");
  });

  test("a word half composed is written, then the mark is the next word's", async ({ page }) => {
    const editor = await chapter(page);
    const bold = button(page.locator(".editor-layout"), "bold");
    await editor.locator("[data-pm-editor]").click();
    const ime = await page.context().newCDPSession(page);
    const compose = (text: string) =>
      ime.send("Input.imeSetComposition", { text, selectionStart: text.length, selectionEnd: text.length });
    await compose("ちゅう");
    await bold.click();
    await inTheText(page);
    await lit(bold);
    await compose("うみ");
    await ime.send("Input.insertText", { text: "海" });
    await expect.poll(() => marked(editor, "strong")).toBe("ちゅう[海]");
    // And off again, after a word composed and left half done by the press.
    await returnChrome(page);
    await compose("そら");
    await bold.click();
    await inTheText(page);
    await expect.poll(() => marked(editor, "strong")).toBe("ちゅう[海そら]");
    await compose("やま");
    await ime.send("Input.insertText", { text: "山" });
    await expect.poll(() => marked(editor, "strong")).toBe("ちゅう[海そら]山");
  });

  test("a pane's toolbar takes typing to its own pane's text", async ({ page }) => {
    test.setTimeout(180_000);
    await panesProject(page, "Panes");
    await clickRow(page, "Harbour");
    await ready(page, 0);
    await clickRow(page, "Cliff", "Shift");
    await shows(page, 1, "Cliff");
    await typeIn(page, 0, " One.");
    await typeIn(page, 1, " Two.");

    // Harbour is the pane in front (only it shows its toolbar), but not by its text: the
    // keyboard is in neither.
    await returnChrome(page);
    await pane(page, 0).locator(".editor-topbar .editor-title-input input").click();
    await focused(page, 0);
    await button(pane(page, 0), "bold").click();
    await inTheText(page);
    await lit(button(pane(page, 0), "bold"));
    await page.keyboard.type("bold");
    await expect.poll(() => marked(editorOf(page, 0), "strong")).toBe("Harbour text. One.[bold]");
    expect(await marked(editorOf(page, 1), "strong")).toBe("Cliff text. Two.");
    await focused(page, 0);
  });
});

test("from the keyboard: Enter and Space press a button, which keeps the focus", async ({ page }) => {
  const editor = await chapter(page);
  const tools = page.locator(".editor-layout");
  await editor.locator("[data-pm-editor]").click();
  await page.keyboard.type("one two");
  await page.keyboard.press("Control+Shift+ArrowLeft");
  await returnChrome(page);
  await button(tools, "bold").focus();
  await page.keyboard.press("Enter");
  await expect.poll(() => marked(editor, "strong")).toBe("one [two]");
  await lit(button(tools, "bold"));
  await expect(button(tools, "bold")).toBeFocused();
  await returnChrome(page);
  await page.keyboard.press("Tab");
  await expect(button(tools, "italic")).toBeFocused();
  await page.keyboard.press("Space");
  await expect.poll(() => marked(editor, "em")).toBe("one [two]");
  await expect(button(tools, "italic")).toBeFocused();
  // Again, on the same button.
  await returnChrome(page);
  await page.keyboard.press("Space");
  await expect.poll(() => marked(editor, "em")).toBe("one two");
});

// A phone, whose toolbar scrolls sideways (the engine then waits for the finger to lift before
// it presses anything), and a tablet, whose toolbar fits (it presses on contact).
for (const width of [390, 1000]) test.describe(`by touch, ${width}px wide`, () => {
  test.use({ viewport: { width, height: 800 }, hasTouch: true, isMobile: true });

  test("a tap on a button leaves the soft keyboard up, and marks the next word", async ({ page }) => {
    test.setTimeout(90_000);
    const editor = await chapter(page);
    const tools = page.locator(".editor-layout");
    // Every time the hidden field loses the focus: a phone takes its keyboard down then.
    await page.evaluate(() => {
      (window as any).lost = 0;
      document.addEventListener("focusout", (e) => {
        if ((e.target as Element).hasAttribute?.("data-pm-capture")) (window as any).lost++;
      });
    });
    await editor.locator("[data-pm-editor]").tap();
    await inTheText(page);
    // What a soft keyboard sends (editor-mobile-typing.spec.ts).
    const type = (text: string) =>
      page.locator("[data-pm-capture]").evaluate((field, text) => {
        for (const data of text) {
          field.dispatchEvent(new KeyboardEvent("keydown", { key: "Unidentified", keyCode: 229, bubbles: true, cancelable: true }));
          field.dispatchEvent(new InputEvent("beforeinput", { inputType: "insertText", data, bubbles: true, cancelable: true }));
        }
      }, text);
    await type("one ");
    await returnChrome(page);
    await button(tools, "bold").tap();
    await inTheText(page);
    await lit(button(tools, "bold"));
    await type("two");
    await expect.poll(() => marked(editor, "strong")).toBe("one [two]");
    await returnChrome(page);
    await button(tools, "bold").tap();
    await inTheText(page);
    await type(" three");
    await expect.poll(() => marked(editor, "strong")).toBe("one [two] three");
    // Most phone keyboards compose every word they write.
    const ime = await page.context().newCDPSession(page);
    await returnChrome(page);
    await button(tools, "bold").tap();
    await lit(button(tools, "bold"));
    await ime.send("Input.imeSetComposition", { text: "fo", selectionStart: 2, selectionEnd: 2 });
    await ime.send("Input.insertText", { text: "four" });
    await expect.poll(() => marked(editor, "strong")).toBe("one [two] three[four]");
    await returnChrome(page);
    await button(tools, "h2").tap();
    await inTheText(page);
    await type("!");
    await expect(editor.locator("h2")).toHaveText("one two threefour!");
    expect(await page.evaluate(() => (window as any).lost)).toBe(0);
  });
});
