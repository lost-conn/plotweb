import { test, expect, Browser, Page } from "@playwright/test";
import { createBook, registerNewUser } from "./helpers";

/**
 * The account's own book list (`user:{id}`, `plotweb-web/src/local_user.rs`).
 *
 * Two things it got wrong in production (2026-12-12), neither of them about a book's
 * contents: a browser signing in for the first time said it "kept a copy of work that
 * never reached the server", and a book deleted long ago still had a card.
 *
 *     cd e2e && npm run test:cutover      # the list syncs only on a cut-over server
 */

const CUTOVER = !!process.env.PLOTWEB_E2E_CUTOVER;

const banner = (page: Page) => page.getByText("never reached the server");
const card = (page: Page, title: string) =>
  page.locator(".shelf .bk .bk-meta-title", { hasText: title });

/** A signed-out browser with nothing stored: a device never used before. `sync` sets the
 * device's override; unset is what every author has. */
async function newDevice(browser: Browser, sync?: "0"): Promise<Page> {
  const context = await browser.newContext();
  const page = await context.newPage();
  if (sync) {
    await page.goto("/login");
    await page.evaluate((v) => window.localStorage.setItem("plotweb_sync", v), sync);
  }
  return page;
}

async function signIn(page: Page, username: string, password: string) {
  await page.goto("/login");
  await page.locator("input[placeholder='Your username']").waitFor();
  await page.locator("input[placeholder='Your username']").fill(username);
  await page.locator("input[placeholder='Your password']").fill(password);
  await page.getByRole("button", { name: "Sign in" }).click();
  await expect(page).toHaveURL(/\/$/, { timeout: 15_000 });
}

async function createSecondBook(page: Page, title: string) {
  await page.goto("/");
  await page.locator(".bk-new").click();
  await page.locator("input[placeholder='Project title']").fill(title);
  await page.locator(".rinch-modal__body:visible").getByRole("button", { name: "Create" }).click();
  await expect(card(page, title)).toBeVisible();
}

/** Wait until the server's copy of the list names `title`. */
async function serverListNames(page: Page, title: string) {
  await expect
    .poll(
      async () => {
        const res = await page.request.get("/api/sync/user");
        return res.status() === 200 && (await res.body()).includes(title);
      },
      { timeout: 30_000 },
    )
    .toBe(true);
}

/** An account with a live book, and one deleted behind its list's back: the list on this
 * device (and on the server, when it syncs) still names it. */
async function accountWithDeletedBook(page: Page) {
  const { username, password } = await registerNewUser(page);
  const live = await createBook(page, "Live Book");
  await createSecondBook(page, "Dead Book");
  await page.reload();
  await expect(card(page, "Dead Book")).toBeVisible();
  if (CUTOVER) await serverListNames(page, "Dead Book");

  const books = await (await page.request.get("/api/books")).json();
  const dead = books.find((b: { title: string }) => b.title === "Dead Book").id;
  expect((await page.request.delete(`/api/books/${dead}`)).ok()).toBeTruthy();
  return { username, password, live, dead };
}

/** This device's stored documents, by key. */
async function storedKeys(page: Page): Promise<string[]> {
  return page.evaluate(
    () =>
      new Promise<string[]>((resolve, reject) => {
        const open = indexedDB.open("plotweb");
        open.onerror = () => reject(open.error);
        open.onsuccess = () => {
          const keys = open.result.transaction("docs").objectStore("docs").getAllKeys();
          keys.onsuccess = () => {
            open.result.close();
            resolve((keys.result as string[]).map(String));
          };
          keys.onerror = () => reject(keys.error);
        };
      }),
  );
}

const rescues = async (page: Page) =>
  (await storedKeys(page)).filter((k) => k.startsWith("_rescue/user:"));

/** Keep this device's current list as a rescued copy, as builds before the fix did with
 * every list the server's replaced: the value stored under the key matching `from`, put
 * under `to`. */
async function keepListAs(page: Page, from: RegExp, to: string) {
  const source = (await storedKeys(page)).find((k) => from.test(k));
  expect(source, `a stored key like ${from}`).toBeTruthy();
  await page.evaluate(
    ([source, to]) =>
      new Promise<void>((resolve, reject) => {
        const open = indexedDB.open("plotweb");
        open.onerror = () => reject(open.error);
        open.onsuccess = () => {
          const tx = open.result.transaction("docs", "readwrite");
          const docs = tx.objectStore("docs");
          const get = docs.get(source);
          get.onsuccess = () => docs.put(get.result, to);
          tx.oncomplete = () => {
            open.result.close();
            resolve();
          };
          tx.onerror = () => reject(tx.error);
        };
      }),
    [source!, to],
  );
}

test("a first sign-in on an empty browser takes the server's list and announces nothing", async ({
  page,
  browser,
}) => {
  test.skip(!CUTOVER, "the list syncs only on a cut-over server");
  test.setTimeout(120_000);
  const { username, password } = await accountWithDeletedBook(page);

  const b = await newDevice(browser);
  const refused: string[] = [];
  b.on("response", (r) => {
    if (r.url().endsWith("/api/sync/user") && r.status() === 409) refused.push(r.url());
  });
  // Its first exchange with the server, good or bad, is what the old build tripped on.
  const synced = b.waitForResponse(
    (r) => r.url().endsWith("/api/sync/user") && r.request().method() === "POST",
  );
  await signIn(b, username, password);
  await expect(card(b, "Live Book")).toBeVisible();
  await synced;
  await b.waitForTimeout(2_000);
  expect(refused, "the list is the server's, so the server never refuses it").toEqual([]);
  await expect(banner(b)).toHaveCount(0);
  await expect(card(b, "Dead Book")).toHaveCount(0);
  expect(await rescues(b)).toEqual([]);

  // The banner is built from what is stored, so it would show (again) after a reload.
  await b.reload();
  await expect(card(b, "Live Book")).toBeVisible();
  await b.waitForTimeout(1_000);
  await expect(banner(b)).toHaveCount(0);
  await expect(card(b, "Dead Book")).toHaveCount(0);
  await b.context().close();
});

test("a list built from REST gives way to the server's without a banner", async ({
  page,
  browser,
}) => {
  test.skip(!CUTOVER, "the list syncs only on a cut-over server");
  test.setTimeout(120_000);
  const { username, password } = await accountWithDeletedBook(page);

  // Sync off, so this device builds its own list: what every first sign-in used to do,
  // and what one still does when the server's copy cannot be fetched.
  const b = await newDevice(browser, "0");
  await signIn(b, username, password);
  await expect(card(b, "Live Book")).toBeVisible();
  await expect
    .poll(async () => (await storedKeys(b)).some((k) => /^user:.*\/manifest$/.test(k)))
    .toBe(true);

  await b.evaluate(() => window.localStorage.removeItem("plotweb_sync"));
  const refused = b.waitForResponse(
    (r) => r.url().endsWith("/api/sync/user") && r.status() === 409,
  );
  await b.reload();
  await refused;
  await b.waitForResponse((r) => r.url().endsWith("/api/sync/user") && r.status() === 200);
  await b.waitForTimeout(1_000);
  expect(await rescues(b)).toEqual([]);
  await b.reload();
  await expect(card(b, "Live Book")).toBeVisible();
  await b.waitForTimeout(1_000);
  await expect(banner(b)).toHaveCount(0);
  await b.context().close();
});

test("a deleted book's card goes, and comes back only if the server cannot say", async ({
  page,
}) => {
  await accountWithDeletedBook(page);

  // No answer is not "deleted": the entry is shown, as it would be offline.
  await page.route("**/api/books/missing", (route) => route.abort());
  await page.reload();
  await expect(card(page, "Dead Book")).toBeVisible();

  await page.unroute("**/api/books/missing");
  const asked = page.waitForResponse((r) => r.url().endsWith("/api/books/missing"));
  await page.reload();
  expect((await asked).status()).toBe(200);
  await expect(card(page, "Live Book")).toBeVisible();
  await page.waitForTimeout(500);
  await expect(card(page, "Dead Book")).toHaveCount(0);
});

test("a kept copy of the list is dropped unless it names a book the server does not have", async ({
  page,
}) => {
  test.setTimeout(60_000);
  await registerNewUser(page);
  await createBook(page, "Live Book");
  await createSecondBook(page, "Second Book");
  await page.reload();
  await expect(card(page, "Second Book")).toBeVisible();
  const me = await (await page.request.get("/api/auth/me")).json();
  const id = me.id ?? me.user.id;
  const slot = (n: number) => `_rescue/user:${id}/r000${n}/snapshot`;

  // A false one, as a device may already hold: it says nothing the list does not.
  // (The spare key is only this test's way to bring the same bytes back later.)
  const live = new RegExp(`^user:${id}/g\\d+/snapshot$`);
  await keepListAs(page, live, "_e2e/spare");
  await keepListAs(page, live, slot(1));
  await page.reload();
  await expect(card(page, "Second Book")).toBeVisible();
  await expect.poll(() => rescues(page)).toEqual([]);
  await expect(banner(page)).toHaveCount(0);

  // The same copy once the server has no "Second Book": it may be the only trace of it.
  const second = page.locator(".shelf .bk", { has: card(page, "Second Book") });
  const books = await (await page.request.get("/api/books")).json();
  const gone = books.find((b: { title: string }) => b.title === "Second Book").id;
  expect((await page.request.delete(`/api/books/${gone}`)).ok()).toBeTruthy();
  await page.evaluate(
    (prefix) =>
      new Promise<void>((resolve, reject) => {
        // A list that has forgotten the book too, as after the server's replaced it.
        const open = indexedDB.open("plotweb");
        open.onerror = () => reject(open.error);
        open.onsuccess = () => {
          const tx = open.result.transaction("docs", "readwrite");
          tx.objectStore("docs").delete(`${prefix}/manifest`);
          tx.oncomplete = () => {
            open.result.close();
            resolve();
          };
        };
      }),
    `user:${id}`,
  );
  await keepListAs(page, /^_e2e\/spare$/, slot(1));
  // Without the server's copy to take, the list starts over from what it lists now.
  await page.route("**/api/sync/user", (route) => route.abort());
  await page.reload();
  await expect(card(page, "Live Book")).toBeVisible();
  await page.waitForTimeout(1_000);
  await expect(second).toHaveCount(0);
  expect(await rescues(page)).toEqual([slot(1)]);
  await expect(banner(page)).toBeVisible();
  await page.getByRole("button", { name: "View your list of projects" }).click();
  await expect(page.getByText("Projects, as this device listed them:")).toBeVisible();
  await expect(page.getByText("Second Book", { exact: true })).toBeVisible();
});
