import { database, expect, local, name, test, validate, write, yaml } from './support';

// Last in order, because it stops the database that the other tests use.
test('a database outage is shown, refuses writes and ends without a reload', async ({ page }) => {
  test.setTimeout(180_000);
  const workload = name('outage');
  await page.goto(`${local}/portal/manifests/new`);
  await write(page, yaml(workload));
  await validate(page);
  database.stop();
  try {
    await expect(page.getByText('Platform unavailable')).toBeVisible({ timeout: 40_000 });
    await page.getByRole('button', { name: 'Submit…' }).click();
    await page.getByRole('dialog').getByRole('button', { name: 'Submit manifest' }).click();
    const alert = page.getByRole('alert').filter({ hasText: 'internal_error' });
    await expect(alert).toBeVisible({ timeout: 30_000 });
    // The answer names no host, query or driver.
    await expect(alert).not.toContainText(/postgres|sqlx|127\.0\.0\.1|connection/i);
    await expect(page.getByText('The result is unknown')).toBeVisible();
    // The text stays, and the platform can still check it without a database.
    await expect(page.getByLabel('Manifest (YAML)')).toHaveValue(new RegExp(workload));
  } finally {
    database.start();
  }
  await expect(page.getByText('Platform ready')).toBeVisible({ timeout: 60_000 });
  await page.getByRole('button', { name: 'Retry submission…' }).click();
  await page.getByRole('dialog').getByRole('button', { name: 'Submit manifest' }).click();
  await expect(page.getByRole('heading', { level: 1, name: workload })).toBeVisible();
  // The worker lost its connection as well and continues by itself.
  await expect(page.getByText('Matches intent')).toBeVisible({ timeout: 60_000 });
});
