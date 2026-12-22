import { test, expect, Page } from "@playwright/test";
import {
  chapterRow,
  createBook,
  createNote,
  importChapters,
  noteRow,
  returnChrome,
  serverNotes,
  openChapter,
  openNote,
  registerNewUser,
} from "./helpers";
import { menu, row } from "./binder-helpers";
import {
  binderUp,
  preset,
  clickRow,
  closePane,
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
  setWhen,
  shows,
  typeIn,
  SWITCH,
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
  // P10b's page: the switch off (on by default since P10f), so one pane whatever is stored.
  // With it on, a layout this build cannot read is set aside (panes.spec.ts).
  await page.addInitScript((k) => localStorage.setItem(k, "0"), SWITCH);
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

  // A binder row, plain, with Shift and with Alt (P10d: below), and by keyboard.
  await clickRow(page, "Ines");
  await still(page, 1);
  await toLeft(page);
  await clickRow(page, "Ines", "Shift");
  await still(page, 1);
  await toLeft(page);
  await clickRow(page, "Ines", "Alt");
  await still(page, 1);
  await toLeft(page);

  // The scene's POV chip.
  await pane(page, 0).locator(".scene-card .sc-full .sc-chip[data-field=pov] .sc-go, .scene-card .sc-full .sc-chip[data-field=pov]").first().click();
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

  // Split down (P10d): the same, below. An Alt-click or a manuscript card on what is shown
  // only focuses it; the new pane stays empty.
  await pane(page, 0).locator(".ps-split-down").click();
  await paneCount(page, 4);
  await focused(page, 1);
  await expect(pane(page, 1).locator(".pane-empty")).toBeVisible();
  await expect(pane(page, 1).locator(".is-recent", { hasText: /^(Harbour|Ines)$/ })).toHaveCount(0);
  await clickRow(page, "Harbour", "Alt");
  await focused(page, 0);
  await clickRow(page, "Ines", "Alt");
  await focused(page, 3);
  await paneCount(page, 4);
  await expect(pane(page, 1).locator(".pane-empty")).toBeVisible();
  await oneEditorPerDocument(page);

  // Dropped on a pane (P10e): what is shown offers no targets, its pane says "Open here",
  // and the drop, on the empty pane's right edge, focuses it.
  await binderUp(page);
  const box = (await row(page, "Ines").locator(".brow").boundingBox())!;
  await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
  await page.mouse.down();
  await page.mouse.move(box.x + box.width / 2 + 6, box.y + box.height / 2, { steps: 2 });
  const empty = (await pane(page, 1).boundingBox())!;
  await page.mouse.move(empty.x + empty.width * 0.9, empty.y + empty.height * 0.5, { steps: 8 });
  await expect(page.locator(".pane-drop.is-open-here")).toHaveCount(1);
  await expect(page.locator(".pane-drop.is-right, .pane-drop.is-below, .pane-drop.is-here")).toHaveCount(0);
  await page.mouse.up();
  await focused(page, 3);
  await paneCount(page, 4);
  await expect(pane(page, 1).locator(".pane-empty")).toBeVisible();
  await oneEditorPerDocument(page);

  // A row's ⋯ menu, Open in new pane ▸ Below (three columns: no Right) and Open beside, on
  // what is shown: the same.
  await toLeft(page);
  await binderUp(page);
  await row(page, "Ines").hover();
  await row(page, "Ines").locator(".bmore").click();
  await expect(page.locator("#binder .bmenu .bmi", { hasText: /^Right$/ })).toHaveCount(0);
  await page.keyboard.press("Escape");
  await menu(page, "Ines", /^Below$/);
  await focused(page, 3);
  await toLeft(page);
  await binderUp(page);
  await menu(page, "Ines", "Open beside");
  await focused(page, 3);
  await paneCount(page, 4);

  // A preset keeps what is shown, and never opens it a second time.
  await toLeft(page);
  await preset(page, "Three columns");
  await paneCount(page, 3);
  await focused(page, 0);
  await shows(page, 0, "Harbour");
  await expect(page.locator(".editor-content[data-surface][data-doc^='note:']")).toHaveCount(1);
  await oneEditorPerDocument(page);
  expect(refetched.filter((u) => /\/notes\//.test(u)), "the note was not fetched again").toEqual([]);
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

/** A review comment on `quote`, as the author's agent leaves one. */
async function comment(page: Page, bookId: string, chapter: string, quote: string, says: string) {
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
    { token, args: { book_id: bookId, chapter_id: chapter, quote, comment: says } },
  );
  expect(said.result.isError).toBe(false);
}

test("feedback's quote is shown and scrolled to in the pane that has the scene", async ({ page }) => {
  test.setTimeout(240_000);
  const { bookId } = await panesProject(page, "Feedback panes");
  const paragraphs = Array.from({ length: 60 }, (_, i) => `Paragraph ${i + 1} of the long way round, with words enough to wrap in a pane.`);
  const [long] = await importChapters(page, bookId, [{ title: "Long", paragraphs: [...paragraphs, "The last cairn stood alone."] }]);
  await comment(page, bookId, long, "last cairn stood", "Which cairn?");
  await page.reload();
  await clickRow(page, "Harbour");
  await clickRow(page, "Long", "Shift");
  await shows(page, 1, "Long");
  const quoted = page.locator(".editor-content[data-surface] p", { hasText: "The last cairn stood alone." });
  await expect(quoted).not.toBeInViewport();
  await crumbOf(page, 0).click();
  await page.locator('.ws-tools .tool[data-tip="Beta readers"]').click();
  await paneCount(page, 3);
  await pane(page, 1).locator(".feedback-quote").first().click();
  await focused(page, 2);
  await shows(page, 2, "Long");
  await expect(quoted).toHaveCount(1);
  await expect(quoted).toBeInViewport();
  // The highlight over, its paragraph is one text again, and takes typing as any other.
  await expect(page.locator(".feedback-highlight")).toHaveCount(0);
  await expect.poll(() => quoted.evaluate((p) => [...p.childNodes].filter((n) => n.nodeType === Node.TEXT_NODE).length)).toBe(1);
  await typeIn(page, 2, " Or so she said.");
  await expect(pane(page, 2).locator("[data-pm-editor] p").last()).toHaveText("The last cairn stood alone. Or so she said.");
  await returnChrome(page);
  await oneEditorPerDocument(page);
});

test("feedback on a scene this device does not have opens nothing, and no empty pane", async ({ page }) => {
  test.setTimeout(120_000);
  const { bookId } = await sceneAndPov(page, "Not here");
  // Made on another device, and this one's project has not heard of it.
  await page.route(/\/sync\//, (route) => route.abort());
  const imported = await page.request.post(`/api/books/${bookId}/import/confirm`, {
    multipart: { file: { name: "n.md", mimeType: "text/markdown", buffer: Buffer.from("# Elsewhere\n\nElsewhere text.") } },
  });
  const [made] = (await imported.json()) as { id: string }[];
  await comment(page, bookId, made.id, "Elsewhere text", "Where?");
  await page.reload();
  await shows(page, 0, "Harbour");
  await shows(page, 1, "Ines");
  await toLeft(page);
  await page.locator('.ws-tools .tool[data-tip="Beta readers"]').click();
  await paneCount(page, 3);
  await closePane(page, 2);
  await paneCount(page, 2);
  await pane(page, 1).locator(".feedback-quote").first().click();
  await expect(page.locator(".pane-toast")).toContainText("That is not in this project on this device.");
  await paneCount(page, 2);
  await shows(page, 0, "Harbour");
  await focused(page, 1);
});

test("a version restored while its scene is open in another pane, just typed in, as is a third", async ({ page }) => {
  test.setTimeout(300_000);
  const { bookId, scenes } = await panesProject(page, "Restored panes");
  type Entry = { oid: string };
  const history = async () => (await (await page.request.get(`/api/books/${bookId}/history`)).json()) as Entry[];
  // The first checkpoint lands once the book has been idle.
  await expect.poll(async () => (await history()).length, { timeout: 120_000, intervals: [2_000] }).toBeGreaterThan(0);
  const first = (await history())[0].oid;

  await clickRow(page, "Cliff");
  await clickRow(page, "Ines", "Shift");
  await shows(page, 1, "Ines");
  await toLeft(page);
  await typeIn(page, 0, " Since then.");
  await expect.poll(() => serverText(page, bookId, "chapters", scenes[1]), { timeout: 30_000 }).toContain("Since then.");
  await returnChrome(page);
  await page.locator('.ws-tools .tool[data-tip="History"]').click();
  await paneCount(page, 3);
  const versions = pane(page, 1).locator(".chapters-pane").getByRole("button", { name: "Restore" });
  await expect(versions.last()).toBeVisible({ timeout: 15_000 });
  await typeIn(page, 0, " Just typed.");
  await typeIn(page, 2, "Her hands, just typed.");
  await returnChrome(page);
  const answered = page.waitForResponse((r) => r.url().includes(`/history/${first}/restore`));
  await versions.last().click();
  await page.locator(".rinch-modal__body:visible").getByRole("button", { name: "Restore", exact: true }).click();
  expect((await answered).ok()).toBeTruthy();

  // The same panes; the scene as it was then, or with what was still on its way after it.
  await paneCount(page, 3);
  await shows(page, 0, "Cliff");
  await shows(page, 2, "Ines");
  await expect(editorOf(page, 0)).not.toContainText("Since then.", { timeout: 30_000 });
  await expect(editorOf(page, 0)).toContainText("Cliff text.");
  await expect(editorOf(page, 2)).toContainText("Her hands, just typed.");
  await oneEditorPerDocument(page);
  // What was typed in it is in the version kept just before, or in the scene; the note's is
  // in the note.
  const kept = async () => {
    const texts = [await serverText(page, bookId, "chapters", scenes[1])];
    for (const { oid } of (await history()).slice(0, 3)) {
      texts.push(await (await page.request.get(`/api/books/${bookId}/history/${oid}/chapters/${scenes[1]}`)).text());
    }
    return texts.join("\n");
  };
  await expect.poll(kept, { timeout: 30_000 }).toContain("Just typed.");
  expect(await kept()).toContain("Since then.");
  const ines = (await serverNotes(page, bookId, ["Ines"])).find((n) => n.title === "Ines")!.id as string;
  await expect.poll(() => serverText(page, bookId, "notes", ines), { timeout: 30_000 }).toContain("Her hands, just typed.");
  // Both take typing still, and it is theirs.
  await typeIn(page, 0, " After it.");
  await typeIn(page, 2, " And hers.");
  await expect.poll(() => serverText(page, bookId, "chapters", scenes[1]), { timeout: 30_000 }).toContain("After it.");
  await expect.poll(() => serverText(page, bookId, "notes", ines), { timeout: 30_000 }).toContain("And hers.");
  expect(await serverText(page, bookId, "chapters", scenes[1])).not.toContain("hers");
  expect(await serverText(page, bookId, "chapters", scenes[0])).not.toMatch(/typed|After|hers/);
});

test("the timeline's ticks and the scene's Notes here open beside, or focus what is open", async ({ page }) => {
  test.setTimeout(240_000);
  const { bookId } = await panesProject(page, "Ticks");
  for (const [title, when] of [["Harbour", "1206"], ["Cliff", "1208"]]) {
    await clickRow(page, title);
    await expect(editorOf(page, 0)).toContainText(`${title} text.`);
    await setWhen(page, 0, when);
  }
  // Ines says she is in Harbour.
  await clickRow(page, "Ines");
  await typeIn(page, 0, "@Harbour");
  await page.locator(".sigil-menu .sigil-row").first().click();
  await returnChrome(page);
  const tick = (title: string) => page.locator(`#timeline-pane .tl-hit-scene[data-title="${title}"]`);
  await page.locator('.ws-tools .tool[data-tip="Timeline"]').click();
  await expect(page.locator("#timeline-pane")).toBeVisible();

  await tick("Harbour").click({ modifiers: ["Shift"] });
  await paneCount(page, 2);
  await shows(page, 1, "Harbour");
  await focused(page, 1);
  await expect(pane(page, 0).locator("#timeline-pane")).toBeVisible();
  // Again, either way: where it is.
  for (const modifiers of [["Shift"], []] as ("Shift")[][]) {
    await crumbOf(page, 0).click();
    await tick("Harbour").click({ modifiers });
    await focused(page, 1);
    await paneCount(page, 2);
  }

  // "Notes here": beside the scene, then where it is.
  const here = pane(page, 1).locator(".chapter-backlinks .chapter-backlink", { hasText: "Ines" });
  await expect(here).toBeVisible({ timeout: 30_000 });
  await here.click();
  await paneCount(page, 3);
  await shows(page, 2, "Ines");
  await focused(page, 2);
  await here.click();
  await focused(page, 2);
  await paneCount(page, 3);
  await oneEditorPerDocument(page);

  // A plain click on a tick is the timeline's own pane, and Back is the timeline.
  await crumbOf(page, 0).click();
  await tick("Cliff").click();
  await shows(page, 0, "Cliff");
  await pane(page, 0).locator(".ps-back").click();
  await expect(pane(page, 0).locator("#timeline-pane")).toBeVisible();
  await typeIn(page, 1, " Typed beside it.");
  const harbour = (await (await page.request.get(`/api/books/${bookId}/chapters`)).json()) as { id: string; title: string }[];
  await expect
    .poll(() => serverText(page, bookId, "chapters", harbour.find((c) => c.title === "Harbour")!.id), { timeout: 30_000 })
    .toContain("Typed beside it.");
});

test("a new manuscript, and a draft, open in the pane the author is in and leave the others", async ({ page }) => {
  test.setTimeout(240_000);
  const { bookId, scenes } = await sceneAndPov(page, "Salt Road");
  const sheet = page.locator(".pw-sheet-body:visible");
  await typeIn(page, 0, " Before it.");
  await returnChrome(page);
  await page.locator('.ws-tools .tool[data-tip="New manuscript"]').click();
  await sheet.locator("input[placeholder='A title']").fill("Tidewater");
  await sheet.getByRole("button", { name: "Make manuscript" }).click();
  await expect(sheet).toHaveCount(0);
  await paneCount(page, 2);
  await expect(pane(page, 0).locator("#manuscript-view .chapters-pane-header").first()).toContainText("Tidewater");
  await shows(page, 1, "Ines");
  await focused(page, 0);
  await expect.poll(() => serverText(page, bookId, "chapters", scenes[0]), { timeout: 30_000 }).toContain("Before it.");

  await menu(page, "Salt Road", "Draft 2 from this manuscript");
  await sheet.getByRole("button", { name: "Make the copy" }).click();
  await expect(sheet).toHaveCount(0, { timeout: 30_000 });
  await expect(pane(page, 0).locator("#manuscript-view .chapters-pane-header").first()).toContainText("Salt Road \u2014 draft 2", {
    timeout: 30_000,
  });
  await paneCount(page, 2);
  await shows(page, 1, "Ines");
  await pane(page, 0).locator(".ps-back").click();
  await expect(pane(page, 0).locator("#manuscript-view .chapters-pane-header").first()).toContainText("Tidewater");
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

// ── As tabs and as stops (P10f, §6, §8) ──────────────────────────────────────

for (const [width, strip] of [
  [900, "#pane-tabs"],
  [390, "#pane-stops"],
] as const) {
  test(`as ${strip === "#pane-tabs" ? "tabs" : "stops"} (${width}px): opening what another one shows selects it`, async ({ page }) => {
    test.setTimeout(240_000);
    await sceneAndPov(page, `Once ${width}`);
    await page.setViewportSize({ width, height: 800 });
    const tabs = page.locator(`${strip} [role=tab]`);
    await expect(tabs).toHaveText(["Harbour", "Ines"]);
    const refetched: string[] = [];
    page.on("request", (r) => {
      if (r.method() === "GET" && /\/(chapters|notes)\/[0-9a-f-]{36}$/.test(r.url())) refetched.push(r.url());
    });
    /** Tab `n` is selected, its pane the one drawn; nothing was opened twice. */
    const at = async (n: number) => {
      await expect(tabs.nth(n)).toHaveAttribute("aria-selected", "true");
      await focused(page, n);
      await expect(page.locator(".pane:visible")).toHaveCount(1);
      await expect(pane(page, n)).toBeVisible();
      await paneCount(page, 2);
      await expect(tabs).toHaveText(["Harbour", "Ines"]);
      await oneEditorPerDocument(page);
    };
    const toHarbour = async () => {
      await returnChrome(page);
      await tabs.nth(0).click();
      await at(0);
    };
    await toHarbour();

    // A binder row: plain, with Shift, with Alt.
    await clickRow(page, "Ines");
    await at(1);
    await toHarbour();
    await clickRow(page, "Ines", "Shift");
    await at(1);
    await toHarbour();
    await clickRow(page, "Ines", "Alt");
    await at(1);
    await toHarbour();

    // A row's ⋯ menu: Open beside.
    await binderUp(page);
    await menu(page, "Ines", "Open beside");
    await at(1);
    await toHarbour();

    // The scene's POV chip (on a phone, in its card's sheet).
    const front = pane(page, 0);
    if (width <= 768) await front.locator(".sc-fold").click();
    const card = width <= 768 ? front.locator(".sc-sheet") : front.locator(".scene-card .sc-full");
    await card.locator(".sc-chip[data-field=pov] [role=button]").first().click();
    await at(1);

    // The note's "Appears in", the other way.
    await returnChrome(page);
    await pane(page, 1).locator("#note-appears").getByText("Harbour").first().click();
    await at(0);
    expect(refetched, "nothing shown was fetched again").toEqual([]);
  });
}
