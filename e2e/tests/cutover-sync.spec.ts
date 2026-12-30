import { test, expect, Browser, Page } from "@playwright/test";
import {
  addChapter,
  binderReady,
  chapterRow,
  chapterTitles,
  createBook,
  deleteChapter,
  registerNewUser,
  serverChapterTitles,
  unsentLabels,
} from "./helpers";

/**
 * One device writing in an ordinary book, with sync on: the configuration production
 * runs, and where every production bug in the offline-first arc has lived.
 */

async function openDevice(browser: Browser, baseURL: string): Promise<Page> {
  const context = await browser.newContext();
  await context.addInitScript(() => {
    window.localStorage.setItem("plotweb_sync", "1");
  });
  const page = await context.newPage();
  await page.goto(baseURL);
  return page;
}

/** Chapter titles as the binder lists them, in order. Worth asserting as a list:
 * the duplication this file exists for shows up as the same title twice, and a looser
 * assertion would miss exactly that. */
async function sidebar(page: Page): Promise<string[]> {
  return chapterTitles(page);
}

/** How many rows carry this title — 2 is the bug. */
function rowsTitled(page: Page, title: string) {
  return chapterRow(page, title);
}

test("deleting and re-adding chapters does not leave duplicates", async ({
  browser,
  baseURL,
}) => {
  // The reporter's actual sequence: they deleted and re-added the chapters partway
  // through, to re-test. A delete that reaches one copy and not the other, followed by
  // a create, is the most likely way to end up with a list holding an id twice.
  test.setTimeout(120_000);

  const page = await openDevice(browser, baseURL!);
  await registerNewUser(page);
  const bookId = await createBook(page, "Redo Novel");
  const onServer = () => serverChapterTitles(page, bookId);

  await addChapter(page, "One");
  await addChapter(page, "Two");
  await expect.poll(onServer, { timeout: 30_000 }).toEqual(["One", "Two"]);

  // Delete both, from their rows' menus.
  for (const title of ["Two", "One"]) {
    await deleteChapter(page, title);
  }
  await expect.poll(onServer, { timeout: 30_000 }).toEqual([]);

  await addChapter(page, "One");
  await addChapter(page, "Two");
  await expect.poll(onServer, { timeout: 30_000 }).toEqual(["One", "Two"]);
  await expect.poll(() => unsentLabels(page), { timeout: 20_000 }).toEqual([]);

  expect(await sidebar(page)).toEqual(["One", "Two"]);
  await page.reload();
  await binderReady(page);
  expect(await sidebar(page)).toEqual(["One", "Two"]);
  await expect(rowsTitled(page, "One")).toHaveCount(1);
  await expect(rowsTitled(page, "Two")).toHaveCount(1);
});
