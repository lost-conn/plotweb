import { test, expect, Browser, Locator, Page } from "@playwright/test";
import { createBetaLink, createBook, importChapters, registerNewUser } from "./helpers";
import { asReader, comment, novel, openContents, openPage, passage, select } from "./reader-helpers";

/**
 * What a beta reader has left, shown back to them (`pages/reader_feedback.rs`): the sidebar
 * with the open page's comments, and the page with all of them.
 */

const DESKTOP = { width: 1200, height: 900 };
const PHONE = { width: 390, height: 844 };

const side = (p: Page) => p.locator(".reader-fb");
const cards = (p: Page) => side(p).locator(".reader-fb-card");
const toggle = (p: Page) => p.locator(".reader-fb-toggle:visible");
const everything = (p: Page) => p.locator("#reader-all-feedback");
const folio = (p: Page) => p.locator(".reader-folio-row > span").nth(1);
const field = (card: Locator) => card.locator("textarea");
const send = (card: Locator) => card.locator(".feedback-reply-input button");

/** Leave a comment as the link's reader, without the page. */
async function leave(page: Page, token: string, chapter_id: string, selected_text: string, text: string) {
  const r = await page.request.post(`/api/beta/${token}/feedback`, {
    data: { chapter_id, selected_text, context_block: "", comment: text },
  });
  expect(r.status()).toBe(201);
  return ((await r.json()) as { id: string }).id;
}

const numbered = (n: number) => Array.from({ length: n }, (_, i) => passage(`No. ${i + 1} is said here.`, 2));

/** Two chapters, the first of many screens, read through Alice's link. */
async function book(page: Page) {
  await registerNewUser(page);
  const bookId = await createBook(page, "The Long Road");
  await importChapters(page, bookId, [
    { title: "Long", paragraphs: numbered(40) },
    { title: "Short", paragraphs: ["Only a few words stand here."] },
  ]);
  const token = await createBetaLink(page, bookId, "Alice");
  const view = await (await page.request.get(`/api/beta/${token}`)).json();
  const [long, short] = (view.chapters as { id: string }[]).map((c) => c.id);
  return { bookId, token, long, short };
}

/** The page is on the screen of its text where `words` are in sight. */
async function inSight(p: Page, words: string) {
  await expect
    .poll(() =>
      p.locator("#reader-content").evaluate(async (root, words) => {
        await Promise.all(root.getAnimations().map((a) => a.finished.catch(() => {})));
        const frame = root.parentElement!.getBoundingClientRect();
        const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
        for (let n = walker.nextNode(); n; n = walker.nextNode()) {
          const at = (n.textContent ?? "").indexOf(words);
          if (at < 0) continue;
          const range = document.createRange();
          range.setStart(n, at);
          range.setEnd(n, at + words.length);
          const r = range.getClientRects()[0];
          return r.left >= frame.left - 1 && r.left < frame.right;
        }
        return false;
      }, words),
    )
    .toBe(true);
}

async function open(browser: Browser, token: string, size: { width: number; height: number }, title = "Long") {
  const opened = await asReader(browser, token, size);
  await openPage(opened.reader, title);
  // Laid out: until then a page counts as one screen.
  if (title === "Long") await expect(folio(opened.reader)).not.toHaveText(/ 1$/);
  return opened;
}

test("the sidebar: closed at first, a comment leads to its words and an underline to its comment", async ({ page, browser }) => {
  const { token, long } = await book(page);
  await leave(page, token, long, "No. 30 is said here.", "Late in the chapter.");
  await leave(page, token, long, "No. 2 is said here.", "Early on.");
  const { context, reader } = await open(browser, token, DESKTOP);
  try {
    await expect(toggle(reader)).toHaveText("2");
    await expect(toggle(reader)).toHaveAttribute("aria-expanded", "false");
    await expect(side(reader)).toHaveCount(0);
    const width = async () => (await reader.locator(".reader-reading-col").boundingBox())!.width;
    const whole = await width();

    // In the order of the text, whichever was left first. The text gives it room and takes
    // it back, on the same screen.
    await reader.keyboard.press("ArrowRight");
    await expect(folio(reader)).toHaveText(/^2 \/ \d+$/);
    await toggle(reader).click();
    await expect(cards(reader).locator(".reader-fb-comment")).toHaveText(["Early on.", "Late in the chapter."]);
    await expect.poll(width).toBe(whole - 300);
    expect((await side(reader).boundingBox())!.height).toBe((await reader.locator(".reader-reading-col").boundingBox())!.height);
    await expect(folio(reader)).toHaveText(/^2 \/ \d+$/);
    await side(reader).getByRole("button", { name: "Close" }).click();
    await expect(side(reader)).toHaveCount(0);
    await expect.poll(width).toBe(whole);
    await expect(folio(reader)).toHaveText(/^2 \/ \d+$/);

    // A comment leads to its words, by the keyboard too.
    await toggle(reader).click();
    await cards(reader).nth(1).locator(".reader-fb-said").focus();
    await reader.keyboard.press("Enter");
    await inSight(reader, "No. 30 is said here.");
    await expect(cards(reader).nth(1)).toHaveClass(/current/);
    await expect(reader.locator("mark.rd-mark.shown")).toHaveText("No. 30 is said here.");
    const there = await folio(reader).textContent();

    // An underline opens the sidebar at its comment, on the same screen.
    await toggle(reader).click();
    await expect(side(reader)).toHaveCount(0);
    await reader.locator("mark.rd-mark", { hasText: "No. 30" }).click();
    await expect(cards(reader).nth(1)).toHaveClass(/current/);
    await expect(folio(reader)).toHaveText(there!);

    // A new comment is written in the box, and listed here once it is sent.
    await cards(reader).first().locator(".reader-fb-said").click();
    await inSight(reader, "No. 2 is said here.");
    await select(reader, "No. 3 is said");
    await comment(reader, "In between.");
    await expect(cards(reader).locator(".reader-fb-comment")).toHaveText(["Early on.", "In between.", "Late in the chapter."]);
    await expect(toggle(reader)).toHaveText("3");
    await expect(reader.locator(".feedback-tooltip.visible")).toHaveCount(0);
  } finally {
    await context.close();
  }
});

test("a half-typed reply is there again after the sidebar closes and the chapter turns, and is sent once", async ({ page, browser }) => {
  const { bookId, token, long, short } = await book(page);
  const id = await leave(page, token, long, "No. 2 is said here.", "Early on.");
  await leave(page, token, short, "few words", "Short indeed.");
  const { context, reader } = await open(browser, token, DESKTOP);
  try {
    await toggle(reader).click();
    await field(cards(reader)).fill("Half of what I");
    await toggle(reader).click();
    await toggle(reader).click();
    await expect(field(cards(reader))).toHaveValue("Half of what I");

    // Another chapter, with the sidebar open: its own comments.
    await openPage(reader, "Short");
    await expect(cards(reader).locator(".reader-fb-comment")).toHaveText(["Short indeed."]);
    await expect(field(cards(reader))).toHaveValue("");
    await openPage(reader, "Long");
    await expect(field(cards(reader))).toHaveValue("Half of what I");

    // Offline: said at the field, and nothing is lost.
    await reader.route("**/replies", (route) => route.abort());
    await field(cards(reader)).fill("Half of what I meant.");
    await send(cards(reader)).click();
    await expect(cards(reader).locator(".reader-fb-failed")).toContainText("Your reply was not sent.");
    await expect(field(cards(reader))).toHaveValue("Half of what I meant.");
    await reader.unroute("**/replies");

    // Slow: pressed twice, sent once.
    let sent = 0;
    await reader.route("**/replies", async (route) => {
      sent += 1;
      await new Promise((r) => setTimeout(r, 800));
      await route.continue();
    });
    await send(cards(reader)).click();
    await send(cards(reader)).click();
    await expect(cards(reader).locator(".reader-fb-reply")).toHaveText(["Alice: Half of what I meant."]);
    await expect(field(cards(reader))).toHaveValue("");
    await expect(cards(reader).locator(".reader-fb-failed")).toHaveCount(0);
    expect(sent).toBe(1);

    // The author's answer and their "resolved" show as they come.
    await page.request.post(`/api/books/${bookId}/feedback/${id}/replies`, { data: { content: "Thank you." } });
    await expect(cards(reader).locator(".reader-fb-reply")).toHaveCount(2);
    await page.request.put(`/api/books/${bookId}/feedback/${id}/resolve`);
    await expect(cards(reader).getByText("Resolved", { exact: true })).toBeVisible();
    // Deleted by the author: gone, and its underline with it.
    await page.request.delete(`/api/books/${bookId}/feedback/${id}`);
    await expect(cards(reader)).toHaveCount(0);
    await expect(reader.locator("mark.rd-mark")).toHaveCount(0);
    await expect(reader.locator("#reader-content")).toContainText("No. 2 is said here.");
    await expect(side(reader)).toContainText("You have left no feedback on this page.");
  } finally {
    await context.close();
  }
});

test("comments and replies keep their lines, and Enter makes one", async ({ page, browser }) => {
  const { token, long } = await book(page);
  await leave(page, token, long, "No. 2 is said here.", "First.\n\nSecond.");
  const { context, reader } = await open(browser, token, DESKTOP);
  try {
    await toggle(reader).click();
    expect(await cards(reader).locator(".reader-fb-comment").innerText()).toBe("First.\n\nSecond.");
    const one = (await field(cards(reader)).boundingBox())!.height;
    await field(cards(reader)).click();
    await reader.keyboard.type("Yes.");
    await reader.keyboard.press("Enter");
    await reader.keyboard.type("But why?");
    await reader.keyboard.press("Enter");
    await expect(field(cards(reader))).toHaveValue("Yes.\nBut why?\n");
    expect((await field(cards(reader)).boundingBox())!.height).toBeGreaterThan(one + 20);
    await expect(cards(reader)).toContainText("Ctrl+Enter to send");
    await expect(send(cards(reader))).toHaveAttribute("title", "Send (Ctrl+Enter)");
    await reader.keyboard.press("Control+Enter");
    await expect(cards(reader).locator(".reader-fb-reply")).toHaveCount(1);
    expect(await cards(reader).locator(".reader-fb-reply").innerText()).toBe("Alice: Yes.\nBut why?");
    await expect(cards(reader)).not.toContainText("Ctrl+Enter to send");
    expect((await field(cards(reader)).boundingBox())!.height).toBe(one);

    // The box for a new comment does the same.
    await select(reader, "No. 3 is said");
    await reader.locator("#feedback-tooltip-textarea").click();
    await reader.keyboard.type("One");
    await reader.keyboard.press("Enter");
    await reader.keyboard.type("Two");
    await reader.keyboard.press("Control+Enter");
    await expect(cards(reader)).toHaveCount(2);
    expect(await cards(reader).last().locator(".reader-fb-comment").innerText()).toBe("One\nTwo");
  } finally {
    await context.close();
  }
});

test("everything on a page of its own, by chapter; back is where they were reading", async ({ page, browser }) => {
  const { bookId, token, long, short } = await book(page);
  await leave(page, token, short, "few words", "Short indeed.");
  await leave(page, token, long, "No. 30 is said here.", "Late in the chapter.");
  const { context, reader } = await open(browser, token, DESKTOP);
  try {
    await expect(reader.locator("mark.rd-mark")).toHaveCount(1);
    await reader.keyboard.press("ArrowRight");
    await expect(folio(reader)).toHaveText(/^2 \/ \d+$/);
    const at = (await folio(reader).textContent())!;

    await openContents(reader);
    await expect(reader.locator(".reader-contents")).not.toContainText("Your notes");
    const button = reader.locator(".reader-contents-feedback");
    await expect(button).toHaveText(/Your feedback\s*2/);
    await button.click();
    await expect(reader).toHaveURL(`/read/${token}/feedback`);
    await expect(everything(reader).locator("h2")).toHaveText(["Long", "Short"]);
    await expect(everything(reader).locator(".reader-fb-comment")).toHaveText(["Late in the chapter.", "Short indeed."]);

    // The keys turn no page under it, and nothing under it can be reached.
    await reader.keyboard.press("ArrowRight");
    await expect(reader.locator(".reader-topbar")).toBeHidden();

    // Back, by the browser and by its own button.
    await reader.goBack();
    await expect(everything(reader)).toHaveCount(0);
    await expect(reader).toHaveURL(`/read/${token}`);
    await expect(folio(reader)).toHaveText(at);
    await reader.goForward();
    await everything(reader).getByRole("button", { name: "Back to reading" }).click();
    await expect(folio(reader)).toHaveText(at);

    // A comment leads to its words: here, and in a chapter that is not open.
    await openContents(reader);
    await button.click();
    await everything(reader).getByText("Short indeed.").click();
    await expect(reader).toHaveURL(`/read/${token}`);
    await expect(reader.locator("#reader-content")).toContainText("Only a few words");
    await expect(reader.locator("mark.rd-mark.shown")).toHaveText("few words");
    await reader.goBack();
    await everything(reader).getByText("Late in the chapter.").click();
    await inSight(reader, "No. 30 is said here.");
    const late = (await folio(reader).textContent())!;

    // Reloaded on it, it is there again, and so is the place under it (saved a moment after).
    await reader.waitForTimeout(1500);
    await openContents(reader);
    await button.click();
    await reader.reload();
    await expect(everything(reader).locator(".reader-fb-card")).toHaveCount(2);
    await everything(reader).getByRole("button", { name: "Back to reading" }).click();
    await expect(folio(reader)).toHaveText(late);

    // A chapter this link shows no longer: still listed, leading nowhere.
    const links = (await (await page.request.get(`/api/books/${bookId}/beta-links`)).json()) as { id: string }[];
    const limited = await page.request.put(`/api/books/${bookId}/beta-links/${links[0].id}`, { data: { max_chapter_index: 0 } });
    expect(limited.ok()).toBe(true);
    await reader.goto(`/read/${token}/feedback`);
    await expect(everything(reader).locator("h2")).toHaveText(["Long", "No longer in what you can read"]);
    const gone = everything(reader).locator(".reader-all-chapter").last();
    await expect(gone.locator(".reader-fb-card")).toContainText("Short indeed.");
    await expect(gone.locator("[role=button]")).toHaveCount(0);
    await expect(gone.locator("textarea")).toBeVisible();
  } finally {
    await context.close();
  }
});

test("a page of several sections lists the comments of them all, and two on the same words", async ({ page, browser }) => {
  test.setTimeout(180_000);
  const { bookId, ids } = await novel(page);
  const token = await createBetaLink(page, bookId, "Alice");
  await leave(page, token, ids.Dusk, "dusk boat", "On the second scene.");
  await leave(page, token, ids.Dawn, "dawn boat", "On the first scene.");
  await leave(page, token, ids.Dawn, "The dawn boat landed", "The same words again.");
  await leave(page, token, ids.One, "never written", "Changed since.");
  await leave(page, token, ids.Two, "second chapter", "Elsewhere.");
  const { context, reader } = await open(browser, token, DESKTOP, "One");
  try {
    await toggle(reader).click();
    await expect(cards(reader).locator(".reader-fb-comment")).toHaveText([
      "Changed since.",
      "The same words again.",
      "On the first scene.",
      "On the second scene.",
    ]);
    await expect(cards(reader).first()).toContainText("These words have changed since.");
    // The marks lie in one another, and each has its own comment.
    for (const said of ["The same words again.", "On the first scene."]) {
      await cards(reader).filter({ hasText: said }).locator(".reader-fb-said").click();
      await expect(cards(reader).filter({ hasText: said })).toHaveClass(/current/);
      await expect(reader.locator("mark.rd-mark.shown").first()).toBeVisible();
    }
    // Taken down while a reply is half typed: it is not sent, and it is still there.
    await field(cards(reader).last()).fill("Wait, there is more");
    await reader.route("**/api/beta/**", (route) =>
      route.fulfill({ status: 403, json: { error: "this manuscript is not available right now" } }),
    );
    await send(cards(reader).last()).click();
    await expect(cards(reader).last().locator(".reader-fb-failed")).toContainText("Your reply was not sent. The author has taken");
    await openPage(reader, "Two");
    await expect(reader.locator(".reader-said")).toContainText("could not be opened");
    await expect(reader.locator("#reader-content")).toContainText("The first chapter opens here.");
    await expect(field(cards(reader).last())).toHaveValue("Wait, there is more");
  } finally {
    await context.close();
  }
});

test("the list that could not be fetched says so, and is asked for again", async ({ page, browser }) => {
  const { token, long } = await book(page);
  await leave(page, token, long, "No. 2 is said here.", "Early on.");
  const context = await browser.newContext({ baseURL: "http://localhost:3000", viewport: DESKTOP });
  try {
    const reader = await context.newPage();
    await reader.route("**/feedback", (route) => (route.request().resourceType() === "fetch" ? route.abort() : route.continue()));
    await reader.goto(`/read/${token}/feedback`);
    await expect(everything(reader)).toContainText("could not be fetched");
    await expect(everything(reader)).not.toContainText("You have left no feedback");
    await reader.unroute("**/feedback");
    await everything(reader).getByRole("button", { name: "Try again" }).click();
    await expect(everything(reader).locator(".reader-fb-comment")).toHaveText(["Early on."]);
  } finally {
    await context.close();
  }
});

test("on a phone the sidebar is a sheet, and a comment leads out of it to its words", async ({ page, browser }) => {
  const { token, long } = await book(page);
  await leave(page, token, long, "No. 9 is said here.", "On the phone.");
  const { context, reader } = await open(browser, token, PHONE);
  try {
    const at = (await folio(reader).textContent())!;
    await toggle(reader).click();
    const box = (await side(reader).boundingBox())!;
    expect(box.width).toBe(PHONE.width);
    expect(box.y).toBeGreaterThan(PHONE.height * 0.3);
    await expect(folio(reader)).toHaveText(at);
    await reader.locator(".reader-fb-backdrop").click({ position: { x: 100, y: 100 } });
    await expect(side(reader)).toHaveCount(0);
    await expect(folio(reader)).toHaveText(at);
    await toggle(reader).click();
    await cards(reader).locator(".reader-fb-said").click();
    await expect(side(reader)).toHaveCount(0);
    await inSight(reader, "No. 9 is said here.");
    expect(await reader.evaluate(() => document.documentElement.scrollWidth)).toBe(PHONE.width);
  } finally {
    await context.close();
  }
});

test("the author's preview has no feedback and gets neither", async ({ page }) => {
  const { bookId } = await book(page);
  await page.goto(`/preview/${bookId}`);
  await openPage(page, "Long");
  await expect(page.locator("#reader-content")).toContainText("No. 1 is said here.");
  await expect(page.locator(".reader-fb-toggle")).toHaveCount(0);
  await openContents(page);
  await expect(page.locator(".reader-contents-feedback")).toHaveCount(0);
});
