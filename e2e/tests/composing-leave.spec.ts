import { test, expect, Locator, Page } from "@playwright/test";
import { importChapters, registerNewUser } from "./helpers";
import { clickRow, serverText } from "./panes-helpers";
import { chrome, row } from "./binder-helpers";

/**
 * A word still being composed with an input method when the author leaves the text
 * (`pages/book/composing.rs`). Until its composition ends the word is in no document, and
 * the engine writes it into whatever its editor holds by then. It must be written into the
 * scene it was composed in, and into no other. One pane: `panes-ime.spec.ts` has several.
 *
 * The composition is the browser's own, driven through the DevTools protocol. No real
 * input method is behind it: a real one may end the composition by itself on a press.
 */

test.use({ viewport: { width: 1440, height: 900 }, actionTimeout: 15_000 });
test.setTimeout(90_000);

const TEXT = "#editor-main [data-pm-editor]";
/** The paragraphs alone: a word being composed is drawn beside them, not in them, and the
 * engine keeps its box, hidden and with the word still in it, once it is taken down. */
const words = (page: Page) => page.locator(`${TEXT} p`);

/** The scenes Harbour and Cliff, Harbour open with " One" typed and `ちゅう` half composed. */
async function composing(page: Page) {
  await registerNewUser(page);
  const made = await page.request.post("/api/books", { data: { title: "Composed", description: "" } });
  const bookId = (await made.json()).id as string;
  await page.goto(`/project/${bookId}`);
  const [harbour, cliff] = await importChapters(page, bookId, [
    { title: "Harbour", paragraphs: ["Harbour text.", "Last."] },
    { title: "Cliff", paragraphs: ["Cliff text."] },
  ]);
  await clickRow(page, "Harbour");
  await expect(page.locator(TEXT)).toContainText("Harbour text.");
  await expect(page.locator("[data-pm-readonly]")).toHaveCount(0);
  await page.locator(TEXT).click();
  await page.keyboard.press("Control+End");
  await page.keyboard.type(" One");
  const cdp = await page.context().newCDPSession(page);
  const text = "ちゅう";
  await cdp.send("Input.imeSetComposition", { text, selectionStart: text.length, selectionEnd: text.length });
  await expect(page.locator("[data-pm-preedit]")).toHaveText(text);
  return { bookId, harbour, cliff, cdp };
}

/** The word is in Harbour, on the server, once; and nowhere in Cliff. */
async function landedInHarbour(page: Page, at: { bookId: string; harbour: string; cliff: string }, text = "Last. Oneちゅう") {
  await expect
    .poll(() => serverText(page, at.bookId, "chapters", at.harbour), { timeout: 20_000 })
    .toContain(text);
  expect((await serverText(page, at.bookId, "chapters", at.harbour)).match(/ちゅう/g)).toHaveLength(1);
  expect(await serverText(page, at.bookId, "chapters", at.cliff)).not.toContain("ちゅう");
}

/** The word is no longer drawn over the text: what is on the screen is the document. */
const notOverlaid = (page: Page) =>
  expect(page.locator("[data-pm-preedit]").filter({ visible: true })).toHaveCount(0);

async function tap(cdp: any, at: Locator, x?: number) {
  // Not while the chrome is still fading and the text moving with it.
  await at.click({ trial: true });
  const box = (await at.boundingBox())!;
  const point = { x: box.x + (x ?? box.width / 2), y: box.y + box.height / 2 };
  await cdp.send("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: [point] });
  await cdp.send("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
}

/** Cliff is open, and what is typed there now goes there and nowhere else. */
async function cliffTakesTyping(page: Page, at: { bookId: string; harbour: string; cliff: string }) {
  await expect(words(page)).toHaveText(["Cliff text."]);
  await notOverlaid(page);
  await expect(page.locator("[data-pm-readonly]")).toHaveCount(0);
  await page.locator(TEXT).click();
  await page.keyboard.press("Control+End");
  await page.keyboard.type(" Two.");
  await expect.poll(() => serverText(page, at.bookId, "chapters", at.cliff), { timeout: 20_000 }).toContain("Cliff text. Two.");
  expect(await serverText(page, at.bookId, "chapters", at.harbour)).not.toContain("Two");
}

test("pressing another scene's row", async ({ page }) => {
  const at = await composing(page);
  await clickRow(page, "Cliff");
  await cliffTakesTyping(page, at);
  await landedInHarbour(page, at);
});

test("tapping another scene's row", async ({ page }) => {
  const at = await composing(page);
  await chrome(page);
  await tap(at.cdp, row(page, "Cliff").locator(".brow"));
  await cliffTakesTyping(page, at);
  await landedInHarbour(page, at);
});

test("another scene opened with no press at all", async ({ page }) => {
  const at = await composing(page);
  // As a screen reader or a script activates a row: a click and nothing before it.
  await row(page, "Cliff").locator(".brow").evaluate((el) => (el as HTMLElement).click());
  await cliffTakesTyping(page, at);
  await landedInHarbour(page, at);
});

test("pressing the title field", async ({ page }) => {
  const at = await composing(page);
  await chrome(page);
  const title = page.locator(".editor-title-input input");
  await title.click();
  await expect(title).toBeFocused();
  await notOverlaid(page);
  await landedInHarbour(page, at);
});

test("pressing elsewhere in the same text, which goes on taking keys", async ({ page }) => {
  const at = await composing(page);
  await page.locator(`${TEXT} p`).first().click({ position: { x: 1, y: 8 } });
  await notOverlaid(page);
  await page.keyboard.type("Then ");
  await landedInHarbour(page, at);
  await landedInHarbour(page, at, "Then Harbour text.");
});

test("tapping elsewhere in the same text, which goes on taking keys", async ({ page }) => {
  const at = await composing(page);
  await tap(at.cdp, page.locator(`${TEXT} p`).first(), 1);
  await notOverlaid(page);
  await page.keyboard.type("Then ");
  await landedInHarbour(page, at);
  await landedInHarbour(page, at, "Then Harbour text.");
});

test("a press that takes no focus leaves the author typing after the word", async ({ page }) => {
  const at = await composing(page);
  await clickRow(page, "Harbour");
  await page.keyboard.type(" on");
  await landedInHarbour(page, at, "Last. Oneちゅう on");
});

test("the page going out of sight", async ({ page }) => {
  const at = await composing(page);
  // A phone switching apps: the page is hidden, and may never be heard of again.
  await page.evaluate(() => {
    Object.defineProperty(document, "hidden", { configurable: true, get: () => true });
    document.dispatchEvent(new Event("visibilitychange"));
  });
  await notOverlaid(page);
  await landedInHarbour(page, at);
});
