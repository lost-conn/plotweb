import { test, expect, Page } from "@playwright/test";
import { typeInEditor } from "./helpers";
import { NEEDS_CUTOVER, binderBook, binderReset, menu, row, serverSections, toast, typeTitle } from "./binder-helpers";

/**
 * Phase P, P7c, §4's History gaps on a binder book: a restore the server refuses says
 * why in the dialog (its 409 text, or a plain line for anything else) and the dialog
 * stays open; and a restore that keeps text aside (here a chapter cut to the notes)
 * shows "1 passage kept aside" on the checkpoint taken before it, read-only, with Copy
 * text. After a restore, Find still searches a nested scene's text (the page re-reads
 * `/sections`, not `/chapters`).
 */

test.skip(!process.env.PLOTWEB_E2E_CUTOVER, NEEDS_CUTOVER);
test.afterEach(() => binderReset());

const BOOK = [
  { title: "One", paragraphs: ["The first chapter."] },
  { title: "Two", paragraphs: ["Cutwater words live here."] },
];

type Entry = { oid: string; message: string };

async function history(page: Page, bookId: string): Promise<Entry[]> {
  const res = await page.request.get(`/api/books/${bookId}/history`);
  return res.ok() ? ((await res.json()) as Entry[]) : [];
}

async function openHistory(page: Page) {
  await page.locator('.ws-tools .tool[data-tip="History"]').click();
  await expect(page.locator(".chapters-pane").getByRole("button", { name: "Restore" }).first()).toBeVisible({ timeout: 15_000 });
}

test("a refused restore says why in the dialog; a restore's aside text is shown", async ({ page }) => {
  test.setTimeout(300_000);
  const bookId = await binderBook(page, "Restore Bay", BOOK);
  // A nested scene with text, in every version.
  await menu(page, "One", "New chapter inside");
  await typeTitle(page, "Tidewrack");
  await row(page, "Tidewrack").locator(".brow").click();
  await expect(page.locator(".editor-title-input input")).toHaveValue("Tidewrack");
  await typeInEditor(page, "A kittiwake on the groyne.");
  await expect.poll(() => serverSections(page, bookId), { timeout: 30_000 }).toEqual(["One", "Tidewrack", "Two"]);
  // The first checkpoint lands once the book has been idle (checkpoint::IDLE).
  await expect.poll(async () => (await history(page, bookId)).length, { timeout: 120_000, intervals: [3_000] }).toBeGreaterThan(0);
  const first = (await history(page, bookId))[0].oid;

  // Cut Two to the notes, and wait for that to be checkpointed too.
  await menu(page, "Two", "Cut to notes");
  await expect(toast(page)).toContainText("Moved out of Restore Bay.");
  await expect.poll(() => serverSections(page, bookId), { timeout: 30_000 }).toEqual(["One", "Tidewrack"]);
  await expect.poll(async () => (await history(page, bookId))[0]?.oid, { timeout: 120_000, intervals: [3_000] }).not.toBe(first);

  // Refusals, answered by the server's stand-in: 409 shows its text, 500 a plain line.
  await openHistory(page);
  const confirm = () => page.locator(".rinch-modal__body:visible").getByRole("button", { name: "Restore", exact: true });
  await page.route(/\/history\/[^/]+\/restore$/, (r) =>
    r.fulfill({ status: 409, contentType: "application/json", body: JSON.stringify({ error: "This version has nested parts this book cannot take." }) }),
  );
  await page.locator(".chapters-pane").getByRole("button", { name: "Restore" }).last().click();
  await confirm().click();
  await expect(page.locator(".restore-error")).toHaveText("This version has nested parts this book cannot take.");
  await page.unroute(/\/history\/[^/]+\/restore$/);
  await page.route(/\/history\/[^/]+\/restore$/, (r) => r.fulfill({ status: 500, contentType: "application/json", body: "{}" }));
  await confirm().click();
  await expect(page.locator(".restore-error")).toHaveText(
    "This version could not be restored. Nothing was changed; try again in a moment.",
  );
  await page.unroute(/\/history\/[^/]+\/restore$/);

  // The real restore of the first version: Two comes back, and its text as it stood in
  // the notes is kept aside on the checkpoint taken just before.
  await confirm().click();
  await expect(page.locator(".restore-error")).toHaveCount(0);
  await expect.poll(() => serverSections(page, bookId), { timeout: 30_000 }).toEqual(["One", "Tidewrack", "Two"]);

  // Without a reload, Find searches the nested scene's text.
  await row(page, "Two").locator(".brow").click();
  await expect(page.locator(".editor-title-input input")).toHaveValue("Two");
  await page.keyboard.press("Control+Shift+F");
  await expect(page.locator(".find-panel")).toBeVisible();
  await page.locator("#find-query").fill("kittiwake");
  await expect(
    page.locator(".find-panel .find-group").filter({ has: page.locator(".find-group-title", { hasText: "Tidewrack" }) }),
  ).toBeVisible({ timeout: 15_000 });

  await page.reload();
  await openHistory(page);
  const rows = page.locator(".chapters-pane").getByRole("button", { name: "Preview" });
  const n = await rows.count();
  let found = false;
  for (let i = 0; i < n && !found; i++) {
    await rows.nth(i).click();
    const toggle = page.locator(".history-aside-toggle");
    try {
      await expect(toggle).toBeVisible({ timeout: 4_000 });
      found = true;
    } catch {
      await page.locator(".chapters-pane").getByRole("button", { name: "Hide" }).first().click();
    }
  }
  expect(found, "a checkpoint shows the passage kept aside").toBe(true);
  await expect(page.locator(".history-aside-toggle")).toContainText("1 passage kept aside");
  await page.locator(".history-aside-toggle").click();
  await expect(page.locator(".history-aside-passage")).toContainText("Two");
  await expect(page.locator(".history-aside-text")).toContainText("Cutwater words live here.");
  await expect(page.locator(".history-aside-passage").getByText("Copy text")).toBeVisible();
});
