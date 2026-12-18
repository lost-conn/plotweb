import { test, expect, Page } from "@playwright/test";
import { createNote, openNote, openTimeline, serverChapterId, typeInEditor, unsentLabels } from "./helpers";
import { binderBook, chrome, menu, row } from "./binder-helpers";

/**
 * Phase P, P9e: Duplicate as draft (`docs/phase-p9-manuscripts.md` §4). The copy is made
 * by the server from what it holds, as new documents: editing it leaves the original as
 * it was; a scene card's note is the same note, so *Ines Varga*'s "Appears in" and the
 * timeline show both drafts; offline it is refused; this device's unsent text is sent
 * before the copy is asked for, so the copy has it; an answer lost on the way is asked
 * again without making a second copy.
 */

const BOOK = [
  { title: "Dawn", paragraphs: ["Ines counted the marker stones twice."] },
  { title: "Noon", paragraphs: ["The flats shimmered."] },
];
const DRAFT = "The Salt Road — draft 2";

type Summary = { id: string; title: string };

async function manuscripts(page: Page, bookId: string): Promise<Summary[]> {
  return (await (await page.request.get(`/api/books/${bookId}`)).json()).manuscripts ?? [];
}

async function text(page: Page, bookId: string, ms: string): Promise<string> {
  const sections = (await (await page.request.get(`/api/books/${bookId}/sections?manuscript=${ms}`)).json()) as Array<{ content: string }>;
  return sections.map((s) => s.content).join(" ");
}

const sheet = (page: Page) => page.locator(".pw-sheet-body:visible");
const chip = (page: Page, field: string) => page.locator(`#scene-card .sc-full .sc-chip[data-field=${field}]`);
const tick = (page: Page, title: string) => page.locator(`#timeline-pane .tl-hit-scene[data-title="${title}"]`);
/** Every binder row titled `title`, in binder order. */
const rows = (page: Page, title: string) =>
  page.locator("#binder .brow-wrap").filter({ has: page.locator(".btitle", { hasText: new RegExp(`^${title}$`) }) });

/** Open the duplicate sheet for The Salt Road. */
async function askForDraft(page: Page) {
  await menu(page, "The Salt Road", "Draft 2 from this manuscript");
  await expect(sheet(page).locator("#duplicate-manuscript")).toBeVisible();
  await expect(sheet(page).locator("input[placeholder='A title']")).toHaveValue(DRAFT);
}

async function openDawn(page: Page, n = 0) {
  await chrome(page);
  await rows(page, "Dawn").nth(n).locator(".brow").click();
  await expect(page.locator(".editor-title-input input")).toHaveValue("Dawn");
}

test("a draft is a copy: edit it and the original stays; Ines Varga appears in both, both on the timeline", async ({ page }) => {
  test.setTimeout(240_000);
  const bookId = await binderBook(page, "The Salt Road", BOOK);
  await createNote(page, "Ines Varga");
  await openDawn(page);
  await chip(page, "pov").locator(".sc-add").click();
  await page.locator("#scene-card-picker .sc-opt", { hasText: "Ines Varga" }).first().click();
  await expect(chip(page, "pov").filter({ hasText: "Ines Varga" })).toBeVisible();
  await chip(page, "when").locator(".sc-add").click();
  await page.locator("#scene-card-picker .sc-when input").fill("1206");
  await page.locator("#scene-card-picker .sc-when input").press("Enter");
  await expect(chip(page, "when")).toContainText("1206");
  const primary = (await manuscripts(page, bookId))[0].id;

  await askForDraft(page);
  await sheet(page).getByRole("button", { name: "Make the copy" }).click();
  await expect(sheet(page)).toHaveCount(0, { timeout: 30_000 });

  // The draft opens, saying where it came from.
  await expect(page.locator("#manuscript-view .chapters-pane-header").first()).toContainText(DRAFT, { timeout: 30_000 });
  await expect(page.locator("#copied-from")).toHaveText(/^Copied from The Salt Road on \d{1,2} [A-Z][a-z]+ \d{4}$/);
  await expect(row(page, DRAFT)).toHaveClass(/\bsel\b/);
  await expect.poll(async () => (await manuscripts(page, bookId)).map((m) => m.title)).toEqual(["The Salt Road", DRAFT]);
  const draft = (await manuscripts(page, bookId)).find((m) => m.title === DRAFT)!.id;
  expect(await text(page, bookId, draft)).toContain("marker stones");

  // Edit the copy: the original keeps its text.
  await expect(rows(page, "Dawn")).toHaveCount(2);
  await openDawn(page, 1);
  await typeInEditor(page, " Only in the second draft.");
  await expect.poll(() => text(page, bookId, draft), { timeout: 30_000 }).toContain("Only in the second draft.");
  expect(await text(page, bookId, primary)).not.toContain("second draft");
  await openDawn(page, 0);
  await expect(page.locator("#editor-main")).toContainText("marker stones");
  await expect(page.locator("#editor-main")).not.toContainText("second draft");

  // The card's note is the same note: she appears in both drafts.
  await openNote(page, "Ines Varga");
  const appears = page.locator("#note-appears");
  await expect(appears.locator(".note-rail-heading")).toHaveText("Appears in 2 scenes · POV in 2");
  await expect(appears.locator(".note-scenes-ms")).toHaveText(["The Salt Road", DRAFT]);
  await expect(appears.locator(".note-scene .note-rail-label")).toHaveText(["Dawn", "Dawn"]);

  // And the timeline has a row for each, with the dated scene in both.
  await openTimeline(page);
  // (A long name is cut short in the row's label.)
  await expect(page.locator("#timeline-pane .tl-ms-name")).toHaveText(["The Salt Road", /^The Salt Road \u2014 dr/]);
  await expect(tick(page, "Dawn")).toHaveCount(2);
});

test("offline, a duplicate is refused and nothing is made", async ({ page, context }) => {
  test.setTimeout(180_000);
  const bookId = await binderBook(page, "The Salt Road", BOOK);
  await askForDraft(page);
  await context.setOffline(true);
  await sheet(page).getByRole("button", { name: "Make the copy" }).click();
  await expect(sheet(page).locator("#duplicate-error")).toHaveText(/^Duplicating needs a connection\./);
  await context.setOffline(false);
  await sheet(page).getByRole("button", { name: "Cancel" }).click();
  await expect(sheet(page)).toHaveCount(0);
  await page.waitForTimeout(1_000);
  expect((await manuscripts(page, bookId)).length).toBe(1);
});

test("text not yet sent is sent before the copy is made, and the copy has it", async ({ page }) => {
  test.setTimeout(180_000);
  const bookId = await binderBook(page, "The Salt Road", BOOK);
  const dawn = await serverChapterId(page, bookId, "Dawn");
  const chapterSync = new RegExp(`/sync/chapter:${dawn}`);
  // The editor first takes the server's copy; only then is anything held (holding that
  // would leave the device writing into a copy of its own, kept aside when it arrives).
  const adopted = page.waitForResponse((r) => chapterSync.test(r.url()) && r.ok(), { timeout: 30_000 });
  await openDawn(page);
  await adopted;
  await expect.poll(() => unsentLabels(page)).toEqual([]);
  await page.waitForTimeout(1_000);

  // The chapter's pushes are held: what is typed stays this device's for now.
  let release: () => void = () => {};
  const gate = new Promise<void>((ok) => (release = ok));
  await page.route(chapterSync, async (route) => {
    if (route.request().method() === "POST") await gate;
    await route.continue().catch(() => {});
  });
  await typeInEditor(page, " Typed just before the copy.");
  await expect.poll(() => unsentLabels(page), { timeout: 15_000 }).toContain(`chapter:${dawn}`);

  await askForDraft(page);
  await sheet(page).getByRole("button", { name: "Make the copy" }).click();
  await expect(sheet(page).locator("#duplicate-progress")).toHaveText("Sending this device's last changes first…");
  await page.waitForTimeout(1_500);
  expect((await manuscripts(page, bookId)).length, "not asked for while the text is unsent").toBe(1);

  release();
  await expect(sheet(page)).toHaveCount(0, { timeout: 30_000 });
  await page.unrouteAll({ behavior: "ignoreErrors" });
  await expect.poll(async () => (await manuscripts(page, bookId)).length).toBe(2);
  const draft = (await manuscripts(page, bookId)).find((m) => m.title === DRAFT)!.id;
  expect(await text(page, bookId, draft)).toContain("Typed just before the copy.");
});

test("an answer lost on the way: the copy may have been made, and asking again makes no second one", async ({ page }) => {
  test.setTimeout(180_000);
  const bookId = await binderBook(page, "The Salt Road", BOOK);
  await askForDraft(page);
  // The first request reaches the server; its answer never reaches the page.
  let lost = 0;
  await page.route(/\/manuscripts\/[^/]+\/duplicate$/, async (route) => {
    if (lost++ === 0) {
      await route.fetch();
      await route.abort("failed");
    } else {
      await route.continue();
    }
  });
  await sheet(page).getByRole("button", { name: "Make the copy" }).click();
  await expect(sheet(page).locator("#duplicate-error")).toContainText("may have been made: check the binder", { timeout: 30_000 });
  await expect.poll(async () => (await manuscripts(page, bookId)).length).toBe(2);

  // Asked again (the same id): the copy already made, opened; not a third manuscript.
  await sheet(page).getByRole("button", { name: "Make the copy" }).click();
  await expect(sheet(page)).toHaveCount(0, { timeout: 30_000 });
  await expect(page.locator("#manuscript-view .chapters-pane-header").first()).toContainText(DRAFT, { timeout: 30_000 });
  await page.unrouteAll({ behavior: "ignoreErrors" });
  expect(lost).toBe(2);
  expect((await manuscripts(page, bookId)).map((m) => m.title)).toEqual(["The Salt Road", DRAFT]);
});
