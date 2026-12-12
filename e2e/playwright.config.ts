import { defineConfig, devices } from "@playwright/test";

/**
 * `npm run test:projects` (every book project-backed, as in production since the P4
 * flip): a project-backed book refuses a REST write from a client that does not say
 * which schema it speaks (426, phase P). The browser always says (`client_id.rs`), but
 * the specs' own REST seeding (`page.request`, `request`) carries no such header. Give
 * those requests the current client's header, and only those: they are made by this
 * Node process, while the pages' requests go through the browser and keep their own
 * header (device id, and the schema test hook). A request that sets the header itself
 * keeps it.
 */
if (process.env.PLOTWEB_E2E_PROJECTS) {
  const harness = `schema=${clientSchema()}; version=e2e; platform=test; device=e2e-harness`;
  // The module object itself (an `import * as` would patch a copy).
  // eslint-disable-next-line @typescript-eslint/no-require-imports
  const http = require("http");
  const request = http.request;
  http.request = function (this: unknown, ...args: unknown[]) {
    const req = request.apply(this, args);
    if (!req.getHeader("x-plotweb-client")) req.setHeader("x-plotweb-client", harness);
    return req;
  };
}

/**
 * The current client schema, read from the one place it is defined
 * (`plotweb_common::client::CLIENT_SCHEMA`), so the harness never falls behind a bump.
 */
function clientSchema(): number {
  // eslint-disable-next-line @typescript-eslint/no-require-imports
  const fs = require("fs");
  // eslint-disable-next-line @typescript-eslint/no-require-imports
  const path = require("path");
  const source = fs.readFileSync(
    path.join(__dirname, "..", "crates", "plotweb-common", "src", "client.rs"),
    "utf8",
  );
  const found = /pub const CLIENT_SCHEMA: u32 = (\d+);/.exec(source);
  if (!found) throw new Error("CLIENT_SCHEMA not found in plotweb-common/src/client.rs");
  return Number(found[1]);
}

/**
 * PlotWeb e2e config.
 *
 * Playwright owns the server lifecycle via `webServer`: it runs the launch
 * script (which builds + serves the real Axum server over a throwaway data dir),
 * waits for :3000, runs the specs, then tears it down. Set `E2E_REUSE_SERVER=1`
 * to reuse a server you started yourself.
 */
export default defineConfig({
  testDir: "./tests",
  fullyParallel: false,
  workers: 1,
  forbidOnly: !!process.env.CI,
  retries: process.env.CI ? 1 : 0,
  reporter: [["list"], ["html", { open: "never" }]],
  timeout: 30_000,
  expect: { timeout: 10_000 },

  use: {
    baseURL: "http://localhost:3000",
    trace: "on-first-retry",
    screenshot: "only-on-failure",
  },

  projects: [
    { name: "chromium", use: { ...devices["Desktop Chrome"] } },
  ],

  webServer: {
    command: "bash scripts/run-test-server.sh",
    url: "http://localhost:3000/health",
    reuseExistingServer: !!process.env.E2E_REUSE_SERVER,
    timeout: 180_000,
    stdout: "pipe",
    stderr: "pipe",
  },
});
