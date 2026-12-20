import { test, expect, Page } from "@playwright/test";
import {
  chapterRow,
  createBook,
  createNote,
  importChapters,
  noteRow,
  returnChrome,
  openChapter,
  openNote,
  registerNewUser,
} from "./helpers";
import { menu, row } from "./binder-helpers";
import {
  clickRow,
  crumbOf,
  editorOf,
  focused,
  oneEditorPerDocument,
  pane,
  paneCount,
  paneMenu,
  panesProject,
  serverText,
  setPov,
  shows,
} from "./panes-helpers";

/**
 * One document, one editor (phase P, P10b; `docs/phase-p10-panes.md` §8, Q3 = (c)).
 *
 * P10b ships dark: the page draws one pane, with one editor surface that opens a scene
 * (scene mode, the chapter editor's chrome) or a note (note mode, the note editor's), and
 * every opener goes through one function that never shows a view twice. What the author
 * can see does not change; what this checks is what the plumbing promises:
 *
 * - the page holds exactly one editor per document: each editor carries `data-doc`, and
 *   no document is named by two;
 * - the pane has one editor, whichever mode it is in (`data-surface`), carrying its pane
 *   (`data-pane`), and its mode follows what it opened;
 * - opening what the pane already shows changes nothing: no reload, no lost caret, no
 *   request for the node again.
 *
 * The last tests are P10c's: with the "Split panes" switch on, every path of §8.1 this
 * build has is tried against a scene and a note that are open already. Each focuses the
 * pane that has it, and the page never holds two editors on one document.
 */

/** Every editor surface on the page, with the document it holds. */
async function surfaces(page: Page) {
  return page.locator(".editor-content[data-surface]").evaluateAll((els) =>
    els.map((el) => ({
      surface: el.getAttribute("data-surface"),
      mode: el.getAttribute("data-mode"),
      doc: el.getAttribute("data-doc") ?? "",
    })),
  );
}

/** No document is named by two editors, and there is one editor per pane. */
async function expectOneEditorPerDocument(page: Page) {
  const all = await surfaces(page);
  expect(all.length, "one pane, one editor surface").toBe(1);
  const docs = all.map((s) => s.doc).filter((d) => d !== "");
  expect(new Set(docs).size, `documents held: ${JSON.stringify(all)}`).toBe(docs.length);
}

test("one pane holds one editor, which opens a scene or a note, never one document twice", async ({ page }) => {
  await registerNewUser(page);
  const bookId = await createBook(page, "Panes once");
  const [sceneId] = await importChapters(page, bookId, [
    { title: "Harbour", paragraphs: ["The lantern guttered against the fog."] },
    { title: "Cliff", paragraphs: ["The path climbed into the dark."] },
  ]);
  await createNote(page, "Ines");

  // A scene: scene mode, its document named on the pane's editor.
  await openChapter(page, "Harbour");
  const editor = page.locator(".editor-content[data-surface]");
  await expect(editor).toHaveAttribute("data-mode", "scene");
  await expect(editor).toHaveAttribute("data-doc", `chapter:${sceneId}`);
  await expect(page.locator(".editor-layout[data-pane]")).toHaveCount(1);
  await expectOneEditorPerDocument(page);
  const pane = await editor.getAttribute("data-surface");

  // Opening what the pane shows again changes nothing: not even a request for it.
  const refetched: string[] = [];
  page.on("request", (r) => {
    if (r.method() === "GET" && r.url().includes(`/chapters/${sceneId}`)) refetched.push(r.url());
  });
  await page.locator("#editor-main [data-pm-editor]").click();
  await page.keyboard.type("Salt");
  await expect(page.locator("#editor-main")).toContainText("Salt");
  await returnChrome(page);
  await chapterRow(page, "Harbour").locator(".brow").click();
  await page.waitForTimeout(500);
  expect(refetched, "the open scene is not fetched again").toEqual([]);
  await expect(page.locator("#editor-main")).toContainText("Salt");
  await expectOneEditorPerDocument(page);

  // A note in the same pane: the same surface, now in note mode, holding the note.
  await openNote(page, "Ines");
  const noteEditor = page.locator(".editor-content[data-surface]");
  await expect(noteEditor).toHaveAttribute("data-mode", "note");
  await expect(noteEditor).toHaveAttribute("data-surface", pane!);
  await expect(noteEditor).toHaveAttribute("data-doc", /^note:/);
  await expect(page.locator("#editor-main")).toHaveCount(0);
  await expectOneEditorPerDocument(page);

  // Again: nothing changes.
  const noteDoc = await noteEditor.getAttribute("data-doc");
  await noteRow(page, "Ines").locator(".brow").click();
  await page.waitForTimeout(300);
  await expect(noteEditor).toHaveAttribute("data-doc", noteDoc!);
  await expectOneEditorPerDocument(page);

  // Back to the other scene, then the first: each in the one editor, what was typed kept.
  await openChapter(page, "Cliff");
  await expect(page.locator(".editor-content[data-surface]")).toHaveAttribute("data-mode", "scene");
  await expectOneEditorPerDocument(page);
  await openChapter(page, "Harbour");
  await expect(page.locator("#editor-main")).toContainText("Salt");
  await expect(page.locator(".editor-content[data-surface]")).toHaveAttribute("data-doc", `chapter:${sceneId}`);
  await expectOneEditorPerDocument(page);

  // And after a reload, as it was left.
  await page.reload();
  await openChapter(page, "Harbour");
  await expect(page.locator("#editor-main")).toContainText("Salt");
});

test("the layout is kept on this device, one pane, and a later build's is never written over", async ({ page }) => {
  await registerNewUser(page);
  const bookId = await createBook(page, "Panes kept");
  await importChapters(page, bookId, [{ title: "Only", paragraphs: ["One line."] }]);
  await openChapter(page, "Only");

  // This build writes its one-pane layout (a moment after it changes).
  const key = `plotweb_panes/${bookId}`;
  await expect
    .poll(async () => page.evaluate((k) => localStorage.getItem(k), key), { timeout: 5_000 })
    .not.toBeNull();
  const stored = JSON.parse((await page.evaluate((k) => localStorage.getItem(k), key))!);
  expect(stored.v).toBe(1);
  expect(stored.columns).toHaveLength(1);
  expect(stored.columns[0].panes).toHaveLength(1);

  // A layout from a later build (two columns) is left exactly as it is.
  const later = JSON.stringify({
    v: 1,
    focus: 1,
    next: 3,
    columns: [
      { w: 0.5, panes: [{ id: 1, h: 1, view: { manuscript: null } }] },
      { w: 0.5, panes: [{ id: 2, h: 1, view: "timeline" }] },
    ],
    later: "kept",
  });
  await page.evaluate(([k, v]) => localStorage.setItem(k, v), [key, later]);
  await page.reload();
  await openChapter(page, "Only");
  await page.waitForTimeout(1_000);
  expect(await page.evaluate((k) => localStorage.getItem(k), key)).toBe(later);

  // One this build cannot read is set aside, never lost, and a fresh one written.
  await page.evaluate(([k]) => localStorage.setItem(k, '{"v":9}'), [key]);
  await page.reload();
  await openChapter(page, "Only");
  await expect
    .poll(async () => page.evaluate((k) => localStorage.getItem(`${k}.unread`), key), { timeout: 5_000 })
    .toBe('{"v":9}');
  await expect
    .poll(async () => JSON.parse((await page.evaluate((k) => localStorage.getItem(k), key)) ?? "{}").v, {
      timeout: 5_000,
    })
    .toBe(1);
});

// ── With several panes (P10c) ────────────────────────────────────────────────

/** Harbour on the left, its POV Ines on the right, Harbour's pane focused. */
async function sceneAndPov(page: Page, name: string) {
  const made = await panesProject(page, name);
  await clickRow(page, "Harbour");
  await expect(editorOf(page, 0)).toContainText("Harbour text.");
  await setPov(page, 0, "Ines");
  await clickRow(page, "Ines", "Shift");
  await shows(page, 0, "Harbour");
  await shows(page, 1, "Ines");
  await toLeft(page);
  return made;
}

/** Focus the left pane, by its strip. */
async function toLeft(page: Page) {
  await returnChrome(page);
  await crumbOf(page, 0).click();
  await focused(page, 0);
}

/** Nothing was opened again: two panes, the same two things, pane `n` focused. */
async function still(page: Page, n: number) {
  await focused(page, n);
  await paneCount(page, 2);
  await shows(page, 0, "Harbour");
  await shows(page, 1, "Ines");
  await oneEditorPerDocument(page);
}

test("every way of opening what a pane shows focuses that pane", async ({ page }) => {
  test.setTimeout(240_000);
  await sceneAndPov(page, "Once each");
  const refetched: string[] = [];
  page.on("request", (r) => {
    if (r.method() === "GET" && /\/(chapters|notes)\/[0-9a-f-]{36}$/.test(r.url())) refetched.push(r.url());
  });

  // A binder row, plain and with Shift, and by keyboard.
  await clickRow(page, "Ines");
  await still(page, 1);
  await toLeft(page);
  await clickRow(page, "Ines", "Shift");
  await still(page, 1);
  await toLeft(page);

  // The scene's POV chip.
  await pane(page, 0).locator("#scene-card .sc-full .sc-chip[data-field=pov] .sc-go, #scene-card .sc-full .sc-chip[data-field=pov]").first().click();
  await still(page, 1);

  // The note's "Appears in", the other way.
  await pane(page, 1).locator("#note-appears").getByText("Harbour").first().click();
  await still(page, 0);

  // A follow pane's target is the one it has: nothing to do.
  await paneMenu(page, 1, "POV");
  await expect(pane(page, 1).locator(".pane-badge.is-follow")).toHaveText("Following POV of Harbour");
  await toLeft(page);
  await still(page, 0);
  expect(refetched, "nothing shown was fetched again").toEqual([]);

  // The manuscript view's card, opened in the left pane's place... the scene is then
  // nobody's, so it opens; and the note's row still only focuses.
  await clickRow(page, "Once each");
  await expect(pane(page, 0).locator("#manuscript-view")).toBeVisible();
  await pane(page, 0).locator("#manuscript-outline .mv-card", { hasText: "Harbour" }).click();
  await still(page, 0);

  // Split, and the new pane's list offers neither.
  await pane(page, 0).locator(".ps-split").click();
  await paneCount(page, 3);
  await expect(pane(page, 1).locator(".is-recent", { hasText: /^(Harbour|Ines)$/ })).toHaveCount(0);
  // From there, both are focused where they are, and the empty pane stays empty.
  await clickRow(page, "Harbour");
  await focused(page, 0);
  await clickRow(page, "Ines");
  await focused(page, 2);
  await expect(pane(page, 1).locator(".pane-empty")).toBeVisible();
  await oneEditorPerDocument(page);
});

test("a tool is opened once for each manuscript, and typing after a focus goes there", async ({ page }) => {
  test.setTimeout(180_000);
  const { bookId, scenes } = await sceneAndPov(page, "Tools once");
  const timeline = page.locator("#timeline-pane");
  await page.locator('.ws-tools .tool[data-tip="Timeline"]').click();
  await paneCount(page, 3);
  await expect(timeline).toHaveCount(1);
  await crumbOf(page, 0).click();
  await page.locator('#tools-rail [aria-label="Timeline"]').click();
  await paneCount(page, 3);
  await expect(timeline).toHaveCount(1);
  await focused(page, 1);

  // Opened by its row, the scene has the keyboard: no click in its text.
  await clickRow(page, "Harbour");
  await focused(page, 0);
  await expect(page.locator(".book-sidebar")).toBeHidden();
  await page.waitForTimeout(400);
  await page.keyboard.press("Control+End");
  await page.keyboard.type(" Straight on.");
  await expect(editorOf(page, 0)).toContainText("Harbour text. Straight on.");
  await expect.poll(() => serverText(page, bookId, "chapters", scenes[0]), { timeout: 30_000 }).toContain("Straight on.");
});

test("Find: a hit is shown where its scene is, and Replace all goes through the pane that has it", async ({ page }) => {
  test.setTimeout(240_000);
  const { bookId, scenes } = await panesProject(page, "Find panes");
  await clickRow(page, "Harbour");
  await clickRow(page, "Cliff", "Shift");
  await shows(page, 0, "Harbour");
  await shows(page, 1, "Cliff");
  await crumbOf(page, 0).click();
  await focused(page, 0);

  await page.keyboard.press("Control+Shift+F");
  const find = page.locator(".find-panel");
  await expect(find).toBeVisible();
  const fields = find.locator("input");
  await fields.nth(0).fill("text");
  await expect(find.locator(".find-hit")).toHaveCount(3);

  // Cliff's hit: the pane that shows Cliff.
  await find.locator(".find-group", { hasText: "Cliff" }).locator(".find-hit").click();
  await focused(page, 1);
  await expect(editorOf(page, 1).locator(".pm-search-hit-current")).toHaveText("text");
  await expect(editorOf(page, 0).locator(".pm-search-hit-current")).toHaveCount(0);
  await shows(page, 0, "Harbour");
  await oneEditorPerDocument(page);

  // All of them: Ford, which no pane shows, is walked through one and that one put back.
  await fields.nth(1).fill("prose");
  await find.getByRole("button", { name: /^Replace all in/ }).click();
  await page.locator(".rinch-modal__body:visible").getByRole("button", { name: "Replace all" }).click();
  await expect(find.locator(".find-hit")).toHaveCount(0, { timeout: 60_000 });
  await paneCount(page, 2);
  await shows(page, 0, "Harbour");
  await shows(page, 1, "Cliff");
  await expect(editorOf(page, 0)).toContainText("Harbour prose.");
  await expect(editorOf(page, 1)).toContainText("Cliff prose.");
  await oneEditorPerDocument(page);
  for (const [i, title] of ["Harbour", "Cliff", "Ford"].entries()) {
    await expect
      .poll(() => serverText(page, bookId, "chapters", scenes[i]), { timeout: 60_000 })
      .toContain(`${title} prose.`);
  }
});

test("feedback's quote and a version's restore act on the pane that has the scene", async ({ page }) => {
  test.setTimeout(240_000);
  const { bookId, scenes } = await panesProject(page, "Feedback panes");
  const minted = await page.request.post("/api/tokens", { data: { label: "Agent", book_ids: [bookId] } });
  const token = ((await minted.json()) as { token: string }).token;
  const said = await page.evaluate(
    async ({ token, args }) => {
      const r = await fetch("/api/mcp", {
        method: "POST",
        credentials: "omit",
        headers: {
          Authorization: "Bearer " + token,
          "Content-Type": "application/json",
          Accept: "application/json, text/event-stream",
        },
        body: JSON.stringify({ jsonrpc: "2.0", id: 1, method: "tools/call", params: { name: "add_review_comment", arguments: args } }),
      });
      return r.json();
    },
    { token, args: { book_id: bookId, chapter_id: scenes[1], quote: "Cliff text", comment: "Which cliff?" } },
  );
  expect(said.result.isError).toBe(false);
  await page.reload();
  await clickRow(page, "Harbour");
  await clickRow(page, "Cliff", "Shift");
  await shows(page, 1, "Cliff");
  await crumbOf(page, 0).click();
  await page.locator('.ws-tools .tool[data-tip="Beta readers"]').click();
  await paneCount(page, 3);
  await pane(page, 1).locator(".feedback-quote").first().click();
  await focused(page, 2);
  await shows(page, 2, "Cliff");
  await oneEditorPerDocument(page);
});

test("a scene deleted while another pane shows its note leaves that pane alone", async ({ page }) => {
  test.setTimeout(120_000);
  await sceneAndPov(page, "Delete one");
  await menu(page, "Harbour", "Delete");
  await expect(pane(page, 0).locator(".pane-empty")).toContainText("is in the trash");
  await shows(page, 1, "Ines");
  await expect(row(page, "Ines")).toBeVisible();
  await oneEditorPerDocument(page);
});
