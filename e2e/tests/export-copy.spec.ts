import { test, expect, Page } from "@playwright/test";
import { addChapter, createBook, openBetaReadersPane, registerNewUser } from "./helpers";

/**
 * Getting things out of the app: the export dialog's download, a beta link's Copy button
 * (which says whether it copied), and a link made or saved with no name, which says so.
 */

async function readers(page: Page): Promise<string> {
  await registerNewUser(page);
  const bookId = await createBook(page, "Tide Tables");
  const made = await page.request.post(`/api/books/${bookId}/beta-links`, { data: { reader_name: "Wren" } });
  expect(made.status()).toBe(201);
  await page.reload();
  await openBetaReadersPane(page);
  return bookId;
}

const links = async (page: Page, bookId: string) =>
  (await (await page.request.get(`/api/books/${bookId}/beta-links`)).json()) as Array<Record<string, string>>;

test("copying a beta link puts its address on the clipboard and says so", async ({ page, context }) => {
  await context.grantPermissions(["clipboard-read", "clipboard-write"]);
  const bookId = await readers(page);
  const card = page.locator(".beta-link-card");
  const button = card.getByRole("button", { name: "Copy the link for Wren" });

  await button.click();
  await expect(button).toHaveText("Copied");
  await expect(card.getByRole("status")).toHaveText("Copied the link for Wren");
  const [{ token }] = await links(page, bookId);
  expect(await page.evaluate(() => navigator.clipboard.readText())).toBe(`http://localhost:3000/read/${token}`);
  // Briefly.
  await expect(button).toHaveText("");
  await expect(card.getByRole("status")).toHaveText("");

  // Refused: never claimed, and the address is there to copy by hand.
  await page.evaluate(() => {
    navigator.clipboard.writeText = () => Promise.reject(new Error("no"));
  });
  await button.click();
  await expect(card.getByRole("alert")).toContainText("Couldn't copy the link here");
  await expect(card.locator(".beta-link-url")).toHaveText(`http://localhost:3000/read/${token}`);
  await expect(button).toHaveText("");
  await expect(card.getByRole("status")).toHaveText("");
});

test("a link with no name says what is missing and takes the keyboard to the field", async ({ page }) => {
  const bookId = await readers(page);
  const sheet = page.locator(".pw-sheet-body:visible");
  const name = sheet.locator("input[placeholder='e.g. Alice, Book Club, etc.']");
  const missing = sheet.getByRole("alert").filter({ hasText: "Give the reader a name." });

  await page.getByRole("button", { name: "Create Link" }).click();
  await name.fill("   ");
  await sheet.getByRole("button", { name: "Create", exact: true }).click();
  await expect(missing).toBeVisible();
  await expect(name).toBeFocused();
  expect(await links(page, bookId)).toHaveLength(1);
  // Typing takes the line away.
  await name.pressSequentially("Bo");
  await expect(missing).toHaveCount(0);
  await sheet.getByRole("button", { name: "Cancel" }).click();

  // The sheet opens without it next time.
  await page.getByRole("button", { name: "Create Link" }).click();
  await sheet.getByRole("button", { name: "Create", exact: true }).click();
  await expect(missing).toBeVisible();
  await sheet.getByRole("button", { name: "Cancel" }).click();
  await page.getByRole("button", { name: "Create Link" }).click();
  await expect(name).toHaveValue("");
  await expect(missing).toHaveCount(0);
  await sheet.getByRole("button", { name: "Cancel" }).click();

  // The edit sheet too.
  await page.locator(".beta-link-card").getByRole("button", { name: "Edit the link for Wren" }).click();
  await name.fill("");
  await sheet.getByRole("button", { name: "Save" }).click();
  await expect(missing).toBeVisible();
  await expect(name).toBeFocused();
  expect((await links(page, bookId))[0].reader_name).toBe("Wren");
});

test("the export dialog downloads the file and closes, and shows a refusal", async ({ page }) => {
  await registerNewUser(page);
  const bookId = await createBook(page, "Tide Tables");
  await addChapter(page, "Low water");
  // The export is the server's: wait for it to have the chapter.
  await expect
    .poll(async () => ((await (await page.request.get(`/api/books/${bookId}/sections`)).json()) as unknown[]).length, {
      timeout: 30_000,
    })
    .toBe(1);
  await page.locator("#binder .brow-wrap.ms .brow").click();
  const open = () => page.locator("#manuscript-view").getByRole("button", { name: "Export" }).click();
  const sheet = page.locator(".pw-sheet-body:visible");

  await open();
  const [download] = await Promise.all([
    page.waitForEvent("download"),
    sheet.getByRole("button", { name: "Export 1 chapters" }).click(),
  ]);
  expect(download.suggestedFilename()).toMatch(/\.md$/);
  await expect(sheet).toHaveCount(0);

  await page.route("**/export?**", (route) =>
    route.fulfill({ status: 500, contentType: "application/json", body: JSON.stringify({ error: "The export failed." }) }),
  );
  await open();
  await sheet.getByRole("button", { name: "Export 1 chapters" }).click();
  await expect(sheet.getByRole("alert")).toHaveText("The export failed.");
  await expect(sheet.getByRole("button", { name: "Export 1 chapters" })).toBeVisible();
});
