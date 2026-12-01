import { confirm, create, deadJob, entra, expect, local, name, test, validate, write, yaml } from './support';

test('a draft becomes recorded intent and local desired state', async ({ page }) => {
  const workload = name('walkthrough');
  await page.goto(`${local}/portal/`);
  await page.getByRole('link', { name: 'New manifest' }).click();
  await write(page, yaml(workload));
  await expect(page.getByText('The platform has not checked this draft')).toBeVisible();
  await validate(page);
  const preview = page.getByRole('region', { name: 'Preview' });
  await expect(preview.getByText('Nothing is recorded yet')).toBeVisible();
  expect((await page.request.get(`${local}/v1/workloads/${workload}`)).status()).toBe(404);
  await confirm(page);

  await expect(page.getByRole('heading', { level: 1, name: workload })).toBeVisible();
  await expect(page.getByText('Matches intent')).toBeVisible();
  await expect(page.getByText('Not deployed')).toBeVisible();
  await page.getByRole('link', { name: 'History' }).click();
  await expect(page.getByRole('cell', { name: 'Manifest submitted' })).toBeVisible();
  await page.getByRole('link', { name: 'Execution' }).click();
  await expect(page.getByRole('cell', { name: 'Succeeded' })).toBeVisible();
  await page.getByRole('region', { name: 'Jobs in version order' }).getByRole('link').first().click();
  await expect(page.getByRole('heading', { name: 'Attempts' })).toBeVisible();
  await expect(page.getByText(`applied: browser-team, development`)).toBeVisible();
});

test('a registered name gets a manifest later', async ({ page }) => {
  const workload = name('registered');
  await page.goto(`${local}/portal/register`);
  await page.getByLabel('Name').fill(workload);
  await page.getByLabel('Owner').fill('browser-team');
  await page.getByRole('button', { name: 'Register' }).click();
  await expect(page.getByText('No manifest yet')).toBeVisible();
  await page.getByRole('link', { name: 'Attach one' }).click();
  await validate(page);
  await confirm(page);
  await expect(page.getByText('Recorded as version 2.')).toBeVisible();

  await page.goto(`${local}/portal/register`);
  await page.getByLabel('Name').fill(workload);
  await page.getByLabel('Owner').fill('someone-else');
  await page.getByRole('button', { name: 'Register' }).click();
  await expect(page.getByRole('alert')).toContainText('A workload with this name already exists.');
});

for (const [problem, text, code] of [
  ['broken YAML', 'apiVersion: [', 'invalid_manifest'],
  ['a duplicate key', yaml('x').replace('spec:', '  owner: again\nspec:'), 'invalid_manifest'],
  ['an unknown environment', yaml('x', 'team', 'moon'), 'invalid_environment'],
  ['an invalid name', yaml('Not_A_Slug'), 'invalid_name'],
  ['a document above the limit', `${yaml('x')}#${'x'.repeat(4096)}`, 'payload_too_large'],
] as const) {
  test(`the platform refuses ${problem} and nothing is recorded`, async ({ page }) => {
    await page.goto(`${local}/portal/manifests/new`);
    await write(page, text);
    await validate(page);
    await expect(page.getByRole('alert')).toContainText(code);
    await expect(page.getByRole('alert')).toContainText(/[0-9a-f]{8}-[0-9a-f]{4}/);
    await expect(page.getByRole('button', { name: 'Submit…' })).toHaveCount(0);
  });
}

test('concurrent editors cannot overwrite each other', async ({ page, context }) => {
  const workload = name('concurrent');
  await create(page, workload);
  const other = await context.newPage();
  for (const tab of [page, other]) {
    await tab.goto(`${local}/portal/workloads/${workload}/manifest`);
    await expect(tab.getByText('Version 1 is recorded')).toBeVisible();
  }
  await write(other, yaml(workload, 'browser-team', 'staging'));
  await validate(other);
  await confirm(other);
  await expect(other.getByText('Recorded as version 2.')).toBeVisible();

  await write(page, yaml(workload, 'browser-team', 'production'));
  await validate(page);
  await confirm(page);
  await expect(page.getByText('Someone else changed this workload')).toBeVisible();
  await page.getByRole('button', { name: 'Load the current version' }).click();
  await expect(page.getByText('Version 2 is recorded')).toBeVisible();
  await expect(page.getByLabel('Manifest (YAML)')).toHaveValue(/environment: staging/);
});

test('a lost answer is retried without a second event', async ({ page }) => {
  const workload = name('lost-answer');
  await page.goto(`${local}/portal/manifests/new`);
  await write(page, yaml(workload));
  await validate(page);
  let drop = true;
  // The platform processes the request, and the browser never receives the answer.
  await page.route('**/v1/workload-manifests', async (route) => {
    if (!drop) return route.continue();
    drop = false;
    expect((await route.fetch()).status()).toBe(201);
    await route.abort('connectionreset');
  });
  await confirm(page);
  await expect(page.getByText('The result is unknown')).toBeVisible();
  const answer = page.waitForResponse('**/v1/workload-manifests');
  await confirm(page);
  expect((await answer).headers()['idempotency-replayed']).toBe('true');
  const history = await (await page.request.get(`${local}/v1/workloads/${workload}/events`)).json() as { events: unknown[] };
  expect(history.events).toHaveLength(1);
});

test('an interrupted connection is explained and recovers', async ({ page }) => {
  await page.goto(`${local}/portal/`);
  await expect(page.getByRole('heading', { name: 'Workloads' })).toBeVisible();
  await page.route('**/v1/**', (route) => route.abort('connectionrefused'));
  await page.getByLabel('Environment').selectOption('production');
  await expect(page.getByRole('alert')).toContainText('The platform could not be reached.');
  await page.unroute('**/v1/**');
  await page.getByRole('button', { name: 'Try again' }).click();
  await expect(page.getByRole('alert')).toHaveCount(0);
});

test('dead letters show their failure and offer no administrative action', async ({ page }) => {
  await page.goto(`${local}/portal/operations`);
  const table = page.getByRole('region', { name: 'Dead-lettered jobs' });
  await expect(table.getByRole('cell', { name: 'drill-broken' })).toBeVisible();
  await table.getByRole('link', { name: deadJob }).click();
  await expect(page.getByRole('cell', { name: 'dead lettered' })).toBeVisible();
  await expect(page.getByRole('cell', { name: 'retry scheduled' })).toBeVisible();
  await expect(page.getByRole('button', { name: /requeue/i })).toHaveCount(0);
  await page.getByRole('link', { name: 'drill-broken' }).click();
  await page.getByRole('button', { name: 'Explain this execution' }).click();
  await expect(page.getByText('stopped and needs an operator')).toBeVisible();
});

test('the assistant suggests, and only the user submits', async ({ page }) => {
  const workload = name('assisted');
  const requests: string[] = [];
  page.on('request', (request) => {
    if (request.method() !== 'GET') requests.push(`${request.method()} ${new URL(request.url()).pathname}`);
  });
  await page.goto(`${local}/portal/manifests/new`);
  await write(page, yaml(workload, 'Browser Team', 'prod'));
  await page.getByRole('button', { name: 'Review this draft' }).click();
  const assistant = page.getByRole('region', { name: 'Assistant' });
  await expect(assistant.getByText('Deterministic rules', { exact: true })).toBeVisible();
  await expect(assistant.getByText('Advisory, not a platform result')).toBeVisible();
  await assistant.getByRole('button', { name: 'Copy into the editor' }).click();
  await expect(page.getByLabel('Manifest (YAML)')).toHaveValue(new RegExp(`name: ${workload}\\n  owner: browser-team`));
  expect(requests).toEqual(['POST /v1/assistance']);
  expect((await page.request.get(`${local}/v1/workloads/${workload}`)).status()).toBe(404);
});

test('hostile text is never interpreted', async ({ page }) => {
  await page.goto(`${local}/portal/manifests/new`);
  await write(page, yaml('"<img src=x onerror=document.title=1>"', '"</textarea><script>document.title=1</script>"'));
  await validate(page);
  await page.getByRole('button', { name: 'Review this draft' }).click();
  await expect(page.getByText('Validation rejected the draft')).toBeVisible();
  await expect(page.locator('main img, main script')).toHaveCount(0);
  await expect(page).toHaveTitle('New manifest – Fabric developer portal');
});

test.describe('a page of another origin', () => {
  // Every engine reports the refusal in its own words.
  test.use({ expectedProblem: /blocked by CORS policy|Content Security Policy|Cross-Origin Request Blocked|Preflight response is not successful|access control checks|Access-Control-Allow-Origin/ });

  for (const [label, address] of [['on the same host', `${entra}/foreign`], ['on the internet', 'http://evil.example/']] as const) {
    test(`${label} cannot read or change the platform`, async ({ page }) => {
      const workload = name('forged');
      // The page is written here, so no policy of the portal protects the platform from it.
      await page.route(address, (route) => route.fulfill({ contentType: 'text/html', body: '<title>foreign</title>' }));
      await page.goto(address);
      const results = await page.evaluate(async ([target, body]) => {
        const attempt = (path: string, init?: RequestInit) =>
          fetch(`${target ?? ''}${path}`, init).then((response) => response.type, () => 'blocked');
        return [
          await attempt('/v1/workload-catalog'),
          await attempt('/v1/workloads', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: body ?? '' }),
          await attempt('/v1/workload-manifests', { method: 'POST', headers: { 'Content-Type': 'application/yaml' }, body: body ?? '' }),
          await attempt('/v1/workloads', { method: 'POST', mode: 'no-cors', headers: { 'Content-Type': 'text/plain' }, body: body ?? '' }),
        ];
      }, [local, JSON.stringify({ name: workload, owner: 'attacker' })]);
      expect(results.slice(0, 3)).toEqual(['blocked', 'blocked', 'blocked']);
      // A request without preflight may reach the server, which refuses it. Its answer stays unreadable.
      expect(['blocked', 'opaque']).toContain(results[3]);
      expect((await page.request.get(`${local}/v1/workloads/${workload}`)).status()).toBe(404);
    });
  }
});

test('an unknown address and an unknown workload are explained', async ({ page }) => {
  await page.goto(`${local}/portal/nowhere`);
  await expect(page.getByRole('heading', { name: 'Page not found' })).toBeVisible();
  await page.goto(`${local}/portal/workloads/does-not-exist`);
  await expect(page.getByRole('alert')).toContainText('Workload was not found.');
});
