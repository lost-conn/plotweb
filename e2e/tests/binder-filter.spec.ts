import { test, expect, Page } from "@playwright/test";
import { createNote, openChapter, openTimeline } from "./helpers";
import { binderBook, drag, menu, moveTo, row, serverSections, setLevels, showSettings, titlesIn, toast, typeTitle } from "./binder-helpers";

/**
 * Phase P, P8d: the manuscript filter and the status list (`docs/phase-p8-scene-card.md`
 * §5, §2.4, decision Q2). Chips by status and POV under the binder's Manuscript header,
 * with the notes filter's states; the header says how much of the manuscript shows; a
 * drag among its rows is refused while it is on, Move to… is not; the timeline follows
 * it. The status list is edited in the manuscript view: a rename shows on every scene, a
 * removed status shows its key.
 */

const BOOK = [
  { title: "Dawn", paragraphs: ["Ines counted the marker stones twice."] },
  { title: "Noon", paragraphs: ["The flats shimmered under a white sky."] },
  { title: "Dusk", paragraphs: ["An alternate ending."] },
  { title: "Night", paragraphs: ["Nobody spoke."] },
];

const cardChip = (page: Page, field: string) => page.locator(`.scene-card .sc-full .sc-chip[data-field=${field}]`);

async function pick(page: Page, field: string, choice: string) {
  await cardChip(page, field).locator(".sc-add").click();
  const picker = page.locator(".sc-picker");
  await expect(picker).toBeVisible();
  await picker.locator(".sc-opt", { hasText: choice }).first().click();
  await expect(picker).toBeHidden();
}

async function date(page: Page, when: string) {
  await cardChip(page, "when").locator(".sc-add").click();
  const input = page.locator(".sc-picker .sc-when input");
  await input.fill(when);
  await input.press("Enter");
  await expect(page.locator(".sc-picker")).toBeHidden();
}

const chip = (page: Page, key: string) => page.locator(`#ms-filter .fchip[data-key="${key}"]`);
const povChip = (page: Page, title: string) => page.locator("#ms-filter-pov .fchip").filter({ hasText: title });

/** The manuscript's sections in the binder, as shown (its own row, always shown, left out). */
async function shown(page: Page): Promise<string[]> {
  const titles = await titlesIn(page, 0);
  expect(titles[0]).toBe("The Salt Road");
  return titles.slice(1);
}

async function book(page: Page): Promise<string> {
  const bookId = await binderBook(page, "The Salt Road", BOOK);
  await createNote(page, "Ines Varga");
  await createNote(page, "Tamsin Holt");
  await openChapter(page, "Dawn");
  await pick(page, "status", "draft");
  await pick(page, "pov", "Ines Varga");
  await date(page, "1206");
  await openChapter(page, "Noon");
  await pick(page, "status", "revised");
  await pick(page, "pov", "Tamsin Holt");
  await date(page, "1208");
  await openChapter(page, "Dusk");
  await pick(page, "status", "draft");
  return bookId;
}

test("filter the manuscript by status and POV, with must, any of and without; the header counts", async ({ page }) => {
  test.setTimeout(240_000);
  await book(page);

  // Closed, nothing filtered: every row, no counts.
  await expect(page.locator("#ms-filter")).toBeHidden();
  await expect(page.locator("#ms-filter-counts")).toHaveCount(0);
  const toggle = page.locator("#ms-filter-toggle");
  await expect(toggle).toHaveAttribute("role", "button");
  await expect(toggle).toHaveAttribute("aria-pressed", "false");
  await toggle.click();
  await expect(toggle).toHaveAttribute("aria-pressed", "true");
  await expect(page.locator("#ms-filter")).toBeVisible();
  // The list's statuses in order, no status; the POVs used, no POV.
  await expect(page.locator("#ms-filter-status .fchip .lbl")).toHaveText(["idea", "draft", "revised", "no status"]);
  await expect(page.locator("#ms-filter-pov .fchip .lbl")).toHaveText(["Ines Varga", "Tamsin Holt", "no POV"]);
  await expect(page.locator("#ms-filter-status-line")).toHaveText("Nothing filtered");

  // Must draft: Dawn and Dusk, and the header says how much shows.
  await chip(page, "status:draft").click();
  await expect(chip(page, "status:draft")).toHaveAttribute("data-state", "must");
  await expect(chip(page, "status:draft")).toHaveAttribute("aria-label", /Status draft: must/);
  await expect.poll(() => shown(page)).toEqual(["Dawn", "Dusk"]);
  await expect(page.locator("#ms-filter-counts")).toHaveText(/^2 of 4 chapters · [\d,]+ of [\d,]+ words$/);
  await expect(page.locator("#ms-filter-status-line")).toContainText("must draft");
  // A dot on the toggle says a filter is on, with the bar closed too.
  await toggle.click();
  await expect(page.locator("#ms-filter")).toBeVisible();
  await expect(toggle).toHaveAttribute("aria-label", /a filter is on/);
  await expect(toggle.locator(".bsec-filter-dot")).toBeAttached();

  // Any of draft or revised.
  await chip(page, "status:draft").click();
  await expect(chip(page, "status:draft")).toHaveAttribute("data-state", "any");
  await chip(page, "status:revised").click();
  await chip(page, "status:revised").click();
  await expect(chip(page, "status:revised")).toHaveAttribute("data-state", "any");
  await expect.poll(() => shown(page)).toEqual(["Dawn", "Noon", "Dusk"]);
  await expect(page.locator("#ms-filter-counts")).toContainText("3 of 4 chapters");

  // ...without Tamsin.
  await povChip(page, "Tamsin Holt").click();
  await povChip(page, "Tamsin Holt").click();
  await povChip(page, "Tamsin Holt").click();
  await expect(povChip(page, "Tamsin Holt")).toHaveAttribute("data-state", "without");
  await expect.poll(() => shown(page)).toEqual(["Dawn", "Dusk"]);

  // Clear, by keyboard.
  await page.locator("#ms-filter-clear").focus();
  await page.keyboard.press("Enter");
  await expect.poll(() => shown(page)).toEqual(["Dawn", "Noon", "Dusk", "Night"]);
  await expect(page.locator("#ms-filter-counts")).toHaveCount(0);

  // By POV: Ines; then no POV (without draft): Night alone.
  await povChip(page, "Ines Varga").click();
  await expect.poll(() => shown(page)).toEqual(["Dawn"]);
  await povChip(page, "Ines Varga").click();
  await povChip(page, "Ines Varga").click();
  await povChip(page, "Ines Varga").click();
  await expect(povChip(page, "Ines Varga")).toHaveAttribute("data-state", "off");
  await chip(page, "pov:-").click();
  await expect.poll(() => shown(page)).toEqual(["Dusk", "Night"]);
  await chip(page, "status:draft").click();
  await chip(page, "status:draft").click();
  await chip(page, "status:draft").click();
  await expect(chip(page, "status:draft")).toHaveAttribute("data-state", "without");
  await expect.poll(() => shown(page)).toEqual(["Night"]);
  await expect(page.locator("#ms-filter-counts")).toContainText("1 of 4 chapters");
  // No status: Night only too.
  await page.locator("#ms-filter-clear").click();
  await chip(page, "status:-").click();
  await expect.poll(() => shown(page)).toEqual(["Night"]);
  // Nothing matches: said so.
  await chip(page, "status:idea").click();
  await expect.poll(() => shown(page)).toEqual([]);
  await expect(page.locator("#ms-filter-empty")).toBeVisible();
  await page.locator("#ms-filter-clear").click();
  await expect.poll(() => shown(page)).toEqual(["Dawn", "Noon", "Dusk", "Night"]);
});

test("while filtered a drag among the rows is refused, Move to… moves, the timeline follows", async ({ page }) => {
  test.setTimeout(240_000);
  const bookId = await book(page);
  await page.locator("#ms-filter-toggle").click();
  await chip(page, "status:draft").click();
  await expect.poll(() => shown(page)).toEqual(["Dawn", "Dusk"]);

  // The timeline draws only the filter's scenes, and counts the rest.
  await openTimeline(page);
  const tick = (title: string) => page.locator(`#timeline-pane .tl-hit-scene[data-title="${title}"]`);
  await expect(tick("Dawn")).toBeAttached();
  await expect(tick("Noon")).toHaveCount(0);
  await expect(page.locator("#tl-head-manuscripts .tl-status")).toHaveText(/^\d+ of \d+ scenes$/);

  // A drag: "after Dawn" is ambiguous with Noon hidden between, so it is refused.
  await drag(page, "Dusk", { title: "Dawn", frac: 0.9 });
  await expect(toast(page)).toContainText("Clear the filter to rearrange");
  expect(await serverSections(page, bookId)).toEqual(["Dawn", "Noon", "Dusk", "Night"]);

  // Move to… places against the whole tree: allowed.
  await moveTo(page, "Dusk", /^Dawn$/);
  await expect.poll(() => serverSections(page, bookId), { timeout: 60_000 }).toEqual(["Dawn", "Dusk", "Noon", "Night"]);
  // Dusk is in Dawn now, and both still match.
  await expect.poll(() => shown(page)).toEqual(["Dawn", "Dusk"]);

  // Cleared, the timeline has every scene again and a drag moves.
  await page.locator("#ms-filter-clear").click();
  await expect(tick("Noon")).toBeAttached();
  await drag(page, "Night", { title: "Noon", frac: 0.1 });
  await expect.poll(() => serverSections(page, bookId), { timeout: 60_000 }).toEqual(["Dawn", "Dusk", "Night", "Noon"]);
});

test("the status list: rename shows on every scene, a removed status shows its key, add one back", async ({ page }) => {
  test.setTimeout(240_000);
  await book(page);
  await row(page, "The Salt Road").locator(".brow").click();
  await showSettings(page);
  const list = page.locator("#status-list");
  await expect(list).toBeVisible();
  const statusRow = (key: string) => list.locator(`.mv-status-row[data-key="${key}"]`);
  await expect(list.locator(".mv-status-row")).toHaveCount(3);
  await expect(statusRow("draft").locator(".mv-status-uses")).toHaveText("2 scenes");

  // Rename draft: every scene that has it says so.
  const name = statusRow("draft").locator("input.mv-status-label");
  await name.fill("Rough");
  await name.press("Enter");
  await expect(statusRow("draft").locator(".mv-status-key")).toHaveText("draft");
  await expect(row(page, "Dawn").locator(".bdot")).toHaveAttribute("title", /Rough/);
  await expect(row(page, "Dusk").locator(".bdot")).toHaveAttribute("title", /Rough/);
  await page.locator("#ms-filter-toggle").click();
  await expect(chip(page, "status:draft").locator(".lbl")).toHaveText("Rough");
  await openChapter(page, "Dusk");
  await expect(cardChip(page, "status").locator(".sc-pill")).toHaveText("Rough");

  // Remove revised: Noon keeps it, shown as its key (dashed, not a list colour), and
  // the editor offers it back; the filter still offers it.
  await row(page, "The Salt Road").locator(".brow").click();
  await statusRow("revised").getByRole("button", { name: "Remove revised" }).click();
  await expect(statusRow("revised")).toHaveCount(0);
  await expect(row(page, "Noon").locator(".bdot")).toHaveClass(/s-unknown/);
  await expect(chip(page, "status:revised")).toBeVisible();
  const strays = page.locator("#status-strays");
  await expect(strays).toContainText("revised");
  await expect(strays).toContainText("1 scene");
  await openChapter(page, "Noon");
  await expect(cardChip(page, "status").locator(".sc-pill")).toHaveText("revised");
  await expect(cardChip(page, "status").locator(".sc-pill")).toHaveClass(/s-unknown/);

  // A new status, and moving it up.
  await row(page, "The Salt Road").locator(".brow").click();
  await page.locator("#status-new").fill("With beta readers");
  await page.locator("#status-new").press("Enter");
  await expect(statusRow("with-beta-readers")).toBeVisible();
  await statusRow("with-beta-readers").getByRole("button", { name: "Move With beta readers up" }).click();
  await expect(list.locator(".mv-status-row")).toHaveCount(3);
  await expect.poll(() => list.locator(".mv-status-row").evaluateAll((rows) => rows.map((r) => r.getAttribute("data-key")))).toEqual([
    "idea",
    "with-beta-readers",
    "draft",
  ]);

  // Add revised back: Noon takes its colour again.
  await strays.getByRole("button", { name: "Add revised back to the list" }).click();
  await expect(statusRow("revised")).toBeVisible();
  await expect(row(page, "Noon").locator(".bdot")).not.toHaveClass(/s-unknown/);
  await expect(page.locator("#status-strays")).toHaveCount(0);

  // It is the project's: after a reload, the same list.
  await page.reload();
  await row(page, "The Salt Road").locator(".brow").click();
  await showSettings(page);
  await expect(page.locator("#status-list .mv-status-row")).toHaveCount(4);
  await expect(page.locator('#status-list .mv-status-row[data-key="draft"] input')).toHaveValue("Rough");

  // An emptied name puts the saved one back.
  const draftName = page.locator('#status-list .mv-status-row[data-key="draft"] input');
  await draftName.fill("");
  await draftName.press("Enter");
  await expect(draftName).toHaveValue("Rough");
  // A name typed and then, straight away, a click on ↓: both land (the row is not
  // rebuilt under the click by the rename that leaving the field makes).
  const ideaName = page.locator('#status-list .mv-status-row[data-key="idea"] input');
  await ideaName.fill("Seed");
  await page.locator('#status-list .mv-status-row[data-key="idea"] button[title="Move down"]').click();
  await expect
    .poll(() => page.locator("#status-list .mv-status-row").evaluateAll((rows) => rows.map((r) => r.getAttribute("data-key"))))
    .toEqual(["with-beta-readers", "idea", "draft", "revised"]);
  await expect(ideaName).toHaveValue("Seed");

  // A new status named like a removed one gets a key of its own: it never takes over
  // the scenes that still hold the old key.
  await page.locator('#status-list .mv-status-row[data-key="revised"]').getByRole("button", { name: "Remove revised" }).click();
  await page.locator("#status-new").fill("Revised");
  await page.locator("#status-new").press("Enter");
  await expect(page.locator('#status-list .mv-status-row[data-key="revised-2"]')).toBeVisible();
  await expect(row(page, "Noon").locator(".bdot")).toHaveClass(/s-unknown/);
  await expect(page.locator("#status-strays")).toContainText("revised");
});

test("a nested book counts its scenes, never the chapters holding them; a match under a collapsed chapter shows", async ({ page }) => {
  test.setTimeout(240_000);
  const bookId = await binderBook(page, "Deep Water", [
    { title: "Dawn", paragraphs: ["The harbour at first light."] },
    { title: "Noon", paragraphs: ["Heat on the stones."] },
  ]);
  await setLevels(page, "Deep Water", "Chapter › Scene");
  for (const [chapter, scene] of [["Dawn", "Gulls"], ["Dawn", "Tide"], ["Noon", "Ember"]]) {
    await menu(page, chapter, "New scene inside");
    await typeTitle(page, scene);
  }
  await expect.poll(() => serverSections(page, bookId), { timeout: 30_000 }).toEqual(["Dawn", "Gulls", "Tide", "Noon", "Ember"]);
  // Two scenes in draft, and the chapter Dawn itself too: a container never counts.
  // Gulls and Dawn have a date, so the timeline has a chapter's tick to not count.
  for (const title of ["Gulls", "Ember", "Dawn"]) {
    await openChapter(page, title);
    await pick(page, "status", "draft");
    if (title !== "Ember") await date(page, "1206");
  }
  // A POV set on a chapter alone offers no chip: it could match nothing.
  await createNote(page, "Mara Quill");
  await openChapter(page, "Noon");
  await pick(page, "pov", "Mara Quill");

  await openTimeline(page);
  // Gulls drawn, Tide and Ember with no date; the chapters' own ticks are not scenes.
  await expect(page.locator("#tl-head-manuscripts .tl-status")).toHaveText("1 scene");
  await expect(page.locator("#tl-rail .tl-held:not(.is-note)")).toHaveCount(2);
  await page.locator("#ms-filter-toggle").click();
  await expect(chip(page, "status:draft")).toBeVisible();
  await expect(povChip(page, "Mara Quill")).toHaveCount(0);
  await chip(page, "status:draft").click();
  // The book's text is in its chapters (the scenes are empty): the total is the
  // manuscript's words, never "0 of 0".
  await expect(page.locator("#ms-filter-counts")).toHaveText(/^2 of 3 scenes · 0 of [1-9][\d,]* words$/);
  // On the timeline only Tide, a scene, is filtered out; Dawn's tick is not counted.
  await expect(page.locator("#tl-head-manuscripts .tl-status")).toHaveText("1 scene");
  await expect(page.locator("#tl-rail .tl-held:not(.is-note)")).toHaveText([/^Ember/]);
  const titles = () => titlesIn(page, 0).then((t) => t.slice(1));
  await expect.poll(titles).toEqual(["Dawn", "Gulls", "Noon", "Ember"]);
  // The chapters are there only as the way to their scenes: drawn faint.
  await expect(page.locator('#binder-manuscript-rows .is-muted .brow-wrap[data-id]')).toHaveCount(2);
  // No status: Tide alone, under Dawn (faint); Noon holds nothing that matches.
  await page.locator("#ms-filter-clear").click();
  await chip(page, "status:-").click();
  await expect(page.locator("#ms-filter-counts")).toContainText("1 of 3 scenes");
  await expect.poll(titles).toEqual(["Dawn", "Tide"]);
  // Without draft: the same; "without" never makes a chapter a match.
  await chip(page, "status:-").click();
  await chip(page, "status:-").click();
  await chip(page, "status:-").click();
  await chip(page, "status:draft").click();
  await chip(page, "status:draft").click();
  await chip(page, "status:draft").click();
  await expect(chip(page, "status:draft")).toHaveAttribute("data-state", "without");
  await expect(page.locator("#ms-filter-counts")).toContainText("1 of 3 scenes");
  await expect.poll(titles).toEqual(["Dawn", "Tide"]);

  // Collapse Dawn: with the filter on, its matching scene still shows (and is counted);
  // the collapse itself is left alone.
  await page.locator("#ms-filter-clear").click();
  await row(page, "Dawn").locator(".btw").click();
  await expect.poll(titles).toEqual(["Dawn", "Noon", "Ember"]);
  await chip(page, "status:draft").click();
  await expect.poll(titles).toEqual(["Dawn", "Gulls", "Noon", "Ember"]);
  await page.locator("#ms-filter-clear").click();
  await expect.poll(titles).toEqual(["Dawn", "Noon", "Ember"]);
});
