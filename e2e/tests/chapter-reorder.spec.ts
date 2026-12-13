import { test, expect } from "@playwright/test";
import { addChapter, chapterTitles, createBook, dragChapter, registerNewUser } from "./helpers";

/**
 * Chapter reordering, by dragging a row of the binder. The move is made on this device's
 * copy of the project and reaches the server with the next sync, so every assertion here
 * polls. (`binder.spec.ts` walks the whole drop table; this is the plain case.)
 */
test("reorder chapters and it persists", async ({ page }) => {
  await registerNewUser(page);
  const bookId = await createBook(page, "Reorder Novel");

  // Chapters append in creation order.
  await addChapter(page, "One");
  await addChapter(page, "Two");
  await addChapter(page, "Three");
  await expect.poll(() => chapterTitles(page)).toEqual(["One", "Two", "Three"]);

  await dragChapter(page, "One", "after", "Two");
  await expect.poll(() => chapterTitles(page)).toEqual(["Two", "One", "Three"]);

  // The new order reached the server, not just this device.
  await expect
    .poll(async () => {
      const list = (await (await page.request.get(`/api/books/${bookId}/chapters`)).json()) as { title: string }[];
      return list.map((c) => c.title);
    }, { timeout: 30_000 })
    .toEqual(["Two", "One", "Three"]);
  await page.goto(`/book/${bookId}`);
  await expect.poll(() => chapterTitles(page)).toEqual(["Two", "One", "Three"]);
});
