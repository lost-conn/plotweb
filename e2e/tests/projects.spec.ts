import { test, expect, Browser, BrowserContext, Page, APIRequestContext } from "@playwright/test";
import {
  addChapter,
  binderReady,
  chapterTitles,
  createBook,
  deleteChapter,
  dragChapter,
  importChapters,
  openChapter,
  registerNewUser,
  renameChapter,
  returnChrome,
  typeInEditor,
} from "./helpers";
import { legacyParagraph, legacyReorder } from "./legacy-device";
import { FLIPS, NEEDS_FLIPS, bindersOff, bindersOn, projectOn, projectsOff } from "./switches";

/**
 * A book moving between its old `book:` document and its project (phase P, P3 and P4).
 *
 * A device that edited the book while it was still on `book:` (offline, or held by the
 * P0 upgrade gate), with a build from before P7d, carries that work into the project (the
 * legacy replay); a change the server made meanwhile wins over a conflicting one, with
 * one line saying so; and a rollback and a re-flag lose nothing on the server or here.
 * While a book is on `book:` this build shows it read-only (`no-binder.spec.ts`), so the
 * old device's edits are put into its store (`legacy-device.ts`).
 *
 * Run with `npm run test:flips`. What an ordinary book does is `projects-native.spec.ts`.
 */

test.skip(!FLIPS, NEEDS_FLIPS);

for (const around of [test.beforeEach, test.afterEach]) {
  around(() => {
    projectsOff();
    bindersOn();
  });
}

/**
 * A device: its own browser context (its own local store), sync on. `schema1` plays a
 * build from before P3 (the client's test override) until `update(page)` is called.
 */
async function openDevice(
  browser: Browser,
  baseURL: string,
  opts: { schema1?: boolean } = {},
): Promise<{ page: Page; context: BrowserContext }> {
  const context = await browser.newContext();
  await context.addInitScript((schema1: boolean) => {
    window.localStorage.setItem("plotweb_sync", "1");
    if (schema1 && !window.localStorage.getItem("plotweb_e2e_updated")) {
      window.localStorage.setItem("plotweb_client_schema", "1");
    }
  }, !!opts.schema1);
  const page = await context.newPage();
  await page.goto(baseURL);
  return { page, context };
}

/** "Install the update": the next load speaks the current schema. */
async function update(page: Page) {
  await page.evaluate(() => {
    window.localStorage.setItem("plotweb_e2e_updated", "1");
    window.localStorage.removeItem("plotweb_client_schema");
  });
}

/** The server's chapter titles, in order (REST serves the project's legacy view). */
async function serverTitles(request: APIRequestContext, bookId: string): Promise<string[]> {
  const res = await request.get(`/api/books/${bookId}/chapters`);
  expect(res.ok()).toBeTruthy();
  return ((await res.json()) as { title: string }[]).map((c) => c.title);
}

async function serverContent(request: APIRequestContext, bookId: string, title: string): Promise<string> {
  const list = await request.get(`/api/books/${bookId}/chapters`);
  const chapters: { id: string; title: string }[] = await list.json();
  const chapter = chapters.find((c) => c.title === title);
  if (!chapter) return "";
  const res = await request.get(`/api/books/${bookId}/chapters/${chapter.id}`);
  return res.ok() ? JSON.stringify((await res.json()).content ?? "") : "";
}

async function bookModel(request: APIRequestContext, bookId: string): Promise<string> {
  const res = await request.get(`/api/books/${bookId}`);
  return (await res.json()).model ?? "book";
}

/** Open the book in the binder (it is project-backed). */
async function openBinder(page: Page, bookId: string) {
  await page.goto(`/book/${bookId}`);
  await binderReady(page);
}

/** The titles in the plain list a book on `book:` is shown as. */
async function plainTitles(page: Page): Promise<string[]> {
  return (await page.locator("#plain-list .plain-row").allTextContents()).map((t) => t.trim());
}

/** A book on `book:` holding `titles`, open on `page`; returns its id and its chapters'. */
async function bookOnBook(page: Page, name: string, titles: string[], text: Record<string, string> = {}) {
  await registerNewUser(page);
  const bookId = await createBook(page, name);
  const ids = await importChapters(page, bookId, titles.map((title) => ({ title, paragraphs: text[title] ? [text[title]] : [] })));
  expect(await bookModel(page.request, bookId)).toBe("book");
  await expect.poll(() => plainTitles(page)).toEqual(titles);
  const id = (title: string) => ids[titles.indexOf(title)];
  return { bookId, id };
}

/** Open a chapter of the plain list, so its text is on this device. */
async function readChapter(page: Page, title: string, text: string) {
  await page.locator("#plain-list .plain-row", { hasText: title }).click();
  await expect(page.locator("#editor-main")).toContainText(text);
  // Its document is fetched and kept, not only shown.
  await page.waitForTimeout(3000);
}

/** Cut this device off from sync. */
async function goOffline(page: Page) {
  await page.route(/\/sync\//, (route) => route.abort());
}

test("offline-then-flag: unsent body and structure work reach the project", async ({ browser, baseURL }) => {
  test.setTimeout(180_000);
  const { page } = await openDevice(browser, baseURL!);
  const { bookId, id } = await bookOnBook(page, "Offline Then Flag", ["One", "Two", "Three"], { One: "Body before." });
  await readChapter(page, "One", "Body before.");

  // What an older build left here, never sent: a reorder, and more prose.
  await goOffline(page);
  await legacyReorder(page, bookId, [id("Three"), id("One"), id("Two")]);
  await legacyParagraph(page, bookId, id("One"), "Offline body.");
  expect(await serverTitles(page.request, bookId)).toEqual(["One", "Two", "Three"]);
  expect(await serverContent(page.request, bookId, "One")).not.toContain("Offline body.");

  // Meanwhile the book becomes a project. The device comes back — but its old `book:`
  // copy can never be what carries the work (that document is frozen on the server).
  projectOn(bookId);
  expect(await bookModel(page.request, bookId)).toBe("project");
  await page.unrouteAll({ behavior: "ignoreErrors" });
  await page.route(/\/sync\/book:/, (route) => route.abort());
  await openBinder(page, bookId);

  await expect.poll(() => serverTitles(page.request, bookId), { timeout: 30_000 }).toEqual(["Three", "One", "Two"]);
  await expect.poll(() => chapterTitles(page), { timeout: 30_000 }).toEqual(["Three", "One", "Two"]);
  await openChapter(page, "One");
  await expect(page.locator("#editor-main")).toContainText("Offline body.");
  await expect.poll(() => serverContent(page.request, bookId, "One"), { timeout: 30_000 }).toContain("Offline body.");
  expect(await serverContent(page.request, bookId, "One")).toContain("Body before.");
  await expect(page.locator(".structure-notice")).toHaveCount(0);
  await expect(page.locator(".upgrade-banner")).toHaveCount(0);
});

test("a device held by the P0 gate keeps its work when the updated client opens the project", async ({
  browser,
  baseURL,
}) => {
  test.setTimeout(180_000);
  const { page } = await openDevice(browser, baseURL!, { schema1: true });
  const { bookId, id } = await bookOnBook(page, "Held Then Updated", ["One", "Two"], { One: "Before." });
  await readChapter(page, "One", "Before.");

  // Flagged: this schema-1 build is held (P0/P2 behaviour, unchanged), its work with it.
  projectOn(bookId);
  await legacyReorder(page, bookId, [id("Two"), id("One")]);
  await legacyParagraph(page, bookId, id("One"), "Held body.");
  await page.goto(`/book/${bookId}`);
  await expect(page.locator(".upgrade-banner")).toBeVisible({ timeout: 20_000 });
  await page.waitForTimeout(3000);
  expect(await serverTitles(page.request, bookId)).toEqual(["One", "Two"]);
  expect(await serverContent(page.request, bookId, "One")).not.toContain("Held body.");

  // The update: the same device, now speaking the current schema, opens the book as a project.
  await update(page);
  await page.reload();
  await expect.poll(() => serverTitles(page.request, bookId), { timeout: 30_000 }).toEqual(["Two", "One"]);
  await expect(page.locator(".upgrade-banner")).toHaveCount(0);
  await openChapter(page, "One");
  await expect(page.locator("#editor-main")).toContainText("Held body.");
  await expect.poll(() => serverContent(page.request, bookId, "One"), { timeout: 30_000 }).toContain("Held body.");
  await expect(page.locator(".structure-notice")).toHaveCount(0);
});

test("a structure edit that conflicts with a change made on the server keeps the server's and says so", async ({
  browser,
  baseURL,
}) => {
  test.setTimeout(180_000);
  const { page } = await openDevice(browser, baseURL!);
  const { bookId, id } = await bookOnBook(page, "Conflicting Orders", ["One", "Two", "Three"]);

  // Left here by an older build: Three at the top.
  await goOffline(page);
  await legacyReorder(page, bookId, [id("Three"), id("One"), id("Two")]);

  // The book becomes a project, and another client reorders it differently.
  projectOn(bookId);
  const res = await page.request.put(`/api/books/${bookId}/chapters/reorder`, {
    data: { chapter_ids: [id("Two"), id("One"), id("Three")] },
  });
  expect(res.ok(), `server-side reorder: ${res.status()}`).toBeTruthy();

  await page.unrouteAll({ behavior: "ignoreErrors" });
  await openBinder(page, bookId);
  // The server's order stands, everywhere, and the author is told in one line.
  await expect(page.locator(".structure-notice")).toBeVisible({ timeout: 30_000 });
  await expect(page.locator(".structure-notice")).toContainText("reordered here and elsewhere");
  await expect.poll(() => chapterTitles(page), { timeout: 30_000 }).toEqual(["Two", "One", "Three"]);
  expect(await serverTitles(page.request, bookId)).toEqual(["Two", "One", "Three"]);
});

test("the legacy replay waits for a good project sync and runs once across two tabs", async ({ browser, baseURL }) => {
  test.setTimeout(240_000);
  const { page, context } = await openDevice(browser, baseURL!);
  const { bookId, id } = await bookOnBook(page, "Two Tabs Replay", ["One", "Two", "Three"]);

  // Left here by an older build: a reorder this device never sent.
  await goOffline(page);
  await legacyReorder(page, bookId, [id("Three"), id("One"), id("Two")]);

  // The book becomes a project. With project sync still unreachable the replay does
  // not run (there is no good sync to plan against or confirm it by).
  projectOn(bookId);
  await page.unrouteAll({ behavior: "ignoreErrors" });
  await page.route(/\/sync\/(book|project):/, (route) => route.abort());
  await page.goto(`/book/${bookId}`);
  await expect(page.locator("#plain-list .plain-row, #binder .brow").first()).toBeVisible({ timeout: 30_000 });
  await page.waitForTimeout(5000);
  expect(await serverTitles(page.request, bookId)).toEqual(["One", "Two", "Three"]);

  // Two tabs of this device (one local store) come online together.
  const second = await context.newPage();
  await page.unrouteAll({ behavior: "ignoreErrors" });
  await page.route(/\/sync\/book:/, (route) => route.abort());
  await second.route(/\/sync\/book:/, (route) => route.abort());
  await Promise.all([page.reload(), second.goto(`/book/${bookId}`)]);
  await expect.poll(() => serverTitles(page.request, bookId), { timeout: 45_000 }).toEqual(["Three", "One", "Two"]);
  await expect.poll(() => chapterTitles(second), { timeout: 45_000 }).toEqual(["Three", "One", "Two"]);
  // Once: nothing doubled, nothing to report.
  await page.waitForTimeout(5000);
  expect(await serverTitles(page.request, bookId)).toEqual(["Three", "One", "Two"]);
  await expect(page.locator(".structure-notice")).toHaveCount(0);
  await expect(second.locator(".structure-notice")).toHaveCount(0);
});

test("a book moved back off its project while this device holds unsent project changes says so", async ({
  browser,
  baseURL,
}) => {
  test.setTimeout(180_000);
  const { page } = await openDevice(browser, baseURL!);
  const { bookId } = await bookOnBook(page, "Rolled Back", ["One", "Two"]);
  projectOn(bookId);
  await openBinder(page, bookId);
  expect(await bookModel(page.request, bookId)).toBe("project");

  // Offline: a project change the server never sees.
  await goOffline(page);
  await dragChapter(page, "Two", "before", "One");
  await expect.poll(() => chapterTitles(page)).toEqual(["Two", "One"]);
  await page.waitForTimeout(2000);

  // The server is rolled back (the book unflagged). Back online, the project is no
  // longer served: never a quiet drop.
  projectsOff();
  await page.unrouteAll({ behavior: "ignoreErrors" });
  await expect(page.locator(".structure-notice")).toContainText("moved back", { timeout: 45_000 });
  await expect(page.locator(".structure-notice")).toContainText("kept on this device");

  // And on the next open (now served from book:, to read), still said.
  await page.reload();
  expect(await bookModel(page.request, bookId)).toBe("book");
  await expect(page.locator(".structure-notice")).toContainText("moved back", { timeout: 30_000 });
  await expect(page.locator("#plain-notice")).toContainText("opens read-only");
  await expect(page.locator("#plain-list .plain-row")).toHaveCount(2);

  // Switched back on, the change kept here arrives.
  projectOn(bookId);
  await openBinder(page, bookId);
  await expect.poll(() => serverTitles(page.request, bookId), { timeout: 45_000 }).toEqual(["Two", "One"]);
  await expect.poll(() => chapterTitles(page), { timeout: 30_000 }).toEqual(["Two", "One"]);
});

test("a book left open through a rollback and a re-flag sends what it holds, text included, without a reload", async ({
  browser,
  baseURL,
}) => {
  test.setTimeout(240_000);
  const { page } = await openDevice(browser, baseURL!);
  const { bookId } = await bookOnBook(page, "Rolled Back And On", ["One"]);
  projectOn(bookId);
  await openBinder(page, bookId);

  // Two chapters the server never hears of: one left, one still open.
  await goOffline(page);
  for (const title of ["Left", "Open"]) {
    await addChapter(page, title);
    await openChapter(page, title);
    await typeInEditor(page, `Written offline in ${title}.`);
    await page.waitForTimeout(1500);
    await returnChrome(page);
  }

  projectsOff();
  await page.unrouteAll({ behavior: "ignoreErrors" });
  await expect(page.locator(".structure-notice")).toContainText("moved back", { timeout: 45_000 });

  // Switched on again: the page finds out with its next sweep, a minute apart.
  projectOn(bookId);
  await expect.poll(() => serverTitles(page.request, bookId), { timeout: 90_000 }).toEqual(["One", "Left", "Open"]);
  for (const title of ["Left", "Open"]) {
    await expect
      .poll(() => serverContent(page.request, bookId, title), { timeout: 45_000 })
      .toContain(`Written offline in ${title}.`);
  }
  await expect(page.locator(".structure-notice")).toHaveCount(0);
  await expect(page.locator("#editor-main")).toContainText("Written offline in Open.");
});

for (const held of [true, false]) {
  test(`a page opened while its book is rolled back picks up the re-flag without a reload (${
    held ? "its project held here" : "no project here"
  })`, async ({ browser, baseURL }) => {
    test.setTimeout(240_000);
    const { page } = await openDevice(browser, baseURL!);
    const { bookId } = await bookOnBook(page, held ? "Opened Back" : "Opened Back Fresh", ["One"]);
    const titles = held ? ["One", "Kept"] : ["One"];
    if (held) {
      projectOn(bookId);
      await expect.poll(() => bookModel(page.request, bookId), { timeout: 30_000 }).toBe("project");
      await openBinder(page, bookId);
      // A chapter the server never hears of before the rollback.
      await goOffline(page);
      await addChapter(page, "Kept");
      await page.waitForTimeout(1500);
      projectsOff();
      await expect.poll(() => bookModel(page.request, bookId), { timeout: 30_000 }).toBe("book");
      await page.unrouteAll({ behavior: "ignoreErrors" });
    }

    // Opened while it is served from book:: read-only, and saying what it keeps.
    await page.goto(`/project/${bookId}`);
    await expect.poll(() => plainTitles(page), { timeout: 30_000 }).toEqual(["One"]);
    if (held) await expect(page.locator(".structure-notice")).toContainText("moved back", { timeout: 30_000 });

    // Switched on: the open page finds out with its next sweep, a minute apart, and sends
    // what it kept.
    projectOn(bookId);
    await expect(page.locator("#binder")).toBeAttached({ timeout: 100_000 });
    await expect.poll(() => serverTitles(page.request, bookId), { timeout: 45_000 }).toEqual(titles);
    await expect.poll(() => chapterTitles(page), { timeout: 30_000 }).toEqual(titles);
    await expect(page.locator(".structure-notice")).toHaveCount(0);
    await addChapter(page, "Two");
    await expect.poll(() => serverTitles(page.request, bookId), { timeout: 45_000 }).toEqual([...titles, "Two"]);
  });
}

test("P4: flip, edit, roll back, edit on book:, re-flag: nothing is lost", async ({ browser, baseURL }) => {
  test.setTimeout(240_000);
  const { page } = await openDevice(browser, baseURL!);
  const { bookId, id } = await bookOnBook(page, "Flip And Back", ["One", "Two"], { One: "Prose survives." });

  // The flip: edits are made on the project.
  projectOn(bookId);
  await expect.poll(() => bookModel(page.request, bookId), { timeout: 30_000 }).toBe("project");
  await openBinder(page, bookId);
  await addChapter(page, "Three");
  await dragChapter(page, "Three", "before", "One");
  await expect.poll(() => serverTitles(page.request, bookId), { timeout: 45_000 }).toEqual(["Three", "One", "Two"]);
  await openChapter(page, "Three");
  await typeInEditor(page, "Written on the project.");
  await expect.poll(() => serverContent(page.request, bookId, "Three"), { timeout: 30_000 }).toContain("Written on the project.");

  // Rollback through the flag file: the project's edits are folded back into book:, and
  // the book is shown to read.
  projectsOff();
  await expect.poll(() => bookModel(page.request, bookId), { timeout: 30_000 }).toBe("book");
  expect(await serverTitles(page.request, bookId)).toEqual(["Three", "One", "Two"]);
  await page.goto(`/book/${bookId}`);
  await expect.poll(() => plainTitles(page), { timeout: 30_000 }).toEqual(["Three", "One", "Two"]);
  await readChapter(page, "Three", "Written on the project.");
  await readChapter(page, "One", "Prose survives.");

  // An edit by an older client while rolled back.
  const res = await page.request.put(`/api/books/${bookId}/chapters/${id("Two")}`, { data: { title: "Second" } });
  expect(res.ok(), `rename while rolled back: ${res.status()}`).toBeTruthy();
  expect(await serverTitles(page.request, bookId)).toEqual(["Three", "One", "Second"]);

  // Re-flag: the same project, caught up with the rename; nothing lost in the UI.
  projectOn(bookId);
  await expect.poll(() => bookModel(page.request, bookId), { timeout: 30_000 }).toBe("project");
  expect(await serverTitles(page.request, bookId)).toEqual(["Three", "One", "Second"]);
  await openBinder(page, bookId);
  await expect.poll(() => chapterTitles(page), { timeout: 45_000 }).toEqual(["Three", "One", "Second"]);
  expect(await serverContent(page.request, bookId, "One")).toContain("Prose survives.");
  expect(await serverContent(page.request, bookId, "Three")).toContain("Written on the project.");

  // And it keeps working as a project.
  await addChapter(page, "Four");
  await expect.poll(() => serverTitles(page.request, bookId), { timeout: 45_000 }).toEqual(["Three", "One", "Second", "Four"]);
  await expect(page.locator(".structure-notice")).toHaveCount(0);
});

test("P4: after a rollback, a device's replayed book: copy is not pushed again", async ({ browser, baseURL }) => {
  test.setTimeout(240_000);
  const { page } = await openDevice(browser, baseURL!);
  const { bookId, id } = await bookOnBook(page, "Replayed Then Rolled Back", ["One", "Two", "Three"]);

  // Left on this device by an older build: a reorder only its book: copy holds.
  await goOffline(page);
  await legacyReorder(page, bookId, [id("Three"), id("One"), id("Two")]);

  // The flip: the reorder is replayed into the project.
  projectOn(bookId);
  await page.unrouteAll({ behavior: "ignoreErrors" });
  await page.route(/\/sync\/book:/, (route) => route.abort());
  await openBinder(page, bookId);
  await expect.poll(() => serverTitles(page.request, bookId), { timeout: 30_000 }).toEqual(["Three", "One", "Two"]);
  await expect.poll(() => chapterTitles(page), { timeout: 30_000 }).toEqual(["Three", "One", "Two"]);

  // Project-era edits: Three deleted, One renamed (a later confirmed round also marks
  // the replay done).
  await deleteChapter(page, "Three");
  await renameChapter(page, "One", "Uno");
  await expect.poll(() => serverTitles(page.request, bookId), { timeout: 45_000 }).toEqual(["Uno", "Two"]);
  await page.waitForTimeout(3000);

  // Rollback: book: is served again, folded back. This device's old book: copy holds a
  // reorder that re-inserts Three; pushed, it would bring Three back.
  projectsOff();
  await expect.poll(() => bookModel(page.request, bookId), { timeout: 30_000 }).toBe("book");
  expect(await serverTitles(page.request, bookId)).toEqual(["Uno", "Two"]);
  await page.unrouteAll({ behavior: "ignoreErrors" });
  await page.goto(`/book/${bookId}`);
  await expect.poll(() => plainTitles(page), { timeout: 30_000 }).toEqual(["Uno", "Two"]);
  // Give sync time to run its rounds, then check nothing came back on either side.
  await page.waitForTimeout(8000);
  expect(await serverTitles(page.request, bookId)).toEqual(["Uno", "Two"]);
  expect(await plainTitles(page)).toEqual(["Uno", "Two"]);
  await page.reload();
  await expect.poll(() => plainTitles(page), { timeout: 30_000 }).toEqual(["Uno", "Two"]);
});

// With the binder, and in the read-only list of a book whose binder is off: the replay and
// its delivery are not edits made here, so neither may wait for one.
for (const binder of [true, false]) {
  const where = binder ? "" : ", in a book without a binder too";
  test(`a replay delivered with the book closed is not made again when it is next opened${where}`, async ({
    browser,
    baseURL,
  }) => {
    test.setTimeout(240_000);
    if (!binder) bindersOff();
    const titles = binder ? chapterTitles : plainTitles;
    const open = async () => {
      await page.goto(`/book/${bookId}`);
      if (binder) return binderReady(page);
      await expect(page.locator("#plain-notice")).toContainText("opens read-only", { timeout: 30_000 });
      await expect(page.locator("#binder")).toHaveCount(0);
    };
    const { page } = await openDevice(browser, baseURL!);
    const { bookId, id } = await bookOnBook(page, "Replayed Then Closed", ["One", "Two", "Three"]);

    // Left on this device by an older build: a reorder only its book: copy holds.
    await goOffline(page);
    await legacyReorder(page, bookId, [id("Three"), id("One"), id("Two")]);

    // The flip. The reorder is replayed into the project here, and the network goes before
    // the push.
    projectOn(bookId);
    await page.unrouteAll({ behavior: "ignoreErrors" });
    await page.route(/\/sync\/book:/, (route) => route.abort());
    let cut = false;
    await page.route(/\/sync\/frozen-book/, (route) => {
      cut = true;
      return route.continue();
    });
    await page.route(/\/sync\/project:/, (route) => (cut ? route.abort() : route.continue()));
    await open();
    await expect.poll(() => cut, { timeout: 30_000 }).toBe(true);
    await expect.poll(() => titles(page), { timeout: 30_000 }).toEqual(["Three", "One", "Two"]);
    await page.waitForTimeout(3000);
    expect(await serverTitles(page.request, bookId)).toEqual(["One", "Two", "Three"]);

    // The dashboard sends it.
    await page.unrouteAll({ behavior: "ignoreErrors" });
    await page.goto("/");
    await expect.poll(() => serverTitles(page.request, bookId), { timeout: 45_000 }).toEqual(["Three", "One", "Two"]);

    // Another device puts the order back.
    const back = await page.request.put(`/api/books/${bookId}/chapters/reorder`, {
      data: { chapter_ids: ["One", "Two", "Three"].map(id) },
    });
    expect(back.ok()).toBeTruthy();
    expect(await serverTitles(page.request, bookId)).toEqual(["One", "Two", "Three"]);

    // Opened again (later than the two minutes a closed tab's replay lease lasts), that
    // stands.
    await page.evaluate((id) => window.localStorage.removeItem(`plotweb_replay_lock/${id}`), bookId);
    await open();
    await expect.poll(() => titles(page), { timeout: 30_000 }).toEqual(["One", "Two", "Three"]);
    await page.waitForTimeout(8000);
    expect(await serverTitles(page.request, bookId)).toEqual(["One", "Two", "Three"]);
    expect(await titles(page)).toEqual(["One", "Two", "Three"]);
    await expect(page.locator(".structure-notice")).toHaveCount(0);
  });
}
