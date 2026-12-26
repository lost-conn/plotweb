import { test, expect, Browser, BrowserContext, Page } from "@playwright/test";
import {
  addChapter,
  binderReady,
  chapterTitles,
  createBook,
  importChapters,
  openChapter,
  registerNewUser,
  returnChrome,
  serverChapterId,
  uniqueUser,
  unsentLabels,
} from "./helpers";
import { FLIPS, GIT } from "./switches";

/**
 * Opening with no server to ask (`plotweb-web/src/session.rs`): the app opens as the account
 * this device last knew to be signed in, from what the device stores, and what is written
 * goes once the server answers. Only when it does not answer: a refusal is a sign-out, and
 * nothing opens after one, whoever asked for it and whether or not the server heard.
 */

test.skip(FLIPS || GIT, "on the ordinary server: run `npm test`");
// One would fetch out of `page.route`'s sight. (It never answers for `/api/`.)
test.use({ serviceWorkers: "block" });

const API = /\/api\//;
const EDITOR = "#editor-main [data-pm-editor]";
const offline = (page: Page) => page.locator("#opened-offline");
const jacket = (page: Page, title: string) =>
  page.locator(".shelf .bk", { has: page.locator(".bk-meta-title", { hasText: title }) }).first();

/** The server stops answering this page: no connection, or a proxy with nothing behind it. */
const cut = (page: Page, how: "none" | "502" = "none") =>
  page.route(API, (route) =>
    how === "none" ? route.abort() : route.fulfill({ status: 502, contentType: "text/html", body: "<h1>Bad gateway</h1>" }),
  );

/** It answers again, and the browser says so. */
async function restore(page: Page) {
  await page.unrouteAll({ behavior: "ignoreErrors" });
  await page.evaluate(() => window.dispatchEvent(new Event("online")));
}

/** An account with a project "Salt": "One", opened here (so stored), and "Two", not on this device. */
async function salt(page: Page) {
  const user = await registerNewUser(page, uniqueUser("off"));
  const id = await createBook(page, "Salt");
  const [one, two] = await importChapters(page, id, [
    { title: "One", paragraphs: ["Salt is what the sea leaves."] },
    { title: "Two", paragraphs: ["Nobody opened this here."] },
  ]);
  // A project's texts are fetched a few seconds after it opens. This one had no time to come
  // (`offline-work.spec.ts` has one that did); `restore` lets it.
  await page.route(new RegExp(`/sync/chapter:${two}$`), (route) => route.abort());
  const synced = page.waitForResponse(
    (r) => r.url().endsWith(`/sync/chapter:${one}`) && r.request().method() === "POST" && r.ok(),
  );
  await openChapter(page, "One");
  await synced;
  await expect.poll(() => unsentLabels(page), { timeout: 20_000 }).toEqual([]);
  await page.waitForTimeout(500);
  return { user, id, one };
}

/** Type at the end of the text on screen. */
async function write(page: Page, words: string) {
  await page.locator(EDITOR).click();
  await page.keyboard.press("Control+End");
  await page.keyboard.type(words);
}

async function onServer(page: Page, book: string, chapter: string, words: string) {
  await expect
    .poll(
      async () => {
        const got = await (await page.request.get(`/api/books/${book}/chapters/${chapter}`)).json();
        return JSON.stringify(got.content ?? "").split(words).length - 1;
      },
      { timeout: 30_000, message: `the server's text holds "${words}" once` },
    )
    .toBe(1);
}

for (const how of ["none", "502"] as const) {
  test(`a reload with no server (${how}) opens the dashboard and a stored project, and what is typed goes when it answers`, async ({
    page,
  }) => {
    test.setTimeout(150_000);
    const errors: string[] = [];
    page.on("pageerror", (e) => errors.push(String(e)));
    const { user, id, one } = await salt(page);

    await cut(page, how);
    await page.goto("/");
    await expect(offline(page)).toBeVisible({ timeout: 15_000 });
    await expect(page).not.toHaveURL(/\/login/);
    await expect(page.getByText(user.username, { exact: false }).first()).toBeVisible();
    await expect(jacket(page, "Salt")).toBeVisible();
    // It does not know how many words: it does not say none.
    await expect(jacket(page, "Salt")).not.toContainText("0 words");

    await jacket(page, "Salt").click();
    await binderReady(page);
    expect(await chapterTitles(page)).toEqual(["One", "Two"]);
    await openChapter(page, "One");
    await expect(page.locator(EDITOR)).toContainText("Salt is what the sea leaves.");
    await write(page, "Written with no server. ");
    await expect(page.locator(".book-workspace")).toContainText("Saved on this device", { timeout: 15_000 });

    // And another start in between loses none of it.
    await page.reload();
    await expect(offline(page)).toBeVisible({ timeout: 15_000 });
    await binderReady(page);
    await openChapter(page, "One");
    await expect(page.locator(EDITOR)).toContainText("Written with no server.");
    await write(page, "Then some more. ");
    await expect(page.locator(EDITOR)).toContainText("Then some more.");

    // The server answers: no reload, nothing typed again.
    await restore(page);
    await expect(offline(page)).toHaveCount(0, { timeout: 20_000 });
    await onServer(page, id, one, "Written with no server.");
    await onServer(page, id, one, "Then some more.");
    await expect.poll(() => unsentLabels(page), { timeout: 20_000 }).toEqual([]);
    await expect(page.locator(EDITOR)).toContainText("Written with no server.");
    expect(errors).toEqual([]);
  });
}

test("a chapter made with no server is there, and reaches it later; one never opened here says so", async ({ page }) => {
  test.setTimeout(150_000);
  const { id } = await salt(page);
  await cut(page);
  await page.reload();
  await binderReady(page);
  await expect(offline(page)).toBeVisible();

  // Its text is not on this device: said, and never shown as a blank page to type on.
  await page.locator("#binder .btitle", { hasText: /^\s*Two\s*$/ }).click();
  await expect(page.locator(".text-unreadable:visible")).toContainText("on this device", { timeout: 15_000 });
  await expect(page.locator(EDITOR)).not.toBeVisible();

  await addChapter(page, "Three");
  await openChapter(page, "Three");
  await write(page, "Begun with no server.");

  await restore(page);
  const three = await serverChapterId(page, id, "Three");
  await onServer(page, id, three, "Begun with no server.");
  await returnChrome(page);
  // What could not be fetched opens by itself.
  await page.locator("#binder .btitle", { hasText: /^\s*Two\s*$/ }).click();
  await expect(page.locator(EDITOR)).toContainText("Nobody opened this here.", { timeout: 15_000 });
  await expect(page.locator(".text-unreadable:visible")).toHaveCount(0);
});

test("the text on screen that is not on this device opens by itself once the server answers", async ({ page }) => {
  test.setTimeout(120_000);
  await salt(page);
  await cut(page);
  await page.reload();
  await binderReady(page);
  await page.locator("#binder .btitle", { hasText: /^\s*Two\s*$/ }).click();
  await expect(page.locator(".text-unreadable:visible")).toContainText("on this device", { timeout: 15_000 });
  await restore(page);
  await expect(page.locator(EDITOR)).toContainText("Nobody opened this here.", { timeout: 20_000 });
});

test("signed out with no server, a reload stays signed out", async ({ page }) => {
  test.setTimeout(120_000);
  await salt(page);
  await cut(page);
  await page.goto("/");
  await expect(jacket(page, "Salt")).toBeVisible({ timeout: 15_000 });
  await page.locator(".dash-topbar-right .dash-logout").click();
  await expect(page).toHaveURL(/\/login/);
  for (let i = 0; i < 2; i++) {
    await page.goto("/");
    await expect(page).toHaveURL(/\/login/, { timeout: 15_000 });
    await expect(page.locator("body")).not.toContainText("Salt");
  }
  // Nor when it answers: the sign-out is sent first.
  await page.unrouteAll({ behavior: "ignoreErrors" });
  await page.goto("/");
  await expect(page).toHaveURL(/\/login/);
});

test("a refusal is a sign-out: the sign-in page, and nothing opens after it", async ({ page, context }) => {
  test.setTimeout(120_000);
  await salt(page);
  await context.clearCookies();
  await page.goto("/");
  await expect(page).toHaveURL(/\/login/);
  await cut(page);
  await page.goto("/");
  await expect(page).toHaveURL(/\/login/, { timeout: 15_000 });
  await expect(jacket(page, "Salt")).toHaveCount(0);
});

test("a session that ran out while writing offline: the work stays, and goes after signing in", async ({ page, context }) => {
  test.setTimeout(150_000);
  const { user, id, one } = await salt(page);
  await cut(page);
  await page.reload();
  await binderReady(page);
  await openChapter(page, "One");
  await write(page, "Before the end. ");
  await context.clearCookies();
  await restore(page);
  await expect(page.locator("#session-ended")).toBeVisible({ timeout: 20_000 });
  await expect(offline(page)).toHaveCount(0);
  // Still there, and still taking words.
  await write(page, "And after it. ");
  await expect(page.locator(EDITOR)).toContainText("And after it.");
  await page.waitForTimeout(500);
  expect(await unsentLabels(page)).toContain(`chapter:${one}`);

  await page.locator("#session-ended button").click();
  await expect(page).toHaveURL(/\/login/);
  await page.locator("input[placeholder='Your username']").fill(user.username);
  await page.locator("input[placeholder='Your password']").fill(user.password);
  await page.getByRole("button", { name: "Sign in" }).click();
  await expect(jacket(page, "Salt")).toBeVisible();
  await onServer(page, id, one, "Before the end.");
  await onServer(page, id, one, "And after it.");
});

test("another account signed in meanwhile: this tab opens as it, and shows nothing of the first", async ({
  page,
  browser,
  baseURL,
}) => {
  test.setTimeout(150_000);
  const { one } = await salt(page);
  const elsewhere = await browser.newContext({ baseURL });
  const bob = await registerNewUser(await elsewhere.newPage(), uniqueUser("bob"));
  await elsewhere.close();

  await cut(page);
  await page.reload();
  await binderReady(page);
  await openChapter(page, "One");
  await write(page, "Only mine. ");
  await page.waitForTimeout(500);
  // The browser's session becomes Bob's without any tab saying so.
  const r = await page.request.post("/api/auth/login", {
    data: { username: bob.username, password: bob.password, remember_me: false },
  });
  expect(r.ok()).toBeTruthy();
  await restore(page);
  await expect(page.getByText(bob.username, { exact: false }).first()).toBeVisible({ timeout: 20_000 });
  await expect(page.locator("body")).not.toContainText("Salt");
  // Kept for its owner, and not sent as Bob.
  expect(await unsentLabels(page)).toContain(`chapter:${one}`);
});

test("signed out in another tab, this one opens nothing without the server", async ({ page, context }) => {
  test.setTimeout(120_000);
  await salt(page);
  const other = await context.newPage();
  await other.goto("/");
  await expect(jacket(other, "Salt")).toBeVisible();
  await cut(page);
  await page.goto("/");
  await expect(jacket(page, "Salt")).toBeVisible({ timeout: 15_000 });
  await other.locator(".dash-topbar-right .dash-logout").click();
  await expect(other).toHaveURL(/\/login/);
  // At once, and after a reload.
  await expect(page).toHaveURL(/\/login/, { timeout: 15_000 });
  await page.goto("/");
  await expect(page).toHaveURL(/\/login/, { timeout: 15_000 });
  await expect(jacket(page, "Salt")).toHaveCount(0);
});

/** The browser closed and started again: a tab's own storage and session cookies are gone. */
async function restarted(browser: Browser, context: BrowserContext, baseURL: string): Promise<Page> {
  const state = await context.storageState({ indexedDB: true });
  state.cookies = state.cookies.filter((c) => c.expires !== -1);
  await context.close();
  const again = await browser.newContext({ baseURL, storageState: state, serviceWorkers: "block" });
  return again.newPage();
}

for (const remember of [true, false]) {
  test(`a browser started again with no server opens only a remembered sign-in (${remember ? "remembered" : "not"})`, async ({
    browser,
    baseURL,
  }) => {
    test.setTimeout(150_000);
    const context = await browser.newContext({ baseURL, serviceWorkers: "block" });
    const page = await context.newPage();
    const { user } = await salt(page);
    await page.goto("/");
    await page.locator(".dash-topbar-right .dash-logout").click();
    await expect(page).toHaveURL(/\/login/);
    if (remember) await page.getByText("Remember me").click();
    await signInHere(page, user);
    await expect(jacket(page, "Salt")).toBeVisible();
    // A reload in the same tab opens either way.
    await cut(page);
    await page.goto("/");
    await expect(jacket(page, "Salt")).toBeVisible({ timeout: 15_000 });

    const later = await restarted(browser, context, baseURL!);
    await cut(later);
    await later.goto("/");
    if (remember) {
      await expect(offline(later)).toBeVisible({ timeout: 15_000 });
      await expect(later.getByText(user.username, { exact: false }).first()).toBeVisible();
    } else {
      await expect(later).toHaveURL(/\/login/, { timeout: 15_000 });
    }
    await later.context().close();
  });
}

/** Sign in on the page the tab is on (no load, so what was ticked stays ticked). */
async function signInHere(page: Page, user: { username: string; password: string }) {
  await page.locator("input[placeholder='Your username']").fill(user.username);
  await page.locator("input[placeholder='Your password']").fill(user.password);
  await page.getByRole("button", { name: "Sign in" }).click();
}

test("pages and actions that need the server fail in plain words", async ({ page }) => {
  test.setTimeout(120_000);
  await salt(page);
  await cut(page, "502");
  await page.goto("/");
  await expect(jacket(page, "Salt")).toBeVisible({ timeout: 15_000 });
  await page.locator(".bk-new").click();
  await page.locator("input[placeholder='Project title']").fill("Iron");
  await page.locator(".rinch-modal__body:visible").getByRole("button", { name: "Create" }).click();
  await expect(page.locator(".dash-failed")).toContainText("“Iron” was not created.");
  await expect(page.locator(".dash-failed")).not.toContainText(/HTTP|<h1>|502/);
  await expect(jacket(page, "Iron")).toHaveCount(0);
});
