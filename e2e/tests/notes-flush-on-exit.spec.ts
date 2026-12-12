import { test, expect, Page } from "@playwright/test";
import {
  addChapter,
  createBook,
  createNote,
  expectExitWrite,
  openNotesPane,
  registerNewUser,
  serverNotes,
} from "./helpers";

/**
 * Leaving an edited note must write it, whichever way you leave.
 *
 * The note editor autosaves on an 800ms debounce, so the last few seconds of typing
 * live only in the editor model. Every exit therefore has to flush that pending write
 * *before* it changes `active_pane` — the debounce callback checks the pane and skips
 * the save once it has moved on.
 *
 * Only the back arrow did. Leaving through the sidebar's "Notes" entry (or a chapter,
 * or the dashboard, or sign-out) silently discarded the last ~800ms, so whether an
 * author's words survived depended on which exit they happened to take, with no
 * feedback either way. Worse, the debounced save cleared the dirty flag *before*
 * checking the pane, so a skipped save still marked the note clean and the text became
 * unrecoverable.
 *
 * PR #62 fixed exactly this shape for the *chapter* editor and missed the note path;
 * these tests walk each exit for the note editor. See `pages/book/flush.rs`.
 *
 * Each test types and then leaves *immediately*, inside the debounce window — that is
 * the whole point, and the `expect(writes).toEqual([])` before each exit proves the
 * window really was still open, so a pass can't come from the timer having fired.
 */

const NOTE_EDITOR = "#note-editor-main [data-pm-editor]";

/**
 * Focus the note body and send real keystrokes (`.fill()` does nothing here).
 *
 * `keyboard.type` resolves once the key events have been *dispatched*, not once the
 * editor has processed them. Leaving immediately after it therefore raced the model:
 * the flush serialized whatever had been applied so far and the assertion at the end
 * read back a truncated note ("Words typed j"), failing ~4 runs in 6. Waiting for the
 * text to actually appear asserts the precondition these tests rely on — the edit
 * exists in the model — rather than assuming it. The `writes` check that follows still
 * proves the debounce has not fired, so this does not weaken what is being tested.
 */
async function typeInNote(page: Page, text: string) {
  const surface = page.locator(NOTE_EDITOR);
  await surface.waitFor({ state: "visible", timeout: 15_000 });
  await surface.click();
  // A small per-key delay, because zero-delay typing loses keystrokes outright: the
  // editor would still be short several characters after waiting ten seconds, which is
  // a drop rather than a lag. That is rinch's input path, not the flush under test —
  // the same family as the documented `editor-mobile-typing` races. Typing at a human
  // pace sidesteps it and costs nothing here: the 800ms debounce restarts on every
  // keystroke, so a slower run leaves the pending-write window exactly as open.
  await page.keyboard.type(text, { delay: 10 });
  await expect(surface).toContainText(text);
}

/** Open a note from the notes tree by title and wait for its editor. */
async function openNoteFromTree(page: Page, title: string) {
  await page.locator(".notes-tree .note-card-title", { hasText: title }).click();
  await page.locator(NOTE_EDITOR).waitFor({ state: "visible", timeout: 15_000 });
}

/** Record every note-body PUT, so "did the exit write?" is a network fact. */
function watchNoteWrites(page: Page): string[] {
  const writes: string[] = [];
  page.on("request", (r) => {
    if (r.method() === "PUT" && /\/api\/books\/[^/]+\/notes\//.test(r.url())) {
      writes.push(new URL(r.url()).pathname);
    }
  });
  return writes;
}

/**
 * Reload and read the note back from the server — the only assertion that proves the
 * text was actually persisted rather than still sitting in a model this tab happens
 * to hold.
 */
async function expectNoteContains(page: Page, bookId: string, title: string, text: string) {
  await page.goto(`/book/${bookId}`);
  await openNotesPane(page);
  await openNoteFromTree(page, title);
  await expect(page.locator(NOTE_EDITOR)).toContainText(text);
}

/**
 * The exit wrote the note, and the text survives a reload. On a project-backed book,
 * where the exit makes no REST write (`expectExitWrite`), the text is also followed to
 * the server's copy of the body, which the reopened book delivers.
 */
async function expectExitSaved(
  page: Page,
  bookId: string,
  writes: string[],
  title: string,
  text: string,
  message: string,
) {
  const project = await expectExitWrite(page, bookId, writes, message);
  await expectNoteContains(page, bookId, title, text);
  if (project) {
    const id = (await serverNotes(page, bookId, [title])).find((n) => n.title === title)!.id;
    await expect
      .poll(
        async () => {
          const r = await page.request.get(`/api/books/${bookId}/notes/${id}`);
          return ((await r.json()) as { content?: string }).content ?? "";
        },
        { message: `the server's copy of "${title}"`, timeout: 30_000 },
      )
      .toContain(text);
  }
}

/**
 * Set up a book with one note open and one chapter to leave towards, then type
 * `text` into the note and hand back the write log with the debounce still pending.
 */
async function typeIntoFreshNote(page: Page, bookTitle: string, text: string) {
  await registerNewUser(page);
  const bookId = await createBook(page, bookTitle);
  await addChapter(page, "Somewhere Else");
  await createNote(page, "The siege");
  await createNote(page, "Vess");

  await openNotesPane(page);
  await openNoteFromTree(page, "The siege");

  const writes = watchNoteWrites(page);
  await typeInNote(page, text);
  // The debounce has not fired: what follows is genuinely testing the flush, not the
  // timer beating us to it.
  expect(writes, "the 800ms debounce must still be pending").toEqual([]);
  return { bookId, writes };
}

test("the sidebar's Notes entry saves the note it is leaving", async ({ page }) => {
  // The reported bug, exactly: type, then leave through the sidebar rather than the
  // back arrow. `open_notes_pane` flushed the *chapter* editor and nothing else.
  const text = "Words typed just before reaching for the sidebar.";
  const { bookId, writes } = await typeIntoFreshNote(page, "Sidebar Exit", text);

  await openNotesPane(page);

  await expectExitSaved(page, bookId, writes, "The siege", text, "leaving via the sidebar must write the note");
});

test("opening a chapter saves the note it is leaving", async ({ page }) => {
  // `do_switch_chapter` saves the chapter it is leaving and knows nothing about the
  // note editor, so this exit dropped note edits too.
  const text = "Note text that must survive opening a chapter.";
  const { bookId, writes } = await typeIntoFreshNote(page, "Chapter Exit", text);

  await page.locator(".sidebar-chapter-item", { hasText: "Somewhere Else" }).click();
  await page
    .locator("#editor-main [data-pm-editor]")
    .waitFor({ state: "visible", timeout: 15_000 });

  await expectExitSaved(page, bookId, writes, "The siege", text, "opening a chapter must write the note");
});

test("following a rail link straight to another note saves the one being left", async ({
  page,
}) => {
  // Note -> note without passing through the tree: the context rail jumps directly
  // from one note to another (`open_note_by_id`), which both the rail and the chapter
  // editor's "Notes here" strip use. It is the sharpest case, because the editor model
  // is shared — so this is also where a careless flush would write the outgoing note's
  // text under the *incoming* note's id. Both halves are asserted.
  await registerNewUser(page);
  const bookId = await createBook(page, "Rail Exit");
  // Both notes and the outbound edge are seeded server-side, so the rail has a row to
  // click without depending on the sigil menu (that is `notes-sigils.spec.ts`'s job).
  // Made over REST rather than "Add Note": a note made on a project-backed book's device
  // reaches the server only with its next sync, and once its body exists there a REST
  // body write is dropped (sync owns it), so the edge would race and then not land.
  for (const title of ["Vess", "The siege"]) {
    const made = await page.request.post(`/api/books/${bookId}/notes`, {
      data: { title, parent_id: null, color: null },
    });
    expect(made.ok(), `create note ${title}: ${made.status()}`).toBeTruthy();
  }
  const notes = await (await page.request.get(`/api/books/${bookId}/notes`)).json();
  const siege = notes.notes.find((n: { title: string }) => n.title === "The siege");
  await page.request.put(`/api/books/${bookId}/notes/${siege.id}`, {
    data: {
      content: JSON.stringify({
        type: "doc",
        content: [{ type: "paragraph", content: [{ type: "text", text: "@Vess " }] }],
      }),
    },
  });

  await page.goto(`/book/${bookId}`);
  await openNotesPane(page);
  await openNoteFromTree(page, "The siege");

  const writes = watchNoteWrites(page);
  const text = "Typed, then abandoned by following the rail.";
  await typeInNote(page, text);
  expect(writes, "the 800ms debounce must still be pending").toEqual([]);

  // Follow the outbound link to Vess.
  await page.locator(".note-rail-group.is-out .note-rail-row").first().click();
  await expect(page.locator(".note-editor-topbar-left")).toContainText("Vess");

  await expectExitSaved(
    page,
    bookId,
    writes,
    "The siege",
    text,
    "following a rail link must write the note being left",
  );

  // And Vess was not overwritten with the siege's prose on the way past — the
  // crosstalk the shared editor model makes possible.
  await openNotesPane(page);
  await openNoteFromTree(page, "Vess");
  await expect(page.locator(NOTE_EDITOR)).not.toContainText("Typed, then abandoned");
});

test("leaving the book for the dashboard saves the note", async ({ page }) => {
  const text = "Note text that must survive walking out to the dashboard.";
  const { bookId, writes } = await typeIntoFreshNote(page, "Dashboard Exit", text);

  await page.locator('.ws-tools .tool[data-tip="All projects"]').click();
  await expect(page).toHaveURL(/\/$/);

  await expectExitSaved(page, bookId, writes, "The siege", text, "leaving for the dashboard must write the note");
});

test("a tools-strip pane saves the note it is leaving", async ({ page }) => {
  // Typography stands in for the whole footer strip (Typography / Beta readers /
  // History / Preview) — they share one handler shape.
  const text = "Note text that must survive a detour through Typography.";
  const { bookId, writes } = await typeIntoFreshNote(page, "Typography Exit", text);

  await page.locator('.ws-tools .tool[data-tip="Typography"]').click();

  await expectExitSaved(page, bookId, writes, "The siege", text, "opening Typography must write the note");
});

test("a note merely opened and left is never written", async ({ page }) => {
  // The other half of the rule, and the one that cost a paragraph in production: the
  // flush must not turn every walk-past into a save. No edit, no write — see
  // `no-save-without-edit.spec.ts` for the chapter side of the same guard.
  await registerNewUser(page);
  await createBook(page, "Looked At Only");
  await addChapter(page, "Somewhere Else");
  await createNote(page, "The siege");
  await createNote(page, "Vess");

  await openNotesPane(page);
  await openNoteFromTree(page, "The siege");
  await page.waitForTimeout(1500);

  // From here on, any PUT to a note is a write nobody asked for.
  const writes = watchNoteWrites(page);

  await openNotesPane(page);
  await openNoteFromTree(page, "Vess");
  await page.waitForTimeout(1500);
  await page.locator('.ws-tools .tool[data-tip="Typography"]').click();
  await page.waitForTimeout(1500);

  expect(writes, `no note should be written when nothing was edited: ${writes}`).toEqual([]);
});
