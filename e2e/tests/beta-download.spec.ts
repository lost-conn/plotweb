import { inflateRawSync } from "zlib";
import { readFileSync } from "fs";
import { expect, Page, test } from "@playwright/test";
import { createBook, openBetaReadersPane, registerNewUser } from "./helpers";
import { stopAt } from "./binder-helpers";
import { asReader, openContents } from "./reader-helpers";

/** "Allow downloads" on a beta link: the author's switch, and what the reader saves. */

/** The text of every file in a zip, by name (read from its central directory). */
function unzip(path: string): Record<string, string> {
  const zip = readFileSync(path);
  const files: Record<string, string> = {};
  let at = zip.readUInt32LE(zip.lastIndexOf(Buffer.from("PK\x05\x06", "latin1")) + 16);
  while (zip.readUInt32LE(at) === 0x02014b50) {
    const [method, size] = [zip.readUInt16LE(at + 10), zip.readUInt32LE(at + 20)];
    const [name, extra, note] = [zip.readUInt16LE(at + 28), zip.readUInt16LE(at + 30), zip.readUInt16LE(at + 32)];
    const local = zip.readUInt32LE(at + 42);
    const start = local + 30 + zip.readUInt16LE(local + 26) + zip.readUInt16LE(local + 28);
    const data = zip.subarray(start, start + size);
    files[zip.toString("utf8", at + 46, at + 46 + name)] = (method === 8 ? inflateRawSync(data) : data).toString("utf8");
    at += 46 + name + extra + note;
  }
  return files;
}

async function chapter(page: Page, bookId: string, title: string, text: string) {
  const made = await page.request.post(`/api/books/${bookId}/chapters`, { data: { title } });
  expect(made.status()).toBe(201);
  const { id } = await made.json();
  const content = JSON.stringify({ type: "doc", content: [{ type: "paragraph", content: [{ type: "text", text }] }] });
  expect((await page.request.put(`/api/books/${bookId}/chapters/${id}`, { data: { content } })).ok()).toBe(true);
}

test("the author allows downloads, the reader saves the book, the author stops it", async ({ page, browser }) => {
  test.setTimeout(90_000);
  await registerNewUser(page);
  const bookId = await createBook(page, "Salt Road");
  // Through REST, so the page is opened on them (a chapter's text belongs to sync after).
  await page.goto("/");
  await chapter(page, bookId, "Harbour", "Salt on the wind.");
  await chapter(page, bookId, "Inland", "The road climbs.");
  await page.goto(`/project/${bookId}`);
  await openBetaReadersPane(page);

  // Made with it off, limited to the first chapter.
  const sheet = page.locator(".pw-sheet-body:visible");
  await page.getByRole("button", { name: "Create Link" }).click();
  await sheet.locator("input[placeholder='e.g. Alice, Book Club, etc.']").fill("Wren");
  await stopAt(page, "beta-stop", "Harbour");
  await sheet.getByRole("button", { name: "Create" }).click();
  const card = page.locator(".beta-link-card");
  await expect(card).toContainText("Wren");
  await expect(card).not.toContainText("Downloads on");
  const [{ token }] = await (await page.request.get(`/api/books/${bookId}/beta-links`)).json();

  const { context, reader } = await asReader(browser, token);
  const control = reader.locator("#reader-download");
  await openContents(reader);
  await expect(control).toHaveCount(0);

  const set = async () => {
    await card.locator(".beta-link-header .rinch-action-icon").nth(0).click();
    await sheet.getByRole("checkbox", { name: "Allow downloads" }).click();
    await sheet.getByRole("button", { name: "Save" }).click();
    await expect(sheet).toHaveCount(0);
  };
  await set();
  await expect(card).toContainText("Downloads on");

  await reader.reload();
  await openContents(reader);
  const button = control.getByRole("button", { name: "Download as EPUB" });
  await expect(button).toBeVisible();

  // By keyboard.
  await button.focus();
  const saving = reader.waitForEvent("download");
  await reader.keyboard.press("Enter");
  const saved = await saving;
  expect(saved.suggestedFilename()).toBe("salt-road.epub");
  const files = unzip((await saved.path())!);
  expect(files["mimetype"]).toBe("application/epub+zip");
  const text = Object.values(files).join("\n");
  expect(text).toContain("Salt on the wind.");
  expect(text).toContain("Harbour");
  expect(text).not.toContain("Inland");
  expect(text).not.toContain("The road climbs.");
  await expect(button).toBeEnabled();

  // On a phone.
  await reader.setViewportSize({ width: 375, height: 812 });
  await reader.reload();
  await openContents(reader);
  await expect(button).toBeInViewport();
  const again = reader.waitForEvent("download");
  await button.click();
  expect((await again).suggestedFilename()).toBe("salt-road.epub");

  // Off again: an open page is refused in plain words, the next has no button.
  await set();
  await expect(card).not.toContainText("Downloads on");
  await button.click();
  await expect(control.locator(".reader-download-said")).toContainText("not allowed downloads");
  await reader.reload();
  await openContents(reader);
  await expect(control).toHaveCount(0);
  await context.close();
});
