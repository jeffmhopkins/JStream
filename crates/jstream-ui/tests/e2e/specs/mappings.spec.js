// The Mappings panel: a channel shows as a group in the Mappings tab, opening it from
// there shows its card, the Sources tab says where a sender's Mods come from while none
// is sending, and the Automation tab lists what changes a scene by itself.
import { test, expect, connect, rev, liveSources, showPanel } from '../fixtures.js';

async function showFromView(page, name) {
  await page.locator('header.app-header').getByRole('button', { name: 'View' }).click();
  const view = page.getByRole('menu', { name: 'View' });
  await view.getByRole('menuitemcheckbox', { name, exact: true }).click();
  await page.keyboard.press('Escape');
}

test('the Mappings panel lists a channel and opens it', async ({ page, daemon }) => {
  await connect(page, daemon);
  await showFromView(page, 'Mappings');
  const panel = page.locator('.mp-panel');
  await expect(panel.getByText('Nothing is mapped yet')).toBeVisible();

  await showFromView(page, 'Channels');
  const channels = page.locator('.chan-panel');
  const before = await rev(page);
  await channels.getByLabel('Search channels').fill('Key light');
  await channels.getByRole('button', { name: '+ New channel “Key light”' }).click();
  await expect.poll(() => rev(page)).toBe(before + 1);
  await channels.getByRole('button', { name: '‹ All channels' }).click();

  const group = panel.locator('.mp-group', { hasText: 'Key light' });
  await expect(group).toBeVisible();
  await expect(group.getByRole('button', { name: '+ Target…' })).toBeVisible();
  await panel.getByLabel('Search mappings').fill('nothing like it');
  await expect(panel.getByText('No mapping matches.')).toBeVisible();
  await panel.getByLabel('Search mappings').fill('key');
  await group.getByRole('button', { name: 'Key light' }).click();
  await expect(channels.getByLabel('Channel name')).toHaveValue('Key light');

  await group.getByRole('button', { name: '+ Target…' }).click();
  await expect(group.getByRole('button', { name: 'Armed: drag on a parameter…' })).toBeVisible();
  await panel.getByRole('tab', { name: 'Sources' }).click();
  await expect(panel.getByText('Armed: Key light')).toBeVisible();
  await expect(panel.getByText('No JTunnel sender is sending its state.')).toBeVisible();
  await page.keyboard.press('Escape');
  await expect(panel.getByText('Click a Mod or another source to arm it')).toBeVisible();

  // The hint's JTunnel settings… opens Settings on the JTunnel page.
  await panel.getByRole('button', { name: 'JTunnel settings…' }).click();
  const settings = page.getByRole('dialog', { name: 'Settings' });
  await expect(settings.getByRole('tab', { name: 'JTunnel', exact: true })).toHaveAttribute('aria-selected', 'true');
  await expect(settings.getByRole('tabpanel')).toHaveAttribute('data-page', 'jtunnel');
  await page.keyboard.press('Escape');
  await expect(settings).toHaveCount(0);
});

test('naming a Mod makes its channel, and the Mappings tab shows it by name', async ({ page, daemon }) => {
  const send = await liveSources(page);
  const values = Array.from({ length: 32 }, (_, n) => (n === 19 ? 0.62 : 0));
  send({ senders: { DAW: { params: { values, names: [] } } } });
  await connect(page, daemon);
  await showFromView(page, 'Mappings');
  const panel = page.locator('.mp-panel');
  await panel.getByRole('tab', { name: 'Sources' }).click();
  const twenty = panel.getByRole('textbox', { name: 'Name of Mod 20', exact: true });
  await expect(twenty).toBeVisible();
  await expect(panel.getByRole('textbox', { name: 'Name of Mod 1', exact: true })).toBeFocused();
  const before = await rev(page);
  await twenty.fill('Camera roll');
  await twenty.press('Enter');
  await expect.poll(() => rev(page)).toBe(before + 1);
  await expect(panel.getByRole('textbox', { name: 'Name of Mod 21', exact: true })).toBeFocused();
  await expect(twenty).toHaveValue('Camera roll');

  await panel.getByRole('button', { name: 'Arm Mod 20', exact: true }).click();
  await expect(panel.getByText('Armed: Camera roll (Mod 20)')).toBeVisible();
  await page.keyboard.press(']');
  await expect(panel.getByText('Armed: Mod 21 · DAW')).toBeVisible();

  await panel.getByRole('tab', { name: 'Mappings' }).click();
  const group = panel.locator('.mp-group', { hasText: 'Camera roll (Mod 20)' });
  await expect(group).toBeVisible();
  await expect(group.locator('.mp-live')).toContainText('0.62');
});

test('the Triggers tab binds a key and lists what starts sequences', async ({ page, daemon }) => {
  await connect(page, daemon);
  await showFromView(page, 'Mappings');
  const panel = page.locator('.mp-panel');
  await panel.getByRole('tab', { name: 'Triggers' }).click();
  await expect(panel.getByText('No key or MIDI trigger runs anything yet.')).toBeVisible();
  await expect(panel.getByText('No sequence starts or stops by itself.', { exact: false })).toBeVisible();

  await panel.getByRole('button', { name: '+ Key' }).click();
  await expect(panel.getByRole('button', { name: /Press a key/ })).toBeFocused();
  await page.keyboard.press('F8');
  const fresh = panel.getByRole('group', { name: 'Add an action to F8' });
  await fresh.getByRole('combobox', { name: 'Action' }).selectOption('scene_switch');
  await fresh.getByRole('combobox', { name: 'On', exact: true }).selectOption({ label: 'Intro' });
  await fresh.getByRole('button', { name: 'Add' }).click();
  await expect(panel.locator('.trigger-row', { hasText: 'F8' }).locator('.trigger-action'))
    .toHaveText(['Switch to Intro✕']);
  await page.screenshot({ path: test.info().outputPath('triggers-tab.png') });
});

test('the Automation tab, the Inspector and the Sources row show a motion modifier', async ({ page, daemon }) => {
  await connect(page, daemon);
  await showFromView(page, 'Mappings');
  const panel = page.locator('.mp-panel');
  await panel.getByRole('tab', { name: 'Automation' }).click();
  await expect(panel.getByText('Nothing here changes by itself.')).toBeVisible();

  // A wiggle reads no source, so the Mappings tab doesn't list it; the Automation tab,
  // the Inspector and the Sources row do.
  const row = page.locator('.sources-panel li.row', { hasText: 'Backdrop' });
  await row.locator('.row-main').click();
  const inspector = page.locator('.panel-inspector');
  await expect(inspector.locator('.auto-section')).toHaveCount(0);
  await inspector.getByRole('tablist', { name: 'Inspector' }).getByRole('tab', { name: /^Motion/ }).click();
  const before = await rev(page);
  await inspector.getByRole('button', { name: '+ Add motion' }).click();
  await expect.poll(() => rev(page)).toBe(before + 1);

  await expect(row.locator('.auto-badge')).toHaveAttribute('title', /^Automated:\nBackdrop · /);
  await expect(inspector.locator('.auto-section .auto-row')).toHaveCount(1);
  const driver = panel.locator('.auto-row', { hasText: 'Backdrop' });
  await expect(driver.locator('.auto-tag')).toHaveText('Motion');

  const bypassed = await rev(page);
  await driver.getByRole('button', { name: /^Bypass/ }).click();
  await expect.poll(() => rev(page)).toBe(bypassed + 1);
  await expect(driver.getByRole('button', { name: /^Bypass/ })).toHaveAttribute('aria-pressed', 'true');
  await expect(driver).toHaveClass(/off/);

  await inspector.getByRole('tablist', { name: 'Inspector' }).getByRole('tab', { name: /^Transform/ }).click();
  await driver.getByRole('button', { name: 'Edit' }).click();
  await expect(inspector.getByRole('tablist', { name: 'Inspector' }).getByRole('tab', { name: /^Motion/ }))
    .toHaveAttribute('aria-selected', 'true');
  await page.screenshot({ path: test.info().outputPath('automation-tab.png') });
});

test('a mapping switches between Override and Offset in place', async ({ page, daemon }) => {
  const live = await liveSources(page);
  live({ senders: { Bitwig: { params: { values: Array(32).fill(0), names: Array(32).fill('') } } } });
  await connect(page, daemon);
  // The master fader, mapped to Mod 20: a binding overrides at first.
  await showPanel(page, 'Audio mixer');
  await page.locator('.mixer-panel').getByRole('button', { name: /^Master Program output/ }).click();
  await page.locator('.mix-row').first().locator('input.fader').click({ button: 'right' });
  await page.getByRole('menuitem', { name: 'Map control…' }).click();
  const dialog = page.getByRole('dialog', { name: /^Map control/ });
  await dialog.getByRole('button', { name: /^Mod 20/ }).click();
  const before = await rev(page);
  await dialog.locator('button[data-primary]').click();
  await expect.poll(() => rev(page)).toBe(before + 1);

  await showFromView(page, 'Mappings');
  const row = page.locator('.mp-panel .mp-target').first();
  const mode = row.getByRole('combobox', { name: 'Mode' });
  await expect(mode).toHaveValue('Override');
  await expect(row.getByRole('textbox', { name: 'From' })).toBeVisible();
  // As an offset, its run from From to To becomes how far it moves the fader.
  await mode.selectOption('Offset');
  await expect.poll(() => rev(page)).toBe(before + 2);
  await expect(mode).toHaveValue('Offset');
  await expect(row.getByRole('textbox', { name: 'Amount' })).toHaveValue('66');
  await mode.selectOption('Override');
  await expect.poll(() => rev(page)).toBe(before + 3);
  await expect(row.getByRole('textbox', { name: 'From' })).toBeVisible();
});

test('a sender\'s mappings move to another sender in one go', async ({ page, daemon }) => {
  const live = await liveSources(page);
  const mods = { values: Array(32).fill(0), names: Array(32).fill('') };
  live({ senders: { Bitwig: { params: mods }, 'Studio PC': { params: mods } } });
  await connect(page, daemon);
  await showPanel(page, 'Audio mixer');
  await page.locator('.mixer-panel').getByRole('button', { name: /^Master Program output/ }).click();
  await page.locator('.mix-row').first().locator('input.fader').click({ button: 'right' });
  await page.getByRole('menuitem', { name: 'Map control…' }).click();
  const dialog = page.getByRole('dialog', { name: /^Map control/ });
  // Bitwig's own Mod 20, not the live sender's.
  const any = dialog.getByRole('checkbox', { name: /Follow the live sender/ });
  if (await any.isChecked()) await any.uncheck();
  await dialog.locator('.map-sender', { hasText: 'Bitwig' }).getByRole('button', { name: /^Mod 20/ }).click();
  const before = await rev(page);
  await dialog.locator('button[data-primary]').click();
  await expect.poll(() => rev(page)).toBe(before + 1);

  await showFromView(page, 'Mappings');
  const panel = page.locator('.mp-panel');
  await panel.getByRole('tab', { name: 'Sources' }).click();
  const sender = (name) => panel.locator('.mp-sender').filter({ has: page.locator('.eyebrow', { hasText: new RegExp(`^${name}$`) }) });
  const from = sender('Bitwig');
  await expect(from.locator('.mp-move')).toContainText('1 mapping');
  await from.getByRole('combobox', { name: 'Move these mappings to another sender' }).selectOption('Studio PC');
  await expect.poll(() => rev(page)).toBe(before + 2);
  await expect(from.locator('.mp-move')).toHaveCount(0);
  await expect(sender('Studio PC').locator('.mp-move')).toContainText('1 mapping');
});
