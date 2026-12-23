import { test, expect, Page, CDPSession } from "@playwright/test";
import { expectNoRestWrite, noteTitles, openTimeline as openTimelineTool, registerNewUser } from "./helpers";

/**
 * The timeline's events: nesting them, and the book's span rule.
 *
 * What is guarded here:
 *
 * 1. **Nesting is a drag, and only a drag.** Dragging a bar onto another sets its
 *    `event_parent`; dragging it onto the empty row clears it; Undo takes either back.
 *    Both survive a reload, and neither moves the note in the tree: `event_parent` and the
 *    tree parent are separate hierarchies. Overlapping spans never nest by themselves.
 * 2. **A drop that would make a loop is refused**, and writes nothing.
 * 3. **The book's span rule.** Under auto-fit the siege stretches over the breach; under
 *    clamp the breach is cut off at the siege's edge, marked; under free it pokes out,
 *    flagged. Switching the rule (Calendar pane) redraws without a reload and is stored on
 *    the book; auto-fit stores nothing.
 * 4. **Pinning** keeps a parent's own dates under auto-fit, and survives a reload.
 * 5. **Touch, at a width that still shows the drawing:** a long press drags a bar into
 *    another (a phone's list, `notes-timeline-spine.spec.ts`, has no dragging).
 */

const YEAR = 31_536_000;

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

function body(text: string) {
  return JSON.stringify({
    type: "doc",
    content: [{ type: "paragraph", content: [{ type: "text", text }] }],
  });
}

function years(from: number, to?: number) {
  return {
    start: { tick: from * YEAR, precision: 0 },
    end: to === undefined ? null : { tick: to * YEAR, precision: 0 },
    approximate: false,
    open_ended: false,
  };
}

/**
 * The siege (1206–1207) and the breach (1207–1209), which runs a year past it; the
 * parley (1206) coincides with the siege without being in it. `nested` puts the breach
 * inside the siege from the start.
 */
async function seedSiege(page: Page, title: string, nested = false) {
  const bookId = await seedBook(page, title);
  const ids = await seedNotes(page, bookId, [
    { title: "Vess", patch: () => ({ is_entity: true }) },
    { title: "Corin", patch: () => ({ is_entity: true }) },
    { title: "Siege", patch: () => ({ span: years(1206, 1207), content: body("$Corin and $Vess ") }) },
    {
      title: "Breach",
      patch: (ids) => ({
        span: years(1207, 1209),
        content: body("$Corin ") ,
        ...(nested ? { event_parent: ids.get("Siege") } : {}),
      }),
    },
    { title: "Parley", patch: () => ({ span: years(1206), content: body("$Vess ") }) },
  ]);
  return { bookId, ids };
}

async function openTimeline(page: Page) {
  await openTimelineTool(page);
  await expect(page.locator("#notes-timeline")).toBeVisible();
}

function bar(page: Page, title: string) {
  return page.locator(`#notes-timeline .tl-event[data-title="${title}"]`);
}

async function notesJson(page: Page, bookId: string): Promise<{ notes: any[]; tree: any }> {
  const r = await page.request.get(`/api/books/${bookId}/notes`);
  expect(r.ok()).toBeTruthy();
  return await r.json();
}

async function eventParent(page: Page, bookId: string, id: string) {
  return (await notesJson(page, bookId)).notes.find((n) => n.id === id)?.event_parent ?? null;
}

/** Where a bar is drawn. */
async function barX(page: Page, title: string) {
  const b = (await bar(page, title).boundingBox())!;
  return { x0: b.x, x1: b.x + b.width };
}

/** Drag a bar by mouse onto `target` (a bar title) or the empty row. */
async function mouseDragBar(page: Page, title: string, target: string | null, says: string | RegExp) {
  const h = await bar(page, title).boundingBox();
  if (!h) throw new Error(`no bar for ${title}`);
  const [sx, sy] = [h.x + Math.min(h.width / 2, 20), h.y + h.height / 2];
  await page.mouse.move(sx, sy);
  await page.mouse.down();
  await page.mouse.move(sx + 6, sy + 4, { steps: 2 });
  await expect(page.locator(".note-drag-ghost")).toBeVisible();
  let to: [number, number];
  if (target) {
    const t = (await bar(page, target).boundingBox())!;
    to = [t.x + t.width / 2, t.y + t.height / 2];
  } else {
    // The empty row's bottom-left corner, clear of every bar.
    const z = (await page.locator("#tl-ribbon-drop").boundingBox())!;
    to = [z.x + 5, z.y + z.height - 3];
  }
  await page.mouse.move(...to, { steps: 10 });
  // It says what the drop will do before it is done.
  await expect(page.locator(".note-drag-ghost")).toHaveText(says);
  await page.mouse.up();
}

const said = (page: Page) => page.locator(".binder-toast-text");

test("dragging a bar into another nests it, dragging it out un-nests it, and the tree never moves", async ({
  page,
}) => {
  await registerNewUser(page);
  const { bookId, ids } = await seedSiege(page, "Nesting Novel");
  const before = await notesJson(page, bookId);
  const treeBefore = before.tree;
  await page.goto(`/book/${bookId}`);
  await openTimeline(page);

  // Overlap is not nesting: the parley coincides with the siege, and nothing is nested.
  await expect(bar(page, "Breach")).toHaveClass(/depth-0/);
  await expect(bar(page, "Parley")).toHaveClass(/depth-0/);
  await expect(page.locator(".tl-contain")).toHaveCount(0);

  const writes: string[] = [];
  page.on("request", (r) => {
    if (r.method() === "PUT" && /\/notes\//.test(r.url())) writes.push(r.postData() ?? "");
  });

  await mouseDragBar(page, "Breach", "Siege", "Put inside \u201cSiege\u201d");
  await expect(said(page)).toHaveText("\u201cBreach\u201d is now part of \u201cSiege\u201d. Its own dates stay as typed.");
  await expect(bar(page, "Breach")).toHaveClass(/depth-1/);
  // The message lies over the page, and takes no room from the drawing.
  expect((await page.locator(".binder-toast").boundingBox())!.height).toBeLessThan(120);
  expect((await page.locator(".tl-rows").boundingBox())!.width).toBeGreaterThan(900);
  await page.locator(".binder-toast-undo").click();
  await expect(bar(page, "Breach")).toHaveClass(/depth-0/);
  await mouseDragBar(page, "Breach", "Siege", "Put inside \u201cSiege\u201d");
  await expect(bar(page, "Breach")).toHaveClass(/depth-1/);
  await expect(page.locator(`.tl-contain[data-id="${ids.get("Siege")}"]`)).toHaveCount(1);
  // Auto-fit, the default: the siege now spans the breach.
  await expect(bar(page, "Siege")).toHaveClass(/is-fitted/);
  const [s, b] = [await barX(page, "Siege"), await barX(page, "Breach")];
  expect(s.x1).toBeGreaterThanOrEqual(b.x1 - 0.1);
  await expect(page.locator(".note-drag-ghost")).toBeHidden();
  // No REST note write: the event parent travels in the project. That only the event
  // parent changed is read off the server's copy, once it arrives.
  expectNoRestWrite(writes);
  await expect.poll(() => eventParent(page, bookId, ids.get("Breach")!)).toBe(ids.get("Siege"));
  const facets = (notes: any[]) => {
    const n = notes.find((x) => x.id === ids.get("Breach"));
    return Object.fromEntries(
      ["span", "relative", "is_entity", "pinned", "title", "color"].map((k) => [k, n?.[k] ?? null]),
    );
  };
  expect(facets((await notesJson(page, bookId)).notes)).toEqual(facets(before.notes));

  // Survives a reload.
  await page.goto(`/book/${bookId}`);
  await openTimeline(page);
  await expect(bar(page, "Breach")).toHaveClass(/depth-1/);

  // Out onto the empty row: a clear.
  await mouseDragBar(page, "Breach", null, "Take out");
  await expect(said(page)).toHaveText("\u201cBreach\u201d stands on its own.");
  await expect(bar(page, "Breach")).toHaveClass(/depth-0/);
  await expect(page.locator(".tl-contain")).toHaveCount(0);
  await expect(bar(page, "Siege")).not.toHaveClass(/is-fitted/);
  await expect.poll(() => eventParent(page, bookId, ids.get("Breach")!)).toBe(null);
  await page.goto(`/book/${bookId}`);
  await openTimeline(page);
  await expect(bar(page, "Breach")).toHaveClass(/depth-0/);

  // Neither gesture touched the tree: every note is where the author filed it.
  expect((await notesJson(page, bookId)).tree).toEqual(treeBefore);
  await expect(noteTitles(page)).toHaveText([
    "Vess",
    "Corin",
    "Siege",
    "Breach",
    "Parley",
  ]);
});

test("a drop that would make a loop is refused and writes nothing", async ({ page }) => {
  await registerNewUser(page);
  const { bookId, ids } = await seedSiege(page, "Loop Novel", true);
  await page.goto(`/book/${bookId}`);
  await openTimeline(page);
  await expect(bar(page, "Breach")).toHaveClass(/depth-1/);

  const writes: string[] = [];
  page.on("request", (r) => {
    if (r.method() === "PUT" && /\/notes\//.test(r.url())) writes.push(r.url());
  });
  // The siege into the breach, which is inside it.
  await mouseDragBar(page, "Siege", "Breach", "Cannot go here");
  await expect(said(page)).toHaveText("\u201cBreach\u201d is already inside \u201cSiege\u201d.");
  await expect(page.locator(".binder-toast-undo")).toBeHidden();
  await expect(bar(page, "Siege")).toHaveClass(/depth-0/);
  expect(writes).toEqual([]);
  expect(await eventParent(page, bookId, ids.get("Siege")!)).toBe(null);
});

async function setRule(page: Page, rule: "fit" | "clamp" | "free") {
  await page.locator("#tl-view-button").click();
  await page.locator("#notes-calendar").click();
  await expect(page.locator("#calendar-pane")).toBeVisible();
  await page.locator(`#span-rule-${rule}`).click();
  await expect(page.locator(`#span-rule-${rule}`)).toHaveClass(/is-on/);
  await expect(page.locator("#span-rule-status")).toHaveText("Saved");
  await page.locator(".calendar-head .rinch-action-icon").click();
  await expect(page.locator("#notes-timeline")).toBeVisible();
}

async function expectRule(page: Page, says: string) {
  await page.locator("#tl-view-button").click();
  await expect(page.locator("#tl-rule")).toHaveText(says);
  await page.keyboard.press("Escape");
}

async function bookJson(page: Page, bookId: string) {
  const r = await page.request.get(`/api/books/${bookId}`);
  expect(r.ok()).toBeTruthy();
  return await r.json();
}

test("each span rule contains, clips or flags, and switching redraws without a reload", async ({
  page,
}) => {
  await registerNewUser(page);
  const { bookId } = await seedSiege(page, "Rules Novel", true);
  await page.goto(`/book/${bookId}`);
  await openTimeline(page);
  // A book that never chose stores nothing, and reads as auto-fit.
  expect((await bookJson(page, bookId)).span_rule).toBeUndefined();
  await expectRule(page, "nesting: auto-fit");

  // Auto-fit: contained.
  await expect(bar(page, "Siege")).toHaveClass(/is-fitted/);
  await expect(bar(page, "Breach")).not.toHaveClass(/is-clipped|is-escaping/);
  let [s, b] = [await barX(page, "Siege"), await barX(page, "Breach")];
  expect(s.x1).toBeGreaterThanOrEqual(b.x1 - 0.1);

  // Clamp: the breach is cut at the siege's edge, and marked.
  await setRule(page, "clamp");
  await expectRule(page, "nesting: clamp");
  await expect(bar(page, "Siege")).not.toHaveClass(/is-fitted/);
  await expect(bar(page, "Breach")).toHaveClass(/is-clipped/);
  await expect(bar(page, "Breach")).toHaveClass(/clip-end/);
  [s, b] = [await barX(page, "Siege"), await barX(page, "Breach")];
  expect(Math.abs(s.x1 - b.x1)).toBeLessThan(1);
  await expect(bar(page, "Breach")).toHaveAttribute("aria-label", /cut off/);

  // Free: the breach pokes out past the band, flagged.
  await setRule(page, "free");
  await expect(bar(page, "Breach")).toHaveClass(/is-escaping/);
  await expect(bar(page, "Breach")).toHaveClass(/escape-end/);
  await expect(bar(page, "Breach")).toHaveAttribute("aria-label", /runs outside/);
  [s, b] = [await barX(page, "Siege"), await barX(page, "Breach")];
  expect(b.x1).toBeGreaterThan(s.x1 + 10);
  const band = (await page.locator(".tl-contain").boundingBox())!;
  expect(b.x1).toBeGreaterThan(band.x + band.width);

  // Stored on the book, and still there after a reload.
  expect((await bookJson(page, bookId)).span_rule).toBe("free");
  await page.goto(`/book/${bookId}`);
  await openTimeline(page);
  await expect(bar(page, "Breach")).toHaveClass(/is-escaping/);

  // Back to auto-fit stores nothing at all again.
  await setRule(page, "fit");
  await expect(bar(page, "Siege")).toHaveClass(/is-fitted/);
  expect((await bookJson(page, bookId)).span_rule).toBeUndefined();

  // No rule ever rewrote a typed date.
  const notes = (await notesJson(page, bookId)).notes;
  const siege = notes.find((n) => n.title === "Siege");
  expect(siege.span.end.tick).toBe(1207 * YEAR);
});

test("pinning a parent keeps its own dates under auto-fit, and survives a reload", async ({
  page,
}) => {
  await registerNewUser(page);
  const { bookId, ids } = await seedSiege(page, "Pin Novel", true);
  await page.goto(`/book/${bookId}`);
  await openTimeline(page);
  await expect(bar(page, "Siege")).toHaveClass(/is-fitted/);

  // The pin lives in the note's facet strip, beside its time.
  await bar(page, "Siege").click();
  await expect(page.locator(".note-editor-topbar-left")).toContainText("Siege");
  await expect(page.locator("[data-facet=pin]")).toHaveText(/Pin dates/);
  await page.locator("[data-facet=pin]").click();
  await expect(page.locator("[data-facet=pin]")).toHaveClass(/is-on/);
  await expect
    .poll(async () => (await notesJson(page, bookId)).notes.find((n) => n.id === ids.get("Siege"))?.pinned)
    .toBe(true);

  await openTimeline(page);
  await expect(bar(page, "Siege")).toHaveClass(/is-pinned/);
  await expect(bar(page, "Siege")).not.toHaveClass(/is-fitted/);
  await expect(bar(page, "Breach")).toHaveClass(/is-escaping/);

  await page.goto(`/book/${bookId}`);
  await openTimeline(page);
  await expect(bar(page, "Siege")).toHaveClass(/is-pinned/);

  // Unpinned: fitted again, and the stored value is a clear, not a leftover.
  await bar(page, "Siege").click();
  await page.locator("[data-facet=pin]").click();
  await expect(page.locator("[data-facet=pin]")).not.toHaveClass(/is-on/);
  await expect
    .poll(async () => (await notesJson(page, bookId)).notes.find((n) => n.id === ids.get("Siege"))?.pinned ?? false)
    .toBe(false);
  await openTimeline(page);
  await expect(bar(page, "Siege")).toHaveClass(/is-fitted/);
});

test.describe("touch", () => {
  async function touch(cdp: CDPSession, type: string, x?: number, y?: number) {
    await cdp.send("Input.dispatchTouchEvent", {
      type,
      touchPoints: x === undefined ? [] : [{ x, y }],
    });
  }

  // 800px, not 390px: a phone shows the list instead, which has no dragging.
  test("a long press drags a bar into another, and a tap opens one", async ({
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
    const { bookId, ids } = await seedSiege(page, "Phone Ribbon Novel");
    await page.goto(`/book/${bookId}`);
    await openTimeline(page);
    await expect(bar(page, "Breach")).toHaveClass(/depth-0/);

    // The page body never scrolls sideways.
    const body = await page.evaluate(() => ({
      scroll: document.documentElement.scrollWidth,
      client: document.documentElement.clientWidth,
    }));
    expect(body.scroll).toBeLessThanOrEqual(body.client);

    const h = await bar(page, "Breach").boundingBox();
    const t = await bar(page, "Siege").boundingBox();
    if (!h || !t) throw new Error("no boxes");
    const sx = h.x + h.width / 2;
    const sy = h.y + h.height / 2;
    const tx = t.x + Math.min(t.width / 2, 20);
    const ty = t.y + t.height / 2;
    await touch(cdp, "touchStart", sx, sy);
    await page.waitForTimeout(450);
    for (let i = 1; i <= 8; i++) {
      await touch(cdp, "touchMove", sx + ((tx - sx) * i) / 8, sy + ((ty - sy) * i) / 8);
    }
    await touch(cdp, "touchEnd");
    await expect(bar(page, "Breach")).toHaveClass(/depth-1/);
    await expect.poll(() => eventParent(page, bookId, ids.get("Breach")!)).toBe(ids.get("Siege"));
    await expect(page.locator(".note-drag-ghost")).toBeHidden();

    // A tap on a bar opens it — a tap is not a drag.
    const p = await bar(page, "Parley").boundingBox();
    if (!p) throw new Error("no bar");
    await touch(cdp, "touchStart", p.x + p.width / 2, p.y + p.height / 2);
    await touch(cdp, "touchEnd");
    await expect(page.locator(".note-editor-topbar-left")).toContainText("Parley");

    await ctx.close();
  });
});
