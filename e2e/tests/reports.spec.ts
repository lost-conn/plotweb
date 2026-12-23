import { test, expect, Browser, Page } from "@playwright/test";
import { login, logout, registerNewUser, uniqueUser } from "./helpers";
import { GIT, inboxAccounts } from "./switches";

/**
 * Send feedback (`/reports`): a problem or an idea for whoever runs PlotWeb, its status and
 * reply, and the inbox (`/reports/inbox`) of the accounts the server names
 * (`plotweb-web/src/pages/reports.rs`). Not beta readers' feedback (feedback.spec.ts).
 */

test.skip(GIT, "on the ordinary server: run `npm test`");
test.afterEach(() => inboxAccounts());

/** Set to a directory to keep pictures of the pages. */
const SHOTS = process.env.PLOTWEB_E2E_SHOTS;
async function shot(page: Page, name: string) {
  if (SHOTS) await page.screenshot({ path: `${SHOTS}/${name}.png` });
}

const box = (page: Page) => page.getByLabel("In your own words");
const mine = (page: Page) => page.locator("#my-reports .report-row");
const inbox = (page: Page) => page.locator("#inbox-reports .report-row");

async function openReports(page: Page) {
  await page.locator(".dash-topbar-right .dash-report").click();
  await expect(page).toHaveURL(/\/reports$/);
}

async function sendReport(page: Page, kind: "A problem" | "An idea", text: string) {
  await page.getByRole("button", { name: kind }).click();
  await box(page).fill(text);
  await page.getByRole("button", { name: "Send", exact: true }).click();
  await expect(page.getByText("Sent. Thank you.")).toBeVisible();
  await expect(box(page)).toHaveValue("");
}

/** An inbox account in a browser of its own, on its dashboard. */
async function ownerPage(browser: Browser, baseURL: string): Promise<Page> {
  const page = await (await browser.newContext({ baseURL })).newPage();
  await registerNewUser(page, uniqueUser("owner"));
  const me = await (await page.request.get("/api/auth/me")).json();
  inboxAccounts(me.id);
  await page.reload();
  return page;
}

test("a report is sent, answered in the inbox, and its sender sees the status and the reply", async ({
  page,
  browser,
  baseURL,
}) => {
  const alice = await registerNewUser(page, uniqueUser("alice"));
  await expect(page.locator(".dash-report-dot")).toHaveCount(0);
  await openReports(page);
  await expect(page.getByText("Nothing yet.")).toBeVisible();
  await expect(page.getByText("PlotWeb's version")).toBeVisible();
  await page.getByRole("button", { name: "Send", exact: true }).click();
  await expect(page.getByRole("alert")).toHaveText("Write something first.");

  const text = 'The fog <img src=x onerror="window.pwned=1"> stays\nafter I close the project.';
  await sendReport(page, "A problem", text);
  await expect(mine(page)).toHaveCount(1);
  await expect(mine(page).locator(".report-text")).toHaveText(text);
  await expect(mine(page)).toContainText("New");
  await sendReport(page, "An idea", "A darker cover for sad books");
  await expect(mine(page)).toHaveCount(2);
  // No inbox for her: no way in, and nothing behind its address.
  await expect(page.getByRole("button", { name: /Open the inbox/ })).toHaveCount(0);
  await page.goto("/reports/inbox");
  await expect(page.getByText("There is nothing here.")).toBeVisible();
  await expect(page.getByText("Problems and ideas")).toHaveCount(0);

  const owner = await ownerPage(browser, baseURL!);
  await expect(owner.getByRole("button", { name: /Send feedback \(\d+ new in the inbox\)/ })).toBeVisible();
  await openReports(owner);
  await owner.getByRole("button", { name: /Open the inbox \(\d+ new\)/ }).click();
  const row = inbox(owner).filter({ hasText: alice.username }).filter({ hasText: "The fog" });
  await expect(row).toHaveCount(1);
  await owner.getByRole("group", { name: "Filter by kind" }).getByRole("button", { name: "Ideas" }).click();
  await expect(row).toHaveCount(0);
  await expect(inbox(owner).filter({ hasText: "A darker cover" })).toHaveCount(1);
  await owner.getByRole("group", { name: "Filter by kind" }).getByRole("button", { name: "Problems" }).click();

  // By keyboard: open it, set its status, and the button pressed keeps the focus.
  await row.locator(".report-open").focus();
  await owner.keyboard.press("Enter");
  await expect(row.locator(".report-open")).toHaveAttribute("aria-expanded", "true");
  await expect(row.locator(".report-text")).toHaveText(text);
  await expect(row).toContainText("Web browser");
  const planned = row.getByRole("group", { name: "Status" }).getByRole("button", { name: "Planned" });
  await planned.focus();
  await owner.keyboard.press("Enter");
  await expect(planned).toHaveAttribute("aria-pressed", "true");
  await expect(planned).toBeFocused();
  await row.getByLabel("Reply").fill("Found it. <b>Fixed</b> in the next version.");
  await row.getByRole("button", { name: "Save reply" }).click();
  await expect(row.getByText("Saved. The sender sees it.")).toBeVisible();
  await expect(row).toContainText("Answered");
  await shot(owner, "inbox");
  await owner.getByRole("group", { name: "Filter by status" }).getByRole("button", { name: "New" }).click();
  await expect(row).toHaveCount(0);

  // The sender's dashboard marks it, until it has been read.
  await page.goto("/");
  await expect(page.locator(".dash-report-dot")).toBeVisible();
  await page.getByRole("button", { name: "Send feedback (something you sent has an update)" }).click();
  const told = mine(page).filter({ hasText: "The fog" });
  await expect(told.locator(".report-status")).toHaveText("Planned");
  await expect(told.locator(".report-changed")).toHaveText("Updated");
  await expect(told.locator(".report-reply")).toContainText("Found it. <b>Fixed</b> in the next version.");
  await shot(page, "own-list");
  await page.getByRole("button", { name: "Library", exact: true }).click();
  await expect(page.getByRole("button", { name: "Send feedback", exact: true })).toBeVisible();
  await expect(page.locator(".dash-report-dot")).toHaveCount(0);
  expect(await page.evaluate(() => (window as unknown as { pwned?: number }).pwned)).toBeUndefined();
  await owner.context().close();
});

test("what is typed survives a failed send and leaving the page, but not a change of account", async ({ page }) => {
  await registerNewUser(page);
  await openReports(page);
  await page.getByRole("button", { name: "An idea" }).click();
  await box(page).fill("Let me fold chapters");
  await page.route("**/api/reports", (route) => route.abort());
  await page.getByRole("button", { name: "Send", exact: true }).click();
  await expect(page.getByRole("alert")).toContainText("could not be reached");
  await expect(box(page)).toHaveValue("Let me fold chapters");
  await shot(page, "form-failed");
  await page.unroute("**/api/reports");

  await page.getByRole("button", { name: "Library", exact: true }).click();
  await openReports(page);
  await expect(box(page)).toHaveValue("Let me fold chapters");
  await expect(page.getByRole("button", { name: "An idea" })).toHaveAttribute("aria-pressed", "true");
  await page.getByRole("button", { name: "Send", exact: true }).click();
  await expect(mine(page)).toHaveCount(1);
  await box(page).fill("Half a thought");

  // Someone else signs in on this tab, without a page load.
  await page.getByRole("button", { name: "Library", exact: true }).click();
  await page.locator(".dash-topbar-right .dash-logout").click();
  await expect(page).toHaveURL(/\/login/);
  await page.getByRole("button", { name: "Don't have an account? Register" }).click();
  const bob = uniqueUser("bob");
  await page.locator("input[placeholder='Choose a username']").fill(bob);
  await page.locator("input[placeholder='your@email.com']").fill(`${bob}@example.com`);
  await page.locator("input[placeholder='Choose a password']").fill("password123");
  await page.locator("input[placeholder='Repeat your password']").fill("password123");
  await page.getByRole("button", { name: "Create account" }).click();
  await openReports(page);
  await expect(page.getByText("Nothing yet.")).toBeVisible();
  await expect(box(page)).toHaveValue("");
  await expect(page.locator("body")).not.toContainText("fold chapters");
});

test("on a phone, from the dashboard and from Settings", async ({ page, browser, baseURL }) => {
  await page.setViewportSize({ width: 375, height: 812 });
  const alice = await registerNewUser(page, uniqueUser("alice"));
  await page.locator(".dash-topbar-right .dash-settings").click();
  await page.locator("#settings-reports").getByRole("button", { name: "Send feedback" }).click();
  await shot(page, "form-phone");
  const long = `Phone ${"w".repeat(120)}`;
  await sendReport(page, "A problem", long);
  await expect(mine(page)).toHaveCount(1);

  const owner = await ownerPage(browser, baseURL!);
  await owner.setViewportSize({ width: 375, height: 812 });
  await openReports(owner);
  await owner.getByRole("button", { name: /Open the inbox/ }).click();
  const row = inbox(owner).filter({ hasText: alice.username });
  await row.locator(".report-open").click();
  await row.getByRole("button", { name: "Done" }).click();
  await expect(row.locator(".report-status")).toHaveText("Done");
  await shot(owner, "inbox-phone");

  await page.reload();
  await expect(mine(page).locator(".report-status")).toHaveText("Done");
  await shot(page, "own-list-phone");
  // Nothing is wider than the screen.
  for (const p of [page, owner]) {
    const wide = await p.evaluate(() => {
      const body = document.querySelector(".settings-body")!;
      return body.scrollWidth - body.clientWidth;
    });
    expect(wide).toBeLessThanOrEqual(0);
  }
  await owner.context().close();
  await logout(page);
  await login(page, alice.username, alice.password);
  await expect(page.locator(".dash-report")).toBeVisible();
});
