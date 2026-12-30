import { test, expect } from "@playwright/test";
import { addChapter, createBook, openChapter, reachedServer, registerNewUser, typeInEditor } from "./helpers";

/**
 * One document, one writer: a chapter's text leaves the device through sync, never over
 * REST.
 *
 * Two writers on one body is how deleted text comes back under the author's cursor: sync
 * carries the deletion across as an incremental change while an autosave PUTs a whole
 * snapshot of the editor model taken a moment earlier, and the server applies that
 * snapshot as a diff that says "re-insert the sentence". The server's side of the rule is
 * `tests/cutover.rs::one_writer`; here it is the client's.
 *
 * (Until P7d the client was the REST writer of a book that was not cut over, and three
 * tests here pinned that. No build writes such a book any more: it opens read-only,
 * `no-binder.spec.ts`.)
 */

test("text persists, and no chapter body goes over REST", async ({ page }) => {
  test.setTimeout(120_000);
  await registerNewUser(page);
  const bookId = await createBook(page, "One Writer Novel");
  await addChapter(page, "Chapter One");
  await openChapter(page, "Chapter One");

  const bodies: string[] = [];
  page.on("request", (r) => {
    if (r.method() !== "PUT" || !/\/api\/books\/[^/]+\/chapters\//.test(r.url())) return;
    const body = r.postData() ?? "";
    if (body.includes('"content"') && !body.includes('"content":null')) bodies.push(body);
  });
  await typeInEditor(page, "This has to survive a reload.");
  await reachedServer(page, bookId, "Chapter One", "This has to survive a reload.");
  await typeInEditor(page, " Second sentence.");
  await reachedServer(page, bookId, "Chapter One", "Second sentence.");
  // Past the editor's own save (3 s), which is where a second writer would come from.
  await page.waitForTimeout(4000);
  expect(bodies, "the text travels through sync alone").toEqual([]);

  await page.reload();
  await openChapter(page, "Chapter One");
  await expect(page.locator("#editor-main")).toContainText("This has to survive a reload.");
  await expect(page.locator("#editor-main")).toContainText("Second sentence.");
});
