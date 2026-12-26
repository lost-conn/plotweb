import { test, expect, Browser, Page, Route } from "@playwright/test";
import {
  addChapter,
  binderReady,
  chapterTitles,
  createBook,
  importChapters,
  login,
  registerNewUser,
  serverChapterId,
  unsentLabels,
} from "./helpers";
import { FLIPS, GIT } from "./switches";

/**
 * Opening a project's page (P7d review): the pages share their content (`store.rs`), and
 * it arrives late. So the page of one project must never show, or be replaced by, another
 * one's; and what could not be fetched is asked for again, without a reload.
 */

test.skip(FLIPS || GIT, "on the ordinary server: run `npm test`");

const jacket = (page: Page, title: string) =>
  page.locator(".shelf .bk", { has: page.locator(".bk-meta-title", { hasText: title }) }).first();

async function toDashboard(page: Page) {
  await page.locator('.ws-tools .tool[data-tip="All projects"]').click();
  await expect(page.locator(".shelf .bk").first()).toBeVisible();
}

const title = (page: Page) => page.locator(".ws-book-title");

/** Answers to the requests matching `url` wait until the returned function is called. */
async function hold(page: Page, url: RegExp): Promise<() => Promise<void>> {
  const held: Route[] = [];
  let open = false;
  await page.route(url, async (route) => {
    if (open) return route.continue();
    held.push(route);
  });
  return async () => {
    open = true;
    for (const route of held.splice(0)) await route.continue();
  };
}

/** Every request of project `id`. */
const of = (id: string) => new RegExp(`/api/books/${id}(/|$|\\?)`);

/** Two projects, each with a chapter the server holds, and the page on the dashboard. */
async function twoProjects(page: Page): Promise<[string, string]> {
  await registerNewUser(page);
  const a = await createBook(page, "Salt");
  await addChapter(page, "Only in Salt");
  await serverChapterId(page, a, "Only in Salt");
  await toDashboard(page);
  const b = await createBook(page, "Iron");
  await addChapter(page, "Only in Iron");
  await serverChapterId(page, b, "Only in Iron");
  await toDashboard(page);
  return [a, b];
}

/** A signed-in browser that has none of the account's projects stored. */
async function otherDevice(browser: Browser, baseURL: string, creds: { username: string; password: string }) {
  const page = await (await browser.newContext({ baseURL })).newPage();
  await login(page, creds.username, creds.password);
  await expect(page.locator(".shelf .bk").first()).toBeVisible();
  return page;
}

/** No trace of the project open before. */
async function expectNothingOfSalt(page: Page) {
  await expect(page.locator(".book-workspace")).not.toContainText("Salt");
  await expect(page.locator("#binder")).toHaveCount(0);
}

/** A project with one chapter, made on the server by nobody's open page. */
async function madeElsewhere(page: Page, title: string, chapter: string): Promise<string> {
  const made = await page.request.post("/api/books", { data: { title, description: "" } });
  expect(made.ok(), `create ${title}: ${made.status()}`).toBeTruthy();
  const { id } = await made.json();
  const imported = await page.request.post(`/api/books/${id}/import/confirm`, {
    multipart: { file: { name: "seed.md", mimeType: "text/markdown", buffer: Buffer.from(`# ${chapter}\n\nWords.`) } },
  });
  expect(imported.ok(), `import into ${title}: ${imported.status()}`).toBeTruthy();
  return id;
}

test("a stored project that cannot be loaded opens from this device, as it is, and nothing of the first shows", async ({
  page,
}) => {
  test.setTimeout(120_000);
  const [, iron] = await twoProjects(page);
  await jacket(page, "Salt").click();
  await binderReady(page);
  await toDashboard(page);
  // Not held in memory either: only what the device stored.
  await page.reload();
  await page.route(of(iron), (route) => route.abort());
  await jacket(page, "Iron").click();
  await binderReady(page);
  expect(await chapterTitles(page)).toEqual(["Only in Iron"]);
  await expect(title(page)).toHaveText("Iron");
  // Made while it could not be loaded, and still there once it could.
  await addChapter(page, "Made meanwhile");
  await page.unrouteAll({ behavior: "ignoreErrors" });
  await serverChapterId(page, iron, "Made meanwhile");
  expect(await chapterTitles(page)).toEqual(["Only in Iron", "Made meanwhile"]);
});

test("a second project that cannot be loaded says so, shows nothing of the first, and opens by itself later", async ({
  page,
}) => {
  test.setTimeout(120_000);
  await registerNewUser(page);
  await createBook(page, "Salt");
  await addChapter(page, "Only in Salt");
  // Made elsewhere, so nothing of it is stored here: one that is opens from this device
  // (`open-offline.spec.ts`, and below).
  const iron = await madeElsewhere(page, "Iron", "Only in Iron");
  await page.goto("/");
  await jacket(page, "Salt").click();
  await binderReady(page);
  expect(await chapterTitles(page)).toEqual(["Only in Salt"]);
  await toDashboard(page);

  await page.route(of(iron), (route) => route.abort());
  await jacket(page, "Iron").click();
  await expect(page).toHaveURL(new RegExp(`/project/${iron}$`));
  await expect(page.locator("#plain-notice")).toContainText("could not be loaded", { timeout: 15_000 });
  await expect(page.locator("#plain-list")).toContainText("The chapters have not been loaded.");
  await expectNothingOfSalt(page);

  // The server answers again: no reload.
  await page.unrouteAll({ behavior: "ignoreErrors" });
  await binderReady(page);
  expect(await chapterTitles(page)).toEqual(["Only in Iron"]);
  await expect(title(page)).toHaveText("Iron");
});

test("a second project that is slow to load shows nothing of the first meanwhile, and says it is slow", async ({ page }) => {
  test.setTimeout(120_000);
  await registerNewUser(page);
  await createBook(page, "Salt");
  await addChapter(page, "Only in Salt");
  // Nothing of it stored here: one that is opens from this device meanwhile (below).
  const iron = await madeElsewhere(page, "Iron", "Only in Iron");
  await page.goto("/");
  await jacket(page, "Salt").click();
  await binderReady(page);
  await toDashboard(page);

  const release = await hold(page, of(iron));
  await jacket(page, "Iron").click();
  await expect(page.locator("#plain-list")).toContainText("Opening");
  await expectNothingOfSalt(page);
  await expect(page.locator("#plain-notice")).toContainText("Still opening", { timeout: 20_000 });
  await expectNothingOfSalt(page);
  await release();
  await binderReady(page);
  expect(await chapterTitles(page)).toEqual(["Only in Iron"]);
});

test("a second project that is slow to load, but stored here, opens from this device meanwhile", async ({ page }) => {
  test.setTimeout(120_000);
  const [, iron] = await twoProjects(page);
  // Not held in memory: only what the device stored.
  await page.reload();
  const release = await hold(page, of(iron));
  await jacket(page, "Iron").click();
  await binderReady(page);
  expect(await chapterTitles(page)).toEqual(["Only in Iron"]);
  await expect(page.locator(".book-workspace")).not.toContainText("Salt");
  await addChapter(page, "Made meanwhile");
  await release();
  await serverChapterId(page, iron, "Made meanwhile");
  expect(await chapterTitles(page)).toEqual(["Only in Iron", "Made meanwhile"]);
});

for (const [what, late] of [
  ["the server's answer", (id: string) => of(id)],
  ["the project document", (id: string) => new RegExp(`/api/books/${id}/sync/project:`)],
] as const) {
  test(`${what} for a project left before it opened changes nothing in the one open now`, async ({
    page: first,
    browser,
    baseURL,
  }) => {
    test.setTimeout(120_000);
    const creds = await registerNewUser(first);
    const salt = await createBook(first, "Salt");
    await importChapters(first, salt, [{ title: "Only in Salt", paragraphs: ["Salt."] }]);
    await toDashboard(first);
    const iron = await createBook(first, "Iron");
    await importChapters(first, iron, [{ title: "Only in Iron", paragraphs: ["Iron."] }]);

    const page = await otherDevice(browser, baseURL!, creds);
    const errors: string[] = [];
    page.on("pageerror", (e) => errors.push(String(e)));
    const release = await hold(page, late(salt));
    await jacket(page, "Salt").click();
    await expect(page.locator("#plain-list")).toBeVisible();
    await page.waitForTimeout(1000);
    await toDashboard(page);
    await jacket(page, "Iron").click();
    await binderReady(page);
    expect(await chapterTitles(page)).toEqual(["Only in Iron"]);

    await release();
    await page.waitForTimeout(2500);
    await expect(title(page)).toHaveText("Iron");
    expect(await chapterTitles(page)).toEqual(["Only in Iron"]);
    // It is still the one being edited, and what is written goes to it.
    await addChapter(page, "Written after");
    await serverChapterId(page, iron, "Written after");
    const other = (await (await page.request.get(`/api/books/${salt}/chapters`)).json()) as { title: string }[];
    expect(other.map((c) => c.title)).toEqual(["Only in Salt"]);
    expect(errors).toEqual([]);
  });
}

test("a project left and opened again offline is still there to write in", async ({ page }) => {
  test.setTimeout(120_000);
  const [salt] = await twoProjects(page);
  await jacket(page, "Salt").click();
  await binderReady(page);
  await page.route(/\/api\//, (route) => route.abort());
  await toDashboard(page);
  await jacket(page, "Salt").click();
  await binderReady(page);
  expect(await chapterTitles(page)).toEqual(["Only in Salt"]);
  await expect(title(page)).toHaveText("Salt");
  await addChapter(page, "Written offline");
  await expect.poll(() => unsentLabels(page)).toContain(`project:${salt}`);
  await page.unrouteAll({ behavior: "ignoreErrors" });
  await serverChapterId(page, salt, "Written offline");
});

test("a project document lost on the way is asked for again: the binder comes without a reload", async ({
  page: first,
  browser,
  baseURL,
}) => {
  test.setTimeout(120_000);
  const creds = await registerNewUser(first);
  const salt = await createBook(first, "Salt");
  await importChapters(first, salt, [{ title: "Only in Salt", paragraphs: ["Salt."] }]);

  const page = await otherDevice(browser, baseURL!, creds);
  const project = new RegExp(`/api/books/${salt}/sync/project:`);
  let asked = 0;
  await page.route(project, (route) => {
    asked += 1;
    return route.abort();
  });
  await jacket(page, "Salt").click();
  await expect(page.locator("#plain-notice")).toContainText("has not loaded on this device", { timeout: 20_000 });
  // Asked again by itself, and at once when the browser says it is back online.
  await expect.poll(() => asked, { timeout: 15_000 }).toBeGreaterThanOrEqual(2);
  await expect.poll(() => asked, { timeout: 15_000 }).toBeGreaterThanOrEqual(3);
  const before = asked;
  await page.evaluate(() => window.dispatchEvent(new Event("online")));
  await expect.poll(() => asked, { timeout: 1_500 }).toBe(before + 1);

  // Not from the dashboard: the page it was for is gone.
  await page.waitForTimeout(300);
  await toDashboard(page);
  const left = asked;
  await page.evaluate(() => window.dispatchEvent(new Event("online")));
  await page.waitForTimeout(1000);
  expect(asked).toBe(left);

  await jacket(page, "Salt").click();
  await expect(page.locator("#plain-notice")).toContainText("has not loaded on this device", { timeout: 20_000 });
  await page.unroute(project);
  await page.evaluate(() => window.dispatchEvent(new Event("online")));
  await binderReady(page);
  expect(await chapterTitles(page)).toEqual(["Only in Salt"]);
  await addChapter(page, "Written here");
  await serverChapterId(page, salt, "Written here");
});

test("a project that arrives late never replaces work another tab stored meanwhile", async ({
  page: first,
  browser,
  baseURL,
}) => {
  test.setTimeout(150_000);
  const creds = await registerNewUser(first);
  const salt = await createBook(first, "Salt");
  await importChapters(first, salt, [{ title: "Only in Salt", paragraphs: ["Salt."] }]);

  const page = await otherDevice(browser, baseURL!, creds);
  await page.route(/\/sync\//, (route) => route.abort());
  await jacket(page, "Salt").click();
  await expect(page.locator("#plain-notice")).toContainText("has not loaded on this device", { timeout: 20_000 });

  // Another tab of the same browser opens it, and writes a chapter it cannot send.
  const tab = await page.context().newPage();
  await tab.goto(`/project/${salt}`);
  await binderReady(tab);
  await tab.route(/\/sync\//, (route) => route.abort());
  await addChapter(tab, "Only on this device");
  await expect.poll(() => unsentLabels(tab)).toContain(`project:${salt}`);
  await tab.waitForTimeout(1000);
  await tab.close();

  // The first tab can reach the server again: it opens what this browser holds.
  await page.unrouteAll({ behavior: "ignoreErrors" });
  await page.evaluate(() => window.dispatchEvent(new Event("online")));
  await binderReady(page);
  expect(await chapterTitles(page)).toEqual(["Only in Salt", "Only on this device"]);
  await serverChapterId(page, salt, "Only on this device");
});

test("a browser that stores nothing for PlotWeb says so, and the project can be read", async ({
  page: first,
  browser,
  baseURL,
}) => {
  test.setTimeout(120_000);
  const creds = await registerNewUser(first);
  const salt = await createBook(first, "Salt");
  await importChapters(first, salt, [{ title: "Only in Salt", paragraphs: ["The first words."] }]);

  const context = await browser.newContext({ baseURL });
  await context.addInitScript(() => {
    IDBFactory.prototype.open = () => {
      throw new DOMException("The user denied permission to access the database.", "SecurityError");
    };
  });
  const page = await context.newPage();
  await login(page, creds.username, creds.password);
  await jacket(page, "Salt").click();
  await expect(page.locator("#plain-notice")).toContainText("is not letting PlotWeb store anything", { timeout: 8_000 });
  await page.waitForTimeout(11_000);
  await expect(page.locator("#plain-notice")).not.toContainText("Still opening");
  await page.locator("#plain-list .plain-row", { hasText: "Only in Salt" }).click();
  await expect(page.locator("#editor-main")).toContainText("The first words.", { timeout: 15_000 });
  await expect(page.locator(".binder-banner:visible", { hasText: "Read only" })).toBeVisible();
});
