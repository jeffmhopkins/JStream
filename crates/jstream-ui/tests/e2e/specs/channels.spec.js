// Channels: the Channels panel makes a channel by search, opens its card, and
// a shaping change is one `channel.set`.
import { test, expect, connect, rev, liveSources } from '../fixtures.js';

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

test('a channel\'s data input offers the senders streaming now and names their Mods', async ({ page, daemon }) => {
  const live = await liveSources(page);
  const names = Array(32).fill('');
  names[2] = 'Cutoff';
  const values = Array(32).fill(0);
  values[2] = 0.62;
  live({ senders: { Bitwig: { params: { values, names } }, Live: { params: { values: Array(32).fill(0), names: Array(32).fill('') } } } });
  await connect(page, daemon);
  await page.locator('header.app-header').getByRole('button', { name: 'View' }).click();
  const view = page.getByRole('menu', { name: 'View' });
  await view.getByRole('menuitemcheckbox', { name: 'Channels', exact: true }).click();
  await page.keyboard.press('Escape');
  const panel = page.locator('.chan-panel');
  await panel.getByLabel('Search channels').fill('Filter');
  await panel.getByRole('button', { name: '+ New channel “Filter”' }).click();
  await panel.getByRole('button', { name: '+ Data' }).click();

  const senders = panel.getByRole('group', { name: 'Senders streaming now' });
  await expect(senders.getByRole('button')).toHaveText(['Bitwig', 'Live']);
  const reads = panel.getByRole('combobox', { name: 'Which data it reads' });
  // Any sender: the first one streaming names the Mods.
  await expect(reads.locator('option[value="3"]')).toHaveText('Mod 3 · Cutoff · 62%');
  await senders.getByRole('button', { name: 'Live' }).click();
  await expect(panel.getByRole('textbox', { name: 'Which data sender' })).toHaveValue('Live');
  await expect(senders.getByRole('button', { name: 'Live' })).toHaveAttribute('aria-pressed', 'true');
  await expect(reads.locator('option[value="3"]')).toHaveText('Mod 3 · 0%');

  const before = await rev(page);
  await reads.selectOption('3');
  await panel.getByRole('button', { name: 'Add input' }).click();
  await expect.poll(() => rev(page)).toBe(before + 1);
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
