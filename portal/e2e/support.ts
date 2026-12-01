import { execFileSync } from 'node:child_process';
import { randomUUID } from 'node:crypto';
import { readFileSync } from 'node:fs';
import { expect, test as base, type Page } from '@playwright/test';

function setting(name: string): string {
  const value = process.env[name];
  if (!value) throw new Error(`${name} is missing. Run node scripts/phase7-demo.mjs.`);
  return value;
}

export const local = setting('FABRIC_LOCAL');
export const entra = setting('FABRIC_ENTRA');
export const deadJob = setting('FABRIC_DEAD_JOB');
export const planId = setting('FABRIC_PLAN');
const tokens = JSON.parse(readFileSync(setting('FABRIC_TOKENS'), 'utf8')) as Record<string, string>;

export function token(name: string): string {
  const value = tokens[name];
  if (!value) throw new Error(`no identity ${name}`);
  return value;
}

const container = setting('FABRIC_CONTAINER');
export const database = {
  stop: () => execFileSync('docker', ['stop', '--time', '5', container]),
  start: () => execFileSync('docker', ['start', container]),
};

export const name = (prefix: string) => `${prefix}-${randomUUID().slice(0, 8)}`;

export const yaml = (workload: string, owner = 'browser-team', environment = 'development') =>
  `apiVersion: platform.fabric/v1\nkind: Workload\nmetadata:\n  name: ${workload}\n  owner: ${owner}\nspec:\n  environment: ${environment}\n`;

/**
 * WebKit applies the policy of the page to the style of its own select control and reports a violation that
 * no page can avoid (https://bugs.webkit.org/show_bug.cgi?id=327212). The other engines see a real one.
 */
const engineProblem = "Refused to apply a stylesheet because its hash, its nonce, or 'unsafe-inline' does not appear in the style-src directive of the Content Security Policy.";

/** Fails a test on script errors and on every violation of the content security policy. */
export const test = base.extend<{ clean: undefined; expectedProblem: RegExp | undefined }>({
  expectedProblem: [undefined, { option: true }],
  clean: [
    async ({ page, browserName, expectedProblem }, use) => {
      const problems: string[] = [];
      page.on('pageerror', (error) => problems.push(error.message));
      page.on('console', (message) => {
        const text = message.text();
        if (browserName === 'webkit' && text === engineProblem) return;
        // The browser reports refused requests itself. The tests check what the page says about them.
        if (message.type() === 'error' && !text.startsWith('Failed to load resource')) problems.push(text);
      });
      await use(undefined);
      expect(problems.filter((problem) => !expectedProblem?.test(problem))).toEqual([]);
    },
    { auto: true },
  ],
});

export { expect };

export async function write(page: Page, text: string): Promise<void> {
  await page.getByLabel('Manifest (YAML)').fill(text);
}

export async function validate(page: Page): Promise<void> {
  await page.getByRole('button', { name: 'Validate with the platform' }).click();
}

export async function confirm(page: Page): Promise<void> {
  await page.getByRole('button', { name: /^(Submit|Retry submission)…$/ }).click();
  await page.getByRole('dialog').getByRole('button', { name: 'Submit manifest' }).click();
}

export async function create(page: Page, workload: string, environment = 'development'): Promise<void> {
  await page.goto(`${local}/portal/manifests/new`);
  await write(page, yaml(workload, 'browser-team', environment));
  await validate(page);
  await confirm(page);
  await expect(page.getByRole('heading', { level: 1, name: workload })).toBeVisible();
}

export async function signIn(page: Page, identity: string, path = '/'): Promise<void> {
  await page.goto(`${entra}/portal${path}`);
  await page.getByLabel('Access token').fill(token(identity));
  await page.getByRole('button', { name: 'Continue' }).click();
  await expect(page.getByRole('navigation', { name: 'Main' })).toBeVisible();
}
