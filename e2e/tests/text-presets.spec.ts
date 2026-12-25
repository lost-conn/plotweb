import { test, expect, Locator, Page } from "@playwright/test";
import {
  createBetaLink,
  createBook,
  importChapters,
  login,
  openChapter,
  registerNewUser,
  returnChrome,
  typeInEditor,
  unsentLabels,
} from "./helpers";
import { presetText, setPreset } from "./legacy-device";
import { FLIPS, GIT } from "./switches";

/**
 * Passages in the project's text presets (`plotweb_common::text_preset`). Nothing in the UI
 * makes a preset or marks a passage yet, so the stored documents are given them
 * (`legacy-device.ts`), as a later PlotWeb would. Every place that shows a text shows them as
 * the project's list says, and a PlotWeb from before them is held for that project alone and
 * loses nothing.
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
