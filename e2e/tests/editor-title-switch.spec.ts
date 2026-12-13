import { test, expect } from "@playwright/test";
import {
  addChapter,
  chapterRow,
  chapterTitles,
  createBook,
  createNote,
  noteRow,
  openBetaReadersPane,
  openChapter,
  openNote,
  openTimeline,
  registerNewUser,
  serverChapterId,
} from "./helpers";

/**
 * Switching chapters after EDITING a chapter title must show the newly-opened
 * chapter's title in the inline title field — not the edited previous title.
 *
 * The inline title is a rinch TextInput bound with `value_fn`. rinch's web
 * backend updated the field via setAttribute("value", …), which the browser
 * ignores once the field is "dirty" (the user has typed in it) — so after
 * editing a title, a chapter switch left the stale title in the box. The rinch
 * fix also drives the live `.value` property.
 */

const titleInput = ".editor-title-input input";

test("editor: switching chapters after editing a title updates the title field", async ({ page }) => {
  await registerNewUser(page);
  await createBook(page, "Title Switch Novel");
  await addChapter(page, "Alpha");
  await addChapter(page, "Beta");

  // Open Alpha in the editor; the title field shows "Alpha".
  await openChapter(page, "Alpha");
  await expect(page.locator(titleInput)).toHaveValue("Alpha");

  // Edit the title (this makes the input "dirty").
  await page.locator(titleInput).fill("Alpha EDITED");
  await expect(page.locator(titleInput)).toHaveValue("Alpha EDITED");

  // Switch to Beta — the field must now show Beta's title, not the edited one.
  await openChapter(page, "Beta");
  await expect(page.locator(titleInput)).toHaveValue("Beta");

  // Switching flushes the pending (debounced) title save, so Alpha's edit
  // persists: its row and its editor both show the edited title, not the original.
  await openChapter(page, "Alpha EDITED");
  await expect(page.locator(titleInput)).toHaveValue("Alpha EDITED");

  // And it really hit the server: a fresh load resumes the edited title.
  await page.reload();
  await openChapter(page, "Alpha EDITED");
  await expect(page.locator(titleInput)).toHaveValue("Alpha EDITED");
});

/**
 * The title waits a second before it is saved. P7d review: every exit but a chapter
 * switch dropped one typed less than that ago.
 */
test("editor: a title typed just before leaving is saved, whatever is opened next", async ({ page }) => {
  test.setTimeout(120_000);
  await registerNewUser(page);
  const bookId = await createBook(page, "Left In A Hurry");
  await addChapter(page, "First");
  await addChapter(page, "Second");
  await createNote(page, "Cast");

  const back = async () => {
    await page.locator(".shelf .bk", { has: page.locator(".bk-meta-title", { hasText: "Left In A Hurry" }) }).first().click();
  };
  const exits: Array<[string, () => Promise<void>, (() => Promise<void>)?]> = [
    ["For A Note", () => openNote(page, "Cast")],
    ["For The Timeline", () => openTimeline(page)],
    ["For Beta Readers", () => openBetaReadersPane(page)],
    [
      "For The Dashboard",
      async () => {
        await page.locator('.ws-tools .tool[data-tip="All projects"]').click();
        await expect(page.locator(".shelf .bk").first()).toBeVisible();
      },
      back,
    ],
    [
      "For The Page Before",
      async () => {
        await page.goBack();
        await expect(page.locator(".shelf .bk").first()).toBeVisible();
      },
      back,
    ],
  ];
  let title = "First";
  for (const [next, leave, again] of exits) {
    await openChapter(page, title);
    await expect(page.locator(titleInput)).toHaveValue(title);
    // Its text was not touched: the title is saved on its own.
    await page.locator(titleInput).fill(next);
    await leave();
    await serverChapterId(page, bookId, next);
    if (again) await again();
    await expect(chapterRow(page, next)).toBeVisible();
    await expect(chapterRow(page, title)).toHaveCount(0);
    title = next;
  }
  expect(await chapterTitles(page)).toEqual([title, "Second"]);
  await expect(noteRow(page, "Cast")).toBeVisible();
});
