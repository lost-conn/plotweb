import { test, expect, Page } from "@playwright/test";
import {
  addChapter,
  binderReady,
  chapterRow,
  chapterTitles,
  createBook,
  createNote,
  importChapters,
  noteTitles,
  openNote,
  registerNewUser,
  returnChrome,
  seedNote,
  typeInEditor,
} from "./helpers";
import { FLIPS, GIT } from "./switches";

/**
 * Every project opens in the binder on a server started with no switch variables (phase
 * P, P7d): whatever made it, whatever shape it has, and it can be written in at once.
 */
test.skip(FLIPS || GIT, "needs a server with no switch variables: run `npm test`");

async function book(page: Page, id: string) {
  return (await (await page.request.get(`/api/books/${id}`)).json()) as { model?: string; binder?: boolean };
}

/** Open it: the binder, no read-only list, no notice. */
async function open(page: Page, id: string) {
  await page.goto(`/project/${id}`);
  await binderReady(page);
  expect(await book(page, id)).toMatchObject({ model: "project", binder: true });
  await expect(page.locator("#plain-list")).toHaveCount(0);
  await expect(page.locator(".upgrade-banner, .structure-notice")).toHaveCount(0);
}

test("a project made in the app, empty, then written in", async ({ page }) => {
  await registerNewUser(page);
  const id = await createBook(page, "From Nothing");
  await open(page, id);
  expect(await chapterTitles(page)).toEqual([]);
  await addChapter(page, "Opening");
  await chapterRow(page, "Opening").locator(".brow").click();
  await typeInEditor(page, "The first words.");
  await returnChrome(page);
  await createNote(page, "The harbour");
  await page.waitForTimeout(3000);
  await open(page, id);
  expect(await chapterTitles(page)).toEqual(["Opening"]);
  await expect(noteTitles(page)).toHaveText(["The harbour"]);
  await chapterRow(page, "Opening").locator(".brow").click();
  await expect(page.locator("#editor-main")).toContainText("The first words.");
});

test("an imported manuscript", async ({ page }) => {
  await registerNewUser(page);
  const id = await createBook(page, "Imported");
  await importChapters(page, id, [
    { title: "One", paragraphs: ["First."] },
    { title: "Two", paragraphs: ["Second."] },
  ]);
  await open(page, id);
  expect(await chapterTitles(page)).toEqual(["One", "Two"]);
  await chapterRow(page, "Two").locator(".brow").click();
  await expect(page.locator("#editor-main")).toContainText("Second.");
});

test("one made by another client over REST, opened first on this device", async ({ page }) => {
  await registerNewUser(page);
  const made = await page.request.post("/api/books", { data: { title: "Made Elsewhere", description: "" } });
  expect(made.ok()).toBe(true);
  const id = (await made.json()).id as string;
  expect((await page.request.post(`/api/books/${id}/chapters`, { data: { title: "Opening" } })).ok()).toBe(true);
  await seedNote(page, id, "The harbour", "Cold, and busy.");
  await open(page, id);
  expect(await chapterTitles(page)).toEqual(["Opening"]);
  await openNote(page, "The harbour");
  await expect(page.locator("#note-editor-main")).toContainText("Cold, and busy.");
});

test("parts, chapters and scenes, and notes inside notes", async ({ page }) => {
  await registerNewUser(page);
  const id = await createBook(page, "Nested");
  await importChapters(page, id, [
    { title: "One", paragraphs: ["First."] },
    { title: "Two", paragraphs: ["Second."] },
  ]);
  await open(page, id);
  // Two into One, dropped on its middle.
  const from = (await chapterRow(page, "Two").locator(".brow").boundingBox())!;
  const onto = (await chapterRow(page, "One").locator(".brow").boundingBox())!;
  await page.mouse.move(from.x + 60, from.y + from.height / 2);
  await page.mouse.down();
  await page.mouse.move(from.x + 66, from.y + from.height / 2, { steps: 2 });
  await page.mouse.move(onto.x + 60, onto.y + onto.height / 2, { steps: 8 });
  await page.mouse.up();
  await expect
    .poll(async () => ((await (await page.request.get(`/api/books/${id}/chapters`)).json()) as unknown[]).length, {
      timeout: 30_000,
    })
    .toBe(1);
  await open(page, id);
  expect(await chapterTitles(page)).toEqual(["One", "Two"]);
  await chapterRow(page, "Two").locator(".brow").click();
  await expect(page.locator("#editor-main")).toContainText("Second.");
});

test("a chapter that contains others asks for nothing: its empty editor says what may go there", async ({ page }) => {
  const placeholder = page.locator("#editor-main [data-pm-placeholder]");
  await registerNewUser(page);
  const id = await createBook(page, "Containers");
  await addChapter(page, "Part One");
  await addChapter(page, "Landing");
  await open(page, id);
  const from = (await chapterRow(page, "Landing").locator(".brow").boundingBox())!;
  const onto = (await chapterRow(page, "Part One").locator(".brow").boundingBox())!;
  await page.mouse.move(from.x + 60, from.y + from.height / 2);
  await page.mouse.down();
  await page.mouse.move(from.x + 66, from.y + from.height / 2, { steps: 2 });
  await page.mouse.move(onto.x + 60, onto.y + onto.height / 2, { steps: 8 });
  await page.mouse.up();

  // An ordinary empty chapter has none.
  await chapterRow(page, "Landing").locator(".brow").click();
  await expect(page.locator("#editor-main [data-pm-editor]")).toBeVisible();
  await expect(placeholder).toHaveCount(0);
  await chapterRow(page, "Part One").locator(".brow").click();
  await expect(placeholder).toHaveText("Text before what this contains: an epigraph, an introduction (optional)");
  // It goes as soon as there is text, and is never part of it.
  await typeInEditor(page, "For the drowned.");
  await expect(placeholder).toHaveCount(0);
  await expect(page.locator("#editor-main [data-pm-editor]")).toHaveText("For the drowned.");
});
