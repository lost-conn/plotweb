import { test, expect, Browser, BrowserContext, Page, APIRequestContext } from "@playwright/test";
import * as fs from "fs";
import * as path from "path";
import { addChapter, chapterPaneTitles, chapterRow, createBook, openChapter, registerNewUser, typeInEditor } from "./helpers";

/**
 * Phase P, slice P7b: the client writes its project natively.
 *
 * Every structure edit of a project-backed book is a native tree operation on this
 * device's copy of the project (`plotweb-web/src/local_project.rs`), never a legacy
 * edit. These specs cover what that changes and what it must not: concurrent offline
 * reorders on two devices converge (one move of the same chapter wins, the other is
 * undone: the notice for that is P7c), a chapter made offline reaches the server body
 * and all (its project first, then its body), and a device still reporting schema 2
 * keeps syncing the same project beside a current one with nothing refused.
 *
 * Runs on a cut-over server: `npm run test:cutover` flags each book through the
 * projects file; `npm run test:projects` has every book project-backed from birth.
 */

test.skip(
  !process.env.PLOTWEB_E2E_CUTOVER,
  "requires a cut-over server — run `npm run test:cutover` or `npm run test:projects`",
);

function projectsFile(): string {
  const state = fs.readFileSync(path.join(__dirname, "..", ".e2e-state"), "utf8").trim();
  return path.join(state, "projects-books");
}

/** Make `bookId` project-backed (already so when every book is flagged). */
function projectOn(bookId: string) {
  if (!process.env.PLOTWEB_E2E_PROJECTS) fs.appendFileSync(projectsFile(), `${bookId}\n`);
}

test.afterEach(() => {
  if (!process.env.PLOTWEB_E2E_PROJECTS) fs.rmSync(projectsFile(), { force: true });
});

type Device = { page: Page; context: BrowserContext; refused: string[] };

/**
 * A device with its own local store, sync on. `schema` lowers the schema it reports
 * (the client's test hook): `2` plays a P3–P6 build as far as the server can tell.
 * Every refused project push (409) is recorded in `refused`.
 */
async function openDevice(browser: Browser, baseURL: string, schema?: number): Promise<Device> {
  const context = await browser.newContext();
  await context.addInitScript((schema: number | null) => {
    window.localStorage.setItem("plotweb_sync", "1");
    if (schema !== null) window.localStorage.setItem("plotweb_client_schema", String(schema));
  }, schema ?? null);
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

async function chaptersPane(page: Page, bookId: string) {
  await page.goto(`/book/${bookId}`);
  await expect(page.locator(".chapter-rows .crow").first()).toBeVisible();
}

async function dragChapter(page: Page, title: string, onto: string) {
  await chapterRow(page, title).locator(".grip").dragTo(chapterRow(page, onto));
}

/** Cut this device off from sync. */
async function goOffline(page: Page) {
  await page.route(/\/sync\//, (route) => route.abort());
}

async function goOnline(page: Page) {
  await page.unrouteAll({ behavior: "ignoreErrors" });
  await page.reload();
}

/** A user with a project-backed book holding `titles`, open on two devices. */
async function twoDevices(
  browser: Browser,
  baseURL: string,
  name: string,
  titles: string[],
  schemaOfB?: number,
): Promise<{ a: Device; b: Device; bookId: string }> {
  const a = await openDevice(browser, baseURL);
  const creds = await registerNewUser(a.page);
  const bookId = await createBook(a.page, name);
  for (const t of titles) await addChapter(a.page, t);
  await expect.poll(() => serverTitles(a.page.request, bookId), { timeout: 30_000 }).toEqual(titles);
  projectOn(bookId);
  await chaptersPane(a.page, bookId);
  expect(((await (await a.page.request.get(`/api/books/${bookId}`)).json()).model ?? "book")).toBe("project");
  const b = await openDevice(browser, baseURL, schemaOfB);
  await signIn(b.page, creds);
  await chaptersPane(b.page, bookId);
  await expect.poll(() => chapterPaneTitles(b.page), { timeout: 30_000 }).toEqual(titles);
  return { a, b, bookId };
}

test("two devices reorder different chapters offline at once: both moves stand", async ({ browser, baseURL }) => {
  test.setTimeout(240_000);
  const { a, b, bookId } = await twoDevices(browser, baseURL!, "Both Moves", ["One", "Two", "Three", "Four"]);

  await goOffline(a.page);
  await goOffline(b.page);
  await dragChapter(a.page, "Four", "One");
  await expect.poll(() => chapterPaneTitles(a.page)).toEqual(["Four", "One", "Two", "Three"]);
  await dragChapter(b.page, "Two", "Four");
  await expect.poll(() => chapterPaneTitles(b.page)).toEqual(["One", "Three", "Four", "Two"]);
  await a.page.waitForTimeout(1500);
  expect(await serverTitles(a.page.request, bookId)).toEqual(["One", "Two", "Three", "Four"]);

  // Each move wrote only its own chapter's place, so both land.
  const want = ["Four", "One", "Three", "Two"];
  await goOnline(a.page);
  await goOnline(b.page);
  await expect.poll(() => serverTitles(a.page.request, bookId), { timeout: 45_000 }).toEqual(want);
  // A pulls what B pushed after it.
  await a.page.reload();
  await expect.poll(() => chapterPaneTitles(a.page), { timeout: 45_000 }).toEqual(want);
  await expect.poll(() => chapterPaneTitles(b.page), { timeout: 45_000 }).toEqual(want);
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
  await dragChapter(a.page, "One", "Three");
  await expect.poll(() => chapterPaneTitles(a.page)).toEqual(onA);
  await dragChapter(b.page, "One", "Four");
  await expect.poll(() => chapterPaneTitles(b.page)).toEqual(onB);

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
        await chapterPaneTitles(a.page),
        await chapterPaneTitles(b.page),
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
  projectOn(bookId);
  await chaptersPane(d.page, bookId);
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

test("a device reporting schema 2 and one on the current schema edit one project offline and converge", async ({
  browser,
  baseURL,
}) => {
  test.setTimeout(240_000);
  // B reports schema 2: a project-backed book still requires only 2 unless its binder
  // is on, so the bumps to 3 and 4 lock nobody out.
  const { a, b, bookId } = await twoDevices(browser, baseURL!, "Mixed Schemas", ["One", "Two", "Three"], 2);
  await expect(b.page.locator(".upgrade-banner")).toHaveCount(0);

  await goOffline(a.page);
  await goOffline(b.page);
  await addChapter(a.page, "From A");
  await dragChapter(a.page, "Three", "One");
  await expect.poll(() => chapterPaneTitles(a.page)).toEqual(["Three", "One", "Two", "From A"]);
  await addChapter(b.page, "From B");
  const two = chapterRow(b.page, "Two");
  await two.hover();
  await two.locator(".acts .rinch-action-icon").first().click();
  const input = b.page.locator("#chapter-inline-title");
  await expect(input).toBeFocused();
  await input.fill("Two, renamed on B");
  await input.press("Enter");
  await expect.poll(() => chapterPaneTitles(b.page)).toEqual(["One", "Two, renamed on B", "Three", "From B"]);

  await goOnline(a.page);
  await goOnline(b.page);
  const want = ["Three", "One", "Two, renamed on B", "From A", "From B"];
  const wantOther = ["Three", "One", "Two, renamed on B", "From B", "From A"];
  await expect
    .poll(async () => {
      const t = JSON.stringify(await serverTitles(a.page.request, bookId));
      return t === JSON.stringify(want) || t === JSON.stringify(wantOther);
    }, { timeout: 45_000 })
    .toBe(true);
  const final = await serverTitles(a.page.request, bookId);
  await a.page.reload();
  await b.page.reload();
  await expect.poll(() => chapterPaneTitles(a.page), { timeout: 45_000 }).toEqual(final);
  await expect.poll(() => chapterPaneTitles(b.page), { timeout: 45_000 }).toEqual(final);
  for (const d of [a, b]) {
    expect(d.refused).toEqual([]);
    await expect(d.page.locator(".structure-notice")).toHaveCount(0);
    await expect(d.page.locator(".upgrade-banner")).toHaveCount(0);
  }
});
