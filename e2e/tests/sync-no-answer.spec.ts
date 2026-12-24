import { test, expect, Page } from "@playwright/test";
import { chapterCount, createBook, importChapters, openChapter, registerNewUser, uniqueUser, unsentLabels } from "./helpers";
import { FLIPS, GIT } from "./switches";

/**
 * "Saved" while a chapter does not reach the server: a request that is never answered
 * (`api::fetch_patiently`), and a body the server will not have (`sync::DROPPED`).
 */

test.skip(FLIPS || GIT, "on the ordinary server: run `npm test`");

const CHAPTER = "#editor-main [data-pm-editor]";
const saved = (page: Page) => page.locator(".editor-layout .save-indicator");

/** A chapter open and in step with the server, whose requests are waited for `waitMs`. */
async function openInStep(page: Page, waitMs?: number) {
  if (waitMs) {
    await page.addInitScript((ms) => localStorage.setItem("plotweb_sync_wait_ms", String(ms)), waitMs);
  }
  await registerNewUser(page, uniqueUser("silent"));
  const id = await createBook(page, "Silence");
  const [chapter] = await importChapters(page, id, [{ title: "One", paragraphs: ["Before."] }]);
  const synced = page.waitForResponse(
    (r) => r.url().endsWith(`/sync/chapter:${chapter}`) && r.request().method() === "POST" && r.ok(),
  );
  await openChapter(page, "One");
  await synced;
  await page.waitForTimeout(1000);
  return { id, chapter };
}

async function type(page: Page, words: string) {
  await page.locator(CHAPTER).click();
  await page.keyboard.press("Control+End");
  await page.keyboard.type(words);
}

/** How often the server's text of the chapter says `words`. */
async function onServer(page: Page, id: string, chapter: string, words: string) {
  const got = await (await page.request.get(`/api/books/${id}/chapters/${chapter}`)).json();
  return JSON.stringify(got.content ?? "").split(words).length - 1;
}

test("an exchange that is never answered is said, tried again, and sent once", async ({ page }) => {
  test.setTimeout(90_000);
  const { id, chapter } = await openInStep(page, 1500);
  let asked = 0;
  await page.route(new RegExp(`/sync/chapter:${chapter}$`), () => {
    asked += 1;
  });
  await type(page, " Into the silence.");
  await expect(saved(page)).toHaveText("Saved on this device", { timeout: 15_000 });
  await expect.poll(() => asked, { timeout: 30_000 }).toBeGreaterThan(1);
  await expect(saved(page)).toHaveText("Saved on this device");
  expect(await unsentLabels(page)).toContain(`chapter:${chapter}`);
  expect(await onServer(page, id, chapter, "Into the silence.")).toBe(0);

  await page.unrouteAll({ behavior: "ignoreErrors" });
  await expect(saved(page)).toHaveText("Saved", { timeout: 60_000 });
  expect(await onServer(page, id, chapter, "Into the silence.")).toBe(1);
  await expect.poll(() => unsentLabels(page)).toEqual([]);
});

test("an update the server took without saying so stays unsent, and is not doubled", async ({ page }) => {
  test.setTimeout(90_000);
  const { id, chapter } = await openInStep(page, 1500);
  let taken = 0;
  await page.route(new RegExp(`/sync/chapter:${chapter}/update$`), async (route) => {
    await route.fetch();
    taken += 1;
  });
  await type(page, " Taken in silence.");
  await expect.poll(() => taken, { timeout: 15_000 }).toBe(1);
  await expect(saved(page)).toHaveText("Saved on this device", { timeout: 15_000 });
  expect(await unsentLabels(page)).toContain(`chapter:${chapter}`);
  await page.unrouteAll({ behavior: "ignoreErrors" });
  await type(page, " And more.");
  await expect(saved(page)).toHaveText("Saved", { timeout: 60_000 });
  await expect.poll(() => onServer(page, id, chapter, "Taken in silence. And more."), { timeout: 20_000 }).toBe(1);
  await expect(page.locator(CHAPTER)).toHaveText("Before. Taken in silence. And more.");
  await expect.poll(() => unsentLabels(page)).toEqual([]);
});

test("an answer nothing can be worked out from is no \"Saved\"", async ({ page }) => {
  test.setTimeout(90_000);
  const { id, chapter } = await openInStep(page);
  let asked = 0;
  // Well framed: no changes for this device, and a state vector that is none.
  await page.route(new RegExp(`/sync/chapter:${chapter}$`), (route) => {
    asked += 1;
    return route.fulfill({
      status: 200,
      contentType: "application/octet-stream",
      body: Buffer.from([0, 0, 0, 0, 0xff, 0xff, 0xff]),
    });
  });
  await type(page, " Out of nothing.");
  await expect.poll(() => asked, { timeout: 15_000 }).toBeGreaterThan(0);
  await expect(saved(page)).toHaveText("Saved on this device", { timeout: 15_000 });
  await expect.poll(() => asked, { message: "tried again", timeout: 30_000 }).toBeGreaterThan(1);
  await expect(saved(page)).toHaveText("Saved on this device");
  expect(asked, "and not at once").toBeLessThan(6);
  expect(await unsentLabels(page)).toContain(`chapter:${chapter}`);
  await page.unrouteAll({ behavior: "ignoreErrors" });
  await expect(saved(page)).toHaveText("Saved", { timeout: 60_000 });
  expect(await onServer(page, id, chapter, "Out of nothing.")).toBe(1);
});

test("a change that is never answered is not said to have failed", async ({ page }) => {
  await page.addInitScript(() => localStorage.setItem("plotweb_sync_wait_ms", "1500"));
  await registerNewUser(page, uniqueUser("unsure"));
  let asked = 0;
  await page.route(/\/api\/books$/, async (route) => {
    if (route.request().method() !== "POST") return route.fallback();
    asked += 1;
    await route.fetch();
  });
  await page.getByRole("button", { name: "New project" }).or(page.locator(".bk-new")).first().click();
  await page.locator("input[placeholder='Project title']").fill("Heard or not");
  await page.locator(".rinch-modal__body:visible").getByRole("button", { name: "Create" }).click();
  await expect(page.getByText("may have been done all the same")).toBeVisible({ timeout: 10_000 });
  await expect(page.getByText("was not created")).toHaveCount(0);
  await page.waitForTimeout(4000);
  expect(asked, "never asked again by itself").toBe(1);
});

test("a closed chapter whose delivery is never answered is delivered all the same", async ({ page }) => {
  test.setTimeout(90_000);
  const { id, chapter } = await openInStep(page, 1500);
  let asked = 0;
  await page.route(/\/sync\//, () => {
    asked += 1;
  });
  await type(page, " Left in the silence.");
  await expect(page.locator(CHAPTER)).toContainText("Left in the silence.");
  await expect.poll(() => unsentLabels(page)).toContain(`chapter:${chapter}`);
  await page.goto("/");
  asked = 0;
  await expect.poll(() => asked, { timeout: 15_000 }).toBeGreaterThan(0);
  await page.waitForTimeout(500);
  await page.unrouteAll({ behavior: "ignoreErrors" });
  await expect.poll(() => onServer(page, id, chapter, "Left in the silence."), { timeout: 60_000 }).toBe(1);
  await expect.poll(() => unsentLabels(page)).toEqual([]);
});

// "another document": the first copy taken names one document, the next another, so the
// engine meets both a refusal that taking the copy does not settle and one it stops at.
for (const refusal of ["not this account's", "another document"]) {
  test(`typing into a chapter the server refuses (${refusal}) is said to be on this device`, async ({ page }) => {
    test.setTimeout(90_000);
    const { id, chapter } = await openInStep(page);
    let refused = 0;
    let copies = 0;
    await page.route(new RegExp(`/sync/chapter:${chapter}(/update)?$`), async (route) => {
      if (route.request().method() === "GET") {
        const real = await route.fetch();
        copies += 1;
        return route.fulfill({ response: real, headers: { ...real.headers(), "x-plotweb-lineage": `doc-${copies}` } });
      }
      refused += 1;
      return route.fulfill({
        status: refusal === "another document" ? 409 : 403,
        contentType: "application/json",
        body: JSON.stringify({ error: "no" }),
      });
    });
    // The first is refused with an edit in hand; the ones after it, once it was dropped.
    await type(page, " First.");
    await expect.poll(() => refused, { timeout: 15_000 }).toBeGreaterThan(0);
    await expect(saved(page)).toHaveText("Saved on this device", { timeout: 15_000 });
    await type(page, " Second.");
    await page.waitForTimeout(4500);
    await expect(saved(page)).toHaveText("Saved on this device");
    expect(await unsentLabels(page)).toContain(`chapter:${chapter}`);
    expect(await onServer(page, id, chapter, "Second.")).toBe(0);
    expect(refused, "not asked again and again").toBeLessThan(8);
    if (refusal === "another document") {
      await expect.poll(() => copies, { timeout: 20_000 }).toBe(2);
      await type(page, " Third.");
      await page.waitForTimeout(3000);
      await expect(saved(page)).toHaveText("Saved on this device");
    }

    // The server has it again: opened anew, everything typed goes.
    await page.unrouteAll({ behavior: "ignoreErrors" });
    await page.reload();
    await openChapter(page, "One");
    await expect.poll(() => onServer(page, id, chapter, "First. Second."), { timeout: 30_000 }).toBe(1);
    await expect(saved(page)).toHaveText("Saved");
  });
}

test("a chapter refused with nothing unsent counts what is typed after", async ({ page }) => {
  test.setTimeout(90_000);
  const { chapter } = await openInStep(page);
  let refused = 0;
  await page.route(new RegExp(`/sync/chapter:${chapter}$`), (route) => {
    refused += 1;
    return route.fulfill({ status: 403, contentType: "application/json", body: '{"error":"no"}' });
  });
  // Its own poll meets the refusal: nothing was typed yet.
  await expect.poll(() => refused, { timeout: 30_000 }).toBe(1);
  await expect(saved(page)).toHaveText("Saved");
  await type(page, " After it.");
  await expect(saved(page)).toHaveText("Saved on this device", { timeout: 10_000 });
  expect(await unsentLabels(page)).toContain(`chapter:${chapter}`);
});

test("the word count is of the text shown, not of the server's", async ({ page }) => {
  test.setTimeout(90_000);
  const { id } = await openInStep(page);
  const words = page.locator(".editor-layout .editor-word-count");
  await expect(words).toHaveText("1 word");
  await page.route(/\/sync\//, (route) => route.abort());
  await type(page, " Typed offline.");
  await expect.poll(() => unsentLabels(page)).not.toEqual([]);
  await page.reload();
  await openChapter(page, "One");
  await expect(page.locator(CHAPTER)).toHaveText("Before. Typed offline.");
  await expect(words).toHaveText("3 words");
  await expect(page.locator(".sc-chip.words").first()).toContainText("3");
  // Not opened since, it is counted from what this device holds of it.
  await page.goto(`/project/${id}`);
  await expect(chapterCount(page, "One")).toHaveText("3", { timeout: 15_000 });
});
