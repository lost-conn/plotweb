import { test, expect, Browser, Page } from "@playwright/test";
import {
  addChapter,
  createBook,
  openChapter,
  reachedServer,
  registerNewUser,
  returnChrome,
  serverChapterId,
  typeInEditor,
} from "./helpers";

/**
 * What the save indicator is allowed to claim in the configuration production runs:
 * a cut-over book, sync on.
 *
 * There the sync engine is the *only* writer of a chapter body — the REST PUT
 * deliberately withholds `content` — so every keystroke has to pass through rinch's
 * CRDT projection. Anything that projection refuses stays in this tab, and refuses
 * *silently*: the PUT still succeeds, still returns durable, and the footer used to
 * say "Saved" over a document the server had never seen. An author could write for an
 * hour into one browser tab with the indicator agreeing the whole way.
 *
 * - **hard_break** (Shift+Enter) used to be one of those refusals, so in a cut-over
 *   book *nothing* reached the server from the first Shift+Enter onward. rinch PR #838
 *   brought inline atoms into scope; the first test proves the whole body round-trips.
 * - **blockquote** was another, and this file used it as the example of a refusal. It
 *   entered the scope with rinch 5ff256a (DEPLOY.md, "Collab coordinated upgrades"), so
 *   it is now held to the same proof: written, sent, read on another device.
 * - **a task list** is still out of scope. No button makes one, but pasting one does
 *   (from another editor's checklist). The last test proves that failure is honest: the
 *   footer says "Unsaved — unsupported content" and never "Saved", and taking the list
 *   out again resumes normal saving, with what was typed meanwhile sent.
 */

/** A browser context with sync switched on, as `cutover-sync.spec.ts` does. */
async function openDevice(browser: Browser, baseURL: string): Promise<Page> {
  const context = await browser.newContext();
  await context.addInitScript(() => {
    window.localStorage.setItem("plotweb_sync", "1");
  });
  const page = await context.newPage();
  await page.goto(baseURL);
  return page;
}

const saveIndicator = (page: Page) => page.locator(".save-indicator");

/**
 * The blockquote toolbar button, targeted by its Tabler icon's path data the way
 * `scene-break.spec.ts` targets the scene break — the buttons carry no name, role or
 * tooltip hook. `TablerIcon::Blockquote`'s curled-quote stroke is unique across the
 * whole icon set, so this cannot collide with another toolbar control.
 */
const blockquoteButton = (page: Page) =>
  page.locator(
    '.editor-layout .toolbar .rinch-action-icon:has(path[d="M9 9h1a1 1 0 1 1 -1 1v-2.5a2 2 0 0 1 2 -2"])',
  );

test("a hard break syncs, so the whole chapter survives a reload", async ({
  browser,
  baseURL,
}) => {
  // Before rinch #838 this was the sharp edge: the Shift+Enter itself failed to
  // project, outbound stalled, and *every* edit after it — including the second
  // sentence — stayed in the tab. The reload is what exposes it, because a cut-over
  // book reads its body back from the canonical document sync was supposed to write.
  test.setTimeout(120_000);

  const first = "The first line ends with a deliberate break.";
  const second = "The second line shares its paragraph with the first.";

  const page = await openDevice(browser, baseURL!);
  await registerNewUser(page);
  const bookId = await createBook(page, "Hard Break Novel");
  await addChapter(page, "Chapter One");
  await openChapter(page, "Chapter One");

  await typeInEditor(page, first);
  // rinch's default keymap maps Shift-Enter to `insertHardBreak`: an inline atom
  // inside the *same* paragraph, not a new block.
  await page.keyboard.press("Shift+Enter");
  await page.keyboard.type(second);

  // The footer is the claim under test, so wait for it to make the claim rather than
  // sleeping past the 3s debounce. Sync is on, so it is plain "Saved" — not the
  // "Saved on this device" wording a cut-over book shows with sync off.
  await expect(saveIndicator(page)).toHaveText("Saved", { timeout: 20_000 });
  // And the sync round itself has landed before the reload takes the tab's in-memory
  // copy away with it.
  await reachedServer(page, bookId, "Chapter One", second);

  await page.reload();
  await openChapter(page, "Chapter One");

  // One paragraph, holding both sentences with a `br` between them — that is what a
  // `hard_break` renders as (its schema tag is `br`), and requiring the text as well
  // as the tag keeps this from being satisfied by an empty-paragraph filler `br`.
  const brokenParagraph = page.locator("#editor-main [data-pm-editor] p", {
    has: page.locator("br"),
  });
  await expect(brokenParagraph).toContainText(first, { timeout: 15_000 });
  await expect(brokenParagraph).toContainText(second);
});

/** The chapter's text as the server holds it, which only sync could have carried there. */
async function onServer(page: Page, bookId: string, chapterId: string): Promise<string> {
  const reply = await page.request.get(`/api/books/${bookId}/chapters/${chapterId}`);
  return reply.ok() ? (await reply.json()).content : `HTTP ${reply.status()}`;
}

test("a quotation syncs, so the server has it and a reload keeps it", async ({ browser, baseURL }) => {
  test.setTimeout(120_000);

  const page = await openDevice(browser, baseURL!);
  await registerNewUser(page);
  const bookId = await createBook(page, "Quotation Novel");
  await addChapter(page, "Chapter One");
  await openChapter(page, "Chapter One");
  const chapterId = await serverChapterId(page, bookId, "Chapter One");
  await typeInEditor(page, "A line that is about to become a quotation.");
  await returnChrome(page);
  await blockquoteButton(page).click();
  const quote = page.locator("#editor-main [data-pm-editor] blockquote");
  await expect(quote).toHaveCount(1);
  await page.keyboard.press("End");
  await page.keyboard.type(" And its end.");

  const said = "A line that is about to become a quotation. And its end.";
  await expect(saveIndicator(page)).toHaveText("Saved", { timeout: 20_000 });
  // As a quotation, not only its words.
  await expect
    .poll(() => onServer(page, bookId, chapterId), { timeout: 20_000 })
    .toMatch(new RegExp(`blockquote.*${said}`, "s"));

  await page.reload();
  await openChapter(page, "Chapter One");
  await expect(quote).toHaveText(said, { timeout: 15_000 });
});

test("a pasted task list says it is not saving, and saves again once it is removed", async ({
  browser,
  baseURL,
}) => {
  // A task list is outside the collab projection's scope, so this edit genuinely does not
  // reach the server. The bug was never that — it was the footer saying "Saved" about it.
  test.setTimeout(120_000);

  const page = await openDevice(browser, baseURL!);
  await registerNewUser(page);
  const bookId = await createBook(page, "Task List Honesty Novel");
  await addChapter(page, "Chapter One");
  await openChapter(page, "Chapter One");
  const chapterId = await serverChapterId(page, bookId, "Chapter One");

  await typeInEditor(page, "A line before the list.");
  // Normal prose still saves normally — this is the baseline the stall has to break
  // away from, so that reaching "Saved" later proves recovery rather than inertia.
  await expect(saveIndicator(page)).toHaveText("Saved", { timeout: 20_000 });

  await page.keyboard.press("Enter");
  await page.evaluate(() => {
    const data = new DataTransfer();
    data.setData(
      "text/html",
      '<ul data-type="taskList"><li data-type="taskItem" data-checked="false"><p>Find the map</p></li>' +
        '<li data-type="taskItem" data-checked="true"><p>Sell the boat</p></li></ul>',
    );
    data.setData("text/plain", "Find the map\nSell the boat");
    document.activeElement!.dispatchEvent(
      new ClipboardEvent("paste", { clipboardData: data, bubbles: true, cancelable: true }),
    );
  });
  const list = page.locator('#editor-main [data-pm-editor] [data-pm-type="task_list"]');
  await expect(list).toHaveCount(1);

  // The indicator flips as soon as the edit is refused — not at the end of the 3s
  // autosave debounce.
  await expect(saveIndicator(page)).toHaveText("Unsaved — unsupported content", {
    timeout: 2_000,
  });

  // And it stays that way well past the debounce: the save that runs then must not be
  // allowed to write "Saved" over this.
  const until = Date.now() + 6000;
  while (Date.now() < until) {
    await expect(saveIndicator(page)).toHaveText("Unsaved — unsupported content");
    await page.waitForTimeout(500);
  }
  expect(await onServer(page, bookId, chapterId), "the footer is right: it was not sent").not.toContain(
    "Find the map",
  );

  // Take the list out again. A paste is a real, invertible transaction, so undo lifts it.
  for (let i = 0; i < 4 && (await list.count()) > 0; i++) {
    await page.keyboard.press("Control+z");
    await page.waitForTimeout(300);
  }
  await expect(list).toHaveCount(0);
  await page.keyboard.press("Control+End");
  await page.keyboard.type(" Written after it went.");

  // The stall clears on the first edit that projects again, and rinch broadcasts
  // everything that accumulated meanwhile — so the next save is a real one.
  await expect(saveIndicator(page)).toHaveText("Saved", { timeout: 20_000 });
  await expect
    .poll(() => onServer(page, bookId, chapterId), { timeout: 20_000 })
    .toContain("Written after it went.");
  expect(await onServer(page, bookId, chapterId)).toContain("A line before the list.");
});
