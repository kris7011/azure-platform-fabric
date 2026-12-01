import { defineConfig } from '@playwright/test';

const engines = ['chromium', 'firefox', 'webkit'] as const;
const selected = (process.env['FABRIC_BROWSERS'] ?? 'chromium').split(',');
const unknown = selected.filter((name) => !engines.some((engine) => engine === name));
if (unknown.length > 0) throw new Error(`FABRIC_BROWSERS contains ${unknown.join(', ')}`);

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
  // Chromium runs everything and comes last, because its outage test stops the database. The other
  // engines run the workflows. Tab order and system themes differ there and are tested in Chromium only.
  projects: engines.toReversed().filter((name) => selected.includes(name)).map((name) => ({
    name,
    use: { browserName: name },
    ...(name === 'chromium' ? {} : { testMatch: ['local.spec.ts', 'entra.spec.ts'] }),
  })),
  use: {
    viewport: { width: 1280, height: 900 },
    actionTimeout: 15_000,
    trace: 'off',
    screenshot: 'off',
  },
});
