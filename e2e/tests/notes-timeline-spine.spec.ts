import { test, expect, Page, CDPSession } from "@playwright/test";
import { openTimeline, registerNewUser } from "./helpers";

/**
 * The timeline on a phone: a list down the page (`design/07-timeline-mockup.html`).
 *
 * What is guarded here:
 *
 * 1. **The breakpoint is CSS, not Rust.** `.tl` and `.tl-spine` are both always mounted
 *    (`panes/notes.rs`) and the `@media (max-width: 768px)` rule in `pages/book/css.rs`
 *    decides which shows.
 * 2. **It reads by date**, under a heading per year, saying when years pass, an event
 *    inside another a step in.
 * 3. **How the span rule drew an event is said in words.**
 * 4. **A relative note sits beside** the event it is placed against; what has no date waits
 *    at the end.
 * 5. **The shared filter applies**, from the same menu.
 * 6. **Tapping opens the note** (an exit that saves), including after a real touch scroll:
 *    rinch fires `onclick` on pointerdown, which has broken tappable lists before.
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

/** A body whose text is `text` — the server derives #/@/$ edges from it on write. */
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

async function setSpanRule(page: Page, bookId: string, rule: "fit" | "clamp" | "free") {
  const put = await page.request.put(`/api/books/${bookId}`, { data: { span_rule: rule } });
  if (!put.ok()) throw new Error(`set span_rule: ${put.status()}`);
}

/**
 * The siege (1206–1207, clamped) holding a breach that runs to 1210 (past it, so
 * Clamp cuts it and says so); the parley and Maera's move, both at 1220; "Aftermath", relative to the siege, with no span of its own; and "Letter", undated,
 * naming Vess only through a `$ref`.
 */
async function seedSpine(page: Page, title: string) {
  const bookId = await seedBook(page, title);
  await setSpanRule(page, bookId, "clamp");
  const ids = await seedNotes(page, bookId, [
    { title: "Vess", patch: () => ({ is_entity: true }) },
    { title: "Corin", patch: () => ({ is_entity: true }) },
    { title: "Maera", patch: () => ({ is_entity: true }) },
    {
      title: "Siege",
      patch: () => ({ span: years(1206, 1207), content: body("$Corin and $Vess #siege ") }),
    },
    {
      title: "Breach",
      patch: (ids) => ({
        span: years(1207, 1210),
        content: body("$Vess "),
        event_parent: ids.get("Siege"),
      }),
    },
    { title: "Parley", patch: () => ({ span: years(1220), content: body("$Vess ") }) },
    { title: "Maera takes the Needle", patch: () => ({ span: years(1220), content: body("$Maera ") }) },
    {
      title: "Aftermath",
      patch: (ids) => ({ relative: { relation: "after", note_id: ids.get("Siege") } }),
    },
    { title: "Letter", patch: () => ({ content: body("from $Vess ") }) },
  ]);
  return { bookId, ids };
}

function spineCard(page: Page, title: string) {
  return page.locator(`.spine-card[data-title="${title}"]`);
}

function looseChip(page: Page, title: string) {
  return page.locator(`.spine-loose-chip[data-title="${title}"]`);
}

test("at 1280 the list is mounted but hidden, and the drawing is what's on screen", async ({
  page,
}) => {
  await registerNewUser(page);
  const { bookId } = await seedSpine(page, "Desktop Unchanged Novel");
  await page.goto(`/book/${bookId}`);
  await openTimeline(page);
  await expect(page.locator("#notes-timeline")).toBeVisible();
  await expect(page.locator("#notes-timeline-spine")).toBeAttached();
  await expect(page.locator("#notes-timeline-spine")).toBeHidden();
  // The drawing has its usual bars:
  // the siege, the breach, the parley and Maera's move all have their own spans.
  await expect(page.locator("#notes-timeline .tl-event")).toHaveCount(4);
});

test.describe("phone", () => {
  test("it reads by date, year by year, and says what the drawing would show", async ({
    browser,
  }) => {
    const ctx = await browser.newContext({
      viewport: { width: 390, height: 780 },
      hasTouch: true,
      isMobile: true,
    });
    const page = await ctx.newPage();
    panics = watchPanics(page);
    await registerNewUser(page);
    const { bookId } = await seedSpine(page, "Phone Spine Novel");
    await page.goto(`/book/${bookId}`);
    await openTimeline(page);

    // The drawing is hidden; the list is what's on screen.
    await expect(page.locator("#notes-timeline")).toBeHidden();
    await expect(page.locator("#notes-timeline-spine")).toBeVisible();

    // Nothing scrolls sideways.
    const widths = await page.evaluate(() => ({
      scroll: document.documentElement.scrollWidth,
      client: document.documentElement.clientWidth,
    }));
    expect(widths.scroll).toBeLessThanOrEqual(widths.client);

    // Top to bottom, as it reads.
    const read = await page
      .locator("#notes-timeline-spine .spine")
      .locator(".spine-year, .spine-gap, .spine-card")
      .evaluateAll((els) => els.map((e) => e.getAttribute("data-title") ?? (e.textContent ?? "")));
    expect(read.slice(0, 6)).toEqual(["1206", "Siege", "Aftermath", "1207", "Breach", "13 years pass"]);
    expect(read[6]).toBe("1220");
    expect(read.slice(7).sort()).toEqual(["Maera takes the Needle", "Parley"]);
    await expect(spineCard(page, "Siege").locator(".spine-card-when")).toHaveText("until 1207");
    await expect(spineCard(page, "Aftermath").locator(".spine-card-when")).toHaveText("after Siege");

    // Nesting: the breach's text is a step in from the siege's.
    const x = (t: string) =>
      spineCard(page, t).locator(".spine-card-title").evaluate((el) => el.getBoundingClientRect().x);
    expect(await x("Breach")).toBeGreaterThan(await x("Siege"));
    // Clamp cuts the breach at the siege's edge, and says so.
    await expect(spineCard(page, "Breach").locator(".spine-card-badge")).toContainText("cut off at the edge");
    await expect(spineCard(page, "Siege").locator(".spine-card-badge")).toHaveCount(0);

    // Letter has no date and no relation: it waits at the end.
    await expect(spineCard(page, "Letter")).toHaveCount(0);
    await expect(page.locator("#spine-loose .spine-loose-heading")).toHaveText("Not placed yet");
    await expect(looseChip(page, "Letter")).toContainText("no date");

    await ctx.close();
  });

  test("the shared filter applies, from the same menu", async ({ browser }) => {
    const ctx = await browser.newContext({ viewport: { width: 390, height: 780 }, hasTouch: true, isMobile: true });
    const page = await ctx.newPage();
    panics = watchPanics(page);
    await registerNewUser(page);
    const { bookId } = await seedSpine(page, "Phone Filter Novel");
    await page.goto(`/book/${bookId}`);
    await openTimeline(page);
    await expect(page.locator(".spine-card")).toHaveCount(5);
    // The #siege tag narrows to the siege alone (and what is placed against it carries no
    // tag of its own, so it goes too).
    await page.locator("#tl-filter-button").tap();
    const menu = page.locator("#tl-filter-menu");
    await expect(menu).toBeInViewport({ ratio: 1 });
    await menu.locator(".fchip", { has: page.locator(".lbl", { hasText: /^#siege$/ }) }).tap();
    await expect(page.locator(".spine-card")).toHaveCount(1);
    await expect(spineCard(page, "Siege")).not.toHaveClass(/is-muted/);
    await page.locator("#tl-filter-clear").tap();
    await expect(page.locator(".spine-card")).toHaveCount(5);
    await ctx.close();
  });

  async function touch(cdp: CDPSession, type: string, x?: number, y?: number) {
    await cdp.send("Input.dispatchTouchEvent", {
      type,
      touchPoints: x === undefined ? [] : [{ x, y }],
    });
  }

  test("scrolls under a finger and a tap still opens the card under it", async ({ browser }) => {
    // Short viewport so a modest cast overflows the pane, and a real touch scroll —
    // rinch fires `onclick` on pointerdown, which is exactly what broke a scrollable
    // list of tappable rows before (see `binder-phone.spec.ts`'s twin of this test).
    const ctx = await browser.newContext({
      viewport: { width: 390, height: 500 },
      hasTouch: true,
      isMobile: true,
    });
    const page = await ctx.newPage();
    panics = watchPanics(page);
    const cdp = await ctx.newCDPSession(page);
    await registerNewUser(page);
    const bookId = await seedBook(page, "Touch Spine Novel");
    await seedNotes(
      page,
      bookId,
      // Zero-padded so "Event 2" cannot also match "Event 20".
      Array.from({ length: 20 }, (_, i) => ({
        title: `Event ${String(i + 1).padStart(2, "0")}`,
        patch: () => ({ span: years(1200 + i) }),
      })),
    );
    await page.goto(`/book/${bookId}`);
    await openTimeline(page);
    await expect(spineCard(page, "Event 01")).toBeVisible();

    const pane = page.locator("#timeline-pane");
    const overflows = await pane.evaluate((el) => el.scrollHeight > el.clientHeight + 4);
    expect(overflows, "the list must actually overflow for this to mean anything").toBe(true);

    // ── Drag: scrolls the pane, opens nothing. ──
    const box = await spineCard(page, "Event 03").boundingBox();
    if (!box) throw new Error("no card box");
    const x = box.x + box.width / 2;
    const y0 = box.y + box.height / 2;
    await touch(cdp, "touchStart", x, y0);
    for (let dy = 20; dy <= 200; dy += 20) {
      await touch(cdp, "touchMove", x, y0 - dy);
    }
    await touch(cdp, "touchEnd");

    await expect.poll(() => pane.evaluate((el) => el.scrollTop)).toBeGreaterThan(10);
    await expect(page.locator(".note-editor-topbar-left")).toBeHidden();

    // ── Tap: opens the card under the finger, once any fling has settled. ──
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

    const tapBox = await spineCard(page, "Event 02").boundingBox();
    if (!tapBox) throw new Error("no card box (tap)");
    const tx = tapBox.x + tapBox.width / 2;
    const ty = tapBox.y + tapBox.height / 2;
    await touch(cdp, "touchStart", tx, ty);
    await touch(cdp, "touchEnd");

    await expect(page.locator(".note-editor-topbar-left")).toContainText("Event 02");

    await ctx.close();
  });
});
