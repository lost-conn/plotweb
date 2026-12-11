import { test, expect } from "@playwright/test";
import { createBook, createNote, isProjectBook, registerNewUser } from "./helpers";

/**
 * A structure edit on a project-backed book must reach the server even if the page
 * that made it is reloaded or closed before it was sent.
 *
 * Known gap, kept here as its repro (`test.fail`): on a project-backed book (every book
 * in production since the P4 flip) a chapter or note made on the device travels only in
 * the `project:` exchange — no REST write since P3. The device keeps it (the unsent set
 * in its store), but after a page load nothing sends it until this device opens that
 * book again: closed-document delivery covers bodies only and runs on book open
 * (`sync.rs`, `deliver_unsent`), and only an open book registers its project
 * (`register_book`). Until then no other device, reader or agent sees it. Nothing is
 * lost. (Within one page session it is delivered: the pending timer survives leaving
 * the book for the dashboard.)
 *
 * Bodies have always been delivered this way; structure is new to it, because before
 * the projects flip the chapter or note was also a REST write.
 *
 * Offline makes the window deterministic: the push meets the network and backs off,
 * and the author reloads onto the dashboard before the retry.
 *
 * Project-backed books only: elsewhere the note is a REST create, which offline refuses.
 */
test("a note made just before the page reloads reaches the server without reopening the book", async ({
  page,
}) => {
  test.setTimeout(90_000);
  await registerNewUser(page);
  const bookId = await createBook(page, "Leaving Early");
  const project = await isProjectBook(page, bookId);
  test.skip(!project, "the note travels in the project only on a project-backed book");
  test.fail(true, "known gap: a project's unsent changes wait for its book to be reopened");

  await page.context().setOffline(true);
  await createNote(page, "Made in passing");
  // The project push has met the network and backed off.
  await page.waitForTimeout(2_000);
  await page.context().setOffline(false);
  // The tab is reloaded (or closed and opened again) on the dashboard.
  await page.goto("/");
  await expect(page.locator(".shelf .bk").first()).toBeVisible();

  // Whether the note leaves this device must not depend on the author reopening the book.
  await expect
    .poll(
      async () => {
        const r = await page.request.get(`/api/books/${bookId}/notes`);
        const notes = ((await r.json()) as { notes: Array<{ title: string }> }).notes;
        return notes.map((n) => n.title);
      },
      { message: "the note made on this device, on the server", timeout: 45_000 },
    )
    .toContain("Made in passing");
});
