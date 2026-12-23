import { test, expect, Page } from "@playwright/test";
import { binderReady, noteRow as row, noteTitles as titles, openSheet, openTimeline, registerNewUser } from "./helpers";

/**
 * The notes in the binder, and the filter over them (Q6; the filter is shared with the
 * timeline).
 *
 * What is guarded here:
 *
 * 1. **Every note is listed**, one tree rather than a section per facet — a character
 *    with a lifespan appears once, marked as both.
 * 2. **The filter narrows it**, including the "any of" group, which is the state the
 *    wireframe flagged as badly named: it means *at least one of these*, so two chips
 *    in it must widen the result rather than intersect it.
 * 3. **An ancestor of a match is kept** (faint) instead of dropped, or a match filed
 *    under a non-matching parent would vanish with it.
 * 4. **Touch.** A scrollable list of clickable rows is exactly the shape that broke on
 *    touch before (rinch dispatches `onclick` on pointerdown), and these rows are also
 *    drag sources, so both gestures are driven here: a drag scrolls and opens nothing,
 *    a tap opens.
 *
 * Dragging has its own specs (`notes-dnd.spec.ts`, `binder.spec.ts`), and opening a note
 * from a row, which must save the one being left, is in `notes-flush-on-exit.spec.ts`.
 */

const NOTE_EDITOR = "#note-editor-main [data-pm-editor]";

/** A filter chip, by its label (`entity`, `#siege`, …). */
function chip(page: Page, label: string) {
  return page.locator("#binder .fchip", {
    has: page.locator(".lbl", { hasText: new RegExp(`^${label}$`) }),
  });
}

/** Click a chip `times` times, walking the off → must → any of → without cycle. */
async function cycleChip(page: Page, label: string, times: number) {
  for (let i = 0; i < times; i++) await chip(page, label).click();
}

/** Whether a row is only there as the way to a match. */
async function expectFaint(page: Page, title: string, faint: boolean) {
  await expect(page.locator("#binder .is-muted .btitle", { hasText: title })).toHaveCount(faint ? 1 : 0);
}

/**
 * Make the book over HTTP, *without opening it* — the whole seed has to be on the
 * server before this browser sees the book for the first time.
 *
 * Seeding before the first visit is the simplest way to put a whole outline on screen in
 * one go.
 */
async function seedBook(page: Page, title: string): Promise<string> {
  const resp = await page.request.post(`/api/books`, {
    data: { title, description: "", cover_image: null },
  });
  if (!resp.ok()) throw new Error(`create book: ${resp.status()}`);
  return ((await resp.json()) as { id: string }).id;
}

/**
 * Create notes over HTTP, with their facets. Same reasoning as [`seedBook`]: call it
 * before the book page is ever opened.
 *
 * Returns the created ids by title.
 */
async function seedNotes(
  page: Page,
  bookId: string,
  notes: Array<{ title: string; parent?: string; patch?: Record<string, unknown> }>,
): Promise<Map<string, string>> {
  const ids = new Map<string, string>();
  for (const n of notes) {
    const resp = await page.request.post(`/api/books/${bookId}/notes`, {
      data: { title: n.title, parent_id: n.parent ? ids.get(n.parent) : null, color: "teal" },
    });
    if (!resp.ok()) throw new Error(`create note ${n.title}: ${resp.status()}`);
    const id = ((await resp.json()) as { id: string }).id;
    ids.set(n.title, id);
    if (n.patch) await patchNote(page, bookId, id, n.patch);
  }
  return ids;
}

/** Give a note a facet / span / tags through the same PATCH the UI uses. */
async function patchNote(
  page: Page,
  bookId: string,
  noteId: string,
  data: Record<string, unknown>,
) {
  const resp = await page.request.put(`/api/books/${bookId}/notes/${noteId}`, { data });
  if (!resp.ok()) throw new Error(`patch note: ${resp.status()}`);
}

/** A body whose text is `text` — the server derives #/@/$ edges from it on write. */
function body(text: string) {
  return JSON.stringify({
    type: "doc",
    content: [{ type: "paragraph", content: [{ type: "text", text }] }],
  });
}

/** One base unit (a year, in the default calendar) in ticks. See `note_time.rs`. */
const YEAR = 31_536_000;

test("the binder lists every note once, marked with its facets and its dates", async ({ page }) => {
  await registerNewUser(page);
  const bookId = await seedBook(page, "Outline Novel");
  // Vess is the case the facet design exists for: an entity that also carries a
  // lifespan. One note, one row — not one per facet.
  await seedNotes(page, bookId, [
    { title: "House Vaun" },
    {
      title: "Vess Calloran",
      patch: {
        is_entity: true,
        span: {
          start: { tick: 1181 * YEAR, precision: 0 },
          end: { tick: 1211 * YEAR, precision: 0 },
          approximate: false,
          open_ended: false,
        },
      },
    },
    {
      title: "The Siege of Vaun",
      patch: {
        span: {
          start: { tick: 1206 * YEAR, precision: 0 },
          approximate: false,
          open_ended: false,
        },
      },
    },
  ]);

  await page.goto(`/book/${bookId}`);
  await expect(titles(page)).toHaveText([
    "House Vaun",
    "Vess Calloran",
    "The Siege of Vaun",
  ]);
  // Both facets show, and the event's mark says when.
  const entity = (title: string) => row(page, title).locator(".bfacet.entity");
  const event = (title: string) => row(page, title).locator(".bfacet.event");
  await expect(entity("Vess Calloran")).toHaveCount(1);
  await expect(event("Vess Calloran")).toHaveAttribute("title", "1181 – 1211");
  await expect(entity("The Siege of Vaun")).toHaveCount(0);
  await expect(event("The Siege of Vaun")).toHaveAttribute("title", "1206");
  // Lore carries neither.
  await expect(row(page, "House Vaun").locator(".bfacet")).toHaveCount(0);
});

test("the facet filter narrows the tree and keeps the path to a match", async ({ page }) => {
  await registerNewUser(page);
  const bookId = await seedBook(page, "Filter Novel");
  // Vess is filed under House Vaun (lore), which is what makes this the ancestor case.
  await seedNotes(page, bookId, [
    { title: "House Vaun" },
    { title: "Vess Calloran", parent: "House Vaun", patch: { is_entity: true } },
    { title: "Amberwork" },
  ]);

  await page.goto(`/book/${bookId}`);
  await binderReady(page);
  await expect(page.locator("#binder .notes-filter-status")).toHaveText("3 notes");

  // One click on the `entity` chip = "must".
  await cycleChip(page, "entity", 1);
  await expect(chip(page, "entity")).toHaveAttribute("data-state", "must");
  await expect(page.locator("#binder .notes-filter-status")).toHaveText("1 of 3 notes · must entity");

  // Amberwork is gone; House Vaun stays as the path to Vess, but faint.
  await expect(titles(page)).toHaveText(["House Vaun", "Vess Calloran"]);
  await expectFaint(page, "House Vaun", true);
  await expectFaint(page, "Vess Calloran", false);

  // "without" (three more clicks: any of → without) inverts it.
  await cycleChip(page, "entity", 2);
  await expect(chip(page, "entity")).toHaveAttribute("data-state", "without");
  await expect(titles(page)).toHaveText(["House Vaun", "Amberwork"]);

  // Clearing restores the whole tree.
  await page.locator("#binder .notes-filter-clear").click();
  await expect(titles(page)).toHaveText(["House Vaun", "Vess Calloran", "Amberwork"]);
});

test("'any of' means at least one of the group, not all of them", async ({ page }) => {
  // The semantics behind the rename. With two tag chips in the group, a note holding
  // *either* tag must survive — if this behaved like `must`, the result would be empty.
  await registerNewUser(page);
  const bookId = await seedBook(page, "Any Of Novel");
  await seedNotes(page, bookId, [
    { title: "The Siege", patch: { content: body("#siege ") } },
    { title: "Corin's ride", patch: { content: body("#act-two ") } },
    { title: "Amberwork" },
  ]);

  await page.goto(`/book/${bookId}`);
  await binderReady(page);

  // Tag chips only exist once something is tagged.
  await expect(chip(page, "#siege")).toBeVisible();
  await expect(chip(page, "#act-two")).toBeVisible();

  // Two clicks each: off → must → any of.
  await cycleChip(page, "#siege", 2);
  await cycleChip(page, "#act-two", 2);
  await expect(chip(page, "#siege")).toHaveAttribute("data-state", "any");
  await expect(titles(page)).toHaveText(["The Siege", "Corin's ride"]);
  await expect(page.locator("#binder .notes-filter-status")).toHaveText(
    "2 of 3 notes · any of #siege, #act-two",
  );

  // The contrast: the same two chips in `must` intersect, and no note holds both
  // tags — so the identical pair of clicks means something else entirely.
  await cycleChip(page, "#siege", 3); // any of → without → off → must
  await cycleChip(page, "#act-two", 3);
  await expect(chip(page, "#siege")).toHaveAttribute("data-state", "must");
  await expect(chip(page, "#act-two")).toHaveAttribute("data-state", "must");
  await expect(titles(page)).toHaveCount(0);
  await expect(page.locator("#binder .notes-filter-status")).toContainText("0 of 3 notes");
});

test("the filter is the timeline's too", async ({ page }) => {
  await registerNewUser(page);
  const bookId = await seedBook(page, "Shared Filter Novel");
  const at = (year: number) => ({
    span: { start: { tick: year * YEAR, precision: 0 }, approximate: false, open_ended: false },
  });
  await seedNotes(page, bookId, [
    { title: "A note" },
    { title: "The siege", patch: { ...at(1206), content: body("#war ") } },
    { title: "The wedding", patch: at(1207) },
  ]);
  await page.goto(`/book/${bookId}`);
  await binderReady(page);

  // Narrowed in the binder, then on the timeline: the same notes, and the same chip.
  await cycleChip(page, "#war", 1);
  await expect(titles(page)).toHaveText(["The siege"]);
  await openTimeline(page);
  await expect(page.locator("#notes-timeline .tl-event")).toHaveCount(1);
  await page.locator("#tl-filter-button").click();
  const there = page.locator("#timeline-pane .fchip", { has: page.locator(".lbl", { hasText: /^#war$/ }) });
  await expect(there).toHaveAttribute("data-state", "must");

  // And let go there, it is let go in the binder.
  await page.locator("#tl-filter-clear").click();
  await expect(titles(page)).toHaveText(["A note", "The siege", "The wedding"]);
  await expect(page.locator("#notes-timeline .tl-event")).toHaveCount(2);
});

test("the binder scrolls under a finger and a tap still opens a note", async ({ browser }) => {
  // rinch dispatches `onclick` on pointerdown so drags arm immediately; a scrollable
  // list of clickable rows is the shape that broke on touch. These rows are also drag
  // sources (`draggable="true"`), which takes a different path through rinch's pointer
  // handling than the reader's chapter list — so it is driven here too. At this
  // width the binder is a bottom sheet.
  const ctx = await browser.newContext({
    viewport: { width: 390, height: 700 },
    hasTouch: true,
    isMobile: true,
  });
  const page = await ctx.newPage();
  const cdp = await ctx.newCDPSession(page);

  await registerNewUser(page);
  const bookId = await seedBook(page, "Touch Outline Novel");
  await seedNotes(
    page,
    bookId,
    // Zero-padded so "Row 2" cannot also match "Row 20" when a row is located by title.
    Array.from({ length: 20 }, (_, i) => ({ title: `Row ${String(i + 1).padStart(2, "0")}` })),
  );
  await page.goto(`/book/${bookId}`);
  await binderReady(page);
  await openSheet(page);
  await expect(row(page, "Row 01")).toBeVisible();

  const pane = page.locator("#binder");
  const overflows = await pane.evaluate((el) => el.scrollHeight > el.clientHeight + 4);
  expect(overflows, "the binder must actually overflow for this to mean anything").toBe(true);

  // ── Drag: scrolls the pane, opens nothing. ──
  const box = await row(page, "Row 03").boundingBox();
  if (!box) throw new Error("no row box");
  const x = box.x + box.width / 2;
  const y0 = box.y + box.height / 2;
  await cdp.send("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: [{ x, y: y0 }] });
  for (let dy = 20; dy <= 200; dy += 20) {
    await cdp.send("Input.dispatchTouchEvent", {
      type: "touchMove",
      touchPoints: [{ x, y: y0 - dy }],
    });
  }
  await cdp.send("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });

  await expect.poll(() => pane.evaluate((el) => el.scrollTop)).toBeGreaterThan(10);
  await expect(page.locator(NOTE_EDITOR)).toBeHidden();

  // ── Tap: opens the note under the finger. ──
  // The swipe leaves a fling running, and a fling keeps scrolling after a
  // programmatic reset — so a row measured straight after `scrollTop = 0` can be a
  // row or more away by the time the tap lands, and the tap opens its neighbour.
  // That was the "tap opened the row below" flake; how far the fling carries varies
  // from build to build, so wait for it to finish rather than racing it.
  await expect
    .poll(async () => {
      const a = await pane.evaluate((el) => el.scrollTop);
      await page.waitForTimeout(120);
      return a === (await pane.evaluate((el) => el.scrollTop));
    })
    .toBe(true);
  await pane.evaluate((el) => {
    el.scrollTop = 0;
  });
  await expect.poll(() => pane.evaluate((el) => el.scrollTop)).toBe(0);
  const tapBox = await row(page, "Row 02").boundingBox();
  if (!tapBox) throw new Error("no row box (tap)");
  const tx = tapBox.x + tapBox.width / 2;
  const ty = tapBox.y + tapBox.height / 2;
  await cdp.send("Input.dispatchTouchEvent", {
    type: "touchStart",
    touchPoints: [{ x: tx, y: ty }],
  });
  await cdp.send("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });

  await expect(page.locator(".note-editor-topbar-left")).toContainText("Row 02");

  await ctx.close();
});
