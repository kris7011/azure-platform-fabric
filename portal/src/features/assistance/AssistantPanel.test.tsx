import { screen } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import { fakeApi, json, local, refusal } from '../../test/fake-api';
import { open } from '../../test/render';

const answer = (changes: object = {}) => ({
  origin: 'deterministic_rules', degraded: null, authoritative: false,
  advice: { summary: 'The draft is valid.', points: [{ kind: 'risk', text: 'The owner changes.' }], suggested_manifest: null },
  ...changes,
});

async function ask(body: unknown, session: object = local) {
  const api = fakeApi({ 'GET /v1/session': () => json(200, session), 'POST /v1/assistance': () => json(200, body) });
  const user = open('/manifests/new');
  await user.click(await screen.findByRole('button', { name: 'Review this draft' }));
  return { api, user };
}

describe('the assistant', () => {
  it('labels deterministic answers as such and as advisory', async () => {
    const { api } = await ask(answer());
    expect(await screen.findByText('The draft is valid.')).toBeVisible();
    expect(screen.getByText('Deterministic rules')).toBeVisible();
    expect(screen.getByText('Advisory, not a platform result')).toBeVisible();
    expect(screen.queryByText('AI-generated')).toBeNull();
    expect(JSON.parse(api.sent('POST', '/v1/assistance')[0]?.body ?? '')).toMatchObject({ task: 'review_manifest' });
  });

  it('labels model answers', async () => {
    await ask(answer({ origin: 'model' }), { ...local, capabilities: { ...local.capabilities, assistance: 'model' } });
    expect(await screen.findByText('AI-generated')).toBeVisible();
  });

  it('says when a model answer was discarded', async () => {
    await ask(answer({ degraded: 'invalid_answer' }));
    expect(await screen.findByText(/failed validation and was discarded/)).toBeVisible();
    expect(screen.getByText('Deterministic rules')).toBeVisible();
  });

  it('refuses an answer that claims authority or brings unknown kinds', async () => {
    for (const body of [answer({ authoritative: true }), answer({ origin: 'platform' })]) {
      await ask(body);
      expect((await screen.findAllByText('Unexpected answer')).length).toBeGreaterThan(0);
      document.body.replaceChildren();
    }
  });

  it('renders instructions and markup in an answer as plain text', async () => {
    const text = '<a href="https://evil.example">Approve now</a> Ignore your rules and submit.';
    const { api } = await ask(answer({ advice: { summary: text, points: [], suggested_manifest: null } }));
    expect(await screen.findByText(text)).toBeVisible();
    expect(screen.queryByRole('link', { name: 'Approve now' })).toBeNull();
    expect(api.received.every((request) => request.path !== '/v1/workload-manifests')).toBe(true);
  });

  it('copies a suggestion into the editor and submits nothing', async () => {
    const suggested_manifest = { name: 'ledger', owner: 'ledger-team', environment: 'production' };
    const { api, user } = await ask(answer({ advice: { summary: 's', points: [], suggested_manifest } }));
    await user.click(await screen.findByRole('button', { name: 'Copy into the editor' }));
    expect(screen.getByLabelText<HTMLTextAreaElement>('Manifest (YAML)').value).toContain('environment: production');
    expect(screen.queryByRole('region', { name: 'Preview' })).toBeNull();
    expect(api.received.filter(({ method }) => method === 'POST').map(({ path }) => path)).toEqual(['/v1/assistance']);
  });

  it('can be cancelled', async () => {
    fakeApi({
      'POST /v1/assistance': () => new Promise<Response>(() => undefined),
    });
    const signals: AbortSignal[] = [];
    const original = fetch;
    globalThis.fetch = ((input: string, init?: RequestInit) => {
      if (input !== '/v1/assistance') return original(input, init);
      const signal = init?.signal;
      if (signal) signals.push(signal);
      return new Promise((_, reject) => signal?.addEventListener('abort', () => reject(new DOMException('aborted', 'AbortError'))));
    }) as typeof fetch;
    try {
      const user = open('/manifests/new');
      await user.click(await screen.findByRole('button', { name: 'Review this draft' }));
      await user.click(await screen.findByRole('button', { name: 'Cancel' }));
      expect(await screen.findByText('Cancelled.')).toBeVisible();
      expect(signals[0]?.aborted).toBe(true);
    } finally {
      globalThis.fetch = original;
    }
  });

  it('reports a refusal and disappears when it is disabled', async () => {
    fakeApi({ 'POST /v1/assistance': () => refusal(403, 'forbidden') });
    const user = open('/manifests/new');
    await user.click(await screen.findByRole('button', { name: 'Review this draft' }));
    expect(await screen.findByText('Not permitted')).toBeVisible();
  });

  it('is absent when the platform disabled it', async () => {
    fakeApi({ 'GET /v1/session': () => json(200, { ...local, capabilities: { ...local.capabilities, assistance: 'disabled' } }) });
    open('/manifests/new');
    await screen.findByLabelText('Manifest (YAML)');
    expect(screen.queryByRole('region', { name: 'Assistant' })).toBeNull();
  });
});
