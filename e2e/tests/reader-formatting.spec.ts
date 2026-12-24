import { test, expect } from "@playwright/test";
import { addChapter, createBook, openChapter, registerNewUser, typeInEditor } from "./helpers";

// What the reader shows is sanitised (`pages/sanitize.rs`): the editor's own formatting
// has to come through it.
test("a code block and coloured and highlighted words reach the reader", async ({ page }) => {
  await registerNewUser(page);
  const bookId = await createBook(page, "Formatting");
  await addChapter(page, "Chapter One");
  await openChapter(page, "Chapter One");
  await typeInEditor(page, "Opening line. ");

  // No toolbar button sets a colour: it arrives by paste, as an author's would.
  await page.evaluate(() => {
    const data = new DataTransfer();
    data.setData(
      "text/html",
      '<p><span style="color: #cc0000">Red words.</span> <mark style="background-color: #ffee00">Lit words.</mark></p>' +
        "<pre>let tide = out;</pre><p>Closing line.</p>",
    );
    data.setData("text/plain", "Red words. Lit words. let tide = out; Closing line.");
    document.activeElement!.dispatchEvent(new ClipboardEvent("paste", { clipboardData: data, bubbles: true, cancelable: true }));
  });
  const editor = page.locator("#editor-main [data-pm-editor]");
  await expect(editor.locator("pre")).toContainText("let tide = out;");
  await expect
    .poll(
      async () => {
        const sections = (await (await page.request.get(`/api/books/${bookId}/sections`)).json()) as { content: string }[];
        return sections[0]?.content ?? "";
      },
      { timeout: 20_000 },
    )
    .toContain("Closing line.");

  await page.goto(`/preview/${bookId}`);
  const item = page.locator(".reader-chapter-item", { hasText: "Chapter One" });
  if (!(await item.isVisible().catch(() => false))) {
    await page.locator(".reader-topbar .rinch-action-icon").first().click();
  }
  await item.click();

  const reader = page.locator("#reader-content");
  await expect(reader.locator("pre")).toHaveText("let tide = out;");
  await expect(reader.locator("span", { hasText: "Red words." }).last()).toHaveCSS("color", "rgb(204, 0, 0)");
  await expect(reader.locator("mark", { hasText: "Lit words." })).toHaveCSS("background-color", "rgb(255, 238, 0)");
});
