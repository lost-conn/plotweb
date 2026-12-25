import { test, expect, Locator, Page } from "@playwright/test";
import { binderBook, menu, row, toast } from "./binder-helpers";
import { openChapter, openNote, openSheet, serverNotes } from "./helpers";
import { crumbOf, onePane, pane, paneCount, splitPanes } from "./panes-helpers";

/**
 * Connections: one note with what it is joined to round it, the project's loose ends, and
 * the whole project as a map (`design/08-graph-mockup.html`). Who is joined to whom and
 * where everything goes is unit-tested (`connections_tests.rs`,
 * `connections_layout_tests.rs`); here is what a press, a key and a width do.
 */

const YEAR = 31_536_000;
const BOOK = [
  { title: "Dawn", paragraphs: ["Ines counted the marker stones twice."] },
  { title: "Noon", paragraphs: ["The flats shimmered."] },
  { title: "Dusk", paragraphs: ["An alternate ending."] },
];

const panics = new Map<Page, string[]>();
test.beforeEach(({ page }) => {
  const seen: string[] = [];
  panics.set(page, seen);
  page.on("console", (m) => m.text().includes("panicked") && seen.push(m.text().split("\n")[0]));
});
test.afterEach(({ page }) => {
  expect(panics.get(page), "the app must not panic").toEqual([]);
});

const cn = (page: Page) => page.locator("#connections-pane");
const middle = (page: Page) => cn(page).locator("#cn-middle .cn-me-t");
/** The button of a name: in the fan, the lists or on the map, whichever is drawn. */
const name = (page: Page, title: string): Locator =>
  cn(page).locator(`.cn-n[aria-label^="${title},"], .cn-dot[aria-label^="${title},"]`);
const mode = (page: Page, title: string) => cn(page).locator("#cn-modes button", { hasText: title });
const chip = (page: Page, field: string) => page.locator(`.scene-card .sc-full .sc-chip[data-field=${field}]`);

async function pick(page: Page, field: string, choice: string) {
  await chip(page, field).locator(".sc-add").click();
  const picker = page.locator(".sc-picker");
  await picker.locator(".sc-opt", { hasText: choice }).first().click();
  await expect(picker).toBeHidden();
  await expect(chip(page, field).filter({ hasText: choice })).toBeVisible();
}

/**
 * Ines and Tamsin share two scenes and the flood; Ines and the quay one scene (Dusk, which
 * they share too, is excluded); Tide tables mentions Ines; Aldo and a note on his debts are joined to Tamsin only; the
 * flood names Mother Quill, who has no note; the hermit is alone.
 */
async function seed(page: Page): Promise<string> {
  const bookId = await binderBook(page, "Tidewater", BOOK);
  const notes: Array<[string, Record<string, unknown>, string?]> = [
    ["Ines", { is_entity: true, color: "teal" }],
    ["Tamsin", { is_entity: true, color: "violet" }],
    ["Quay", { is_entity: true, color: "blue" }],
    ["Aldo", { is_entity: true, color: "pink" }, "Asks after @Tamsin."],
    ["Hermit", { is_entity: true, color: "gray" }],
    ["Flood", { span: { start: { tick: 3 * YEAR, precision: 0 } } }, "The water took $Ines, $Tamsin and $Mother-Quill."],
    ["Tide tables", {}, "Kept by @Ines."],
    ["Debts", {}, "What $Aldo owes $Tamsin."],
  ];
  for (const [title, facets, text] of notes) {
    const made = await page.request.post(`/api/books/${bookId}/notes`, { data: { title } });
    expect(made.ok(), `create ${title}`).toBeTruthy();
    const { id } = await made.json();
    const content =
      text && JSON.stringify({ type: "doc", content: [{ type: "paragraph", content: [{ type: "text", text }] }] });
    const put = await page.request.put(`/api/books/${bookId}/notes/${id}`, { data: { ...facets, ...(content && { content }) } });
    expect(put.ok(), `write ${title}: ${put.status()}`).toBeTruthy();
  }
  await page.goto(`/project/${bookId}`);
  await expect(row(page, "Debts")).toBeVisible({ timeout: 30_000 });
  await openChapter(page, "Dawn");
  await pick(page, "pov", "Ines");
  await pick(page, "cast", "Tamsin");
  await openChapter(page, "Noon");
  await pick(page, "pov", "Tamsin");
  await pick(page, "setting", "Quay");
  await pick(page, "cast", "Ines");
  await openChapter(page, "Dusk");
  await pick(page, "pov", "Ines");
  await pick(page, "setting", "Quay");
  await menu(page, "Dusk", "Exclude");
  return bookId;
}

async function open(page: Page) {
  await openSheet(page);
  await page.locator("#tool-connections").click();
  await expect(cn(page)).toBeVisible();
}

const paths = (page: Page) =>
  cn(page).evaluate((el) =>
    [...el.querySelectorAll("svg.cn-edges path")]
      .filter((p) => p.getAttribute("d"))
      .map((p) => p.getAttribute("class")!.trim()),
  );

test("walk the notes, see what joins two, open a scene and come back", async ({ page }) => {
  test.setTimeout(240_000);
  await onePane(page);
  await seed(page);
  await openNote(page, "Ines");
  await open(page);

  // The note that was open is in the middle; what joins it is said, not drawn as dots.
  await expect(middle(page)).toHaveText("Ines");
  await expect(cn(page).locator(".cn-h")).toHaveText([/Entities\s*2/, /No note yet\s*1/, /Events\s*1/, /Other notes\s*1/]);
  await expect(name(page, "Tamsin")).toHaveAttribute("aria-label", /2 scenes, 1 event with Ines/);
  await expect(name(page, "Quay").locator(".cn-m")).toHaveText("1 scene");
  await expect(name(page, "Aldo")).toHaveCount(0);
  await expect(cn(page).locator(".cn-dt-p").first()).toHaveText("Joined to 5, on 2 scene cards.");
  expect((await paths(page)).sort()).toEqual(["cn-mn", "cn-rf", "cn-t1", "cn-t2"]);

  // One press: what joins them, the rest set back.
  await name(page, "Tamsin").click();
  await expect(name(page, "Tamsin")).toHaveAttribute("aria-pressed", "true");
  await expect(cn(page).locator(".cn-dt-h")).toHaveText("Ines and Tamsin");
  await expect(cn(page).locator(".cn-dt-s")).toHaveText(["2 scenes together", "1 event together"]);
  await expect(cn(page).locator("[data-scene]")).toHaveText(["Dawn", "Noon"]);
  await expect(cn(page).locator(".cn-row.is-away")).toHaveCount(1); // Tide tables
  // An excluded scene is said, and does not count.
  await name(page, "Quay").click();
  await expect(cn(page).locator(".cn-dt-s")).toHaveText(["1 scene together"]);
  await expect(cn(page).locator("[data-scene]")).toHaveText(["Noon", /Dusk · excluded/i]);

  // A scene opens, and Back finds the page as it was left.
  await cn(page).locator("[data-scene]", { hasText: "Noon" }).click();
  await expect(page.locator(".editor-title-input input")).toHaveValue("Noon");
  await expect(cn(page)).toBeHidden();
  await page.locator(".editor-topbar-left button").first().click();
  await expect(cn(page)).toBeVisible();
  await expect(cn(page).locator(".cn-dt-h")).toHaveText("Ines and Quay");
  await expect(cn(page).locator("[data-scene]", { hasText: "Noon" })).toBeFocused();

  // What Tamsin is joined to that Ines is not, unfolded under her.
  const more = cn(page).locator(".cn-more", { hasText: "+2" });
  await more.click();
  await expect(cn(page).locator(".cn-row.is-under .cn-t")).toHaveText(["Aldo", "Debts"]);

  // The second press moves; Back returns.
  await name(page, "Tamsin").click();
  await name(page, "Tamsin").click();
  await expect(middle(page)).toHaveText("Tamsin");
  await expect(name(page, "Ines")).toBeFocused();
  await name(page, "Aldo").click();
  await cn(page).getByRole("button", { name: "Put in the middle" }).click();
  await expect(middle(page)).toHaveText("Aldo");
  await cn(page).locator("#cn-back").click();
  await expect(middle(page)).toHaveText("Tamsin");
  await expect(name(page, "Aldo")).toHaveAttribute("aria-pressed", "true");
  await cn(page).locator("#cn-back").click();
  await expect(middle(page)).toHaveText("Ines");
  await expect(cn(page).locator("#cn-back")).toBeDisabled();

  // Open the note itself, and Back.
  await name(page, "Flood").click();
  await cn(page).getByRole("button", { name: "Open note" }).click();
  await expect(page.locator(".note-editor-topbar-left")).toContainText("Flood");
  await page.locator(".note-editor-topbar-left button").first().click();
  await expect(cn(page)).toBeVisible();
  await expect(cn(page).locator(".cn-dt-h")).toHaveText("Ines and Flood");

  // The middle note is kept on this device.
  await page.reload();
  await expect(row(page, "Debts")).toBeVisible({ timeout: 30_000 });
  await open(page);
  await expect(middle(page)).toHaveText("Ines");
});

test("search, the keyboard, the filter and the loose ends", async ({ page }) => {
  test.setTimeout(240_000);
  await onePane(page);
  const bookId = await seed(page);
  await openNote(page, "Ines");
  await open(page);

  const go = cn(page).locator("#cn-go");
  await go.fill("ta");
  await expect(cn(page).locator(".cn-res button")).toHaveText(["Tamsin", "Tide tables"]);
  await go.press("ArrowDown");
  await expect(cn(page).locator(".cn-res button").first()).toBeFocused();
  await page.keyboard.press("Escape");
  await expect(cn(page).locator(".cn-res")).toHaveCount(0);
  await expect(go).toBeFocused();
  await go.fill("tams");
  await go.press("Enter");
  await expect(middle(page)).toHaveText("Tamsin");
  await expect(name(page, "Ines")).toBeFocused();

  // Up and down a side, across to the other; Enter twice moves; Backspace returns.
  await page.keyboard.press("ArrowDown");
  await expect(name(page, "Quay")).toBeFocused();
  await page.keyboard.press("ArrowRight");
  await expect(name(page, "Flood")).toBeFocused();
  await page.keyboard.press("Home");
  await page.keyboard.press("ArrowLeft");
  await page.keyboard.press("Home");
  await expect(name(page, "Ines")).toBeFocused();
  await page.keyboard.press("Enter");
  await expect(cn(page).locator(".cn-dt-h")).toHaveText("Tamsin and Ines");
  await page.keyboard.press("Escape");
  await expect(cn(page).locator(".cn-dt-h")).toHaveCount(0);
  await page.keyboard.press("+");
  await expect(cn(page).locator(".cn-row.is-under .cn-t")).toHaveText(["Tide tables"]);
  await page.keyboard.press("Enter");
  await page.keyboard.press("Enter");
  await expect(middle(page)).toHaveText("Ines");
  await expect(name(page, "Tamsin")).toBeFocused();
  await page.keyboard.press("Backspace");
  await expect(middle(page)).toHaveText("Tamsin");
  await expect(name(page, "Ines")).toBeFocused();
  // One stop for the Tab key among the names.
  await expect(cn(page).locator(".cn-col [tabindex='0']")).toHaveCount(1);
  await page.keyboard.press("o");
  await expect(page.locator(".note-editor-topbar-left:visible")).toContainText("Ines");
  await page.locator(".note-editor-topbar-left button").first().click();
  await expect(name(page, "Ines")).toBeFocused();

  // The filter is the notes' own, shared with the binder.
  await page.keyboard.press("Escape");
  await cn(page).locator("#cn-filter").click();
  const entity = cn(page).locator("#cn-filter-menu .fchip", { hasText: /entit/i }).first();
  await entity.click();
  await expect(cn(page).locator("#cn-filter")).toHaveText("Filter · 1");
  await expect(name(page, "Flood")).toHaveCount(0);
  await expect(name(page, "Ines")).toBeVisible();
  await expect(cn(page).locator(".cn-dt-p").filter({ hasText: "hidden by the filter" })).toHaveText("3 hidden by the filter.");
  await cn(page).locator("#cn-filter-clear").click();
  await page.keyboard.press("Escape");
  await expect(cn(page).locator("#cn-filter-menu")).toHaveCount(0);
  await expect(cn(page).locator("#cn-filter")).toBeFocused();
  await expect(name(page, "Flood")).toBeVisible();

  // Loose ends: a name with no note is made there, and is joined as it was named.
  await expect(mode(page, "Loose ends")).toHaveText("Loose ends 3");
  await mode(page, "Loose ends").click();
  await expect(cn(page).locator("#cn-nameless .cn-n")).toHaveText([/Mother Quill\s*in 1 note/]);
  await expect(cn(page).locator("#cn-alone .cn-t")).toHaveText(["Hermit"]);
  await expect(cn(page).locator("#cn-unseen .cn-t")).toHaveText(["Aldo"]);
  await name(page, "Mother Quill").click();
  await expect(middle(page)).toHaveText("Mother Quill");
  await expect(cn(page).locator("#cn-middle .cn-me-k")).toHaveText("no note yet");
  await cn(page).getByRole("button", { name: "Create note" }).click();
  await expect(toast(page)).toContainText("Mother Quill");
  await expect(cn(page).locator("#cn-middle .cn-me-k")).toHaveText("note");
  await expect(middle(page)).toHaveText("Mother Quill");
  await expect(name(page, "Flood")).toBeVisible();
  await expect(row(page, "Mother Quill")).toBeVisible();
  await expect(cn(page).getByRole("button", { name: "Open note" })).toBeFocused();
  await expect(mode(page, "Loose ends")).toHaveText("Loose ends 2");
  expect((await serverNotes(page, bookId, ["Mother Quill"])).filter((n) => n.title === "Mother Quill")).toHaveLength(1);
});

test("the map: a press selects, a second goes there, and it stays put", async ({ page }) => {
  test.setTimeout(240_000);
  await onePane(page);
  const bookId = await seed(page);
  await openNote(page, "Ines");
  await open(page);
  await mode(page, "Map").click();
  const map = cn(page).locator(".cn-map");
  // The eight notes; a name with no note has no place on it.
  await expect(map.locator(".cn-dot")).toHaveCount(8);
  await expect(map.locator(".cn-dot.is-middle")).toHaveAttribute("aria-label", /^Ines,/);
  // From the note in the middle: a wider map moves all of them alike.
  const places = () =>
    map.locator(".cn-dot").evaluateAll((dots) => {
      const at = (d: Element) => [parseFloat((d as HTMLElement).style.left), parseFloat((d as HTMLElement).style.top)];
      const from = at(dots.find((d) => d.classList.contains("is-middle"))!);
      return Object.fromEntries(
        dots.map((d) => [d.getAttribute("aria-label")!.split(",")[0], at(d).map((v, i) => Math.round(v - from[i]))]),
      );
    });
  const before = await places();

  // Pointing at one shows who it is joined to.
  await name(page, "Aldo").hover();
  await expect(name(page, "Aldo")).toHaveClass(/is-on/);
  await expect(name(page, "Tamsin")).not.toHaveClass(/is-away/);
  await expect(name(page, "Hermit")).toHaveClass(/is-away/);
  await name(page, "Tamsin").click();
  await expect(cn(page).locator("#cn-panel .cn-dt-h")).toHaveText("Ines and Tamsin");
  await expect(cn(page).locator("#cn-panel [data-scene]")).toHaveText(["Dawn", "Noon"]);
  await name(page, "Hermit").click();
  await expect(cn(page).locator("#cn-panel .cn-dt-p").first()).toContainText("Nothing is joined");

  // The arrows go from dot to dot.
  await page.keyboard.press("Home");
  const walked = new Set<string>();
  for (const key of ["ArrowRight", "ArrowDown", "ArrowLeft", "ArrowUp"]) {
    await page.keyboard.press(key);
    walked.add((await page.evaluate(() => document.activeElement?.getAttribute("aria-label"))) ?? "");
  }
  expect(walked.size).toBeGreaterThan(1);
  expect([...walked].every(Boolean)).toBe(true);

  // One more note is one more dot: no other has moved.
  const made = await page.request.post(`/api/books/${bookId}/notes`, { data: { title: "Newcomer" } });
  expect(made.ok()).toBeTruthy();
  await page.reload();
  await expect(row(page, "Newcomer")).toBeVisible({ timeout: 30_000 });
  await open(page);
  // It always opens on one note.
  await expect(middle(page)).toHaveText("Ines");
  await mode(page, "Map").click();
  await expect(map.locator(".cn-dot")).toHaveCount(9);
  const after = await places();
  delete after.Newcomer;
  expect(after).toEqual(before);

  await name(page, "Tamsin").click();
  await name(page, "Tamsin").click();
  await expect(middle(page)).toHaveText("Tamsin");
  await expect(mode(page, "One note")).toHaveAttribute("aria-pressed", "true");
});

test("beside a scene: opening leaves the page where it is, and the form is the pane's", async ({ page }) => {
  test.setTimeout(240_000);
  await page.setViewportSize({ width: 1700, height: 900 });
  await splitPanes(page);
  await seed(page);
  await open(page);
  await cn(page).locator("#cn-go").fill("Ines");
  await cn(page).locator("#cn-go").press("Enter");
  await expect(cn(page)).toHaveClass(/is-wide/);
  await name(page, "Tamsin").click();
  await cn(page).locator("[data-scene]", { hasText: "Dawn" }).click();
  await paneCount(page, 2);
  await expect(pane(page, 0).locator("#connections-pane")).toBeVisible();
  await expect(pane(page, 1).locator(".editor-title-input input")).toHaveValue("Dawn");
  // The page is narrower, the window is not.
  await expect(cn(page)).toHaveClass(/is-side/);
  await expect(cn(page).locator(".cn-col.is-left .cn-row")).toHaveCount(0);
  await expect(cn(page).locator(".cn-dt-h")).toHaveText("Ines and Tamsin");
  // Every line ends at its name.
  expect((await paths(page)).length).toBeGreaterThan(2);

  await name(page, "Tamsin").click();
  await expect(middle(page)).toHaveText("Tamsin");
  await cn(page).getByRole("button", { name: "Open note" }).click();
  await expect(cn(page)).toBeVisible();
  await expect(crumbOf(page, 1)).toHaveText("Tamsin");
  // Pressed again, the button finds the page there is.
  await page.getByRole("button", { name: "Connections", exact: true }).filter({ visible: true }).first().click();
  await paneCount(page, 3);
  await expect(page.locator("#connections-pane:visible")).toHaveCount(1);
  await expect(middle(page)).toHaveText("Tamsin");
});

test.describe("phone", () => {
  test.use({ hasTouch: true });

  test("a list, with what joins two under the name pressed", async ({ page }) => {
    test.setTimeout(240_000);
    await onePane(page);
    await seed(page);
    await openNote(page, "Ines");
    await page.setViewportSize({ width: 390, height: 800 });
    await open(page);
    await expect(cn(page)).toHaveClass(/is-list/);
    await expect(middle(page)).toHaveText("Ines");
    await expect(cn(page).locator("svg.cn-edges")).toHaveCount(0);
    await expect(mode(page, "Map")).toHaveCount(0);
    const wide = await cn(page).evaluate((el) => {
      const s = el.querySelector(".cn-scroll")!;
      return [s.scrollWidth - s.clientWidth, document.documentElement.scrollWidth - innerWidth];
    });
    expect(Math.max(...wide)).toBeLessThanOrEqual(0);
    const box = (await name(page, "Tamsin").boundingBox())!;
    expect(box.height).toBeGreaterThanOrEqual(40);

    await name(page, "Tamsin").tap();
    const detail = cn(page).locator(".cn-in");
    await expect(detail.locator(".cn-dt-h")).toHaveText("Ines and Tamsin");
    expect((await detail.boundingBox())!.y).toBeGreaterThanOrEqual(box.y + box.height - 2);
    await detail.getByRole("button", { name: "Put in the middle" }).tap();
    await expect(middle(page)).toHaveText("Tamsin");
    await name(page, "Ines").tap();
    await detail.locator("[data-scene]", { hasText: "Dawn" }).tap();
    await expect(page.locator(".editor-title-input input")).toHaveValue("Dawn");
    await page.locator(".editor-topbar-left button").first().click();
    await expect(detail.locator(".cn-dt-h")).toHaveText("Tamsin and Ines");
    await mode(page, "Loose ends").tap();
    await expect(cn(page).locator("#cn-nameless .cn-t")).toHaveText(["Mother Quill"]);
  });
});
