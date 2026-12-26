import { test, expect, Locator, Page } from "@playwright/test";
import {
  createBetaLink,
  createBook,
  createNote,
  importChapters,
  login,
  openChapter,
  openNote,
  registerNewUser,
  returnChrome,
  typeInEditor,
  unsentLabels,
} from "./helpers";
import { presetText, setPreset } from "./legacy-device";
import { FLIPS, GIT } from "./switches";

/**
 * Passages in the project's text presets (`plotweb_common::text_preset`). The first two write
 * the stored documents (`legacy-device.ts`): every place that shows a text shows them as the
 * project's list says, and a PlotWeb from before them is held for that project alone and loses
 * nothing. The others make and use them as an author does: the Typography page's list, the
 * toolbar's, a paste.
 */

test.skip(FLIPS || GIT, "on the ordinary server: run `npm test`");

const EDITOR = "#editor-main [data-pm-editor]";

/** The families asked of the font service, each answered with no font at all. */
async function fontsAsked(page: Page): Promise<string[]> {
  const asked: string[] = [];
  await page.context().route(/fonts\.googleapis\.com/, (route) => {
    asked.push(...new URL(route.request().url()).searchParams.getAll("family").map((f) => f.split(":")[0]));
    return route.fulfill({ contentType: "text/css", headers: { "access-control-allow-origin": "*" }, body: "" });
  });
  return asked;
}

const words = (within: Locator, text: string) => within.locator("span", { hasText: new RegExp(`^${text}$`) }).last();
const css = (of: Locator, property: string) => of.evaluate((el, p) => getComputedStyle(el).getPropertyValue(p), property);

/** "Lantern" in Lora, "thunder" huge, "whisper" in M PLUS 1p and small, "later" in a preset that is not there. */
async function expectShown(within: Locator) {
  const lantern = words(within, "Lantern");
  await expect(lantern).toBeVisible({ timeout: 15_000 });
  const plain = within.locator("p", { hasText: "Lantern" }).first();
  const [size, family] = [parseFloat(await css(plain, "font-size")), await css(plain, "font-family")];
  // Its own font first, then the one of the text around it.
  expect((await css(lantern, "font-family")).replace(/['"]/g, "")).toBe(`Lora, ${family.replace(/['"]/g, "")}`);
  expect(parseFloat(await css(lantern, "font-size"))).toBeCloseTo(size, 1);
  expect(parseFloat(await css(words(within, "thunder"), "font-size"))).toBeCloseTo(size * 2.4, 1);
  expect(await css(words(within, "thunder"), "font-family")).toBe(family);
  const whisper = words(within, "whisper");
  expect(parseFloat(await css(whisper, "font-size"))).toBeCloseTo(size * 0.8, 1);
  expect(await css(whisper, "font-family")).toContain("M PLUS 1p");
  await expect(plain).toContainText("later");
  expect(await css(words(within, "later"), "font-size")).toBe(await css(plain, "font-size"));
  expect(await css(words(within, "later"), "font-family")).toBe(family);
}

async function text(page: Page, book: string, chapter: string): Promise<string> {
  const res = await page.request.get(`/api/books/${book}/chapters/${chapter}`);
  return JSON.stringify((await res.json()).content ?? "");
}

async function story(page: Page): Promise<{ book: string; chapter: string }> {
  const book = await createBook(page, "The Salt Road");
  const [chapter] = await importChapters(page, book, [{ title: "Harbour", paragraphs: ["Salt on the wind. "] }]);
  await openChapter(page, "Harbour");
  await expect(page.locator(EDITOR)).toContainText("Salt on the wind.");
  // On this device, with the server's history.
  await typeInEditor(page, " Gulls. ");
  await expect.poll(() => text(page, book, chapter), { timeout: 30_000 }).toContain("Gulls.");
  await expect.poll(() => unsentLabels(page), { timeout: 20_000 }).toEqual([]);
  return { book, chapter };
}

async function givePresets(page: Page, book: string, chapter: string) {
  await setPreset(page, book, "lantern-hand", "Lora", "");
  await setPreset(page, book, "loud", "", "huge");
  await setPreset(page, book, "hush", "M PLUS 1p", "small");
  for (const [text, preset] of [["Lantern", "lantern-hand"], ["thunder", "loud"], ["whisper", "hush"], ["later", "gone"]]) {
    await presetText(page, book, chapter, text, preset);
    await presetText(page, book, chapter, " ", "");
  }
  await page.goto(`/project/${book}`);
  await openChapter(page, "Harbour");
}

test("passages in a preset are shown so everywhere, and stay so", async ({ page, browser }) => {
  test.setTimeout(400_000);
  const asked = await fontsAsked(page);
  const { username, password } = await registerNewUser(page);
  const { book, chapter } = await story(page);
  await givePresets(page, book, chapter);

  await expectShown(page.locator(EDITOR));
  await expect.poll(() => asked).toEqual(expect.arrayContaining(["Lora", "M PLUS 1p"]));

  // Written on, sent, and there after a reload.
  await typeInEditor(page, "");
  await page.keyboard.press("Control+End");
  await page.keyboard.type("Rain.");
  await expect.poll(() => text(page, book, chapter), { timeout: 30_000 }).toContain("Rain.");
  for (const kept of ["pw_preset", "lantern-hand", "loud", "hush", "gone"]) {
    expect(await text(page, book, chapter)).toContain(kept);
  }
  await page.reload();
  await openChapter(page, "Harbour");
  await expectShown(page.locator(EDITOR));

  // A preset changed on one device restyles the text open on another, and changes no text.
  const other = await (await browser.newContext()).newPage();
  const otherAsked = await fontsAsked(other);
  await login(other, username, password);
  await expect(other.getByText("The Salt Road").first()).toBeVisible();
  await other.goto(`/project/${book}`);
  await openChapter(other, "Harbour");
  await expectShown(other.locator(EDITOR));
  const before = await text(page, book, chapter);
  const thunder = () => css(words(other.locator(EDITOR), "thunder"), "font-family");
  expect(await thunder()).not.toContain("Arvo");
  await setPreset(page, book, "loud", "Arvo", "large");
  await page.goto(`/project/${book}`);
  await openChapter(page, "Harbour");
  await expect.poll(thunder, { timeout: 60_000 }).toContain("Arvo");
  await expect.poll(() => otherAsked).toContain("Arvo");
  expect(await text(page, book, chapter)).toBe(before);
  expect(await unsentLabels(other)).toEqual([]);
  await other.context().close();
  await expect.poll(() => unsentLabels(page), { timeout: 20_000 }).toEqual([]);
  await setPreset(page, book, "loud", "", "huge");
  await page.goto(`/project/${book}`);
  await openChapter(page, "Harbour");
  await expectShown(page.locator(EDITOR));

  // Found across the edge of a span.
  await returnChrome(page);
  await page.keyboard.press("Control+f");
  await page.locator("#find-query").fill("thunder whisper");
  await expect(page.locator("#editor-main .pm-search-hit").first()).toBeVisible({ timeout: 10_000 });
  await expect(page.locator(".find-panel .find-hit")).toHaveCount(1);
  await expectShown(page.locator(EDITOR));
  await page.keyboard.press("Escape");

  // A version of it.
  await expect
    .poll(async () => ((await (await page.request.get(`/api/books/${book}/history`)).json()) as unknown[]).length, {
      timeout: 120_000,
      intervals: [3_000],
    })
    .toBeGreaterThan(0);
  await returnChrome(page);
  await page.locator('.ws-tools .tool[data-tip="History"]').click();
  const history = page.locator(".chapters-pane");
  await history.getByRole("button", { name: "Preview" }).first().click();
  await history.getByText("Harbour", { exact: true }).last().click();
  await expectShown(history);

  // The exports.
  for (const [format, type] of [["epub", "epub"], ["docx", "officedocument"], ["markdown", "markdown"]]) {
    const res = await page.request.get(`/api/books/${book}/export?format=${format}`);
    expect(res.status(), format).toBe(200);
    expect(res.headers()["content-type"], format).toContain(type);
  }

  // The author's preview, and a reader's page, whose browser has none of the author's.
  const token = await createBetaLink(page, book, "Ada");
  await page.goto(`/preview/${book}?section=${chapter}`);
  await expectShown(page.locator("#reader-content"));
  const reader = await (await page.context().browser()!.newContext()).newPage();
  const readerAsked = await fontsAsked(reader);
  await reader.goto(`/read/${token}`);
  await reader.locator(".reader-topbar .rinch-action-icon").first().click();
  await reader.locator(".reader-chapter-item", { hasText: "Harbour" }).click();
  await expectShown(reader.locator("#reader-content"));
  await expect.poll(() => readerAsked).toEqual(expect.arrayContaining(["Lora", "M PLUS 1p"]));
  await reader.context().close();
});

test("a device from before presets is held for that project alone, and its work is kept and sent", async ({ page, browser }) => {
  test.setTimeout(240_000);
  await fontsAsked(page);
  const { username, password } = await registerNewUser(page);
  const { book, chapter } = await story(page);
  await page.goto("/");
  const other = await createBook(page, "Plain");
  await importChapters(page, other, [{ title: "Alone", paragraphs: ["No presets here."] }]);

  // The old device has the chapter open, in step with the server.
  const old = await (await browser.newContext()).newPage();
  await fontsAsked(old);
  await old.addInitScript(() => {
    if (!sessionStorage.getItem("updated")) localStorage.setItem("plotweb_client_schema", "6");
  });
  await login(old, username, password);
  await expect(old.getByText("The Salt Road").first()).toBeVisible();
  await old.goto(`/project/${book}`);
  await openChapter(old, "Harbour");
  await typeInEditor(old, "Old one. ");
  await expect.poll(() => text(page, book, chapter), { timeout: 30_000 }).toContain("Old one.");
  await expect(old.locator(".upgrade-banner")).toHaveCount(0);

  // Some words get presets on the other.
  await page.goto(`/project/${book}`);
  await openChapter(page, "Harbour");
  await expect(page.locator(EDITOR)).toContainText("Old one.", { timeout: 30_000 });
  await expect.poll(() => unsentLabels(page), { timeout: 20_000 }).toEqual([]);
  await givePresets(page, book, chapter);
  await expect.poll(() => text(page, book, chapter), { timeout: 30_000 }).toContain("gone");
  const marked = await text(page, book, chapter);

  // Held, saying so; what is typed stays here, and its text never replaces the server's.
  await typeInEditor(old, "Held words. ");
  await expect(old.locator(".upgrade-banner")).toBeVisible({ timeout: 30_000 });
  await expect(old.locator(".save-indicator")).toHaveText("Saved on this device", { timeout: 15_000 });
  await old.reload();
  await openChapter(old, "Harbour");
  await expect(old.locator(EDITOR)).toContainText("Held words.");
  await expect(old.locator(".upgrade-banner")).toBeVisible({ timeout: 30_000 });
  await old.waitForTimeout(3_000);
  expect(await text(page, book, chapter)).toBe(marked);
  // Another project of the same author is as ever.
  await old.goto(`/project/${other}`);
  await openChapter(old, "Alone");
  await typeInEditor(old, "Still written. ");
  await expect.poll(async () => JSON.stringify(await (await page.request.get(`/api/books/${other}/sections`)).json()), { timeout: 30_000 }).toContain("Still written.");
  await expect(old.locator(".upgrade-banner")).toHaveCount(0);

  // Updated: its words go in, the presets stay, nothing is set aside.
  await old.evaluate(() => {
    sessionStorage.setItem("updated", "1");
    localStorage.removeItem("plotweb_client_schema");
  });
  await old.goto(`/project/${book}`);
  await openChapter(old, "Harbour");
  await expect.poll(() => text(page, book, chapter), { timeout: 60_000 }).toContain("Held words.");
  expect(await text(page, book, chapter)).toContain("pw_preset");
  await expectShown(old.locator(EDITOR));
  await expect(old.locator(".rescued")).toHaveCount(0);
  await old.context().close();
});

// ── Made and used ────────────────────────────────────────────────────────────

const section = (page: Page) => page.locator("#text-presets:visible");
const presetRow = (page: Page, name: string) => section(page).locator(".tp-row").filter({ has: page.getByLabel(`Name of the text preset ${name}`, { exact: true }) });
const presetNames = (page: Page) => section(page).locator(".tp-name").evaluateAll((all) => all.map((el) => (el as HTMLInputElement).value));
const presetButton = (page: Page) => page.locator(".toolbar:visible .preset-button");
const list = (page: Page) => page.locator(".tpm:visible");
const entry = (page: Page, name: string) => list(page).locator(".tpm-row", { hasText: name });

async function openTypography(page: Page) {
  await returnChrome(page);
  await page.locator("#tool-typography:visible").click();
  await expect(section(page)).toBeVisible();
}

async function makePreset(page: Page, name: string, look: { font?: string; size?: string } = {}) {
  await section(page).locator(".tp-new").fill(name);
  await section(page).getByRole("button", { name: "Add preset" }).click();
  const row = presetRow(page, name);
  await expect(row).toBeVisible();
  if (look.font) {
    await row.getByLabel("Font", { exact: true }).fill(look.font);
    await row.locator(".font-dropdown").getByText(look.font, { exact: true }).click();
    await expect(row.locator(".font-dropdown")).toHaveCount(0);
    await expect(row.getByLabel("Font", { exact: true })).toHaveValue(look.font);
  }
  if (look.size) await row.locator("select").selectOption({ label: look.size });
}

/** Three families are all the font service has. */
async function catalog(page: Page) {
  await page.context().route("**/api/fonts", (route) =>
    route.fulfill({ json: ["Lora", "Arvo", "Caveat"].map((family) => ({ family, category: "serif", popularity: 1 })) }),
  );
}

async function selectWord(page: Page, word: string, editor = EDITOR) {
  await expect(page.locator(editor)).toContainText(word);
  const box = await page.locator(editor).evaluate((root, word) => {
    const walk = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
    for (let n = walk.nextNode(); n; n = walk.nextNode()) {
      const at = n.textContent!.indexOf(word);
      if (at < 0) continue;
      const range = document.createRange();
      range.setStart(n, at);
      range.setEnd(n, at + word.length);
      const r = range.getBoundingClientRect();
      return { x: r.x + r.width / 2, y: r.y + r.height / 2 };
    }
    throw new Error(`no ${word}`);
  }, word);
  await page.mouse.dblclick(box.x, box.y);
}

/** The preset class of the text `word` is in, "" for none. */
const presetOf = (page: Page, word: string, editor = EDITOR) =>
  page.locator(editor).evaluate((root, word) => {
    const walk = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
    for (let n = walk.nextNode(); n; n = walk.nextNode()) {
      if (!n.textContent!.includes(word)) continue;
      const span = n.parentElement!.closest('[class*="pw-preset-"]');
      return span ? [...span.classList].find((c) => c.startsWith("pw-preset-"))! : "";
    }
    return "no such text";
  }, word);

const sizeOf = async (page: Page, word: string, editor = EDITOR) =>
  parseFloat(await page.locator(editor).evaluate((root, word) => {
    const walk = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
    for (let n = walk.nextNode(); n; n = walk.nextNode()) if (n.textContent!.includes(word)) return getComputedStyle(n.parentElement!).fontSize;
    return "0";
  }, word));

const inTheText = (page: Page) => expect(page.locator("[data-pm-capture]")).toBeFocused();

test("presets are made, put on text, changed, and deleted with an Undo; another device follows", async ({ page, browser }, info) => {
  test.setTimeout(300_000);
  await fontsAsked(page);
  await catalog(page);
  const { username, password } = await registerNewUser(page);
  const { book, chapter } = await story(page);
  const plain = await sizeOf(page, "Salt");

  // None yet: the list says what they are and leads to the first.
  await presetButton(page).click();
  await expect(list(page)).toContainText("No presets yet");
  await entry(page, "Make the first preset").click();
  await expect(section(page).locator(".tp-new")).toBeFocused();
  await section(page).getByRole("button", { name: "Add preset" }).click();
  await expect(section(page).getByRole("alert")).toHaveText("Give the preset a name first.");
  await makePreset(page, "Letter", { font: "Lora", size: "Large" });
  await makePreset(page, "Shout", { size: "Huge" });
  await expect(section(page).getByRole("alert")).toHaveCount(0);
  expect(await presetNames(page)).toEqual(["Letter", "Shout"]);
  const drawn = presetRow(page, "Letter").locator(".tp-sample span");
  expect(await css(drawn, "font-family")).toContain("Lora");
  await presetRow(page, "Shout").getByRole("button", { name: "Move Shout up" }).click();
  await expect.poll(() => presetNames(page)).toEqual(["Shout", "Letter"]);
  await page.screenshot({ path: info.outputPath("pane.png") });

  // On what is selected; the keyboard stays in the text, and a choice that is so already
  // changes nothing.
  await openChapter(page, "Harbour");
  await selectWord(page, "wind");
  await presetButton(page).click();
  await expect(entry(page, "Normal text")).toHaveAttribute("aria-checked", "true");
  expect(await css(entry(page, "Letter").locator(".tpm-name"), "font-family")).toContain("Lora");
  await inTheText(page);
  await page.screenshot({ path: info.outputPath("menu.png") });
  await entry(page, "Letter").click();
  await expect(list(page)).toHaveCount(0);
  await inTheText(page);
  const letter = await presetOf(page, "wind");
  expect(letter).toMatch(/^pw-preset-[0-9a-f-]{36}$/);
  expect(await presetOf(page, "Salt")).toBe("");
  expect(await sizeOf(page, "wind")).toBeCloseTo(plain * 1.3, 1);
  await expect(presetButton(page)).toHaveClass(/--light/);
  await expect.poll(() => text(page, book, chapter), { timeout: 30_000 }).toContain(letter.slice("pw-preset-".length));
  await expect.poll(() => unsentLabels(page), { timeout: 20_000 }).toEqual([]);
  await presetButton(page).click();
  await expect(entry(page, "Letter")).toHaveAttribute("aria-checked", "true");
  await entry(page, "Letter").click();
  await page.waitForTimeout(500);
  expect(await unsentLabels(page)).toEqual([]);

  // Undone and made again.
  await page.keyboard.press("Control+z");
  await expect.poll(() => presetOf(page, "wind")).toBe("");
  await page.keyboard.press("Control+Shift+z");
  await expect.poll(() => presetOf(page, "wind")).toBe(letter);

  // With nothing selected, on what is typed next; back to normal text for the rest.
  await page.keyboard.press("Control+End");
  await presetButton(page).click();
  await entry(page, "Shout").click();
  await page.keyboard.type("Ahoy");
  await presetButton(page).click();
  await entry(page, "Normal text").click();
  await page.keyboard.type(" there");
  expect(await presetOf(page, "Ahoy")).toMatch(/^pw-preset-/);
  expect(await presetOf(page, "Ahoy")).not.toBe(letter);
  expect(await presetOf(page, "there")).toBe("");

  // By the keyboard alone, from the button: the list has it, and the button gets it back.
  await selectWord(page, "Salt");
  await presetButton(page).focus();
  await page.keyboard.press("Enter");
  await expect(entry(page, "Normal text")).toBeFocused();
  await page.keyboard.press("Escape");
  await expect(list(page)).toHaveCount(0);
  await expect(presetButton(page)).toBeFocused();
  await page.keyboard.press("Enter");
  await expect(entry(page, "Normal text")).toBeFocused();
  await page.keyboard.press("ArrowDown");
  await expect(entry(page, "Shout")).toBeFocused();
  await page.keyboard.press("ArrowDown");
  await page.keyboard.press("Enter");
  await expect(presetButton(page)).toBeFocused();
  expect(await presetOf(page, "Salt")).toBe(letter);

  // A press elsewhere closes it and does nothing else.
  await presetButton(page).click();
  await page.locator(".tpm-backdrop").click({ position: { x: 5, y: 300 } });
  await expect(list(page)).toHaveCount(0);

  // Another device: a change here is seen in its text, and never takes what is typed there.
  await expect.poll(() => unsentLabels(page), { timeout: 30_000 }).toEqual([]);
  const other = await (await browser.newContext()).newPage();
  await fontsAsked(other);
  await catalog(other);
  await login(other, username, password);
  await expect(other.getByText("The Salt Road").first()).toBeVisible();
  await other.goto(`/project/${book}`);
  await openChapter(other, "Harbour");
  await expect.poll(() => presetOf(other, "wind"), { timeout: 30_000 }).toBe(letter);
  await openTypography(page);
  await presetRow(page, "Letter").locator("select").selectOption({ label: "Small" });
  await expect.poll(() => sizeOf(other, "wind"), { timeout: 60_000 }).toBeCloseTo(plain * 0.8, 1);
  await openTypography(other);
  const typing = presetRow(other, "Letter").locator(".tp-name");
  await typing.click();
  await other.keyboard.press("End");
  await other.keyboard.type(" home");
  await presetRow(page, "Letter").locator("select").selectOption({ label: "Larger" });
  await expect(section(other).locator(".tp-row").last().locator("select")).toHaveValue("larger", { timeout: 60_000 });
  expect(await presetNames(other)).toEqual(["Shout", "Letter home"]);
  await other.keyboard.type("!");
  await other.keyboard.press("Enter");
  await expect.poll(() => presetNames(page), { timeout: 60_000 }).toEqual(["Shout", "Letter home!"]);
  await expect(presetRow(page, "Letter home!").locator("select")).toHaveValue("larger");

  // Deleted: its text stays, as normal text; Undo brings the same one back.
  const row = presetRow(page, "Letter home!");
  await row.getByRole("button", { name: /^Delete/ }).click();
  await expect(section(page).getByRole("status")).toContainText("Text that was in it now shows as normal text.");
  await expect(section(page).getByRole("button", { name: "Undo" })).toBeFocused();
  await expect.poll(() => presetNames(other), { timeout: 60_000 }).toEqual(["Shout"]);
  await openChapter(other, "Harbour");
  await expect(other.locator(EDITOR)).toContainText("wind");
  expect(await presetOf(other, "wind")).toBe(letter);
  expect(await sizeOf(other, "wind")).toBeCloseTo(plain, 1);
  await selectWord(other, "wind");
  await presetButton(other).click();
  await expect(entry(other, "Normal text")).toHaveAttribute("aria-checked", "true");
  await page.screenshot({ path: info.outputPath("deleted.png") });
  await section(page).getByRole("button", { name: "Undo" }).click();
  await expect.poll(() => presetNames(page)).toEqual(["Shout", "Letter home!"]);
  // The list that is open there follows.
  await expect(entry(other, "Letter home!")).toHaveAttribute("aria-checked", "true", { timeout: 60_000 });
  await entry(other, "Edit presets").click();
  await expect(section(other)).toBeVisible();
  await openChapter(page, "Harbour");
  await expect(page.locator(EDITOR)).toContainText("wind");
  expect(await presetOf(page, "wind")).toBe(letter);
  expect(await sizeOf(page, "wind")).toBeCloseTo(plain * 1.7, 1);
  await other.context().close();
});

test("copied text keeps its preset, in a note too; foreign HTML makes none", async ({ page }) => {
  test.setTimeout(180_000);
  await page.context().grantPermissions(["clipboard-read", "clipboard-write"]);
  await fontsAsked(page);
  await catalog(page);
  await registerNewUser(page);
  const { book, chapter } = await story(page);
  await openTypography(page);
  await makePreset(page, "Letter", { size: "Large" });
  await openChapter(page, "Harbour");
  await selectWord(page, "wind");
  await presetButton(page).click();
  await entry(page, "Letter").click();
  const letter = await presetOf(page, "wind");
  await selectWord(page, "wind");
  await page.keyboard.press("Control+c");

  // Into a note.
  await createNote(page, "Lantern");
  await openNote(page, "Lantern");
  const NOTE = "#note-editor-main [data-pm-editor]";
  await expect(page.locator("#note-editor-main [data-pm-readonly]")).toHaveCount(0);
  await page.locator(NOTE).click();
  await page.keyboard.type("The ");
  await page.keyboard.press("Control+v");
  await expect(page.locator(NOTE)).toContainText("The wind");
  expect(await presetOf(page, "wind", NOTE)).toBe(letter);
  expect(await presetOf(page, "The", NOTE)).toBe("");
  // The note's toolbar has the list too.
  await selectWord(page, "wind", NOTE);
  await presetButton(page).click();
  await entry(page, "Normal text").click();
  await expect.poll(() => presetOf(page, "wind", NOTE)).toBe("");

  // Cut and put back, in the chapter.
  await openChapter(page, "Harbour");
  await selectWord(page, "wind");
  await page.keyboard.press("Control+x");
  await expect(page.locator(EDITOR)).not.toContainText("wind");
  await page.keyboard.press("Control+v");
  await expect(page.locator(EDITOR)).toContainText("wind");
  expect(await presetOf(page, "wind")).toBe(letter);

  // From elsewhere: a class of ours that is no id, a font, a preset no project here has.
  const copied = (html: string, plain: string) =>
    page.evaluate(
      ([html, plain]) =>
        navigator.clipboard.write([
          new ClipboardItem({
            "text/html": new Blob([html], { type: "text/html" }),
            "text/plain": new Blob([plain], { type: "text/plain" }),
          }),
        ]),
      [html, plain],
    );
  await copied('<p><span class="pw-preset-BAD_ID" style="font: 90px Lora">Foreign</span></p>', "Foreign");
  await page.locator(EDITOR).click();
  await page.keyboard.press("Control+End");
  await page.keyboard.press("Control+v");
  await expect(page.locator(EDITOR)).toContainText("Foreign");
  expect(await presetOf(page, "Foreign")).toBe("");
  await copied('<p><span class="pw-preset-11111111-2222-4333-8444-555555555555">Stranger</span></p>', "Stranger");
  await page.keyboard.press("Control+End");
  await page.keyboard.press("Control+v");
  await expect(page.locator(EDITOR)).toContainText("Stranger");
  expect(await sizeOf(page, "Stranger")).toBeCloseTo(await sizeOf(page, "Salt"), 1);
  await expect.poll(() => text(page, book, chapter), { timeout: 30_000 }).toContain("Stranger");
  await expect.poll(() => unsentLabels(page), { timeout: 20_000 }).toEqual([]);
});

test("on a phone the list and the presets' page fit and work by touch", async ({ browser }, info) => {
  test.setTimeout(180_000);
  const context = await browser.newContext({ hasTouch: true, isMobile: true, viewport: { width: 390, height: 780 } });
  const page = await context.newPage();
  await fontsAsked(page);
  await catalog(page);
  await registerNewUser(page);
  await story(page);
  await returnChrome(page);
  await presetButton(page).tap();
  await entry(page, "Make the first preset").tap();
  await expect(section(page)).toBeInViewport();
  await makePreset(page, "A letter from the lighthouse keeper to his sister", { font: "Lora", size: "Huge" });
  const width = () => page.evaluate(() => document.documentElement.scrollWidth);
  expect(await width()).toBeLessThanOrEqual(390);
  const box = (await section(page).boundingBox())!;
  for (const control of await section(page).locator("input, select, button, .tp-sample").all()) {
    const at = (await control.boundingBox())!;
    expect(at.x + at.width).toBeLessThanOrEqual(box.x + box.width + 1);
  }
  await section(page).locator(".tp-add").scrollIntoViewIfNeeded();
  await page.screenshot({ path: info.outputPath("phone-pane.png") });

  await openChapter(page, "Harbour");
  await page.locator(EDITOR).tap();
  await page.keyboard.press("Control+End");
  await presetButton(page).tap();
  await expect(list(page)).toBeInViewport({ ratio: 1 });
  await page.screenshot({ path: info.outputPath("phone-menu.png") });
  await inTheText(page);
  await entry(page, "A letter from").tap();
  await inTheText(page);
  await page.keyboard.type("Dear Ada");
  expect(await presetOf(page, "Dear Ada")).toMatch(/^pw-preset-/);
  await context.close();
});
