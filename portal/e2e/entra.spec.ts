import { entra, expect, planId, signIn, test, token } from './support';

test('the portal asks for a token and keeps it in memory only', async ({ page }) => {
  await page.goto(`${entra}/portal/`);
  await page.getByLabel('Access token').fill('forged.token.value');
  await page.getByRole('button', { name: 'Continue' }).click();
  await expect(page.getByRole('alert')).toContainText('rejected the token');
  await signIn(page, 'viewer');
  await expect(page.getByRole('link', { name: 'phase5-ledger' })).toBeVisible();
  const stored = await page.evaluate(() => [localStorage.length, sessionStorage.length, document.cookie, document.documentElement.outerHTML] as const);
  expect(stored.slice(0, 3)).toEqual([0, 0, '']);
  expect(stored[3]).not.toContain(token('viewer').slice(-20));
  await page.reload();
  await expect(page.getByLabel('Access token')).toHaveValue('');
});

test('a team sees its own workloads and nothing of another team', async ({ page }) => {
  await signIn(page, 'viewer');
  await expect(page.getByRole('link', { name: 'phase5-reports' })).toBeVisible();
  await expect(page.getByText('phase5-payments')).toHaveCount(0);
  await expect(page.getByRole('link', { name: 'New manifest' })).toHaveCount(0);
  await expect(page.getByRole('link', { name: 'Audit' })).toHaveCount(0);
  await page.getByRole('link', { name: 'phase5-ledger' }).click();
  await expect(page.getByRole('link', { name: 'Governance' })).toHaveCount(0);

  await signIn(page, 'viewer', '/workloads/phase5-payments');
  await expect(page.getByRole('alert')).toContainText('not permitted');
  await signIn(page, 'other');
  await expect(page.getByRole('link', { name: 'phase5-payments' })).toBeVisible();
  await expect(page.getByText('phase5-ledger')).toHaveCount(0);
});

test('plans and evaluations are labeled as offline and need confirmation', async ({ page }) => {
  await signIn(page, 'demo', '/workloads/phase5-ledger/plans');
  const card = page.getByRole('article', { name: 'Plan for version 1' });
  await expect(card.getByText('Planned', { exact: true })).toBeVisible();
  await expect(card.getByText('Not deployed', { exact: true })).toBeVisible();
  await expect(card.getByTitle(planId)).toBeVisible();
  await card.getByRole('button', { name: 'Explain this plan' }).click();
  await expect(card.getByText('Nothing has been deployed.')).toBeVisible();
  await card.getByRole('button', { name: 'Evaluate against policy…' }).click();
  await page.keyboard.press('Escape');
  await expect(page.getByRole('dialog')).toHaveCount(0);
  await card.getByRole('button', { name: 'Evaluate against policy…' }).click();
  await page.getByRole('dialog').getByRole('button', { name: 'Evaluate' }).click();
  await expect(card.getByText('Offline evaluation recorded: allowed')).toBeVisible();
  await page.getByRole('link', { name: 'Governance' }).click();
  await expect(page.getByText('Offline evaluation', { exact: true }).first()).toBeVisible();
  await page.getByText('findings', { exact: false }).first().click();
  await expect(page.getByRole('cell', { name: 'storage-shared-key-access' }).first()).toBeVisible();
  await page.getByRole('link', { name: 'Evidence' }).click();
  await expect(page.getByRole('cell', { name: 'policy evaluation' }).first()).toBeVisible();
});

test('platform, costs and audit show labeled records', async ({ page }) => {
  await signIn(page, 'demo', '/platform');
  await expect(page.getByRole('cell', { name: '10.20.0.0/16' })).toBeVisible();
  await expect(page.getByText('no value was read from Azure')).toBeVisible();
  await page.getByRole('link', { name: 'Costs' }).click();
  await page.getByLabel('Scope').selectOption('demo-ledger-team');
  const costs = page.getByRole('region', { name: 'Allocated costs' });
  await expect(costs.getByText('Synthetic data').first()).toBeVisible();
  await expect(costs.getByRole('cell', { name: 'phase5-ledger' }).first()).toBeVisible();
  await expect(page.getByText('no Azure billing data')).toBeVisible();
  await expect(page.getByRole('region', { name: 'Budget evaluations' }).getByRole('row')).not.toHaveCount(0);
  await page.getByRole('link', { name: 'Audit' }).click();
  await expect(page.getByRole('region', { name: 'Controls and collected evidence' })).toBeVisible();
  await expect(page.getByRole('region', { name: 'Evidence records' }).getByText('Observed locally').first()).toBeVisible();
  await expect(page.getByText('Observed in Azure')).toHaveCount(0);
});

test('an auditor reads evidence and no workload', async ({ page }) => {
  await signIn(page, 'auditor', '/audit');
  await expect(page.getByRole('link', { name: 'Workloads' })).toHaveCount(0);
  await expect(page.getByRole('region', { name: 'Evidence records' })).toBeVisible();
  await signIn(page, 'auditor', '/workloads/phase5-ledger');
  await expect(page.getByRole('alert')).toContainText('not permitted');
});
