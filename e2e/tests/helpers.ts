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
  // A button on an empty shelf, its last tile on any other.
  await page.getByRole("button", { name: "New project" }).or(page.locator(".bk-new")).first().click();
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
 * The binder, the book's only sidebar (phase P, P7d): `#binder > .brows` holds the
 * manuscript (its first row is the manuscript itself), the notes, then the trash when it
 * is open.
 */
const MANUSCRIPT = 0;
const NOTES = 1;

/** The rows (`.brow-wrap`) of one part of the binder, the manuscript's own row left out. */
function binderRows(page: Page, part: 0 | 1) {
  return page.locator("#binder > .brows").nth(part).locator(".brow-wrap:not(.ms)");
}

/** Whether the binder is a bottom sheet here (a phone). */
function isPhone(page: Page): boolean {
  return (page.viewportSize()?.width ?? 1280) <= 768;
}

/** On a phone the binder is a bottom sheet: bring it up if it is down. */
export async function openSheet(page: Page) {
  if (!isPhone(page)) return;
  const sheet = page.locator(".book-sidebar");
  if (!/\bopen\b/.test((await sheet.getAttribute("class")) ?? "")) {
    await page.locator(".mobile-topbar .rinch-action-icon").first().click();
  }
  await expect(sheet).toHaveClass(/\bopen\b/);
}

/** Wait for the binder: the book is open on this device and can be edited. */
export async function binderReady(page: Page) {
  await expect(page.locator("#binder")).toBeAttached({ timeout: 30_000 });
}

/** Name the row just made: its title is an input, focused, and Enter commits it. */
async function nameNewRow(page: Page, title: string) {
  const input = page.locator("#binder input#chapter-inline-title");
  // The Enter/Escape/blur listeners are wired a tick after the input mounts
  // (`focus_inline_input`, pages/book/panes/chapters.rs): waiting for the focus, the
  // synchronous part of the same function, is a tight proxy for "they are there".
  await expect(input).toBeFocused();
  await input.fill(title);
  await input.press("Enter");
}

/**
 * Add a chapter with the "+" on the manuscript's own row: the new row is named in place.
 */
export async function addChapter(page: Page, title: string) {
  await binderReady(page);
  await openSheet(page);
  await page.locator("#binder .badd[title='New chapter']").click();
  await nameNewRow(page, title);
  await expect(chapterRow(page, title)).toBeVisible();
}

/** The titles in the binder's manuscript, in order (the manuscript's own row left out). */
export async function chapterTitles(page: Page): Promise<string[]> {
  const titles = await binderRows(page, MANUSCRIPT).locator(".btitle").allTextContents();
  return titles.map((t) => t.trim());
}

function exactly(title: string): RegExp {
  return new RegExp(`^\\s*${title.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}\\s*$`);
}

/**
 * The manuscript row whose title is exactly `title`. Exact on purpose: specs that count
 * rows are looking for a title drawn twice, and a substring match would also count
 * "Chapter One" in "Chapter One Revisited".
 */
export function chapterRow(page: Page, title: string) {
  return binderRows(page, MANUSCRIPT).filter({ has: page.locator(".btitle", { hasText: exactly(title) }) });
}

/** The word count on a manuscript row. */
export function chapterCount(page: Page, title: string) {
  return chapterRow(page, title).locator(".bw");
}

/** Pick `item` from a row's ⋯ menu. */
async function rowMenu(page: Page, row: ReturnType<typeof chapterRow>, item: string) {
  await openSheet(page);
  await row.hover();
  await row.locator(".bmore").click();
  await page.locator("#binder .bmenu .bmi", { hasText: new RegExp(`^${item}$`) }).click();
}

/** Delete a chapter from its row's menu: no dialog, it goes to the trash (with Undo). */
export async function deleteChapter(page: Page, title: string) {
  const row = chapterRow(page, title);
  await rowMenu(page, row, "Delete");
  await expect(page.locator(".binder-toast")).toContainText(`${title} moved to the trash.`);
  await expect(row).toHaveCount(0);
}

/** Rename a chapter in place, from its row's menu. */
export async function renameChapter(page: Page, title: string, to: string) {
  await rowMenu(page, chapterRow(page, title), "Rename");
  await nameNewRow(page, to);
  await expect(chapterRow(page, to)).toBeVisible();
}

/**
 * Drag the chapter `title` to just before or just after `onto`. rinch's drag and drop is
 * synthetic (pointer events at the document, not HTML5 drag): it starts once the pointer
 * has moved a few pixels, and a row takes a drop on its top quarter as "before it", on
 * its bottom quarter as "after it", and on its middle as "inside it".
 */
export async function dragChapter(page: Page, title: string, where: "before" | "after", onto: string) {
  const from = await chapterRow(page, title).locator(".brow").boundingBox();
  if (!from) throw new Error(`no row ${title}`);
  const x = from.x + from.width / 2;
  const y = from.y + from.height / 2;
  await page.mouse.move(x, y);
  await page.mouse.down();
  await page.mouse.move(x + 6, y, { steps: 2 });
  await page.waitForTimeout(50);
  const to = await chapterRow(page, onto).locator(".brow").boundingBox();
  if (!to) throw new Error(`no row ${onto}`);
  await page.mouse.move(to.x + to.width / 2, to.y + to.height * (where === "before" ? 0.1 : 0.9), { steps: 8 });
  await page.mouse.up();
}

/** The notes row whose title is exactly `title`. */
export function noteRow(page: Page, title: string) {
  return binderRows(page, NOTES).filter({ has: page.locator(".btitle", { hasText: exactly(title) }) });
}

/** The titles in the binder's Notes, in order. */
export function noteTitles(page: Page) {
  return binderRows(page, NOTES).locator(".btitle");
}

/** Make a note with the "+" beside Notes: the new row is named in place. */
export async function createNote(page: Page, title: string) {
  await binderReady(page);
  await openSheet(page);
  await page.locator("#binder .bsec-add[title='New note']").click();
  await nameNewRow(page, title);
  await expect(noteRow(page, title)).toBeVisible();
}

/** Rename a note in place, from its row's menu. Returns at once: the edit may not be stored yet. */
export async function renameNote(page: Page, title: string, to: string) {
  await rowMenu(page, noteRow(page, title), "Rename");
  await nameNewRow(page, to);
}

/** Open a note from its row and wait for its editor. */
export async function openNote(page: Page, title: string) {
  await binderReady(page);
  await openSheet(page);
  await noteRow(page, title).locator(".brow").click();
  await page.locator("#note-editor-main [data-pm-editor]").waitFor({ state: "visible", timeout: 15_000 });
  await expect(page.locator(".note-editor-topbar-left")).toContainText(title);
}

/** Open the notes' timeline from its button beside Notes. */
export async function openTimeline(page: Page) {
  await binderReady(page);
  await openSheet(page);
  await page.locator("#tool-timeline").click();
  await expect(page.locator("#timeline-pane")).toBeVisible();
}

/**
 * Open the Beta Readers pane from the book sidebar.
 *
 * Its button is on the manuscript's own row (the first one's, or that of `manuscript`).
 */
export async function openBetaReadersPane(page: Page, manuscript?: string) {
  const roots = page.locator("#binder .brow-wrap.ms");
  const row = manuscript ? roots.filter({ has: page.locator(".btitle", { hasText: exactly(manuscript) }) }) : roots;
  await row.locator(".breaders").first().click();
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
  manuscript?: string,
): Promise<string> {
  await openBetaReadersPane(page, manuscript);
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
 * An exit from the note editor makes no REST write: the note's text is persisted per
 * keystroke into the device's store and syncs from there
 * (`local_store::OutboundSink::record`), and what the flush writes besides (title, colour,
 * links) goes into the project. `writes` is the REST note PUTs recorded since the edit. A
 * PUT here would itself be the bug; the caller's read-back of the text after a reload is
 * what shows the edit survived.
 */
export function expectNoRestWrite(writes: string[]) {
  expect(writes, "a note never goes over REST").toEqual([]);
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

/** The server's own text of the chapter or note called `title` ("" while it has none). */
export async function serverText(
  page: Page,
  bookId: string,
  title: string,
  kind: "chapters" | "notes" = "chapters",
): Promise<string> {
  const listed = await (await page.request.get(`/api/books/${bookId}/${kind}`)).json();
  const items = (kind === "notes" ? listed.notes : listed) as Array<{ title: string; content?: string }>;
  return items.find((i) => i.title === title)?.content ?? "";
}

/**
 * Wait until the server's own copy of a text says `words`: what was typed has left the
 * device. For the author's own next step (a reload, another device), in place of a sleep
 * long enough for sync to have run.
 */
export async function reachedServer(
  page: Page,
  bookId: string,
  title: string,
  words: string,
  kind: "chapters" | "notes" = "chapters",
) {
  await expect
    .poll(() => serverText(page, bookId, title, kind), {
      message: `the server never had "${words}" in "${title}"`,
      timeout: 30_000,
    })
    .toContain(words);
}

/** The chapters the server lists, in order. */
export async function serverChapterTitles(page: Page, bookId: string): Promise<string[]> {
  const listed = (await (await page.request.get(`/api/books/${bookId}/chapters`)).json()) as { title: string }[];
  return listed.map((c) => c.title);
}

/**
 * Record every change to a text this page pushes to the server. An exchange asks what is new
 * with a POST to `…/sync/{doc}`, then sends what the server lacks to `…/update`, also when
 * that is nothing: a yrs update of no blocks and no deletions, the two bytes `0 0`. Those
 * write nothing, and are not listed.
 */
export function watchPushes(page: Page): string[] {
  const pushes: string[] = [];
  page.on("request", (r) => {
    const path = new URL(r.url()).pathname;
    if (r.method() !== "POST" || !/\/sync\/(chapter|note|node):[^/]+\/update$/.test(path)) return;
    const sent = r.postDataBuffer();
    // A body that cannot be read counts: better a false alarm than a write not seen.
    if (sent?.length === 2 && sent[0] === 0 && sent[1] === 0) return;
    pushes.push(`${path} (${sent?.length ?? "?"} bytes)`);
  });
  return pushes;
}

/** The documents this device's store still marks unsent. */
export async function unsentLabels(page: Page): Promise<string[]> {
  return page.evaluate(async () => {
    const found: string[] = [];
    for (const { name } of await indexedDB.databases()) {
      const db = await new Promise<IDBDatabase>((ok, no) => {
        const open = indexedDB.open(name!);
        open.onsuccess = () => ok(open.result);
        open.onerror = () => no(open.error);
      });
      for (const store of Array.from(db.objectStoreNames)) {
        const keys = await new Promise<IDBValidKey[]>((ok, no) => {
          const all = db.transaction(store).objectStore(store).getAllKeys();
          all.onsuccess = () => ok(all.result);
          all.onerror = () => no(all.error);
        });
        for (const k of keys) {
          if (String(k).startsWith("_unsent/")) found.push(String(k).slice("_unsent/".length));
        }
      }
      db.close();
    }
    return found;
  });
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

/** A note with one paragraph of text, made over REST (as another client would). */
export async function seedNote(page: Page, bookId: string, title: string, text: string) {
  const made = await page.request.post(`/api/books/${bookId}/notes`, { data: { title } });
  expect(made.ok(), `create note ${title}: ${made.status()}`).toBeTruthy();
  const { id } = await made.json();
  const content = JSON.stringify({
    type: "doc",
    content: [{ type: "paragraph", content: [{ type: "text", text }] }],
  });
  const put = await page.request.put(`/api/books/${bookId}/notes/${id}`, { data: { content } });
  expect(put.ok(), `write note ${title}: ${put.status()}`).toBeTruthy();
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
  // The binder, or the plain list of a book that cannot have one.
  const last = chapters[chapters.length - 1].title;
  await expect(
    chapterRow(page, last).or(page.locator("#plain-list .plain-row", { hasText: exactly(last) })),
  ).toBeVisible({ timeout: 30_000 });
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
 * Open the feedback rail beside the open chapter (`open`: false closes it) by its button,
 * which is there only once the chapter has feedback.
 */
export async function openFeedbackSidebar(page: Page, open = true) {
  await feedbackButton(page).click();
  const rail = page.locator(".editor-feedback-sidebar");
  await (open ? expect(rail).toBeVisible() : expect(rail).toBeHidden());
}

/** The button of the feedback rail, in the scene editor. */
export const feedbackButton = (page: Page) => page.locator(".editor-layout").getByRole("button", { name: "Feedback", exact: true });

/**
 * Open a chapter in the editor from its binder row; waits until it's ready.
 *
 * The prose editor is the model-first `rinch-editor-view` (not a
 * `contenteditable`): it mounts a `[data-pm-editor]` surface inside `#editor-main`,
 * and the whole editor pane (`.editor-layout`) is `display:none` until a chapter
 * pane is active — so the surface becoming *visible* is the "chapter loaded" signal.
 */
export async function openChapter(page: Page, title: string) {
  await openSheet(page);
  const item = chapterRow(page, title).locator(".brow");
  await expect(item).toBeVisible({ timeout: 15_000 });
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
 * The author done writing: Escape, which closes what is open over the text and, on a phone,
 * brings back the row of pane stops that typing puts away. Nothing else hides while writing.
 */
export async function returnChrome(page: Page) {
  await page.keyboard.press("Escape");
}

/** Open Settings from the dashboard topbar's gear icon. */
export async function openSettings(page: Page) {
  await page.locator(".dash-topbar-right .dash-settings").click();
  await expect(page).toHaveURL(/\/settings$/);
  await expect(page.getByRole("heading", { name: "Agent access" })).toBeVisible();
}

/**
 * Fork `chapter` from this device's copy once, as a second device's history would (§D8):
 * its next exchange is refused 409, and the canonical copy then fetched is `twin`'s (a
 * chapter imported with the same text, so a document unrelated to this device's that reads
 * the same), served under `chapter`'s own identity headers. Answers how many exchanges were
 * refused. A 409 alone is not a fork: a copy that shares the server's history is never
 * replaced, it just exchanges again.
 */
export async function forkOnce(page: Page, bookId: string, chapter: string, twin: string): Promise<() => number> {
  const twinBytes = await (await page.request.get(`/api/books/${bookId}/sync/chapter:${twin}`)).body();
  let refused = 0;
  let served = 0;
  await page.route(new RegExp(`/sync/chapter:${chapter}$`), async (route) => {
    const method = route.request().method();
    if (method === "POST" && refused === 0) {
      refused += 1;
      return route.fulfill({ status: 409, contentType: "application/json", body: JSON.stringify({ error: "forked" }) });
    }
    if (method === "GET" && refused === 1 && served === 0) {
      served += 1;
      const real = await route.fetch();
      return route.fulfill({ status: 200, headers: real.headers(), body: twinBytes });
    }
    return route.continue();
  });
  return () => refused;
}
