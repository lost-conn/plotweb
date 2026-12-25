import { test, expect, Page } from "@playwright/test";
import { binderReady, createBook, importChapters, openChapter, registerNewUser, typeInEditor, unsentLabels } from "./helpers";
import { newerParagraph } from "./legacy-device";
import { FLIPS, GIT } from "./switches";

/**
 * A chapter stored on this device by a newer PlotWeb (an app gone back a version, a tab not
 * yet reloaded), unsent, that this one cannot open: the server's text is shown and written
 * on as ever, and what was stored is kept as it was, once, and said to be there.
 */

test.skip(FLIPS || GIT, "on the ordinary server: run `npm test`");

const CHAPTER = "#editor-main [data-pm-editor]";

/** Everything in the device's store under `prefix`, its bytes as latin-1 text. */
async function storedUnder(page: Page, prefix: string): Promise<Record<string, string>> {
  return page.evaluate(
    (prefix) =>
      new Promise((resolve, reject) => {
        const open = indexedDB.open("plotweb");
        open.onerror = () => reject(open.error);
        open.onsuccess = () => {
          const found: Record<string, string> = {};
          const docs = open.result.transaction("docs").objectStore("docs");
          const cursor = docs.openCursor(IDBKeyRange.bound(prefix, `${prefix}\uffff`));
          cursor.onerror = () => reject(cursor.error);
          cursor.onsuccess = () => {
            const at = cursor.result;
            if (!at) {
              open.result.close();
              return resolve(found);
            }
            found[String(at.key)] = Array.from(new Uint8Array(at.value), (c) => String.fromCharCode(c)).join("");
            at.continue();
          };
        };
      }),
    prefix,
  );
}

test("a chapter this build cannot open is kept as it was before the server's takes its place", async ({ page }) => {
  test.setTimeout(120_000);
  await registerNewUser(page);
  const book = await createBook(page, "The Salt Road");
  const [chapter] = await importChapters(page, book, [{ title: "Harbour", paragraphs: ["Salt on the wind."] }]);
  await page.reload();
  await binderReady(page);
  await openChapter(page, "Harbour");
  await expect(page.locator(CHAPTER)).toContainText("Salt on the wind.");
  await typeInEditor(page, " Gulls.");
  await expect
    .poll(async () => JSON.stringify(await (await page.request.get(`/api/books/${book}/chapters/${chapter}`)).json()), { timeout: 30_000 })
    .toContain("Gulls.");
  await expect.poll(() => unsentLabels(page), { timeout: 20_000 }).toEqual([]);

  await newerParagraph(page, book, chapter, " Written by a later version.");
  const doc = `chapter:${chapter}`;
  const planted = Object.values(await storedUnder(page, `${doc}/`)).find((bytes) => bytes.includes("later version"));
  expect(planted).toBeTruthy();

  // Nothing of this chapter goes to the server until it has been opened: sent as it is (the
  // engine sends a closed body's bytes unread), the server's copy would be the one this build
  // cannot read.
  const exchanges = (url: URL) => decodeURIComponent(url.pathname).includes(`/sync/${doc}`);
  await page.route(exchanges, (route) => route.abort());
  await page.goto(`/project/${book}`);
  await binderReady(page);
  await openChapter(page, "Harbour");
  await expect(page.locator(CHAPTER)).toContainText("Salt on the wind. Gulls.");
  await expect(page.locator(CHAPTER)).not.toContainText("later version");

  // Said to be what it is, and there byte for byte.
  const banner = page.getByText("can\u2019t open a copy of your work stored on this device");
  await expect(banner).toBeVisible();
  await expect(page.getByText("never reached the server")).toHaveCount(0);
  const copies = async () => {
    const kept = await storedUnder(page, `_rescue/${doc}/`);
    return Object.keys(kept).filter((k) => k.endsWith("/snapshot")).map((k) => kept[k]);
  };
  expect(await copies()).toEqual([planted]);
  await page.getByRole("button", { name: /View .*Harbour/ }).click();
  await expect(page.getByText("This copy can\u2019t be shown. It is still stored on this device.")).toBeVisible();
  await page.getByRole("button", { name: "Close", exact: true }).click();

  await page.unroute(exchanges);

  // The chapter is written on as ever, and nothing more is kept the next time.
  await typeInEditor(page, " Rain.");
  await expect
    .poll(async () => JSON.stringify(await (await page.request.get(`/api/books/${book}/chapters/${chapter}`)).json()), { timeout: 30_000 })
    .toContain("Rain.");
  await expect.poll(() => unsentLabels(page), { timeout: 20_000 }).toEqual([]);
  await page.reload();
  await binderReady(page);
  await openChapter(page, "Harbour");
  await expect(page.locator(CHAPTER)).toContainText("Rain.");
  await expect(banner).toBeVisible();
  expect(await copies()).toEqual([planted]);
});
