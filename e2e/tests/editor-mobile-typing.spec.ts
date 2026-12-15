import { test, expect, Page } from "@playwright/test";
import { addChapter, createBook, openChapter, registerNewUser } from "./helpers";

/**
 * Typing in the manuscript editor from an **on-screen keyboard**.
 *
 * The editor is model-first (`rinch-editor-view`): the surface is deliberately not a
 * `contenteditable`, and every physical key is routed through a document-level
 * `keydown` listener. Software keyboards do not speak that protocol — Android reports
 * printable keys as `key: "Unidentified"` / `keyCode: 229` and delivers the actual text
 * on `beforeinput` alone. With no `beforeinput` listener the editor stayed empty no
 * matter what the user typed on a phone; rinch now maps `inputType` onto the same
 * handle calls the keymap uses.
 *
 * Playwright cannot summon a real soft keyboard, so this drives the exact event
 * sequence one emits: an uninformative `keydown` (which must NOT be treated as text or
 * swallowed) followed by the `beforeinput` that carries the edit. Focus, by contrast,
 * is driven by genuine CDP touch events — the tap that raises the keyboard has to land
 * on the hidden capture target, or a real phone never gets this far.
 */

/** The hidden `<textarea>` the editor uses as the browser's focused editable. */
const CAPTURE = "[data-pm-capture]";

/** Tap at a viewport point with real touch events (pointer + compatibility mouse). */
async function tap(page: Page, cdp: any, selector: string) {
  const box = await page.locator(selector).boundingBox();
  if (!box) throw new Error(`no box for ${selector}`);
  const x = box.x + box.width / 2;
  const y = box.y + Math.min(box.height / 2, 24);
  await cdp.send("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: [{ x, y }] });
  await cdp.send("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
}

/**
 * Replay what an Android soft keyboard sends for `text`: per character, a `keydown`
 * with no usable identity, then the `beforeinput` that actually carries it.
 */
async function softKeyboardType(page: Page, text: string) {
  await page.evaluate((t) => {
    const ta = document.querySelector("[data-pm-capture]");
    if (!ta) throw new Error("no capture target — the editor never took focus");
    for (const ch of t) {
      ta.dispatchEvent(
        new KeyboardEvent("keydown", {
          key: "Unidentified",
          keyCode: 229,
          bubbles: true,
          cancelable: true,
        }),
      );
      ta.dispatchEvent(
        new InputEvent("beforeinput", {
          inputType: "insertText",
          data: ch,
          bubbles: true,
          cancelable: true,
        }),
      );
    }
  }, text);
}

/** Send one non-text `beforeinput` (Enter, Backspace, undo — all `inputType`s). */
async function softKeyboardEdit(page: Page, inputType: string) {
  await page.evaluate((t) => {
    const ta = document.querySelector("[data-pm-capture]");
    if (!ta) throw new Error("no capture target");
    ta.dispatchEvent(
      new KeyboardEvent("keydown", {
        key: "Unidentified",
        keyCode: 229,
        bubbles: true,
        cancelable: true,
      }),
    );
    ta.dispatchEvent(
      new InputEvent("beforeinput", { inputType: t, bubbles: true, cancelable: true }),
    );
  }, inputType);
}

/**
 * Open a chapter and wait until its text is in the editor. The pane shows at once, but the
 * editor is filled when the chapter's request is answered, over whatever it held; these
 * specs send their keystrokes within a few milliseconds of the click, so they have to wait
 * for that.
 */
async function openLoaded(page: Page, title: string) {
  const answered = page.waitForEvent("requestfinished", (r) => /\/chapters\/[0-9a-f-]{36}$/.test(r.url()));
  await openChapter(page, title);
  await answered;
  await page.waitForTimeout(300);
}

const editorText = (page: Page) =>
  page.locator("#editor-main [data-pm-editor]").innerText();

/**
 * Tap a keyboard suggestion. A soft keyboard does this by setting a composing region
 * over the word it thinks it is correcting and then committing the replacement, which
 * is exactly what CDP models: `replacementStart`/`replacementEnd` are offsets into the
 * focused field's text.
 */
async function tapSuggestion(
  cdp: any,
  text: string,
  replacementStart: number,
  replacementEnd: number,
) {
  await cdp.send("Input.imeSetComposition", {
    text,
    selectionStart: text.length,
    selectionEnd: text.length,
    replacementStart,
    replacementEnd,
  });
  await cdp.send("Input.insertText", { text });
}

/** The hidden capture textarea's value — the mirror a keyboard's ranges apply to. */
const captureValue = (page: Page) =>
  page.evaluate(
    () => (document.querySelector("[data-pm-capture]") as HTMLTextAreaElement).value,
  );

/** The hidden capture textarea's caret offset — where the app currently thinks the
 * cursor is (rinch's `sync_mirror` writes this synchronously from a real ArrowLeft/
 * Right keydown, see `crates/rinch-web/src/editor_input.rs`). */
const captureCaret = (page: Page) =>
  page.evaluate(
    () => (document.querySelector("[data-pm-capture]") as HTMLTextAreaElement).selectionStart,
  );

/**
 * Move the caret with real arrow keys (the physical-key path, still in play).
 *
 * Each `cdp.send` only resolves once Chrome has dispatched the key event — it does
 * not guarantee the *next* dispatched event won't be coalesced or reordered by the
 * browser's own input queue under load. Rather than trust five blind sequential
 * dispatches, poll the capture mirror's caret position back to a settled value after
 * each press: the app's own caret tracking is fully synchronous with the keydown (no
 * promise/rAF/timer in `handle_keydown`/`refresh_caret`/`sync_mirror`), so once the
 * mirror reflects the expected offset the state genuinely has caught up.
 */
async function arrowLeft(page: Page, cdp: any, times: number) {
  const start = await captureCaret(page);
  for (let i = 0; i < times; i++) {
    for (const type of ["keyDown", "keyUp"]) {
      await cdp.send("Input.dispatchKeyEvent", {
        type,
        key: "ArrowLeft",
        code: "ArrowLeft",
        windowsVirtualKeyCode: 37,
      });
    }
    const expected = start - (i + 1);
    await expect.poll(() => captureCaret(page)).toBe(expected);
  }
}

test("mobile: an on-screen keyboard types, deletes, and splits paragraphs", async ({
  browser,
}) => {
  const ctx = await browser.newContext({
    baseURL: "http://localhost:3000",
    viewport: { width: 390, height: 780 },
    hasTouch: true,
    isMobile: true,
  });
  const page = await ctx.newPage();
  const cdp = await ctx.newCDPSession(page);

  await registerNewUser(page);
  await createBook(page, "Phone Novel");

  // At this width the binder is a bottom sheet: the helpers bring it up, and opening a
  // chapter puts it away.
  await addChapter(page, "Chapter One");
  await openLoaded(page, "Chapter One");

  // A tap inside the editor must focus the hidden capture target — that focus call is
  // what raises the on-screen keyboard, and it has to happen inside the touch gesture.
  await tap(page, cdp, "#editor-main [data-pm-editor]");
  await expect
    .poll(() =>
      page.evaluate(
        () => document.activeElement?.hasAttribute("data-pm-capture") ?? false,
      ),
    )
    .toBe(true);

  // Typing.
  await softKeyboardType(page, "Hello phone");
  await expect.poll(() => editorText(page)).toContain("Hello phone");

  // Backspace.
  await softKeyboardEdit(page, "deleteContentBackward");
  await expect.poll(() => editorText(page)).toContain("Hello phon");
  expect(await editorText(page)).not.toContain("Hello phone");

  // Enter splits the block, and typing continues in the new one.
  await softKeyboardEdit(page, "insertParagraph");
  await softKeyboardType(page, "second");
  await expect
    .poll(() => page.locator("#editor-main [data-pm-editor] p").count())
    .toBeGreaterThan(1);
  await expect.poll(() => editorText(page)).toContain("second");

  // Word delete (the long-press / swipe-back gesture).
  await softKeyboardEdit(page, "deleteWordBackward");
  await expect.poll(() => editorText(page)).not.toContain("second");

  // Nothing leaked into the capture textarea: it is the clipboard's source on `copy`,
  // so text left there would hijack the next copy.
  expect(
    await page.evaluate(
      () => (document.querySelector("[data-pm-capture]") as HTMLTextAreaElement).value,
    ),
  ).toBe("");

  await ctx.close();
});

/**
 * A keyboard suggestion must **replace** the word behind the caret, not append to it.
 *
 * The capture textarea used to be held empty, so a keyboard's replacement range — the
 * only place the extent of the edit is expressed — landed on nothing, and the commit
 * arrived as a bare insert at the caret: typing "word" and tapping the "world"
 * suggestion produced "wordworld". The textarea now mirrors the caret's textblock, and
 * the edit is recovered by diffing it, so the range lands on real characters.
 */
test("mobile: a keyboard suggestion replaces the word behind the caret", async ({
  browser,
}) => {
  const ctx = await browser.newContext({
    baseURL: "http://localhost:3000",
    viewport: { width: 390, height: 780 },
    hasTouch: true,
    isMobile: true,
  });
  const page = await ctx.newPage();
  const cdp = await ctx.newCDPSession(page);

  await registerNewUser(page);
  await createBook(page, "Suggestion Novel");
  await addChapter(page, "Chapter One");
  await openLoaded(page, "Chapter One");
  await tap(page, cdp, "#editor-main [data-pm-editor]");

  // The mirror must carry the caret's text, or the keyboard has nothing to replace.
  await softKeyboardType(page, "hello word here");
  expect(await captureValue(page)).toBe("hello word here");

  // The reported case, mid-block: caret after "word", tap "world".
  await arrowLeft(page, cdp, 5);
  await tapSuggestion(cdp, "world", 6, 10);
  await expect.poll(() => editorText(page)).toBe("hello world here");

  // Autocorrect takes the same route with no composition at all: the browser edits the
  // mirror and names no range, so the replacement is read back off the diff.
  await page.evaluate(() => {
    const ta = document.querySelector("[data-pm-capture]") as HTMLTextAreaElement;
    ta.dispatchEvent(
      new InputEvent("beforeinput", {
        inputType: "insertReplacementText",
        data: "there",
        bubbles: true,
        cancelable: true,
      }),
    );
    ta.value = ta.value.replace("here", "there");
    ta.dispatchEvent(
      new InputEvent("input", { inputType: "insertReplacementText", data: "there", bubbles: true }),
    );
  });
  await expect.poll(() => editorText(page)).toBe("hello world there");

  // A second paragraph: the mirror is one block, and the edit must land in that one.
  await softKeyboardEdit(page, "insertParagraph");
  await softKeyboardType(page, "second word");
  await tapSuggestion(cdp, "words", 7, 11);
  await expect.poll(() => editorText(page)).toContain("second words");
  expect(await editorText(page)).toContain("hello world there");

  // Marks survive, because the diff narrows to the characters that changed rather than
  // replacing the whole word (which would drop the run's formatting).
  await softKeyboardEdit(page, "insertParagraph");
  for (const type of ["keyDown", "keyUp"]) {
    await cdp.send("Input.dispatchKeyEvent", {
      type,
      key: "b",
      code: "KeyB",
      modifiers: 2, // Ctrl
      windowsVirtualKeyCode: 66,
    });
  }
  await softKeyboardType(page, "bold word");
  await tapSuggestion(cdp, "world", 5, 9);
  await expect(
    page.locator("#editor-main [data-pm-editor] strong", { hasText: "bold world" }),
  ).toHaveCount(1);

  // And the correction is one undoable edit, not a mystery the user cannot back out of.
  await softKeyboardEdit(page, "historyUndo");
  await expect.poll(() => editorText(page)).toContain("bold word");

  await ctx.close();
});
