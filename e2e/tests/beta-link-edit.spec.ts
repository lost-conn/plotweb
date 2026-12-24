import { test, expect, Page } from "@playwright/test";
import { createBook, openBetaReadersPane, registerNewUser } from "./helpers";

/**
 * A beta link tied to an account keeps its username (and everything else not touched)
 * through the edit dialog and the pause toggle.
 */

async function serverLink(page: Page, bookId: string) {
  const resp = await page.request.get(`/api/books/${bookId}/beta-links`);
  return ((await resp.json()) as Array<Record<string, unknown>>)[0];
}

test("editing or pausing a reader keeps their username", async ({ page }) => {
  const reader = await registerNewUser(page);
  await registerNewUser(page);
  const bookId = await createBook(page, "Shared Novel");
  const made = await page.request.post(`/api/books/${bookId}/beta-links`, {
    data: { reader_name: "Wren", username: reader.username, max_chapter_index: 1, pinned_commit: "HEAD" },
  });
  expect(made.status()).toBe(201);

  const card = page.locator(".beta-link-card");
  const sheet = page.locator(".pw-sheet-body:visible");
  const username = sheet.locator("input[placeholder='Attach to a registered user']");
  const edit = () => card.locator(".beta-link-header .rinch-action-icon").nth(0).click();
  const toggle = () => card.locator(".beta-link-header .rinch-action-icon").nth(2).click();
  const save = async () => {
    await sheet.getByRole("button", { name: "Save" }).click();
    await expect(sheet).toHaveCount(0);
  };
  const reopen = async () => {
    await page.reload();
    await openBetaReadersPane(page);
  };
  const kept = { username: reader.username, max_chapter_index: 1 };

  await reopen();
  await expect(card).toContainText(`@${reader.username}`);

  // Change something else in the dialog.
  await edit();
  await expect(username).toHaveValue(reader.username);
  await sheet.locator("input[placeholder='e.g. Alice, Book Club, etc.']").fill("Wren Two");
  await save();
  await expect.poll(async () => (await serverLink(page, bookId)).reader_name).toBe("Wren Two");
  expect(await serverLink(page, bookId)).toMatchObject(kept);
  expect((await serverLink(page, bookId)).pinned_commit).toBeTruthy();
  await reopen();
  await expect(card).toContainText("Wren Two");
  await expect(card).toContainText(`@${reader.username}`);
  await edit();
  await expect(username).toHaveValue(reader.username);
  await sheet.getByRole("button", { name: "Cancel" }).click();

  // Pause, then resume.
  for (const active of [false, true]) {
    await toggle();
    await expect.poll(async () => (await serverLink(page, bookId)).active).toBe(active);
    expect(await serverLink(page, bookId)).toMatchObject(kept);
    expect((await serverLink(page, bookId)).pinned_commit).toBeTruthy();
    await reopen();
    await expect(card).toContainText(`@${reader.username}`);
    await expect(card.getByText("Inactive")).toHaveCount(active ? 0 : 1);
  }

  // Emptying the field on purpose still detaches.
  await edit();
  await username.fill("");
  await save();
  await expect.poll(async () => (await serverLink(page, bookId)).username ?? null).toBeNull();
  expect(await serverLink(page, bookId)).toMatchObject({ max_chapter_index: 1 });
  await reopen();
  await expect(card).not.toContainText(`@${reader.username}`);
});
