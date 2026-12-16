import { test, expect, Page } from "@playwright/test";
import { createNote, openChapter } from "./helpers";
import { binderBook, row } from "./binder-helpers";

/**
 * Phase P, P8b: the scene card on a phone (`docs/phase-p8-scene-card.md` §1.1). Under
 * the title it folds to one line (POV · status · words); a tap opens it as a bottom
 * sheet, and each picker is a full-height sheet with its search field. Run at 390 and
 * 360 CSS px wide.
 */

const BOOK = [
  { title: "Dawn", paragraphs: ["Ines counted the marker stones twice."] },
  { title: "Noon", paragraphs: ["The flats shimmered."] },
];

function sheet(page: Page) {
  return page.locator("#scene-card-sheet");
}

for (const width of [390, 360]) {
  test.describe(`phone ${width}`, () => {
    test.use({ viewport: { width, height: 800 }, hasTouch: true, isMobile: true });

    test(`the card folds to a line; its sheet and a picker set the POV (${width})`, async ({ page }) => {
      test.setTimeout(180_000);
      await binderBook(page, `Phone card ${width}`, BOOK);
      await createNote(page, "Ines Varga");
      await createNote(page, "Tamsin Holt");
      await openChapter(page, "Dawn");
      // The binder sheet goes down once a chapter opens.
      await expect(page.locator(".book-sidebar")).not.toHaveClass(/\bopen\b/);

      // One line, the full card hidden; nothing wider than the screen.
      const fold = page.locator("#scene-card-fold");
      await expect(fold).toBeVisible();
      await expect(fold).toContainText("+ Scene card");
      await expect(page.locator("#scene-card > .sc-full")).toBeHidden();
      const fb = await fold.boundingBox();
      expect(fb).not.toBeNull();
      expect(fb!.height).toBeLessThan(48);
      expect(fb!.x + fb!.width).toBeLessThanOrEqual(width);

      // A tap opens the sheet, flush with the bottom, full width.
      await expect(sheet(page)).not.toHaveAttribute("data-trap-focus");
      await fold.click();
      await expect(sheet(page)).toBeVisible();
      const sb = await sheet(page).boundingBox();
      expect(Math.round(sb!.width)).toBe(width);
      expect(Math.round(sb!.y + sb!.height)).toBe(800);
      // The keyboard is in the sheet (its close button), which keeps Tab inside it.
      await expect(sheet(page).locator(".sc-sheet-head .sc-picker-x")).toBeFocused();
      await expect(sheet(page)).toHaveAttribute("data-trap-focus");
      await tabStaysIn(page, "#scene-card-sheet");

      // The POV picker: a full-height sheet with its search field.
      await sheet(page).locator(".sc-chip[data-field=pov] .sc-add").click();
      const picker = page.locator("#scene-card-picker");
      await expect(picker).toBeVisible();
      const pb = await picker.boundingBox();
      expect(Math.round(pb!.height)).toBe(800);
      expect(Math.round(pb!.width)).toBe(width);
      await picker.locator(".sc-search input").fill("tams");
      await expect(picker.locator(".sc-opt")).toHaveCount(2); // Tamsin Holt, New note: tams
      await picker.locator(".sc-search input").fill("ines");
      await picker.locator(".sc-opt", { hasText: "Ines Varga" }).click();
      await expect(picker).toBeHidden();

      // The status from the sheet too.
      await sheet(page).locator(".sc-chip[data-field=status] .sc-add").click();
      await picker.locator(".sc-opt", { hasText: "revised" }).click();
      await expect(picker).toBeHidden();
      await expect(sheet(page).locator(".sc-chip[data-field=pov]")).toContainText("Ines Varga");

      // The synopsis is typed in the sheet: one field, the sheet's, and Enter saves.
      await sheet(page).locator(".sc-syn").click();
      await expect(page.locator(".sc-syn-input")).toHaveCount(1);
      await expect(sheet(page).locator(".sc-syn-input")).toBeFocused();
      await page.keyboard.type("Marker stones.");
      await page.keyboard.press("Enter");
      await expect(sheet(page).locator(".sc-syn")).toHaveText("Marker stones.");

      // Close the sheet: the folded line says it.
      await sheet(page).locator(".sc-sheet-head .sc-picker-x").click();
      await expect(sheet(page)).toBeHidden();
      await expect(fold).toBeFocused();
      await expect(sheet(page)).not.toHaveAttribute("data-trap-focus");
      await expect(fold).toContainText("Ines Varga");
      await expect(fold).toContainText("revised");
      const after = await fold.boundingBox();
      expect(after!.height).toBeLessThan(48);

      // The binder row's dot.
      await page.locator(".mobile-topbar .rinch-action-icon").first().click();
      await expect(row(page, "Dawn").locator(".bdot")).toHaveClass(/s-last/);
    });
  });
}

/** Tab once more than `root` has stops: the keyboard never leaves it (it wraps). */
async function tabStaysIn(page: Page, root: string) {
  const stops = await page.evaluate(
    (sel) => document.querySelectorAll(`${sel} [tabindex="0"], ${sel} input, ${sel} textarea, ${sel} button`).length,
    root,
  );
  expect(stops).toBeGreaterThan(1);
  for (let i = 0; i <= stops; i++) {
    await page.keyboard.press("Tab");
    expect(await page.evaluate((sel) => !!document.activeElement?.closest(sel), root), `Tab ${i + 1} of ${stops + 1}`).toBe(true);
  }
}
