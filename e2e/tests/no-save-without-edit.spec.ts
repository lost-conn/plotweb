import { test, expect } from "@playwright/test";
import {
  addChapter,
  createBook,
  openChapter,
  reachedServer,
  registerNewUser,
  returnChrome,
  serverText,
  typeInEditor,
  unsentLabels,
  watchPushes,
} from "./helpers";

/**
 * Merely *looking* at a document must never write it.
 *
 * Save-on-leave used to fire unconditionally, so opening a chapter or note and
 * navigating away rewrote it with whatever the editor happened to hold. Harmless
 * while the editor holds what is stored — and destructive the moment it doesn't.
 * A note lost a paragraph in production exactly this way: it was opened during a
 * cutover, showed the (blank) canonical copy of a document that disagreed with git,
 * and walking away wrote that blank over git's copy.
 *
 * The test can't easily stage a divergence through the UI, so it pins the rule that
 * makes divergence survivable: no edit, no write. It watches what is pushed and what is
 * marked to be, because "the content still looks right" would also pass if the app wrote
 * identical text back, and a write that is harmless today is the bug that bites tomorrow.
 * A text leaves the device by sync alone, so that is where a write would show; the edit
 * made first proves the watch hears one. (The note's side is in `notes-flush-on-exit`.)
 */
test("editor: opening a chapter and leaving it writes nothing", async ({ page }) => {
  await registerNewUser(page);
  const pushes = watchPushes(page);
  const bookId = await createBook(page, "Read Only Novel");
  await addChapter(page, "Alpha");
  await addChapter(page, "Beta");

  // A new chapter's first open sends the document it is born with, once: not what is watched.
  await openChapter(page, "Beta");
  await expect.poll(() => pushes.length, { timeout: 20_000 }).toBeGreaterThan(0);

  await openChapter(page, "Alpha");
  await typeInEditor(page, "Alpha prose that must survive being looked at.");
  await reachedServer(page, bookId, "Alpha", "Alpha prose that must survive being looked at.");
  await expect.poll(() => unsentLabels(page), { timeout: 20_000 }).toEqual([]);
  expect(pushes.length, "an edit is a push this test can see").toBeGreaterThan(1);
  const before = await serverText(page, bookId, "Alpha");
  await returnChrome(page);

  // From here on, any push is a write we did not ask for.
  pushes.length = 0;

  // Look at Beta, look back at Alpha, look at Beta again — touching nothing.
  await openChapter(page, "Beta");
  await page.waitForTimeout(1500);
  await openChapter(page, "Alpha");
  await page.waitForTimeout(1500);
  await openChapter(page, "Beta");
  expect(await unsentLabels(page), "nothing is waiting to be sent").toEqual([]);
  // Past the editor's save and sync's debounce.
  await page.waitForTimeout(4000);

  expect(pushes, `no chapter should be written when nothing was edited: ${pushes}`).toEqual([]);
  expect(await unsentLabels(page), "nothing is waiting to be sent").toEqual([]);
  expect(await serverText(page, bookId, "Alpha")).toBe(before);

  // And the prose is intact, read back from the server.
  await page.reload();
  await openChapter(page, "Alpha");
  await expect(page.locator("#editor-main")).toContainText(
    "Alpha prose that must survive being looked at.",
  );
});
