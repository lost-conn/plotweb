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
 * P10c extends this (P10d–P10f too) to every path of §8.1 with several panes on screen.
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
