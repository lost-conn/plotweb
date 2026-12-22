import { test, expect, Page } from "@playwright/test";
import {
  addChapter,
  createBook,
  createNote,
  openChapter,
  openNote,
  registerNewUser,
  seedNote,
  serverChapterId,
  serverNotes,
  typeInEditor,
} from "./helpers";

/**
 * Sigil autocomplete + the context rail (notes revamp, card 2).
 *
 * Three things are being guarded here:
 *
 * 1. **The menu is anchored at the caret.** The note editor is rinch's model-first
 *    `editor-view`, not a `contenteditable`, so `document.getSelection()` describes
 *    nothing in it. The position comes from rinch's own `query_caret_position`, driven
 *    from the *model's* byte offset — see `editor_utils::caret_anchor`. If that route
 *    ever regresses the menu sits at the viewport origin, which is what the position
 *    assertion below catches.
 * 2. **`$` offers entities only, `@` reaches chapters too.**
 * 3. **The rail reads the edges in both directions**, including a chapter target.
 *
 * Typing goes through real keystrokes: the editor has no native editable, so
 * `.fill()` does nothing (same reason `typeInEditor` exists in helpers.ts).
 */

const NOTE_EDITOR = "#note-editor-main [data-pm-editor]";

/** Focus the note body and send real keystrokes. */
async function typeInNote(page: Page, text: string) {
  const surface = page.locator(NOTE_EDITOR);
  await surface.waitFor({ state: "visible", timeout: 15_000 });
  await surface.click();
  await page.keyboard.type(text);
}

/** Leave the note editor by the back arrow in its topbar, an exit that saves the note. Back
 * goes to what the pane showed before (with split panes on, P10f's default) or to the
 * manuscript (off): either way the note is left. */
async function leaveNote(page: Page) {
  await page.locator(".note-editor-topbar-left .rinch-action-icon").first().click();
  await expect(page.locator(".note-editor-pane:visible")).toHaveCount(0);
}

/** The menu rows currently offered, as `label` strings. */
function menuLabels(page: Page) {
  return page.locator(".sigil-menu .sigil-row .sigil-row-label");
}

test("sigils complete over real data and the rail shows both directions", async ({
  page,
}) => {
  await registerNewUser(page);
  await createBook(page, "Sigil Book");

  // A chapter to mention, an entity to reference, and a plain lore note that `$`
  // must not offer.
  await addChapter(page, "Three Doors");
  await createNote(page, "Vess");
  await createNote(page, "Vestibule lore");
  await createNote(page, "The siege");

  // Mark Vess as an entity through the facet strip. The strip patches only
  // `is_entity`; every other facet is left absent, meaning "leave alone".
  await openNote(page, "Vess");
  const entityFacet = page.locator("[data-facet=entity]");
  await expect(entityFacet).toBeVisible();
  await expect(entityFacet).not.toHaveClass(/is-on/);
  await entityFacet.click();
  await expect(entityFacet).toHaveClass(/is-on/);

  // Seed a tag from a *different* note. `#` offers tags the book's saved notes
  // already carry, which is a note's link index — the note being edited has not been
  // saved yet, so its own half-typed tag is deliberately not offered back to it.
  await typeInNote(page, "#winter cast");

  // ── `$` offers entities only ───────────────────────────────────────────────
  await openNote(page, "The siege");
  await typeInNote(page, "Held by $Ve");

  const menu = page.locator(".sigil-menu");
  await expect(menu).toBeVisible();
  // Vess (entity) and the create-new row. "Vestibule lore" is lore, so `$` — which
  // is participation — must not offer it.
  await expect(menuLabels(page)).toHaveText(["Vess", "Ve"]);

  // The menu hangs off the caret, not the viewport origin. The caret is partway
  // into a line of prose inside the editor, so both coordinates must be well clear
  // of zero and inside the editor's box.
  const editorBox = await page.locator(NOTE_EDITOR).boundingBox();
  const menuBox = await menu.boundingBox();
  expect(editorBox).not.toBeNull();
  expect(menuBox).not.toBeNull();
  expect(menuBox!.x).toBeGreaterThan(editorBox!.x);
  expect(menuBox!.y).toBeGreaterThan(editorBox!.y);

  // Choosing inserts the real token.
  await page.locator(".sigil-menu .sigil-row", { hasText: "Vess" }).first().click();
  await expect(menu).toBeHidden();
  await expect(page.locator(NOTE_EDITOR)).toContainText("$Vess");

  // ── `@` reaches chapters as well as notes ──────────────────────────────────
  await typeInNote(page, "in @Three");
  await expect(menu).toBeVisible();
  await expect(menuLabels(page).first()).toHaveText("Three Doors");
  await expect(
    page.locator(".sigil-menu .sigil-row").first().locator(".sigil-row-kind"),
  ).toHaveText("chapter");
  await page.locator(".sigil-menu .sigil-row").first().click();
  // A token cannot hold a space, so the title's space is written as a hyphen and
  // folded back when the edge is derived.
  await expect(page.locator(NOTE_EDITOR)).toContainText("@Three-Doors");

  // ── `#` offers tags already used in the book ───────────────────────────────
  await typeInNote(page, " #win");
  await expect(menuLabels(page)).toHaveText(["winter", "win"]);
  await page.keyboard.press("Escape");
  await expect(menu).toBeHidden();

  // ── The rail, both directions ──────────────────────────────────────────────
  // Leaving the note saves it, which is what derives the edges from the body.
  await openNote(page, "The siege");

  const outbound = page.locator(".note-rail-group.is-out");
  await expect(outbound.locator(".note-rail-label")).toHaveText([
    "Three Doors",
    "Vess",
  ]);


  // And the other way round: Vess knows the siege points at it.
  await openNote(page, "Vess");
  const inbound = page.locator(".note-rail-group.is-in");
  await expect(inbound.locator(".note-rail-label")).toHaveText(["The siege"]);
  await expect(page.locator(".note-rail-tag")).toHaveText(["#winter"]);

  // The backlink opens the note it names.
  await inbound.locator(".note-rail-row").first().click();
  // In this pane, or beside it with split panes on.
  await expect(page.locator(".note-editor-topbar-left").filter({ hasText: "The siege" })).toHaveCount(1);
});

test("the completion list can be chosen by touch on a phone", async ({ page }) => {
  // rinch fires `onclick` on **pointerdown**, which has broken scrollable tap-lists
  // before (rinch #104) — and a completion list is exactly that shape. A real tap is
  // the only way to prove it: a synthetic `click()` takes a different path entirely.
  await registerNewUser(page);
  await createBook(page, "Touch Book");
  await createNote(page, "Vess");
  await createNote(page, "The siege");

  await openNote(page, "Vess");
  await page.locator("[data-facet=entity]").click();
  await expect(page.locator("[data-facet=entity]")).toHaveClass(/is-on/);

  // Narrow only once the note is open: getting there is not what is under test.
  await openNote(page, "The siege");
  await page.setViewportSize({ width: 390, height: 844 });

  // The rail stacks under the prose at this width rather than squeezing it out.
  const railBox = await page.locator(".note-rail").boundingBox();
  const bodyBox = await page.locator(".note-editor-body").boundingBox();
  expect(railBox!.y).toBeGreaterThan(bodyBox!.y);

  await typeInNote(page, "Held by $Ve");
  await expect(page.locator(".sigil-menu")).toBeVisible();
  await expect(menuLabels(page).first()).toHaveText("Vess");

  // Tap the first row with genuine touch events.
  const session = await page.context().newCDPSession(page);
  const row = await page.locator(".sigil-menu .sigil-row").first().boundingBox();
  const x = row!.x + row!.width / 2;
  const y = row!.y + row!.height / 2;
  await session.send("Input.dispatchTouchEvent", {
    type: "touchStart",
    touchPoints: [{ x, y }],
  });
  await session.send("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });

  await expect(page.locator(".sigil-menu")).toBeHidden();
  await expect(page.locator(NOTE_EDITOR)).toContainText("$Vess");
});

test("a chapter shows which notes say it dramatises them", async ({ page }) => {
  // The chapter side of an `@` edge. A chapter body is prose and is never scanned for
  // sigils, so this is the notes' index read backwards — and the strip stays unmounted
  // when nothing points here, rather than holding a row open to say so.
  await registerNewUser(page);
  const bookId = await createBook(page, "Both Ways");
  await addChapter(page, "Three Doors");
  await createNote(page, "The siege");

  await openChapter(page, "Three Doors");
  await expect(page.locator(".chapter-backlinks")).toHaveCount(0);

  await openNote(page, "The siege");
  await typeInNote(page, "dramatised in @Three-Doors");
  await page.locator(".sigil-menu .sigil-row").first().click();
  await leaveNote(page);

  // Reload so the strip is fed from the stored index, not just what this tab happened to
  // have in memory: once the server has it, this device does too.
  const chapterId = await serverChapterId(page, bookId, "Three Doors");
  await expect
    .poll(async () => JSON.stringify((await serverNotes(page, bookId, ["The siege"]))[0].links ?? {}), {
      timeout: 30_000,
    })
    .toContain(chapterId);
  await page.goto(`/book/${bookId}`);
  await openChapter(page, "Three Doors");
  const strip = page.locator(".chapter-backlinks");
  await expect(strip.locator(".chapter-backlink")).toHaveText(["The siege"]);

  // And it opens the note that named it.
  await strip.locator(".chapter-backlink").first().click();
  await expect(page.locator(".note-editor-topbar-left")).toContainText("The siege");
});

test("a reload straight after leaving the note still shows what it dramatises", async ({ page }) => {
  // The shape this spec used to have, and the one that failed on a busy machine: the
  // reload comes before the note's save (its index, written into the project) has been
  // stored on this device or pushed, while the text itself was saved at every keystroke.
  // The device keeps the save in one small write until the project is stored, and makes
  // it again on opening (`local_project::keep_until_stored`), so the strip shows at once;
  // the server's own derivation from the synced text (`note_index`) is the backstop.
  test.setTimeout(120_000);
  await registerNewUser(page);
  const bookId = await createBook(page, "Both Ways");
  await addChapter(page, "Three Doors");
  await createNote(page, "The siege");
  await serverChapterId(page, bookId, "Three Doors");
  await serverNotes(page, bookId, ["The siege"]);

  await openNote(page, "The siege");
  await typeInNote(page, "dramatised in @Three-Doors");
  await page.locator(".sigil-menu .sigil-row").first().click();
  await leaveNote(page);
  // Long enough for the backstop too: the server's quiet period and the next sync poll.
  await reloadAndAwaitStrip(page, bookId, 60_000);
});

/** Open the book again at once, wait for the chapter's strip, and log how long it took. */
async function reloadAndAwaitStrip(page: Page, bookId: string, timeout: number) {
  const started = Date.now();
  await page.goto(`/book/${bookId}`);
  await openChapter(page, "Three Doors");
  const opened = Date.now();
  await expect(page.locator(".chapter-backlinks .chapter-backlink")).toHaveText(["The siege"], { timeout });
  const shown = Date.now();
  console.log(`[strip] ${test.info().title}: ${shown - started} ms after the reload, ${shown - opened} ms after the chapter opened`);
}

test("a reload before the note's save is stored makes the save again from this device", async ({ page }) => {
  // Nothing reaches the server once the note is open (every sync request fails), so the
  // server cannot derive anything: what the reloaded page shows is this device's alone.
  // The reload comes straight after leaving the note, before its save's project write
  // has been stored; the save kept beside it is made again when the book opens.
  test.setTimeout(120_000);
  await registerNewUser(page);
  const bookId = await createBook(page, "Both Ways");
  await addChapter(page, "Three Doors");
  await createNote(page, "The siege");
  await serverChapterId(page, bookId, "Three Doors");
  await serverNotes(page, bookId, ["The siege"]);

  await page.route((url) => url.pathname.includes("/sync/"), (route) => route.abort());
  await openNote(page, "The siege");
  await typeInNote(page, "dramatised in @Three-Doors");
  await page.locator(".sigil-menu .sigil-row").first().click();
  await leaveNote(page);
  await reloadAndAwaitStrip(page, bookId, 15_000);
});

test("a reload while the note is still being written keeps its save", async ({ page }) => {
  // The same, without leaving the note: its save is still waiting for the editor's
  // pause when the page goes, so the page writes it as it hides (`pagehide`).
  test.setTimeout(120_000);
  await registerNewUser(page);
  const bookId = await createBook(page, "Both Ways");
  await addChapter(page, "Three Doors");
  await createNote(page, "The siege");
  await serverChapterId(page, bookId, "Three Doors");
  await serverNotes(page, bookId, ["The siege"]);

  await page.route((url) => url.pathname.includes("/sync/"), (route) => route.abort());
  await openNote(page, "The siege");
  await typeInNote(page, "dramatised in @Three-Doors");
  await page.locator(".sigil-menu .sigil-row").first().click();
  await reloadAndAwaitStrip(page, bookId, 15_000);
});

test("a note save kept on this device is made when the book opens, only where nothing changed since", async ({
  page,
}) => {
  // What a reload leaves when it comes before the note's project write was stored: the
  // save kept in `localStorage` (`plotweb_note_save/{book}/{note}`: the heading, what the
  // note held before it, the project's heads just after it, when it was made; never the
  // text, the index is derived again from the stored body). Planted here by hand, with
  // heads the stored project does not have, so the race is not left to chance. One
  // save's note still has the title it had before the save: it is renamed. The other's
  // was renamed since (here, another device): its old rename is not made over that.
  test.setTimeout(120_000);
  await registerNewUser(page);
  const bookId = await createBook(page, "Both Ways");
  await addChapter(page, "Three Doors");
  await createNote(page, "The siege");
  await createNote(page, "The march");
  const notes = await serverNotes(page, bookId, ["The siege", "The march"]);
  const siege = notes.find((n) => n.title === "The siege")!;
  const march = notes.find((n) => n.title === "The march")!;

  const at = Math.floor(Date.now() / 1000);
  const made = ["ab".repeat(32)];
  const planted: Array<[string, string]> = [
    [
      `plotweb_note_save/${bookId}/${siege.id}`,
      JSON.stringify({ title: "Siege of Ash", color: null, was: { title: "The siege" }, made, at }),
    ],
    [
      `plotweb_note_save/${bookId}/${march.id}`,
      JSON.stringify({ title: "March of Ash", color: null, was: { title: "A title it had elsewhere" }, made, at }),
    ],
  ];
  await page.evaluate((planted) => planted.forEach(([key, save]) => localStorage.setItem(key, save)), planted);

  await page.goto(`/book/${bookId}`);
  await openChapter(page, "Three Doors");
  await serverNotes(page, bookId, ["Siege of Ash", "The march"]);
  // Both are done with and forgotten; the second never wrote its title.
  await expect
    .poll(() => page.evaluate((keys) => keys.map((k) => localStorage.getItem(k)), planted.map(([k]) => k)), {
      timeout: 15_000,
    })
    .toEqual([null, null]);
  const after = await serverNotes(page, bookId, ["Siege of Ash", "The march"]);
  expect(after.some((n) => n.title === "March of Ash")).toBe(false);
});

test("a device that never got the note's index still sees what it dramatises", async ({
  page,
  browser,
  baseURL,
}) => {
  // The same loss made certain: this device's project never reaches the server once the
  // sigil is typed, so the note's index exists only here. Its text syncs on its own.
  // Another device must still be told which notes point at the chapter.
  test.setTimeout(120_000);
  await registerNewUser(page);
  const bookId = await createBook(page, "Both Ways");
  await addChapter(page, "Three Doors");
  await createNote(page, "The siege");
  const chapterId = await serverChapterId(page, bookId, "Three Doors");
  await serverNotes(page, bookId, ["The siege"]);

  await page.route((url) => url.pathname.includes("/sync/project:"), (route) => route.abort());
  await openNote(page, "The siege");
  await typeInNote(page, "dramatised in @Three-Doors");
  await page.locator(".sigil-menu .sigil-row").first().click();
  await leaveNote(page);
  // The text has reached the server; the index has not been sent.
  await expect
    .poll(async () => (await serverNotes(page, bookId, ["The siege"]))[0].content ?? "", { timeout: 30_000 })
    .toContain("@Three-Doors");

  const other = await browser.newContext({ baseURL });
  await other.addCookies(await page.context().cookies());
  const second = await other.newPage();
  await second.goto(`/book/${bookId}`);
  await openChapter(second, "Three Doors");
  await expect(second.locator(".chapter-backlinks .chapter-backlink")).toHaveText(["The siege"], {
    timeout: 60_000,
  });
  // Derived on the server, from the text: the edge names the chapter.
  expect(JSON.stringify((await serverNotes(page, bookId, ["The siege"]))[0].links ?? {})).toContain(chapterId);
  await other.close();
});

test("notes arriving mid-session do not disturb the chapter editor", async ({ page }) => {
  // The "Notes here" strip reads `store.notes` inside the chapter editor's render, so
  // it is fair to ask whether a notes list landing mid-sentence rebuilds the editor
  // under the caret — which would reset the on-screen keyboard's mirror and lose the
  // author's place. It does not: `rsx!`'s `if` desugars to rinch's `show_dom`, which
  // swaps only its own subtree and only when the boolean actually flips.
  //
  // This pins that down where it would otherwise be an argument about generated code.
  // The note is made elsewhere while the caret is live, and arrives with this device's
  // next sync poll.
  test.setTimeout(120_000);
  await registerNewUser(page);
  const bookId = await createBook(page, "Mid-session");
  await addChapter(page, "Chapter One");
  // The note names the chapter by its title, so the server has to know it.
  await serverChapterId(page, bookId, "Chapter One");
  await openChapter(page, "Chapter One");
  await typeInEditor(page, "hello word here");

  // Stamp the live editor surface so a rebuild is detectable at all.
  await page.evaluate(() => {
    (document.querySelector("#editor-main [data-pm-editor]") as any).__probe = "alive";
  });
  const caret = () =>
    page.evaluate(
      () => (document.querySelector("[data-pm-capture]") as HTMLTextAreaElement)?.selectionStart,
    );
  expect(await caret()).toBe(15);
  await expect(page.locator(".chapter-backlinks")).toHaveCount(0);

  // Let the note land: the strip appears, and nothing else may move.
  await seedNote(page, bookId, "Vess", "@Chapter-One");
  await expect(page.locator(".chapter-backlinks")).toHaveCount(1, { timeout: 60_000 });

  expect(
    await page.evaluate(
      () => (document.querySelector("#editor-main [data-pm-editor]") as any).__probe ?? "REBUILT",
    ),
  ).toBe("alive");
  expect(await caret()).toBe(15);

  // And the next keystroke still lands at the caret, not at the start of the block.
  await page.keyboard.type("!");
  await expect(page.locator("#editor-main [data-pm-editor]")).toContainText("hello word here!");
});
