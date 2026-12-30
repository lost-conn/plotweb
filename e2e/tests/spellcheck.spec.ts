import { test, expect, Page } from "@playwright/test";
import {
  addChapter,
  createBook,
  createNote,
  importChapters,
  login,
  openChapter,
  openNote,
  reachedServer,
  registerNewUser,
  returnChrome,
  serverNotes,
  typeInEditor,
  unsentLabels,
} from "./helpers";
import { binderBook, menu, row, showSettings } from "./binder-helpers";
import { secondManuscript } from "./legacy-device";
import { clickRow, editorOf, onePane, paneCount, splitPanes, typeIn } from "./panes-helpers";

/**
 * The squiggle is a decoration, not document content: rinch's editor view wraps
 * a decorated run in `<span data-pm-deco class="…">`, and the spellcheck plugin
 * asks for the class `pm-spell-error` (see `plotweb-web/src/spell/plugin.rs`).
 * So this locator is the whole contract between the plugin and the screen.
 */
const squiggles = (page: Page) =>
  page.locator("#editor-main [data-pm-deco].pm-spell-error");

const squiggle = (page: Page, word: string) => squiggles(page).filter({ hasText: word });

/**
 * The dictionary is ~860 KB fetched from `/api/dictionaries/en_US.*` and parsed
 * in wasm on first use, so the *first* squiggle of a run can be several seconds
 * behind the keystroke that earned it. Later ones come off the cached copy.
 */
const FIRST_SQUIGGLE_TIMEOUT = 25_000;

/**
 * Move the caret out of whatever word it is sitting in.
 *
 * The plugin withholds the squiggle on the word under a collapsed caret — a word
 * being typed is not yet a misspelling — and a right-click *places* the caret in
 * the word it opens the menu on. So after any menu action, the caret has to leave
 * before "is it still underlined?" means anything.
 */
async function caretToEndOfLine(page: Page) {
  await page.keyboard.press("End");
}

test("a misspelling is underlined, and 'Add to dictionary' clears it for good", async ({
  page,
}) => {
  await registerNewUser(page);
  const bookId = await createBook(page, "Spellcheck Novel");
  await addChapter(page, "Chapter One");
  await openChapter(page, "Chapter One");

  // Two typos, so "the squiggle went away" can be told apart from "squiggles
  // stopped working". The trailing space matters: it moves the caret off the
  // last word, which would otherwise be treated as still being typed.
  await typeInEditor(page, "She recieved the letter adn waited ");

  await expect(squiggle(page, "recieved")).toBeVisible({ timeout: FIRST_SQUIGGLE_TIMEOUT });
  await expect(squiggles(page)).toHaveCount(2);

  // Right-click it. Both rinch backends move the caret to a context press before
  // the app's `oncontextmenu` runs, which is how the menu knows which word it is.
  await squiggle(page, "recieved").click({ button: "right" });
  const menu = page.locator(".spell-menu");
  await expect(menu).toBeVisible();
  await expect(menu.locator(".spell-menu-suggestion", { hasText: "received" })).toBeVisible();

  await menu.getByText("Add to dictionary").click();
  await expect(menu).toHaveCount(0);

  await caretToEndOfLine(page);
  await expect(squiggle(page, "recieved")).toHaveCount(0);
  await expect(squiggle(page, "adn")).toBeVisible();

  // The word reached the account, not just this tab.
  await expect
    .poll(async () => {
      const resp = await page.request.get("/api/me/dictionary");
      const body = (await resp.json()) as { words: string[] };
      return body.words;
    })
    .toContain("recieved");

  // The prose itself is on the server too.
  await reachedServer(page, bookId, "Chapter One", "adn waited");

  // A full reload: a new speller, a new local dictionary read, the same verdict.
  await page.goto(`/book/${bookId}`);
  await openChapter(page, "Chapter One");
  await expect(page.locator("#editor-main")).toContainText("She recieved the letter adn waited");
  // `adn` coming back is what proves the checker ran at all on this load — so a
  // silent failure to load the dictionary cannot pass as "no misspellings".
  await expect(squiggle(page, "adn")).toBeVisible({ timeout: FIRST_SQUIGGLE_TIMEOUT });
  await expect(squiggle(page, "recieved")).toHaveCount(0);
});

test("a suggestion replaces the word, and 'Ignore' only lasts the session", async ({
  page,
}) => {
  await registerNewUser(page);
  const bookId = await createBook(page, "Suggestion Novel");
  await addChapter(page, "Chapter One");
  await openChapter(page, "Chapter One");

  await typeInEditor(page, "They seperate the herds ");
  await expect(squiggle(page, "seperate")).toBeVisible({ timeout: FIRST_SQUIGGLE_TIMEOUT });

  await squiggle(page, "seperate").click({ button: "right" });
  await page.locator(".spell-menu-suggestion", { hasText: "separate" }).first().click();
  await expect(page.locator(".spell-menu")).toHaveCount(0);
  await expect(page.locator("#editor-main")).toContainText("They separate the herds");
  await caretToEndOfLine(page);
  await expect(squiggles(page)).toHaveCount(0);

  // Now a word no dictionary will ever hold, dismissed with "Ignore".
  await typeInEditor(page, "and Vashkeep burned ");
  await expect(squiggle(page, "Vashkeep")).toBeVisible({ timeout: FIRST_SQUIGGLE_TIMEOUT });
  await squiggle(page, "Vashkeep").click({ button: "right" });
  await page.locator(".spell-menu").getByText("Ignore").click();
  await caretToEndOfLine(page);
  await expect(squiggle(page, "Vashkeep")).toHaveCount(0);

  // Session-only: it is not pushed to the account…
  const resp = await page.request.get("/api/me/dictionary");
  const body = (await resp.json()) as { words: string[] };
  expect(body.words).not.toContain("Vashkeep");

  // …and a reload underlines it again.
  await reachedServer(page, bookId, "Chapter One", "Vashkeep burned");
  await page.goto(`/book/${bookId}`);
  await openChapter(page, "Chapter One");
  await expect(squiggle(page, "Vashkeep")).toBeVisible({ timeout: FIRST_SQUIGGLE_TIMEOUT });
});

// ── The switch is each manuscript's ──────────────────────────────────────────

const TIDE_SCENE = "Low water";
const SALT = "The Salt Road";

/** The manuscript page's switch, and whether it is on. */
const spellSwitch = (page: Page) => page.locator("#ms-spellcheck").getByRole("switch");
const flip = (page: Page) => page.locator("#ms-spellcheck .rinch-switch").click();
const switchIs = (page: Page, on: boolean) =>
  expect(page.locator("#ms-spellcheck .rinch-switch")).toHaveClass(on ? /rinch-switch--checked/ : /^(?!.*--checked)/);
const paneSquiggles = (page: Page, n: number) => editorOf(page, n).locator("[data-pm-deco].pm-spell-error");

async function openSettingsOf(page: Page, manuscript: string) {
  await row(page, manuscript).locator(".brow").click();
  await expect(page.locator("#manuscript-view .chapters-pane-header")).toContainText(manuscript);
  await showSettings(page);
}

async function openRow(page: Page, title: string) {
  await row(page, title).locator(".brow").click();
  await expect(page.locator(".editor-title-input input")).toHaveValue(title);
}

/** The server's copy of the text of section `title` of manuscript `ms` (the primary if none). */
async function serverText(page: Page, bookId: string, title: string, ms?: string): Promise<string> {
  const query = ms ? `?manuscript=${ms}` : "";
  const rows = (await (await page.request.get(`/api/books/${bookId}/sections${query}`)).json()) as Array<{
    title: string;
    content: string;
  }>;
  return rows.find((r) => r.title === title)?.content ?? "";
}

/** "The Salt Road" (Harbour) and "Tidewater" (Low water), each scene with a misspelling. */
async function twoManuscripts(page: Page): Promise<{ bookId: string; tide: string }> {
  const bookId = await binderBook(page, SALT, [{ title: "Harbour", paragraphs: ["A recieved letter."] }]);
  await createNote(page, "Ines");
  const ines = (await serverNotes(page, bookId, ["Ines"])).find((n) => n.title === "Ines")!.id as string;
  const tide = crypto.randomUUID();
  await secondManuscript(page, bookId, { id: tide, title: "Tidewater" }, { id: crypto.randomUUID(), title: TIDE_SCENE }, ines);
  await page.goto(`/project/${bookId}`);
  await expect(row(page, TIDE_SCENE)).toBeVisible({ timeout: 30_000 });
  await openRow(page, TIDE_SCENE);
  await typeInEditor(page, "They seperate here ");
  await expect.poll(() => serverText(page, bookId, TIDE_SCENE, tide), { timeout: 30_000 }).toContain("seperate");
  return { bookId, tide };
}

test("a manuscript is spellchecked until its switch is turned off, and the choice outlives a reload", async ({ page }) => {
  test.setTimeout(120_000);
  await onePane(page);
  const { bookId } = await twoManuscripts(page);
  await expect(squiggle(page, "seperate")).toBeVisible({ timeout: FIRST_SQUIGGLE_TIMEOUT });
  // The switch is no longer Typography's.
  await returnChrome(page);
  await page.locator("#tool-typography").click();
  await expect(page.locator("#pw-paragraph-indent")).toBeVisible();
  await expect(page.locator("#pw-spellcheck")).toHaveCount(0);

  await openSettingsOf(page, "Tidewater");
  await switchIs(page, true);
  await flip(page);
  await switchIs(page, false);
  await expect(spellSwitch(page)).not.toBeChecked();

  // Off in Tidewater's scene, on in the other manuscript's, and a note follows the one open.
  await openRow(page, TIDE_SCENE);
  await expect(page.locator("#editor-main")).toContainText("seperate");
  await expect(squiggles(page)).toHaveCount(0);
  await openRow(page, "Harbour");
  await expect(squiggle(page, "recieved")).toBeVisible();

  await openNote(page, "Ines");
  await page.locator("#note-editor-main [data-pm-editor]").click();
  await page.keyboard.type("She beleived it ");
  const inNote = page.locator("#note-editor-main [data-pm-deco].pm-spell-error");
  await expect(inNote).toHaveText(["beleived"]);
  await openRow(page, TIDE_SCENE);
  await openNote(page, "Ines");
  await expect(page.locator("#note-editor-main")).toContainText("beleived");
  await expect(inNote).toHaveCount(0);

  // All of it sent, the switch with the project, then from nothing.
  await reachedServer(page, bookId, "Ines", "beleived", "notes");
  await expect.poll(() => unsentLabels(page), { timeout: 20_000 }).toEqual([]);
  await page.goto(`/project/${bookId}`);
  await openRow(page, "Harbour");
  await expect(squiggle(page, "recieved")).toBeVisible({ timeout: FIRST_SQUIGGLE_TIMEOUT });
  await openRow(page, TIDE_SCENE);
  await expect(page.locator("#editor-main")).toContainText("seperate");
  await expect(squiggles(page)).toHaveCount(0);
  await openSettingsOf(page, "Tidewater");
  await switchIs(page, false);
  await openSettingsOf(page, SALT);
  await switchIs(page, true);
});

test("two panes each follow their own manuscript, live, and a change from another device too", async ({ page, browser }) => {
  test.setTimeout(180_000);
  await page.setViewportSize({ width: 1600, height: 900 });
  await splitPanes(page);
  const account = await registerNewUser(page);
  const bookId = await createBook(page, SALT);
  await importChapters(page, bookId, [{ title: "Harbour", paragraphs: ["A recieved letter."] }]);
  await page.goto(`/project/${bookId}`);
  await expect(row(page, "Harbour")).toBeVisible({ timeout: 30_000 });
  await createNote(page, "Ines");
  const ines = (await serverNotes(page, bookId, ["Ines"])).find((n) => n.title === "Ines")!.id as string;
  const tide = crypto.randomUUID();
  await secondManuscript(page, bookId, { id: tide, title: "Tidewater" }, { id: crypto.randomUUID(), title: TIDE_SCENE }, ines);
  await page.goto(`/project/${bookId}`);
  await expect(row(page, TIDE_SCENE)).toBeVisible({ timeout: 30_000 });

  await clickRow(page, TIDE_SCENE);
  await typeIn(page, 0, " They seperate here ");
  await clickRow(page, "Harbour", "Shift");
  await paneCount(page, 2);
  await expect(paneSquiggles(page, 0)).toHaveText(["seperate"], { timeout: FIRST_SQUIGGLE_TIMEOUT });
  await expect(paneSquiggles(page, 1)).toHaveText(["recieved"]);

  // A third pane, Tidewater's own page: its switch quiets its scene and no other.
  await clickRow(page, "Tidewater", "Shift");
  await paneCount(page, 3);
  await showSettings(page);
  await flip(page);
  await switchIs(page, false);
  await expect(paneSquiggles(page, 0)).toHaveCount(0);
  await expect(paneSquiggles(page, 1)).toHaveText(["recieved"]);
  await flip(page);
  await expect(paneSquiggles(page, 0)).toHaveText(["seperate"]);

  // Another device turns the first manuscript's off.
  const context = await browser.newContext();
  const other = await context.newPage();
  await onePane(other);
  await login(other, account.username, account.password);
  await expect(other.getByText(account.username, { exact: false }).first()).toBeVisible();
  await other.goto(`/project/${bookId}`);
  await expect(row(other, TIDE_SCENE)).toBeVisible({ timeout: 30_000 });
  await openSettingsOf(other, SALT);
  await flip(other);
  await switchIs(other, false);

  await expect(paneSquiggles(page, 1)).toHaveCount(0, { timeout: 60_000 });
  await expect(paneSquiggles(page, 0)).toHaveText(["seperate"]);
  await context.close();
});

test("a draft takes its manuscript's switch", async ({ page }) => {
  test.setTimeout(120_000);
  await onePane(page);
  await binderBook(page, SALT, [{ title: "Dawn", paragraphs: ["A recieved letter."] }]);
  await openSettingsOf(page, SALT);
  await flip(page);
  await switchIs(page, false);

  await menu(page, SALT, "Draft 2 from this manuscript");
  await page.locator(".pw-sheet-body:visible").getByRole("button", { name: "Make the copy" }).click();
  await expect(page.locator("#copied-from")).toBeVisible({ timeout: 60_000 });
  await showSettings(page);
  await switchIs(page, false);
  // Its own from here on.
  await flip(page);
  await switchIs(page, true);
  await openSettingsOf(page, SALT);
  await switchIs(page, false);
});
