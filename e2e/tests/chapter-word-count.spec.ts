import { test, expect, Page } from "@playwright/test";
import {
  addChapter,
  createBook,
  openChapter,
  registerNewUser,
  returnChrome,
  typeInEditor,
} from "./helpers";

/**
 * The chapter list's word count follows the edit.
 *
 * `Chapter::word_count` only arrived from REST at book load, so a chapter typed
 * into kept the count it was loaded with (0 for a new one) in the sidebar, the
 * manuscript list and the book total, while the dashboard (a fresh server read)
 * showed the real number. The editor now writes the live count back into the list.
 */

const sidebarCount = (page: Page, title: string) =>
  page.locator(".sidebar-chapter-item", { hasText: title }).locator(".sidebar-chapter-wc");

test("an edited chapter's count updates in the sidebar without a reload", async ({ page }) => {
  await registerNewUser(page);
  await createBook(page, "Count Novel");
  await addChapter(page, "Chapter One");
  await openChapter(page, "Chapter One");
  await expect(sidebarCount(page, "Chapter One")).toHaveText("0");

  await typeInEditor(page, "one two three");
  // The count is recomputed on the 3s autosave debounce.
  await returnChrome(page);
  await expect(sidebarCount(page, "Chapter One")).toHaveText("3", { timeout: 10_000 });
});

test("leaving a chapter right after typing still updates its count", async ({ page }) => {
  await registerNewUser(page);
  await createBook(page, "Switch Novel");
  await addChapter(page, "Chapter One");
  await addChapter(page, "Chapter Two");
  await openChapter(page, "Chapter One");

  await typeInEditor(page, "alpha beta gamma delta");
  // Switch before the debounce fires: the leave path must record the count itself.
  await returnChrome(page);
  await openChapter(page, "Chapter Two");
  await expect(sidebarCount(page, "Chapter One")).toHaveText("4", { timeout: 10_000 });
});
