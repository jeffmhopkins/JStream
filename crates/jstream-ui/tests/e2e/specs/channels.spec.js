// Channels: the Channels panel makes a channel by search, opens its card, and
// a shaping change is one `channel.set`.
import { test, expect, connect, rev } from '../fixtures.js';

test('the Channels panel makes a channel and edits its fade', async ({ page, daemon }) => {
  await connect(page, daemon);
  await page.locator('header.app-header').getByRole('button', { name: 'View' }).click();
  const view = page.getByRole('menu', { name: 'View' });
  await view.getByRole('menuitemcheckbox', { name: 'Channels', exact: true }).click();
  await page.keyboard.press('Escape');
  const panel = page.locator('.chan-panel');
  await expect(panel.getByText('A channel is a named live value')).toBeVisible();
  const before = await rev(page);
  await panel.getByLabel('Search channels').fill('Stage power');
  await panel.getByRole('button', { name: '+ New channel “Stage power”' }).click();
  await expect.poll(() => rev(page)).toBe(before + 1);
  await expect(panel.getByLabel('Channel name')).toHaveValue('Stage power');
  const fade = panel.getByRole('textbox', { name: 'Fade up' });
  await fade.fill('800');
  await fade.press('Enter');
  await expect.poll(() => rev(page)).toBe(before + 2);
  await expect(fade).toHaveValue('800');
  await panel.getByRole('button', { name: '‹ All channels' }).click();
  await expect(panel.getByRole('button', { name: /Stage power/ })).toBeVisible();
});

test('a channel card binds a key that nudges the channel, and lists it once bound', async ({ page, daemon }) => {
  await connect(page, daemon);
  await page.locator('header.app-header').getByRole('button', { name: 'View' }).click();
  const view = page.getByRole('menu', { name: 'View' });
  await view.getByRole('menuitemcheckbox', { name: 'Channels', exact: true }).click();
  await page.keyboard.press('Escape');
  const panel = page.locator('.chan-panel');
  await panel.getByLabel('Search channels').fill('Dimmer');
  await panel.getByRole('button', { name: '+ New channel “Dimmer”' }).click();
  await expect(panel.getByLabel('Channel name')).toHaveValue('Dimmer');

  const keys = panel.locator('.chan-key');
  await expect(keys.locator('.hotkey-row .key')).toHaveText(['Toggle', 'Set to 100%']);
  await keys.getByRole('radio', { name: 'Nudge by' }).click();
  const step = keys.getByRole('textbox', { name: 'Step' });
  await step.fill('-5');
  await step.press('Enter');
  const adding = keys.locator('.hotkey-row').last();
  await expect(adding.locator('.key')).toHaveText('Nudge by −5%');
  const before = await rev(page);
  await adding.getByRole('button', { name: 'Set key' }).click();
  await page.keyboard.press('F7');
  await expect.poll(() => rev(page)).toBe(before + 1);
  await expect(adding.locator('kbd')).toHaveText(['F7']);

  // Another kind of key to add: the nudge stays, listed with its key.
  await keys.getByRole('radio', { name: 'Set to' }).click();
  await expect(keys.locator('.hotkey-row .key')).toHaveText(['Toggle', 'Nudge by −5%', 'Set to 100%']);
  await expect(keys.locator('.hotkey-row').nth(1).locator('kbd')).toHaveText(['F7']);
});
