import * as fs from "fs";
import { test, expect, Page, Request } from "@playwright/test";
import { createBetaLink, createNote, openChapter, openNote, serverNotes, typeInEditor } from "./helpers";
import { binderBook, chrome, drag, row, typeTitle } from "./binder-helpers";
import { asReader, contents, openContents, openPage } from "./reader-helpers";
import { secondManuscript } from "./legacy-device";
import { onePane } from "./panes-helpers";

/**
 * Phase P, P9c: the client follows the open manuscript (`docs/phase-p9-manuscripts.md`
 * §5). A project with two manuscripts: each opens its own view with its own words, and
 * Export, Preview, beta links, Typography, History and Find follow the one open; the
 * project reopens into it on this device; a build from before P9c (schema 5) is held on
 * that project and not on a one-manuscript one. And a one-manuscript project's requests
 * never name a manuscript (§5.3).
 */

const BOOK = [
  { title: "Harbour", paragraphs: ["The gulls kept the harbour awake all night."] },
  { title: "Inland", paragraphs: ["Inland the salt dried white on the fences."] },
];
const LOW_WATER = "Herons waited by the harbour sluice.";

type Summary = { id: string; title: string; word_count: number };

async function manuscripts(page: Page, bookId: string): Promise<Summary[]> {
  return (await (await page.request.get(`/api/books/${bookId}`)).json()).manuscripts ?? [];
}

async function sectionText(page: Page, bookId: string, ms: string, title: string): Promise<string> {
  const rows = (await (await page.request.get(`/api/books/${bookId}/sections?manuscript=${ms}`)).json()) as Array<{ title: string; content: string }>;
  return rows.find((r) => r.title === title)?.content ?? "";
}

/** A binder project "The Salt Road" (Harbour, Inland) and a second manuscript, "Tidewater", holding "Low water". */
async function twoManuscripts(page: Page): Promise<{ bookId: string; primary: string; tide: string }> {
  const bookId = await binderBook(page, "The Salt Road", BOOK);
  await createNote(page, "Ines");
  const ines = (await serverNotes(page, bookId, ["Ines"])).find((n) => n.title === "Ines")!.id as string;
  const tide = crypto.randomUUID();
  await secondManuscript(page, bookId, { id: tide, title: "Tidewater" }, { id: crypto.randomUUID(), title: "Low water" }, ines);
  await page.goto(`/project/${bookId}`);
  await expect(row(page, "Low water")).toBeVisible({ timeout: 30_000 });
  await expect.poll(async () => (await manuscripts(page, bookId)).length, { timeout: 30_000 }).toBe(2);
  const primary = (await manuscripts(page, bookId)).find((m) => m.id !== tide)!.id;
  // Text in Tidewater's scene.
  await row(page, "Low water").locator(".brow").click();
  await expect(page.locator(".editor-title-input input")).toHaveValue("Low water");
  await typeInEditor(page, LOW_WATER);
  await expect.poll(() => sectionText(page, bookId, tide, "Low water"), { timeout: 30_000 }).toContain("sluice");
  // The page opens again (an unopened chapter is searched as the page loaded it; this
  // load asks for every manuscript's sections).
  await page.reload();
  await expect(row(page, "Low water")).toBeVisible({ timeout: 30_000 });
  return { bookId, primary, tide };
}

async function openManuscript(page: Page, title: string) {
  await chrome(page);
  await row(page, title).locator(".brow").click();
  await expect(page.locator("#manuscript-view .chapters-pane-header")).toContainText(title);
}

const view = (page: Page) => page.locator("#manuscript-view");
/** What a tool is reached by: the open manuscript's row has its beta readers, a chapter's its preview. */
function tool(page: Page, tip: "Typography" | "Beta readers" | "History" | "Preview as reader", of?: string) {
  if (tip === "Typography") return page.locator("#tool-typography");
  if (tip === "History") return page.locator('.ws-tools .tool[data-tip="History"]');
  return row(page, of!).locator(tip === "Beta readers" ? ".breaders" : ".bprev");
}

test("each manuscript opens its own view, and every surface follows the one open", async ({ page, browser }) => {
  test.setTimeout(300_000);
  const { bookId, primary, tide } = await twoManuscripts(page);

  // One header, and on each manuscript's row a + adding to its own.
  await expect(page.locator("#binder .bsec-label", { hasText: "Manuscript" })).toHaveCount(1);
  await expect(page.locator("#binder .badd")).toHaveCount(2);
  await expect(row(page, "The Salt Road").locator(".badd")).toHaveAttribute("title", "New chapter in The Salt Road");
  await expect(row(page, "Tidewater").locator(".badd")).toHaveAttribute("title", "New chapter in Tidewater");

  // Each view: its title and its own words (as the server counts them), and only its row lit.
  const counts = async () => Object.fromEntries((await manuscripts(page, bookId)).map((m) => [m.id, m.word_count]));
  await expect.poll(async () => (await counts())[tide], { timeout: 30_000 }).toBe(6);
  await openManuscript(page, "Tidewater");
  await expect(view(page).locator(".mv-words")).toHaveText("6 words");
  await expect(page.locator(".ws-book-words")).toHaveText("6 words");
  await expect(row(page, "Tidewater")).toHaveClass(/\bsel\b/);
  await expect(row(page, "The Salt Road")).not.toHaveClass(/\bsel\b/);
  await openManuscript(page, "The Salt Road");
  const saltWords = (await counts())[primary];
  expect(saltWords).toBe(16);
  await expect(view(page).locator(".mv-words")).toHaveText(`${saltWords} words`);
  await expect(page.locator(".ws-book-words")).toHaveText(`${saltWords} words`);
  await expect(row(page, "The Salt Road")).toHaveClass(/\bsel\b/);
  await expect(row(page, "Tidewater")).not.toHaveClass(/\bsel\b/);

  // A new chapter from Tidewater's own +.
  await page.locator("#binder .badd[title='New chapter in Tidewater']").click();
  await page.keyboard.press("Escape");
  await expect
    .poll(async () => ((await (await page.request.get(`/api/books/${bookId}/sections?manuscript=${tide}`)).json()) as Array<{ title: string }>).length, { timeout: 30_000 })
    .toBe(2);
  await expect
    .poll(async () => ((await (await page.request.get(`/api/books/${bookId}/sections`)).json()) as Array<{ title: string }>).map((s) => s.title))
    .toEqual(["Harbour", "Inland"]);

  // Export: only Tidewater's chapters, and the file holds only its text.
  await openManuscript(page, "Tidewater");
  await view(page).getByRole("button", { name: "Export" }).click();
  const sheet = page.locator(".pw-sheet-body:visible");
  await expect(sheet).toContainText("Low water");
  await expect(sheet).not.toContainText("Harbour");
  const [asked, download] = await Promise.all([
    page.waitForRequest((r) => r.url().includes("/export?")),
    page.waitForEvent("download"),
    sheet.getByRole("button", { name: "Export 2 chapters" }).click(),
  ]);
  expect(asked.url()).toContain(`manuscript=${tide}`);
  const file = fs.readFileSync(await download.path(), "utf8");
  expect(file).toContain("sluice");
  expect(file).not.toContain("gulls");
  await expect(sheet).toHaveCount(0);

  // Preview, from its scene's row: Tidewater's pages, at that scene.
  await row(page, "Low water").hover();
  await tool(page, "Preview as reader", "Low water").click();
  await expect(page).toHaveURL(new RegExp(`/preview/${bookId}/${tide}\\?section=[^&]+$`));
  await expect(page.locator(".reader-workspace")).toBeVisible({ timeout: 15_000 });
  await expect(page.locator("#reader-content")).toContainText("sluice", { timeout: 15_000 });
  await openContents(page);
  expect((await contents(page)).join(" | ")).not.toContain("Harbour");
  await page.locator(".reader-chapter-item:not(.part)", { hasText: "Low water" }).click();
  await expect(page.locator("#reader-content")).toContainText("sluice", { timeout: 15_000 });
  await expect(page.locator("#reader-content")).not.toContainText("gulls");
  await page.goto(`/project/${bookId}`);
  await expect(view(page).locator(".chapters-pane-header")).toContainText("Tidewater", { timeout: 30_000 });

  // A beta link made now reads Tidewater, and says so in the list.
  await tool(page, "Beta readers", "Tidewater").click();
  await expect(page.locator("#beta-links-for")).toHaveText("A new link reads Tidewater.");
  const token = await createBetaLink(page, bookId, "Wren", "Tidewater");
  const links = (await (await page.request.get(`/api/books/${bookId}/beta-links`)).json()) as Array<{ token: string; manuscript_id?: string }>;
  expect(links.find((l) => l.token === token)?.manuscript_id).toBe(tide);
  await expect(page.locator(".beta-link-ms")).toHaveText("Tidewater");
  const { context, reader } = await asReader(browser, token);
  await openContents(reader);
  expect((await contents(reader)).join(" | ")).not.toContain("Harbour");
  await reader.locator(".reader-chapter-item:not(.part)", { hasText: "Low water" }).click();
  await expect(reader.locator("#reader-content")).toContainText("sluice", { timeout: 15_000 });
  await expect(reader.locator("#reader-content")).not.toContainText("gulls");
  await context.close();

  // Typography: Tidewater's own; The Salt Road's is unchanged.
  await openManuscript(page, "Tidewater");
  await tool(page, "Typography").click();
  await expect(page.locator("#typography-of")).toHaveText("The typography of Tidewater.");
  await expect(page.locator("#pw-paragraph-spacing")).toBeVisible();
  const options = await page.locator("#pw-paragraph-spacing option").evaluateAll((o) => o.map((x) => (x as HTMLOptionElement).value));
  const target = options.filter((v) => v !== "8" && v !== "").pop()!;
  await page.locator("#pw-paragraph-spacing").selectOption(target);
  const spacing = async (q: string) =>
    ((await (await page.request.get(`/api/books/${bookId}/reader${q}`)).json()).font_settings ?? {}).paragraph_spacing ?? null;
  await expect.poll(() => spacing(`?manuscript=${tide}`), { timeout: 30_000 }).toBe(Number(target));
  expect(await spacing("")).toBeNull();
  expect(((await (await page.request.get(`/api/books/${bookId}`)).json()).font_settings ?? {}).paragraph_spacing ?? null).toBeNull();

  // History: Tidewater's versions, every request naming it.
  const historyAsked: string[] = [];
  const listen = (r: Request) => {
    if (r.url().includes("/history")) historyAsked.push(r.url());
  };
  page.on("request", listen);
  await openManuscript(page, "Tidewater");
  await tool(page, "History").click();
  await expect(page.locator("#history-of")).toHaveText("Versions of Tidewater.");
  await expect.poll(() => historyAsked.length).toBeGreaterThan(0);
  expect(historyAsked.every((u) => u.includes(`manuscript=${tide}`)), historyAsked.join("\n")).toBe(true);
  page.off("request", listen);
});

test("Find searches this manuscript or all of them, and Replace all touches only what it found", async ({ page }) => {
  test.setTimeout(300_000);
  const { bookId, primary, tide } = await twoManuscripts(page);
  const panel = page.locator(".find-panel");
  const groups = () => panel.locator(".find-group-title").allInnerTexts();

  await chrome(page);
  await openChapter(page, "Harbour");
  await page.keyboard.press("Control+Shift+F");
  await expect(panel).toBeVisible();
  await expect(panel.locator(".find-scope-option")).toHaveText(["This chapter", "This manuscript", "All manuscripts"]);
  await page.locator("#find-query").fill("harbour");
  await expect.poll(groups).toEqual(["Harbour"]);
  await panel.getByRole("button", { name: "All manuscripts" }).click();
  await expect.poll(groups).toEqual(["Harbour", "Low water"]);
  await panel.getByRole("button", { name: "This manuscript" }).click();
  await expect.poll(groups).toEqual(["Harbour"]);

  // Replace all in this manuscript: Low water keeps its harbour.
  await page.locator("#find-replace").fill("haven");
  await panel.getByRole("button", { name: "Replace all in manuscript" }).click();
  const dialog = page.locator(".rinch-modal__body:visible");
  await expect(dialog).toContainText("1 match in 1 chapter of The Salt Road");
  await dialog.getByRole("button", { name: "Replace all" }).click();
  await expect.poll(() => sectionText(page, bookId, primary, "Harbour"), { timeout: 30_000 }).toContain("haven");
  await page.waitForTimeout(2000);
  expect(await sectionText(page, bookId, tide, "Low water")).toContain("harbour sluice");

  // Every manuscript: now Low water is found, and replaced.
  await panel.getByRole("button", { name: "All manuscripts" }).click();
  await expect.poll(groups).toEqual(["Low water"]);
  await panel.getByRole("button", { name: "Replace all in every manuscript" }).click();
  await expect(dialog).toContainText("1 match in 1 chapter across every manuscript");
  await dialog.getByRole("button", { name: "Replace all" }).click();
  await expect.poll(() => sectionText(page, bookId, tide, "Low water"), { timeout: 60_000 }).toContain("haven sluice");
});

test("a project reopens into the manuscript last opened on this device", async ({ page }) => {
  test.setTimeout(240_000);
  // The page with no layout to put up: with split panes on (P10f's default) a reload puts
  // up the stored layout instead (panes.spec.ts, "opened with none for a layout").
  await onePane(page);
  const { bookId } = await twoManuscripts(page);
  await openManuscript(page, "Tidewater");
  await page.reload();
  await expect(view(page).locator(".chapters-pane-header")).toContainText("Tidewater", { timeout: 30_000 });
  await expect(page.locator(".ws-book-words")).toHaveText("6 words");
  // A note leaves it where it was.
  await openNote(page, "Ines");
  await page.reload();
  await expect(view(page).locator(".chapters-pane-header")).toContainText("Tidewater", { timeout: 30_000 });
  // Opening a scene of the other makes that one open.
  await chrome(page);
  await openChapter(page, "Harbour");
  await page.goto(`/project/${bookId}`);
  await expect(view(page).locator(".chapters-pane-header")).toContainText("The Salt Road", { timeout: 30_000 });
});

test("\"Set the levels\" opens the stack of the scene's own manuscript", async ({ page }) => {
  test.setTimeout(240_000);
  const { bookId, tide } = await twoManuscripts(page);
  // A chapter from Tidewater's + (its stack is only "Chapter"), dropped into Low water:
  // deeper than Tidewater's stack goes.
  await chrome(page);
  await page.locator("#binder .badd[title='New chapter in Tidewater']").click();
  await typeTitle(page, "Spring tide");
  await drag(page, "Spring tide", { title: "Low water", frac: 0.5 });
  await expect
    .poll(async () => ((await (await page.request.get(`/api/books/${bookId}/sections?manuscript=${tide}`)).json()) as Array<{ title: string }>).length, { timeout: 30_000 })
    .toBe(2);
  // Start from the primary's view, then open the scene.
  await openManuscript(page, "The Salt Road");
  await chrome(page);
  await row(page, "Spring tide").locator(".brow").click();
  const banner = page.locator("[data-banner=beyond-stack]");
  await expect(banner).toBeVisible({ timeout: 30_000 });
  await banner.locator(".binder-banner-act", { hasText: "Set the levels" }).click();
  await expect(view(page).locator(".chapters-pane-header")).toContainText("Tidewater");
  await expect(page.locator("#level-stack")).toHaveText("Chapter");
  // And it is remembered as Tidewater, never as "".
  expect(await page.evaluate((k) => localStorage.getItem(k), `plotweb_open_ms/${bookId}`)).toBe(tide);
  await page.reload();
  await expect(view(page).locator(".chapters-pane-header")).toContainText("Tidewater", { timeout: 30_000 });
});

// P9d (a P9c review gap): the scene's manuscript, not the open one. The scene is moved
// into The Salt Road while it is open and Tidewater stays the open manuscript, so a
// "Set the levels" that went to the open manuscript would show Tidewater's stack.
test("\"Set the levels\" follows the scene, not the open manuscript", async ({ page }) => {
  test.setTimeout(240_000);
  const { bookId, primary } = await twoManuscripts(page);
  await chrome(page);
  await page.locator("#binder .badd[title='New chapter in Tidewater']").click();
  await typeTitle(page, "Spring tide");
  await row(page, "Spring tide").locator(".brow").click();
  await expect(page.locator(".editor-title-input input")).toHaveValue("Spring tide");
  // Tidewater is the open manuscript now; the scene goes under Harbour, in The Salt Road
  // (one level: deeper than its stack goes).
  await drag(page, "Spring tide", { title: "Harbour", frac: 0.5 });
  await expect
    .poll(async () => ((await (await page.request.get(`/api/books/${bookId}/sections?manuscript=${primary}`)).json()) as Array<{ title: string }>).map((s) => s.title), { timeout: 30_000 })
    .toContain("Spring tide");
  await expect(page.locator(".editor-title-input input")).toHaveValue("Spring tide");
  expect(await page.evaluate((k) => localStorage.getItem(k), `plotweb_open_ms/${bookId}`)).not.toBe(primary);
  const banner = page.locator("[data-banner=beyond-stack]");
  await expect(banner).toBeVisible({ timeout: 30_000 });
  await banner.locator(".binder-banner-act", { hasText: "Set the levels" }).click();
  await expect(view(page).locator(".chapters-pane-header")).toContainText("The Salt Road");
  expect(await page.evaluate((k) => localStorage.getItem(k), `plotweb_open_ms/${bookId}`)).toBe(primary);
});

test("a build from before P9c is held on a two-manuscript project, not on a one-manuscript one", async ({ page }) => {
  test.setTimeout(240_000);
  const { bookId } = await twoManuscripts(page);
  const other = await page.request.post("/api/books", { data: { title: "Alone", description: "" } });
  const alone = (await other.json()).id as string;
  const old = { "x-plotweb-client": "schema=5; version=old; platform=test; device=e2e-p9b" };
  const held = await page.request.get(`/api/books/${bookId}/sync/heads`, { headers: old });
  expect(held.status()).toBe(426);
  expect((await held.json()).required_schema).toBe(6);
  expect((await page.request.post(`/api/books/${bookId}/chapters`, { data: { title: "No" }, headers: old })).status()).toBe(426);
  expect((await page.request.get(`/api/books/${alone}/sync/heads`, { headers: old })).ok()).toBe(true);

  // The UI of such a build holds the book and says why.
  await page.evaluate(() => window.localStorage.setItem("plotweb_client_schema", "5"));
  await page.goto(`/project/${bookId}`);
  await expect(page.locator(".upgrade-banner")).toBeVisible({ timeout: 20_000 });
  await page.goto(`/project/${alone}`);
  await expect(page.locator("#binder")).toBeAttached({ timeout: 30_000 });
  await page.waitForTimeout(3000);
  await expect(page.locator(".upgrade-banner")).toHaveCount(0);
  await page.evaluate(() => window.localStorage.removeItem("plotweb_client_schema"));
});

test("a one-manuscript project's requests never name a manuscript", async ({ page }) => {
  test.setTimeout(240_000);
  const named: string[] = [];
  page.on("request", (r) => {
    if (r.url().includes("manuscript=")) named.push(r.url());
  });
  const bookId = await binderBook(page, "Only One", BOOK);
  await expect(page.locator("#binder .bsec-label", { hasText: "Manuscript" })).toHaveCount(1);
  await expect(page.locator("#binder .badd")).toHaveAttribute("title", "New chapter");
  await openManuscript(page, "Only One");
  await view(page).getByRole("button", { name: "Export" }).click();
  const sheet = page.locator(".pw-sheet-body:visible");
  const [asked] = await Promise.all([
    page.waitForRequest((r) => r.url().includes("/export?")),
    page.waitForEvent("download"),
    sheet.getByRole("button", { name: "Export 2 chapters" }).click(),
  ]);
  expect(asked.url()).not.toContain("manuscript=");
  await tool(page, "History").click();
  await expect(page.locator("#history-of")).toHaveCount(0);
  await tool(page, "Beta readers", "Only One").click();
  await expect(page.locator("#beta-links-for")).toHaveCount(0);
  await createBetaLink(page, bookId, "Wren");
  await tool(page, "Typography").click();
  await expect(page.locator("#typography-of")).toHaveCount(0);
  await openChapter(page, "Harbour");
  await page.keyboard.press("Control+Shift+F");
  await expect(page.locator(".find-panel .find-scope-option")).toHaveText(["This chapter", "Whole book"]);
  await page.keyboard.press("Escape");
  await chrome(page);
  await row(page, "Harbour").hover();
  await tool(page, "Preview as reader", "Harbour").click();
  await expect(page).toHaveURL(new RegExp(`/preview/${bookId}\\?section=[^&]+$`));
  await expect(page.locator(".reader-workspace")).toBeVisible({ timeout: 15_000 });
  await expect(page.locator("#reader-content")).toContainText("gulls", { timeout: 15_000 });
  await openPage(page, "Harbour");
  await expect(page.locator("#reader-content")).toContainText("gulls", { timeout: 15_000 });
  expect(named).toEqual([]);
});

test("each manuscript's row counts the feedback waiting on it, and opens its own beta readers", async ({ page }) => {
  test.setTimeout(180_000);
  const { bookId, tide } = await twoManuscripts(page);
  const links = {} as Record<string, string>;
  for (const [title, body] of [["Salt", {}], ["Tide", { manuscript_id: tide }]] as const) {
    const made = await page.request.post(`/api/books/${bookId}/beta-links`, { data: { reader_name: title, ...body } });
    expect(made.ok()).toBeTruthy();
    links[title] = (await made.json()).token;
  }
  const first = async (ms?: string) =>
    ((await (await page.request.get(`/api/books/${bookId}/sections${ms ? `?manuscript=${ms}` : ""}`)).json()) as { id: string }[])[0].id;
  const [harbour, low] = [await first(), await first(tide)];
  const say = async (token: string, chapter_id: string, quote: string) => {
    const sent = await page.request.post(`/api/beta/${token}/feedback`, {
      data: { chapter_id, selected_text: quote, context_block: quote, comment: "Hm." },
    });
    expect(sent.ok(), await sent.text()).toBeTruthy();
  };
  await say(links.Tide, low, "Herons waited");
  await say(links.Tide, low, "sluice");
  const badge = (title: string) => row(page, title).locator(".breaders .badge");
  await expect(badge("Tidewater")).toHaveText("2");
  await expect(badge("The Salt Road")).toHaveCount(0);
  await say(links.Salt, harbour, "gulls");
  await expect(badge("The Salt Road")).toHaveText("1");
  await expect(badge("Tidewater")).toHaveText("2");

  // Each button is its own manuscript's, whichever is the open one.
  await openManuscript(page, "The Salt Road");
  await row(page, "Tidewater").locator(".breaders").click();
  await expect(page.locator("#beta-links-for")).toHaveText("A new link reads Tidewater.");
  await row(page, "The Salt Road").locator(".breaders").click();
  await expect(page.locator("#beta-links-for")).toHaveText("A new link reads The Salt Road.");
  // Typography is the open one's.
  await tool(page, "Typography").click();
  await expect(page.locator("#typography-of")).toHaveText("The typography of The Salt Road.");
});
