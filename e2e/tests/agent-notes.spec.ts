import { test, expect, Page } from "@playwright/test";
import { createBook, createNote, openNote, registerNewUser, serverNotes } from "./helpers";

/**
 * The author's agent writes in a note (`edit_note_text`, over `/api/mcp`) that the author
 * has open and is typing in. The server makes the edit on the stored document; the open
 * editor takes it in, is told to at once, and nothing either of them wrote is lost.
 */

const NOTE_EDITOR = "#note-editor-main [data-pm-editor]";

/** One tool call, as an MCP client sends it. Fails on a tool error. */
async function tool(page: Page, token: string, name: string, args: Record<string, unknown>): Promise<string[]> {
  const resp = await page.request.post("/api/mcp", {
    headers: { Authorization: `Bearer ${token}`, Accept: "application/json, text/event-stream" },
    data: { jsonrpc: "2.0", id: 1, method: "tools/call", params: { name, arguments: args } },
  });
  expect(resp.status()).toBe(200);
  const { result } = await resp.json();
  const texts = result.content.map((c: { text: string }) => c.text);
  expect(result.isError ?? false, texts.join("\n")).toBe(false);
  return texts;
}

test("an open note shows what the agent writes while the author types", async ({ page }) => {
  test.setTimeout(90_000);
  await registerNewUser(page);
  const book = await createBook(page, "The Salt Road");
  await createNote(page, "Tides");
  const [{ id: note }] = await serverNotes(page, book, ["Tides"]);
  const minted = await page.request.post("/api/tokens", { data: { label: "Claude", book_ids: [book] } });
  const { token } = await minted.json();
  const onServer = async () => (await tool(page, token, "read_note", { book_id: book, note_id: note }))[1];

  await openNote(page, "Tides");
  const editor = page.locator(NOTE_EDITOR);
  await editor.click();
  await page.keyboard.type("The tide turns twice a day.");
  await expect.poll(onServer, { timeout: 20_000 }).toBe("The tide turns twice a day.");

  // The author types on without a pause, at the end of the paragraph the agent changes.
  const mine = " Ada wrote that down in the year of the flood, and nobody has checked it since.";
  const typing = page.keyboard.type(mine, { delay: 60 });
  await page.waitForTimeout(500);
  await tool(page, token, "edit_note_text", {
    book_id: book,
    note_id: note,
    replace: { quote: "twice a day", with: "twice each day" },
  });
  await tool(page, token, "edit_note_text", { book_id: book, note_id: note, append: "Ask **Bo** about the mole." });
  // Said, and shown well before the open note's next look at the server (20 s).
  await expect(page.locator(".pane-toast")).toContainText("Claude (AI) wrote in the note “Tides”");
  await expect(editor).toContainText("Ask Bo about the mole.", { timeout: 8_000 });
  await typing;

  const whole = [`The tide turns twice each day.${mine}`, "Ask Bo about the mole."];
  await expect(editor.locator("p")).toHaveText(whole);
  await expect.poll(onServer, { timeout: 20_000 }).toBe(whole.join("\n\n"));

  // And it is what the note holds from now on.
  await page.reload();
  await openNote(page, "Tides");
  await expect(page.locator(`${NOTE_EDITOR} p`)).toHaveText(whole);
});
