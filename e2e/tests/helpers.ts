import { Page, expect } from "@playwright/test";

/** A unique-ish username so tests don't collide on the shared server DB. */
export function uniqueUser(prefix = "e2e"): string {
  const rand = Math.random().toString(36).slice(2, 8);
  return `${prefix}_${Date.now().toString(36)}_${rand}`;
}

/** Register a brand-new account through the UI and land on the dashboard. */
export async function registerNewUser(
  page: Page,
  username = uniqueUser(),
  password = "password123",
): Promise<{ username: string; password: string }> {
  // Guarantee a clean, unauthenticated state — otherwise /register redirects
  // straight to the dashboard for an already-logged-in session.
  await page.context().clearCookies();
  await page.goto("/register");
  await page.locator("input[placeholder='Choose a username']").waitFor();
  await page.locator("input[placeholder='Choose a username']").fill(username);
  await page.locator("input[placeholder='your@email.com']").fill(`${username}@example.com`);
  await page.locator("input[placeholder='Choose a password']").fill(password);
  await page.locator("input[placeholder='Repeat your password']").fill(password);
  await page.getByRole("button", { name: "Create account" }).click();

  // Landed on the dashboard (root), which shows the username.
  await expect(page).toHaveURL(/\/$|\/$/);
  await expect(page.getByText(username, { exact: false }).first()).toBeVisible();
  return { username, password };
}

/** Log out via the dashboard topbar icon and land back on /login. */
export async function logout(page: Page) {
  await page.goto("/");
  // The topbar's icons are dark-mode toggle, settings, logout — addressed by
  // class rather than position so adding an icon doesn't silently retarget this.
  await page.locator(".dash-topbar-right .dash-logout").click();
  await expect(page).toHaveURL(/\/login/);
}

/** Log in through the UI with existing credentials. */
export async function login(page: Page, username: string, password: string) {
  await page.goto("/login");
  await page.locator("input[placeholder='Your username']").fill(username);
  await page.locator("input[placeholder='Your password']").fill(password);
  await page.getByRole("button", { name: "Sign in" }).click();
}

/** Create a book from the dashboard and return its id (from the URL once open). */
export async function createBook(page: Page, title: string): Promise<string> {
  await page.getByRole("button", { name: "New project" }).first().click();
  await page.locator("input[placeholder='Project title']").fill(title);
  // The visible "Create" button inside the new-project modal.
  await page.locator(".rinch-modal__body:visible").getByRole("button", { name: "Create" }).click();

  // Open the freshly created project card.
  await page.getByText(title, { exact: true }).first().click();
  await expect(page).toHaveURL(/\/project\/[0-9a-f-]{36}/);
  const url = page.url();
  return url.split("/project/")[1];
}

/**
 * Add a chapter via the chapters pane's inline "Add chapter" row.
 *
 * Post-overlay-tiers (design/01-language.html#overlays, Tier 1), this no
 * longer opens a dialog: clicking "Add chapter" appends an empty draft row
 * (`#chapter-inline-title`, focused) directly in the chapter list, and Enter
 * commits it (see `focus_inline_input` / `commit_new_chapter` in
 * pages/book/panes/chapters.rs).
 */
export async function addChapter(page: Page, title: string) {
  await page.getByRole("button", { name: "Add chapter" }).first().click();
  const input = page.locator("#chapter-inline-title");
  // The Enter/Escape/blur listeners are wired from a `set_timeout(0, ..)`
  // inside an effect (`focus_inline_input`, pages/book/panes/chapters.rs) —
  // they attach a tick after the input mounts, so a `.press("Enter")` fired
  // immediately after `.fill()` can race ahead of them and land on an input
  // with no commit handler yet. Waiting for the input to actually be focused
  // (the synchronous part of that same function, called before the listeners
  // are wired) is a reasonably tight proxy for "the effect has run".
  await input.waitFor({ state: "visible" });
  await expect(input).toBeFocused();
  await input.fill(title);
  await input.press("Enter");
  // The chapter shows up as a row in the chapters pane.
  await expect(
    page.locator(".chapter-rows .crow .t", { hasText: title }),
  ).toBeVisible();
}

/**
 * Chapter titles as the chapters pane lists them, in order.
 *
 * `span.t` rather than `.t`: a row being renamed — and the draft row "Add
 * chapter" appends — swaps its title for the `#chapter-inline-title` input,
 * which also carries the `t` class.
 */
export async function chapterPaneTitles(page: Page): Promise<string[]> {
  const titles = await page.locator(".chapter-rows .crow span.t").allTextContents();
  return titles.map((t) => t.trim());
}

/**
 * The chapters-pane row whose title is exactly `title`. Exact on purpose: specs
 * that count rows are looking for a title drawn twice, and a substring match
 * would also count "Chapter One" in "Chapter One Revisited".
 */
export function chapterRow(page: Page, title: string) {
  const escaped = title.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
  return page.locator(".chapter-rows .crow", {
    has: page.locator("span.t", { hasText: new RegExp(`^\\s*${escaped}\\s*$`) }),
  });
}

/**
 * Delete a chapter from the chapters pane: the row's red trash action, then
 * the "Delete" button of the confirm dialog it opens. The row's actions are
 * [rename, delete] and only fade in on hover, so hover the row first.
 */
export async function deleteChapterFromPane(page: Page, title: string) {
  const row = chapterRow(page, title);
  await row.hover();
  await row.locator(".acts .rinch-action-icon").last().click();
  // `.rinch-modal`, not `__body`: the "Delete "…"?" title sits in the header.
  const dialog = page.locator(".rinch-modal:visible", { hasText: `Delete "${title}"?` });
  await expect(dialog).toBeVisible();
  await dialog.getByRole("button", { name: "Delete", exact: true }).click();
  await expect(row).toHaveCount(0);
}

/**
 * Open the Notes pane from the book sidebar.
 *
 * The sidebar "Notes" section header (`.pw-section-header`, renamed from
 * `.sidebar-section-header` when the sidebar became rows — see
 * `components/section_header.rs`) toggles the notes pane into the main
 * content area (a CSS `display` toggle). Clicking it flips `active_pane` to
 * Notes; we wait for the pane header to be visible before returning.
 */
export async function openNotesPane(page: Page) {
  await page
    .locator(".pw-section-header", { hasText: "Notes" })
    .getByText("Notes", { exact: true })
    .click();
  await expect(page.locator(".notes-pane-header")).toBeVisible();
}

/**
 * Create a note via the "Add Note" modal (mirrors `addChapter`).
 *
 * Opens the notes pane first (the "Add Note" button lives inside it), fills the
 * title, confirms, and waits for the new note card to appear in the tree.
 */
export async function createNote(page: Page, title: string) {
  await openNotesPane(page);
  await page.getByRole("button", { name: "Add Note" }).first().click();
  const modal = page.locator(".rinch-modal__body:visible");
  await modal.locator("input[placeholder='Enter note title']").fill(title);
  await modal.getByRole("button", { name: "Add", exact: true }).click();
  // The note shows up as a card in the tree.
  await expect(
    page.locator(".notes-tree .note-card-title", { hasText: title }),
  ).toBeVisible();
}

/**
 * Open the Beta Readers pane from the book sidebar.
 *
 * No longer a sidebar section header: Typography / Beta Readers / History
 * demoted to the footer tools strip (`.ws-tools .tool`, one icon each,
 * `data-tip="Beta readers"`) when the sidebar IA was reworked. Clicking it
 * flips `active_pane` to `BookPane::BetaReaders`, revealing the pane's
 * "Beta Readers" heading.
 */
export async function openBetaReadersPane(page: Page) {
  await page.locator('.ws-tools .tool[data-tip="Beta readers"]').click();
  await expect(page.getByRole("heading", { name: "Beta Readers" })).toBeVisible();
}

/**
 * Create a beta reader link through the Beta Readers pane UI and return its
 * server-side `token`.
 *
 * Opens the pane, clicks "Create Link", fills the reader name in the Sheet
 * (a right-hand slide-over — Tier 3 of the overlay redesign, `.pw-sheet-body`,
 * not `.rinch-modal__body`; see `components/sheet.rs`), and confirms. The
 * link's token isn't surfaced in the DOM, so we read it back from
 * `GET /api/books/{id}/beta-links` (polled until the just-created link appears,
 * proving the POST landed server-side).
 */
export async function createBetaLink(
  page: Page,
  bookId: string,
  readerName: string,
): Promise<string> {
  await openBetaReadersPane(page);
  await page.getByRole("button", { name: "Create Link" }).click();
  // Both the Create and Edit beta-link Sheets stay mounted while closed
  // (rinch #761 — a Drawer never unmounts, only slides off/hides), so
  // `.pw-sheet-body` always matches two; scope to the one that's visible.
  const sheet = page.locator(".pw-sheet-body:visible");
  await sheet
    .locator("input[placeholder='e.g. Alice, Book Club, etc.']")
    .fill(readerName);
  await sheet.getByRole("button", { name: "Create", exact: true }).click();
  // The sheet closes once the POST succeeds.
  await expect(page.locator(".pw-sheet-body:visible")).toHaveCount(0);

  let token = "";
  await expect
    .poll(async () => {
      const resp = await page.request.get(`/api/books/${bookId}/beta-links`);
      const links = (await resp.json()) as Array<{
        token: string;
        reader_name: string;
      }>;
      token = links.find((l) => l.reader_name === readerName)?.token ?? "";
      return token;
    })
    .not.toBe("");
  return token;
}

/**
 * Whether the server serves this book from its project (phase P; every book in
 * production since the P4 flip, and every book under `npm run test:projects`).
 *
 * Such a book's structure and bodies travel by sync alone: the client makes no REST
 * chapter or note write for it (`local_book::is_project`; `note_editor::save_note_body`
 * returns before the PUT). A spec that counts REST writes to prove a save happened has
 * to look at what the save does reach instead.
 */
export async function isProjectBook(page: Page, bookId: string): Promise<boolean> {
  const resp = await page.request.get(`/api/books/${bookId}`);
  expect(resp.ok(), `GET book ${bookId}: ${resp.status()}`).toBeTruthy();
  return ((await resp.json()) as { model?: string }).model === "project";
}

/**
 * An exit from the note editor wrote the note it left.
 *
 * `writes` is the REST note PUTs recorded since the edit. On a book served from `book:`
 * the flush's write is one of those, so there must be at least one. A project-backed
 * book makes none, by design: its note body is persisted per keystroke into the
 * device's store and syncs from there (`local_store::OutboundSink::record`), and what the
 * flush writes besides (title, colour, links) goes into the project. There a REST PUT
 * would itself be the bug, so it is asserted absent; the caller's read-back of the text
 * after a reload is what shows the edit survived. Returns whether the book is
 * project-backed.
 */
export async function expectExitWrite(
  page: Page,
  bookId: string,
  writes: string[],
  message: string,
): Promise<boolean> {
  const project = await isProjectBook(page, bookId);
  if (project) {
    expect(writes, "a project-backed book's note never goes over REST").toEqual([]);
  } else {
    expect(writes, message).not.toEqual([]);
  }
  return project;
}

/**
 * Wait until the server lists a chapter by this title, and return its id.
 *
 * On a project-backed book "Add chapter" makes the chapter on the device, with no REST
 * call: the server hears of it when the project next syncs, on a 1.5s debounce
 * (`sync::NUDGE_DEBOUNCE_MS`). Reading the chapter list straight after `addChapter`,
 * or opening the book on a second device, races that push. Where the create was a REST
 * POST this returns at once.
 */
export async function serverChapterId(page: Page, bookId: string, title: string): Promise<string> {
  let id = "";
  await expect
    .poll(
      async () => {
        const resp = await page.request.get(`/api/books/${bookId}/chapters`);
        const chapters = (await resp.json()) as Array<{ id: string; title: string }>;
        id = chapters.find((c) => c.title === title)?.id ?? "";
        return id;
      },
      { message: `the server never listed chapter "${title}"`, timeout: 15_000 },
    )
    .not.toBe("");
  return id;
}

/**
 * The server's note list, once it holds every note titled in `titles` (the project-
 * backed counterpart of `serverChapterId`: a note made on the device reaches the server
 * with the next project sync).
 */
export async function serverNotes(
  page: Page,
  bookId: string,
  titles: string[],
): Promise<Array<Record<string, any>>> {
  let notes: Array<Record<string, any>> = [];
  await expect
    .poll(
      async () => {
        const resp = await page.request.get(`/api/books/${bookId}/notes`);
        notes = ((await resp.json()) as { notes: Array<Record<string, any>> }).notes;
        return titles.filter((t) => !notes.some((n) => n.title === t));
      },
      { message: `the server never listed notes ${titles.join(", ")}`, timeout: 15_000 },
    )
    .toEqual([]);
  return notes;
}

/**
 * Give a book chapters holding exactly this prose, made on the server by the manuscript
 * import (`POST /api/books/{id}/import/confirm`), and return their ids in order.
 *
 * Not "Add chapter" plus a body PUT. On a project-backed book that chapter is made on
 * the device and reaches the server only with the next project sync, and once its body
 * document exists there sync owns the body, so a REST body PUT is dropped
 * (`deferred_to_sync`): the seed would race, then silently not land. Import writes each
 * body and then names its chapter in the structure, server-side, the same in every
 * mode — it is how an author brings a manuscript in. The open page learns of the new
 * chapters on its next load, so this reloads it.
 */
export async function importChapters(
  page: Page,
  bookId: string,
  chapters: Array<{ title: string; paragraphs: string[] }>,
): Promise<string[]> {
  const markdown = chapters.map((c) => [`# ${c.title}`, ...c.paragraphs].join("\n\n")).join("\n\n");
  const resp = await page.request.post(`/api/books/${bookId}/import/confirm`, {
    multipart: {
      file: { name: "seed.md", mimeType: "text/markdown", buffer: Buffer.from(markdown) },
    },
  });
  if (!resp.ok()) throw new Error(`import failed: ${resp.status()} ${await resp.text()}`);
  const made = (await resp.json()) as Array<{ id: string; title: string }>;
  const ids = chapters.map((c) => {
    const id = made.find((m) => m.title === c.title)?.id;
    if (!id) throw new Error(`import did not make chapter "${c.title}": ${JSON.stringify(made)}`);
    return id;
  });
  await page.reload();
  await expect(
    page.locator(".sidebar-chapter-item", { hasText: chapters[chapters.length - 1].title }),
  ).toBeVisible();
  return ids;
}

/**
 * Give a book a chapter with enough prose to span many paginated pages in the reader at
 * the default 1280x720 viewport.
 *
 * Made by the manuscript import (see `importChapters` for why not "Add chapter" plus a
 * body PUT), so it lands in the sidebar and the structure exactly like a real one, and
 * far more deterministically than typing a wall of text into the editor. Every
 * paragraph is its own `<p>` once rendered, so a big pile of them reliably overflows a
 * single column into multiple pages.
 *
 * Returns the new chapter's server id.
 */
export async function seedLongChapter(
  page: Page,
  bookId: string,
  title: string,
  paragraphs = 80,
): Promise<string> {
  // A deterministic block of prose: `paragraphs` distinct lines, each its own
  // `<p>` once rendered. Distinct text per line avoids any de-duping surprises.
  const lorem =
    "The lantern guttered against the fog while the harbour bell counted out the hours and the tide dragged its slow grey fingers across the shingle below the cliff path.";
  const [chapterId] = await importChapters(page, bookId, [
    {
      title,
      paragraphs: Array.from({ length: paragraphs }, (_, i) => `Paragraph ${i + 1}. ${lorem}`),
    },
  ]);
  return chapterId;
}

/**
 * Open the in-editor feedback sidebar. The toggle (a MessageCircle ActionIcon in
 * the editor topbar) only renders once the book has at least one feedback item,
 * so a chapter/editor must already be open and feedback must exist. Clicking it
 * flips `.editor-feedback-sidebar` from `.hidden` to `.visible`.
 */
export async function openFeedbackSidebar(page: Page) {
  // The editor topbar has two ActionIcons: back-arrow (first) and the feedback
  // toggle (last, only present when feedback exists).
  await page.locator(".editor-topbar .rinch-action-icon").last().click();
  await expect(page.locator(".editor-feedback-sidebar.visible")).toBeVisible();
}

/**
 * Open a chapter in the editor by its sidebar name; waits until it's ready.
 *
 * The prose editor is the model-first `rinch-editor-view` (not a
 * `contenteditable`): it mounts a `[data-pm-editor]` surface inside `#editor-main`,
 * and the whole editor pane (`.editor-layout`) is `display:none` until a chapter
 * pane is active — so the surface becoming *visible* is the "chapter loaded" signal.
 */
export async function openChapter(page: Page, title: string) {
  const item = page.locator(".sidebar-chapter-item", { hasText: title });
  await expect(item).toBeVisible();
  await item.click();
  // Wait for the chapter's editor pane to become active (visible).
  await page
    .locator("#editor-main [data-pm-editor]")
    .waitFor({ state: "visible", timeout: 15_000 });
}

/**
 * Type prose into the model-first editor. It is deliberately **not** a
 * `contenteditable`, so Playwright's `.fill()` (which needs a native editable)
 * does nothing — focus the surface with a real click and send real keystrokes,
 * which the editor's global key handler turns into document edits.
 */
export async function typeInEditor(page: Page, text: string) {
  const surface = page.locator("#editor-main [data-pm-editor]");
  await surface.waitFor({ state: "visible", timeout: 15_000 });
  await surface.click();
  await page.keyboard.type(text);
}

/**
 * Explicitly return the collapsed writing-mode chrome (sidebar, topbar,
 * toolbar) before interacting with it.
 *
 * `.book-workspace.is-writing` / `.editor-layout.is-writing` collapse the
 * sidebar to zero width and fade the topbar/toolbar while typing, and — since
 * the idle-return timer was removed — nothing brings them back on its own; the
 * app returns them only on a real pointer move or Escape (see
 * `start_writing`/`stop_writing` in `pages/book/mod.rs`). A real author
 * reaches for the sidebar by moving the mouse toward it, which fires the
 * window `mousemove` listener and restores the chrome before the click ever
 * lands. Playwright's synthetic `.click()` can't do that implicitly: its
 * actionability check refuses to move the pointer at all once it sees the
 * target sits under a `pointer-events: none` ancestor, so clicking a
 * still-collapsed sidebar/toolbar control right after `typeInEditor` would
 * retry until the test times out. Call this first — it is the same
 * "bring it back" affordance the app offers the author directly.
 */
export async function returnChrome(page: Page) {
  await page.keyboard.press("Escape");
  await expect(page.locator(".book-workspace")).not.toHaveClass(/is-writing/);
}

/** Open Settings from the dashboard topbar's gear icon. */
export async function openSettings(page: Page) {
  await page.locator(".dash-topbar-right .dash-settings").click();
  await expect(page).toHaveURL(/\/settings$/);
  await expect(page.getByRole("heading", { name: "Agent access" })).toBeVisible();
}
