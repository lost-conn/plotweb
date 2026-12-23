import { test, expect, APIRequestContext, Browser, BrowserContext, Page, WebSocket, request } from "@playwright/test";
import {
  addChapter,
  createBook,
  forkOnce,
  importChapters,
  openChapter,
  registerNewUser,
  returnChrome,
  serverChapterId,
  typeInEditor,
  uniqueUser,
  unsentLabels,
} from "./helpers";
import { FLIPS, GIT } from "./switches";

/**
 * One browser tab, two accounts (P7d review round 2). Signing out, or in as someone else,
 * drops everything the tab kept in memory of the last account's projects
 * (`plotweb-web/src/account.rs`): the next account can neither see nor write in them, from
 * memory or by the Back button, online or not. What the last account left unsent stays
 * stored, and reaches its own book once its owner signs in again. Another tab of the browser
 * signing out or in as someone else counts too (round 3): the tab lets go, stores nothing
 * more for the last account, and says why.
 */

test.skip(FLIPS || GIT, "on the ordinary server: run `npm test`");

type Creds = { username: string; password: string };

const SALT_TEXT = "Salt is what the sea leaves.";

/** A's project "Salt", with one chapter the server holds, opened in the editor. */
async function aliceWrites(page: Page): Promise<{ alice: Creds; salt: string; chapter: string }> {
  const alice = await registerNewUser(page, uniqueUser("alice"));
  const salt = await createBook(page, "Salt");
  await importChapters(page, salt, [{ title: "Only in Salt", paragraphs: [SALT_TEXT] }]);
  const chapter = await serverChapterId(page, salt, "Only in Salt");
  await page.reload();
  await openChapter(page, "Only in Salt");
  await expect(page.locator("#editor-main")).toContainText(SALT_TEXT);
  return { alice, salt, chapter };
}

/** An account made elsewhere (another browser), not signed in here. */
async function someoneElse(browser: Browser, baseURL: string): Promise<Creds> {
  const context = await browser.newContext({ baseURL });
  const creds = await registerNewUser(await context.newPage(), uniqueUser("bob"));
  await context.close();
  return creds;
}

async function toDashboard(page: Page) {
  await returnChrome(page);
  await page.locator('.ws-tools .tool[data-tip="All projects"]').click();
  await expect(page.locator(".shelf .bk").first()).toBeVisible();
}

/** Sign out from the dashboard, in the app (no page load: the tab keeps its memory). */
async function signOut(page: Page) {
  await page.locator(".dash-topbar-right .dash-logout").click();
  await expect(page).toHaveURL(/\/login/);
}

/** Sign out from the project's own page: the tools rail's, there while two panes leave the
 *  binder no room. */
async function signOutFromProject(page: Page) {
  await returnChrome(page);
  await page.locator("#binder .brow-wrap.ms .brow").click({ modifiers: ["Shift"] });
  await expect(page.locator(".pane")).toHaveCount(2);
  await page.setViewportSize({ width: 1040, height: 800 });
  await page.locator('#tools-rail [aria-label="Sign out"]').click();
}

/** Sign in on the login page the tab is on, in the app. */
async function signInHere(page: Page, creds: Creds) {
  await page.locator("input[placeholder='Your username']").fill(creds.username);
  await page.locator("input[placeholder='Your password']").fill(creds.password);
  await page.getByRole("button", { name: "Sign in" }).click();
  await expect(page.getByText(creds.username, { exact: false }).first()).toBeVisible();
}

/** Register from the login page the tab is on, in the app. */
async function registerHere(page: Page): Promise<Creds> {
  const creds = { username: uniqueUser("bob"), password: "password123" };
  await page.getByRole("button", { name: "Don't have an account? Register" }).click();
  await page.locator("input[placeholder='Choose a username']").fill(creds.username);
  await page.locator("input[placeholder='your@email.com']").fill(`${creds.username}@example.com`);
  await page.locator("input[placeholder='Choose a password']").fill(creds.password);
  await page.locator("input[placeholder='Repeat your password']").fill(creds.password);
  await page.getByRole("button", { name: "Create account" }).click();
  await expect(page.getByText(creds.username, { exact: false }).first()).toBeVisible();
  return creds;
}

/** The browser's Back button, until the tab is on `url`. */
async function backTo(page: Page, url: RegExp) {
  for (let i = 0; i < 8 && !url.test(page.url()); i++) {
    await page.goBack({ waitUntil: "commit" });
  }
  await expect(page).toHaveURL(url);
}

/** Nothing of Salt is shown, and nothing can be written in it. */
async function nothingOfSalt(page: Page) {
  await expect(page.locator("#plain-notice")).toBeVisible({ timeout: 15_000 });
  // Long enough for anything still held in memory to have come back.
  await page.waitForTimeout(1500);
  await expect(page.locator("#binder")).toHaveCount(0);
  await expect(page.locator("body")).not.toContainText("Only in Salt");
  await expect(page.locator("body")).not.toContainText(SALT_TEXT);
  await expect(page.locator("#editor-main [data-pm-editor]")).not.toBeVisible();
}

/** A signed-in API session of its own (cookies apart from the tab's). */
async function apiAs(baseURL: string, creds: Creds): Promise<APIRequestContext> {
  const api = await request.newContext({ baseURL });
  const r = await api.post("/api/auth/login", {
    data: { username: creds.username, password: creds.password, remember_me: false },
  });
  expect(r.ok()).toBeTruthy();
  return api;
}

async function chapterOnServer(api: APIRequestContext, book: string, chapter: string): Promise<string> {
  const r = await api.get(`/api/books/${book}/chapters/${chapter}`);
  return JSON.stringify((await r.json()).content ?? "");
}

for (const how of ["registers", "signs in"] as const) {
  test(`another account that ${how} in the same tab cannot see or write in the last one's project, Back button or not`, async ({
    page,
    browser,
    baseURL,
  }) => {
    test.setTimeout(150_000);
    const errors: string[] = [];
    page.on("pageerror", (e) => errors.push(String(e)));
    const bob = how === "signs in" ? await someoneElse(browser, baseURL!) : null;
    const { alice, salt, chapter } = await aliceWrites(page);
    await toDashboard(page);
    await signOut(page);
    const signedIn = bob ? (await signInHere(page, bob), bob) : await registerHere(page);

    // The Back button, to Alice's project.
    await backTo(page, new RegExp(`/project/${salt}$`));
    await nothingOfSalt(page);
    await expect(page.locator("#plain-notice")).toContainText("cannot be opened");
    // Whatever is typed goes nowhere near Salt.
    await page.locator("body").click();
    await page.keyboard.type("Bob was here.");
    expect((await unsentLabels(page)).filter((l) => l.includes(chapter) || l.includes(salt))).toEqual([]);

    // Bob leaves, Alice comes back: her chapter is hers alone.
    await page.goto("/");
    await expect(page.getByText(signedIn.username, { exact: false }).first()).toBeVisible();
    await signOut(page);
    await signInHere(page, alice);
    await page.waitForTimeout(15_000);
    const api = await apiAs(baseURL!, alice);
    const text = await chapterOnServer(api, salt, chapter);
    expect(text).toContain(SALT_TEXT);
    expect(text).not.toContain("Bob was here");
    await api.dispose();
    expect(errors).toEqual([]);
  });
}

test("another account in the same tab, offline, cannot open the last one's project from memory", async ({
  page,
  browser,
  baseURL,
}) => {
  test.setTimeout(150_000);
  const bob = await someoneElse(browser, baseURL!);
  const { salt } = await aliceWrites(page);
  await toDashboard(page);
  await signOut(page);
  await signInHere(page, bob);

  // Offline: the server cannot say whose the project is. Nothing of it is in memory any
  // more, so the page has nothing of it to show.
  await page.route(/\/api\//, (route) => route.abort());
  await backTo(page, new RegExp(`/project/${salt}$`));
  await nothingOfSalt(page);
  await expect(page.locator("#plain-notice")).toContainText("could not be loaded");
  await page.unrouteAll({ behavior: "ignoreErrors" });
  await expect(page.locator("#plain-notice")).toContainText("cannot be opened", { timeout: 20_000 });
  await expect(page.locator("#binder")).toHaveCount(0);
});

test("a project deleted elsewhere and opened again in the same session shows that it cannot be opened", async ({
  page,
  baseURL,
}) => {
  test.setTimeout(120_000);
  const { alice, salt } = await aliceWrites(page);
  await toDashboard(page);
  const api = await apiAs(baseURL!, alice);
  expect((await api.delete(`/api/books/${salt}`)).ok()).toBeTruthy();
  await api.dispose();

  await backTo(page, new RegExp(`/project/${salt}$`));
  await nothingOfSalt(page);
  await expect(page.locator("#plain-notice")).toContainText("cannot be opened");
});

test("work left unsent at sign-out reaches its own book once its owner signs in again", async ({
  page,
  browser,
  baseURL,
}) => {
  test.setTimeout(180_000);
  const bob = await someoneElse(browser, baseURL!);
  const { alice, salt, chapter } = await aliceWrites(page);
  const late = "Written just before signing out.";

  // The chapter's text cannot reach the server: it is kept here, marked unsent.
  await page.route(new RegExp(`/sync/chapter:`), (route) => route.abort());
  await typeInEditor(page, late);
  await expect.poll(() => unsentLabels(page), { timeout: 15_000 }).toContain(`chapter:${chapter}`);
  await toDashboard(page);
  await signOut(page);
  await page.unrouteAll({ behavior: "ignoreErrors" });

  // Bob's session tries to deliver it (the server refuses: not his book), and nothing of
  // it reaches the server, or is lost.
  await signInHere(page, bob);
  await page.waitForTimeout(10_000);
  const api = await apiAs(baseURL!, alice);
  expect(await chapterOnServer(api, salt, chapter)).not.toContain(late);
  expect(await unsentLabels(page)).toContain(`chapter:${chapter}`);

  // Alice signs in again, on the dashboard alone: her words reach her book.
  await signOut(page);
  await signInHere(page, alice);
  await expect.poll(() => chapterOnServer(api, salt, chapter), { timeout: 45_000 }).toContain(late);
  await expect.poll(() => unsentLabels(page), { timeout: 30_000 }).not.toContain(`chapter:${chapter}`);
  await api.dispose();
});

test("a copy this device kept aside for one account is listed for that account only", async ({
  page,
  browser,
  baseURL,
}) => {
  test.setTimeout(150_000);
  const bob = await someoneElse(browser, baseURL!);
  // As `aliceWrites`, with "Twin" beside the chapter: it reads as the chapter does, with a
  // history of its own (what a fork serves).
  const alice = await registerNewUser(page, uniqueUser("alice"));
  const salt = await createBook(page, "Salt");
  const [chapter, twin] = await importChapters(page, salt, [
    { title: "Only in Salt", paragraphs: [SALT_TEXT] },
    { title: "Twin", paragraphs: [SALT_TEXT] },
  ]);
  // This chapter's exchanges only (not the twin's).
  const exchanges: number[] = [];
  page.on("response", (r) => {
    if (r.url().endsWith(`/sync/chapter:${chapter}`) && r.request().method() === "POST") exchanges.push(r.status());
  });
  await page.reload();
  await openChapter(page, "Only in Salt");
  await expect(page.locator("#editor-main")).toContainText(SALT_TEXT);
  // The chapter has synced from here once.
  await expect.poll(() => exchanges, { timeout: 30_000 }).toContain(200);
  // The server's copy forks from this device's once: the editor takes the server's copy
  // and keeps its own aside.
  const refused = await forkOnce(page, salt, chapter, twin);
  await typeInEditor(page, " Only on this device.");
  await expect.poll(refused, { timeout: 30_000 }).toBe(1);
  const banner = page.getByText("never reached the server");
  await expect(banner).toBeVisible({ timeout: 10_000 });
  await page.unrouteAll({ behavior: "ignoreErrors" });

  await toDashboard(page);
  await signOut(page);
  await expect(banner).toHaveCount(0);
  await signInHere(page, bob);
  await page.waitForTimeout(1500);
  await expect(banner).toHaveCount(0);
  // Not after a reload either.
  await page.goto("/");
  await expect(page.getByText(bob.username, { exact: false }).first()).toBeVisible();
  await page.waitForTimeout(1500);
  await expect(banner).toHaveCount(0);

  // Alice's own, kept for her.
  await signOut(page);
  await signInHere(page, alice);
  await expect(banner).toBeVisible({ timeout: 10_000 });
  await page.getByRole("button", { name: /View chapter/ }).click();
  await expect(page.getByText(/Only on this device\./).last()).toBeVisible();
});

for (const asleep of [false, true]) {
  test(`another tab of the browser signing in as someone else takes this tab's project away${asleep ? ", this tab asleep meanwhile" : ""}`, async ({
    page,
    context,
    browser,
    baseURL,
  }) => {
    test.setTimeout(180_000);
    const bob = await someoneElse(browser, baseURL!);
    const { alice, salt, chapter } = await aliceWrites(page);
    const before = "Typed before the other tab.";
    const after = "Typed after the other tab.";

    // Alice's words cannot reach the server yet: kept here, marked unsent.
    await page.route(/\/sync\/chapter:/, (route) => route.abort());
    await typeInEditor(page, ` ${before}`);
    await expect.poll(() => unsentLabels(page), { timeout: 15_000 }).toContain(`chapter:${chapter}`);

    // Another tab of the same browser: Alice signs out there, and Bob signs in.
    const other = await context.newPage();
    await other.goto("/");
    await expect(other.locator(".shelf .bk").first()).toBeVisible();
    const cdp = asleep ? await context.newCDPSession(page) : null;
    if (cdp) await cdp.send("Page.setWebLifecycleState", { state: "frozen" });
    await signOut(other);
    await signInHere(other, bob);
    if (cdp) await cdp.send("Page.setWebLifecycleState", { state: "active" });
    await page.bringToFront();

    // The first tab lets go of Salt, and says why.
    await expect(page.locator("#signed-elsewhere")).toBeVisible({ timeout: 10_000 });
    await expect(page).toHaveURL(/\/login/);
    await expect(page.locator("#editor-main [data-pm-editor]")).toHaveCount(0);
    await expect(page.locator("body")).not.toContainText(SALT_TEXT);
    // What is typed there now goes nowhere.
    await page.locator("body").click();
    await page.keyboard.type(after);
    await page.unrouteAll({ behavior: "ignoreErrors" });
    await page.waitForTimeout(5_000);

    // Under Bob's session nothing of it reaches either account's books, and Alice's work
    // is still kept.
    const api = await apiAs(baseURL!, alice);
    const text = await chapterOnServer(api, salt, chapter);
    expect(text).not.toContain(before);
    expect(text).not.toContain(after);
    const bobApi = await apiAs(baseURL!, bob);
    expect(await (await bobApi.get("/api/books")).json()).toEqual([]);
    await bobApi.dispose();
    expect(await unsentLabels(other)).toContain(`chapter:${chapter}`);

    // Alice signs in again: what she typed before reaches her book, and nothing after.
    await signOut(other);
    await signInHere(other, alice);
    await expect.poll(() => chapterOnServer(api, salt, chapter), { timeout: 45_000 }).toContain(before);
    expect(await chapterOnServer(api, salt, chapter)).not.toContain(after);
    await api.dispose();
  });
}

/** The status `GET /api/auth/me` answers with the browser's session cookie. */
async function sessionStatus(page: Page): Promise<number> {
  return (await page.request.get("/api/auth/me")).status();
}

test("a sign-out the server does not hear is not pretended: a reload does not sign back in, and it is sent once online", async ({
  page,
  context,
}) => {
  test.setTimeout(90_000);
  await registerNewUser(page, uniqueUser("alice"));

  // The server cannot be reached: the tab signs out, and says the session is still open.
  await page.route(/\/api\/auth\/logout/, (route) => route.abort());
  await signOut(page);
  expect(await sessionStatus(page)).toBe(200);

  // A reload does not sign the account back in from that session.
  await page.reload();
  await expect(page.locator("input[placeholder='Your username']")).toBeVisible({ timeout: 15_000 });
  await page.waitForTimeout(3000);
  await expect(page).toHaveURL(/\/login/);
  await expect(page.locator(".dash-topbar-right")).toHaveCount(0);
  await expect(page.locator("#logout-unconfirmed")).toBeVisible();

  // Back online: the sign-out is sent, and the session ends.
  await page.unrouteAll({ behavior: "ignoreErrors" });
  await context.setOffline(true);
  await context.setOffline(false);
  await expect.poll(() => sessionStatus(page), { timeout: 15_000 }).toBe(401);
  await expect(page.locator("#logout-unconfirmed")).toHaveCount(0);
});

test("after a sign-out the server did not hear, Back opens neither the project nor the dashboard, and nothing is fetched for them", async ({
  page,
}) => {
  test.setTimeout(120_000);
  const { salt } = await aliceWrites(page);
  await toDashboard(page);
  await page.locator(".shelf .bk").first().click();
  await expect(page).toHaveURL(new RegExp(`/project/${salt}`));
  await expect(page.locator("#binder")).toBeVisible();

  // Signed out from the project page; the server never hears it (its session stays open).
  await page.route(/\/api\/auth\/logout/, (route) => route.abort());
  await signOutFromProject(page);
  await expect(page).toHaveURL(/\/login/);
  expect(await sessionStatus(page)).toBe(200);
  const fetched: string[] = [];
  page.on("request", (r) => {
    if (r.url().includes("/api/books")) fetched.push(r.url());
  });

  const stillSignedOut = async () => {
    await expect(page.locator("input[placeholder='Your username']")).toBeVisible({ timeout: 15_000 });
    // Long enough for a page and its fetches to have come back.
    await page.waitForTimeout(2000);
    await expect(page).toHaveURL(/\/login/);
    await expect(page.locator("#binder")).toHaveCount(0);
    await expect(page.locator(".shelf .bk")).toHaveCount(0);
    await expect(page.locator("body")).not.toContainText("Only in Salt");
  };
  // Back to the project, then to the dashboard.
  await page.goBack({ waitUntil: "commit" });
  await stillSignedOut();
  await page.goBack({ waitUntil: "commit" });
  await stillSignedOut();
  expect(fetched).toEqual([]);
});

test("a sign-out the server did not hear is sent again without the browser going offline and back", async ({ page }) => {
  test.setTimeout(60_000);
  await registerNewUser(page, uniqueUser("alice"));

  // The first one is lost (a proxy's 502, a server restarting): no `online` event follows.
  let sent = 0;
  await page.route(/\/api\/auth\/logout/, (route) => (++sent === 1 ? route.abort() : route.continue()));
  await signOut(page);
  await expect(page.locator("#logout-unconfirmed")).toBeVisible();

  await expect.poll(() => sessionStatus(page), { timeout: 20_000 }).toBe(401);
  await expect(page.locator("#logout-unconfirmed")).toHaveCount(0);
});

test("a second click on sign out sends no second sign-out, so the notice always tells the truth", async ({ page }) => {
  test.setTimeout(60_000);
  await registerNewUser(page, uniqueUser("alice"));

  // The first sign-out takes a while and then fails; the author clicks again meanwhile.
  let sent = 0;
  let sentByFirstAnswer = 0;
  await page.route(/\/api\/auth\/logout/, async (route) => {
    sent++;
    if (sent === 1) {
      await new Promise((resolve) => setTimeout(resolve, 1500));
      sentByFirstAnswer = sent;
      await route.abort();
    } else {
      await route.continue();
    }
  });
  const button = page.locator(".dash-topbar-right .dash-logout");
  await button.click();
  await button.click();
  await expect(page).toHaveURL(/\/login/);
  // By the time the first one is answered, it is the only one that was sent.
  await expect.poll(() => sentByFirstAnswer, { timeout: 10_000 }).toBeGreaterThan(0);
  expect(sentByFirstAnswer).toBe(1);

  // Whatever happens next, the notice says the session is open exactly while it is.
  const banner = page.locator("#logout-unconfirmed");
  await expect
    .poll(async () => ((await sessionStatus(page)) === 401) === ((await banner.count()) === 0), { timeout: 15_000 })
    .toBe(true);
});

/**
 * The first sign-out never reaches the server; the one sent again does (Alice's session
 * ends there) but its answer, which removes the session cookie, is slow. Returns once that
 * one is on its way.
 */
async function lateSignOut(routes: Page | BrowserContext, holdMs: number): Promise<() => number> {
  let sent = 0;
  await routes.route(/\/api\/auth\/logout/, async (route) => {
    const n = ++sent;
    if (n === 1) return route.abort();
    if (n === 2) {
      const response = await route.fetch();
      await new Promise((resolve) => setTimeout(resolve, holdMs));
      return route.fulfill({ response });
    }
    return route.continue();
  });
  return () => sent;
}

/** Sign in on the login page `page` is on, in the app, and wait until it is through. */
async function signInPatiently(page: Page, creds: Creds) {
  await page.locator("input[placeholder='Your username']").fill(creds.username);
  await page.locator("input[placeholder='Your password']").fill(creds.password);
  await page.getByRole("button", { name: "Sign in" }).click();
  await expect(page.getByText(creds.username, { exact: false }).first()).toBeVisible({ timeout: 20_000 });
}

test("a sign-out answered after the next sign-in does not sign the new account out", async ({ page, browser, baseURL }) => {
  test.setTimeout(90_000);
  const bob = await someoneElse(browser, baseURL!);
  await registerNewUser(page, uniqueUser("alice"));
  const sent = await lateSignOut(page, 4000);
  await signOut(page);
  // Sent again on its own; Bob signs in while its answer is on the way.
  await expect.poll(sent, { timeout: 15_000 }).toBe(2);
  await signInPatiently(page, bob);

  // Still Bob, after the late answer and a reload.
  await page.waitForTimeout(5000);
  expect(await sessionStatus(page)).toBe(200);
  await page.reload();
  await expect(page.getByText(bob.username, { exact: false }).first()).toBeVisible({ timeout: 15_000 });
  await expect(page).not.toHaveURL(/\/login/);
});

test("a sign-out on the wire in another tab does not sign out the account that signs in here", async ({
  page,
  context,
  browser,
  baseURL,
}) => {
  test.setTimeout(90_000);
  const bob = await someoneElse(browser, baseURL!);
  await registerNewUser(page, uniqueUser("alice"));
  const sent = await lateSignOut(context, 10_000);
  await signOut(page);
  await expect.poll(sent, { timeout: 15_000 }).toBe(2);

  // Bob signs in in another tab while the first tab's sign-out is answered late.
  const other = await context.newPage();
  await other.goto("/login");
  await signInPatiently(other, bob);

  await page.waitForTimeout(11_000);
  expect(await sessionStatus(other)).toBe(200);
  await other.reload();
  await expect(other.getByText(bob.username, { exact: false }).first()).toBeVisible({ timeout: 15_000 });
  await expect(other).not.toHaveURL(/\/login/);
});

test("a sign-in that fails does not stop a sign-out still owed from being sent again", async ({ page, browser, baseURL }) => {
  test.setTimeout(90_000);
  const bob = await someoneElse(browser, baseURL!);
  await registerNewUser(page, uniqueUser("alice"));

  // The server's proxy fails every sign-out, and then Bob's sign-in too.
  const failing = (route: import("@playwright/test").Route) =>
    route.fulfill({ status: 502, contentType: "application/json", body: '{"error":"bad gateway"}' });
  await page.route(/\/api\/auth\/logout/, failing);
  await signOut(page);
  await expect(page.locator("#logout-unconfirmed")).toBeVisible();
  await page.route(/\/api\/auth\/login/, failing);
  await page.locator("input[placeholder='Your username']").fill(bob.username);
  await page.locator("input[placeholder='Your password']").fill(bob.password);
  await page.getByRole("button", { name: "Sign in" }).click();
  await expect(page.getByText("bad gateway").first()).toBeVisible({ timeout: 15_000 });

  // The proxy recovers: Alice's sign-out is sent again on its own, and her session ends.
  await page.unrouteAll({ behavior: "ignoreErrors" });
  await expect.poll(() => sessionStatus(page), { timeout: 30_000 }).toBe(401);
  await expect(page.locator("#logout-unconfirmed")).toHaveCount(0);
});

test("marks left by tabs long gone, or dated ahead of the clock, neither hold a sign-in nor stay", async ({
  page,
  browser,
  baseURL,
}) => {
  test.setTimeout(60_000);
  const bob = await someoneElse(browser, baseURL!);
  await page.goto("/login");
  await expect(page.locator("input[placeholder='Your username']")).toBeVisible();
  // Another tab's sign-out on the wire, left by a tab closed long ago, and one dated an
  // hour ahead (the clock was set back since).
  const left = ["plotweb_logout_sending/gone", "plotweb_logout_sending/ahead"];
  await page.evaluate((keys) => {
    const now = Date.now();
    localStorage.setItem(keys[0], String(now - 60_000));
    localStorage.setItem(keys[1], String(now + 3_600_000));
  }, left);

  await page.locator("input[placeholder='Your username']").fill(bob.username);
  await page.locator("input[placeholder='Your password']").fill(bob.password);
  await page.getByRole("button", { name: "Sign in" }).click();
  // Not held: signed in at once, and the marks read on the way are gone.
  await expect(page).not.toHaveURL(/\/login/, { timeout: 5_000 });
  await expect(page.locator(".dash-topbar-right")).toBeVisible({ timeout: 5_000 });
  expect(await page.evaluate((keys) => keys.filter((k) => localStorage.getItem(k) !== null), left)).toEqual([]);
});

test("a sign-in waiting on the last sign-out says so, and waits no longer than its limit", async ({
  page,
  browser,
  baseURL,
}) => {
  test.setTimeout(90_000);
  const bob = await someoneElse(browser, baseURL!);
  await registerNewUser(page, uniqueUser("alice"));
  // The sign-out sent again hangs (its answer would come only after the limit).
  const sent = await lateSignOut(page, 40_000);
  await signOut(page);
  await expect.poll(sent, { timeout: 15_000 }).toBe(2);

  await page.locator("input[placeholder='Your username']").fill(bob.username);
  await page.locator("input[placeholder='Your password']").fill(bob.password);
  await page.getByRole("button", { name: "Sign in" }).click();
  await expect(page.locator("#finishing-sign-out")).toBeVisible();
  await expect(page.locator("#finishing-sign-out button")).toBeDisabled();
  await expect(page.getByText(bob.username, { exact: false }).first()).toBeVisible({ timeout: 25_000 });
  await expect(page.locator("#finishing-sign-out")).toHaveCount(0);
});

test("a request made before a sign-in and answered after it does not sign the new account out", async ({
  page,
  browser,
  baseURL,
}) => {
  test.setTimeout(60_000);
  const bob = await someoneElse(browser, baseURL!);
  await registerNewUser(page, uniqueUser("alice"));

  // A request of Alice's (another tab's, say), sent with her session cookie, reaches the
  // server only after Bob has signed in over her session in this browser; its answer is
  // then the page's.
  const alices = (await page.context().cookies()).find((c) => c.name === "id")!.value;
  let release!: () => void;
  const gate = new Promise<void>((resolve) => (release = resolve));
  let reached!: () => void;
  const held = new Promise<void>((resolve) => (reached = resolve));
  await page.route(/\/api\/stale-probe/, async (route) => {
    reached();
    await gate;
    const response = await route.fetch({
      url: route.request().url().replace("/api/stale-probe", "/api/books"),
      headers: { ...route.request().headers(), cookie: `id=${alices}` },
    });
    await route.fulfill({ response });
  });
  const answered = page.evaluate(() => fetch("/api/stale-probe").then((r) => r.status));
  await held;
  const login = await page.request.post("/api/auth/login", {
    data: { username: bob.username, password: bob.password, remember_me: true },
  });
  expect(login.ok()).toBeTruthy();
  expect(await sessionStatus(page)).toBe(200);

  release();
  // Answered as Alice's, whose session is no more.
  expect(await answered).toBe(401);
  // Bob is still signed in.
  expect(await sessionStatus(page)).toBe(200);
});

test("the last account's custom spellcheck words are neither spared in nor sent to the next one's", async ({
  page,
  browser,
  baseURL,
}) => {
  test.setTimeout(150_000);
  const bob = await someoneElse(browser, baseURL!);
  const alice = await registerNewUser(page, uniqueUser("alice"));
  expect((await page.request.put("/api/me/dictionary", { data: { words: ["recieved"] } })).ok()).toBeTruthy();
  // Alice's words are loaded into the tab.
  const loaded = page.waitForResponse((r) => r.url().endsWith("/api/me/dictionary") && r.request().method() === "GET");
  await page.reload();
  await loaded;
  await expect(page.getByText(alice.username, { exact: false }).first()).toBeVisible();

  // Bob, in the same tab, writes Alice's word: it is a misspelling for him, even before
  // (here: without) his own list arriving from the server.
  await signOut(page);
  // His own list never arrives at sign-in (the one asked for when he adds a word does).
  let gets = 0;
  await page.route(/\/api\/me\/dictionary/, (route) =>
    route.request().method() === "GET" && ++gets === 1 ? route.abort() : route.continue(),
  );
  await signInHere(page, bob);
  await createBook(page, "Bob's");
  await addChapter(page, "One");
  await openChapter(page, "One");
  await typeInEditor(page, "She recieved the letter adn waited ");
  const squiggle = (word: string) =>
    page.locator("#editor-main [data-pm-deco].pm-spell-error").filter({ hasText: word });
  await expect(squiggle("adn")).toBeVisible({ timeout: 25_000 });
  await expect(squiggle("recieved")).toBeVisible();

  // The word he adds goes to his list alone, and Alice's is untouched.
  await squiggle("adn").click({ button: "right" });
  await page.locator(".spell-menu").getByText("Add to dictionary").click();
  await expect
    .poll(async () => ((await (await page.request.get("/api/me/dictionary")).json()) as { words: string[] }).words)
    .toEqual(["adn"]);
  const api = await apiAs(baseURL!, alice);
  expect(((await (await api.get("/api/me/dictionary")).json()) as { words: string[] }).words).toEqual(["recieved"]);
  await api.dispose();
});

test("a word added before the account's own list has arrived joins that list, and stays", async ({
  page,
  browser,
  baseURL,
}) => {
  test.setTimeout(150_000);
  // Bob's list already holds a word, added on another device.
  const bob = await someoneElse(browser, baseURL!);
  const api = await apiAs(baseURL!, bob);
  expect((await api.put("/api/me/dictionary", { data: { words: ["zorbel"] } })).ok()).toBeTruthy();
  const serverWords = async () => ((await (await api.get("/api/me/dictionary")).json()) as { words: string[] }).words;

  // Here, his list is slow to arrive: it is held until he has added a word.
  let release!: () => void;
  const held = new Promise<void>((resolve) => (release = resolve));
  await page.route(/\/api\/me\/dictionary/, async (route) => {
    if (route.request().method() === "GET") await held;
    await route.continue();
  });
  await page.goto("/login");
  await signInHere(page, bob);
  await createBook(page, "Bob's");
  await addChapter(page, "One");
  await openChapter(page, "One");
  await typeInEditor(page, "The zorbel and the adn ");
  const squiggle = (word: string) =>
    page.locator("#editor-main [data-pm-deco].pm-spell-error").filter({ hasText: word });
  await expect(squiggle("adn")).toBeVisible({ timeout: 25_000 });
  await squiggle("adn").click({ button: "right" });
  await page.locator(".spell-menu").getByText("Add to dictionary").click();
  await expect(squiggle("adn")).toHaveCount(0);

  // Nothing has replaced his list with this device's alone.
  await page.waitForTimeout(1500);
  expect(await serverWords()).toEqual(["zorbel"]);

  // Once it arrives, both are his, on the server and here.
  release();
  await expect.poll(serverWords, { timeout: 15_000 }).toEqual(["adn", "zorbel"]);
  await page.waitForTimeout(1500);
  await expect(squiggle("adn")).toHaveCount(0);
  await expect(squiggle("zorbel")).toHaveCount(0);
  await api.dispose();
});

test("a project page's feedback socket is closed when the page is left and at sign-out, and not reconnected", async ({
  page,
}) => {
  test.setTimeout(120_000);
  const sockets: WebSocket[] = [];
  page.on("websocket", (ws) => {
    if (ws.url().includes("/feedback/ws")) sockets.push(ws);
  });
  const open = () => sockets.filter((ws) => !ws.isClosed()).length;
  await aliceWrites(page);
  await expect.poll(open).toBe(1);

  // Left for the dashboard (in the app): closed.
  await toDashboard(page);
  await expect.poll(open, { timeout: 10_000 }).toBe(0);

  // Opened again: one socket, not two.
  await page.locator(".shelf .bk").first().click();
  await expect(page).toHaveURL(/\/project\//);
  await expect.poll(open).toBe(1);

  // Signed out from the project page: closed, and nothing reconnects.
  await signOutFromProject(page);
  await expect(page).toHaveURL(/\/login/);
  await expect.poll(open, { timeout: 10_000 }).toBe(0);
  const made = sockets.length;
  await page.waitForTimeout(4000);
  expect(sockets.length).toBe(made);
  expect(open()).toBe(0);
});
