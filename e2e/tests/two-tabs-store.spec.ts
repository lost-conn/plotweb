import { test, expect, Page } from "@playwright/test";
import {
  addChapter,
  binderReady,
  createBook,
  createNote,
  noteRow,
  openChapter,
  registerNewUser,
  serverChapterId,
  typeInEditor,
  unsentLabels,
} from "./helpers";

/**
 * Two tabs of one browser share one store. Work one tab stored must survive the other
 * tab's next write, even when the first tab closed before sending it.
 *
 * A tab used to publish its whole in-memory copy of a document over whatever was stored,
 * and sweep the rest; a tab that never read the other's work dropped it from the device,
 * and the exchange that followed cleared the unsent marker without looking at the store.
 * The work was then on neither the server nor the device, and nothing said so.
 *
 * Now a publish reads what is stored and merges it in, under a lock no other tab can split
 * (`doc_lock.rs`, `stored_merge.rs`), and a confirmed exchange reads the store again before
 * it clears the marker (`sync.rs`, `Confirmed`). Bodies append to whichever generation is
 * live and compact with what is stored merged in (`local_store.rs`).
 *
 * A tab's pushes are held back with a route that aborts them, so it can close with its work
 * stored and unsent; closing a page in the same context is closing a tab.
 */

const PROJECT_SYNC = /\/sync\/project:/;
const CHAPTER_SYNC = /\/sync\/chapter:/;

/** The statuses the project exchange answers on this page, as they arrive. */
function projectAnswers(page: Page): number[] {
  const seen: number[] = [];
  page.on("response", (r) => {
    if (PROJECT_SYNC.test(r.url()) && r.request().method() === "POST") seen.push(r.status());
  });
  return seen;
}

async function noteTitles(page: Page, bookId: string): Promise<string[]> {
  const r = await page.request.get(`/api/books/${bookId}/notes`);
  return ((await r.json()) as { notes: Array<{ title: string }> }).notes.map((n) => n.title);
}

/** A project open in two tabs, each synced once. */
async function twoTabs(page: Page, title: string): Promise<{ bookId: string; a: Page; b: Page }> {
  test.setTimeout(120_000);
  await registerNewUser(page);
  const answersA = projectAnswers(page);
  const bookId = await createBook(page, title);
  const book = await (await page.request.get(`/api/books/${bookId}`)).json();
  expect(book.model, "a project-backed book").toBe("project");
  await expect.poll(() => answersA, { message: "tab A's first project sync" }).toContain(200);

  const b = await page.context().newPage();
  const answersB = projectAnswers(b);
  await b.goto(`/project/${bookId}`);
  await binderReady(b);
  await expect.poll(() => answersB, { message: "tab B's first project sync" }).toContain(200);
  return { bookId, a: page, b };
}

/** Make `title` in `page` with its pushes held back, then close the tab. */
async function noteThenClose(page: Page, bookId: string, title: string) {
  await page.route(PROJECT_SYNC, (route) => route.abort());
  await createNote(page, title);
  // Stored and marked unsent (the row shows once the write is durable here).
  await expect.poll(() => unsentLabels(page)).toContain(`project:${bookId}`);
  await page.close();
}

test("a note stored by a tab that closed before sending it survives the other tab's edit", async ({ page }) => {
  const { bookId, a, b } = await twoTabs(page, "Two Tabs");

  // Tab A: a note that never reaches the server from there.
  await noteThenClose(a, bookId, "Made in A");
  expect(await noteTitles(b, bookId)).not.toContain("Made in A");

  // Tab B, which never read it, saves a structure edit of its own.
  await createNote(b, "Made in B");

  // B's copy took A's note in: it shows it, and sends it.
  await expect(noteRow(b, "Made in A")).toBeVisible();
  await expect
    .poll(() => noteTitles(b, bookId), { message: "both notes on the server", timeout: 45_000 })
    .toEqual(expect.arrayContaining(["Made in A", "Made in B"]));
  await expect.poll(() => unsentLabels(b), { timeout: 45_000 }).not.toContain(`project:${bookId}`);

  // And a fresh tab finds both on the device.
  const c = await b.context().newPage();
  await c.goto(`/project/${bookId}`);
  await expect(noteRow(c, "Made in A")).toBeVisible();
  await expect(noteRow(c, "Made in B")).toBeVisible();
});

test("the other order: a tab that stored over the open tab's edit and closed loses nothing", async ({ page }) => {
  const { bookId, a, b } = await twoTabs(page, "Two Tabs Reversed");

  // B edits first, its push held back: the edit is stored and in B's memory only.
  await b.route(PROJECT_SYNC, (route) => route.abort());
  await createNote(b, "Made in B first");

  // A, which never read B's note, makes its own and closes before sending it.
  await noteThenClose(a, bookId, "Made in A, then closed");

  // B's push goes through. The exchange ends with the server holding B's copy, which
  // lacks A's note: the marker must not be cleared on that alone.
  await b.unroute(PROJECT_SYNC);
  await expect
    .poll(() => noteTitles(b, bookId), { message: "both notes on the server", timeout: 60_000 })
    .toEqual(expect.arrayContaining(["Made in B first", "Made in A, then closed"]));
  await expect(noteRow(b, "Made in A, then closed")).toBeVisible();
  await expect.poll(() => unsentLabels(b), { timeout: 45_000 }).not.toContain(`project:${bookId}`);
});

test("a tab typing in a chapter the other tab reopened keeps what it typed after", async ({ page }) => {
  const { bookId, a, b } = await twoTabs(page, "Two Tabs Typing");
  await addChapter(a, "Shared");
  const chapterId = await serverChapterId(a, bookId, "Shared");

  // A writes, its text held back from the server.
  await a.route(CHAPTER_SYNC, (route) => route.abort());
  await openChapter(a, "Shared");
  await typeInEditor(a, "Written in A before. ");
  await expect.poll(() => unsentLabels(a)).toContain(`chapter:${chapterId}`);

  // B opens the same chapter: that compacts it into a generation of its own.
  await b.reload();
  await openChapter(b, "Shared");
  await expect(b.locator("#editor-main [data-pm-editor]")).toContainText("Written in A before.");

  // A goes on typing, then closes before sending any of it.
  await typeInEditor(a, "Written in A after. ");
  await a.waitForTimeout(1_000);
  await a.close();

  // B takes it in from the store and sends it.
  await expect
    .poll(
      async () => {
        const body = await b.request.get(`/api/books/${bookId}/chapters/${chapterId}`);
        return JSON.stringify((await body.json()).content ?? "");
      },
      { message: "A's later text on the server", timeout: 60_000 },
    )
    .toContain("Written in A after.");
  await expect(b.locator("#editor-main [data-pm-editor]")).toContainText("Written in A after.");
});
