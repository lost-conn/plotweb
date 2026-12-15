import { test, expect, Page } from "@playwright/test";
import { createBook, createNote, noteRow, noteTitles, registerNewUser, serverNotes } from "./helpers";

/**
 * Notes drag-and-drop in the binder: the gestures themselves. (What each drop means is
 * `binder.spec.ts`.)
 *
 * PlotWeb uses rinch-web's *synthetic* pointer DnD (delegated at the document level via
 * pointerdown/move/up — NOT native HTML5 drag). A mouse drag activates once the pointer
 * moves past 5 CSS px; touch/pen activate via a 350ms long-press hold. A drop on a row's
 * top quarter puts the note before it, on its bottom quarter after it, and on its middle
 * inside it. The move is made on this device's project and reaches the server with the
 * next sync, so the server is polled before each reload.
 *
 * This guards a regression in notes DnD under rinch-web.
 */

/** Mouse-drag the note `from` onto `onto`, at `frac` of its height (0 = top). */
async function mouseDragNote(page: Page, from: string, onto: string, frac: number) {
  const s = await noteRow(page, from).locator(".brow").boundingBox();
  if (!s) throw new Error("source row has no bounding box");
  const cx = s.x + s.width / 2;
  const cy = s.y + s.height / 2;
  await page.mouse.move(cx, cy);
  await page.mouse.down();
  // Cross the 5px WEB_DRAG_THRESHOLD to activate the drag (fires ondragstart).
  await page.mouse.move(cx + 6, cy, { steps: 2 });
  await expect(noteRow(page, from)).toHaveClass(/\bdragging\b/);
  const t = await noteRow(page, onto).locator(".brow").boundingBox();
  if (!t) throw new Error("target row has no bounding box");
  await page.mouse.move(t.x + t.width / 2, t.y + t.height * frac, { steps: 8 });
  await page.mouse.up();
}

/**
 * Dispatch a single synthetic *touch* PointerEvent on the row of the note titled `title`,
 * at a vertical fraction `frac` of it (0 = top, 1 = bottom).
 *
 * rinch's touch DnD arms a real 350ms long-press setTimeout on pointerdown; the caller
 * waits it out between the down and the move (see the test below). Because these are
 * dispatched (not real) pointers, `setPointerCapture` fails and the drag falls back to
 * using the event target — so each event must be dispatched on the row actually under the
 * finger.
 */
async function touchEventOnNote(
  page: Page,
  type: "pointerdown" | "pointermove" | "pointerup",
  title: string,
  frac: number,
  pointerId = 1,
) {
  await page.evaluate(
    ({ type, title, frac, pointerId }) => {
      const row = Array.from(document.querySelectorAll("#binder .brow")).find(
        (c) => c.querySelector(".btitle")?.textContent?.trim() === title,
      );
      if (!row) throw new Error("note row not found: " + title);
      const r = row.getBoundingClientRect();
      const ev = new PointerEvent(type, {
        pointerId,
        pointerType: "touch",
        isPrimary: true,
        bubbles: true,
        cancelable: true,
        clientX: r.left + r.width / 2,
        clientY: r.top + r.height * frac,
        button: 0,
        // Contact stays down for down/move (buttons bit 0 set), lifts on up.
        buttons: type === "pointerup" ? 0 : 1,
      });
      row.dispatchEvent(ev);
    },
    { type, title, frac, pointerId },
  );
}

type ServerTree = { root_order: string[]; children: Record<string, string[]> };

/** The server's notes tree, by title. */
async function serverTree(page: Page, bookId: string): Promise<{ root: string[]; children: Record<string, string[]> }> {
  const body = await (await page.request.get(`/api/books/${bookId}/notes`)).json();
  const tree = body.tree as ServerTree;
  const title = (id: string) => (body.notes as { id: string; title: string }[]).find((n) => n.id === id)?.title ?? id;
  return {
    root: tree.root_order.map(title),
    children: Object.fromEntries(
      Object.entries(tree.children).filter(([, c]) => c.length).map(([p, c]) => [title(p), c.map(title)]),
    ),
  };
}

/** How far a note's row is indented, in px. */
async function indent(page: Page, title: string): Promise<number> {
  return (await noteRow(page, title).evaluate((el) => parseInt(getComputedStyle(el).getPropertyValue("--ind"), 10))) as number;
}

test("reorder root notes via mouse drag, and it persists", async ({ page }) => {
  await registerNewUser(page);
  const bookId = await createBook(page, "Notes Reorder Novel");
  await createNote(page, "Alpha");
  await createNote(page, "Beta");
  await expect(noteTitles(page)).toHaveText(["Alpha", "Beta"]);

  // Drag Alpha onto the bottom of Beta => Alpha moves after Beta.
  await mouseDragNote(page, "Alpha", "Beta", 0.9);
  await expect(noteTitles(page)).toHaveText(["Beta", "Alpha"]);

  // The move reached the server, and a reload shows it.
  await expect.poll(async () => (await serverTree(page, bookId)).root, { timeout: 30_000 }).toEqual(["Beta", "Alpha"]);
  await page.goto(`/book/${bookId}`);
  await expect(noteTitles(page)).toHaveText(["Beta", "Alpha"]);
});

test("nest a note as a child via mouse drag, and it persists", async ({ page }) => {
  await registerNewUser(page);
  const bookId = await createBook(page, "Notes Nesting Novel");
  await createNote(page, "Parent");
  await createNote(page, "Child");

  // Both start at the root (no nesting yet).
  await expect(noteTitles(page)).toHaveText(["Parent", "Child"]);
  expect(await indent(page, "Child")).toBe(await indent(page, "Parent"));

  // Drag Child onto the middle of Parent => Child nests under Parent.
  await mouseDragNote(page, "Child", "Parent", 0.5);
  await expect.poll(() => indent(page, "Child")).toBeGreaterThan(await indent(page, "Parent"));
  // Both notes still exist, just nested now.
  await expect(noteTitles(page)).toHaveText(["Parent", "Child"]);

  await serverNotes(page, bookId, ["Parent", "Child"]);
  await expect
    .poll(() => serverTree(page, bookId), { timeout: 30_000 })
    .toEqual({ root: ["Parent"], children: { Parent: ["Child"] } });
  await page.goto(`/book/${bookId}`);
  await expect(noteTitles(page)).toHaveText(["Parent", "Child"]);
  expect(await indent(page, "Child")).toBeGreaterThan(await indent(page, "Parent"));
});

test.describe("touch", () => {
  test.use({ hasTouch: true });

  test("reorder root notes via a long-press touch drag", async ({ page }) => {
    await registerNewUser(page);
    const bookId = await createBook(page, "Notes Touch Novel");
    await createNote(page, "One");
    await createNote(page, "Two");
    await expect(noteTitles(page)).toHaveText(["One", "Two"]);

    // Long-press "One": pointerdown, then hold still past the 350ms long-press
    // window (no movement, or rinch treats it as a scroll and aborts).
    await touchEventOnNote(page, "pointerdown", "One", 0.5);
    await page.waitForTimeout(400);
    // The drag is now active; move onto the bottom of "Two", then release.
    await touchEventOnNote(page, "pointermove", "Two", 0.85);
    await touchEventOnNote(page, "pointerup", "Two", 0.85);
    await expect(noteTitles(page)).toHaveText(["Two", "One"]);

    await expect.poll(async () => (await serverTree(page, bookId)).root, { timeout: 30_000 }).toEqual(["Two", "One"]);
    await page.goto(`/book/${bookId}`);
    await expect(noteTitles(page)).toHaveText(["Two", "One"]);
  });
});
