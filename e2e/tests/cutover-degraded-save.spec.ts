import { test, expect, Browser, Page } from "@playwright/test";
import * as fs from "fs";
import * as path from "path";
import {
  addChapter,
  chapterRow,
  createBook,
  openChapter,
  registerNewUser,
  serverChapterId,
  typeInEditor,
} from "./helpers";

/**
 * What an author sees when the server cannot store what they write.
 *
 * Sync is the only thing that carries a body to the server. If the canonical document is
 * one the server can neither read nor replace, every push is answered 500, and the edit
 * lives only in the browser. In production the editor once said "Saved" for two days over
 * exactly that.
 *
 * It was first told by an alert fed by the REST body save's receipt. The binder (P7d)
 * removed that save, the alert went with it, and the footer was back to "Saved". What says
 * it now is what says it for a held or never-synced book: "Saved on this device", for as
 * long as the server does not take the body (`sync::publish_bodies_kept`), and "Saved" only
 * once it has.
 */

/** The throwaway state directory the launch script published. */
function stateDir(): string {
  const file = path.join(__dirname, "..", ".e2e-state");
  return fs.readFileSync(file, "utf8").trim();
}

/**
 * Make every canonical body unreadable, and keep it that way.
 *
 * The corruption is the production shape (a document in a projection this build cannot
 * open). Dropping write permission on the store afterwards is what makes the test
 * deterministic rather than a race: the server takes an unreadable document as absent, so
 * the client's next push would otherwise replace it and repair the very condition under
 * test.
 */
function breakCanonicalStore(): string {
  const crdt = path.join(stateDir(), "crdt");
  for (const name of fs.readdirSync(crdt)) {
    if (name.includes("chapter%3A") && name.endsWith("snapshot")) {
      fs.writeFileSync(path.join(crdt, name), "a blob from before a CRDT change");
    }
  }
  fs.chmodSync(crdt, 0o555);
  return crdt;
}

const saveIndicator = (page: Page) => page.locator(".editor-layout .save-indicator");

interface Broken {
  page: Page;
  /** The chapter as the server gives it. */
  onServer: () => Promise<string>;
  /** Let the server store again. The body it holds stays unreadable until it is replaced. */
  mend: () => void;
}

/**
 * A chapter whose first paragraph the server has, and whose every later word it cannot
 * store, the footer having said so.
 */
async function writtenAfterTheBreak(
  browser: Browser,
  baseURL: string,
  then: (broken: Broken) => Promise<void>,
) {
  // Sync on, said out loud: a device with it off says "on this device" for its own reason.
  const context = await browser.newContext();
  await context.addInitScript(() => {
    window.localStorage.setItem("plotweb_sync", "1");
  });
  const page = await context.newPage();
  await page.goto(baseURL);

  await registerNewUser(page);
  const bookId = await createBook(page, "Degraded Save");
  await addChapter(page, "One");
  await openChapter(page, "One");
  const chapterId = await serverChapterId(page, bookId, "One");
  const onServer = async () => {
    const reply = await page.request.get(`/api/books/${bookId}/chapters/${chapterId}`);
    return reply.ok() ? ((await reply.json()).content as string) : `HTTP ${reply.status()}`;
  };
  await typeInEditor(page, "the first paragraph");
  await expect(saveIndicator(page)).toHaveText("Saved", { timeout: 15_000 });
  await expect.poll(onServer, { timeout: 15_000 }).toContain("the first paragraph");

  const crdt = breakCanonicalStore();
  const mend = () => fs.chmodSync(crdt, 0o755);
  try {
    // On from where the caret is (`typeInEditor` presses in the middle of the text first).
    await page.keyboard.type(" and more written after the break");
    // The point: the author is told that this writing is not where they think it is.
    await expect(saveIndicator(page)).toHaveText("Saved on this device", { timeout: 20_000 });
    await then({ page, onServer, mend });
  } finally {
    mend();
    await context.close();
  }
}

test("a body the server cannot store is said to be on this device only, until it is stored", async ({
  browser,
  baseURL,
}) => {
  test.setTimeout(120_000);
  await writtenAfterTheBreak(browser, baseURL!, async ({ page, onServer, mend }) => {
    // Not taken back by a later save that reached nothing either.
    await page.keyboard.type(" and more again");
    await page.waitForTimeout(6000);
    await expect(saveIndicator(page)).toHaveText("Saved on this device");
    expect(await onServer(), "the footer is right: the server has none of it").not.toContain(
      "written after the break",
    );

    // The server can store again: the text goes by itself (the engine's backoff), and only
    // then does the footer say so.
    mend();
    await expect(saveIndicator(page)).toHaveText("Saved", { timeout: 60_000 });
    expect(await onServer()).toContain(
      "the first paragraph and more written after the break and more again",
    );
  });
});

test("writing the server could not store survives a reload, and reaches it once it can", async ({
  browser,
  baseURL,
}) => {
  test.setTimeout(120_000);
  await writtenAfterTheBreak(browser, baseURL!, async ({ page, onServer, mend }) => {
    // The project does not open while the server cannot read one of its bodies (its chapter
    // list is refused whole), so the words can only be looked for after that. This tab holds
    // no copy in memory any more: what comes back, comes from the device's store.
    await page.reload();
    await expect(page.getByText("This project could not be loaded").first()).toBeVisible();
    mend();
    await expect(chapterRow(page, "One")).toBeVisible({ timeout: 60_000 });
    await openChapter(page, "One");
    await expect(page.locator("#editor-main [data-pm-editor]")).toContainText(
      "the first paragraph and more written after the break",
    );
    await expect.poll(onServer, { timeout: 30_000 }).toContain("written after the break");
  });
});
