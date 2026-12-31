import { defineConfig } from "@playwright/test";
import { mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

process.env.CUTLINE_E2E ??= mkdtempSync(join(tmpdir(), "cutline-e2e-"));
const port = 18080;

// Tests share one real server, so they run in order.
export default defineConfig({
  testDir: "e2e",
  workers: 1,
  timeout: 90_000,
  expect: { timeout: 20_000 },
  use: {
    actionTimeout: 15_000,
    baseURL: `http://127.0.0.1:${port}`,
    viewport: { width: 1440, height: 900 },
    launchOptions: { args: ["--autoplay-policy=no-user-gesture-required"] },
  },
  webServer: {
    command: process.env.CUTLINE_BIN ?? "../target/debug/cutline-server",
    url: `http://127.0.0.1:${port}/api/health`,
    env: { CUTLINE_BIND: `127.0.0.1:${port}`, CUTLINE_DATA: join(process.env.CUTLINE_E2E, "data"), CUTLINE_WORKER: process.env.CUTLINE_WORKER ?? "" },
    reuseExistingServer: false,
  },
});
