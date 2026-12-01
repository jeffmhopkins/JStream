// Settings › 3D rendering's profiles: a dropdown that applies a set of the page's
// settings at once. Low, Medium and High are built in and read-only; the person saves
// their own, renames and deletes them, and they are kept as UI settings, so they are
// there when the page opens again.
import { test, expect, connect } from '../fixtures.js';

async function openRendering(page) {
  await page.locator('header.app-header .top-menu[data-menu="file"] > .menu-button').click();
  await page.getByRole('menuitem', { name: 'Settings…', exact: true }).click();
  const dialog = page.getByRole('dialog', { name: 'Settings' });
  await dialog.getByRole('tab', { name: '3D rendering' }).click();
  return dialog;
}

test('3D rendering profiles apply, save, rename and delete', async ({ page, daemon }) => {
  await connect(page, daemon);
  let dialog = await openRendering(page);
  const profile = dialog.getByRole('combobox', { name: 'Profile' });
  const ao = dialog.getByRole('checkbox', { name: 'Ambient occlusion' });
  const modified = dialog.locator('.rendering-profile-modified');

  // The engine's defaults are Medium.
  await expect(profile).toHaveValue('Medium');
  await expect(modified).toHaveCount(0);
  await expect(dialog.getByRole('button', { name: 'Rename…' })).toBeDisabled();
  await expect(dialog.getByRole('button', { name: 'Delete' })).toBeDisabled();

  // Low turns the costly passes off at once.
  await profile.selectOption('Low');
  await expect(ao).not.toBeChecked();
  await expect(dialog.getByRole('combobox', { name: '3D anti-aliasing' })).toHaveValue('1');

  // A change marks it modified; a built-in can't be saved over, only reverted.
  await ao.check();
  await expect(modified).toBeVisible();
  await expect(dialog.getByRole('button', { name: 'Save', exact: true })).toBeDisabled();
  await dialog.getByRole('button', { name: 'Revert' }).click();
  await expect(ao).not.toBeChecked();
  await expect(modified).toHaveCount(0);

  // Save as new keeps the settings under a name of the person's own.
  await ao.check();
  await dialog.getByRole('button', { name: 'Save as new…' }).click();
  const name = dialog.getByRole('textbox', { name: 'Name of the new profile' });
  await expect(name).toHaveValue('My profile 1');
  await name.fill('medium');
  await dialog.getByRole('button', { name: 'OK' }).click();
  await expect(dialog.getByRole('alert')).toContainText('There is a profile called “Medium” already.');
  await name.fill('Studio PC');
  await dialog.getByRole('button', { name: 'OK' }).click();
  await expect(profile).toHaveValue('Studio PC');
  await expect(modified).toHaveCount(0);

  // An own profile is saved over.
  await dialog.getByRole('checkbox', { name: 'Shadows' }).uncheck();
  await expect(modified).toBeVisible();
  await dialog.getByRole('button', { name: 'Save', exact: true }).click();
  await expect(modified).toHaveCount(0);

  // And renamed.
  await dialog.getByRole('button', { name: 'Rename…' }).click();
  await dialog.getByRole('textbox', { name: 'New name of the profile' }).fill('Laptop');
  await dialog.getByRole('button', { name: 'OK' }).click();
  await expect(profile).toHaveValue('Laptop');

  // Profiles are kept: High, then Laptop again, after the dialog reopens.
  await profile.selectOption('High');
  await expect(dialog.getByRole('checkbox', { name: 'Screen-space reflections' })).toBeChecked();
  await page.keyboard.press('Escape');
  await expect(dialog).toHaveCount(0);
  dialog = await openRendering(page);
  await expect(profile).toHaveValue('High');
  await profile.selectOption('Laptop');
  await expect(dialog.getByRole('checkbox', { name: 'Shadows' })).not.toBeChecked();
  await expect(ao).toBeChecked();

  // Delete asks first, and leaves the settings as they are.
  await dialog.getByRole('button', { name: 'Delete' }).click();
  await dialog.getByRole('alertdialog').getByRole('button', { name: 'Delete' }).click();
  await expect(profile.locator('option', { hasText: 'Laptop' })).toHaveCount(0);
  await expect(profile).toHaveValue('');
  await expect(dialog.getByRole('checkbox', { name: 'Shadows' })).not.toBeChecked();
});

// Two clients with the page open at once: each edit is made on the profiles as they are
// kept when it is written, so neither undoes the other's, and each client keeps its own
// choice of profile.
test('3D rendering profiles from two clients keep each other\'s edits', async ({ page, browser, httpCredentials, daemon }) => {
  const otherContext = await browser.newContext({ httpCredentials });
  const other = await otherContext.newPage();
  await connect(page, daemon);
  await connect(other, daemon);
  const a = await openRendering(page);
  const b = await openRendering(other);
  await expect(a.getByRole('combobox', { name: 'Profile' })).toHaveValue('Medium');
  await expect(b.getByRole('combobox', { name: 'Profile' })).toHaveValue('Medium');

  // Both pages read the profiles before either saves.
  const saveNew = async (dialog, name) => {
    await dialog.getByRole('button', { name: 'Save as new…' }).click();
    await dialog.getByRole('textbox', { name: 'Name of the new profile' }).fill(name);
    await dialog.getByRole('button', { name: 'OK' }).click();
    await expect(dialog.getByRole('combobox', { name: 'Profile' })).toHaveValue(name);
  };
  await saveNew(a, 'From A');
  await saveNew(b, 'From B');
  // B's save kept A's profile, and B now lists both.
  await expect(b.getByRole('combobox', { name: 'Profile' }).locator('option', { hasText: 'From A' })).toHaveCount(1);

  // A, reopened, lists both too, and still shows its own choice.
  await page.keyboard.press('Escape');
  const again = await openRendering(page);
  const profile = again.getByRole('combobox', { name: 'Profile' });
  await expect(profile.locator('option', { hasText: 'From B' })).toHaveCount(1);
  await expect(profile).toHaveValue('From A');

  // A name the other client took since is refused rather than duplicated.
  await b.getByRole('button', { name: 'Save as new…' }).click();
  await b.getByRole('textbox', { name: 'Name of the new profile' }).fill('Laptop');
  await saveNew(again, 'laptop');
  await b.getByRole('button', { name: 'OK' }).click();
  await expect(b.getByRole('alert')).toContainText('There is a profile called “laptop” already.');
  await otherContext.close();
});
