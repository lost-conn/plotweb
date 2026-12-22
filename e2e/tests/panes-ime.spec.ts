import { test, expect } from "@playwright/test";
import { serverNotes } from "./helpers";
import {
  clickRow,
  crumbOf,
  editorOf,
  focused,
  pane,
  paneMenu,
  panesProject,
  serverText,
  setPov,
  shows,
  typeIn,
} from "./panes-helpers";

/**
 * Text composed with an input method, with several panes (phase P, P10c;
 * `docs/phase-p10-panes.md` §19). The composition is the browser's own, driven through the
 * DevTools protocol as an input method drives it.
 */

test.use({ viewport: { width: 1440, height: 900 }, actionTimeout: 15_000 });

test("a composition left for another pane stays out of it, and one in a follow pane pins it", async ({ page }) => {
  test.setTimeout(180_000);
  const { bookId, scenes } = await panesProject(page, "Composed");
  await clickRow(page, "Cliff");
  await setPov(page, 0, "Tomas");
  await clickRow(page, "Harbour");
  await setPov(page, 0, "Ines");
  await clickRow(page, "Ford", "Shift");
  await shows(page, 1, "Ford");
  await clickRow(page, "Ines", "Shift");
  await shows(page, 2, "Ines");
  await paneMenu(page, 2, "POV");
  const ime = await page.context().newCDPSession(page);
  const compose = (text: string) => ime.send("Input.imeSetComposition", { text, selectionStart: text.length, selectionEnd: text.length });
  const commit = (text: string) => ime.send("Input.insertText", { text });

  // Composed and committed, pane by pane.
  await typeIn(page, 0, " One.");
  await compose("かき");
  await commit("柿");
  await expect(editorOf(page, 0)).toContainText("One.柿");

  // Half composed, and the author clicks into the other pane and composes there.
  await compose("ちゅう");
  await typeIn(page, 1, " Two.");
  await compose("うみ");
  await commit("海");
  await expect(editorOf(page, 1)).toContainText("Two.海");
  await expect(editorOf(page, 0)).toContainText("One.柿ちゅう");
  await expect(editorOf(page, 1)).not.toContainText("ちゅう");
  await expect(editorOf(page, 0)).not.toContainText("海");

  // The keys belong to the input method while it composes: the panes' own do nothing.
  await compose("なか");
  await page.keyboard.press("Control+Alt+ArrowLeft");
  await focused(page, 1);
  await commit("中");
  await page.keyboard.press("Control+Alt+ArrowLeft");
  await focused(page, 0);
  await page.keyboard.type(" Back.");
  await expect(editorOf(page, 0)).toContainText("Back.");
  await expect(editorOf(page, 1)).toContainText("Two.海中");

  // In the follow pane: what is composed is typing, and stops it following.
  await editorOf(page, 2).locator("[data-pm-editor]").click();
  await compose("て");
  await commit("手");
  await expect(editorOf(page, 2)).toContainText("手");
  await expect(pane(page, 2).locator(".pane-badge.is-follow")).toHaveCount(0);
  await crumbOf(page, 1).click();
  await page.keyboard.press("Escape");

  const ines = (await serverNotes(page, bookId, ["Ines"])).find((n) => n.title === "Ines")!.id as string;
  await expect.poll(() => serverText(page, bookId, "chapters", scenes[0]), { timeout: 30_000 }).toMatch(/One\.柿ちゅう.*Back\./);
  await expect.poll(() => serverText(page, bookId, "chapters", scenes[2]), { timeout: 30_000 }).toContain("Ford text. Two.海中");
  await expect.poll(() => serverText(page, bookId, "notes", ines), { timeout: 30_000 }).toContain("手");
  expect(await serverText(page, bookId, "chapters", scenes[0])).not.toMatch(/海|手|中|なか|Two/);
  expect(await serverText(page, bookId, "chapters", scenes[2])).not.toMatch(/柿|手|ちゅう|One|Back/);
  expect(await serverText(page, bookId, "notes", ines)).not.toMatch(/柿|海|One|Two/);
});
