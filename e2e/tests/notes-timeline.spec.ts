import { test, expect, Page, CDPSession } from "@playwright/test";
import { expectNoRestWrite, noteTitles, openNote, openTimeline as openTimelineTool, registerNewUser } from "./helpers";

/**
 * The timeline: events, entities and the tray (`design/07-timeline-mockup.html`).
 *
 * What is guarded here:
 *
 * 1. **A row per entity, a mark per event it is in**, by first appearance or A to Z; an
 *    event naming nobody is still drawn, and everything drawn has a name.
 * 2. **Following an entity** dims what it is not in.
 * 3. **The shared filter** narrows the events, and the rows those need stay, muted.
 * 4. **The tray.** Relative and undated notes wait at the bottom; dragging one onto the
 *    line dates it, Undo takes the date back, and it survives a reload. By mouse and by a
 *    long-press.
 * 5. **The window.** Zoom, pan and the overview move it, by mouse, wheel and keyboard; it
 *    and the folded sections are where they were left after a reload.
 * 6. **Opening a note from the timeline is an exit that saves** (`pages/book/flush.rs`).
 *
 * The phone's list is `notes-timeline-spine.spec.ts`; scenes, `timeline-scenes.spec.ts`.
 */

const NOTE_EDITOR = "#note-editor-main [data-pm-editor]";
const YEAR = 31_536_000;

/**
 * Fail on any wasm panic. A panic kills the app without failing whatever assertion
 * happens to come next, so every test here listens for one.
 */
function watchPanics(page: Page): string[] {
  const panics: string[] = [];
  page.on("console", (m) => {
    if (m.text().includes("panicked")) panics.push(m.text().split("\n")[0]);
  });
  return panics;
}

let panics: string[] = [];
test.beforeEach(({ page }) => {
  panics = watchPanics(page);
});
test.afterEach(() => {
  expect(panics, "the app must not panic").toEqual([]);
});

async function seedBook(page: Page, title: string): Promise<string> {
  const resp = await page.request.post(`/api/books`, {
    data: { title, description: "", cover_image: null },
  });
  if (!resp.ok()) throw new Error(`create book: ${resp.status()}`);
  return ((await resp.json()) as { id: string }).id;
}

/** Create notes over HTTP, in order, before the book is first opened. */
async function seedNotes(
  page: Page,
  bookId: string,
  notes: Array<{ title: string; patch?: (ids: Map<string, string>) => Record<string, unknown> }>,
): Promise<Map<string, string>> {
  const ids = new Map<string, string>();
  for (const n of notes) {
    const resp = await page.request.post(`/api/books/${bookId}/notes`, {
      data: { title: n.title, parent_id: null, color: "teal" },
    });
    if (!resp.ok()) throw new Error(`create note ${n.title}: ${resp.status()}`);
    const id = ((await resp.json()) as { id: string }).id;
    ids.set(n.title, id);
    if (n.patch) {
      const put = await page.request.put(`/api/books/${bookId}/notes/${id}`, {
        data: n.patch(ids),
      });
      if (!put.ok()) throw new Error(`patch note ${n.title}: ${put.status()}`);
    }
  }
  return ids;
}

/** A body whose text is `text` — the server derives #/@/$ edges from it on write. */
function body(text: string) {
  return JSON.stringify({
    type: "doc",
    content: [{ type: "paragraph", content: [{ type: "text", text }] }],
  });
}

function year(y: number) {
  return {
    start: { tick: y * YEAR, precision: 0 },
    approximate: false,
    open_ended: false,
  };
}

/**
 * The Amber Chain, cut down: three people, three events that name them, one event
 * that names no one, and two notes waiting in the holding rail.
 */
async function seedCast(page: Page, title: string) {
  const bookId = await seedBook(page, title);
  const ids = await seedNotes(page, bookId, [
    { title: "Vess", patch: () => ({ is_entity: true }) },
    { title: "Corin", patch: () => ({ is_entity: true }) },
    { title: "Maera", patch: () => ({ is_entity: true }) },
    { title: "Harrowgate", patch: () => ({ span: year(1204), content: body("$Vess leaves ") }) },
    {
      title: "Siege",
      patch: () => ({ span: year(1206), content: body("$Corin and $Vess #siege ") }),
    },
    { title: "Winter", patch: () => ({ span: year(1208), content: body("$Maera $Corin ") }) },
    { title: "Comet", patch: () => ({ span: year(1205), content: body("seen by all ") }) },
    {
      title: "Aftermath",
      patch: (ids) => ({ relative: { relation: "after", note_id: ids.get("Siege") } }),
    },
    { title: "Letter", patch: () => ({ content: body("from $Vess ") }) },
  ]);
  return { bookId, ids };
}

async function openTimeline(page: Page) {
  await openTimelineTool(page);
  await expect(page.locator("#notes-timeline")).toBeVisible();
}

const event = (page: Page, title: string) => page.locator(`#notes-timeline .tl-event[data-title="${title}"]`);
const names = (page: Page) => page.locator("#notes-timeline .tl-entity-name");
/** An entity's row. */
const lane = (page: Page, title: string) =>
  page.locator("#notes-timeline .tl-row", { has: page.locator(".tl-entity-name", { hasText: title }) });
/** The mark for `eventId` on an entity's row. */
const mark = (page: Page, entity: string, eventId: string) =>
  lane(page, entity).locator(`.tl-mark[data-ids~="${eventId}"]`);
const held = (page: Page, title: string) => page.locator(`#tl-rail .tl-held[data-title="${title}"]`);
const ticks = (page: Page) => page.locator("#notes-timeline .tl-tick").allInnerTexts();
const width = async (page: Page, title: string) => (await event(page, title).boundingBox())!.width;

/** Do something in one of the header's menus, and close it. */
async function inMenu(page: Page, menu: "filter" | "view", act: () => Promise<void>) {
  await page.locator(`#tl-${menu}-button`).click();
  await expect(page.locator(`#tl-${menu}-menu`)).toBeVisible();
  await act();
  await page.keyboard.press("Escape");
  await expect(page.locator(".tl-pop")).toHaveCount(0);
  await expect(page.locator(`#tl-${menu}-button`)).toBeFocused();
}

const filterChip = (page: Page, name: RegExp) =>
  page.locator("#tl-filter-menu .fchip", { has: page.locator(".lbl", { hasText: name }) });

async function notesJson(page: Page, bookId: string): Promise<Array<Record<string, any>>> {
  const r = await page.request.get(`/api/books/${bookId}/notes`);
  expect(r.ok()).toBeTruthy();
  return (await r.json()).notes;
}

test("a row per entity, a mark per event, and nothing silently dropped", async ({ page }) => {
  await registerNewUser(page);
  const { bookId, ids } = await seedCast(page, "Lanes Novel");
  await page.goto(`/book/${bookId}`);
  await openTimeline(page);

  // By first appearance: Vess at Harrowgate (1204), Corin at the siege (1206), Maera in
  // the winter (1208).
  await expect(names(page)).toHaveText(["Vess", "Corin", "Maera"]);
  const [siege, harrowgate] = [ids.get("Siege")!, ids.get("Harrowgate")!];
  await expect(mark(page, "Vess", siege)).toHaveCount(1);
  await expect(mark(page, "Corin", siege)).toHaveCount(1);
  await expect(mark(page, "Maera", siege)).toHaveCount(0);
  await expect(mark(page, "Vess", harrowgate)).toHaveCount(1);
  await expect(mark(page, "Corin", harrowgate)).toHaveCount(0);
  // The mark is under the start of its event.
  const at = (await mark(page, "Vess", siege).boundingBox())!;
  expect(Math.abs(at.x + at.width / 2 - (await event(page, "Siege").boundingBox())!.x)).toBeLessThan(2);

  // Every event is drawn and named, the comet, which names no one, too.
  for (const t of ["Harrowgate", "Siege", "Winter", "Comet"]) {
    await expect(event(page, t).locator(".tl-lbl")).toHaveText(t);
  }
  await expect(page.locator("#tl-head-events .tl-status")).toHaveText("4");
  // The axis reads through the calendar: years, for a span of years.
  expect(await ticks(page)).toContain("1206");

  // The tray: the relative note and the undated one that names Vess, and not the
  // entities, which have rows.
  await expect(page.locator("#tl-rail .tl-held")).toHaveCount(2);
  await expect(held(page, "Aftermath")).toContainText("after Siege");
  await expect(held(page, "Letter")).toContainText("no date");

  // A to Z on request, and back.
  await inMenu(page, "view", () => page.locator("#tl-order").click());
  await expect(names(page)).toHaveText(["Corin", "Maera", "Vess"]);
  await inMenu(page, "view", () => page.locator("#tl-order").click());
  await expect(names(page)).toHaveText(["Vess", "Corin", "Maera"]);

  // Under the pointer: what it is, when, and who is in it.
  await event(page, "Siege").hover();
  await expect(page.locator("#tl-tip")).toContainText("Siege");
  await expect(page.locator("#tl-tip")).toContainText("1206");
  await expect(page.locator("#tl-tip")).toContainText(/Corin.*Vess|Vess.*Corin/);
  await expect(page.locator(".tl-cross-d")).toContainText("1206");
});

test("following an entity dims everything it is not in", async ({ page }) => {
  await registerNewUser(page);
  const { bookId, ids } = await seedCast(page, "Highlight Novel");
  await page.goto(`/book/${bookId}`);
  await openTimeline(page);
  const follow = (t: string) => page.getByRole("button", { name: `Follow ${t}` });

  await follow("Corin").click();
  await expect(follow("Corin")).toHaveAttribute("aria-pressed", "true");
  await expect(event(page, "Harrowgate")).toHaveClass(/is-dim/);
  await expect(event(page, "Comet")).toHaveClass(/is-dim/);
  await expect(event(page, "Siege")).not.toHaveClass(/is-dim/);
  await expect(event(page, "Winter")).not.toHaveClass(/is-dim/);
  await expect(mark(page, "Vess", ids.get("Harrowgate")!)).toHaveClass(/is-dim/);
  await expect(mark(page, "Vess", ids.get("Siege")!)).not.toHaveClass(/is-dim/);

  // It is kept while the author is elsewhere: opening a note and coming back.
  await openNote(page, "Corin");
  await openTimeline(page);
  await expect(follow("Corin")).toHaveAttribute("aria-pressed", "true");
  // A second press, here by keyboard, lets go.
  await follow("Corin").focus();
  await page.keyboard.press("Enter");
  await expect(follow("Corin")).toHaveAttribute("aria-pressed", "false");
  await expect(page.locator("#notes-timeline .is-dim")).toHaveCount(0);
});

test("the shared filter narrows the events and keeps the rows they need, muted", async ({ page }) => {
  await registerNewUser(page);
  const { bookId } = await seedCast(page, "Filter Novel");
  await page.goto(`/book/${bookId}`);
  await openTimeline(page);
  const events = page.locator("#notes-timeline .tl-event");
  await expect(events).toHaveCount(4);

  // #siege: must.
  await inMenu(page, "filter", () => filterChip(page, /^#siege$/).click());
  await expect(page.locator("#tl-filter-button")).toHaveText("Filter \u00b7 1");
  await expect(events).toHaveCount(1);
  await expect(event(page, "Siege")).toBeVisible();
  // Its people keep their rows, dimmed, and the tray is filtered too.
  await expect(names(page)).toHaveText(["Corin", "Vess"]);
  await expect(page.locator("#notes-timeline .tl-row.is-muted")).toHaveCount(2);
  await expect(page.locator("#tl-rail")).toHaveCount(0);
  // The same filter, the same answer, in the binder's notes.
  await expect(noteTitles(page)).toHaveText(["Siege"]);

  // "entity: must" instead: every row, no event.
  await inMenu(page, "filter", async () => {
    await page.locator("#tl-filter-clear").click();
    await filterChip(page, /^entity$/).click();
  });
  await expect(events).toHaveCount(0);
  await expect(names(page)).toHaveCount(3);
  await expect(page.locator("#notes-timeline .tl-row.is-muted")).toHaveCount(0);
});

test("the window zooms, pans and follows the overview, and stays where it was left", async ({ page }) => {
  await registerNewUser(page);
  const { bookId } = await seedCast(page, "Window Novel");
  await page.goto(`/book/${bookId}`);
  await openTimeline(page);
  const plot = (await page.locator(".tl-axis .tl-plot").boundingBox())!;
  const whole = await width(page, "Siege");
  const strip = page.locator("#tl-window");
  const x = async () => (await event(page, "Siege").boundingBox())!.x;

  // The wheel with Ctrl zooms where the pointer is: what is under it stays put.
  const at = await x();
  await page.mouse.move(at, plot.y + 10);
  await page.keyboard.down("Control");
  await page.mouse.wheel(0, -150);
  await page.keyboard.up("Control");
  await expect.poll(() => width(page, "Siege")).toBeGreaterThan(whole * 1.5);
  expect(Math.abs((await x()) - at)).toBeLessThan(3);
  expect((await strip.boundingBox())!.width).toBeLessThan(plot.width * 0.8);

  // A drag on the empty plot, and a sideways wheel, move along.
  await page.mouse.move(plot.x + 300, plot.y + 10);
  await page.mouse.down();
  await page.mouse.move(plot.x + 240, plot.y + 10, { steps: 4 });
  await page.mouse.up();
  await expect.poll(async () => Math.round((await x()) - at)).toBe(-60);
  await page.mouse.wheel(60, 0);
  await expect.poll(async () => Math.round((await x()) - at)).toBe(-120);

  // Its keys, once it has the keyboard; and the buttons.
  await page.locator("#notes-timeline").focus();
  await page.keyboard.press("0");
  await expect.poll(() => width(page, "Siege")).toBeCloseTo(whole, 0);
  await page.keyboard.press("+");
  await expect.poll(() => width(page, "Siege")).toBeCloseTo(whole * 1.6, 0);
  await page.keyboard.press("-");
  await expect.poll(() => width(page, "Siege")).toBeCloseTo(whole, 0);
  await page.locator("#tl-zoom-in").click();
  await page.locator("#tl-zoom-in").click();
  const near = await width(page, "Siege");
  expect(near).toBeGreaterThan(whole * 2);

  // The strip's window drags, and its edge resizes it.
  const before = await x();
  const w = (await strip.boundingBox())!;
  await page.mouse.move(w.x + w.width / 2, w.y + w.height / 2);
  await page.mouse.down();
  await page.mouse.move(w.x + w.width / 2 + 40, w.y + w.height / 2, { steps: 4 });
  await page.mouse.up();
  expect(await x()).toBeLessThan(before - 40);
  await expect.poll(() => width(page, "Siege")).toBeCloseTo(near, 0);
  const r = (await strip.boundingBox())!;
  await page.mouse.move(r.x + r.width - 3, r.y + r.height / 2);
  await page.mouse.down();
  await page.mouse.move(r.x + r.width - 60, r.y + r.height / 2, { steps: 4 });
  await page.mouse.up();
  expect(await width(page, "Siege")).toBeGreaterThan(near * 1.1);

  // A section folds away, and both are as they were left after a reload.
  await page.locator("#tl-head-entities").click();
  await expect(names(page)).toHaveCount(0);
  await expect(page.locator("#tl-head-entities")).toHaveAttribute("aria-expanded", "false");
  const left = await ticks(page);
  await expect
    .poll(() => page.evaluate((id) => localStorage.getItem(`plotweb_timeline/${id}`) ?? "", bookId))
    .toContain("entities");
  await page.goto(`/book/${bookId}`);
  await openTimeline(page);
  await expect(page.locator("#tl-head-entities")).toHaveAttribute("aria-expanded", "false");
  await expect.poll(() => ticks(page)).toEqual(left);
});

/** Drag a held note by mouse to `frac` of the way along the plot. */
async function mouseDropHeld(page: Page, title: string, frac: number) {
  const s = await held(page, title).boundingBox();
  if (!s) throw new Error("held chip has no box");
  const cx = s.x + s.width / 2;
  const cy = s.y + s.height / 2;
  await page.mouse.move(cx, cy);
  await page.mouse.down();
  await page.mouse.move(cx + 8, cy - 4, { steps: 2 });
  await expect(page.locator("#tl-drop")).toBeVisible();
  const d = await page.locator("#tl-drop").boundingBox();
  if (!d) throw new Error("drop target has no box");
  const tx = d.x + d.width * frac;
  const ty = d.y + d.height / 2;
  await page.mouse.move(tx, ty, { steps: 10 });
  // It says what the drop will write before it is written.
  await expect(page.locator(".note-drag-ghost")).toHaveText(new RegExp(`^${title} \u00b7 12\\d\\d`));
  await page.mouse.up();
}

test("dragging a held note onto the line dates it, and the date survives a reload", async ({
  page,
}) => {
  await registerNewUser(page);
  const { bookId, ids } = await seedCast(page, "Rail Novel");
  await page.goto(`/book/${bookId}`);
  await openTimeline(page);
  await expect(held(page, "Letter")).toBeVisible();
  // Nothing is written by merely looking.
  const writes: string[] = [];
  page.on("request", (r) => {
    if (r.method() === "PUT" && /\/notes\//.test(r.url())) writes.push(r.url());
  });

  await mouseDropHeld(page, "Letter", 0.5);
  // It left the tray and is on the line, marked on Vess's row. Undo puts it back.
  await expect(event(page, "Letter")).toBeVisible();
  await expect(held(page, "Letter")).toHaveCount(0);
  await expect(page.locator(".binder-toast-text")).toHaveText(/^\u201cLetter\u201d is now 12\d\d/);
  await page.locator(".binder-toast-undo").click();
  await expect(held(page, "Letter")).toBeVisible();
  await expect(event(page, "Letter")).toHaveCount(0);

  await mouseDropHeld(page, "Letter", 0.5);
  await expect(mark(page, "Vess", ids.get("Letter")!)).toHaveCount(1);
  await expect(page.locator(".note-drag-ghost")).toBeHidden();
  await expect(page.locator("#tl-drop")).toHaveCount(0);
  // No REST write: the date travels in the project (the server read-back below is what
  // shows it landed).
  expectNoRestWrite(writes);

  // On the server: a year-precision instant somewhere inside the drawn span.
  await expect
    .poll(async () => (await notesJson(page, bookId)).find((n) => n.id === ids.get("Letter"))?.span)
    .toBeTruthy();
  const span = (await notesJson(page, bookId)).find((n) => n.id === ids.get("Letter"))!.span;
  const y = Math.floor(span.start.tick / YEAR);
  expect(y).toBeGreaterThanOrEqual(1204);
  expect(y).toBeLessThanOrEqual(1208);

  // A relative note dropped keeps its relation: the author said "after the siege".
  await mouseDropHeld(page, "Aftermath", 0.9);
  await expect(event(page, "Aftermath")).toBeVisible();
  await expect
    .poll(async () => (await notesJson(page, bookId)).find((n) => n.id === ids.get("Aftermath"))?.span)
    .toBeTruthy();
  const after = (await notesJson(page, bookId)).find((n) => n.id === ids.get("Aftermath"))!;
  expect(after.relative).toEqual({ relation: "after", note_id: ids.get("Siege") });

  // Survives a reload — the local document and the server agree.
  await page.goto(`/book/${bookId}`);
  await openTimeline(page);
  await expect(event(page, "Letter")).toBeVisible();
  await expect(event(page, "Aftermath")).toBeVisible();
  await expect(page.locator("#tl-rail")).toHaveCount(0);
  // And the note itself reads the same date.
  await openNote(page, "Letter");
  await expect(page.locator("[data-facet=when]")).toContainText(String(y));
});

test("opening an event from the timeline saves the note being left", async ({ page }) => {
  // The timeline's own exit, alongside the binder row's. Clicking an event changes
  // `active_pane`, so it goes through `open_note_row`, which flushes first.
  await registerNewUser(page);
  const { bookId } = await seedCast(page, "Timeline Exit Novel");
  await page.goto(`/book/${bookId}`);
  await openTimeline(page);

  // Open the siege from its bar.
  await event(page, "Siege").click();
  await page.locator(NOTE_EDITOR).waitFor({ state: "visible", timeout: 15_000 });
  await expect(page.locator(".note-editor-topbar-left")).toContainText("Siege");

  const writes: string[] = [];
  page.on("request", (r) => {
    if (r.method() === "PUT" && /\/api\/books\/[^/]+\/notes\//.test(r.url())) {
      writes.push(new URL(r.url()).pathname);
    }
  });
  const text = "Typed, then abandoned for the timeline.";
  const surface = page.locator(NOTE_EDITOR);
  await surface.click();
  await page.keyboard.press("End");
  await page.keyboard.type(text, { delay: 10 });
  await expect(surface).toContainText(text);
  expect(writes, "the 800ms debounce must still be pending").toEqual([]);

  // Back to the timeline, then straight into an entity's name.
  await openTimeline(page);
  await names(page).filter({ hasText: "Vess" }).click();
  await expect(page.locator(".note-editor-topbar-left")).toContainText("Vess");
  expectNoRestWrite(writes);

  // And it is on the server.
  await page.goto(`/book/${bookId}`);
  await openTimeline(page);
  await event(page, "Siege").click();
  await expect(page.locator(NOTE_EDITOR)).toContainText(text);
});

test.describe("touch", () => {
  async function touch(cdp: CDPSession, type: string, x?: number, y?: number) {
    await cdp.send("Input.dispatchTouchEvent", {
      type,
      touchPoints: x === undefined ? [] : [{ x, y }],
    });
  }

  // 800px, not 390px: a phone shows the list instead.
  test("a long press drags from the tray onto the line, and a tap opens", async ({
    browser,
  }) => {
    const ctx = await browser.newContext({
      viewport: { width: 800, height: 780 },
      hasTouch: true,
      isMobile: true,
    });
    const page = await ctx.newPage();
    panics = watchPanics(page);
    const cdp = await ctx.newCDPSession(page);
    await registerNewUser(page);
    const { bookId, ids } = await seedCast(page, "Phone Timeline Novel");
    await page.goto(`/book/${bookId}`);
    await openTimeline(page);
    await expect(event(page, "Siege")).toBeVisible();

    // Nothing scrolls sideways.
    const body = await page.evaluate(() => ({
      scroll: document.documentElement.scrollWidth,
      client: document.documentElement.clientWidth,
    }));
    expect(body.scroll).toBeLessThanOrEqual(body.client);
    expect(await page.locator("#timeline-pane").evaluate((el) => el.scrollWidth <= el.clientWidth)).toBe(true);

    // A long-press drag from the tray onto the line dates it.
    const chip = await held(page, "Letter").boundingBox();
    const drop = await page.locator(".tl-rows").boundingBox();
    if (!chip || !drop) throw new Error("no boxes");
    const sx = chip.x + chip.width / 2;
    const sy = chip.y + chip.height / 2;
    await touch(cdp, "touchStart", sx, sy);
    await page.waitForTimeout(450);
    const tx = drop.x + drop.width * 0.75;
    const ty = drop.y + drop.height / 2;
    for (let i = 1; i <= 8; i++) {
      await touch(cdp, "touchMove", sx + ((tx - sx) * i) / 8, sy + ((ty - sy) * i) / 8);
    }
    await touch(cdp, "touchEnd");
    await expect(event(page, "Letter")).toBeVisible();
    await expect(held(page, "Letter")).toHaveCount(0);
    await expect
      .poll(async () => (await notesJson(page, bookId)).find((n) => n.id === ids.get("Letter"))?.span)
      .toBeTruthy();

    // A tap on a held chip opens it — a tap is not a drag.
    const a = await held(page, "Aftermath").boundingBox();
    if (!a) throw new Error("no chip");
    await touch(cdp, "touchStart", a.x + a.width / 2, a.y + a.height / 2);
    await touch(cdp, "touchEnd");
    await expect(page.locator(".note-editor-topbar-left")).toContainText("Aftermath");

    // Back (the editor's own arrow — the sidebar is a drawer at this width), and a tap
    // on the siege's bar opens it.
    await page.locator(".note-editor-topbar .rinch-action-icon").first().click();
    await expect(page.locator("#notes-timeline")).toBeVisible();
    // The dropped note's drag ended cleanly: no ghost left floating, no armed target.
    await expect(page.locator(".note-drag-ghost")).toBeHidden();
    await expect(page.locator("#tl-drop")).toHaveCount(0);
    const cap = await event(page, "Siege").boundingBox();
    if (!cap) throw new Error("no bar");
    await touch(cdp, "touchStart", cap.x + cap.width / 2, cap.y + cap.height / 2);
    await touch(cdp, "touchEnd");
    await expect(page.locator(".note-editor-topbar-left")).toContainText("Siege");

    await ctx.close();
  });
});
