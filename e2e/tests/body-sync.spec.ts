import { test, expect, Browser, Page } from "@playwright/test";
import {
  addChapter,
  createBook,
  login,
  openChapter,
  reachedServer,
  registerNewUser,
  serverChapterId,
  typeInEditor,
  forkOnce,
  importChapters,
  returnChrome,
} from "./helpers";

/**
 * Chapter **body** sync between two devices (sync engine slice 4).
 *
 * Two browser contexts are two devices: separate cookie jars and, crucially,
 * separate IndexedDB, so each keeps its own local Automerge documents. They talk
 * to one server, as real devices would.
 *
 * Sync is off unless switched on, so each context sets the flag before the app
 * boots. Body sync also runs only while a body is open (background sweeps of
 * unopened bodies are slice 5), so both devices sit on the same chapter.
 */

/** A device: a fresh context with sync enabled before any script runs. */
async function openDevice(
  browser: Browser,
  baseURL: string,
  options: { serviceWorkers?: "allow" | "block" } = {},
): Promise<Page> {
  const context = await browser.newContext(options);
  await context.addInitScript(() => {
    window.localStorage.setItem("plotweb_sync", "1");
  });
  const page = await context.newPage();
  await page.goto(baseURL);
  return page;
}

test("body sync: a chapter edit on one device reaches another", async ({ browser, baseURL }) => {
  test.setTimeout(120_000);

  // Device A: account, book, chapter, prose.
  const deviceA = await openDevice(browser, baseURL!);
  const { username, password } = await registerNewUser(deviceA);
  const bookId = await createBook(deviceA, "Sync Novel");
  await addChapter(deviceA, "Chapter One");
  await openChapter(deviceA, "Chapter One");
  await typeInEditor(deviceA, "Written on device A.");
  await reachedServer(deviceA, bookId, "Chapter One", "Written on device A.");

  // Device B: same account, same chapter, its own local store.
  const deviceB = await openDevice(browser, baseURL!);
  await login(deviceB, username, password);
  await deviceB.getByText("Sync Novel", { exact: true }).first().click();
  await expect(deviceB).toHaveURL(/\/project\/[0-9a-f-]{36}/);
  await openChapter(deviceB, "Chapter One");
  await expect(deviceB.locator("#editor-main")).toContainText("Written on device A.");

  // The decisive part: B edits, and A — sitting on the same chapter, untouched —
  // must converge on its own, with both edits present and neither duplicated.
  await typeInEditor(deviceB, " Added on device B.");
  await expect(deviceA.locator("#editor-main")).toContainText("Added on device B.", {
    timeout: 60_000,
  });
  const shownOnA = await deviceA.locator("#editor-main").innerText();
  expect(shownOnA).toContain("Written on device A.");
  expect(
    shownOnA.match(/Written on device A\./g)?.length,
    `chapter text must not be duplicated by a disjoint-history merge: ${shownOnA}`,
  ).toBe(1);

  await deviceA.context().close();
  await deviceB.context().close();
});

/**
 * Slice 5: the background sweep. A body syncs while it is open; the sweep is what
 * keeps a book's *other* chapters converging, so a device does not only ever know
 * about the one chapter its author is looking at.
 *
 * Proof has to look past the UI — opening the chapter on device B would fetch it
 * over REST regardless — so this reads B's IndexedDB directly and asserts a local
 * Automerge document exists for a chapter B never opened.
 */
test("body sync: the sweep reaches chapters this device never opened", async ({ browser, baseURL }) => {
  test.setTimeout(180_000);

  const deviceA = await openDevice(browser, baseURL!);
  const { username, password } = await registerNewUser(deviceA);
  const bookId = await createBook(deviceA, "Sweep Novel");
  await addChapter(deviceA, "Front Matter");
  await addChapter(deviceA, "Buried Chapter");
  // On a project-backed book A's chapters reach the server with its next project sync
  // (a 1.5s debounce), and B, once open, polls every 20s: B joins after that push.
  await serverChapterId(deviceA, bookId, "Front Matter");
  await serverChapterId(deviceA, bookId, "Buried Chapter");

  // B joins and sits on the *first* chapter, never opening the second.
  const deviceB = await openDevice(browser, baseURL!);
  await login(deviceB, username, password);
  await deviceB.getByText("Sweep Novel", { exact: true }).first().click();
  await expect(deviceB).toHaveURL(/\/project\/[0-9a-f-]{36}/);
  await openChapter(deviceB, "Front Matter");

  // A writes into the chapter B has never seen, and syncs it.
  await openChapter(deviceA, "Buried Chapter");
  await typeInEditor(deviceA, "Buried prose from device A.");
  await reachedServer(deviceA, bookId, "Buried Chapter", "Buried prose from device A.");

  // B's sweep runs on its own timer; give it a window, then look in its store.
  const localDocIds = async (page: Page): Promise<string[]> =>
    page.evaluate(
      () =>
        new Promise<string[]>((resolve, reject) => {
          const open = indexedDB.open("plotweb");
          open.onerror = () => reject(open.error);
          open.onsuccess = () => {
            const db = open.result;
            const keys = db.transaction("docs").objectStore("docs").getAllKeys();
            keys.onsuccess = () => resolve((keys.result as string[]).map(String));
            keys.onerror = () => reject(keys.error);
          };
        }),
    );

  // Poll on the *count*: B already holds a document for the chapter it opened, so
  // waiting for "any chapter document" would pass instantly and prove nothing. The
  // sweep runs on a slower timer than the per-document poll, hence the long window.
  const chapterDocCount = async (): Promise<number> => {
    const keys = await localDocIds(deviceB);
    return new Set(keys.filter((k) => k.startsWith("chapter:")).map((k) => k.split("/")[0]))
      .size;
  };

  await expect
    .poll(chapterDocCount, { timeout: 150_000, intervals: [5_000] })
    .toBeGreaterThan(1);

  await deviceA.context().close();
  await deviceB.context().close();
});

/**
 * When the server refuses this device's text (409) the editor takes the server's copy and
 * keeps its own aside. P7d review: the banner that says so came only with the next reload.
 */
test("body sync: a copy kept aside when the server's is taken is announced at once", async ({ browser, baseURL }) => {
  test.setTimeout(120_000);
  // Service workers blocked: the fork is staged with `page.route`, which does not see a
  // worker's fetches.
  const page = await openDevice(browser, baseURL!, { serviceWorkers: "block" });
  await registerNewUser(page);
  const bookId = await createBook(page, "Refused Novel");
  // "Twin" reads as "Chapter One" does, with a history of its own: what a fork serves.
  const [chapter, twin] = await importChapters(page, bookId, [
    { title: "Chapter One", paragraphs: ["The server has this."] },
    { title: "Twin", paragraphs: ["The server has this."] },
  ]);
  await page.reload();
  const exchanges: number[] = [];
  page.on("response", (r) => {
    if (r.url().endsWith(`/sync/chapter:${chapter}`) && r.request().method() === "POST") exchanges.push(r.status());
  });
  await openChapter(page, "Chapter One");
  await expect(page.locator("#editor-main")).toContainText("The server has this.");
  // Synced from here once.
  await expect.poll(() => exchanges, { timeout: 30_000 }).toContain(200);
  const banner = page.getByText("never reached the server");
  await expect(banner).toHaveCount(0);

  const refused = await forkOnce(page, bookId, chapter, twin);
  await typeInEditor(page, " Only here.");
  await expect.poll(refused, { timeout: 30_000 }).toBe(1);
  await expect(banner).toBeVisible({ timeout: 10_000 });
  await page.getByRole("button", { name: /View .*Chapter One/ }).click();
  await expect(page.getByText("Kept on this device")).toBeVisible();
  await expect(page.getByText(/Only here\./).last()).toBeVisible();

  // After a reload, with no book open, it is still called by its chapter's title (P7d
  // review round 2), not by an id.
  await page.goto("/");
  await expect(banner).toBeVisible({ timeout: 15_000 });
  await expect(page.getByRole("button", { name: 'View chapter "Chapter One"' })).toBeVisible();
  await page.context().close();
});

/**
 * A device opening a chapter it has never held seeds its editor from the server's text
 * (REST) as a document of its own, shares no history with the server's, and takes the
 * server's in its place (the 409). It wrote nothing, so there is nothing to keep: no
 * rescued copy, no "never reached the server" banner. Seen on a fresh desktop first: every
 * chapter opened before the first sweep had pulled it was kept as "unsent work".
 */
test("body sync: a device that only opened a chapter keeps no copy of it", async ({ browser, baseURL }) => {
  test.setTimeout(120_000);
  const deviceA = await openDevice(browser, baseURL!);
  const { username, password } = await registerNewUser(deviceA);
  const bookId = await createBook(deviceA, "Fresh Device Novel");
  await addChapter(deviceA, "Chapter One");
  const chapter = await serverChapterId(deviceA, bookId, "Chapter One");
  await openChapter(deviceA, "Chapter One");
  await typeInEditor(deviceA, "Written on device A.");
  const onServer = async () =>
    JSON.stringify(await (await deviceA.request.get(`/api/books/${bookId}/chapters/${chapter}`)).json());
  await expect.poll(onServer, { timeout: 30_000 }).toContain("Written on device A.");

  // B is a fresh device: it opens the chapter before any sweep has fetched it.
  const deviceB = await openDevice(browser, baseURL!);
  await login(deviceB, username, password);
  await deviceB.getByText("Fresh Device Novel", { exact: true }).first().click();
  await expect(deviceB).toHaveURL(/\/project\/[0-9a-f-]{36}/);
  // Its exchanges of the chapter: the first is refused (409, unrelated histories) and the
  // server's copy installed; the one after runs on the installed copy.
  const exchanges: number[] = [];
  deviceB.on("response", (r) => {
    if (r.url().endsWith(`/sync/chapter:${chapter}`) && r.request().method() === "POST") exchanges.push(r.status());
  });
  await openChapter(deviceB, "Chapter One");
  await expect(deviceB.locator("#editor-main")).toContainText("Written on device A.");
  // Typed only once the install is done, so the typing cannot land in the copy replaced.
  await expect.poll(() => exchanges, { timeout: 30_000 }).toEqual(expect.arrayContaining([409, 200]));
  expect(exchanges.indexOf(200)).toBeGreaterThan(exchanges.indexOf(409));

  // Settled: the server's copy is B's now, and B's own syncs (an edit from B reaches A).
  await typeInEditor(deviceB, " And from B.");
  await expect.poll(onServer, { timeout: 30_000 }).toContain("And from B.");
  const shown = await deviceB.locator("#editor-main").innerText();
  expect(shown.match(/Written on device A\./g)?.length, shown).toBe(1);

  const keys: string[] = await deviceB.evaluate(
    () =>
      new Promise<string[]>((resolve, reject) => {
        const open = indexedDB.open("plotweb");
        open.onerror = () => reject(open.error);
        open.onsuccess = () => {
          const all = open.result.transaction("docs").objectStore("docs").getAllKeys();
          all.onsuccess = () => {
            open.result.close();
            resolve((all.result as IDBValidKey[]).map(String));
          };
          all.onerror = () => reject(all.error);
        };
      }),
  );
  expect(keys.filter((k) => k.startsWith("_rescue/"))).toEqual([]);
  await expect(deviceB.getByText("never reached the server")).toHaveCount(0);

  await deviceA.context().close();
  await deviceB.context().close();
});

/**
 * A device opening a chapter another device wrote seeds its editor from the server's text
 * (REST) as a document of its own, which shares no history with the server's: its first
 * exchange is refused (409) and the server's copy installed in its place. Whatever the
 * author typed before that is carried onto the server's copy and sent, never moved aside.
 *
 * Seen intermittently in manuscripts-make.spec.ts: the second device typed while its first
 * exchange was still on its way, the typing was kept only as a rescued copy ("This device
 * kept a copy of work that never reached the server"), its unsent marker cleared, and the
 * text never reached the server. Here the first exchange is held until B has typed.
 */
test("body sync: typing before the first exchange of a chapter another device wrote is sent", async ({ browser, baseURL }) => {
  test.setTimeout(120_000);
  const deviceA = await openDevice(browser, baseURL!);
  const { username, password } = await registerNewUser(deviceA);
  const bookId = await createBook(deviceA, "Early Typing Novel");
  await addChapter(deviceA, "Chapter One");
  const chapter = await serverChapterId(deviceA, bookId, "Chapter One");
  await openChapter(deviceA, "Chapter One");
  await typeInEditor(deviceA, "Written on device A.");
  const onServer = async () =>
    JSON.stringify(await (await deviceA.request.get(`/api/books/${bookId}/chapters/${chapter}`)).json());
  await expect.poll(onServer, { timeout: 30_000 }).toContain("Written on device A.");

  // No service worker: a page it controls fetches through it, out of `page.route`'s sight.
  const deviceB = await openDevice(browser, baseURL!, { serviceWorkers: "block" });
  await login(deviceB, username, password);
  // Every body sync request for the chapter is held until B has typed: the first exchange
  // (its adopt, then the refused exchange) cannot happen before the typing.
  let release!: () => void;
  const released = new Promise<void>((r) => (release = r));
  const held: string[] = [];
  const statuses: string[] = [];
  await deviceB.route(new RegExp(`/sync/chapter:${chapter}`), async (route) => {
    held.push(`${route.request().method()} ${new URL(route.request().url()).pathname}`);
    await released;
    await route.continue();
  });
  deviceB.on("response", (r) => {
    if (r.url().includes(`/sync/chapter:${chapter}`)) statuses.push(`${r.request().method()} ${r.status()}`);
  });
  const consoleB: string[] = [];
  deviceB.on("console", (m) => consoleB.push(`${m.type()}: ${m.text()}`));
  const keys = async (): Promise<string[]> =>
    deviceB.evaluate(
      () =>
        new Promise<string[]>((resolve, reject) => {
          const open = indexedDB.open("plotweb");
          open.onerror = () => reject(open.error);
          open.onsuccess = () => {
            const all = open.result.transaction("docs").objectStore("docs").getAllKeys();
            all.onsuccess = () => {
              open.result.close();
              resolve((all.result as IDBValidKey[]).map(String));
            };
            all.onerror = () => reject(all.error);
          };
        }),
    );
  try {
    await deviceB.getByText("Early Typing Novel", { exact: true }).first().click();
    await expect(deviceB).toHaveURL(/\/project\/[0-9a-f-]{36}/);
    await openChapter(deviceB, "Chapter One");
    await expect(deviceB.locator("#editor-main")).toContainText("Written on device A.");
    await expect.poll(() => held.length, { timeout: 30_000 }).toBeGreaterThan(0);
    await deviceB.locator("#editor-main [data-pm-editor]").click();
    await deviceB.keyboard.press("Control+End");
    await deviceB.keyboard.type(" Typed on B before its first exchange.");
    // Stored on the device (per keystroke) before anything is let through.
    await deviceB.waitForTimeout(1_500);
    release();

    // The typing reaches the server, and A, once and beside A's text.
    await expect.poll(onServer, { timeout: 30_000 }).toContain("Typed on B before its first exchange.");
    await expect(deviceA.locator("#editor-main")).toContainText("Typed on B before its first exchange.", {
      timeout: 30_000,
    });
    const serverText = await onServer();
    expect(serverText.match(/Written on device A\./g)?.length, serverText).toBe(1);
    expect(serverText.match(/Typed on B before/g)?.length, serverText).toBe(1);
    const shown = await deviceB.locator("#editor-main").innerText();
    expect(shown.match(/Written on device A\./g)?.length, shown).toBe(1);
    expect(shown.match(/Typed on B before/g)?.length, shown).toBe(1);
    // It went the way the test is about: the first exchange was refused and the server's
    // copy installed.
    expect(statuses, statuses.join(", ")).toContain("POST 409");

    // Nothing moved aside, nothing announced, and nothing left unsent.
    await expect
      .poll(async () => (await keys()).filter((k) => k === `_unsent/chapter:${chapter}`), { timeout: 30_000 })
      .toEqual([]);
    expect((await keys()).filter((k) => k.startsWith("_rescue/"))).toEqual([]);
    await expect(deviceB.getByText("never reached the server")).toHaveCount(0);
  } finally {
    // What B ends up with, whichever way the run went.
    const state = {
      chapter,
      shown: await deviceB.locator("#editor-main").innerText().catch(() => ""),
      banner: await deviceB.getByText("never reached the server").count(),
      unsentAndRescued: (await keys().catch(() => [])).filter((k) => k.startsWith("_unsent/") || k.startsWith("_rescue/")),
      exchanges: statuses,
      held,
      console: consoleB.filter((l) => /local-first|sync /.test(l)),
    };
    await test.info().attach("device-b", { body: JSON.stringify(state, null, 2), contentType: "application/json" });
    if (test.info().status !== test.info().expectedStatus || process.env.E2E_DEVICE_STATE) {
      console.log(`device B: ${JSON.stringify(state, null, 2)}`);
    }
  }

  await deviceA.context().close();
  await deviceB.context().close();
});

/** Every key in this device's document store. */
async function storedKeys(page: Page): Promise<string[]> {
  return page.evaluate(
    () =>
      new Promise<string[]>((resolve, reject) => {
        const open = indexedDB.open("plotweb");
        open.onerror = () => reject(open.error);
        open.onsuccess = () => {
          const all = open.result.transaction("docs").objectStore("docs").getAllKeys();
          all.onsuccess = () => {
            open.result.close();
            resolve((all.result as IDBValidKey[]).map(String));
          };
          all.onerror = () => reject(all.error);
        };
      }),
  );
}

/**
 * The same first contact, left before it was answered (phase P, P10b): the author types into
 * a chapter another device wrote and opens another one while the first round is still on its
 * way. That round is abandoned with its editor, so the chapter is delivered as a closed body
 * (`register_body`), which carries the typing onto the server's copy (`carry_then_deliver`).
 * It must reach the server once, with nothing kept aside; and as much if the author is back
 * in the chapter, typing again, while that delivery is in flight (`ClosedCarry::Open`: the
 * editor's own exchange carries all of it).
 *
 * Left at either request of the round:
 * - the provenance claim (`/adopt`). The delivery waits for its answer: on a chapter no
 *   device has written in (imported) the claim puts B's document in place of the server's,
 *   and typing carried onto the old one meanwhile would be refused and kept aside;
 * - the exchange after it, which the server refuses (409), as it does the delivery's.
 */
for (const { leftAt, of, back } of [
  { leftAt: "claim", of: "another device's", back: false },
  { leftAt: "claim", of: "another device's", back: true },
  { leftAt: "claim", of: "an imported", back: false },
  { leftAt: "claim", of: "an imported", back: true },
  { leftAt: "exchange", of: "another device's", back: false },
  { leftAt: "exchange", of: "another device's", back: true },
]) {
  test(`body sync: typing in ${of} chapter, left before its first ${leftAt} is answered, is sent once${back ? ", and what is typed on coming back" : ""}`, async ({ browser, baseURL }) => {
    test.setTimeout(120_000);
    const FIRST = "Typed on B before its first exchange.";
    const SECOND = "Typed on coming back.";
    const deviceA = await openDevice(browser, baseURL!);
    const { username, password } = await registerNewUser(deviceA);
    const bookId = await createBook(deviceA, "Left Early Novel");
    const [one] = await importChapters(deviceA, bookId, [
      { title: "Chapter One", paragraphs: ["Written on device A."] },
      { title: "Chapter Two", paragraphs: ["The other chapter."] },
    ]);
    const onServer = async () =>
      JSON.stringify(await (await deviceA.request.get(`/api/books/${bookId}/chapters/${one}`)).json());
    if (of === "another device's") {
      // Written in from A, so the server's copy is A's document, which a claim leaves alone.
      await openChapter(deviceA, "Chapter One");
      await deviceA.locator("#editor-main [data-pm-editor]").click();
      await deviceA.keyboard.press("Control+End");
      await deviceA.keyboard.type(" By A.");
      await expect.poll(onServer, { timeout: 30_000 }).toContain("Written on device A. By A.");
    }

    // No service worker: a page it controls fetches through it, out of `page.route`'s sight.
    const deviceB = await openDevice(browser, baseURL!, { serviceWorkers: "block" });
    const consoleB: string[] = [];
    deviceB.on("console", (m) => consoleB.push(m.text()));
    await login(deviceB, username, password);
    // Two gates: what the editor asks (and, at the exchange, the delivery's own first
    // request), and the server's copy, which only a delivery reads here before the first is
    // open.
    const gate = () => {
      let open!: () => void;
      const opened = new Promise<void>((r) => (open = r));
      return { open, opened };
    };
    const round = gate();
    const read = gate();
    const asked: string[] = [];
    const answered: string[] = [];
    await deviceB.route(new RegExp(`/sync/chapter:${one}`), async (route) => {
      const request = `${route.request().method()} ${new URL(route.request().url()).pathname.split(one)[1]}`.trim();
      asked.push(request);
      if (request === "GET") await read.opened;
      else if (!(leftAt === "exchange" && request === "POST /adopt")) await round.opened;
      const answer = await route.fetch();
      answered.push(`${request} ${answer.status()}`);
      await route.fulfill({ response: answer });
    });
    const asks = (request: string) => asked.filter((r) => r === request).length;
    const editor = deviceB.locator("#editor-main");
    const type = async (text: string) => {
      await editor.locator("[data-pm-editor]").click();
      await deviceB.keyboard.press("Control+End");
      await deviceB.keyboard.type(` ${text}`);
      // Stored on the device (per keystroke) before anything else happens.
      await deviceB.waitForTimeout(1_500);
    };
    const state = async () =>
      [
        JSON.stringify({ asked, answered, keys: (await storedKeys(deviceB)).filter((k) => /^_(unsent|rescue)\//.test(k)) }),
        ...consoleB.filter((l) => /local-first|sync /.test(l)),
      ].join("\n");

    try {
      await deviceB.getByText("Left Early Novel", { exact: true }).first().click();
      await expect(deviceB).toHaveURL(/\/project\/[0-9a-f-]{36}/);
      await openChapter(deviceB, "Chapter One");
      await expect(editor).toContainText("Written on device A.");
      await expect.poll(() => asks(leftAt === "claim" ? "POST /adopt" : "POST"), { timeout: 30_000 }).toBe(1);
      await type(FIRST);

      // Left inside the round.
      await returnChrome(deviceB);
      await openChapter(deviceB, "Chapter Two");
      await expect(editor).toContainText("The other chapter.");
      if (leftAt === "claim") {
        // Well past the delivery's 1.5s: it waits for the claim.
        await deviceB.waitForTimeout(4_000);
        expect(asks("GET"), "nothing is carried while the claim is on its way").toBe(0);
      } else {
        await expect.poll(() => asks("POST"), { timeout: 20_000, message: "its delivery starts" }).toBe(2);
      }
      expect(await onServer(), "nothing has been let through").not.toContain(FIRST);
      round.open();
      // The delivery reads the server's copy, to carry the typing onto it.
      await expect.poll(() => asks("GET"), { timeout: 20_000, message: "its delivery carries" }).toBe(1);
      if (back) {
        await openChapter(deviceB, "Chapter One");
        await expect(editor).toContainText(FIRST);
        await type(SECOND);
      }
      read.open();

      const texts = back ? [FIRST, SECOND] : [FIRST];
      for (const text of texts) await expect.poll(onServer, { timeout: 30_000 }).toContain(text);
      await expect
        .poll(async () => (await storedKeys(deviceB)).filter((k) => k === `_unsent/chapter:${one}`), { timeout: 30_000 })
        .toEqual([]);
      expect((await storedKeys(deviceB)).filter((k) => k.startsWith("_rescue/"))).toEqual([]);
      await expect(deviceB.getByText("never reached the server")).toHaveCount(0);
      // Another device's copy is refused. An imported one is B's from its claim on: once the
      // delivery has read it nothing is refused (the exchange of the editor left behind, let
      // go with the claim, may reach the server before it and be, to nobody's notice).
      if (of === "another device's") expect(answered).toContain("POST 409");
      else expect(answered.slice(answered.indexOf("GET 200"))).not.toContain("POST 409");

      // Once each, on the server, on the other device, and here.
      if (of !== "another device's") await openChapter(deviceA, "Chapter One");
      await returnChrome(deviceB);
      if (!back) await openChapter(deviceB, "Chapter One");
      const last = texts[texts.length - 1];
      await expect(deviceA.locator("#editor-main")).toContainText(last, { timeout: 30_000 });
      await expect(editor).toContainText(last);
      for (const text of ["Written on device A.", ...texts]) {
        for (const [where, shown] of [
          ["server", await onServer()],
          ["device A", await deviceA.locator("#editor-main").innerText()],
          ["device B", await editor.innerText()],
        ]) {
          expect(shown.split(text).length - 1, `${text} on ${where}: ${shown}`).toBe(1);
        }
      }
    } finally {
      const seen = await state().catch((e) => String(e));
      await test.info().attach("device-b", { body: seen, contentType: "text/plain" });
      if (test.info().status !== test.info().expectedStatus || process.env.E2E_DEVICE_STATE) {
        console.log(`device B: ${seen}`);
      }
    }
    await deviceA.context().close();
    await deviceB.context().close();
  });
}
