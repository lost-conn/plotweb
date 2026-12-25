import { test, expect, Page } from "@playwright/test";
import { createNote, serverNotes } from "./helpers";
import { binderBook, chrome, row } from "./binder-helpers";
import { longOutline, secondManuscript } from "./legacy-device";
import { clickRow, pane, paneCount, splitPanes } from "./panes-helpers";

/**
 * The manuscript page: Content (the outline of cards) and Settings, side by side in a pane
 * wide enough for both, two tabs in one that is not (`panes/ms_halves.rs`). The pane's width
 * decides, not the window's; crossing it keeps what is half typed, the keyboard and the
 * place; no card is built again for it.
 */

const BOOK = "The Salt Road";
const view = (page: Page) => page.locator("#manuscript-view");
const tab = (page: Page, name: "Content" | "Settings") => view(page).getByRole("tab", { name });
const content = (page: Page) => view(page).locator('[data-half="content"]');
const settings = (page: Page) => view(page).locator('[data-half="settings"]');
const cards = (page: Page) => page.locator("#manuscript-outline .mv-card");

async function openPage(page: Page, title = BOOK) {
  await clickRow(page, title);
  await expect(view(page).locator(".chapters-pane-header")).toContainText(title);
}

/** A project of 36 scenes in nine chapters and three parts, on its manuscript page. */
async function longBook(page: Page, width = 1600): Promise<string> {
  await page.setViewportSize({ width: 1600, height: 900 });
  await splitPanes(page);
  const bookId = await binderBook(page, BOOK, [{ title: "Prologue", paragraphs: ["The stones were older than the road."] }]);
  await createNote(page, "Ines");
  const ines = (await serverNotes(page, bookId, ["Ines"])).find((n) => n.title === "Ines")!.id as string;
  await longOutline(page, bookId, ines);
  await page.goto(`/project/${bookId}`);
  await expect(row(page, "Landfall")).toBeVisible({ timeout: 30_000 });
  await openPage(page);
  await expect(cards(page)).toHaveCount(37);
  if (width !== 1600) await page.setViewportSize({ width, height: 900 });
  return bookId;
}

/** How many cards the first full chapter puts in its first row. */
const perRow = (page: Page) =>
  page.locator("#manuscript-outline .mv-cards").nth(1).locator(".mv-card").evaluateAll((els) => {
    const top = els[0].getBoundingClientRect().top;
    return els.filter((el) => el.getBoundingClientRect().top === top).length;
  });

/** The title of the first card on show. */
const topCard = (page: Page) =>
  content(page).evaluate((half) => {
    const edge = half.getBoundingClientRect().top + 1;
    const cards = [...half.querySelectorAll(".mv-card")];
    return cards.find((c) => c.getBoundingClientRect().bottom > edge)?.querySelector(".mv-card-title")?.textContent;
  });

const scrollTo = async (page: Page, title: string) => {
  await cards(page).filter({ hasText: title }).evaluate((el) => {
    const half = el.closest("[data-half]")!;
    half.scrollTop += el.getBoundingClientRect().top - half.getBoundingClientRect().top - 4;
  });
  // Read a moment after the scroll.
  await page.waitForTimeout(250);
};

test("wide: the cards beside the settings, which stay in reach however far the cards are scrolled", async ({ page }) => {
  test.setTimeout(120_000);
  await longBook(page, 1920);
  await expect(view(page).getByRole("tablist")).toBeHidden();
  await expect(content(page)).toHaveAttribute("role", "region");
  const header = view(page).locator(".mv-header");
  for (const name of ["Preview", "Import", "Export"]) await expect(header.getByRole("button", { name })).toBeVisible();
  await expect(view(page).locator(".mv-counts")).toContainText("36 scenes");
  // In groups, in this order; the statuses said to be the project's.
  await expect(settings(page).locator(".mv-group-title")).toHaveText([
    "Structure",
    "What readers see",
    "Beta readers",
    "Typography",
    "Spelling",
    "Word goals",
    /^Statuses\s*for the whole project$/,
  ]);

  // More cards a row in more room, none wider than two of the narrowest.
  expect(await perRow(page)).toBe(4);
  const widths = await cards(page).evaluateAll((els) => els.map((el) => el.getBoundingClientRect().width));
  expect(Math.max(...widths)).toBeLessThan(390);

  const beside = async () => {
    const [c, s] = [(await content(page).boundingBox())!, (await settings(page).boundingBox())!];
    expect(s.x).toBeGreaterThanOrEqual(c.x + c.width);
    return s;
  };
  const at = await beside();
  expect(at.width).toBe(376);
  // At the end of the book the header and the settings are still there, and all of them can
  // be reached without moving the cards.
  await cards(page).first().hover();
  await page.mouse.wheel(0, 20_000);
  await expect(cards(page).last()).toBeInViewport();
  await expect(page.locator("#level-stack-input")).toBeInViewport();
  await expect(header).toBeInViewport({ ratio: 1 });
  await page.locator("#level-stack").hover();
  await page.mouse.wheel(0, 20_000);
  await expect(page.locator("#status-new")).toBeInViewport({ ratio: 1 });
  await expect(cards(page).last()).toBeInViewport();

  // Preview from here.
  await header.getByRole("button", { name: "Preview" }).click();
  await expect(page).toHaveURL(/\/preview\//);
});

test("narrow: two tabs, Content first, worked by the keyboard; each keeps its place", async ({ page }) => {
  test.setTimeout(120_000);
  await longBook(page, 1280);
  const strip = view(page).getByRole("tablist", { name: "Manuscript" });
  await expect(strip).toBeVisible();
  await expect(tab(page, "Content")).toHaveAttribute("aria-selected", "true");
  await expect(tab(page, "Content")).toHaveAttribute("tabindex", "0");
  await expect(tab(page, "Settings")).toHaveAttribute("aria-selected", "false");
  await expect(tab(page, "Settings")).toHaveAttribute("tabindex", "-1");
  for (const [name, half] of [["Content", content(page)], ["Settings", settings(page)]] as const) {
    await expect(half).toHaveAttribute("role", "tabpanel");
    await expect(half).toHaveId((await tab(page, name).getAttribute("aria-controls"))!);
  }
  await expect(content(page)).toBeVisible();
  await expect(settings(page)).toBeHidden();

  // Far down the cards the strip is still there.
  await scrollTo(page, "Dawn boat 17");
  expect(await topCard(page)).toContain("Dawn boat 17");
  await expect(strip).toBeInViewport({ ratio: 1 });

  await tab(page, "Content").focus();
  await page.keyboard.press("ArrowRight");
  await expect(tab(page, "Settings")).toBeFocused();
  await expect(tab(page, "Settings")).toHaveAttribute("aria-selected", "true");
  await expect(settings(page)).toBeVisible();
  await expect(content(page)).toBeHidden();
  await expect(page.locator("#level-stack")).toBeInViewport();
  // Round from the last, then Home and End.
  await page.keyboard.press("ArrowRight");
  await expect(tab(page, "Content")).toBeFocused();
  // Content is where it was.
  await expect.poll(() => topCard(page)).toContain("Dawn boat 17");
  await page.keyboard.press("End");
  await expect(tab(page, "Settings")).toBeFocused();
  await page.keyboard.press("Home");
  await expect(tab(page, "Content")).toBeFocused();
  await page.keyboard.press("ArrowLeft");
  await expect(tab(page, "Settings")).toBeFocused();
  // Tab goes on into the half on show.
  await page.keyboard.press("Tab");
  await expect(page.locator("#level-stack-input")).toBeFocused();
  // Pressed with the keyboard in a setting: it leaves with the half.
  await tab(page, "Content").click();
  await expect(tab(page, "Content")).toBeFocused();
  await expect(settings(page)).toBeHidden();
});

test("the chosen tab is remembered while the project is open, and Settings opens Typography", async ({ page }) => {
  test.setTimeout(120_000);
  await page.setViewportSize({ width: 1280, height: 800 });
  await splitPanes(page);
  const bookId = await binderBook(page, BOOK, [{ title: "Dawn", paragraphs: ["Ines counted the stones."] }]);
  await openPage(page);
  await tab(page, "Settings").click();
  await clickRow(page, "Dawn");
  await expect(view(page)).toHaveCount(0);
  await openPage(page);
  await expect(tab(page, "Settings")).toHaveAttribute("aria-selected", "true");
  await expect(settings(page)).toBeVisible();

  await page.locator("#ms-typography-open").click();
  await expect(page.getByRole("heading", { name: "Typography" })).toBeVisible();
  await openPage(page);
  await expect(settings(page)).toBeVisible();

  // Opened anew, Content is first again.
  await page.goto(`/project/${bookId}`);
  await openPage(page);
  await expect(tab(page, "Content")).toHaveAttribute("aria-selected", "true");
  await expect(content(page)).toBeVisible();
});

test("a pane made narrower and wider keeps what is half typed, the keyboard, the place and every card", async ({ page }) => {
  test.setTimeout(180_000);
  await longBook(page, 1920);
  // Each card as built now.
  await cards(page).evaluateAll((els) => els.forEach((el) => ((el as unknown as { built: boolean }).built = true)));
  const kept = () => cards(page).evaluateAll((els) => els.every((el) => (el as unknown as { built?: boolean }).built));

  await scrollTo(page, "Dawn boat 17");
  // Half typed: a level stack and a new status, the keyboard in the second.
  await page.locator("#level-stack-input").fill("Book, Ch");
  await page.locator("#status-new").fill("With be");
  await expect.poll(() => topCard(page)).toContain("Dawn boat 17");

  // Split: the page's pane is half as wide, in the same window. The keyboard stays put.
  const press = (key: string) => page.keyboard.press(key);
  await press("Control+Alt+Shift+ArrowRight");
  await paneCount(page, 2);
  const first = pane(page, 0);
  await expect(first.locator(".mv-tabs")).toBeVisible();
  await expect(cards(page)).toHaveCount(37);
  expect(await kept()).toBe(true);
  await first.getByRole("tab", { name: "Settings" }).click();
  await expect(page.locator("#level-stack-input")).toHaveValue("Book, Ch");
  await expect(page.locator("#status-new")).toHaveValue("With be");
  await first.getByRole("tab", { name: "Content" }).click();
  await expect.poll(() => topCard(page)).toContain("Dawn boat 17");

  // Wide again.
  await pane(page, 1).locator(".ps-close").click();
  await paneCount(page, 1);
  await expect(view(page).locator(".mv-tabs")).toBeHidden();
  await expect.poll(() => topCard(page)).toContain("Dawn boat 17");
  await expect(page.locator("#level-stack-input")).toHaveValue("Book, Ch");
  expect(await kept()).toBe(true);

  // The window narrower with the keyboard in a setting, a status being renamed: its tab is
  // the one in front, and the name is not saved half typed.
  const draft = page.locator('.mv-status-row[data-key="draft"] input');
  await draft.click();
  await draft.fill("Rough draft of");
  await page.setViewportSize({ width: 1200, height: 900 });
  await expect(tab(page, "Settings")).toHaveAttribute("aria-selected", "true");
  await expect(draft).toBeFocused();
  await expect(draft).toBeInViewport({ ratio: 1 });
  await expect(draft).toHaveValue("Rough draft of");
  await page.keyboard.type(" it");
  await page.setViewportSize({ width: 1920, height: 900 });
  await expect(view(page).locator(".mv-tabs")).toBeHidden();
  await expect(draft).toBeFocused();
  await expect(draft).toHaveValue("Rough draft of it");
  await expect(draft).toBeInViewport({ ratio: 1 });
  await expect.poll(() => topCard(page)).toContain("Dawn boat 17");
  expect(await kept()).toBe(true);

  // Left, it is saved.
  await page.locator("#status-new").click();
  await expect(cards(page).first()).toBeVisible();
  await expect(page.locator("#manuscript-outline")).toContainText("Rough draft of it");

  // Wider with the keyboard on a tab: not lost with the strip.
  await page.setViewportSize({ width: 1200, height: 900 });
  await tab(page, "Content").click();
  await expect(tab(page, "Content")).toBeFocused();
  await page.setViewportSize({ width: 1920, height: 900 });
  await expect(view(page).locator(".mv-tabs")).toBeHidden();
  await expect(pane(page, 0)).toBeFocused();
});

test("the filter's counts and its clear link, wide and as tabs", async ({ page }) => {
  test.setTimeout(120_000);
  await longBook(page);
  await page.locator("#ms-filter-toggle").click();
  await page.locator('#ms-filter .fchip[data-key="status:draft"]').click();
  // Every fifth of 36 from the first is a draft: 1, 6, … 36.
  await expect(cards(page)).toHaveCount(8);
  await expect(page.locator("#mv-filtered")).toContainText("Filtered: 8 of 37 sections · 0 of 7 words.");
  await page.setViewportSize({ width: 1280, height: 900 });
  await tab(page, "Settings").click();
  await expect(page.locator("#mv-filtered")).toBeHidden();
  await tab(page, "Content").click();
  await expect(cards(page)).toHaveCount(8);
  await page.locator("#mv-filter-clear").click();
  await expect(cards(page)).toHaveCount(37);
  await expect(page.locator("#mv-filtered")).toHaveCount(0);
});

test("two manuscripts: each its own settings but the statuses", async ({ page }) => {
  test.setTimeout(150_000);
  await page.setViewportSize({ width: 1600, height: 900 });
  await splitPanes(page);
  const bookId = await binderBook(page, BOOK, [{ title: "Dawn", paragraphs: ["Ines counted the stones."] }]);
  await createNote(page, "Ines");
  const ines = (await serverNotes(page, bookId, ["Ines"])).find((n) => n.title === "Ines")!.id as string;
  await secondManuscript(page, bookId, { id: crypto.randomUUID(), title: "Tidewater" }, { id: crypto.randomUUID(), title: "Low water" }, ines);
  await page.goto(`/project/${bookId}`);
  await expect(row(page, "Low water")).toBeVisible({ timeout: 30_000 });

  await openPage(page);
  await page.locator("#level-stack-input").fill("Part, Chapter");
  await page.locator("#level-stack-input").press("Enter");
  await expect(page.locator("#level-stack")).toHaveText("Part › Chapter");
  await page.locator("#status-new").fill("With readers");
  await page.locator("#status-new").press("Enter");
  await expect(page.locator(".mv-status-row")).toHaveCount(4);

  await openPage(page, "Tidewater");
  await expect(page.locator("#level-stack")).toHaveText("Chapter");
  // One level: nothing to say of what readers see, and no heading over nothing.
  await expect(page.locator("#reader-pages")).toHaveCount(0);
  await expect(settings(page).getByRole("heading", { name: "What readers see" })).toHaveCount(0);
  await expect(page.locator(".mv-status-row")).toHaveCount(4);
});

test("a phone: the tabs under the header, a card a row, the settings all in reach", async ({ page }) => {
  test.setTimeout(120_000);
  await longBook(page);
  await page.setViewportSize({ width: 390, height: 844 });
  await expect(tab(page, "Content")).toHaveAttribute("aria-selected", "true");
  expect(await perRow(page)).toBe(1);
  await tab(page, "Settings").click();
  await expect(page.locator("#level-stack-input")).toBeInViewport();
  const last = page.locator('.mv-status-row[data-key="revised"]').getByRole("button", { name: "Remove revised" });
  await last.scrollIntoViewIfNeeded();
  await expect(last).toBeInViewport({ ratio: 1 });
  // Nothing sticks out sideways.
  for (const part of [view(page), settings(page)]) {
    expect(await part.evaluate((el) => el.scrollWidth - el.clientWidth)).toBeLessThanOrEqual(0);
  }
  await expect(tab(page, "Content")).toBeInViewport({ ratio: 1 });
  await tab(page, "Content").click();
  await expect(cards(page).first()).toBeVisible();
});

test("Back returns to the place among the cards", async ({ page }) => {
  test.setTimeout(120_000);
  await longBook(page);
  await scrollTo(page, "Dawn boat 17");
  await cards(page).filter({ hasText: "Dawn boat 17" }).click();
  await expect(view(page)).toHaveCount(0);
  await chrome(page);
  await page.locator(".editor-topbar-left > :first-child").click();
  await expect(cards(page)).toHaveCount(37);
  await expect.poll(() => topCard(page)).toContain("Dawn boat 17");
});
