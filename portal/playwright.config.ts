import { defineConfig } from '@playwright/test';

// The stack is started by scripts/phase7-demo.mjs, which passes the addresses of its own instances.
export default defineConfig({
  testDir: './e2e',
  outputDir: './test-results',
  // Tests share one platform, and the outage test stops its database.
  workers: 1,
  fullyParallel: false,
  retries: 0,
  forbidOnly: true,
  timeout: 60_000,
  expect: { timeout: 15_000 },
  reporter: [['list']],
  use: {
    browserName: 'chromium',
    viewport: { width: 1280, height: 900 },
    actionTimeout: 15_000,
    trace: 'off',
    screenshot: 'off',
  },
});
