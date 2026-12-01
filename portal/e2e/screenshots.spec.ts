import { join } from 'node:path';
import { expect, local, signIn, test, validate, write, yaml } from './support';

// Documentation images of the running portal. They are taken only on request.
const folder = process.env['FABRIC_SCREENSHOTS'];
test.skip(!folder, 'set FABRIC_SCREENSHOTS to a folder');
const file = (name: string) => join(folder ?? '', `${name}.png`);

test('documentation images', async ({ page }) => {
  await page.goto(`${local}/portal/manifests/new`);
  await write(page, yaml('checkout-api', 'checkout-team', 'staging'));
  await validate(page);
  await expect(page.getByRole('region', { name: 'Preview' })).toBeVisible();
  await page.getByRole('button', { name: 'Review this draft' }).click();
  await expect(page.getByText('Advisory, not a platform result')).toBeVisible();
  await page.screenshot({ path: file('portal-manifest'), fullPage: true });
  await page.goto(`${local}/portal/operations`);
  await expect(page.getByRole('region', { name: 'Dead-lettered jobs' })).toBeVisible();
  await page.screenshot({ path: file('portal-operations') });
  await signIn(page, 'demo');
  await expect(page.getByRole('link', { name: 'phase5-ledger' })).toBeVisible();
  await page.screenshot({ path: file('portal-catalog') });
  await page.getByRole('link', { name: 'phase5-ledger' }).click();
  await expect(page.getByText('Matches intent')).toBeVisible();
  await page.getByRole('link', { name: 'Governance' }).click();
  await page.locator('summary').first().click();
  await page.screenshot({ path: file('portal-governance') });
  await page.setViewportSize({ width: 390, height: 844 });
  await page.getByRole('navigation', { name: 'Workload' }).getByRole('link', { name: 'Overview' }).click();
  await expect(page.getByText('Matches intent')).toBeVisible();
  await page.screenshot({ path: file('portal-phone') });
});
