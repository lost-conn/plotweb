import { test, expect, Page } from "@playwright/test";
import { NEEDS_CUTOVER, binderBook, binderReset, moveTo, row, serverSections, titlesIn, toast } from "./binder-helpers";

/**
 * Phase P, P7c: the binder on a phone (`docs/phase-p7-binder.md` §1.1). At phone width
 * the binder is a bottom sheet over the open document; a long press starts a drag (rinch's
 * touch DnD), and every row's ⋯ menu has Move to…, so nothing needs the gesture.
 * Run at 390 and 360 CSS px wide.
 */

test.skip(!process.env.PLOTWEB_E2E_CUTOVER, NEEDS_CUTOVER);
test.afterEach(() => binderReset());

const BOOK = [
  { title: "One", paragraphs: ["First chapter words."] },
  { title: "Two", paragraphs: ["Second chapter words."] },
  { title: "Three", paragraphs: ["Third chapter words."] },
];

/** One synthetic touch PointerEvent on the binder row titled `title` (see notes-dnd.spec.ts). */
async function touch(page: Page, type: "pointerdown" | "pointermove" | "pointerup", title: string, frac: number) {
  await page.evaluate(
    ({ type, title, frac }) => {
      const el = Array.from(document.querySelectorAll("#binder .brow")).find(
        (r) => r.querySelector(".btitle")?.textContent?.trim() === title,
      );
      if (!el) throw new Error("binder row not found: " + title);
      const r = el.getBoundingClientRect();
      el.dispatchEvent(
        new PointerEvent(type, {
          pointerId: 1,
          pointerType: "touch",
          isPrimary: true,
          bubbles: true,
          cancelable: true,
          clientX: r.left + r.width / 2,
          clientY: r.top + r.height * frac,
          button: 0,
          buttons: type === "pointerup" ? 0 : 1,
        }),
      );
    },
    { type, title, frac },
  );
}

async function openSheet(page: Page) {
  const sheet = page.locator(".book-sidebar.binder-on");
  if (!/\bopen\b/.test((await sheet.getAttribute("class")) ?? "")) {
    await page.locator(".mobile-topbar .rinch-action-icon").first().click();
  }
  await expect(sheet).toHaveClass(/\bopen\b/);
}

for (const width of [390, 360]) {
  test.describe(`phone ${width}`, () => {
    test.use({ viewport: { width, height: 800 }, hasTouch: true, isMobile: true });

    test(`the binder is a bottom sheet; long-press drags, Move to… moves (${width})`, async ({ page }) => {
      test.setTimeout(180_000);
      const bookId = await binderBook(page, `Phone ${width}`, BOOK);
      await openSheet(page);

      // A bottom sheet: full width, flush with the bottom, short of the top.
      const box = await page.locator(".book-sidebar.binder-on").boundingBox();
      expect(box).not.toBeNull();
      expect(Math.round(box!.width)).toBe(width);
      expect(Math.round(box!.y + box!.height)).toBe(800);
      expect(box!.y).toBeGreaterThan(100);
      await expect(page.locator(".book-sidebar.binder-on .sheet-grab")).toBeVisible();

      // Long press on Three, then drag it before One.
      await touch(page, "pointerdown", "Three", 0.5);
      await page.waitForTimeout(450);
      await touch(page, "pointermove", "One", 0.1);
      await touch(page, "pointerup", "One", 0.1);
      await expect.poll(() => titlesIn(page, 0)).toEqual([`Phone ${width}`, "Three", "One", "Two"]);
      await expect.poll(() => serverSections(page, bookId), { timeout: 30_000 }).toEqual(["Three", "One", "Two"]);

      // Move to… the notes, then back into the manuscript.
      await moveTo(page, "Two", /^Notes \(top level\)$/);
      await expect(toast(page)).toContainText("Moved out of");
      await expect.poll(() => titlesIn(page, 1)).toEqual(["Two"]);
      await moveTo(page, "Two", new RegExp(`^Phone ${width}$`));
      await expect.poll(() => serverSections(page, bookId), { timeout: 30_000 }).toEqual(["Three", "One", "Two"]);

      // Opening a row closes the sheet onto the document.
      await row(page, "One").locator(".brow").click();
      await expect(page.locator(".book-sidebar.binder-on")).not.toHaveClass(/\bopen\b/);
      await expect(page.locator(".editor-title-input input")).toHaveValue("One");
    });
  });
}
