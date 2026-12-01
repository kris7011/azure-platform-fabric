import AxeBuilder from '@axe-core/playwright';
import type { Page } from '@playwright/test';
import { deadJob, entra, expect, local, signIn, test } from './support';

async function violations(page: Page) {
  const result = await new AxeBuilder({ page }).withTags(['wcag2a', 'wcag2aa', 'wcag21a', 'wcag21aa', 'wcag22aa']).analyze();
  return result.violations.map(({ id, nodes }) => `${id}: ${nodes.map((node) => node.target.join(' ')).join(', ')}`);
}

const pages = [
  ['catalog', '/', 'Workloads'],
  ['registration', '/register', 'Register a workload'],
  ['editor', '/manifests/new', 'New manifest'],
  ['workload', '/workloads/drill-ledger', 'drill-ledger'],
  ['manifest', '/workloads/drill-ledger/manifest', 'drill-ledger'],
  ['history', '/workloads/drill-ledger/history', 'drill-ledger'],
  ['execution', '/workloads/drill-broken/execution', 'drill-broken'],
  ['operations', '/operations', 'Operations'],
  ['job', `/jobs/${deadJob}`, 'Execution job'],
  ['platform', '/platform', 'Platform'],
  ['observability', '/observability', 'Observability'],
] as const;

for (const colorScheme of ['light', 'dark'] as const) {
  test(`the open pages have no detectable violations in the ${colorScheme} scheme`, async ({ page }) => {
    await page.emulateMedia({ colorScheme });
    for (const [label, path, heading] of pages) {
      await page.goto(`${local}/portal${path}`);
      await expect(page.getByRole('heading', { level: 1, name: heading })).toBeVisible();
      await expect(page.locator('.loading')).toHaveCount(0);
      expect(await violations(page), label).toEqual([]);
    }
  });

  test(`the governed pages have no detectable violations in the ${colorScheme} scheme`, async ({ page }) => {
    await page.emulateMedia({ colorScheme });
    await page.goto(`${entra}/portal/`);
    expect(await violations(page), 'token form').toEqual([]);
    await signIn(page, 'demo', '/workloads/phase5-ledger');
    for (const section of ['Plans', 'Governance', 'Evidence', 'Costs']) {
      await page.getByRole('navigation', { name: 'Workload' }).getByRole('link', { name: section }).click();
      await expect(page.locator('.loading')).toHaveCount(0);
      expect(await violations(page), section).toEqual([]);
    }
    for (const entry of ['Platform', 'Costs', 'Audit']) {
      await page.getByRole('navigation', { name: 'Main' }).getByRole('link', { name: entry }).click();
      await expect(page.locator('.loading')).toHaveCount(0);
      expect(await violations(page), entry).toEqual([]);
    }
  });
}

test('errors, previews and dialogs have no detectable violations', async ({ page }) => {
  await page.goto(`${local}/portal/manifests/new`);
  await page.getByLabel('Manifest (YAML)').fill('kind: [');
  await page.getByRole('button', { name: 'Validate with the platform' }).click();
  await expect(page.getByRole('alert')).toBeVisible();
  expect(await violations(page)).toEqual([]);
  await page.getByLabel('Start from an example').selectOption({ index: 1 });
  await page.getByRole('button', { name: 'Validate with the platform' }).click();
  await page.getByRole('button', { name: 'Submit…' }).click();
  await expect(page.getByRole('dialog')).toBeVisible();
  expect(await violations(page)).toEqual([]);
});

test('the keyboard reaches everything, and focus follows', async ({ page }) => {
  await page.goto(`${local}/portal/`);
  await expect(page.getByRole('heading', { name: 'Workloads' })).toBeVisible();
  await page.keyboard.press('Tab');
  await expect(page.getByRole('link', { name: 'Skip to content' })).toBeFocused();
  await page.keyboard.press('Enter');
  await expect(page.locator('#main')).toBeFocused();
  await page.getByRole('link', { name: 'Operations' }).focus();
  await page.keyboard.press('Enter');
  await expect(page.getByRole('heading', { level: 1, name: 'Operations' })).toBeVisible();
  await expect(page.locator('#main')).toBeFocused();

  await page.goto(`${local}/portal/manifests/new`);
  await page.getByRole('button', { name: 'Validate with the platform' }).press('Enter');
  const submit = page.getByRole('button', { name: 'Submit…' });
  await submit.press('Enter');
  const dialog = page.getByRole('dialog');
  await expect(dialog).toBeVisible();
  for (let presses = 0; presses < 5; presses += 1) {
    await page.keyboard.press('Tab');
    const outside = await page.evaluate(() => {
      const active = document.activeElement;
      return active !== document.body && active?.closest('dialog') === null;
    });
    expect(outside).toBe(false);
  }
  await page.keyboard.press('Escape');
  await expect(dialog).toHaveCount(0);
  await expect(submit).toBeFocused();
});

for (const [label, viewport] of [['phone', { width: 360, height: 740 }], ['tablet', { width: 820, height: 1180 }]] as const) {
  test(`pages fit a ${label} without scrolling sideways`, async ({ page }) => {
    await page.setViewportSize(viewport);
    for (const [name, path, heading] of pages) {
      await page.goto(`${local}/portal${path}`);
      await expect(page.getByRole('heading', { level: 1, name: heading })).toBeVisible();
      await expect(page.locator('.loading')).toHaveCount(0);
      const overflow = await page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth);
      expect(overflow, name).toBeLessThanOrEqual(0);
    }
  });
}
