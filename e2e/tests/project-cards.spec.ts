import { test, expect, Page, APIRequestContext } from "@playwright/test";
import * as fs from "fs";
import * as path from "path";
import {
  addChapter,
  createBook,
  createNote,
  openChapter,
  registerNewUser,
  returnChrome,
  serverNotes,
  typeInEditor,
} from "./helpers";

/**
 * Phase P, slice P6: projects in the chrome.
 *
 * The dashboard shows project cards. A project with one manuscript (every project
 * until P9) reads exactly like the book card it replaced (title, words and chapters,
 * edited), with a footer counting manuscripts and notes, and opens straight into its
 * manuscript at `/project/{id}`. An old `/book/{id}` link still opens it.
 *
 * Runs in both suite modes; the project-backed check needs the cut-over server.
 */

/** The dashboard card for `title`. */
const card = (page: Page, title: string) =>
  page.locator(".shelf .bk", { has: page.locator(".bk-meta-title", { hasText: title }) }).first();

async function backToDashboard(page: Page) {
  await returnChrome(page);
  await page.locator('.ws-tools .tool[data-tip="All projects"]').click();
  await expect(page.locator(".shelf .bk").first()).toBeVisible();
}

async function expectProjectOpen(page: Page, id: string, title: string) {
  await expect(page).toHaveURL(new RegExp(`/project/${id}$`));
  await expect(page.locator(".book-workspace")).toBeVisible();
  await expect(page.locator(".ws-book-title", { hasText: title })).toBeVisible();
  // Straight into the manuscript: the same sidebar a book had.
  await expect(page.locator(".pw-section-header", { hasText: "Manuscript" })).toBeVisible();
}

async function serverBook(request: APIRequestContext, id: string) {
  const res = await request.get(`/api/books/${id}`);
  expect(res.ok()).toBeTruthy();
  return res.json();
}

/** Reload the dashboard until the card's `selector` reads `text` (counts arrive by REST,
 * after a sync or autosave has landed). */
async function expectCardText(page: Page, title: string, selector: string, text: string) {
  await expect(async () => {
    await page.goto("/");
    await expect(card(page, title).locator(selector)).toHaveText(text, { timeout: 2_000 });
  }).toPass({ timeout: 30_000 });
}

test("a new project is a one-manuscript card and opens straight into its manuscript", async ({ page }) => {
  await registerNewUser(page);
  await expect(page.getByText("No projects yet")).toBeVisible();
  await expect(page.getByText("Create your first project to get started")).toBeVisible();

  const id = await createBook(page, "Ashfall");
  await expectProjectOpen(page, id, "Ashfall");
  await addChapter(page, "Opening");
  await openChapter(page, "Opening");
  await typeInEditor(page, "Five words in the opening.");
  await expect.poll(async () => (await serverBook(page.request, id)).word_count, { timeout: 30_000 }).toBe(5);
  await returnChrome(page);
  await createNote(page, "Cast");
  // On a project-backed book the note reaches the server with the device's next project
  // sync (a 1.5s debounce). `expectCardText` reloads the page, and a reload before that
  // push leaves the note on this device until the book is reopened (the gap
  // `project-leave-delivery.spec.ts` records). This test is about the card, so it leaves
  // once the server has the note.
  await serverNotes(page, id, ["Cast"]);

  await backToDashboard(page);
  const c = card(page, "Ashfall");
  await expectCardText(page, "Ashfall", ".bk-meta-foot", "1 manuscript · 1 note");
  // Word for word today's book card.
  await expect(c.locator(".bk-meta-stats")).toHaveText("5 words · 1 chapters");
  await expect(c.locator(".bk-meta-edited")).toHaveText(/^edited /);
  await expect(c.locator(".bk-mss")).toHaveCount(0);

  const book = await serverBook(page.request, id);
  expect(book.manuscripts).toEqual([{ id, title: "Ashfall", word_count: 5 }]);
  expect(book.note_count).toBe(1);

  // The "New project" tile and dialog.
  await page.locator(".bk-new").click();
  const modal = page.locator(".rinch-modal__body:visible");
  await expect(page.locator(".rinch-modal:visible")).toContainText("New project");
  await expect(modal.locator("input[placeholder='Project title']")).toBeVisible();
  await modal.getByRole("button", { name: "Cancel" }).click();

  await c.locator(".bk-jacket").click();
  await expectProjectOpen(page, id, "Ashfall");
  await expect(page.locator(".sidebar-chapter-item", { hasText: "Opening" })).toBeVisible();
});

test("an old /book/ link opens the project at its new address", async ({ page }) => {
  await registerNewUser(page);
  const id = await createBook(page, "Old Link");
  await page.goto(`/book/${id}`);
  await expectProjectOpen(page, id, "Old Link");
});

test("a project-backed project's card reads exactly as its book card did", async ({ page }) => {
  test.skip(!process.env.PLOTWEB_E2E_CUTOVER, "requires a cut-over server");
  test.skip(!!process.env.PLOTWEB_E2E_PROJECTS, "flips a book onto its project through the projects file");
  const projectsFile = path.join(
    fs.readFileSync(path.join(__dirname, "..", ".e2e-state"), "utf8").trim(),
    "projects-books",
  );
  try {
    await page.addInitScript(() => window.localStorage.setItem("plotweb_sync", "1"));
    await registerNewUser(page);
    const id = await createBook(page, "Flagged");
    await addChapter(page, "One");
    await openChapter(page, "One");
    await typeInEditor(page, "Three words here.");
    await expect.poll(async () => (await serverBook(page.request, id)).word_count, { timeout: 30_000 }).toBe(3);
    await backToDashboard(page);
    await expectCardText(page, "Flagged", ".bk-meta-stats", "3 words · 1 chapters");
    // Title, words and chapters, the footer ("edited" may tick over meanwhile).
    const lines = async () =>
      Promise.all(
        [".bk-meta-title", ".bk-meta-stats", ".bk-meta-foot"].map((s) =>
          card(page, "Flagged").locator(s).innerText(),
        ),
      );
    const before = await lines();
    expect(before).toEqual(["Flagged", "3 words · 1 chapters", "1 manuscript · 0 notes"]);

    fs.appendFileSync(projectsFile, `${id}\n`);
    await expect.poll(async () => (await serverBook(page.request, id)).model ?? "book", { timeout: 15_000 }).toBe(
      "project",
    );
    await page.goto("/");
    await expect(card(page, "Flagged").locator(".bk-meta-stats")).toBeVisible();
    expect(await lines()).toEqual(before);
    expect((await serverBook(page.request, id)).manuscripts).toEqual([{ id, title: "Flagged", word_count: 3 }]);

    await card(page, "Flagged").locator(".bk-jacket").click();
    await expectProjectOpen(page, id, "Flagged");
    await expect(page.locator(".sidebar-chapter-item", { hasText: "One" })).toBeVisible();
  } finally {
    fs.rmSync(projectsFile, { force: true });
  }
});
