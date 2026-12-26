import { test, expect, Browser, Page } from "@playwright/test";
import { createBook, createNote, importChapters, openChapter, registerNewUser, renameNote, seedLongChapter } from "./helpers";
import { binderBook, menu, row } from "./binder-helpers";
import { onePane } from "./panes-helpers";

/**
 * Phase P, P8b: the scene card in the manuscript editor (`docs/phase-p8-scene-card.md`
 * §1.1, §8). Every write is a native card op on the device's project, carried to the
 * server by sync; MCP's read tools show what the server holds.
 */

const BOOK = [
  { title: "Dawn", paragraphs: ["Ines counted the marker stones twice."] },
  { title: "Noon", paragraphs: ["The flats shimmered."] },
];

function card(page: Page) {
  return page.locator(".scene-card");
}

function chip(page: Page, field: string) {
  return card(page).locator(`.sc-full .sc-chip[data-field=${field}]`);
}

function picker(page: Page) {
  return page.locator(".sc-picker");
}

/** Open the empty `field`'s picker from its "+" chip (for the cast, "+ With"), then
 * pick `choice` (searching for it first when `search` is given). */
async function pick(page: Page, field: string, choice: string, opts: { search?: string } = {}) {
  await chip(page, field).locator(".sc-add").click();
  await expect(picker(page)).toBeVisible();
  if (opts.search !== undefined) {
    await picker(page).locator(".sc-search input").fill(opts.search);
  }
  await picker(page).locator(".sc-opt", { hasText: choice }).first().click();
  await expect(picker(page)).toBeHidden();
}

/** One MCP `tools/call` with only the bearer token (as feedback.spec.ts). */
async function mcp(page: Page, token: string, method: string, params: Record<string, unknown>) {
  return page.evaluate(
    async ({ token, method, params }) => {
      const r = await fetch("/api/mcp", {
        method: "POST",
        credentials: "omit",
        headers: {
          Authorization: "Bearer " + token,
          "Content-Type": "application/json",
          Accept: "application/json, text/event-stream",
        },
        body: JSON.stringify({ jsonrpc: "2.0", id: 1, method, params }),
      });
      return { status: r.status, body: await r.json() };
    },
    { token, method, params },
  );
}

async function mintToken(page: Page, bookId: string): Promise<string> {
  const minted = await page.request.post("/api/tokens", { data: { label: "Agent", book_ids: [bookId] } });
  expect(minted.ok()).toBeTruthy();
  return ((await minted.json()) as { token: string }).token;
}

/** The card the server holds for the section titled `title` (MCP `book_outline`). */
async function serverCard(page: Page, token: string, bookId: string, title: string) {
  const r = await mcp(page, token, "tools/call", { name: "book_outline", arguments: { book_id: bookId } });
  const outline = JSON.parse(r.body.result.content[0].text) as { chapters: Array<{ title: string; card?: any }> };
  return outline.chapters.find((c) => c.title === title)?.card ?? null;
}

async function secondDevice(browser: Browser, baseURL: string, username: string, password: string) {
  const context = await browser.newContext({ baseURL });
  const page = await context.newPage();
  await page.goto("/login");
  await page.locator("input[placeholder='Your username']").fill(username);
  await page.locator("input[placeholder='Your password']").fill(password);
  await page.getByRole("button", { name: "Sign in" }).click();
  await expect(page).toHaveURL(/\/$/, { timeout: 15_000 });
  return { context, page };
}

test("set every field, reload and see it; the server holds it; no REST structure write", async ({ page }) => {
  test.setTimeout(240_000);
  const writes: string[] = [];
  page.on("request", (r) => {
    if (r.method() !== "GET" && /\/api\/books\/[^/]+\/(chapters|notes)/.test(r.url())) writes.push(`${r.method()} ${r.url()}`);
  });
  const bookId = await binderBook(page, "Salt Road", BOOK);
  await createNote(page, "Ines Varga");
  await createNote(page, "The Salt Flats");
  await createNote(page, "Tamsin Holt");
  await openChapter(page, "Dawn");

  // An empty card is one quiet line of + chips; opening wrote nothing.
  await expect(card(page)).toBeVisible();
  await expect(chip(page, "pov")).toHaveText("+ POV");
  await expect(chip(page, "status")).toHaveText("+ Status");
  await expect(card(page).locator(".sc-full .sc-syn")).toHaveText("+ Synopsis");

  await pick(page, "pov", "Ines Varga", { search: "ines" });
  await expect(chip(page, "pov")).toContainText("Ines Varga");
  await pick(page, "setting", "The Salt Flats");
  await pick(page, "cast", "Tamsin Holt");
  // A new name makes a new entity note, as `$` does.
  await pick(page, "cast", "New note: Archivist", { search: "Archivist" });
  await expect(chip(page, "cast").filter({ hasText: "Archivist" })).toBeVisible();
  await expect(row(page, "Archivist")).toBeVisible();
  await pick(page, "status", "draft");
  await expect(chip(page, "status").locator(".sc-pill")).toHaveText("draft");
  await expect(chip(page, "status").locator(".sc-pill")).toHaveClass(/s-mid/);

  // When: the note time field.
  await chip(page, "when").locator(".sc-add").click();
  await picker(page).locator(".sc-when input").fill("1206");
  await picker(page).locator(".sc-when input").press("Enter");
  await expect(picker(page)).toBeHidden();
  await expect(chip(page, "when")).toContainText("1206");

  // The synopsis: typed with the editor open, none of it reaches the prose.
  await card(page).locator(".sc-full .sc-syn").click();
  const field = card(page).locator(".sc-full .sc-syn-input");
  await expect(field).toBeFocused();
  await page.keyboard.type("Ines recounts the stones and finds two missing.");
  await page.keyboard.press("Enter");
  await expect(card(page).locator(".sc-full .sc-syn")).toHaveText("Ines recounts the stones and finds two missing.");
  await expect(page.locator("#editor-main")).not.toContainText("recounts");

  // The binder row: a status dot, status and POV on hover.
  const dot = row(page, "Dawn").locator(".bdot");
  await expect(dot).toHaveClass(/s-mid/);
  await expect(dot).toHaveAttribute("title", /draft · POV Ines Varga/);

  // The manuscript view shows it as a card.
  await row(page, "Salt Road").locator(".brow").click();
  const tile = page.locator("#manuscript-outline .mv-card", { hasText: "Dawn" });
  await expect(tile).toContainText("Ines recounts the stones");
  await expect(tile.locator(".mv-card-pov")).toHaveText("Ines Varga");
  await expect(tile.locator(".sc-pill")).toHaveText("draft");

  // Sync carries it: the server's outline has every field.
  const token = await mintToken(page, bookId);
  await expect
    .poll(async () => JSON.stringify(await serverCard(page, token, bookId, "Dawn")), { timeout: 60_000 })
    .toContain("two missing");
  const held = await serverCard(page, token, bookId, "Dawn");
  expect(held.status).toBe("draft");
  expect(held.pov.title).toBe("Ines Varga");
  expect(held.setting.title).toBe("The Salt Flats");
  expect(held.cast.map((c: { title: string }) => c.title).sort()).toEqual(["Archivist", "Tamsin Holt"]);
  expect(held.when.text).toContain("1206");

  // Reload: all of it is still there.
  await page.reload();
  await openChapter(page, "Dawn");
  await expect(chip(page, "pov")).toContainText("Ines Varga");
  await expect(chip(page, "setting")).toContainText("The Salt Flats");
  await expect(chip(page, "cast").filter({ hasText: "Tamsin Holt" })).toBeVisible();
  await expect(chip(page, "status").locator(".sc-pill")).toHaveText("draft");
  await expect(card(page).locator(".sc-full .sc-syn")).toContainText("two missing");
  // Every card write went through the device's project: no REST structure write.
  expect(writes).toEqual([]);
});

test("a second device sees the card", async ({ page, browser, baseURL }) => {
  test.setTimeout(240_000);
  const creds = await registerNewUser(page);
  const bookId = await createBook(page, "Two Devices");
  await importChapters(page, bookId, BOOK);
  await page.goto(`/project/${bookId}`);
  await expect(row(page, "Noon")).toBeVisible({ timeout: 30_000 });
  await createNote(page, "Ines Varga");
  await openChapter(page, "Noon");
  await pick(page, "pov", "Ines Varga");
  await pick(page, "status", "revised");
  const token = await mintToken(page, bookId);
  await expect.poll(async () => (await serverCard(page, token, bookId, "Noon"))?.status, { timeout: 60_000 }).toBe("revised");

  const b = await secondDevice(browser, baseURL!, creds.username, creds.password);
  await b.page.goto(`/project/${bookId}`);
  await expect(row(b.page, "Noon")).toBeVisible({ timeout: 30_000 });
  await openChapter(b.page, "Noon");
  await expect(chip(b.page, "pov")).toContainText("Ines Varga", { timeout: 30_000 });
  await expect(chip(b.page, "status").locator(".sc-pill")).toHaveText("revised");
  await b.context.close();
});

test("the agent can read a card and cannot write one", async ({ page }) => {
  test.setTimeout(180_000);
  const bookId = await binderBook(page, "Agent Reads", BOOK);
  await createNote(page, "Ines Varga");
  await openChapter(page, "Dawn");
  await pick(page, "pov", "Ines Varga");
  await pick(page, "status", "idea");
  const token = await mintToken(page, bookId);
  await expect.poll(async () => (await serverCard(page, token, bookId, "Dawn"))?.status, { timeout: 60_000 }).toBe("idea");

  // No tool writes a card.
  const tools = await mcp(page, token, "tools/list", {});
  const names = (tools.body.result.tools as Array<{ name: string }>).map((t) => t.name);
  expect(names.some((n) => /card|scene|synopsis|status/i.test(n))).toBe(false);
  // The note tool refuses a scene (it is inside the manuscript): no title, no time.
  const sections = (await (await page.request.get(`/api/books/${bookId}/sections`)).json()) as Array<{ id: string; title: string }>;
  const dawn = sections.find((s) => s.title === "Dawn")!.id;
  const refused = await mcp(page, token, "tools/call", {
    name: "update_note",
    arguments: { book_id: bookId, note_id: dawn, title: "Agent was here" },
  });
  expect(refused.body.result.isError).toBe(true);
  const after = await serverCard(page, token, bookId, "Dawn");
  expect(after.status).toBe("idea");
  expect(after.pov.title).toBe("Ines Varga");
});

test("a POV chip opens its note, and Back returns to the scene at the same place", async ({ page }) => {
  test.setTimeout(180_000);
  // The one-pane page's Back (with split panes on, the chip opens the note beside: panes-once.spec.ts).
  await onePane(page);
  const bookId = await binderBook(page, "Long Road", []);
  await seedLongChapter(page, bookId, "The Long Chapter", 80);
  await page.goto(`/project/${bookId}`);
  await expect(row(page, "The Long Chapter")).toBeVisible({ timeout: 30_000 });
  await createNote(page, "Ines Varga");
  await openChapter(page, "The Long Chapter");
  await pick(page, "pov", "Ines Varga");

  const scroller = page.locator(".editor-layout .editor-scroll");
  await scroller.evaluate((el) => (el.scrollTop = 900));
  await expect.poll(() => scroller.evaluate((el) => el.scrollTop)).toBeGreaterThan(800);

  await chip(page, "pov").locator(".sc-val").click();
  await page.locator("#note-editor-main [data-pm-editor]").waitFor({ state: "visible", timeout: 15_000 });
  await expect(page.locator(".note-editor-topbar-left")).toContainText("Ines Varga");

  // The note editor's back arrow.
  await page.locator(".note-editor-topbar-left .rinch-action-icon").first().click();
  await expect(page.locator("#editor-main [data-pm-editor]")).toBeVisible();
  await expect(card(page)).toBeVisible();
  await expect.poll(() => scroller.evaluate((el) => Math.round(el.scrollTop)), { timeout: 5_000 }).toBeGreaterThan(800);
});

test("a trashed POV note shows in the trash, and Restore brings it back", async ({ page }) => {
  test.setTimeout(180_000);
  await binderBook(page, "Trash Road", BOOK);
  await createNote(page, "Ines Varga");
  await openChapter(page, "Dawn");
  await pick(page, "pov", "Ines Varga");

  await menu(page, "Ines Varga", "Delete");
  await expect(chip(page, "pov")).toContainText("Ines Varga (in the trash)");
  await expect(chip(page, "pov")).toHaveClass(/gone/);

  // Its value opens nothing; its ▾ offers Restore.
  await chip(page, "pov").locator(".sc-edit").click();
  await expect(picker(page).locator(".sc-picker-gone")).toContainText("is in the trash");
  await picker(page).locator(".sc-restore").click();
  await expect(picker(page)).toBeHidden();
  await expect(chip(page, "pov")).not.toContainText("in the trash");
  await expect(chip(page, "pov")).toContainText("Ines Varga");
  await expect(row(page, "Ines Varga")).toBeVisible();
});

test("two devices offline: both cast members land, and a synopsis conflict shows until one is kept", async ({
  page,
  browser,
  baseURL,
}) => {
  test.setTimeout(300_000);
  const creds = await registerNewUser(page);
  const bookId = await createBook(page, "Offline Road");
  await importChapters(page, bookId, BOOK);
  await page.goto(`/project/${bookId}`);
  await expect(row(page, "Dawn")).toBeVisible({ timeout: 30_000 });
  await createNote(page, "Tamsin Holt");
  await createNote(page, "Archivist");
  await openChapter(page, "Dawn");
  const token = await mintToken(page, bookId);
  // Both notes reach the server before the second device opens the book.
  await expect
    .poll(async () => {
      const r = await mcp(page, token, "tools/call", { name: "list_notes", arguments: { book_id: bookId } });
      return r.body.result.content[0].text as string;
    }, { timeout: 60_000 })
    .toContain("Archivist");

  const b = await secondDevice(browser, baseURL!, creds.username, creds.password);
  await b.page.goto(`/project/${bookId}`);
  await expect(row(b.page, "Archivist")).toBeVisible({ timeout: 30_000 });
  await openChapter(b.page, "Dawn");

  await page.context().setOffline(true);
  await b.context.setOffline(true);
  await pick(page, "cast", "Tamsin Holt");
  await pick(b.page, "cast", "Archivist");
  for (const [p, text] of [
    [page, "Written on the first device."],
    [b.page, "Written on the second device."],
  ] as const) {
    await card(p).locator(".sc-full .sc-syn").click();
    await expect(card(p).locator(".sc-full .sc-syn-input")).toBeFocused();
    await p.keyboard.type(text);
    await p.keyboard.press("Enter");
    await expect(card(p).locator(".sc-full .sc-syn")).toHaveText(text);
  }
  await page.context().setOffline(false);
  await b.context.setOffline(false);

  for (const p of [page, b.page]) {
    await expect(chip(p, "cast").filter({ hasText: "Tamsin Holt" })).toBeVisible({ timeout: 60_000 });
    await expect(chip(p, "cast").filter({ hasText: "Archivist" })).toBeVisible({ timeout: 60_000 });
    await expect(card(p).locator(".sc-full .sc-also")).toBeVisible({ timeout: 60_000 });
  }
  // Both texts are on screen; keep the other one on the first device.
  // They have the header's whole width, under the title, and the room they need.
  const title = (await page.locator(".editor-layout .editor-topbar-left").boundingBox())!;
  const both = (await card(page).boundingBox())!;
  expect(both.y).toBeGreaterThanOrEqual(title.y + title.height - 1);
  await expect(card(page).locator(".sc-full .sc-syn")).toHaveCSS("white-space", "pre-wrap");
  if (process.env.SHOT_DIR) await page.screenshot({ path: `${process.env.SHOT_DIR}/card-conflict.png` });
  const shown = (await card(page).locator(".sc-full .sc-syn").textContent())!.trim();
  const other = (await card(page).locator(".sc-full .sc-also-text").first().textContent())!.trim();
  expect([shown, other].sort()).toEqual(["Written on the first device.", "Written on the second device."]);
  // "Keep this one" pressed while the synopsis field is open, with a little typed in
  // it: the field closes first, unsaved, so neither its blur (the click into the prose
  // after) nor its pause save writes its text over the one kept. The press is a bare
  // click event, as a tap or a script gives it: a mouse press would focus the link and
  // blur the field before the handler runs, and so hide a regression here.
  await card(page).locator(".sc-full .sc-syn").click();
  await expect(card(page).locator(".sc-full .sc-syn-input")).toBeFocused();
  await page.keyboard.press("End");
  await page.keyboard.type(" Then more.");
  await expect(card(page).locator(".sc-full .sc-syn-input")).toHaveValue(/Then more\.$/);
  await card(page).locator(".sc-full .sc-also-item .sc-also-keep").first().dispatchEvent("click");
  await expect(card(page).locator(".sc-full .sc-syn-input")).toHaveCount(0);
  await page.locator("#editor-main [data-pm-editor]").click();
  await page.waitForTimeout(1_500);
  for (const p of [page, b.page]) {
    await expect(card(p).locator(".sc-full .sc-also")).toBeHidden({ timeout: 60_000 });
    await expect(card(p).locator(".sc-full .sc-syn")).toHaveText(other, { timeout: 60_000 });
  }
  await b.context.close();
});

test("the POV chip follows a rename; a cut or excluded scene keeps its card; readers see none of it", async ({ page }) => {
  test.setTimeout(240_000);
  const bookId = await binderBook(page, "Keeping Road", [
    ...BOOK,
    { title: "Dusk", paragraphs: ["Night came down on the salt."] },
  ]);
  await createNote(page, "Ines Varga");
  for (const title of ["Dawn", "Noon", "Dusk"]) {
    await openChapter(page, title);
    await pick(page, "pov", "Ines Varga");
    await card(page).locator(".sc-full .sc-syn").click();
    await expect(card(page).locator(".sc-full .sc-syn-input")).toBeFocused();
    await page.keyboard.type(`Synopsis of ${title}, never for readers.`);
    await page.keyboard.press("Enter");
    await expect(card(page).locator(".sc-full .sc-syn")).toContainText(`Synopsis of ${title}`);
  }

  // Rename the POV note: the chip follows (it names the note by id).
  await renameNote(page, "Ines Varga", "Ines Varga-Holt");
  await expect(row(page, "Ines Varga-Holt")).toBeVisible();
  await openChapter(page, "Dawn");
  await expect(chip(page, "pov")).toContainText("Ines Varga-Holt");

  // Cut a scene to the notes: it keeps its card.
  await menu(page, "Noon", "Cut to notes");
  await row(page, "Noon").locator(".brow").click();
  await expect(card(page)).toBeVisible();
  await expect(chip(page, "pov")).toContainText("Ines Varga-Holt");
  await expect(card(page).locator(".sc-full .sc-syn")).toContainText("Synopsis of Noon");

  // Exclude one: the card shows under the excluded banner.
  await menu(page, "Dusk", "Exclude");
  await openChapter(page, "Dusk");
  await expect(page.getByText("Excluded: kept in place", { exact: false })).toBeVisible();
  await expect(card(page).locator(".sc-full .sc-syn")).toContainText("Synopsis of Dusk");

  // Readers never see a card: export and the author's Preview, once the server has the cards.
  const token = await mintToken(page, bookId);
  await expect
    .poll(async () => JSON.stringify(await serverCard(page, token, bookId, "Dawn")), { timeout: 60_000 })
    .toContain("Synopsis of Dawn");
  const md = await (await page.request.get(`/api/books/${bookId}/export?format=markdown`)).text();
  expect(md).toContain("Ines counted the marker stones twice.");
  expect(md).not.toContain("Synopsis of");
  expect(md).not.toContain("Ines Varga-Holt");
  const preview = await (await page.request.get(`/api/books/${bookId}/reader`)).text();
  expect(preview).not.toContain("Synopsis of");
  expect(preview).not.toContain("Ines Varga-Holt");
});

test("the card works from the keyboard; Escape puts the synopsis back", async ({ page }) => {
  test.setTimeout(180_000);
  await binderBook(page, "Key Road", BOOK);
  await createNote(page, "Ines Varga");
  await openChapter(page, "Dawn");

  // A "+" chip is a keyboard stop with a name; Enter opens its picker, whose search
  // field has the keyboard, and Enter there picks the first match.
  const addPov = chip(page, "pov").locator(".sc-add");
  await expect(addPov).toHaveAttribute("role", "button");
  await expect(addPov).toHaveAttribute("aria-label", "Add POV");
  await addPov.focus();
  await page.keyboard.press("Enter");
  await expect(picker(page)).toBeVisible();
  await expect(picker(page)).toHaveAttribute("aria-modal", "true");
  await expect(picker(page).locator(".sc-search input")).toBeFocused();
  await page.keyboard.type("Ines");
  await page.keyboard.press("Enter");
  await expect(picker(page)).toBeHidden();
  await expect(chip(page, "pov")).toContainText("Ines Varga");

  // The status list: its first row has the keyboard, Tab stays in the picker (a live
  // focus trap only while it is open), and Escape closes it.
  await expect(picker(page)).not.toHaveAttribute("data-trap-focus");
  await chip(page, "status").locator(".sc-add").focus();
  await page.keyboard.press("Enter");
  await expect(picker(page)).toBeVisible();
  await expect(picker(page).locator(".sc-opt").first()).toBeFocused();
  await expect(picker(page)).toHaveAttribute("data-trap-focus");
  await tabStaysIn(page, ".sc-picker");
  await page.keyboard.press("Escape");
  await expect(picker(page)).toBeHidden();
  await expect(picker(page)).not.toHaveAttribute("data-trap-focus");
  await expect(chip(page, "status")).toHaveText("+ Status");
  // The keyboard is back on the chip that opened the picker.
  await expect(chip(page, "status").locator(".sc-add")).toBeFocused();

  // The binder's dot is named for a screen reader.
  await chip(page, "status").locator(".sc-add").click();
  await picker(page).locator(".sc-opt", { hasText: "draft" }).click();
  await expect(row(page, "Dawn").locator(".bdot")).toHaveAttribute("aria-label", "Status: draft");

  // The synopsis: Enter opens the field; a pause saves; Escape closes it and puts
  // back what it said before (nothing), and the line has the keyboard again.
  const line = card(page).locator(".sc-full .sc-syn");
  await line.focus();
  await page.keyboard.press("Enter");
  const field = card(page).locator(".sc-full .sc-syn-input");
  await expect(field).toBeFocused();
  await expect(page.locator(".sc-syn-input")).toHaveCount(1);
  await page.keyboard.type("A first try.");
  await page.waitForTimeout(1_500);
  await page.keyboard.press("Escape");
  await expect(field).toHaveCount(0);
  await expect(line).toHaveText("+ Synopsis");
  await expect(line).toBeFocused();
  await page.reload();
  await openChapter(page, "Dawn");
  await expect(chip(page, "status")).toContainText("draft");
  await expect(card(page).locator(".sc-full .sc-syn")).toHaveText("+ Synopsis");
});

/** Tab once more than `root` has stops: the keyboard never leaves it (it wraps). */
async function tabStaysIn(page: Page, root: string) {
  const stops = await page.evaluate(
    (sel) => document.querySelectorAll(`${sel} [tabindex="0"], ${sel} input, ${sel} textarea, ${sel} button`).length,
    root,
  );
  expect(stops).toBeGreaterThan(1);
  for (let i = 0; i <= stops; i++) {
    await page.keyboard.press("Tab");
    expect(await page.evaluate((sel) => !!document.activeElement?.closest(sel), root), `Tab ${i + 1} of ${stops + 1}`).toBe(true);
  }
}
