import { defineConfig } from "@playwright/test";
import base from "../playwright.config";

/**
 * P10a's typing-latency harness (`npm run test:perf`), apart from the suite: it is slow
 * (minutes per run) and its numbers depend on the machine, so it is never part of
 * `npm test`. The server serves a release build with the harness compiled in
 * (`PLOTWEB_E2E_PERF=1`, `--features perf-harness`, `plotweb-web/dist-perf/`).
 * How to run it and what it reports: `docs/phase-p10-panes.md`, "P10a results".
 */
export default defineConfig({
  ...base,
  testDir: ".",
  testMatch: /.*\.perf\.ts/,
  timeout: 4 * 60 * 60_000,
  reporter: [["list"]],
  use: {
    ...base.use,
    // The installed Google Chrome (new headless: the full rendering pipeline), not
    // Playwright's headless shell. Set P10A_CHANNEL to use another.
    channel: process.env.P10A_CHANNEL ?? "chrome",
    viewport: { width: 1920, height: 1080 },
    // P10A_HEADED=1: a real window, so frames wait for the display (run it inside a
    // nested compositor, as the doc's results say, not on your desktop).
    headless: !process.env.P10A_HEADED,
    // E.g. `--ozone-platform=wayland` for a headed run inside a nested compositor.
    launchOptions: { args: (process.env.P10A_CHROME_ARGS ?? "").split(" ").filter(Boolean) },
  },
  projects: undefined,
  webServer: {
    ...(base.webServer as object),
    command: "cd .. && PLOTWEB_E2E_PERF=1 bash scripts/run-test-server.sh",
    timeout: 1_800_000,
    // Never `E2E_REUSE_SERVER`: a server `npm test` started serves `dist/`, which has no
    // harness. `P10A_REUSE_SERVER=1` reuses one started with `PLOTWEB_E2E_PERF=1` (the
    // desktop runs, which seed through this config beside their own server); the specs
    // check its marker either way (`panes.perf.ts`, beforeAll).
    reuseExistingServer: !!process.env.P10A_REUSE_SERVER,
  } as never,
});
