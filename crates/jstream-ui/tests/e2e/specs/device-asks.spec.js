// A device asking to pair without a code (`POST /api/v1/pair/ask`): the page shows
// "<name> wants to connect" with the address it asked from, Allow pairs it, Deny turns
// it away, and an ask whose device goes away closes its prompt. With `--agent-token`
// too, as the desktop app runs with `--mcp`, the ask still reaches the window, beside
// an agent's own prompt.
import { test, expect, connect } from '../fixtures.js';

const AGENT_TOKEN = 'agent-token-for-e2e-0123456789';

/** Asks to pair as `name`; resolves with the held request's status and body. */
function ask(daemon, name, signal) {
  const url = daemon.url.replace(/\/?$/, '') + '/api/v1/pair/ask';
  return fetch(url, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ name }),
    signal,
  }).then(async (response) => ({ status: response.status, body: await response.text() }));
}

test('a device that asks is shown, and Allow pairs it', async ({ page, daemon }) => {
  await connect(page, daemon);
  const answered = ask(daemon, 'JBrain');
  const prompt = page.getByRole('dialog', { name: 'Device wants to connect' });
  await expect(prompt).toBeVisible();
  await expect(prompt.locator('.agent-name')).toHaveText('JBrain');
  await expect(prompt).toContainText('Asking from 127.0.0.1');
  await prompt.getByRole('button', { name: 'Allow' }).click();
  await expect(prompt).toBeHidden();
  const { status, body } = await answered;
  expect(status).toBe(200);
  expect(JSON.parse(body).device_id).toMatch(/^dev_/);
});

test('Deny turns the device away', async ({ page, daemon }) => {
  await connect(page, daemon);
  const answered = ask(daemon, 'Stranger');
  const prompt = page.getByRole('dialog', { name: 'Device wants to connect' });
  await prompt.getByRole('button', { name: 'Deny' }).click();
  await expect(prompt).toBeHidden();
  expect((await answered).status).toBe(403);
});

test('a device that gives up closes its prompt', async ({ page, daemon }) => {
  await connect(page, daemon);
  const gone = new AbortController();
  const answered = ask(daemon, 'Quitter', gone.signal).catch(() => null);
  const prompt = page.getByRole('dialog', { name: 'Device wants to connect' });
  await expect(prompt).toBeVisible();
  gone.abort();
  await answered;
  await expect(prompt).toBeHidden();
});

test.describe('with agents asked for, as the desktop app runs with --mcp', () => {
  test.use({ daemonArgs: ['--agent-token', AGENT_TOKEN] });

  test('a device that asks is shown', async ({ page, daemon }) => {
    await connect(page, daemon);
    const answered = ask(daemon, 'JBrain');
    const prompt = page.getByRole('dialog', { name: 'Device wants to connect' });
    await expect(prompt.locator('.agent-name')).toHaveText('JBrain');
    await prompt.getByRole('button', { name: 'Allow' }).click();
    expect((await answered).status).toBe(200);
  });
});
