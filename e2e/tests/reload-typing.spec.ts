import { test, expect, BrowserContext, Page } from "@playwright/test";
import {
  createBook,
  importChapters,
  openChapter,
  openNote,
  registerNewUser,
  seedNote,
  serverNotes,
  uniqueUser,
  unsentLabels,
} from "./helpers";
import { FLIPS, GIT } from "./switches";

/**
 * What was typed just before the page goes is not lost (`plotweb-web/src/unstored.rs`).
 *
 * A keystroke is stored a few steps after it is typed, and what those steps have not
 * committed when the page goes is lost with it. The window is a few milliseconds in a
 * chapter already on this device, and over a tenth of a second in a long one opened here for
 * the first time (its own document is stored first). The first test loses that race for
 * real; the others hold the store, so that nothing typed is ever stored by the page that
 * goes.
 */

test.skip(FLIPS || GIT, "on the ordinary server: run `npm test`");

const CHAPTER = "#editor-main [data-pm-editor]";
const NOTE = "#note-editor-main [data-pm-editor]";
const KEPT = "plotweb_typing/";

/**
 * From `hold` on, in this page, no write of a body is acknowledged or committed: its
 * transaction is kept open until the page goes, which aborts it.
 */
async function holdable(context: BrowserContext) {
  await context.addInitScript(() => {
    const put = IDBObjectStore.prototype.put;
    IDBObjectStore.prototype.put = function (this: IDBObjectStore, value: unknown, key?: IDBValidKey) {
      const request = put.call(this, value, key);
      if ((window as any).holdBodies && /^(chapter|note|node):/.test(String(key))) {
        (window as any).held = ((window as any).held ?? 0) + 1;
        request.addEventListener("success", (e) => e.stopImmediatePropagation());
        const store = this;
        const alive = () => (store.get("nothing").onsuccess = alive);
        alive();
      }
      return request;
    };
  });
}

const hold = (page: Page) => page.evaluate(() => void ((window as any).holdBodies = true));
const kept = (page: Page) =>
  page.evaluate((p) => Object.keys(localStorage).filter((k) => k.startsWith(p)).length, KEPT);
const times = (text: string, word: string) => text.split(word).length - 1;

/** The server's text of a chapter holds `words`, once. */
async function serverHas(page: Page, book: string, chapter: string, words: string) {
  await expect
    .poll(
      async () => {
        const got = await (await page.request.get(`/api/books/${book}/chapters/${chapter}`)).json();
        return times(JSON.stringify(got.content ?? ""), words);
      },
      { timeout: 20_000 },
    )
    .toBe(1);
}

/** Whether this device has kept a copy of `doc` as a rescued copy. */
const setAside = (page: Page, doc: string) =>
  page.evaluate(
    (prefix) =>
      new Promise<boolean>((resolve) => {
        const open = indexedDB.open("plotweb");
        open.onsuccess = () => {
          const db = open.result;
          const store = db.objectStoreNames[0];
          const keys = db.transaction(store).objectStore(store).getAllKeys();
          keys.onsuccess = () => {
            db.close();
            resolve(keys.result.some((k) => String(k).startsWith(prefix)));
          };
        };
      }),
    `_rescue/${doc}/`,
  );

/** Nothing is left waiting: no entry, nothing marked unsent. */
async function settled(page: Page) {
  await expect.poll(() => kept(page)).toBe(0);
  await expect.poll(() => unsentLabels(page), { timeout: 20_000 }).toEqual([]);
}

/** A book with one chapter the server holds, and its page open. */
async function book(page: Page, paragraphs = ["Before."]) {
  const user = await registerNewUser(page, uniqueUser("typed"));
  const id = await createBook(page, "Reload");
  const [chapter] = await importChapters(page, id, [{ title: "One", paragraphs }]);
  return { user, id, chapter };
}

/** Open the chapter, its document stored on this device and shared with the server. */
async function openStored(page: Page, chapter: string) {
  const synced = page.waitForResponse(
    (r) => r.url().endsWith(`/sync/chapter:${chapter}`) && r.request().method() === "POST" && r.ok(),
  );
  await openChapter(page, "One");
  await synced;
  await page.waitForTimeout(1000);
}

/** Type, see it in the editor, and check none of it was stored. */
async function typeHeld(page: Page, surface: string, words: string) {
  await page.locator(surface).click();
  await page.keyboard.press("Control+End");
  await page.keyboard.type(words);
  await expect(page.locator(surface)).toContainText(words.trim());
  await expect.poll(() => page.evaluate(() => (window as any).held ?? 0), "a write is held").toBeGreaterThan(0);
  expect(await kept(page), "nothing is written as it is typed").toBe(0);
}

test("typing into a long chapter just opened here survives a reload at once", async ({ page }) => {
  test.setTimeout(240_000);
  await registerNewUser(page);
  const id = await createBook(page, "Race");
  const count = 15;
  const title = (i: number) => `C${String(i).padStart(2, "0")}`;
  const paragraphs = Array.from({ length: 125 }, (_, p) => `P${p} ` + "lorem ".repeat(39));
  const chapters = await importChapters(
    page,
    id,
    Array.from({ length: count }, (_, i) => ({ title: title(i), paragraphs })),
  );
  const lost: string[] = [];
  for (let i = 0; i < count; i++) {
    await openChapter(page, title(i));
    // The editor takes no keys before its text is in. Seen on the next frame, not by
    // polling: the document is still being stored then, which is what this is about.
    await page.waitForFunction(
      (surface) => document.querySelector(surface)?.textContent?.includes("P124 "),
      CHAPTER,
      { polling: "raf" },
    );
    await page.locator(CHAPTER).click();
    // Goes in the very task that sees the last letter in the editor.
    await page.evaluate((surface) => {
      const seen = new MutationObserver(() => {
        if (document.querySelector(surface)?.textContent?.includes("Zyxwvuts")) {
          seen.disconnect();
          sessionStorage.setItem("went", "yes");
          location.reload();
        }
      });
      sessionStorage.removeItem("went");
      seen.observe(document.body, { subtree: true, childList: true, characterData: true });
    }, CHAPTER);
    await page.keyboard.type("Zyxwvuts");
    await expect.poll(() => page.evaluate(() => sessionStorage.getItem("went")).catch(() => null)).toBe("yes");
    await page.waitForLoadState("load");
    await openChapter(page, title(i));
    const there = await expect(page.locator(CHAPTER))
      .toContainText("Zyxwvuts", { timeout: 6_000 })
      .then(() => true, () => false);
    if (!there) lost.push(title(i));
  }
  expect(lost).toEqual([]);
  for (const chapter of chapters) await serverHas(page, id, chapter, "Zyxwvuts");
  await settled(page);
  await expect(page.getByText("never reached the server")).toHaveCount(0);
});

for (const first of [true, false]) {
  const which = first ? "opened here for the first time" : "already on this device";
  test(`typing in a chapter ${which} survives a reload, and reaches the server`, async ({ page }) => {
    test.setTimeout(90_000);
    await holdable(page.context());
    const { id, chapter } = await book(page);
    if (!first) await openStored(page, chapter);
    await hold(page);
    if (first) await openChapter(page, "One");
    await typeHeld(page, CHAPTER, " Typed at the last moment.");
    await page.reload();
    await openChapter(page, "One");
    await expect(page.locator(CHAPTER)).toContainText("Before. Typed at the last moment.");
    await serverHas(page, id, chapter, "Typed at the last moment.");
    await settled(page);
    // Not a second time at the next load.
    await page.reload();
    await openChapter(page, "One");
    await expect(page.locator(CHAPTER)).toHaveText("Before. Typed at the last moment.");
    await expect(page.getByText("never reached the server")).toHaveCount(0);
  });

  test(`typing in a chapter ${which} is delivered from the dashboard`, async ({ page }) => {
    test.setTimeout(90_000);
    await holdable(page.context());
    const { id, chapter } = await book(page);
    if (!first) await openStored(page, chapter);
    await hold(page);
    if (first) await openChapter(page, "One");
    await typeHeld(page, CHAPTER, " Typed and left.");
    // Its book is not opened again.
    await page.goto("/");
    await serverHas(page, id, chapter, "Typed and left.");
    await settled(page);
  });
}

test("typing in a note survives a reload", async ({ page }) => {
  test.setTimeout(90_000);
  await holdable(page.context());
  const { id } = await book(page);
  await seedNote(page, id, "Salt", "Before.");
  await page.reload();
  await openNote(page, "Salt");
  await expect(page.locator(NOTE)).toContainText("Before.");
  await page.waitForTimeout(2500);
  await hold(page);
  await typeHeld(page, NOTE, " Typed in a note.");
  await page.reload();
  await openNote(page, "Salt");
  await expect(page.locator(NOTE)).toContainText("Before. Typed in a note.");
  const [note] = await serverNotes(page, id, ["Salt"]);
  await expect
    .poll(
      async () => {
        const got = await (await page.request.get(`/api/books/${id}/notes/${note.id}`)).json();
        return times(JSON.stringify(got.content ?? ""), "Typed in a note.");
      },
      { timeout: 20_000 },
    )
    .toBe(1);
  await settled(page);
});

test("typing survives a reload offline, and is sent once back", async ({ page }) => {
  test.setTimeout(90_000);
  await holdable(page.context());
  const { id, chapter } = await book(page);
  await openStored(page, chapter);
  await page.route(/\/sync\//, (route) => route.abort());
  await hold(page);
  await typeHeld(page, CHAPTER, " Typed offline.");
  for (let i = 0; i < 2; i++) {
    await page.reload();
    await openChapter(page, "One");
    await expect(page.locator(CHAPTER)).toHaveText("Before. Typed offline.");
  }
  await expect.poll(() => unsentLabels(page)).toContain(`chapter:${chapter}`);
  await page.unrouteAll({ behavior: "ignoreErrors" });
  await page.reload();
  await serverHas(page, id, chapter, "Typed offline.");
  await settled(page);
});

test("a tab closed as its author typed leaves it to the tab still open", async ({ page, context }) => {
  test.setTimeout(90_000);
  await holdable(context);
  const { id, chapter } = await book(page);
  await openStored(page, chapter);
  const other = await context.newPage();
  await other.goto(`/project/${id}`);
  await openChapter(other, "One");
  await expect(other.locator(CHAPTER)).toContainText("Before.");
  await other.waitForTimeout(1500);

  await page.bringToFront();
  await hold(page);
  await typeHeld(page, CHAPTER, " Typed in the closed tab.");
  await page.close({ runBeforeUnload: true });
  await expect(other.locator(CHAPTER)).toHaveText("Before. Typed in the closed tab.", { timeout: 20_000 });
  await serverHas(other, id, chapter, "Typed in the closed tab.");
  await settled(other);
});

test("typing whose copy the server then replaces is kept, once", async ({ page }) => {
  test.setTimeout(90_000);
  await holdable(page.context());
  await registerNewUser(page);
  const id = await createBook(page, "Fork");
  const [chapter, twin] = await importChapters(page, id, [
    { title: "One", paragraphs: ["Before."] },
    { title: "Twin", paragraphs: ["Before."] },
  ]);
  await openStored(page, chapter);
  await hold(page);
  await typeHeld(page, CHAPTER, " Typed before the fork.");
  await page.goto("about:blank");
  // The server's copy shares nothing with this device's, whoever asks, until this device has
  // set its own aside. Two do: the project opens on the chapter shown last, whose exchange
  // runs beside the delivery of what the page left. Refused once only, the other of the two
  // was let through, and the text was merged and sent with nothing to keep.
  const twinBytes = await (await page.request.get(`/api/books/${id}/sync/chapter:${twin}`)).body();
  await page.route(new RegExp(`/sync/chapter:${chapter}(/update)?$`), async (route) => {
    if (await setAside(page, `chapter:${chapter}`)) return route.continue();
    if (route.request().method() !== "GET") {
      return route.fulfill({ status: 409, contentType: "application/json", body: JSON.stringify({ error: "forked" }) });
    }
    const real = await route.fetch();
    return route.fulfill({ status: 200, headers: real.headers(), body: twinBytes });
  });
  await page.goto(`/project/${id}`);
  // This device's copy had synced, so there is nothing to carry it by: kept aside whole.
  await expect(page.getByText("never reached the server")).toBeVisible();
  await page.getByRole("button", { name: /View chapter/ }).click();
  await expect(page.getByText(/Typed before the fork\./).last()).toBeVisible();
  expect(await kept(page)).toBe(0);
});

test("typing waits for the account that typed it", async ({ page, browser, baseURL }) => {
  test.setTimeout(120_000);
  const elsewhere = await browser.newContext({ baseURL });
  const bob = await registerNewUser(await elsewhere.newPage(), uniqueUser("bob"));
  await elsewhere.close();

  await holdable(page.context());
  const { user: ada, id, chapter } = await book(page);
  await openStored(page, chapter);
  await hold(page);
  await typeHeld(page, CHAPTER, " Ada's last words.");
  // Her session ended meanwhile.
  await page.context().clearCookies();
  await page.goto("/login");

  const signIn = async (who: { username: string; password: string }) => {
    await page.locator("input[placeholder='Your username']").fill(who.username);
    await page.locator("input[placeholder='Your password']").fill(who.password);
    await page.getByRole("button", { name: "Sign in" }).click();
    await expect(page.getByText(who.username, { exact: false }).first()).toBeVisible();
  };
  await signIn(bob);
  await page.waitForTimeout(2500);
  // An entry goes only once it is taken in.
  expect(await kept(page), "left for its author").toBe(1);

  await page.locator(".dash-topbar-right .dash-logout").click();
  await expect(page).toHaveURL(/\/login/);
  await signIn(ada);
  await serverHas(page, id, chapter, "Ada's last words.");
  await settled(page);
});
