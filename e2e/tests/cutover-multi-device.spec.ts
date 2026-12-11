import { test, expect, Browser, BrowserContext, Page } from "@playwright/test";
import {
  addChapter,
  chapterRow,
  createBook,
  deleteChapterFromPane,
  openChapter,
  registerNewUser,
  serverChapterId,
  typeInEditor,
} from "./helpers";

/**
 * The four scenarios the cutover plan named and never ran.
 *
 * Everything proven so far has been one device, online, doing one thing at a time.
 * These are the shapes a CRDT exists for and the ones nothing has exercised: two
 * devices editing at once, an edit made offline, a deletion racing an edit, and a
 * device whose document was seeded independently.
 *
 *     cd e2e && npm run test:cutover
 */

// These need a server started with `PLOTWEB_CUTOVER_BOOKS=*`; run them with
// `npm run test:cutover`. Running them against the default server would exercise the
// git-authoritative paths and quietly prove nothing about cutover.
test.skip(
  !process.env.PLOTWEB_E2E_CUTOVER,
  "requires a cut-over server — run `npm run test:cutover`",
);


async function openDevice(
  browser: Browser,
  baseURL: string,
  sync = true,
): Promise<{ page: Page; context: BrowserContext }> {
  const context = await browser.newContext();
  // Explicit in both directions. Cutover now switches sync on by itself, so an
  // unconfigured device on a cut-over book *syncs* — "0", the kill switch, is the only
  // way to get a device that seeds its body documents from REST.
  await context.addInitScript(
    (value) => window.localStorage.setItem("plotweb_sync", value),
    sync ? "1" : "0",
  );
  const page = await context.newPage();
  await page.goto(baseURL);
  return { page, context };
}

/** Sign in and wait for the app to hydrate — the shared helper doesn't wait. */
async function signIn(page: Page, username: string, password: string) {
  await page.goto("/login");
  await page.locator("input[placeholder='Your username']").waitFor();
  await page.locator("input[placeholder='Your username']").fill(username);
  await page.locator("input[placeholder='Your password']").fill(password);
  await page.getByRole("button", { name: "Sign in" }).click();
  await expect(page).toHaveURL(/\/$/, { timeout: 15_000 });
}

async function bodyText(page: Page): Promise<string> {
  return (await page.locator("#editor-main").textContent()) ?? "";
}

/** Poll until the editor contains `needle`, returning whether it ever did. */
async function eventually(page: Page, needle: string, ms = 20_000): Promise<boolean> {
  const deadline = Date.now() + ms;
  while (Date.now() < deadline) {
    if ((await bodyText(page)).includes(needle)) return true;
    await page.waitForTimeout(500);
  }
  return false;
}

test("two devices editing the same chapter converge", async ({ browser, baseURL }) => {
  // The thing a CRDT is *for*, and the case nothing has run. What must not happen is
  // one device's words replacing the other's, or the two braiding inside a word — the
  // signature of a stale snapshot being applied as a diff.
  test.setTimeout(180_000);

  const a = await openDevice(browser, baseURL!);
  const { username, password } = await registerNewUser(a.page);
  const bookId = await createBook(a.page, "Concurrent Novel");
  await addChapter(a.page, "Chapter One");
  await openChapter(a.page, "Chapter One");
  await typeInEditor(a.page, "Shared opening. ");
  await a.page.waitForTimeout(6000);

  const b = await openDevice(browser, baseURL!);
  await signIn(b.page, username, password);
  await b.page.goto(`/book/${bookId}`);
  await openChapter(b.page, "Chapter One");
  expect(await eventually(b.page, "Shared opening."), "B must first see A's text").toBe(true);

  // Both type without seeing each other.
  await Promise.all([
    typeInEditor(a.page, "Written on A. "),
    typeInEditor(b.page, "Written on B. "),
  ]);
  await a.page.waitForTimeout(12_000);
  await b.page.waitForTimeout(2000);

  for (const [name, page] of [["A", a.page], ["B", b.page]] as const) {
    await page.reload();
    await openChapter(page, "Chapter One");
    expect(await eventually(page, "Written on A."), `${name} lost A's edit`).toBe(true);
    expect(await eventually(page, "Written on B."), `${name} lost B's edit`).toBe(true);
    expect(await bodyText(page), `${name} kept the shared opening`).toContain("Shared opening.");
  }
});

test("an edit made offline reaches the server on reconnect", async ({ browser, baseURL }) => {
  // The promise the whole migration is for, never once tried against a real server.
  test.setTimeout(180_000);

  const a = await openDevice(browser, baseURL!);
  await registerNewUser(a.page);
  await createBook(a.page, "Offline Novel");
  await addChapter(a.page, "Chapter One");
  await openChapter(a.page, "Chapter One");
  await typeInEditor(a.page, "Written while online. ");
  await a.page.waitForTimeout(6000);

  await a.context.setOffline(true);
  await typeInEditor(a.page, "Written while offline. ");
  await a.page.waitForTimeout(4000);
  await a.context.setOffline(false);
  // Sync backs off on failure, so give it room to come back round.
  await a.page.waitForTimeout(20_000);

  await a.page.reload();
  await openChapter(a.page, "Chapter One");
  expect(
    await eventually(a.page, "Written while offline."),
    "an edit made offline must survive coming back",
  ).toBe(true);
  expect(await bodyText(a.page)).toContain("Written while online.");
});

// Regression guard for the deletion that never reached the other device.
//
// Two bugs, one symptom. B's `book:` document was emptied by a load that answered a
// failed chapter fetch with an empty list (fixed separately); and `project_chapters`
// covered for it, because its "keep the server chapters" pass read `store.chapters` —
// its own previous output — so a chapter the document had dropped was painted straight
// back. The projection now reads the REST snapshot in `BookState`, which it never
// writes.
//
// Removing the cover-up without giving the pass a source of its own is not the fix: it
// turns a stale sidebar into a blank one, which is how it regressed `body-sync`'s sweep
// spec when it was tried on its own.
test("deleting a chapter on one device while the other edits it", async ({ browser, baseURL }) => {
  // §D7: removal from the parent index is the deletion. What matters here is that it
  // does not take the rest of the book with it, and that the deletion is not undone by
  // the other device's in-flight edit.
  test.setTimeout(180_000);

  const a = await openDevice(browser, baseURL!);
  const { username, password } = await registerNewUser(a.page);
  const bookId = await createBook(a.page, "Deletion Novel");
  await addChapter(a.page, "Doomed");
  await addChapter(a.page, "Survivor");
  await openChapter(a.page, "Survivor");
  await typeInEditor(a.page, "This chapter must live. ");
  await a.page.waitForTimeout(6000);

  const b = await openDevice(browser, baseURL!);
  await signIn(b.page, username, password);
  await b.page.goto(`/book/${bookId}`);
  await openChapter(b.page, "Doomed");
  await typeInEditor(b.page, "Typed into a chapter about to be deleted. ");

  // A deletes it while B is still typing into it. A is in the editor pane, where the
  // chapter list is hidden, so go back to it first.
  await a.page.goto(`/book/${bookId}`);
  await expect(a.page.locator(".chapter-rows .crow").first()).toBeVisible();
  // The row's red trash action, then the confirm dialog's "Delete".
  await deleteChapterFromPane(a.page, "Doomed");
  await a.page.waitForTimeout(20_000);

  for (const [name, page] of [["A", a.page], ["B", b.page]] as const) {
    await page.goto(`/book/${bookId}`);
    await expect(page.locator(".chapter-rows .crow").first()).toBeVisible();
    await expect(
      chapterRow(page, "Survivor"),
      `${name} must still have the surviving chapter`,
    ).toHaveCount(1);
    await expect(
      chapterRow(page, "Doomed"),
      `${name} must not resurrect the deleted chapter`,
    ).toHaveCount(0);
    await openChapter(page, "Survivor");
    expect(await eventually(page, "This chapter must live."), `${name} lost the survivor`).toBe(
      true,
    );
  }
});

test("a device whose document was seeded independently replaces it, once", async ({
  browser,
  baseURL,
}) => {
  // §D8. A device that used the app with sync off built its body document from REST,
  // sharing no history with the canonical one. Merging those concatenates — the whole
  // chapter twice. The server detects it and answers 409; the client replaces its copy.
  // Implemented, unit-tested, and never once seen in a browser.
  test.setTimeout(180_000);

  const a = await openDevice(browser, baseURL!);
  const { username, password } = await registerNewUser(a.page);
  const bookId = await createBook(a.page, "Provenance Novel");
  await addChapter(a.page, "Chapter One");
  await openChapter(a.page, "Chapter One");
  await typeInEditor(a.page, "Canonical sentence. ");
  await a.page.waitForTimeout(8000);

  // A second device with sync switched off (`plotweb_sync=0`): it seeds its own local
  // document from REST. That is now a deliberate state rather than the default — see
  // `openDevice` — but it is the state that produced the disjoint histories §D8 is for,
  // and any device that used the app before its book was cut over still holds one.
  const b = await openDevice(browser, baseURL!, false);
  await signIn(b.page, username, password);
  await b.page.goto(`/book/${bookId}`);
  await openChapter(b.page, "Chapter One");
  expect(await eventually(b.page, "Canonical sentence."), "B seeds from REST").toBe(true);
  await b.page.waitForTimeout(4000);

  // Now switch sync on for B and reload — its document and the canonical one share no
  // history.
  await b.context.addInitScript(() => window.localStorage.setItem("plotweb_sync", "1"));
  await b.page.evaluate(() => window.localStorage.setItem("plotweb_sync", "1"));
  await b.page.reload();
  await openChapter(b.page, "Chapter One");
  await b.page.waitForTimeout(15_000);

  const text = await bodyText(b.page);
  expect(text, "the sentence must appear once, not twice").toContain("Canonical sentence.");
  expect(
    text.split("Canonical sentence.").length - 1,
    `concatenated histories would show it twice: ${text}`,
  ).toBe(1);
});

// Regression guard for a book that went quiet on every device but the one that made it.
//
// A device opening a book for the first time seeds its `book:` document from REST, so
// it shares no history with the canonical copy: its first exchange is answered 409 and
// it installs the canonical copy instead. That cycle then had to sync what it installed
// — but it asked to start a cycle while still inside one, which only flags a re-run for
// a cycle end that never came. The book's structure stopped syncing on that device for
// the rest of the session: chapters added or renamed elsewhere appeared only after the
// book was closed and reopened.
test("a chapter added on one device appears on another without reopening the book", async ({
  browser,
  baseURL,
}) => {
  test.setTimeout(120_000);

  const a = await openDevice(browser, baseURL!);
  const { username, password } = await registerNewUser(a.page);
  const bookId = await createBook(a.page, "Structure Novel");
  await addChapter(a.page, "Chapter One");
  // On a project-backed book the chapter reaches the server with A's next project sync
  // (a 1.5s debounce). B must open after that, or its first sight of the chapter is a
  // poll (20s) away and the check below is about something else.
  await serverChapterId(a.page, bookId, "Chapter One");

  const b = await openDevice(browser, baseURL!);
  await signIn(b.page, username, password);
  await b.page.goto(`/book/${bookId}`);
  await expect(b.page.locator(".sidebar-chapter-item", { hasText: "Chapter One" })).toBeVisible();
  // B's first exchange: the 409 and the replacement.
  await b.page.waitForTimeout(5000);

  await addChapter(a.page, "Chapter Two");

  // One poll interval (20s) plus slack. Before the fix this never arrived.
  await expect(
    b.page.locator(".sidebar-chapter-item", { hasText: "Chapter Two" }),
    "B must hear about a chapter added on A while it has the book open",
  ).toBeVisible({ timeout: 45_000 });
});
