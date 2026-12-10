import { test, expect, Browser, BrowserContext, Page, APIRequestContext } from "@playwright/test";
import * as fs from "fs";
import * as path from "path";
import {
  addChapter,
  chapterPaneTitles,
  chapterRow,
  createBook,
  openChapter,
  registerNewUser,
  returnChrome,
  typeInEditor,
} from "./helpers";

/**
 * Phase P, slice P3: the client speaks project documents.
 *
 * A book the server serves from its `project:{id}` document opens in project mode:
 * structure edits are made on this device's copy of the project (offline or not) and
 * synced; a device that edited the book while it was still on `book:` (offline, or held
 * by the P0 upgrade gate) carries that work into the project (the legacy replay); and a
 * change the server made meanwhile wins over a conflicting one, with one line saying so.
 *
 * Books are flagged at runtime through the projects rules file the launch script points
 * `PLOTWEB_PROJECTS_BOOKS` at. Run with `npm run test:cutover` (projects need cutover).
 */

test.skip(
  !process.env.PLOTWEB_E2E_CUTOVER,
  "requires a cut-over server — run `npm run test:cutover`",
);

const SCHEMA_2 = "schema=2; version=e2e; platform=test; device=e2e-server-side";

function stateDir(): string {
  return fs.readFileSync(path.join(__dirname, "..", ".e2e-state"), "utf8").trim();
}

function projectsFile(): string {
  return path.join(stateDir(), "projects-books");
}

/** Flag `bookId` as project-backed (added to whatever is flagged already). */
function projectOn(bookId: string) {
  fs.appendFileSync(projectsFile(), `${bookId}\n`);
}

function projectsOff() {
  fs.rmSync(projectsFile(), { force: true });
}

test.afterEach(() => projectsOff());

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

/** Drag `title`'s grip onto `onto`'s row in the chapters pane. */
async function dragChapter(page: Page, title: string, onto: string) {
  await chapterRow(page, title).locator(".grip").dragTo(chapterRow(page, onto));
}

/** Back to the chapters pane (the book's default pane). */
async function chaptersPane(page: Page, bookId: string) {
  await page.goto(`/book/${bookId}`);
  await expect(page.locator(".chapter-rows .crow").first()).toBeVisible();
}

/** Cut this device off from sync (bodies and structure) and from REST structure writes. */
async function goOffline(page: Page) {
  await page.route(/\/sync\/|\/chapters\/reorder/, (route) => route.abort());
}

test("offline-then-flag: unsent body and structure work reach the project", async ({ browser, baseURL }) => {
  test.setTimeout(180_000);
  const { page } = await openDevice(browser, baseURL!);
  await registerNewUser(page);
  const bookId = await createBook(page, "Offline Then Flag");
  for (const t of ["One", "Two", "Three"]) await addChapter(page, t);
  await openChapter(page, "One");
  await typeInEditor(page, "Body before.");
  await expect.poll(() => serverContent(page.request, bookId, "One"), { timeout: 30_000 }).toContain("Body before.");

  // Offline: a reorder (local-first in book: mode) and more prose.
  await goOffline(page);
  await chaptersPane(page, bookId);
  await dragChapter(page, "Three", "One");
  await expect.poll(() => chapterPaneTitles(page)).toEqual(["Three", "One", "Two"]);
  await openChapter(page, "One");
  await typeInEditor(page, " Offline body.");
  await page.waitForTimeout(3000);
  expect(await serverTitles(page.request, bookId)).toEqual(["One", "Two", "Three"]);
  expect(await serverContent(page.request, bookId, "One")).not.toContain("Offline body.");

  // Meanwhile the book becomes a project. The device comes back — but its old `book:`
  // copy can never be what carries the work (that document is frozen on the server).
  projectOn(bookId);
  await page.unrouteAll({ behavior: "ignoreErrors" });
  await page.route(/\/sync\/book:/, (route) => route.abort());
  await page.reload();
  expect(await bookModel(page.request, bookId)).toBe("project");

  await expect.poll(() => serverTitles(page.request, bookId), { timeout: 30_000 }).toEqual(["Three", "One", "Two"]);
  await openChapter(page, "One");
  await expect(page.locator("#editor-main")).toContainText("Offline body.");
  await expect.poll(() => serverContent(page.request, bookId, "One"), { timeout: 30_000 }).toContain("Offline body.");
  await expect(page.locator(".structure-notice")).toHaveCount(0);
  await expect(page.locator(".upgrade-banner")).toHaveCount(0);
});

test("a device held by the P0 gate keeps its work when the updated client opens the project", async ({
  browser,
  baseURL,
}) => {
  test.setTimeout(180_000);
  const { page } = await openDevice(browser, baseURL!, { schema1: true });
  await registerNewUser(page);
  const bookId = await createBook(page, "Held Then Updated");
  for (const t of ["One", "Two"]) await addChapter(page, t);
  await openChapter(page, "One");
  await typeInEditor(page, "Before.");
  await expect.poll(() => serverContent(page.request, bookId, "One"), { timeout: 30_000 }).toContain("Before.");

  // Flagged: this schema-1 build is held (P0/P2 behaviour, unchanged).
  projectOn(bookId);
  await typeInEditor(page, " Held body.");
  await expect(page.locator(".upgrade-banner")).toBeVisible({ timeout: 20_000 });
  await chaptersPane(page, bookId);
  await expect(page.locator(".upgrade-banner")).toBeVisible({ timeout: 20_000 });
  await dragChapter(page, "Two", "One");
  await expect.poll(() => chapterPaneTitles(page)).toEqual(["Two", "One"]);
  await page.waitForTimeout(3000);
  expect(await serverTitles(page.request, bookId)).toEqual(["One", "Two"]);
  expect(await serverContent(page.request, bookId, "One")).not.toContain("Held body.");

  // The update: the same device, now speaking schema 2, opens the book as a project.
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
  await registerNewUser(page);
  const bookId = await createBook(page, "Conflicting Orders");
  for (const t of ["One", "Two", "Three"]) await addChapter(page, t);
  await expect.poll(() => serverTitles(page.request, bookId)).toEqual(["One", "Two", "Three"]);

  // Offline: this device moves Three to the top.
  await goOffline(page);
  await dragChapter(page, "Three", "One");
  await expect.poll(() => chapterPaneTitles(page)).toEqual(["Three", "One", "Two"]);
  await page.waitForTimeout(2000);

  // The book becomes a project, and another (schema-2) client reorders it differently.
  projectOn(bookId);
  const list = (await (await page.request.get(`/api/books/${bookId}/chapters`)).json()) as {
    id: string;
    title: string;
  }[];
  const id = (t: string) => list.find((c) => c.title === t)!.id;
  const res = await page.request.put(`/api/books/${bookId}/chapters/reorder`, {
    headers: { "x-plotweb-client": SCHEMA_2 },
    data: { chapter_ids: [id("Two"), id("One"), id("Three")] },
  });
  expect(res.ok(), `server-side reorder: ${res.status()}`).toBeTruthy();

  await page.unrouteAll({ behavior: "ignoreErrors" });
  await page.reload();
  // The server's order stands, everywhere, and the author is told in one line.
  await expect(page.locator(".structure-notice")).toBeVisible({ timeout: 30_000 });
  await expect(page.locator(".structure-notice")).toContainText("reordered here and elsewhere");
  await expect.poll(() => chapterPaneTitles(page), { timeout: 30_000 }).toEqual(["Two", "One", "Three"]);
  expect(await serverTitles(page.request, bookId)).toEqual(["Two", "One", "Three"]);
});

test("structure edits on a flagged book work offline, persist across a reload, then sync", async ({
  browser,
  baseURL,
}) => {
  test.setTimeout(180_000);
  const { page } = await openDevice(browser, baseURL!);
  await registerNewUser(page);
  const bookId = await createBook(page, "Offline Project");
  for (const t of ["One", "Two"]) await addChapter(page, t);
  projectOn(bookId);
  await chaptersPane(page, bookId);
  expect(await bookModel(page.request, bookId)).toBe("project");

  // Offline (sync blocked): add, rename, reorder — all on this device's project copy.
  await goOffline(page);
  await addChapter(page, "Three");
  const two = chapterRow(page, "Two");
  await two.hover();
  await two.locator(".acts .rinch-action-icon").first().click();
  const input = page.locator("#chapter-inline-title");
  await expect(input).toBeFocused();
  await input.fill("Two, renamed");
  await input.press("Enter");
  await dragChapter(page, "Three", "One");
  const want = ["Three", "One", "Two, renamed"];
  await expect.poll(() => chapterPaneTitles(page)).toEqual(want);

  // Write in the chapter made offline: it opens from this device alone.
  await openChapter(page, "Three");
  await typeInEditor(page, "Written in a chapter the server has not seen.");
  await page.waitForTimeout(2500);
  expect(await serverTitles(page.request, bookId)).toEqual(["One", "Two"]);

  // A reload (still offline for sync): this device's project wins.
  await chaptersPane(page, bookId);
  await expect.poll(() => chapterPaneTitles(page)).toEqual(want);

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
  projectOn(bookId);
  await chaptersPane(a.page, bookId);

  const b = await openDevice(browser, baseURL!);
  await b.page.goto("/login");
  await b.page.locator("input[placeholder='Your username']").fill(creds.username);
  await b.page.locator("input[placeholder='Your password']").fill(creds.password);
  await b.page.getByRole("button", { name: "Sign in" }).click();
  await expect(b.page).toHaveURL(/\/$/, { timeout: 15_000 });
  await chaptersPane(b.page, bookId);
  await expect.poll(() => chapterPaneTitles(b.page)).toEqual(["One", "Two"]);

  // A adds a chapter; B sees it (at its next poll of the project).
  await addChapter(a.page, "From A");
  await expect.poll(() => chapterPaneTitles(b.page), { timeout: 45_000 }).toEqual(["One", "Two", "From A"]);

  // B moves it to the top; A sees that.
  await dragChapter(b.page, "From A", "One");
  await expect.poll(() => chapterPaneTitles(b.page)).toEqual(["From A", "One", "Two"]);
  await expect.poll(() => chapterPaneTitles(a.page), { timeout: 45_000 }).toEqual(["From A", "One", "Two"]);
  await expect.poll(() => serverTitles(a.page.request, bookId), { timeout: 30_000 }).toEqual(["From A", "One", "Two"]);
  await returnChrome(a.page).catch(() => {});
});
