import { test, expect, Browser, BrowserContext, Page, APIRequestContext } from "@playwright/test";
import {
  addChapter,
  binderReady,
  chapterCount,
  chapterTitles,
  createBook,
  dragChapter,
  openChapter,
  registerNewUser,
  renameChapter,
  returnChrome,
  typeInEditor,
} from "./helpers";

/**
 * Phase P, slice P7b: the client writes its project natively.
 *
 * Every structure edit is a native tree operation on this device's copy of the project
 * (`plotweb-web/src/local_project.rs`), never a legacy edit. These specs cover what that
 * means off the network and between devices: edits work offline, survive a reload and
 * then sync; concurrent offline reorders on two devices converge (one move of the same
 * chapter wins, the other is undone); a chapter made offline reaches the server body and
 * all (its project first, then its body); and a push the server refuses leaves out only
 * what it refused.
 */

type Device = { page: Page; context: BrowserContext; refused: string[] };

/**
 * A device with its own local store, sync on. Every refused project push (409) is
 * recorded in `refused`.
 */
async function openDevice(browser: Browser, baseURL: string): Promise<Device> {
  const context = await browser.newContext();
  await context.addInitScript(() => window.localStorage.setItem("plotweb_sync", "1"));
  const page = await context.newPage();
  const refused: string[] = [];
  page.on("response", (r) => {
    if (r.status() === 409 && /\/sync\/project:/.test(r.url())) refused.push(r.url());
  });
  await page.goto(baseURL);
  return { page, context, refused };
}

async function signIn(page: Page, creds: { username: string; password: string }) {
  await page.goto("/login");
  await page.locator("input[placeholder='Your username']").fill(creds.username);
  await page.locator("input[placeholder='Your password']").fill(creds.password);
  await page.getByRole("button", { name: "Sign in" }).click();
  await expect(page).toHaveURL(/\/$/, { timeout: 15_000 });
}

async function serverTitles(request: APIRequestContext, bookId: string): Promise<string[]> {
  const res = await request.get(`/api/books/${bookId}/chapters`);
  expect(res.ok()).toBeTruthy();
  return ((await res.json()) as { title: string }[]).map((c) => c.title);
}

async function serverContent(request: APIRequestContext, bookId: string, title: string): Promise<string> {
  const chapters: { id: string; title: string }[] = await (await request.get(`/api/books/${bookId}/chapters`)).json();
  const chapter = chapters.find((c) => c.title === title);
  if (!chapter) return "";
  const res = await request.get(`/api/books/${bookId}/chapters/${chapter.id}`);
  return res.ok() ? JSON.stringify((await res.json()).content ?? "") : "";
}

async function openBook(page: Page, bookId: string) {
  await page.goto(`/book/${bookId}`);
  await binderReady(page);
}

/** Cut this device off from sync. */
async function goOffline(page: Page) {
  await page.route(/\/sync\//, (route) => route.abort());
}

async function goOnline(page: Page) {
  await page.unrouteAll({ behavior: "ignoreErrors" });
  await page.reload();
}

/** A user with a book holding `titles`, open on two devices. */
async function twoDevices(
  browser: Browser,
  baseURL: string,
  name: string,
  titles: string[],
): Promise<{ a: Device; b: Device; bookId: string }> {
  const a = await openDevice(browser, baseURL);
  const creds = await registerNewUser(a.page);
  const bookId = await createBook(a.page, name);
  for (const t of titles) await addChapter(a.page, t);
  await expect.poll(() => serverTitles(a.page.request, bookId), { timeout: 30_000 }).toEqual(titles);
  const b = await openDevice(browser, baseURL);
  await signIn(b.page, creds);
  await openBook(b.page, bookId);
  await expect.poll(() => chapterTitles(b.page), { timeout: 30_000 }).toEqual(titles);
  return { a, b, bookId };
}

test("two devices reorder different chapters offline at once: both moves stand", async ({ browser, baseURL }) => {
  test.setTimeout(240_000);
  const { a, b, bookId } = await twoDevices(browser, baseURL!, "Both Moves", ["One", "Two", "Three", "Four"]);

  await goOffline(a.page);
  await goOffline(b.page);
  await dragChapter(a.page, "Four", "before", "One");
  await expect.poll(() => chapterTitles(a.page)).toEqual(["Four", "One", "Two", "Three"]);
  await dragChapter(b.page, "Two", "after", "Four");
  await expect.poll(() => chapterTitles(b.page)).toEqual(["One", "Three", "Four", "Two"]);
  await a.page.waitForTimeout(1500);
  expect(await serverTitles(a.page.request, bookId)).toEqual(["One", "Two", "Three", "Four"]);

  // Each move wrote only its own chapter's place, so both land.
  const want = ["Four", "One", "Three", "Two"];
  await goOnline(a.page);
  await goOnline(b.page);
  await expect.poll(() => serverTitles(a.page.request, bookId), { timeout: 45_000 }).toEqual(want);
  // A pulls what B pushed after it.
  await a.page.reload();
  await expect.poll(() => chapterTitles(a.page), { timeout: 45_000 }).toEqual(want);
  await expect.poll(() => chapterTitles(b.page), { timeout: 45_000 }).toEqual(want);
  for (const d of [a, b]) {
    expect(d.refused).toEqual([]);
    await expect(d.page.locator(".structure-notice")).toHaveCount(0);
  }
});

test("two devices move the same chapter offline at once: one move wins everywhere", async ({ browser, baseURL }) => {
  test.setTimeout(240_000);
  const { a, b, bookId } = await twoDevices(browser, baseURL!, "One Move Wins", ["One", "Two", "Three", "Four"]);

  await goOffline(a.page);
  await goOffline(b.page);
  // One below Three on A, below Four on B (a drag lands once it is durable here).
  const onA = ["Two", "Three", "One", "Four"];
  const onB = ["Two", "Three", "Four", "One"];
  await dragChapter(a.page, "One", "after", "Three");
  await expect.poll(() => chapterTitles(a.page)).toEqual(onA);
  await dragChapter(b.page, "One", "after", "Four");
  await expect.poll(() => chapterTitles(b.page)).toEqual(onB);

  await goOnline(a.page);
  await goOnline(b.page);
  await a.page.waitForTimeout(3000);
  await a.page.reload();
  await b.page.reload();
  // The two moves were of one chapter: the one with the later stamp stands, the other
  // is undone (saying so is P7c). Every reader shows the same list, one of the two.
  await expect
    .poll(async () => {
      const [server, ta, tb] = [
        await serverTitles(a.page.request, bookId),
        await chapterTitles(a.page),
        await chapterTitles(b.page),
      ];
      return JSON.stringify(ta) === JSON.stringify(server) && JSON.stringify(tb) === JSON.stringify(server);
    }, { timeout: 60_000 })
    .toBe(true);
  const final = await serverTitles(a.page.request, bookId);
  expect([JSON.stringify(onA), JSON.stringify(onB)]).toContain(JSON.stringify(final));
  for (const d of [a, b]) expect(d.refused).toEqual([]);
});

test("a chapter made offline reaches the server: its project first, then its body", async ({ browser, baseURL }) => {
  test.setTimeout(180_000);
  const d = await openDevice(browser, baseURL!);
  await registerNewUser(d.page);
  const bookId = await createBook(d.page, "Offline Chapter");
  await addChapter(d.page, "One");
  await expect.poll(() => serverTitles(d.page.request, bookId), { timeout: 30_000 }).toEqual(["One"]);

  await goOffline(d.page);
  await addChapter(d.page, "Made Offline");
  await openChapter(d.page, "Made Offline");
  await typeInEditor(d.page, "Written before the server knew this chapter.");
  await d.page.waitForTimeout(2500);
  expect(await serverTitles(d.page.request, bookId)).toEqual(["One"]);

  // Back online: record when the project push and the body's first stored push land.
  const events: string[] = [];
  d.page.on("response", (r) => {
    const m = r.url().match(/\/sync\/([a-z]+):/);
    if (m && r.request().method() === "POST") events.push(`${m[1]} ${r.status()}`);
  });
  await d.page.unrouteAll({ behavior: "ignoreErrors" });
  await expect.poll(() => serverTitles(d.page.request, bookId), { timeout: 45_000 }).toEqual(["One", "Made Offline"]);
  await expect
    .poll(() => serverContent(d.page.request, bookId, "Made Offline"), { timeout: 45_000 })
    .toContain("Written before the server knew this chapter.");
  // The body was never stored before the project naming it: its first accepted push
  // comes after an accepted project push (a body push before that may only be refused
  // as "not a member yet", never lost).
  const firstBody = events.findIndex((e) => /^chapter 2\d\d$/.test(e));
  const firstProject = events.findIndex((e) => /^project 2\d\d$/.test(e));
  expect(firstProject, events.join(", ")).toBeGreaterThanOrEqual(0);
  if (firstBody >= 0) expect(firstBody, events.join(", ")).toBeGreaterThan(firstProject);
  expect(events.some((e) => / 5\d\d$/.test(e)), events.join(", ")).toBe(false);
  expect(d.refused).toEqual([]);
  await expect(d.page.locator(".structure-notice")).toHaveCount(0);
});

test("structure edits work offline, persist across a reload, then sync", async ({
  browser,
  baseURL,
}) => {
  test.setTimeout(180_000);
  const { page } = await openDevice(browser, baseURL!);
  await registerNewUser(page);
  const bookId = await createBook(page, "Offline Project");
  for (const t of ["One", "Two"]) await addChapter(page, t);
  await expect.poll(() => serverTitles(page.request, bookId), { timeout: 30_000 }).toEqual(["One", "Two"]);

  // Offline (sync blocked): add, rename, reorder — all on this device's project copy.
  await goOffline(page);
  await addChapter(page, "Three");
  await renameChapter(page, "Two", "Two, renamed");
  await dragChapter(page, "Three", "before", "One");
  const want = ["Three", "One", "Two, renamed"];
  await expect.poll(() => chapterTitles(page)).toEqual(want);

  // Write in the chapter made offline: it opens from this device alone.
  await openChapter(page, "Three");
  await typeInEditor(page, "Written in a chapter the server has not seen.");
  await page.waitForTimeout(2500);
  expect(await serverTitles(page.request, bookId)).toEqual(["One", "Two"]);

  // A reload (still offline for sync): this device's project wins.
  await openBook(page, bookId);
  await expect.poll(() => chapterTitles(page)).toEqual(want);

  // Back online: it all reaches the server, the new chapter's body included.
  await page.unrouteAll({ behavior: "ignoreErrors" });
  await page.reload();
  await expect.poll(() => serverTitles(page.request, bookId), { timeout: 30_000 }).toEqual(want);
  await expect
    .poll(() => serverContent(page.request, bookId, "Three"), { timeout: 45_000 })
    .toContain("Written in a chapter the server has not seen.");
  await expect(page.locator(".structure-notice")).toHaveCount(0);
});

test("two devices converge on a structure change", async ({ browser, baseURL }) => {
  test.setTimeout(180_000);
  const a = await openDevice(browser, baseURL!);
  const creds = await registerNewUser(a.page);
  const bookId = await createBook(a.page, "Two Devices");
  for (const t of ["One", "Two"]) await addChapter(a.page, t);
  await expect.poll(() => serverTitles(a.page.request, bookId), { timeout: 30_000 }).toEqual(["One", "Two"]);

  const b = await openDevice(browser, baseURL!);
  await signIn(b.page, creds);
  await openBook(b.page, bookId);
  await expect.poll(() => chapterTitles(b.page)).toEqual(["One", "Two"]);

  // A adds a chapter; B sees it (at its next poll of the project).
  await addChapter(a.page, "From A");
  await expect.poll(() => chapterTitles(b.page), { timeout: 45_000 }).toEqual(["One", "Two", "From A"]);

  // B moves it to the top; A sees that.
  await dragChapter(b.page, "From A", "before", "One");
  await expect.poll(() => chapterTitles(b.page)).toEqual(["From A", "One", "Two"]);
  await expect.poll(() => chapterTitles(a.page), { timeout: 45_000 }).toEqual(["From A", "One", "Two"]);
  await expect.poll(() => serverTitles(a.page.request, bookId), { timeout: 30_000 }).toEqual(["From A", "One", "Two"]);
});

/** The server's chapter ids by title (REST). */
async function chapterIds(request: APIRequestContext, bookId: string): Promise<Record<string, string>> {
  const list = (await (await request.get(`/api/books/${bookId}/chapters`)).json()) as { id: string; title: string }[];
  return Object.fromEntries(list.map((c) => [c.title, c.id]));
}

test("a refused project push still delivers this device's other edits, leaving out only what was refused", async ({
  browser,
  baseURL,
}) => {
  test.setTimeout(180_000);
  const { page } = await openDevice(browser, baseURL!);
  await registerNewUser(page);
  const bookId = await createBook(page, "Refused Push");
  for (const t of ["One", "Two"]) await addChapter(page, t);
  await expect.poll(() => serverTitles(page.request, bookId), { timeout: 30_000 }).toEqual(["One", "Two"]);
  const ids = await chapterIds(page.request, bookId);

  // Offline: a new chapter and a rename.
  await goOffline(page);
  await addChapter(page, "Three");
  await renameChapter(page, "Two", "Two, renamed");
  await expect.poll(() => chapterTitles(page)).toEqual(["One", "Two, renamed", "Three"]);
  await page.waitForTimeout(2000);

  // Back online, the server refuses the first push and names the renamed chapter (as it
  // would a change no correct client makes): only that is left out.
  await page.unrouteAll({ behavior: "ignoreErrors" });
  let refused = false;
  await page.route(/\/sync\/project:/, async (route) => {
    if (!refused && route.request().method() === "POST") {
      refused = true;
      await route.fulfill({
        status: 409,
        contentType: "application/json",
        body: JSON.stringify({
          error: "invalid_project_write",
          reason: `node ${ids["Two"]}: a location that does not read`,
        }),
      });
      return;
    }
    await route.continue();
  });
  await expect.poll(() => serverTitles(page.request, bookId), { timeout: 45_000 }).toEqual(["One", "Two", "Three"]);
  expect(refused).toBeTruthy();
  await expect(page.locator(".structure-notice")).toContainText("left out", { timeout: 20_000 });
  await expect(page.locator(".structure-notice")).toContainText("Two, renamed");
  await expect.poll(() => chapterTitles(page), { timeout: 30_000 }).toEqual(["One", "Two", "Three"]);
});

test("the binder keeps the live word count of a chapter made on this device", async ({
  browser,
  baseURL,
}) => {
  test.setTimeout(180_000);
  const { page } = await openDevice(browser, baseURL!);
  await registerNewUser(page);
  const bookId = await createBook(page, "Project Counts");
  await addChapter(page, "One");
  // Made here (REST never listed it), then typed into.
  await addChapter(page, "Two");
  await openChapter(page, "Two");
  await typeInEditor(page, "one two three four five");
  await returnChrome(page);
  const count = chapterCount(page, "Two");
  await expect(count).toHaveText("5", { timeout: 10_000 });

  // A structure edit re-projects the list from the project: the count stays.
  await openBook(page, bookId);
  await dragChapter(page, "Two", "before", "One");
  await expect.poll(() => chapterTitles(page)).toEqual(["Two", "One"]);
  await expect(count).toHaveText("5");
});
