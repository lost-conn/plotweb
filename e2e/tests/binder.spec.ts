import { test, expect, Browser, Page } from "@playwright/test";
import { login, typeInEditor } from "./helpers";
import {
  NEEDS_CUTOVER,
  binderBook,
  chrome,
  binderReset,
  dismissToast,
  drag,
  menu,
  moveTo,
  numeral,
  row,
  serverSections,
  serverWords,
  setLevels,
  titlesIn,
  toast,
  typeTitle,
} from "./binder-helpers";

/**
 * Phase P, slice P7c: the binder (`docs/phase-p7-binder.md` §1), behind the per-book
 * switch. Every row of §1.6's drag table, cutting and restoring a scene, the excluded
 * toggle in counts and export, a note taking its role on entry, numbering after a cut,
 * the trash with Undo and Restore, and an orphan recovered from two devices.
 */

test.skip(!process.env.PLOTWEB_E2E_CUTOVER, NEEDS_CUTOVER);
test.afterEach(() => binderReset());

const BOOK = [
  { title: "One", paragraphs: ["The first chapter has seven words here."] },
  { title: "Two", paragraphs: ["Second chapter text, five words."] },
  { title: "Three", paragraphs: ["Third and last chapter: six words."] },
];

async function addNote(page: Page, title: string) {
  await page.locator("#binder > .bsec").nth(1).locator(".bsec-add").click();
  await typeTitle(page, title);
}

test("every row of the drag table", async ({ page }) => {
  test.setTimeout(180_000);
  const bookId = await binderBook(page, "Salt Road", BOOK);
  await addNote(page, "Cast");
  await expect.poll(() => titlesIn(page, 0)).toEqual(["Salt Road", "One", "Two", "Three"]);
  await expect.poll(() => titlesIn(page, 1)).toEqual(["Cast"]);

  // Into itself: no highlight, nothing happens, nothing said.
  await drag(page, "One", { title: "One", frac: 0.5 });
  await expect.poll(() => titlesIn(page, 0)).toEqual(["Salt Road", "One", "Two", "Three"]);
  await expect(toast(page)).toBeHidden();

  // A manuscript root anywhere.
  await drag(page, "Salt Road", "notes");
  await expect(toast(page)).toContainText("Manuscripts stay at the top level of a project.");
  await dismissToast(page);

  // Beside the manuscript root.
  await drag(page, "Two", { title: "Salt Road", frac: 0.1 });
  await expect(toast(page)).toContainText("Only manuscripts sit at the top.");
  await dismissToast(page);

  // Within the manuscript: moved, no toast, numbers follow.
  await drag(page, "Three", { title: "One", frac: 0.1 });
  await expect.poll(() => titlesIn(page, 0)).toEqual(["Salt Road", "Three", "One", "Two"]);
  await expect(toast(page)).toBeHidden();
  expect(await numeral(page, "Three")).toBe("1");
  await expect.poll(() => serverSections(page, bookId), { timeout: 30_000 }).toEqual(["Three", "One", "Two"]);

  // An included node to the notes: no longer counted, told so.
  await drag(page, "Two", "notes");
  await expect(toast(page)).toContainText(/Moved out of Salt Road\. \d+ words? stop counting and beta readers won't see it\. Nothing is deleted\./);
  await expect.poll(() => titlesIn(page, 1)).toEqual(["Cast", "Two"]);
  await expect.poll(() => serverSections(page, bookId), { timeout: 30_000 }).toEqual(["Three", "One"]);
  await dismissToast(page);

  // A note into the manuscript: included, and it takes the role of its depth.
  await drag(page, "Cast", { title: "One", frac: 0.5 });
  await expect(toast(page)).toContainText(
    "Now part of Salt Road: counted, exported, and in the next beta snapshot. It takes the role Chapter from the level stack.",
  );
  await expect.poll(() => titlesIn(page, 0)).toEqual(["Salt Road", "Three", "One", "Cast"]);
  await expect.poll(() => serverSections(page, bookId), { timeout: 30_000 }).toEqual(["Three", "One", "Cast"]);
  await dismissToast(page);

  // A row onto the Trash: deleted (no dialog), with Undo.
  await drag(page, "Cast", "trash");
  await expect(toast(page)).toContainText("Cast moved to the trash.");
  await expect(page.locator("#binder-trash .bsec-count")).toHaveText("1");
  await dismissToast(page);

  // A trashed row out of the Trash: restored where it is dropped.
  await page.locator("#binder-trash").click();
  await expect(row(page, "Cast")).toBeVisible();
  await drag(page, "Cast", "notes");
  await expect(toast(page)).toContainText("Restored.");
  await expect.poll(() => titlesIn(page, 1)).toEqual(["Two", "Cast"]);
  await expect(page.locator("#binder-trash .bsec-count")).toHaveText("0");
  // Undo puts it back in the trash.
  await toast(page).locator(".binder-toast-undo").click();
  await expect(page.locator("#binder-trash .bsec-count")).toHaveText("1");
});

test("cut a scene and restore it; numbers close up after a cut and come back", async ({ page }) => {
  test.setTimeout(180_000);
  const bookId = await binderBook(page, "Ash Coast", BOOK);
  await setLevels(page, "Ash Coast", "Chapter › Scene");

  // A scene inside One, with text.
  await menu(page, "One", "New scene inside");
  await typeTitle(page, "Dawn");
  await row(page, "Dawn").locator(".brow").click();
  await expect(page.locator(".editor-title-input input")).toHaveValue("Dawn");
  await typeInEditor(page, "Gulls over the harbour wall.");
  await expect.poll(() => serverSections(page, bookId), { timeout: 30_000 }).toEqual(["One", "Dawn", "Two", "Three"]);
  // Scenes are the deepest level: not numbered in the binder.
  expect(await numeral(page, "Dawn")).toBe("");
  expect([await numeral(page, "One"), await numeral(page, "Two"), await numeral(page, "Three")]).toEqual(["1", "2", "3"]);

  // Cut the scene: out of the manuscript, kept whole.
  await menu(page, "Dawn", "Cut to notes");
  await expect(toast(page)).toContainText("Moved out of Ash Coast.");
  await expect.poll(() => titlesIn(page, 1)).toEqual(["Dawn"]);
  await expect.poll(() => serverSections(page, bookId), { timeout: 30_000 }).toEqual(["One", "Two", "Three"]);
  // A cut scene still opens as prose, with its banner.
  await row(page, "Dawn").locator(".brow").click();
  await expect(page.locator("#banner-cut")).toBeVisible();
  await expect(page.locator("#editor-main")).toContainText("Gulls over the harbour wall.");

  // Restore it through Move to….
  await moveTo(page, "Dawn", /^One$/);
  await expect(toast(page)).toContainText("Now part of Ash Coast");
  await expect.poll(() => serverSections(page, bookId), { timeout: 30_000 }).toEqual(["One", "Dawn", "Two", "Three"]);
  await expect(page.locator("#banner-cut")).toBeHidden();

  // Numbering after a cut: Two goes, Three becomes 2; back, and it is 3 again.
  await menu(page, "Two", "Cut to notes");
  await expect.poll(() => numeral(page, "Three")).toBe("2");
  expect(await numeral(page, "Two")).toBe("");
  await drag(page, "Two", { title: "Three", frac: 0.1 });
  await expect.poll(() => numeral(page, "Three")).toBe("3");
  expect(await numeral(page, "Two")).toBe("2");
});

test("excluding a chapter takes it out of the counts and the export, in place", async ({ page }) => {
  test.setTimeout(120_000);
  const bookId = await binderBook(page, "Glass Bay", BOOK);
  const before = await serverWords(page, bookId);
  expect(before).toBeGreaterThan(0);

  await menu(page, "Two", "Exclude");
  await expect(row(page, "Two")).toHaveClass(/\bex\b/);
  await expect.poll(() => titlesIn(page, 0)).toEqual(["Glass Bay", "One", "Two", "Three"]);
  await expect.poll(() => serverSections(page, bookId), { timeout: 30_000 }).toEqual(["One", "Three"]);
  await expect.poll(() => serverWords(page, bookId), { timeout: 30_000 }).toBeLessThan(before);
  const md = await (await page.request.get(`/api/books/${bookId}/export?format=markdown`)).text();
  expect(md).toContain("The first chapter");
  expect(md).not.toContain("Second chapter text");
  // Numbering skips it.
  expect(await numeral(page, "Three")).toBe("2");

  // The editor says so, and includes it again from there.
  await row(page, "Two").locator(".brow").click();
  await expect(page.locator("#banner-excluded")).toBeVisible();
  await page.locator("#banner-excluded .binder-banner-act").click();
  await expect(page.locator("#banner-excluded")).toBeHidden();
  await expect.poll(() => serverWords(page, bookId), { timeout: 30_000 }).toBe(before);
});

test("a note moved into a chapter takes its role on entry and opens as prose", async ({ page }) => {
  test.setTimeout(120_000);
  const bookId = await binderBook(page, "Tide Mill", BOOK);
  await setLevels(page, "Tide Mill", "Chapter › Scene");
  await addNote(page, "Idea");

  // A note opens in the note editor.
  await row(page, "Idea").locator(".brow").click();
  await expect(page.locator(".note-editor-pane, .note-editor").first()).toBeVisible();

  await drag(page, "Idea", { title: "One", frac: 0.5 });
  await expect(toast(page)).toContainText("It takes the role Scene from the level stack.");
  await expect.poll(() => serverSections(page, bookId), { timeout: 30_000 }).toEqual(["One", "Idea", "Two", "Three"]);
  // Its role shows in the menu, and it opens in the chapter editor now.
  await row(page, "Idea").hover();
  await row(page, "Idea").locator(".bmore").click();
  await expect(page.locator("#binder .bmenu .bmi.on", { hasText: "Scene" })).toBeVisible();
  await page.keyboard.press("Escape");
  await row(page, "Idea").locator(".brow").click();
  await expect(page.locator(".editor-title-input input")).toHaveValue("Idea");
});

test("delete goes to the trash with Undo, and Restore brings it back in place", async ({ page }) => {
  test.setTimeout(120_000);
  const bookId = await binderBook(page, "Lamp Hill", BOOK);

  await menu(page, "Two", "Delete");
  await expect(toast(page)).toContainText("Two moved to the trash.");
  await expect.poll(() => titlesIn(page, 0)).toEqual(["Lamp Hill", "One", "Three"]);
  await toast(page).locator(".binder-toast-undo").click();
  await expect.poll(() => titlesIn(page, 0)).toEqual(["Lamp Hill", "One", "Two", "Three"]);

  await menu(page, "Two", "Delete");
  await expect.poll(() => serverSections(page, bookId), { timeout: 30_000 }).toEqual(["One", "Three"]);
  await page.locator("#binder-trash").click();
  await expect.poll(() => titlesIn(page, 2)).toEqual(["Two"]);
  await row(page, "Two").locator(".brestore").click();
  await expect.poll(() => titlesIn(page, 0)).toEqual(["Lamp Hill", "One", "Two", "Three"]);
  await expect.poll(() => serverSections(page, bookId), { timeout: 30_000 }).toEqual(["One", "Two", "Three"]);
});

async function device(browser: Browser, baseURL: string) {
  const context = await browser.newContext();
  await context.addInitScript(() => window.localStorage.setItem("plotweb_sync", "1"));
  const page = await context.newPage();
  await page.goto(baseURL);
  return { page, context };
}

test("an orphan from two devices is recovered to the notes, marked, and kept with Keep here", async ({ browser, baseURL }) => {
  test.setTimeout(240_000);
  const a = await device(browser, baseURL!);
  const bookId = await binderBook(a.page, "Fen Lights", BOOK);
  await addNote(a.page, "Cast");
  await expect.poll(async () => {
    const r = await a.page.request.get(`/api/books/${bookId}/notes`);
    return ((await r.json()).notes as { title: string }[]).map((n) => n.title);
  }, { timeout: 30_000 }).toEqual(["Cast"]);

  // Device B: same account.
  const b = await device(browser, baseURL!);
  const user = await a.page.evaluate(async () => (await (await fetch("/api/auth/me")).json()).username as string);
  await login(b.page, user, "password123");
  await expect(b.page).toHaveURL(/\/$/, { timeout: 15_000 });
  await b.page.goto(`/project/${bookId}`);
  await expect(row(b.page, "Cast")).toBeVisible({ timeout: 30_000 });

  // Both offline: A deletes Two, B moves Cast into Two.
  await a.page.route(/\/sync\//, (r) => r.abort());
  await b.page.route(/\/sync\//, (r) => r.abort());
  await menu(a.page, "Two", "Delete");
  await moveTo(b.page, "Cast", /^Two$/);
  await expect.poll(() => titlesIn(b.page, 0)).toContain("Cast");

  // A online first, then B.
  await a.page.unrouteAll({ behavior: "ignoreErrors" });
  await a.page.reload();
  await expect.poll(() => serverSections(a.page, bookId), { timeout: 30_000 }).toEqual(["One", "Three"]);
  await b.page.unrouteAll({ behavior: "ignoreErrors" });
  await b.page.reload();

  // Cast is at the notes root, marked recovered, on both devices.
  for (const p of [b.page, a.page]) {
    await p.reload();
    await expect(row(p, "Cast").locator(".bpill")).toBeVisible({ timeout: 60_000 });
    await expect.poll(() => titlesIn(p, 1), { timeout: 30_000 }).toContain("Cast");
  }
  await expect(row(a.page, "Cast").locator(".bpill")).toHaveAttribute("title", /another device/);

  // Keep here: a fresh place, the badge goes.
  await menu(a.page, "Cast", "Keep here");
  await expect(row(a.page, "Cast").locator(".bpill")).toBeHidden();
  await a.context.close();
  await b.context.close();
});

test("crossed moves on two devices: one is undone, and the author is told once", async ({ browser, baseURL }) => {
  test.setTimeout(240_000);
  const a = await device(browser, baseURL!);
  const bookId = await binderBook(a.page, "Cross Tides", BOOK);
  const b = await device(browser, baseURL!);
  const user = await a.page.evaluate(async () => (await (await fetch("/api/auth/me")).json()).username as string);
  await login(b.page, user, "password123");
  await expect(b.page).toHaveURL(/\/$/, { timeout: 15_000 });
  await b.page.goto(`/project/${bookId}`);
  await expect(row(b.page, "Three")).toBeVisible({ timeout: 30_000 });

  // Offline: A puts One inside Two, B puts Two inside One. Both cannot stand.
  await a.page.route(/\/sync\//, (r) => r.abort());
  await b.page.route(/\/sync\//, (r) => r.abort());
  await moveTo(a.page, "One", /^Two$/);
  await moveTo(b.page, "Two", /^One$/);

  await a.page.unrouteAll({ behavior: "ignoreErrors" });
  await a.page.reload();
  await expect.poll(() => serverSections(a.page, bookId), { timeout: 30_000 }).toEqual(["Two", "One", "Three"]);
  await b.page.unrouteAll({ behavior: "ignoreErrors" });
  await b.page.reload();

  // B's merge undoes one of the two moves: the tree is a tree, and B is told.
  await expect(b.page.locator(".structure-notice")).toContainText(
    /was moved on two devices at once; the later move was undone\./,
    { timeout: 60_000 },
  );
  const sections = await serverSections(b.page, bookId);
  expect(sections.slice().sort()).toEqual(["One", "Three", "Two"]);
  await a.context.close();
  await b.context.close();
});

test("an included note takes a role and opens as prose; Undo takes a given role back; deleting the open note saves it first", async ({ page }) => {
  test.setTimeout(180_000);
  const bookId = await binderBook(page, "Rook Bank", BOOK);
  await setLevels(page, "Rook Bank", "Chapter › Scene");
  const noteEditor = page.locator("#note-editor-main [data-pm-editor]");
  const roleMenu = async (title: string) => {
    await row(page, title).hover();
    await row(page, title).locator(".bmore").click();
    const items = page.locator("#binder .bmenu .bmi");
    const shown = (await items.allTextContents()).map((t) => t.trim());
    const on = (await page.locator("#binder .bmenu .bmi.on").allTextContents()).map((t) => t.trim());
    await page.keyboard.press("Escape");
    return { shown, on };
  };

  // "New note here" is a chapter-local note: role-less, excluded, the note editor.
  await menu(page, "One", "New note here");
  await typeTitle(page, "Aside");
  await row(page, "Aside").locator(".brow").click();
  await expect(noteEditor).toBeVisible();
  // Include: it takes the role of its depth and opens in the chapter editor, where its
  // text saves as manuscript text; an included row offers no "None (a note)".
  await menu(page, "Aside", "Include");
  let m = await roleMenu("Aside");
  expect(m.on).toContain("Scene");
  expect(m.shown).not.toContain("None (a note)");
  await row(page, "Aside").locator(".brow").click();
  await expect(page.locator(".editor-title-input input")).toHaveValue("Aside");
  await typeInEditor(page, "Rain on the slates.");
  await expect.poll(() => serverSections(page, bookId), { timeout: 30_000 }).toEqual(["One", "Aside", "Two", "Three"]);
  await expect
    .poll(async () => (await (await page.request.get(`/api/books/${bookId}/export?format=markdown`)).text()), { timeout: 30_000 })
    .toContain("Rain on the slates.");
  await expect(page.locator(".structure-notice")).toBeHidden();

  // A note dragged in takes a role; Undo moves it back and takes the role off with it.
  await chrome(page);
  await addNote(page, "Idea");
  await drag(page, "Idea", { title: "Two", frac: 0.5 });
  await expect(toast(page)).toContainText("It takes the role Scene from the level stack.");
  await toast(page).locator(".binder-toast-undo").click();
  await expect.poll(() => titlesIn(page, 1)).toEqual(["Idea"]);
  m = await roleMenu("Idea");
  expect(m.on).toContain("None (a note)");
  await row(page, "Idea").locator(".brow").click();
  await expect(noteEditor).toBeVisible();

  // Delete the open note inside its save window: its text is saved before it goes,
  // nothing is refused, and Undo brings it back with the text.
  await noteEditor.click();
  await page.keyboard.type("Pending words.", { delay: 10 });
  await expect(noteEditor).toContainText("Pending words.");
  await menu(page, "Idea", "Delete");
  await expect(toast(page)).toContainText("Idea moved to the trash.");
  await expect(noteEditor).toBeHidden();
  await toast(page).locator(".binder-toast-undo").click();
  await expect.poll(() => titlesIn(page, 1)).toEqual(["Idea"]);
  await row(page, "Idea").locator(".brow").click();
  await expect(noteEditor).toContainText("Pending words.");
  await expect(page.locator(".structure-notice")).toBeHidden();
});

test("a row's menu closes on Escape and on a press outside it", async ({ page }) => {
  await binderBook(page, "Tin Harbour", BOOK);
  const open = async (title: string) => {
    await row(page, title).hover();
    await row(page, title).locator(".bmore").click();
    await expect(page.locator("#binder .bmenu")).toBeVisible();
  };
  const closed = () => expect(page.locator("#binder .bmenu")).toHaveCount(0);

  await open("One");
  await page.keyboard.press("Escape");
  await closed();

  // With the chapter editor focused: the menu's Escape, not the editor's.
  await row(page, "Two").locator(".brow").click();
  await expect(page.locator(".editor-title-input input")).toHaveValue("Two");
  await page.locator("#editor-main").click();
  await open("One");
  await page.keyboard.press("Escape");
  await closed();

  // A press over the page, over another row and on the menu's own button: each only
  // closes it, and opens nothing underneath.
  await open("One");
  await page.mouse.click(900, 500);
  await closed();
  await open("One");
  const three = (await row(page, "Three").locator(".brow").boundingBox())!;
  await page.mouse.click(three.x + 6, three.y + three.height / 2);
  await closed();
  await expect(page.locator(".editor-title-input input")).toHaveValue("Two");
  await open("One");
  const more = (await row(page, "One").locator(".bmore").boundingBox())!;
  await page.mouse.click(more.x + more.width / 2, more.y + more.height / 2);
  await closed();

  // And it still works afterwards.
  await menu(page, "One", "Exclude");
  await closed();
  await expect(row(page, "One")).toHaveClass(/\bex\b/);
});

test("the manuscript's title and its level names use the project's heading font", async ({ page }) => {
  const bookId = await binderBook(page, "Salt Type", BOOK);
  // A binder book takes a REST write only from a client that says it speaks schema 4
  // (`test:cutover` does not label the specs' own requests, `test:projects` does).
  const put = await page.request.put(`/api/books/${bookId}`, {
    headers: { "x-plotweb-client": "schema=4; version=e2e; platform=test; device=e2e-harness" },
    data: { font_settings: { h1: "Lora", body: "Jost" } },
  });
  expect(put.ok()).toBe(true);
  await page.goto(`/project/${bookId}`);
  const lora = /^"?Lora"?,/;
  await expect(page.locator(".ws-book-title")).toHaveCSS("font-family", lora);
  await expect(page.locator("#binder .brow-wrap.ms .btitle")).toHaveCSS("font-family", lora);
  await page.locator("#binder .brow-wrap.ms .brow").click();
  await expect(page.locator(".manuscript-view .mv-stack")).toHaveCSS("font-family", lora);
  // The rows under it keep the body font.
  await expect(row(page, "One").locator(".btitle")).toHaveCSS("font-family", /^"?Jost"?,/);
});

test("the project card counts chapters, not parts or scenes", async ({ page }) => {
  const bookId = await binderBook(page, "Glass Tide", BOOK);
  await setLevels(page, "Glass Tide", "Part › Chapter › Scene");
  await menu(page, "One", "Part");
  // Two and Three under it: one part, two chapters.
  await moveTo(page, "Two", "One");
  await moveTo(page, "Three", "One");
  await expect
    .poll(async () => (await (await page.request.get(`/api/books/${bookId}`)).json()).chapter_count, { timeout: 30_000 })
    .toBe(2);
  await page.goto("/");
  await expect(page.locator(".bk", { hasText: "Glass Tide" }).locator(".bk-meta-stats")).toHaveText(/ · 2 chapters$/);
});

test("a scene or note just renamed opens under its new title, and no save puts the old one back", async ({ page }) => {
  test.setTimeout(180_000);
  const bookId = await binderBook(page, "Reed Marsh", BOOK);
  await addNote(page, "Cast");
  const notes = async () =>
    ((await (await page.request.get(`/api/books/${bookId}/notes`)).json()).notes as { title: string }[]).map((n) => n.title);
  await expect.poll(notes, { timeout: 30_000 }).toEqual(["Cast"]);

  // The server does not hear of a rename: its replies still carry the old titles.
  await page.route(/\/sync\//, (r) => r.abort());
  const rename = async (from: string, to: string) => {
    await menu(page, from, "Rename");
    await typeTitle(page, to);
  };
  await rename("One", "Landfall");
  await rename("Cast", "The crew");

  const title = page.locator(".editor-title-input input");
  await row(page, "Landfall").locator(".brow").click();
  await expect(page.locator("#editor-main")).toContainText("first chapter");
  await expect(title).toHaveValue("Landfall");
  await typeInEditor(page, "More. ");
  await chrome(page);

  // A note's save writes its title with its text.
  await row(page, "The crew").locator(".brow").click();
  const note = page.locator("#note-editor-main [data-pm-editor]");
  await expect(note).toBeVisible();
  await expect(page.locator(".note-editor-topbar-left")).toContainText("The crew");
  await note.click();
  await page.keyboard.type("Ann, Bo.");
  await row(page, "Two").locator(".brow").click();
  await expect(title).toHaveValue("Two");
  await expect(row(page, "The crew")).toBeVisible();

  await page.unrouteAll({ behavior: "ignoreErrors" });
  await page.reload();
  await expect.poll(() => serverSections(page, bookId), { timeout: 30_000 }).toEqual(["Landfall", "Two", "Three"]);
  await expect.poll(notes, { timeout: 30_000 }).toEqual(["The crew"]);
});
