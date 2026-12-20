import { test, expect, Page } from "@playwright/test";
import { serverNotes, unsentLabels } from "./helpers";
import { chrome } from "./binder-helpers";
import {
  clickRow,
  closePane,
  crumbOf,
  editorOf,
  focused,
  pane,
  paneCount,
  paneMenu,
  panesProject,
  ready,
  serverText,
  setPov,
  shows,
  typeIn,
} from "./panes-helpers";

/**
 * Panes closed, retargeted and typed in while what they show is still being attached or
 * fetched (phase P, P10c; `docs/phase-p10-panes.md` §7.4, §19). The attach is held open the
 * way `attach-race.spec.ts` does it: one IndexedDB read of one document is answered only
 * when the test says so.
 */

test.use({ serviceWorkers: "block", viewport: { width: 1440, height: 900 }, actionTimeout: 15_000 });

interface Gate {
  key: string;
  nth: number;
  seen: number;
  held: boolean;
  release?: () => void;
}

async function wrapStore(page: Page) {
  await page.addInitScript(() => {
    const w = window as unknown as { __gate: Gate };
    w.__gate = { key: "", nth: -1, seen: 0, held: false };
    const get = IDBObjectStore.prototype.get;
    IDBObjectStore.prototype.get = function (key: IDBValidKey | IDBKeyRange) {
      const gate = w.__gate;
      const request = get.call(this, key);
      if (String(key) !== gate.key || gate.seen++ !== gate.nth) return request;
      let handler: ((this: IDBRequest, event: Event) => unknown) | null = null;
      let answer: Event | null = null;
      let open = false;
      Object.defineProperty(request, "onsuccess", { get: () => handler, set: (h) => (handler = h) });
      request.addEventListener("success", (event) => {
        if (open) handler?.call(request, event);
        else answer = event;
      });
      gate.release = () => {
        open = true;
        if (answer) handler?.call(request, answer);
      };
      gate.held = true;
      return request;
    };
  });
}

/** The attach's second look at the stored copy's manifest in its compaction: its text is in
 * the editor, which takes typing, and the log is about to be folded. */
const IN_COMPACTION = 2;

const hold = (page: Page, doc: string, nth: number) =>
  page.evaluate(
    ([key, nth]) => {
      (window as unknown as { __gate: Gate }).__gate = { key, nth, seen: 0, held: false };
    },
    [`${doc}/manifest`, nth] as const,
  );
const held = (page: Page) =>
  expect.poll(() => page.evaluate(() => (window as unknown as { __gate: Gate }).__gate.held), { timeout: 15_000 }).toBe(true);
const release = (page: Page, doc: string) =>
  page.evaluate(async (doc) => {
    (window as unknown as { __gate: Gate }).__gate.release!();
    await navigator.locks.request(`plotweb-store/${doc}`, async () => {});
  }, doc);

async function noteDoc(page: Page, bookId: string, title: string) {
  const id = (await serverNotes(page, bookId, [title])).find((n) => n.title === title)!.id as string;
  return { id, doc: `note:${id}` };
}

/** Type in pane `n`, which takes typing though its attach is not over. */
async function typeNow(page: Page, n: number, text: string) {
  await editorOf(page, n).locator("[data-pm-editor]").click();
  await page.keyboard.press("Control+End");
  await page.keyboard.type(text);
  await expect(editorOf(page, n)).toContainText(text.trim());
}

for (const leaves of ["closed", "given another scene"] as const) {
  test(`a pane ${leaves} while its scene is attached loses nothing typed before or during it`, async ({ page }) => {
    test.setTimeout(180_000);
    await wrapStore(page);
    const { bookId, scenes } = await panesProject(page, "Held");
    const doc = `chapter:${scenes[0]}`;
    await clickRow(page, "Harbour");
    await typeIn(page, 0, " Synced.");
    await expect.poll(() => serverText(page, bookId, "chapters", scenes[0]), { timeout: 30_000 }).toContain("Synced.");
    await expect.poll(() => unsentLabels(page), { timeout: 30_000 }).toEqual([]);

    // Unsent text in the stored copy's log, the scene then in no pane.
    let open!: () => void;
    const opened = new Promise<void>((r) => (open = r));
    let asked = 0;
    await page.route(new RegExp(`/sync/${doc}`), async (route) => {
      asked++;
      await opened;
      await route.continue();
    });
    await typeIn(page, 0, " Unsent.");
    await expect.poll(() => asked, { timeout: 15_000 }).toBe(1);
    await clickRow(page, "Cliff");
    await expect(editorOf(page, 0)).toContainText("Cliff text.");
    await expect.poll(() => asked, { timeout: 15_000 }).toBe(2);

    await hold(page, doc, IN_COMPACTION);
    await clickRow(page, "Harbour", "Shift");
    await paneCount(page, 2);
    await held(page);
    await typeNow(page, 1, " During it.");
    // The other pane takes typing all the while, and keeps it to itself.
    await typeNow(page, 0, " Beside it.");
    await chrome(page);
    if (leaves === "closed") {
      await closePane(page, 1);
      await paneCount(page, 1);
    } else {
      await crumbOf(page, 1).click();
      await clickRow(page, "Ford");
      await expect(editorOf(page, 1)).toContainText("Ford text.");
    }
    await release(page, doc);
    open();

    await expect.poll(() => serverText(page, bookId, "chapters", scenes[0]), { timeout: 60_000 }).toContain(
      "Harbour text. Synced. Unsent. During it.",
    );
    await expect.poll(() => serverText(page, bookId, "chapters", scenes[1]), { timeout: 60_000 }).toContain("Cliff text. Beside it.");
    for (const [i, others] of [[0, /Beside|Cliff|Ford/], [1, /During|Harbour|Ford/], [2, /During|Beside/]] as const) {
      expect(await serverText(page, bookId, "chapters", scenes[i])).not.toMatch(others);
    }
    await expect.poll(() => unsentLabels(page), { timeout: 60_000 }).toEqual([]);
    // Opened again, in the pane on the left: what it held there before is let go of.
    await crumbOf(page, 0).or(page.locator("#binder")).first().click();
    await clickRow(page, "Harbour", leaves === "closed" ? undefined : "Shift");
    const at = leaves === "closed" ? 0 : 2;
    await ready(page, at);
    await expect(editorOf(page, at)).toContainText("Harbour text. Synced. Unsent. During it.");
  });
}

/** Harbour (POV Ines), Cliff (POV Tomas), Ford (none) on the left; a pane following POV on
 * the right, showing Ines; both notes' text stored on this device. */
async function following(page: Page, name: string) {
  const made = await panesProject(page, name);
  const ines = await noteDoc(page, made.bookId, "Ines");
  const tomas = await noteDoc(page, made.bookId, "Tomas");
  for (const note of ["Ines", "Tomas"]) {
    await clickRow(page, note);
    await ready(page, 0);
    await typeIn(page, 0, `${note} text.`);
  }
  await clickRow(page, "Cliff");
  await expect(editorOf(page, 0)).toContainText("Cliff text.");
  await setPov(page, 0, "Tomas");
  await clickRow(page, "Harbour");
  await expect(editorOf(page, 0)).toContainText("Harbour text.");
  await setPov(page, 0, "Ines");
  await clickRow(page, "Ines", "Shift");
  await shows(page, 1, "Ines");
  await paneMenu(page, 1, "POV");
  await expect.poll(() => unsentLabels(page), { timeout: 60_000 }).toEqual([]);
  await crumbOf(page, 0).click();
  await focused(page, 0);
  return { ...made, ines, tomas };
}

test("typing in a follow pane whose new note is still being attached pins it there", async ({ page }) => {
  test.setTimeout(180_000);
  await wrapStore(page);
  const { bookId, tomas, ines } = await following(page, "Pinned early");
  await hold(page, tomas.doc, IN_COMPACTION);
  await clickRow(page, "Cliff");
  await expect(crumbOf(page, 1)).toContainText("Tomas");
  await held(page);
  await typeNow(page, 1, " During it.");
  await expect(pane(page, 1).locator(".pane-badge.is-follow")).toHaveCount(0);
  await chrome(page);
  await crumbOf(page, 0).click();
  await clickRow(page, "Harbour");
  await expect(editorOf(page, 0)).toContainText("Harbour text.");
  await release(page, tomas.doc);
  await shows(page, 1, "Tomas");
  await expect(editorOf(page, 1)).toContainText("Tomas text. During it.");
  await expect.poll(() => serverText(page, bookId, "notes", tomas.id), { timeout: 60_000 }).toContain("Tomas text. During it.");
  expect(await serverText(page, bookId, "notes", ines.id)).not.toContain("During");
});

test("a title typed while a follow pane's note is being fetched pins it and is kept", async ({ page }) => {
  test.setTimeout(180_000);
  await wrapStore(page);
  const { bookId, tomas, ines } = await following(page, "Title early");
  let go!: () => void;
  const gate = new Promise<void>((r) => (go = r));
  await page.route(new RegExp(`/notes/${tomas.id}$`), async (route) => {
    await gate;
    await route.continue();
  });
  await clickRow(page, "Cliff");
  await expect(crumbOf(page, 1)).toContainText("Tomas");
  // Its text is shut: nothing typed there goes anywhere.
  await expect(editorOf(page, 1).locator("[data-pm-readonly]")).toHaveCount(1);
  const title = pane(page, 1).locator(".note-editor-body input").first();
  await expect(title).toHaveValue("Tomas");
  await title.click();
  await page.keyboard.press("End");
  await page.keyboard.type(" Holt");
  await expect(pane(page, 1).locator(".pane-badge.is-follow")).toHaveCount(0);
  await crumbOf(page, 0).click();
  await clickRow(page, "Harbour");
  await expect(editorOf(page, 0)).toContainText("Harbour text.");
  go();
  await shows(page, 1, "Tomas Holt");
  await expect(title).toHaveValue("Tomas Holt");
  await expect(editorOf(page, 1)).toContainText("Tomas text.");
  await expect.poll(() => serverText(page, bookId, "notes", tomas.id), { timeout: 60_000 }).toContain("Tomas Holt");
  expect(await serverText(page, bookId, "notes", ines.id)).toContain('"Ines"');
});

test("a follow pane retargeted twice while the first note is held shows the second, whole", async ({ page }) => {
  test.setTimeout(180_000);
  await wrapStore(page);
  const { bookId, tomas, ines } = await following(page, "Twice");
  await hold(page, tomas.doc, 0);
  await clickRow(page, "Cliff");
  await expect(crumbOf(page, 1)).toContainText("Tomas");
  await held(page);
  await clickRow(page, "Harbour");
  await expect(crumbOf(page, 1)).toContainText("Ines");
  await release(page, tomas.doc);
  await ready(page, 1);
  await expect(editorOf(page, 1)).toContainText("Ines text.");
  await expect(editorOf(page, 1)).not.toContainText("Tomas text.");
  await typeIn(page, 1, " More.");
  await expect.poll(() => serverText(page, bookId, "notes", ines.id), { timeout: 60_000 }).toContain("Ines text. More.");
  expect(await serverText(page, bookId, "notes", tomas.id)).not.toContain("More.");
});
