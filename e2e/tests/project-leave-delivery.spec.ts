import { test, expect, Page } from "@playwright/test";
import * as fs from "fs";
import * as path from "path";
import {
  addChapter,
  createBook,
  createNote,
  isProjectBook,
  openChapter,
  registerNewUser,
  serverNotes,
  typeInEditor,
} from "./helpers";

/**
 * A structure edit on a project-backed book must reach the server even if the page
 * that made it is reloaded or closed before it was sent.
 *
 * On a project-backed book (every book in production since the P4 flip) a chapter or note
 * made on the device travels only in the `project:` exchange — no REST write since P3 —
 * and only an open book runs that exchange. What a reload leaves unsent is kept in the
 * device's store (`_unsent/project:{id}`), and a page that does not open the book sends
 * it from there (`sync.rs`, "Delivering a closed book's project"): read-only, so what the
 * author finds on reopening is exactly what this device held. An answer that needs the
 * open book (a 409's rescue) or an update (426) leaves the work here, waiting.
 *
 * Offline makes the window deterministic: the push meets the network and backs off,
 * and the author reloads onto the dashboard before the retry.
 *
 * Project-backed books only: elsewhere the note is a REST create, which offline refuses.
 */

const PROJECT_SYNC = /\/sync\/project:/;

/** A new project-backed book, open; skips the test on a server that makes another kind. */
async function projectBook(page: Page, title: string): Promise<string> {
  test.setTimeout(90_000);
  await registerNewUser(page);
  const answers = projectAnswers(page);
  const bookId = await createBook(page, title);
  test.skip(
    !(await isProjectBook(page, bookId)),
    "the note travels in the project only on a project-backed book",
  );
  // This device holds the project and has synced it once: a test that goes offline before
  // that has a book still waiting for its structure, which takes no edits.
  await expect.poll(() => answers, { message: "the project's first sync" }).toContain(200);
  return bookId;
}

/** Run `edit` with the network gone, then load the dashboard with it back. */
async function editOfflineThenLeave(page: Page, edit: () => Promise<void>) {
  await page.context().setOffline(true);
  await edit();
  // The project push has met the network and backed off.
  await page.waitForTimeout(2_000);
  await page.context().setOffline(false);
  await toDashboard(page);
}

/** Load the dashboard afresh: the tab reloaded, or closed and opened again. */
async function toDashboard(page: Page) {
  await page.goto("/");
  await expect(page.locator(".shelf .bk").first()).toBeVisible();
}

async function noteTitles(page: Page, bookId: string): Promise<string[]> {
  const r = await page.request.get(`/api/books/${bookId}/notes`);
  return ((await r.json()) as { notes: Array<{ title: string }> }).notes.map((n) => n.title);
}

/** The server's text of the chapter titled `title`. */
async function chapterText(page: Page, bookId: string, title: string): Promise<string> {
  const r = await page.request.get(`/api/books/${bookId}/chapters`);
  const made = ((await r.json()) as Array<{ id: string; title: string }>).find((c) => c.title === title);
  if (!made) return "not on the server";
  const body = await page.request.get(`/api/books/${bookId}/chapters/${made.id}`);
  return JSON.stringify((await body.json()).content ?? "");
}

/** The documents this device's store still marks unsent. */
async function unsentLabels(page: Page): Promise<string[]> {
  return page.evaluate(async () => {
    const found: string[] = [];
    for (const { name } of await indexedDB.databases()) {
      const db = await new Promise<IDBDatabase>((ok, no) => {
        const open = indexedDB.open(name!);
        open.onsuccess = () => ok(open.result);
        open.onerror = () => no(open.error);
      });
      for (const store of Array.from(db.objectStoreNames)) {
        const keys = await new Promise<IDBValidKey[]>((ok, no) => {
          const all = db.transaction(store).objectStore(store).getAllKeys();
          all.onsuccess = () => ok(all.result);
          all.onerror = () => no(all.error);
        });
        for (const k of keys) {
          if (String(k).startsWith("_unsent/")) found.push(String(k).slice("_unsent/".length));
        }
      }
      db.close();
    }
    return found;
  });
}

/** The statuses the project exchange answers on this page, as they arrive. */
function projectAnswers(page: Page): number[] {
  const seen: number[] = [];
  page.on("response", (r) => {
    if (PROJECT_SYNC.test(r.url()) && r.request().method() === "POST") seen.push(r.status());
  });
  return seen;
}

test("a note made just before the page reloads reaches the server without reopening the book", async ({
  page,
}) => {
  const bookId = await projectBook(page, "Leaving Early");
  await editOfflineThenLeave(page, () => createNote(page, "Made in passing"));

  // Whether the note leaves this device must not depend on the author reopening the book.
  await expect
    .poll(() => noteTitles(page, bookId), {
      message: "the note made on this device, on the server",
      timeout: 45_000,
    })
    .toContain("Made in passing");
  // Confirmed: nothing is left to send, and a later page load sends nothing.
  await expect.poll(() => unsentLabels(page)).not.toContain(`project:${bookId}`);
  const answers = projectAnswers(page);
  await toDashboard(page);
  await page.waitForTimeout(3_000);
  expect(answers).toEqual([]);
});

test("a note made inside the push debounce survives an immediate reload the same way", async ({ page }) => {
  const bookId = await projectBook(page, "Leaving At Once");
  await createNote(page, "Made and left");
  await toDashboard(page);
  await expect
    .poll(() => noteTitles(page, bookId), { timeout: 45_000 })
    .toContain("Made and left");
});

test("a chapter made and written offline arrives with its text, not empty", async ({ page }) => {
  const bookId = await projectBook(page, "Leaving With Words");
  await editOfflineThenLeave(page, async () => {
    await addChapter(page, "On the train");
    await openChapter(page, "On the train");
    await typeInEditor(page, "Written between two stations.");
  });

  await expect
    .poll(() => chapterText(page, bookId, "On the train"), { timeout: 45_000 })
    .toContain("Written between two stations.");
});

test("a chapter whose text was cut off after its project landed still arrives in full", async ({ page }) => {
  const bookId = await projectBook(page, "Leaving Twice");
  const BODY_SYNC = /\/sync\/chapter:/;
  await page.route(BODY_SYNC, (route) => route.abort());
  await editOfflineThenLeave(page, async () => {
    await addChapter(page, "Cut off");
    await openChapter(page, "Cut off");
    await typeInEditor(page, "The second half of the trip.");
  });
  // The project lands; the text does not.
  await expect.poll(() => unsentLabels(page), { timeout: 45_000 }).not.toContain(`project:${bookId}`);
  expect(await chapterText(page, bookId, "Cut off")).not.toContain("second half");
  expect((await unsentLabels(page)).filter((l) => l.startsWith("chapter:"))).toHaveLength(1);

  // The next page load, still on the dashboard, has only the text left to send.
  await page.unrouteAll({ behavior: "ignoreErrors" });
  await toDashboard(page);
  await expect
    .poll(() => chapterText(page, bookId, "Cut off"), { timeout: 45_000 })
    .toContain("The second half of the trip.");
  await expect.poll(() => unsentLabels(page)).toEqual([]);
});

test("a push the server refuses waits on the device until the book is opened", async ({ page }) => {
  const bookId = await projectBook(page, "Refused While Closed");
  let refusals = 0;
  let canonicalReads = 0;
  await page.context().setOffline(true);
  await createNote(page, "Kept here");
  await page.waitForTimeout(2_000);
  // From here the server refuses the push: only the dashboard's, since the page that
  // made the note never gets to try again.
  await page.route(PROJECT_SYNC, async (route) => {
    if (route.request().method() !== "POST") {
      canonicalReads += 1;
      return route.continue();
    }
    refusals += 1;
    return route.fulfill({
      status: 409,
      contentType: "application/json",
      body: JSON.stringify({ error: "invalid_project_write", reason: "node nowhere: refused" }),
    });
  });
  await page.context().setOffline(false);
  await toDashboard(page);
  await expect.poll(() => refusals, { timeout: 20_000 }).toBe(1);
  await page.waitForTimeout(4_000);
  expect(refusals, "not tried again while the book is closed").toBe(1);
  expect(canonicalReads, "the server's copy is not fetched to replace this one").toBe(0);
  expect(await unsentLabels(page)).toContain(`project:${bookId}`);
  expect(await noteTitles(page, bookId)).not.toContain("Kept here");

  // Opened again, the book's own exchange carries it.
  await page.unrouteAll({ behavior: "ignoreErrors" });
  await page.goto(`/project/${bookId}`);
  await serverNotes(page, bookId, ["Kept here"]);
  await expect.poll(() => unsentLabels(page)).not.toContain(`project:${bookId}`);
});

test("a book that needs a newer PlotWeb is held, not pushed, from the dashboard too", async ({ page }) => {
  const bookId = await projectBook(page, "Held While Closed");
  const gate = path.join(
    fs.readFileSync(path.join(__dirname, "..", ".e2e-state"), "utf8").trim(),
    "require-schema",
  );
  try {
    await page.context().setOffline(true);
    await createNote(page, "Waiting for the update");
    await page.waitForTimeout(2_000);
    fs.writeFileSync(gate, `${bookId}=99\n`);
    await page.context().setOffline(false);
    const answers = projectAnswers(page);
    await toDashboard(page);
    await expect.poll(() => answers, { timeout: 20_000 }).toEqual([426]);
    await page.waitForTimeout(4_000);
    expect(answers, "one answer holds the book").toEqual([426]);
    expect(await unsentLabels(page)).toContain(`project:${bookId}`);

    // Opening it in the same session shows the hold, and still sends nothing.
    await page.locator(".shelf .bk .bk-jacket").first().click();
    await expect(page.locator(".upgrade-banner")).toBeVisible();
    expect(answers).toEqual([426]);
  } finally {
    fs.rmSync(gate, { force: true });
  }

  // Updated (here: the gate lifted) and started again, still on the dashboard.
  await toDashboard(page);
  await expect
    .poll(() => noteTitles(page, bookId), { timeout: 45_000 })
    .toContain("Waiting for the update");
});
