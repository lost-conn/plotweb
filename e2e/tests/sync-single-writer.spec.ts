import { test, expect, Browser, Page } from "@playwright/test";
import { addChapter, createBook, openChapter, registerNewUser, typeInEditor } from "./helpers";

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

/** A device, sync switched on by hand (`true`) or left as every author has it. */
async function openDevice(browser: Browser, baseURL: string, explicit: boolean): Promise<Page> {
  const context = await browser.newContext();
  if (explicit) {
    await context.addInitScript(() => window.localStorage.setItem("plotweb_sync", "1"));
  }
  const page = await context.newPage();
  await page.goto(baseURL);
  return page;
}

for (const explicit of [true, false]) {
  test(`sync ${explicit ? "switched on" : "left alone"}: text persists, and no chapter body goes over REST`, async ({
    browser,
    baseURL,
  }) => {
    test.setTimeout(120_000);
    const page = await openDevice(browser, baseURL!, explicit);
    await registerNewUser(page);
    await createBook(page, "One Writer Novel");
    await addChapter(page, "Chapter One");
    await openChapter(page, "Chapter One");

    const bodies: string[] = [];
    page.on("request", (r) => {
      if (r.method() !== "PUT" || !/\/api\/books\/[^/]+\/chapters\//.test(r.url())) return;
      const body = r.postData() ?? "";
      if (body.includes('"content"') && !body.includes('"content":null')) bodies.push(body);
    });
    await typeInEditor(page, "This has to survive a reload.");
    await page.waitForTimeout(6000);
    await typeInEditor(page, " Second sentence.");
    await page.waitForTimeout(6000);
    expect(bodies, "the text travels through sync alone").toEqual([]);

    await page.reload();
    await openChapter(page, "Chapter One");
    await expect(page.locator("#editor-main")).toContainText("This has to survive a reload.");
    await expect(page.locator("#editor-main")).toContainText("Second sentence.");
    await page.context().close();
  });
}
