import { test, expect, Page } from "@playwright/test";
import { createNote, serverNotes } from "./helpers";
import { chrome, menu, row } from "./binder-helpers";
import {
  clickRow,
  crumbOf,
  editorOf,
  focused,
  oneEditorPerDocument,
  openWith,
  pane,
  paneCount,
  paneMenu,
  panesProject,
  ready,
  setPov,
  setWhen,
  shows,
  storedLayout,
} from "./panes-helpers";

/**
 * Follow mode beyond one pane following a POV (phase P, P10c; `docs/phase-p10-panes.md`
 * §3.3, §19): a stored layout put back with follow panes in it, two that follow at once,
 * *Setting* and *When*, a scene whose tick is hidden, and a note that is trashed and
 * restored while it is followed.
 */

test.use({ viewport: { width: 1440, height: 900 }, actionTimeout: 15_000 });

const badge = (page: Page, n: number) => pane(page, n).locator(".pane-badge.is-follow");
const tick = (page: Page, title: string) => page.locator(`#timeline-pane .tl-hit-scene[data-title="${title}"]`);

async function noteIds(page: Page, bookId: string, titles: string[]) {
  const notes = await serverNotes(page, bookId, titles);
  return titles.map((t) => notes.find((n) => n.title === t)!.id as string);
}

/** Harbour (POV Ines) and Cliff (POV Tomas), and the ids of all four. */
async function twoScenes(page: Page, name: string) {
  const made = await panesProject(page, name);
  await clickRow(page, "Harbour");
  await ready(page, 0);
  await setPov(page, 0, "Ines");
  await clickRow(page, "Cliff");
  await expect(editorOf(page, 0)).toContainText("Cliff text.");
  await setPov(page, 0, "Tomas");
  const [ines, tomas] = await noteIds(page, made.bookId, ["Ines", "Tomas"]);
  return { ...made, ines, tomas };
}

test("put back with its target open in a pane after it, a follow pane keeps its note and that pane its own", async ({ page }) => {
  test.setTimeout(120_000);
  const { bookId, scenes, ines, tomas } = await twoScenes(page, "Put back");
  // Harbour's POV is Ines, open on the right; the pane on the left follows, showing Tomas.
  await openWith(
    page,
    bookId,
    [{ view: { node: tomas }, follow: "pov" }, { view: { node: scenes[0] } }, { view: { node: ines } }],
    { focus: 2, source: 2 },
  );
  const right = async () => {
    await paneCount(page, 3);
    await shows(page, 0, "Tomas");
    await shows(page, 1, "Harbour");
    await shows(page, 2, "Ines");
    await expect(badge(page, 0)).toHaveText("POV Ines is open in the right column");
    await focused(page, 1);
    await oneEditorPerDocument(page);
  };
  await right();
  // What is kept for the next time is the same.
  await page.waitForTimeout(900);
  const kept = await storedLayout(page, bookId);
  expect(kept.columns.map((c: { panes: { view: unknown }[] }) => c.panes[0].view)).toEqual([
    { node: tomas },
    { node: scenes[0] },
    { node: ines },
  ]);
  await page.reload();
  await right();
});

test("put back with the scene it follows last, a follow pane is filled once", async ({ page }) => {
  test.setTimeout(120_000);
  const { bookId, scenes, ines, tomas } = await twoScenes(page, "Filled once");
  const fetched: string[] = [];
  page.on("request", (r) => {
    const note = /\/notes\/([0-9a-f-]{36})$/.exec(r.url());
    if (r.method() === "GET" && note) fetched.push(note[1] === ines ? "Ines" : note[1] === tomas ? "Tomas" : note[1]);
  });
  // It follows Cliff (POV Tomas), in the last pane; Harbour's POV is Ines.
  await openWith(
    page,
    bookId,
    [{ view: { node: tomas }, follow: "pov" }, { view: { node: scenes[0] } }, { view: { node: scenes[1] } }],
    { focus: 3, source: 3 },
  );
  await paneCount(page, 3);
  await shows(page, 0, "Tomas");
  await shows(page, 1, "Harbour");
  await shows(page, 2, "Cliff");
  await expect(badge(page, 0)).toHaveText("Following POV of Cliff");
  await page.waitForTimeout(500);
  expect(fetched).toEqual(["Tomas"]);
});

test("two panes follow at once: one takes up the note the other has just left", async ({ page }) => {
  test.setTimeout(180_000);
  const { bookId, scenes, ines, tomas } = await twoScenes(page, "Both follow");
  await createNote(page, "Quay");
  // Harbour is set in "Tomas", Cliff's POV; Cliff is set on the Quay.
  await clickRow(page, "Harbour");
  await expect(editorOf(page, 0)).toContainText("Harbour text.");
  await setPov(page, 0, "Tomas", "setting");
  await clickRow(page, "Cliff");
  await expect(editorOf(page, 0)).toContainText("Cliff text.");
  await setPov(page, 0, "Quay", "setting");
  await openWith(
    page,
    bookId,
    [{ view: { node: scenes[0] } }, { view: { node: ines }, follow: "pov" }, { view: { node: tomas }, follow: "setting" }],
    { focus: 1, source: 1 },
  );
  await paneCount(page, 3);
  await shows(page, 1, "Ines");
  await shows(page, 2, "Tomas");
  await clickRow(page, "Cliff");
  await shows(page, 0, "Cliff");
  await shows(page, 2, "Quay");
  await shows(page, 1, "Tomas");
  await expect(badge(page, 1)).toHaveText("Following POV of Cliff");
  await expect(badge(page, 2)).toHaveText("Following setting of Cliff");
  await oneEditorPerDocument(page);
});

test("what is followed is the scene the author was last in, not the leftmost", async ({ page }) => {
  test.setTimeout(180_000);
  const { bookId, scenes, tomas } = await twoScenes(page, "Last in");
  await openWith(
    page,
    bookId,
    [{ view: { node: scenes[0] } }, { view: { node: scenes[1] } }, { view: { node: scenes[2] } }],
    { focus: 1, source: 1 },
  );
  await paneCount(page, 3);
  for (const [n, title] of ["Harbour", "Cliff", "Ford"].entries()) await shows(page, n, title);
  // Harbour, then Cliff, then Ford's pane, given the note Ines and told to follow.
  for (const n of [1, 2]) {
    await crumbOf(page, n).click();
    await focused(page, n);
  }
  await clickRow(page, "Ines");
  await shows(page, 2, "Ines");
  await paneMenu(page, 2, "POV");
  await shows(page, 2, "Tomas");
  await expect(badge(page, 2)).toHaveText("Following POV of Cliff");
  const kept = async () => (await storedLayout(page, bookId)).columns[2].panes[0];
  await expect.poll(async () => (await kept()).view).toEqual({ node: tomas });
});

test("a pane following When: the tick of each scene, and an excluded one's only if those are shown", async ({ page }) => {
  test.setTimeout(240_000);
  await panesProject(page, "When");
  for (const [title, when] of [["Harbour", "1206"], ["Cliff", "1208"]]) {
    await clickRow(page, title);
    await expect(editorOf(page, 0)).toContainText(`${title} text.`);
    await setWhen(page, 0, when);
  }
  await menu(page, "Cliff", "Exclude");
  await clickRow(page, "Ford");
  await expect(editorOf(page, 0)).toContainText("Ford text.");
  await page.locator('.ws-tools .tool[data-tip="Timeline"]').click();
  await expect(page.locator("#timeline-pane")).toBeVisible();
  await clickRow(page, "Harbour", "Shift");
  await paneCount(page, 2);
  await shows(page, 1, "Harbour");
  await paneMenu(page, 0, "When");
  await expect(badge(page, 0)).toHaveText("Following time of Harbour");
  await expect(tick(page, "Harbour")).toBeInViewport();
  /** The switch in the View menu, looked at and (with `flip`) pressed. */
  const unread = async (says: "true" | "false", flip = false) => {
    await page.locator("#tl-view-button").click();
    const toggle = page.locator("#tl-unread");
    if (flip) await toggle.click();
    await expect(toggle).toHaveAttribute("aria-checked", says);
    await page.keyboard.press("Escape");
    await expect(page.locator(".tl-pop")).toHaveCount(0);
  };

  // Ford has no time: the timeline stays as it is, and the badge offers one.
  await crumbOf(page, 1).click();
  await clickRow(page, "Ford");
  await shows(page, 1, "Ford");
  await expect(badge(page, 0)).toHaveText("Ford has no time");

  // Cliff has one, with the excluded and cut scenes: the page's choice is not changed for it.
  await clickRow(page, "Cliff");
  await shows(page, 1, "Cliff");
  await expect(badge(page, 0)).toHaveText("Cliff is hidden: excluded and cut scenes are not shown");
  await expect(tick(page, "Cliff")).toHaveCount(0);
  await clickRow(page, "Harbour");
  await shows(page, 1, "Harbour");
  await expect(badge(page, 0)).toHaveText("Following time of Harbour");

  // With those shown, it is followed like any other.
  await clickRow(page, "Cliff");
  await shows(page, 1, "Cliff");
  await unread("true", true);
  await expect(badge(page, 0)).toHaveText("Following time of Cliff");
  // The menu is the author in the timeline, which is left where it is until they leave.
  await focused(page, 0);
  await crumbOf(page, 1).click();
  await expect(tick(page, "Cliff")).toBeInViewport();
});

test("a pane following Setting: changed with the scene, its note trashed, and restored", async ({ page }) => {
  test.setTimeout(240_000);
  await panesProject(page, "Setting");
  await createNote(page, "Quay");
  await clickRow(page, "Harbour");
  await ready(page, 0);
  await setPov(page, 0, "Quay", "setting");
  await clickRow(page, "Cliff");
  await expect(editorOf(page, 0)).toContainText("Cliff text.");
  await setPov(page, 0, "Ines", "setting");
  await clickRow(page, "Tomas", "Shift");
  await shows(page, 1, "Tomas");
  await paneMenu(page, 1, "Setting");
  await shows(page, 1, "Ines");
  await expect(badge(page, 1)).toHaveText("Following setting of Cliff");
  await crumbOf(page, 0).click();
  await clickRow(page, "Harbour");
  await shows(page, 1, "Quay");

  await chrome(page);
  await menu(page, "Quay", "Delete");
  await expect(pane(page, 1).locator(".pane-empty")).toContainText("“Quay” is in the trash.");
  await expect(badge(page, 1)).toHaveText("setting of Harbour: Quay (in the trash)");
  // Another scene and back: still nothing to show of it, and what was shown stays.
  await clickRow(page, "Cliff");
  await shows(page, 1, "Ines");
  await clickRow(page, "Harbour");
  await expect(badge(page, 1)).toHaveText("setting of Harbour: Quay (in the trash)");
  await shows(page, 1, "Ines");

  await page.locator("#binder-trash").click();
  await row(page, "Quay").locator(".brestore").click();
  await shows(page, 1, "Quay");
  await expect(badge(page, 1)).toHaveText("Following setting of Harbour");
  await focused(page, 0);
  await oneEditorPerDocument(page);
});
