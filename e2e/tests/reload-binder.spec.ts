import { test, expect, Page } from "@playwright/test";
import { openChapter, typeInEditor, unsentLabels } from "./helpers";
import { binderBook, menu, row, serverSections, titlesIn } from "./binder-helpers";
import { FLIPS, GIT } from "./switches";

/**
 * A binder edit made just before the page goes is not lost (`plotweb-web/src/unstored.rs`).
 *
 * The project is stored as a whole, several round trips behind the edit. The first test
 * loses that race for real; the others hold the store, so that nothing changed is ever
 * stored by the page that goes.
 */

test.skip(FLIPS || GIT, "on the ordinary server: run `npm test`");

const BOOK = ["One", "Two", "Three"].map((title) => ({ title, paragraphs: [`${title}.`] }));
const KEPT = "plotweb_typing/";

/** From `hold` on, in this page, no write of a project is acknowledged or committed. */
async function holdable(page: Page) {
  await page.context().addInitScript(() => {
    const put = IDBObjectStore.prototype.put;
    IDBObjectStore.prototype.put = function (this: IDBObjectStore, value: unknown, key?: IDBValidKey) {
      const request = put.call(this, value, key);
      if ((window as any).holdProject && /^project:/.test(String(key))) {
        (window as any).held = ((window as any).held ?? 0) + 1;
        request.addEventListener("success", (e) => e.stopImmediatePropagation());
        const store = this;
        const alive = () => (store.get("nothing").onsuccess = alive);
        alive();
      }
      return request;
    };
  });
}

const hold = (page: Page) => page.evaluate(() => void ((window as any).holdProject = true));
const held = (page: Page) => expect.poll(() => page.evaluate(() => (window as any).held ?? 0)).toBeGreaterThan(0);
const kept = (page: Page) =>
  page.evaluate((p) => Object.keys(localStorage).filter((k) => k.startsWith(p)).length, KEPT);

/** Nothing is left waiting: no entry, nothing marked unsent. */
async function settled(page: Page) {
  await expect.poll(() => kept(page)).toBe(0);
  await expect.poll(() => unsentLabels(page), { timeout: 20_000 }).toEqual([]);
}

/** Rename a row; its new title is not on show until it is stored. */
async function rename(page: Page, title: string, to: string) {
  await menu(page, title, "Rename");
  const input = page.locator("#binder input#chapter-inline-title");
  await expect(input).toBeFocused();
  await input.fill(to);
  await input.press("Enter");
}

test("a rename survives leaving at once", async ({ page }) => {
  test.setTimeout(120_000);
  const id = await binderBook(page, "Race", BOOK);
  let name = "One";
  const lost: string[] = [];
  for (let i = 0; i < 6; i++) {
    await page.evaluate(() => {
      window.addEventListener("keydown", (e) => e.key === "Enter" && setTimeout(() => (location.href = "about:blank")), true);
    });
    const gone = page.waitForURL("about:blank");
    await rename(page, name, `One ${i}`).catch(() => {});
    await gone;
    await page.goto(`/project/${id}`);
    await expect(row(page, "Two")).toBeVisible({ timeout: 30_000 });
    const there = await expect(row(page, `One ${i}`))
      .toBeVisible({ timeout: 3_000 })
      .then(() => true, () => false);
    if (there) name = `One ${i}`;
    else lost.push(`One ${i}`);
  }
  expect(lost).toEqual([]);
});

/** What is saved because the page goes has no time at all to be stored. */
test("a synopsis being typed survives leaving", async ({ page }) => {
  test.setTimeout(120_000);
  const id = await binderBook(page, "Card", BOOK);
  await openChapter(page, "One");
  await page.locator(".scene-card .sc-full .sc-syn").click();
  const field = page.locator(".scene-card .sc-full .sc-syn-input");
  await expect(field).toBeFocused();
  await page.keyboard.type("She leaves at dawn.");
  await page.goto("about:blank");
  await page.goto(`/project/${id}`);
  await openChapter(page, "One");
  await expect(page.locator(".scene-card .sc-full .sc-syn")).toContainText("She leaves at dawn.");
});

test("what was changed in the binder survives a reload, and reaches the server once", async ({ page }) => {
  test.setTimeout(120_000);
  await holdable(page);
  const id = await binderBook(page, "Held", BOOK);
  await settled(page);
  await hold(page);
  await rename(page, "One", "First");
  await held(page);
  await menu(page, "Two", "Delete");
  expect(await kept(page), "nothing is written per edit").toBe(0);
  await page.reload();
  await expect(row(page, "First")).toBeVisible({ timeout: 30_000 });
  await expect.poll(() => titlesIn(page, 0)).toEqual(["Held", "First", "Three"]);
  await expect.poll(() => serverSections(page, id), { timeout: 20_000 }).toEqual(["First", "Three"]);
  await settled(page);
  await page.reload();
  await expect(row(page, "First")).toBeVisible({ timeout: 30_000 });
  await expect.poll(() => titlesIn(page, 0)).toEqual(["Held", "First", "Three"]);
  await expect(page.getByText("never reached the server")).toHaveCount(0);
});

test("a binder change is delivered from the dashboard", async ({ page }) => {
  test.setTimeout(120_000);
  await holdable(page);
  const id = await binderBook(page, "Left", BOOK);
  await settled(page);
  await hold(page);
  await rename(page, "One", "First");
  await held(page);
  // Its book is not opened again.
  await page.goto("/");
  await expect.poll(() => serverSections(page, id), { timeout: 20_000 }).toEqual(["First", "Two", "Three"]);
  await settled(page);
});

test("a chapter made as the page went can be written, offline too", async ({ page }) => {
  test.setTimeout(120_000);
  await holdable(page);
  const id = await binderBook(page, "New", BOOK);
  await settled(page);
  await page.route(/\/sync\//, (route) => route.abort());
  await hold(page);
  await page.locator("#binder .badd[title='New chapter']").click();
  await held(page);
  for (let i = 0; i < 2; i++) {
    await page.reload();
    await expect.poll(async () => (await titlesIn(page, 0)).length, { timeout: 30_000 }).toBe(5);
  }
  await page.unrouteAll({ behavior: "ignoreErrors" });
  await page.reload();
  await expect.poll(async () => (await titlesIn(page, 0)).length, { timeout: 30_000 }).toBe(5);
  const made = (await titlesIn(page, 0))[4];
  await expect.poll(() => serverSections(page, id), { timeout: 20_000 }).toEqual(["One", "Two", "Three", made]);
  await openChapter(page, made);
  await typeInEditor(page, "Its first words.");
  await expect
    .poll(async () => JSON.stringify(await (await page.request.get(`/api/books/${id}/sections`)).json()), {
      timeout: 20_000,
    })
    .toContain("Its first words.");
  await settled(page);
  await expect(page.getByText("never reached the server")).toHaveCount(0);
});

test("a change in a project open in another tab is taken in there", async ({ page, context }) => {
  test.setTimeout(120_000);
  await holdable(page);
  const id = await binderBook(page, "Tabs", BOOK);
  await settled(page);
  const other = await context.newPage();
  await other.goto(`/project/${id}`);
  await expect(row(other, "One")).toBeVisible({ timeout: 30_000 });
  await other.waitForTimeout(1500);
  await page.bringToFront();
  await hold(page);
  await rename(page, "One", "First");
  await held(page);
  await page.close({ runBeforeUnload: true });
  await expect(row(other, "First")).toBeVisible({ timeout: 20_000 });
  await expect.poll(() => serverSections(other, id), { timeout: 20_000 }).toEqual(["First", "Two", "Three"]);
  await settled(other);
});
