import { test, expect, Page } from "@playwright/test";
import * as fs from "fs";
import {
  addChapter,
  binderReady,
  chapterRow,
  chapterTitles,
  createBook,
  createNote,
  importChapters,
  noteRow,
  openNote,
  registerNewUser,
  returnChrome,
  seedNote,
  serverChapterId,
  serverNotes,
  typeInEditor,
  unsentLabels,
} from "./helpers";
import { FLIPS, GIT, NEEDS_FLIPS, NEEDS_GIT, bindersOff, bindersOn, projectOn, projectsOff } from "./switches";

/**
 * A book that cannot have the binder (phase P, P7d; `docs/phase-p7-binder.md`).
 *
 * The binder is the only sidebar, and it edits a project. A book the server has not
 * switched (its migration was refused, its backup failed, it was rolled back, the server
 * is older), or one this device could not load, opens **read-only** in a plain list: all
 * its text can be read, a notice says why, and nothing typed is taken and then lost. It
 * gets the binder, with everything in it, once the server has one for it.
 *
 * Three servers: the ordinary one (an older server and a lost connection are played by
 * the page's routes), `npm run test:flips` and `npm run test:git`.
 */

const READ_ONLY = "This project opens read-only for now";

function plainRow(page: Page, title: string) {
  return page.locator("#plain-list .plain-row").filter({ hasText: new RegExp(`^\\s*${title}\\s*$`) });
}

async function plainTitles(page: Page): Promise<string[]> {
  return (await page.locator("#plain-list .plain-row").allTextContents()).map((t) => t.trim());
}

/** Every write the page makes to the book, by REST or by sync. */
function watchWrites(page: Page, bookId: string): string[] {
  const writes: string[] = [];
  page.on("request", (r) => {
    if (r.method() !== "GET" && r.url().includes(`/api/books/${bookId}`)) writes.push(`${r.method()} ${r.url()}`);
  });
  return writes;
}

/** Nothing on the page offers to change the book. */
async function expectNoEditing(page: Page) {
  await expect(page.locator("#binder")).toHaveCount(0);
  await expect(page.locator(".bsec-add, .badd, .bmore")).toHaveCount(0);
  await expect(page.getByRole("button", { name: /Typography|New manuscript/i })).toHaveCount(0);
  await expect(page.getByRole("button", { name: /Add chapter|New chapter|Add note|New note/i })).toHaveCount(0);
}

/**
 * Open a row: its text is there, a line says it is read only, and typing changes neither
 * the page nor the server's copy.
 */
async function expectReadOnlyText(page: Page, title: string, editor: "#editor-main" | "#note-editor-main", text: string) {
  await plainRow(page, title).click();
  const body = page.locator(`${editor} [data-pm-editor]`);
  await expect(body).toContainText(text, { timeout: 20_000 });
  await expect(page.locator(".binder-banner:visible", { hasText: "Read only" })).toBeVisible();
  const before = await body.innerText();
  await body.click();
  await page.keyboard.type(" Typed into a read-only page.");
  await page.waitForTimeout(500);
  expect(await body.innerText()).toBe(before);
}

async function serverText(page: Page, bookId: string, kind: "chapters" | "notes", title: string): Promise<string> {
  const res = await (await page.request.get(`/api/books/${bookId}/${kind}`)).json();
  const list = (kind === "notes" ? res.notes : res) as { id: string; title: string }[];
  const id = list.find((n) => n.title === title)!.id;
  return JSON.stringify((await (await page.request.get(`/api/books/${bookId}/${kind}/${id}`)).json()).content ?? "");
}

/** Answer the book's own requests as a server that has no binder for it would. */
async function withoutBinder(page: Page, bookId: string) {
  await page.route(`**/api/books/${bookId}`, async (route) => {
    if (route.request().method() !== "GET") return route.continue();
    const res = await route.fetch();
    const book = await res.json();
    delete book.binder;
    await route.fulfill({ response: res, json: book });
  });
}

test.describe("on the ordinary server", () => {
  test.skip(FLIPS || GIT, "played by the page's routes: run `npm test`");

  test("a server with no binder for the project: it opens read-only, whole, and is edited again once there is one", async ({
    page,
  }) => {
    test.setTimeout(120_000);
    await registerNewUser(page);
    const bookId = await createBook(page, "Not Switched");
    await addChapter(page, "Opening");
    await chapterRow(page, "Opening").locator(".brow").click();
    await typeInEditor(page, "The first words.");
    await returnChrome(page);
    await createNote(page, "The harbour");
    await openNote(page, "The harbour");
    await page.locator("#note-editor-main [data-pm-editor]").click();
    await page.keyboard.type("Cold, and busy.");
    await serverChapterId(page, bookId, "Opening");
    await expect.poll(() => serverText(page, bookId, "chapters", "Opening"), { timeout: 30_000 }).toContain("The first words.");
    await expect.poll(() => serverText(page, bookId, "notes", "The harbour"), { timeout: 30_000 }).toContain("Cold, and busy.");

    await withoutBinder(page, bookId);
    await page.goto(`/project/${bookId}`);
    await expect(page.locator("#plain-notice")).toContainText(READ_ONLY);
    await expect(page.locator("#plain-notice")).toContainText("What is in its trash is kept, but not listed. Nothing is lost.");
    expect(await plainTitles(page)).toEqual(["Opening", "The harbour"]);
    await expectNoEditing(page);

    const writes = watchWrites(page, bookId);
    await expectReadOnlyText(page, "Opening", "#editor-main", "The first words.");
    await expectReadOnlyText(page, "The harbour", "#note-editor-main", "Cold, and busy.");
    // Past a sync round: nothing was sent, nothing typed is on the server.
    await page.waitForTimeout(3000);
    expect(writes.filter((w) => !/\/sync\//.test(w))).toEqual([]);
    expect(await serverText(page, bookId, "chapters", "Opening")).not.toContain("read-only page");

    // What reads still works from here: its beta readers, and the preview of a chapter.
    await returnChrome(page);
    await page.locator("#plain-list .breaders").click();
    await expect(page.getByRole("heading", { name: "Beta Readers" })).toBeVisible();
    // Its settings, what new links start from among them, are not here to change.
    await expect(page.locator("#ms-beta-readers:visible, #link-defaults:visible")).toHaveCount(0);
    await expect(plainRow(page, "The harbour").locator(".bprev")).toHaveCount(0);
    await plainRow(page, "Opening").hover();
    await plainRow(page, "Opening").locator(".bprev").click();
    await expect(page).toHaveURL(new RegExp(`/preview/${bookId}\\?section=`));
    await expect(page.locator("#reader-content")).toContainText("The first words.", { timeout: 15_000 });

    // The server switches it: the same page, reloaded, is the binder.
    await page.unrouteAll({ behavior: "ignoreErrors" });
    await page.goto(`/project/${bookId}`);
    await binderReady(page);
    expect(await chapterTitles(page)).toEqual(["Opening"]);
    await expect(noteRow(page, "The harbour")).toBeVisible();
    await chapterRow(page, "Opening").locator(".brow").click();
    await typeInEditor(page, " And more.");
    await expect.poll(() => serverText(page, bookId, "chapters", "Opening"), { timeout: 30_000 }).toContain("And more.");
  });

  test("text written here and not sent yet is still shown, and still sent, while there is no binder", async ({ page }) => {
    test.setTimeout(120_000);
    await page.addInitScript(() => window.localStorage.setItem("plotweb_sync", "1"));
    await registerNewUser(page);
    const bookId = await createBook(page, "Unsent Then Off");
    await importChapters(page, bookId, [{ title: "Opening", paragraphs: ["Sent."] }]);
    await chapterRow(page, "Opening").locator(".brow").click();
    await expect(page.locator("#editor-main")).toContainText("Sent.");
    await page.route(/\/sync\//, (route) => route.abort());
    await typeInEditor(page, " Not sent yet.");
    await page.waitForTimeout(2500);
    expect(await serverText(page, bookId, "chapters", "Opening")).not.toContain("Not sent yet.");

    await page.unrouteAll({ behavior: "ignoreErrors" });
    await withoutBinder(page, bookId);
    await page.goto(`/project/${bookId}`);
    await expect(page.locator("#plain-notice")).toContainText(READ_ONLY);
    await plainRow(page, "Opening").click();
    await expect(page.locator("#editor-main")).toContainText("Not sent yet.");
    await expect.poll(() => serverText(page, bookId, "chapters", "Opening"), { timeout: 45_000 }).toContain("Not sent yet.");
  });

  test("a note and a chapter made here and not sent yet are listed without a binder, and leave from the dashboard", async ({
    page,
  }) => {
    test.setTimeout(150_000);
    await registerNewUser(page);
    const bookId = await createBook(page, "Closed And Off");
    await addChapter(page, "Opening");
    await serverChapterId(page, bookId, "Opening");

    // Offline: structure and text only this device holds.
    await page.route(/\/sync\//, (route) => route.abort());
    await createNote(page, "The harbour");
    await addChapter(page, "On the train");
    await chapterRow(page, "On the train").locator(".brow").click();
    await typeInEditor(page, "Written between two stations.");
    await page.waitForTimeout(2500);

    // The book has no binder when it is next opened, still offline: all of it is there.
    await withoutBinder(page, bookId);
    await page.goto(`/project/${bookId}`);
    await expect(page.locator("#plain-notice")).toContainText(READ_ONLY);
    await expect.poll(() => plainTitles(page)).toEqual(["Opening", "On the train", "The harbour"]);
    await expectNoEditing(page);
    await expectReadOnlyText(page, "On the train", "#editor-main", "Written between two stations.");
    const unsent = await unsentLabels(page);
    expect(unsent).toContain(`project:${bookId}`);
    expect(unsent.filter((l) => l.startsWith("chapter:"))).toHaveLength(1);
    await expect(
      page.request.get(`/api/books/${bookId}/chapters`).then(async (r) => ((await r.json()) as unknown[]).length),
    ).resolves.toBe(1);

    // Back online on the dashboard, the book closed and still without a binder.
    await page.unrouteAll({ behavior: "ignoreErrors" });
    await withoutBinder(page, bookId);
    await page.goto("/");
    await expect(page.locator(".shelf .bk").first()).toBeVisible();
    await serverNotes(page, bookId, ["The harbour"]);
    await serverChapterId(page, bookId, "On the train");
    await expect
      .poll(() => serverText(page, bookId, "chapters", "On the train"), { timeout: 45_000 })
      .toContain("Written between two stations.");
    expect(await serverText(page, bookId, "chapters", "On the train")).not.toContain("read-only page");
    await expect.poll(() => unsentLabels(page), { timeout: 20_000 }).toEqual([]);
  });

  test("a device that cannot fetch the project says so, and lists the book", async ({ browser, baseURL }) => {
    test.setTimeout(120_000);
    const first = await (await browser.newContext()).newPage();
    await first.goto(baseURL!);
    const creds = await registerNewUser(first);
    const bookId = await createBook(first, "Half A Connection");
    await importChapters(first, bookId, [{ title: "Opening", paragraphs: ["The first words."] }]);
    await seedNote(first, bookId, "The harbour", "Cold, and busy.");

    // A second device, whose connection carries everything but the project.
    const page = await (await browser.newContext()).newPage();
    await page.goto(`${baseURL}/login`);
    await page.locator("input[placeholder='Your username']").fill(creds.username);
    await page.locator("input[placeholder='Your password']").fill(creds.password);
    await page.getByRole("button", { name: "Sign in" }).click();
    await expect(page).toHaveURL(/\/$/);
    await page.route(/\/sync\/project:/, (route) => route.abort());
    await page.goto(`/project/${bookId}`);
    await expect(page.locator("#plain-notice")).toContainText("has not loaded on this device", { timeout: 30_000 });
    expect(await plainTitles(page)).toEqual(["Opening", "The harbour"]);
    await expectNoEditing(page);
    await expectReadOnlyText(page, "Opening", "#editor-main", "The first words.");

    // And with no server at all.
    await page.route(/\/api\/books/, (route) => route.abort());
    await page.reload();
    await expect(page.locator("#plain-notice")).toContainText("could not be loaded", { timeout: 30_000 });
    await expect(page.locator("#plain-list")).toContainText("The chapters have not been loaded.");
    await expectNoEditing(page);

    // Back online, it is the binder.
    await page.unrouteAll({ behavior: "ignoreErrors" });
    await page.reload();
    await binderReady(page);
    expect(await chapterTitles(page)).toEqual(["Opening"]);
  });
});

test.describe("on a server with switch files", () => {
  test.skip(!FLIPS, NEEDS_FLIPS);
  test.beforeEach(() => {
    projectsOff();
    bindersOn();
  });
  test.afterEach(() => {
    projectsOff();
    bindersOn();
  });

  test("a book still on its old document opens read-only, whole, exports, and gets the binder when switched", async ({
    page,
  }) => {
    test.setTimeout(120_000);
    await registerNewUser(page);
    const bookId = await createBook(page, "Old Document");
    await expect(page.locator("#plain-notice")).toContainText(READ_ONLY);
    await importChapters(page, bookId, [
      { title: "Opening", paragraphs: ["The first words."] },
      { title: "After", paragraphs: ["The last words."] },
    ]);
    await seedNote(page, bookId, "The harbour", "Cold, and busy.");
    await page.goto(`/project/${bookId}`);
    await expect(page.locator("#plain-notice")).toContainText(READ_ONLY);
    await expect.poll(() => plainTitles(page)).toEqual(["Opening", "After", "The harbour"]);
    await expectNoEditing(page);

    // It exports.
    await page.locator("#plain-view").getByRole("button", { name: "Export" }).click();
    const sheet = page.locator(".pw-sheet-body:visible");
    await expect(sheet).toContainText("Opening");
    await expect(sheet).toContainText("After");
    const [download] = await Promise.all([
      page.waitForEvent("download"),
      sheet.getByRole("button", { name: "Export 2 chapters" }).click(),
    ]);
    const text = fs.readFileSync(await download.path(), "utf8");
    expect(text).toContain("The first words.");
    expect(text).toContain("The last words.");
    await expect(sheet).toHaveCount(0);

    await expectReadOnlyText(page, "Opening", "#editor-main", "The first words.");
    await expectReadOnlyText(page, "The harbour", "#note-editor-main", "Cold, and busy.");

    projectOn(bookId);
    await expect
      .poll(async () => (await (await page.request.get(`/api/books/${bookId}`)).json()).binder ?? false, { timeout: 30_000 })
      .toBe(true);
    await page.goto(`/project/${bookId}`);
    await binderReady(page);
    expect(await chapterTitles(page)).toEqual(["Opening", "After"]);
    await openNote(page, "The harbour");
    await expect(page.locator("#note-editor-main")).toContainText("Cold, and busy.");
  });

  test("work not sent before a rollback waits here, its text goes when the book is read, and the rest from the dashboard once switched back", async ({
    page,
  }) => {
    test.setTimeout(180_000);
    await registerNewUser(page);
    const bookId = await createBook(page, "Rolled Back With Work");
    await importChapters(page, bookId, [{ title: "Opening", paragraphs: ["The first words."] }]);
    projectOn(bookId);
    await page.goto(`/project/${bookId}`);
    await binderReady(page);
    await chapterRow(page, "Opening").locator(".brow").click();
    await expect(page.locator("#editor-main")).toContainText("The first words.");
    await page.waitForTimeout(3000);

    await page.route(/\/sync\//, (route) => route.abort());
    await typeInEditor(page, " Not sent yet.");
    await returnChrome(page);
    await createNote(page, "The harbour");
    await page.waitForTimeout(2500);
    const project = `project:${bookId}`;
    expect(await unsentLabels(page)).toContain(project);

    // Rolled back. The dashboard asks once, is told there is no project, and keeps it.
    projectsOff();
    await page.unrouteAll({ behavior: "ignoreErrors" });
    const answers: number[] = [];
    page.on("response", (r) => {
      if (r.url().includes(`/sync/${project}`) && r.request().method() === "POST") answers.push(r.status());
    });
    await page.goto("/");
    await expect.poll(() => answers, { timeout: 20_000 }).toEqual([404]);
    await page.waitForTimeout(4000);
    expect(answers, "asked once").toEqual([404]);
    expect(await unsentLabels(page)).toContain(project);

    // Opened to read: the notice says what is kept, and the chapter's text goes.
    await page.goto(`/project/${bookId}`);
    await expect(page.locator("#plain-notice")).toContainText(READ_ONLY);
    await expect(page.locator(".structure-notice")).toContainText("kept on this device", { timeout: 30_000 });
    await expectNoEditing(page);
    await expect.poll(() => serverText(page, bookId, "chapters", "Opening"), { timeout: 45_000 }).toContain("Not sent yet.");
    await expectReadOnlyText(page, "Opening", "#editor-main", "Not sent yet.");
    await page.waitForTimeout(2000);
    expect(await unsentLabels(page)).toEqual([project]);

    // Switched back on: the dashboard delivers the note, the book still closed.
    projectOn(bookId);
    await page.goto("/");
    await serverNotes(page, bookId, ["The harbour"]);
    await expect.poll(() => unsentLabels(page), { timeout: 20_000 }).toEqual([]);
    await page.goto(`/project/${bookId}`);
    await binderReady(page);
    await expect(noteRow(page, "The harbour")).toBeVisible();
    await expect(page.locator(".structure-notice")).toHaveCount(0);
  });

  test("a project whose binder is off opens read-only, whole", async ({ page }) => {
    test.setTimeout(120_000);
    bindersOff();
    await registerNewUser(page);
    const bookId = await createBook(page, "Binder Off");
    await importChapters(page, bookId, [{ title: "Opening", paragraphs: ["The first words."] }]);
    projectOn(bookId);
    await expect
      .poll(async () => (await (await page.request.get(`/api/books/${bookId}`)).json()).model ?? "book", { timeout: 30_000 })
      .toBe("project");
    expect((await (await page.request.get(`/api/books/${bookId}`)).json()).binder ?? false).toBe(false);
    await page.goto(`/project/${bookId}`);
    await expect(page.locator("#plain-notice")).toContainText(READ_ONLY);
    await expect.poll(() => plainTitles(page)).toEqual(["Opening"]);
    await expectNoEditing(page);
    await expectReadOnlyText(page, "Opening", "#editor-main", "The first words.");
  });
});

test("a book kept in git, on a server that cannot make it a project, opens read-only and whole", async ({ page }) => {
  test.skip(!GIT, NEEDS_GIT);
  test.setTimeout(120_000);
  await registerNewUser(page);
  const bookId = await createBook(page, "Kept In Git");
  await importChapters(page, bookId, [
    { title: "Opening", paragraphs: ["The first words."] },
    { title: "After", paragraphs: ["The last words."] },
  ]);
  await seedNote(page, bookId, "The harbour", "Cold, and busy.");
  const writes = watchWrites(page, bookId);
  await page.goto(`/project/${bookId}`);
  await expect(page.locator("#plain-notice")).toContainText(READ_ONLY);
  await expect.poll(() => plainTitles(page)).toEqual(["Opening", "After", "The harbour"]);
  await expectNoEditing(page);
  await expectReadOnlyText(page, "After", "#editor-main", "The last words.");
  await expectReadOnlyText(page, "The harbour", "#note-editor-main", "Cold, and busy.");
  await page.waitForTimeout(3000);
  expect(writes).toEqual([]);
  expect(await serverText(page, bookId, "chapters", "After")).not.toContain("read-only page");
  // A reload shows the same.
  await page.reload();
  await expect.poll(() => plainTitles(page)).toEqual(["Opening", "After", "The harbour"]);
});
